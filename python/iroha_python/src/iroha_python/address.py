"""Account address encoding helpers matching the Rust data-model implementation."""

from __future__ import annotations

from dataclasses import dataclass
from enum import IntEnum
from typing import Iterable, List, Mapping, Optional, Sequence, Tuple, Union

from blake3 import blake3
from iroha_native import require_account_codec_v1

HEADER_VERSION_V1 = 0
HEADER_NORM_VERSION_V1 = 1
I105_SENTINEL_SORA = "sora"
I105_SENTINEL_TEST = "test"
I105_SENTINEL_DEV = "dev"
I105_NUMERIC_SENTINEL_PREFIX = "n"
I105_CHECKSUM_LEN = 6
BECH32M_CONST = 0x2BC830A3
DEFAULT_CHAIN_DISCRIMINANT = 0x02F1
I105_DISCRIMINANT_MAX = 0xFFFF
ACCOUNT_ADDRESS_MAX_BYTES = 64 * 1024 * 1024
CHAIN_DISCRIMINANT_SORA = DEFAULT_CHAIN_DISCRIMINANT
CHAIN_DISCRIMINANT_TEST = 0x0171
CHAIN_DISCRIMINANT_DEV = 0x0000
I105_WARNING = (
    "i105 addresses use the canonical I105 alphabet: Base58 plus the 47 "
    "half-width katakana from the Iroha poem. Render and validate them with "
    "the intended chain discriminant."
)

BASE58_ALPHABET: Tuple[str, ...] = tuple(
    "123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz"
)
IROHA_POEM_KANA_HALFWIDTH: Tuple[str, ...] = (
    "ｲ",
    "ﾛ",
    "ﾊ",
    "ﾆ",
    "ﾎ",
    "ﾍ",
    "ﾄ",
    "ﾁ",
    "ﾘ",
    "ﾇ",
    "ﾙ",
    "ｦ",
    "ﾜ",
    "ｶ",
    "ﾖ",
    "ﾀ",
    "ﾚ",
    "ｿ",
    "ﾂ",
    "ﾈ",
    "ﾅ",
    "ﾗ",
    "ﾑ",
    "ｳ",
    "ヰ",
    "ﾉ",
    "ｵ",
    "ｸ",
    "ﾔ",
    "ﾏ",
    "ｹ",
    "ﾌ",
    "ｺ",
    "ｴ",
    "ﾃ",
    "ｱ",
    "ｻ",
    "ｷ",
    "ﾕ",
    "ﾒ",
    "ﾐ",
    "ｼ",
    "ヱ",
    "ﾋ",
    "ﾓ",
    "ｾ",
    "ｽ",
)
I105_ALPHABET: Tuple[str, ...] = BASE58_ALPHABET + IROHA_POEM_KANA_HALFWIDTH
I105_BASE = len(I105_ALPHABET)
I105_INDEX = {symbol: idx for idx, symbol in enumerate(I105_ALPHABET)}


def require_canonical_asset_definition_id(value: object, context: str) -> str:
    """Return one exact V1 asset-definition address or raise ``ValueError``."""

    if (
        not isinstance(value, str)
        or not value
        or value.strip() != value
        or any(character.isspace() for character in value)
    ):
        raise ValueError(
            f"{context} must be an exact canonical asset definition address"
        )
    alphabet_index = {character: index for index, character in enumerate(BASE58_ALPHABET)}
    try:
        payload = decode_base_n(
            [alphabet_index[character] for character in value],
            len(BASE58_ALPHABET),
        )
    except (KeyError, AccountAddressError) as error:
        raise ValueError(
            f"{context} must be an exact canonical asset definition address"
        ) from error
    canonical = "".join(
        BASE58_ALPHABET[digit]
        for digit in encode_base_n(payload, len(BASE58_ALPHABET))
    )
    if (
        canonical != value
        or len(payload) != 21
        or payload[0] != 1
        or payload[7] >> 4 != 0b0100
        or payload[9] & 0b11000000 != 0b10000000
        or blake3(bytes(payload[:17])).digest()[:4] != bytes(payload[17:])
    ):
        raise ValueError(
            f"{context} must be an exact canonical asset definition address"
        )
    return value


