"""Account ID helpers: the 50-byte commitment of ``specs/account_id_commitment.md``."""

from __future__ import annotations

from dataclasses import dataclass
from enum import IntEnum
from typing import List, Mapping, Optional, Sequence, Tuple

from blake3 import blake3
from iroha_native import require_account_codec_v1

DEFAULT_CHAIN_DISCRIMINANT = 0x02F1
I105_DISCRIMINANT_MAX = 0xFFFF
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


def _owner():
    """The account-ID owner module (``iroha_torii_client._account_id``).

    Imported on first use: importing this SDK must not load the Torii client package.
    """

    from iroha_torii_client import _account_id

    return _account_id


# The I105 alphabet and text rules belong to the account-ID owner module.
_OWNER_CONSTANTS = frozenset(
    ("IROHA_POEM_KANA_HALFWIDTH", "I105_ALPHABET", "I105_BASE", "I105_INDEX")
)


def __getattr__(name: str):
    if name in _OWNER_CONSTANTS:
        return getattr(_owner(), name)
    raise AttributeError(f"module {__name__!r} has no attribute {name!r}")



def is_asset_balance_scope(value: object) -> bool:
    """Check the exact data space suffix of an asset holding, excluding the leading #."""
    if not isinstance(value, str) or not value.startswith("dataspace:"):
        return False
    digits = value.removeprefix("dataspace:")
    return (
        1 <= len(digits) <= 20
        and digits.isascii()
        and digits.isdecimal()
        and (len(digits) == 1 or digits[0] != "0")
        and int(digits) < 1 << 64
    )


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


def _commitment():
    """The account ID commitment codec (``iroha_torii_client.account_id_commitment``).

    Imported on first use, like :func:`_owner`.
    """

    from iroha_torii_client import account_id_commitment

    return account_id_commitment


def _admit_account_public_key(curve: int, public_key: bytes) -> None:
    """Admit one account key through Rust ``CurveId::admit_public_key`` (spec 6.7).

    The key alone is checked, never wrapped in an account address.
    """

    try:
        require_account_codec_v1()._admit_account_public_key_v1(int(curve), bytes(public_key))
    except ValueError as error:
        raise AccountAddressError(str(error)) from error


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


_ML_DSA_65_PUBLIC_KEY_LENGTH = 1_952
_ML_DSA_87_PUBLIC_KEY_LENGTH = 2_592


def _admitted_key(curve: int, public_key: object) -> Tuple[CurveId, bytes]:
    """Check a controller key's shape, then admit it through the Rust owner (PY-30)."""

    curve = CurveId.from_byte(curve)
    if not isinstance(public_key, (bytes, bytearray, memoryview)):
        raise AccountAddressError("public key must be bytes-like")
    if memoryview(public_key).nbytes > 0xFFFF:
        raise AccountAddressError("public key length must fit a positive u16")
    key = bytes(public_key)
    if curve == CurveId.AIGIS_SIG2_SM3:
        coefficients = key[32:]
        if len(key) != 1312 or not any(coefficients) or max(coefficients) > 236:
            raise AccountAddressError("invalid Aigis-Sig2-SM3 public key")
    if curve in (CurveId.MLDSA, CurveId.MLDSA87):
        length, suite = (
            (_ML_DSA_65_PUBLIC_KEY_LENGTH, 65)
            if curve == CurveId.MLDSA
            else (_ML_DSA_87_PUBLIC_KEY_LENGTH, 87)
        )
        if len(key) != length or not any(key):
            raise AccountAddressError(
                f"invalid ML-DSA public key: expected a nonzero {length}-byte ML-DSA-{suite} key"
            )
    if not key:
        raise AccountAddressError("public key length must fit a positive u16")
    _admit_account_public_key(curve, key)
    return curve, key


@dataclass(frozen=True)
class MultisigMember:
    """One complete account-controller key and its positive u16 signing weight."""

    curve: CurveId
    public_key: bytes
    weight: int

    def __post_init__(self) -> None:
        # Rust checks a member's key before its weight.
        curve, key = _admitted_key(self.curve, self.public_key)
        object.__setattr__(self, "curve", curve)
        object.__setattr__(self, "public_key", key)
        if isinstance(self.weight, bool) or not isinstance(self.weight, int) or not 1 <= self.weight <= 65535:
            raise AccountAddressError("multisig member weight must be a positive u16")