def asset_definition_id_to_bytes(value: object) -> bytes:
    """Return the exact canonical UUID bytes of a validated asset address."""
    literal = require_canonical_asset_definition_id(value, "asset definition")
    index = {character: position for position, character in enumerate(BASE58_ALPHABET)}
    return bytes(decode_base_n([index[character] for character in literal], len(BASE58_ALPHABET))[1:17])


def asset_definition_id_from_bytes(value: bytes) -> str:
    """Render and validate canonical UUIDv4 bytes with the existing address owner."""
    if type(value) not in (bytes, bytearray, memoryview) or len(value) != 16:
        raise ValueError("asset definition UUID must contain 16 bytes")
    payload = b"\x01" + bytes(value)
    address = "".join(BASE58_ALPHABET[digit] for digit in encode_base_n(payload + blake3(payload).digest()[:4], len(BASE58_ALPHABET)))
    return require_canonical_asset_definition_id(address, "asset definition")


class AccountAddressError(ValueError):
    """Raised when an address cannot be parsed or encoded."""


def _admit_canonical_address(canonical: bytes) -> None:
    try:
        require_account_codec_v1()._validate_account_address_v1(canonical)
    except ValueError as error:
        raise AccountAddressError(str(error)) from error


class AddressClass(IntEnum):
    SINGLE_KEY = 0
    MULTI_SIG = 1


@dataclass(frozen=True)
class AddressHeader:
    version: int
    class_: AddressClass
    norm_version: int
    ext_flag: bool = False

    @classmethod
    def new(cls, version: int, class_: AddressClass, norm_version: int) -> "AddressHeader":
        if version != HEADER_VERSION_V1:
            raise AccountAddressError(f"unsupported address header version: {version}")
        if norm_version != HEADER_NORM_VERSION_V1:
            raise AccountAddressError(f"unsupported normalization version: {norm_version}")
        return cls(version=version, class_=class_, norm_version=norm_version, ext_flag=False)

    def encode(self) -> int:
        byte = (self.version & 0b111) << 5
        byte |= (int(self.class_) & 0b11) << 3
        byte |= (self.norm_version & 0b11) << 1
        byte |= 1 if self.ext_flag else 0
        return byte

    @classmethod
    def decode(cls, byte: int) -> "AddressHeader":
        version = (byte >> 5) & 0b111
        class_bits = (byte >> 3) & 0b11
        norm_version = (byte >> 1) & 0b11
        ext_flag = bool(byte & 0b1)
        if ext_flag:
            raise AccountAddressError("address header reserves extension flag but it was set")
        if version != HEADER_VERSION_V1:
            raise AccountAddressError(f"unsupported address header version: {version}")
        if norm_version != HEADER_NORM_VERSION_V1:
            raise AccountAddressError(f"unsupported normalization version: {norm_version}")
        try:
            class_ = AddressClass(class_bits)
        except ValueError as exc:
            raise AccountAddressError(f"unknown address class: {class_bits}") from exc
        return cls.new(version, class_, norm_version)


class CurveId(IntEnum):
    ED25519 = 1
    MLDSA = 2
    MLDSA87 = 16
    AIGIS_SIG2_SM3 = 17
    BLS_NORMAL = 3
    SECP256K1 = 4
    BLS_SMALL = 5
    GOST_256_A = 10
    GOST_256_B = 11
    GOST_256_C = 12
    GOST_512_A = 13
    GOST_512_B = 14
    SM2 = 15

    @classmethod
    def from_algorithm(cls, algorithm: str) -> "CurveId":
        if not isinstance(algorithm, str):
            raise AccountAddressError("signing algorithm must be a string")
        if not algorithm.strip():
            raise AccountAddressError("signing algorithm must be a non-empty string")
        if algorithm.strip() != algorithm:
            raise AccountAddressError("signing algorithm must not contain surrounding whitespace")
        if not all(
            ch.isascii() and (ch.isalnum() or ch in "-_")
            for ch in algorithm
        ):
            raise AccountAddressError(f"unsupported signing algorithm: {algorithm}")
        normalized = algorithm.lower()
        mapping = {
            "ed25519": cls.ED25519,
            "ed": cls.ED25519,
            "mldsa": cls.MLDSA,
            "ml-dsa": cls.MLDSA,
            "ml-dsa-87": cls.MLDSA87,
            "aigis-sig2-sm3": cls.AIGIS_SIG2_SM3,
            "ml_dsa": cls.MLDSA,
            "mldsa65": cls.MLDSA,
            "ml-dsa-65": cls.MLDSA,
            "ml_dsa_65": cls.MLDSA,
            "ml_dsa-65": cls.MLDSA,
            "secp256k1": cls.SECP256K1,
            "bls_normal": cls.BLS_NORMAL,
            "bls_small": cls.BLS_SMALL,
            "sm2": cls.SM2,
            "gost256a": cls.GOST_256_A,
            "gost-256-a": cls.GOST_256_A,
            "gost256b": cls.GOST_256_B,
            "gost-256-b": cls.GOST_256_B,
            "gost256c": cls.GOST_256_C,
            "gost-256-c": cls.GOST_256_C,
            "gost512a": cls.GOST_512_A,
            "gost-512-a": cls.GOST_512_A,
            "gost512b": cls.GOST_512_B,
            "gost-512-b": cls.GOST_512_B,
            "gost3410-2012-256-paramset-a": cls.GOST_256_A,
            "gost3410-2012-256-paramset-b": cls.GOST_256_B,
            "gost3410-2012-256-paramset-c": cls.GOST_256_C,
            "gost3410-2012-512-paramset-a": cls.GOST_512_A,
            "gost3410-2012-512-paramset-b": cls.GOST_512_B,
        }
        try:
            return mapping[normalized]
        except KeyError as exc:
            raise AccountAddressError(f"unsupported signing algorithm: {algorithm}") from exc

    @classmethod
    def from_byte(cls, value: int) -> "CurveId":
        try:
            return cls(value)
        except ValueError as exc:
            raise AccountAddressError(f"unknown curve id: {value}") from exc