@dataclass(frozen=True)
class AccountAddress:
    """One canonical account ID (``specs/account_id_commitment.md`` section 2).

    The ID is the 50-byte commitment: a header byte, a curve byte and a 48-byte
    digest. It carries no key or policy: build it from a key or a policy, and
    bind a carried key by building the ID from it and comparing.
    """

    canonical: bytes

    def __post_init__(self) -> None:
        if not isinstance(self.canonical, (bytes, bytearray, memoryview)):
            raise AccountAddressError("account ID must be bytes-like")
        commitment = _commitment()
        try:
            parsed = commitment.AccountIdBytes.parse(bytes(self.canonical))
        except commitment.AccountIdCommitmentError as error:
            raise AccountAddressError(str(error)) from error
        object.__setattr__(self, "canonical", parsed.bytes)

    @classmethod
    def from_account(
        cls, *, public_key: bytes, algorithm: str = "ml-dsa"
    ) -> "AccountAddress":
        """The ID of one admitted key (Rust ``AccountId::new``)."""

        curve, key = _admitted_key(CurveId.from_algorithm(algorithm), public_key)
        commitment = _commitment()
        return cls(commitment.AccountIdBytes.single_key(commitment.algorithm_of_curve_id(curve), key).bytes)

    @classmethod
    def from_multisig_policy(
        cls, *, threshold: int, members: Sequence[MultisigMember], version: int = 1
    ) -> "AccountAddress":
        """The ID of one policy; members are put in canonical order, duplicates refused."""

        members = tuple(members)
        if not 1 <= len(members) <= 65535 or not all(isinstance(member, MultisigMember) for member in members):
            raise AccountAddressError("multisig policy must contain 1..65535 complete members")
        if isinstance(version, bool) or version != 1:
            raise AccountAddressError("multisig policy version must be 1")
        if isinstance(threshold, bool) or not isinstance(threshold, int) or not 1 <= threshold <= 65535:
            raise AccountAddressError("multisig threshold must be a positive u16")
        commitment = _commitment()
        ordered = commitment.canonical_members(
            commitment.AccountIdCommitmentMember(
                commitment.algorithm_of_curve_id(member.curve), member.public_key, member.weight
            )
            for member in members
        )
        try:
            account = commitment.AccountIdBytes.multisig(version, threshold, ordered)
        except commitment.AccountIdCommitmentInputError as error:
            raise AccountAddressError(f"invalid multisig policy: {error}") from error
        return cls(account.bytes)

    @classmethod
    def from_canonical_bytes(cls, payload: bytes) -> "AccountAddress":
        return cls(payload)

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

    @property
    def account_class(self):
        """The :class:`~iroha_torii_client.account_id_commitment.AccountIdClass` of the ID."""

        return _commitment().AccountIdBytes.parse(self.canonical).account_class

    @property
    def curve(self) -> Optional[CurveId]:
        """The clear curve byte of a single-key ID; ``None`` for any other class."""

        curve = _commitment().AccountIdBytes.parse(self.canonical).curve_id
        return None if curve is None else CurveId.from_byte(curve)

    def binds_single_key(self, public_key: bytes, algorithm: str) -> bool:
        """Whether one key of ``algorithm`` controls this account (``AccountId::new(key) == self``)."""

        curve = CurveId.from_algorithm(algorithm)
        return _owner().account_id_binds_single_key(self.canonical, int(curve), public_key)

    def canonical_bytes(self) -> bytes:
        return self.canonical

    def canonical_hex(self) -> str:
        return "0x" + self.canonical.hex()

    def to_i105(self, discriminant: int = DEFAULT_CHAIN_DISCRIMINANT) -> str:
        return encode_i105_string(self.canonical, discriminant=discriminant)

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
    return _owner().i105_sentinel(normalize_i105_discriminant(discriminant))


def i105_payload(canonical: bytes) -> str:
    """The text after an I105 literal's sentinel (``_account_id.i105_payload``)."""

    return _owner().i105_payload(canonical)


def split_i105_sentinel(encoded: str, canonical: bytes) -> Tuple[str, int]:
    """Return the sentinel and chain discriminant of ``encoded``, the I105 literal of
    ``canonical`` as the Rust owner decoded it (``_account_id.split_i105_sentinel``)."""

    try:
        return _owner().split_i105_sentinel(encoded, canonical)
    except ValueError as error:
        raise AccountAddressError(str(error)) from error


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












__all__ = [
    "AccountAddress",
    "AccountAddressError",
    "CurveId",
    "MultisigMember",
    "I105_WARNING",
]