@dataclass(frozen=True)
class ControllerPayload:
    tag: int
    curve: CurveId
    public_key: bytes

    CONTROLLER_SINGLE_KEY_TAG = 0x00
    CONTROLLER_SINGLE_KEY_EXTENDED_TAG = 0x02
    ML_DSA_65_PUBLIC_KEY_LENGTH = 1_952
    ML_DSA_87_PUBLIC_KEY_LENGTH = 2_592

    def __post_init__(self) -> None:
        object.__setattr__(self, "curve", CurveId.from_byte(self.curve))
        if not isinstance(self.public_key, (bytes, bytearray, memoryview)):
            raise AccountAddressError("public key must be bytes-like")
        if not 1 <= memoryview(self.public_key).nbytes <= 65535:
            raise AccountAddressError("public key length must fit a positive u16")
        object.__setattr__(self, "public_key", bytes(self.public_key))
        canonical = bytearray((2,))
        self.encode_into(canonical)
        _admit_canonical_address(bytes(canonical))

    @classmethod
    def _validate_public_key(cls, curve: CurveId, public_key: bytes) -> None:
        if curve == CurveId.AIGIS_SIG2_SM3:
            coefficients = public_key[32:]
            if len(public_key) != 1312 or not any(coefficients) or max(coefficients) > 236:
                raise AccountAddressError("invalid Aigis-Sig2-SM3 public key")
        if curve in (CurveId.MLDSA, CurveId.MLDSA87):
            length, suite = ((cls.ML_DSA_65_PUBLIC_KEY_LENGTH, 65) if curve == CurveId.MLDSA
                             else (cls.ML_DSA_87_PUBLIC_KEY_LENGTH, 87))
            if len(public_key) != length or not any(public_key):
                raise AccountAddressError(
                    f"invalid ML-DSA public key: expected a nonzero {length}-byte ML-DSA-{suite} key"
                )

    @classmethod
    def single_key(cls, public_key: bytes, algorithm: str) -> "ControllerPayload":
        curve = CurveId.from_algorithm(algorithm)
        if len(public_key) > 0xFFFF:
            raise AccountAddressError(f"key payload too long: {len(public_key)} bytes")
        cls._validate_public_key(curve, public_key)
        tag = (
            cls.CONTROLLER_SINGLE_KEY_TAG
            if len(public_key) <= 0xFF
            else cls.CONTROLLER_SINGLE_KEY_EXTENDED_TAG
        )
        return cls(tag=tag, curve=curve, public_key=bytes(public_key))

    def encode_into(self, out: bytearray) -> None:
        if self.tag not in (
            self.CONTROLLER_SINGLE_KEY_TAG,
            self.CONTROLLER_SINGLE_KEY_EXTENDED_TAG,
        ):
            raise AccountAddressError("unsupported controller payload variant")
        self._validate_public_key(self.curve, self.public_key)
        out.append(self.tag)
        out.append(int(self.curve))
        if self.tag == self.CONTROLLER_SINGLE_KEY_TAG:
            if len(self.public_key) > 0xFF:
                raise AccountAddressError("extended public key must use controller tag 2")
            out.append(len(self.public_key))
        else:
            if len(self.public_key) <= 0xFF or len(self.public_key) > 0xFFFF:
                raise AccountAddressError(
                    "extended controller public key length must be between 256 and 65535 bytes"
                )
            out.extend(len(self.public_key).to_bytes(2, byteorder="big"))
        out.extend(self.public_key)

    @classmethod
    def decode(cls, data: bytes, cursor: int) -> Tuple[Union["ControllerPayload", "MultisigControllerPayload"], int]:
        if cursor >= len(data):
            raise AccountAddressError("invalid length for address payload")
        tag = data[cursor]
        cursor += 1
        if tag == 1:
            return MultisigControllerPayload.decode(data, cursor)
        if tag not in (
            cls.CONTROLLER_SINGLE_KEY_TAG,
            cls.CONTROLLER_SINGLE_KEY_EXTENDED_TAG,
        ):
            raise AccountAddressError(f"unknown controller payload tag: {tag}")
        if cursor >= len(data):
            raise AccountAddressError("invalid length for address payload")
        curve = CurveId.from_byte(data[cursor])
        cursor += 1
        if tag == cls.CONTROLLER_SINGLE_KEY_TAG:
            if cursor >= len(data):
                raise AccountAddressError("invalid length for address payload")
            length = data[cursor]
            cursor += 1
        else:
            if cursor + 1 >= len(data):
                raise AccountAddressError("invalid length for address payload")
            length = int.from_bytes(data[cursor : cursor + 2], byteorder="big")
            cursor += 2
            if length <= 0xFF:
                raise AccountAddressError(
                    "short public keys must use the compact controller tag"
                )
        end = cursor + length
        if end > len(data):
            raise AccountAddressError("invalid length for address payload")
        public_key = data[cursor:end]
        cls._validate_public_key(curve, public_key)
        return cls(tag=tag, curve=curve, public_key=public_key), end


@dataclass(frozen=True)
class MultisigMember:
    """One complete account-controller key and its positive u16 signing weight."""

    curve: CurveId
    public_key: bytes
    weight: int

    def __post_init__(self) -> None:
        object.__setattr__(self, "curve", CurveId.from_byte(self.curve))
        if not isinstance(self.public_key, (bytes, bytearray, memoryview)):
            raise AccountAddressError("public key must be bytes-like")
        if not 1 <= memoryview(self.public_key).nbytes <= 65535:
            raise AccountAddressError("public key length must fit a positive u16")
        object.__setattr__(self, "public_key", bytes(self.public_key))
        if isinstance(self.weight, bool) or not isinstance(self.weight, int) or not 1 <= self.weight <= 65535:
            raise AccountAddressError("multisig member weight must be a positive u16")
        ControllerPayload(0 if len(self.public_key) <= 255 else 2, self.curve, self.public_key)


@dataclass(frozen=True)
class MultisigControllerPayload:
    """A complete canonical V1 weighted multisig policy, with no identity projection."""

    version: int
    threshold: int
    members: Tuple[MultisigMember, ...]

    def __post_init__(self) -> None:
        object.__setattr__(self, "members", tuple(self.members))
        if self.version != 1 or isinstance(self.version, bool):
            raise AccountAddressError("multisig policy version must be 1")
        if isinstance(self.threshold, bool) or not isinstance(self.threshold, int) or not 1 <= self.threshold <= 65535:
            raise AccountAddressError("multisig threshold must be a positive u16")
        if not 1 <= len(self.members) <= 65535 or not all(isinstance(member, MultisigMember) for member in self.members):
            raise AccountAddressError("multisig policy must contain 1..65535 complete members")
        if 7 + sum(5 + len(member.public_key) for member in self.members) > ACCOUNT_ADDRESS_MAX_BYTES:
            raise AccountAddressError("multisig account address exceeds the V1 byte limit")
        canonical = bytearray((10,))
        self.encode_into(canonical)
        _admit_canonical_address(bytes(canonical))

    @property
    def tag(self) -> int:
        return 1

    def encode_into(self, out: bytearray) -> None:
        out.extend((1, self.version))
        out.extend(self.threshold.to_bytes(2, "big"))
        out.extend(len(self.members).to_bytes(2, "big"))
        for member in self.members:
            if not 1 <= len(member.public_key) <= 65535:
                raise AccountAddressError("multisig public key length must fit a positive u16")
            out.append(int(member.curve))
            out.extend(member.weight.to_bytes(2, "big"))
            out.extend(len(member.public_key).to_bytes(2, "big"))
            out.extend(member.public_key)

    @classmethod
    def decode(cls, data: bytes, cursor: int) -> Tuple["MultisigControllerPayload", int]:
        if cursor + 5 > len(data):
            raise AccountAddressError("truncated multisig policy header")
        version = data[cursor]
        threshold = int.from_bytes(data[cursor + 1:cursor + 3], "big")
        count = int.from_bytes(data[cursor + 3:cursor + 5], "big")
        cursor += 5
        if count == 0 or count > (len(data) - cursor) // 6:
            raise AccountAddressError("truncated multisig members")
        members = []
        for _ in range(count):
            if cursor + 5 > len(data):
                raise AccountAddressError("truncated multisig member")
            curve = CurveId.from_byte(data[cursor])
            weight = int.from_bytes(data[cursor + 1:cursor + 3], "big")
            length = int.from_bytes(data[cursor + 3:cursor + 5], "big")
            cursor += 5
            if length == 0 or cursor + length > len(data):
                raise AccountAddressError("truncated multisig public key")
            members.append(MultisigMember(curve, data[cursor:cursor + length], weight))
            cursor += length
        return cls(version, threshold, tuple(members)), cursor


@dataclass(frozen=True)
class AccountAddress:
    header: AddressHeader
    controller: Union[ControllerPayload, MultisigControllerPayload]

    def __post_init__(self) -> None:
        if (
            self.header.version != HEADER_VERSION_V1
            or self.header.norm_version != HEADER_NORM_VERSION_V1
            or self.header.ext_flag
        ):
            raise AccountAddressError("unsupported account address header")
        expected_class = AddressClass.MULTI_SIG if isinstance(self.controller, MultisigControllerPayload) else AddressClass.SINGLE_KEY
        if self.header.class_ is not expected_class:
            raise AccountAddressError("address header class does not match controller tag")
        _admit_canonical_address(self.canonical_bytes())

    @classmethod
    def from_account(
        cls, *, public_key: bytes, algorithm: str = "ml-dsa"
    ) -> "AccountAddress":
        header = AddressHeader.new(
            version=HEADER_VERSION_V1, class_=AddressClass.SINGLE_KEY, norm_version=HEADER_NORM_VERSION_V1
        )
        controller = ControllerPayload.single_key(public_key, algorithm)
        return cls(header=header, controller=controller)

    @classmethod
    def from_multisig_policy(cls, *, threshold: int, members: Sequence[MultisigMember], version: int = 1) -> "AccountAddress":
        """Construct one canonical ordered policy; reject duplicate or invalid keys."""
        names = {
            CurveId.ED25519: "ed25519", CurveId.MLDSA: "ml-dsa",
            CurveId.MLDSA87: "ml-dsa-87",
            CurveId.AIGIS_SIG2_SM3: "aigis-sig2-sm3",
            CurveId.BLS_NORMAL: "bls_normal", CurveId.BLS_SMALL: "bls_small",
            CurveId.SECP256K1: "secp256k1", CurveId.SM2: "sm2",
            CurveId.GOST_256_A: "gost3410-2012-256-paramset-a",
            CurveId.GOST_256_B: "gost3410-2012-256-paramset-b",
            CurveId.GOST_256_C: "gost3410-2012-256-paramset-c",
            CurveId.GOST_512_A: "gost3410-2012-512-paramset-a",
            CurveId.GOST_512_B: "gost3410-2012-512-paramset-b",
        }
        members = tuple(members)
        if not 1 <= len(members) <= 65535 or not all(isinstance(member, MultisigMember) for member in members):
            raise AccountAddressError("multisig policy must contain 1..65535 complete members")
        ordered = tuple(sorted(members, key=lambda member: (names[member.curve], member.public_key)))
        return cls(AddressHeader.new(0, AddressClass.MULTI_SIG, 1), MultisigControllerPayload(version, threshold, ordered))

    @classmethod
    def from_canonical_bytes(cls, payload: bytes) -> "AccountAddress":
        if not payload or len(payload) > ACCOUNT_ADDRESS_MAX_BYTES:
            raise AccountAddressError("invalid length for address payload")
        header = AddressHeader.decode(payload[0])
        cursor = 1
        controller, cursor = ControllerPayload.decode(payload, cursor)
        if cursor != len(payload):
            raise AccountAddressError("unexpected trailing bytes in canonical payload")
        return cls(header=header, controller=controller)

    @classmethod
    def from_i105(
        cls, encoded: str, expected_discriminant: Optional[int] = None
    ) -> "AccountAddress":
        literal = encoded.strip()
        if literal != encoded:
            raise AccountAddressError("account address literals must not contain surrounding whitespace")
        payload = decode_i105_string(literal, expected_discriminant=expected_discriminant)
        address = cls.from_canonical_bytes(payload)
        _, discriminant = split_i105_sentinel(literal, payload)
        if address.to_i105(discriminant) != literal:
            raise AccountAddressError("account address literals must use canonical I105 form")
        return address

    @classmethod
    def parse_encoded(
        cls, address: str, expected_discriminant: Optional[int] = None
    ) -> "AccountAddress":
        token = address.strip()
        if token != address:
            raise AccountAddressError("account address literals must not contain surrounding whitespace")
        if not token:
            raise AccountAddressError("invalid length for address payload")
        if "@" in token:
            raise AccountAddressError(
                "account address literals must not include @domain; use canonical I105 form"
            )
        if token.startswith(("0x", "0X")):
            raise AccountAddressError(
                "canonical hex account addresses are not accepted; use canonical I105 form"
            )
        return cls.from_i105(token, expected_discriminant=expected_discriminant)

    def canonical_bytes(self) -> bytes:
        out = bytearray()
        out.append(self.header.encode())
        self.controller.encode_into(out)
        return bytes(out)

    def canonical_hex(self) -> str:
        return "0x" + self.canonical_bytes().hex()

    def to_i105(self, discriminant: int = DEFAULT_CHAIN_DISCRIMINANT) -> str:
        return encode_i105_string(self.canonical_bytes(), discriminant=discriminant)

    def display_formats(self, discriminant: int = DEFAULT_CHAIN_DISCRIMINANT) -> Mapping[str, object]:
        normalized = normalize_i105_discriminant(discriminant)
        i105 = self.to_i105(normalized)
        return {
            "i105": i105,
            "chain_discriminant": normalized,
            "i105_warning": I105_WARNING,
        }

    def __str__(self) -> str:
        return self.to_i105()


def normalize_i105_discriminant(
    discriminant: int, context: str = "i105 chain discriminant"
) -> int:
    if isinstance(discriminant, bool) or not isinstance(discriminant, int):
        raise AccountAddressError(
            f"{context} must be an integer between 0 and {I105_DISCRIMINANT_MAX}"
        )
    if discriminant < 0 or discriminant > I105_DISCRIMINANT_MAX:
        raise AccountAddressError(
            f"{context} must be an integer between 0 and {I105_DISCRIMINANT_MAX}"
        )
    return discriminant


def i105_sentinel_for_discriminant(discriminant: int) -> str:
    discriminant = normalize_i105_discriminant(discriminant)
    if discriminant == CHAIN_DISCRIMINANT_SORA:
        return I105_SENTINEL_SORA
    if discriminant == CHAIN_DISCRIMINANT_TEST:
        return I105_SENTINEL_TEST
    if discriminant == CHAIN_DISCRIMINANT_DEV:
        return I105_SENTINEL_DEV
    return f"{I105_NUMERIC_SENTINEL_PREFIX}{discriminant}"


def i105_payload(canonical: bytes) -> str:
    """The text after an I105 literal's sentinel: the base-105 digits of ``canonical``
    (one ``0`` digit per leading zero byte) and its six checksum digits."""

    digits = encode_base_n(canonical, I105_BASE) + i105_checksum_digits(canonical)
    return "".join(I105_ALPHABET[digit] for digit in digits)


def split_i105_sentinel(encoded: str, canonical: bytes) -> Tuple[str, int]:
    """Return the sentinel and chain discriminant of ``encoded``, the I105 literal of
    ``canonical`` as the Rust owner decoded it.

    The text alone does not say where a numeric sentinel ends: the payload alphabet
    starts with the digits 1 to 9, so ``n52…`` may be chain 5 with a payload that starts
    with ``2``. Rust tries every canonical reading of one to five digits and keeps the
    one that decodes to an address spelling the literal; the payload is therefore the
    rendering of ``canonical`` and the sentinel is the text before it.
    """

    payload = i105_payload(canonical)
    if not encoded.endswith(payload):
        raise AccountAddressError("i105 literal does not spell its decoded account address")
    sentinel = encoded[: len(encoded) - len(payload)]
    digits = sentinel[len(I105_NUMERIC_SENTINEL_PREFIX) :]
    if sentinel in (I105_SENTINEL_SORA, I105_SENTINEL_TEST, I105_SENTINEL_DEV):
        discriminant = {
            I105_SENTINEL_SORA: CHAIN_DISCRIMINANT_SORA,
            I105_SENTINEL_TEST: CHAIN_DISCRIMINANT_TEST,
            I105_SENTINEL_DEV: CHAIN_DISCRIMINANT_DEV,
        }[sentinel]
        return sentinel, discriminant
    if (
        sentinel.startswith(I105_NUMERIC_SENTINEL_PREFIX)
        and 1 <= len(digits) <= 5
        and digits.isascii()
        and digits.isdigit()
        and int(digits) <= I105_DISCRIMINANT_MAX
        and i105_sentinel_for_discriminant(int(digits)) == sentinel
    ):
        return sentinel, int(digits)
    raise AccountAddressError("i105 address is missing the expected chain-discriminant sentinel")


def encode_i105_string(canonical: bytes, *, discriminant: int = DEFAULT_CHAIN_DISCRIMINANT) -> str:
    discriminant = normalize_i105_discriminant(discriminant)
    try:
        return require_account_codec_v1()._render_account_address_v1(canonical, discriminant)
    except ValueError as error:
        raise AccountAddressError(str(error)) from error


def decode_i105_string(encoded: str, *, expected_discriminant: Optional[int] = None) -> bytes:
    """Decode with the Rust owner, which reads the sentinel, checks the expected chain
    and refuses every non-canonical spelling."""

    expected = (
        None
        if expected_discriminant is None
        else normalize_i105_discriminant(
            expected_discriminant, "expected i105 chain discriminant"
        )
    )
    try:
        return bytes(require_account_codec_v1()._parse_account_address_v1(encoded, expected))
    except ValueError as error:
        raise AccountAddressError(str(error)) from error


def decode_i105_digits(payload: str) -> List[int]:
    try:
        return [I105_INDEX[symbol] for symbol in payload]
    except KeyError as exc:
        raise AccountAddressError(
            f"invalid i105 alphabet symbol: {exc.args[0]}"
        ) from exc


def encode_base_n(data: bytes, base: int) -> List[int]:
    if base < 2:
        raise AccountAddressError("invalid base for encoding")
    if not data:
        return [0]
    value = list(data)
    leading = 0
    while leading < len(value) and value[leading] == 0:
        leading += 1
    digits: List[int] = []
    start = leading
    while start < len(value):
        remainder = 0
        for idx in range(start, len(value)):
            acc = (remainder << 8) | value[idx]
            value[idx] = acc // base
            remainder = acc % base
        digits.append(remainder)
        while start < len(value) and value[start] == 0:
            start += 1
    digits.extend([0] * leading)
    if not digits:
        digits.append(0)
    return list(reversed(digits))


def decode_base_n(digits: Sequence[int], base: int) -> bytes:
    if base < 2:
        raise AccountAddressError("invalid base for decoding")
    if not digits:
        raise AccountAddressError("invalid length for address payload")
    value = list(digits)
    for digit in value:
        if digit < 0 or digit >= base:
            raise AccountAddressError(f"invalid digit {digit} for base {base}")
    leading = 0
    while leading < len(value) and value[leading] == 0:
        leading += 1
    bytes_out: List[int] = []
    start = leading
    while start < len(value):
        remainder = 0
        for idx in range(start, len(value)):
            acc = remainder * base + value[idx]
            value[idx] = acc // 256
            remainder = acc % 256
        bytes_out.append(remainder)
        while start < len(value) and value[start] == 0:
            start += 1
    bytes_out.extend([0] * leading)
    bytes_out.reverse()
    return bytes(bytes_out)


def convert_to_base32(data: bytes) -> List[int]:
    acc = 0
    bits = 0
    out: List[int] = []
    for byte in data:
        acc = (acc << 8) | byte
        bits += 8
        while bits >= 5:
            bits -= 5
            out.append((acc >> bits) & 0x1F)
    if bits:
        out.append((acc << (5 - bits)) & 0x1F)
    return out


def bech32_polymod(values: Iterable[int]) -> int:
    generators = (0x3B6A57B2, 0x26508E6D, 0x1EA119FA, 0x3D4233DD, 0x2A1462B3)
    chk = 1
    for value in values:
        top = chk >> 25
        chk = ((chk & 0x1FF_FFFF) << 5) ^ value
        for idx, generator in enumerate(generators):
            if (top >> idx) & 1:
                chk ^= generator
    return chk


def expand_hrp(hrp: str) -> List[int]:
    out: List[int] = []
    for ch in hrp:
        value = ord(ch)
        out.append(value >> 5)
    out.append(0)
    out.extend(ord(ch) & 0x1F for ch in hrp)
    return out


def bech32m_checksum(data: Sequence[int]) -> List[int]:
    values = expand_hrp("snx")
    values.extend(data)
    values.extend([0] * I105_CHECKSUM_LEN)
    polymod = bech32_polymod(values) ^ BECH32M_CONST
    return [
        (polymod >> (5 * (I105_CHECKSUM_LEN - 1 - i))) & 0x1F
        for i in range(I105_CHECKSUM_LEN)
    ]


def i105_checksum_digits(canonical: bytes) -> List[int]:
    base32_digits = convert_to_base32(canonical)
    return bech32m_checksum(base32_digits)


__all__ = [
    "AccountAddress",
    "AccountAddressError",
    "CurveId",
    "MultisigMember",
    "MultisigControllerPayload",
    "I105_WARNING",
]
