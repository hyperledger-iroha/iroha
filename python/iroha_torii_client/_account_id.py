"""The Python SDK's one owner of account-ID encoding and of every read out of an ID.

The Rust native owner admits, parses and renders identities: anonymous HTTP
transport does not load native code, and account construction, parsing and
I105 rendering require the separate ``iroha-native`` wheel. The pure readers in
this module (class, curve, key, multisig policy, I105 text) and the Norito
``AccountId`` codec work on bytes that owner already admitted; every SDK site
that writes or reads an ``AccountId`` by hand calls them
(``specs/account_id_commitment.md`` section 6.7).

TODO(account-id flip): until the flip an ``AccountId`` embeds its controller
(header ``0x02`` single key, ``0x0A`` multisig). At the flip this module moves
to the 50-byte commitment codec in ``account_id_commitment.py``: the class
accessor tests header ``0x04``, the key and policy readers are deleted, and the
Norito codec writes the 50 bytes as one byte-string field.
"""
from __future__ import annotations

from dataclasses import dataclass
from typing import Callable, Optional, Tuple, Union

BASE58_ALPHABET = tuple(
    "123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz"
)
IROHA_POEM_KANA_HALFWIDTH = (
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
I105_ALPHABET = BASE58_ALPHABET + IROHA_POEM_KANA_HALFWIDTH
I105_INDEX = {symbol: index for index, symbol in enumerate(I105_ALPHABET)}
I105_BASE = len(I105_ALPHABET)
I105_CHECKSUM_LEN = 6
I105_BECH32M_CONST = 0x2BC830A3
I105_SENTINELS = ("sora", "test", "dev")
I105_SENTINEL_DISCRIMINANTS = {"sora": 0x02F1, "test": 0x0171, "dev": 0}
I105_NUMERIC_SENTINEL_PREFIX = "n"
I105_DISCRIMINANT_MAX = 0xFFFF

I105_MAX_NUMERIC_SENTINEL_DIGITS = 5
_I105_SENTINEL_BY_DISCRIMINANT = {
    discriminant: sentinel for sentinel, discriminant in I105_SENTINEL_DISCRIMINANTS.items()
}


def i105_sentinel(discriminant: int) -> str:
    """The canonical sentinel of a chain discriminant: its name, else ``n`` and its decimal."""

    discriminant = _discriminant(discriminant)
    named = _I105_SENTINEL_BY_DISCRIMINANT.get(discriminant)
    return named if named is not None else f"{I105_NUMERIC_SENTINEL_PREFIX}{discriminant}"


def _i105_checksum_digits(canonical: bytes) -> list:
    """Bech32m over hrp ``snx`` and ``canonical`` regrouped into five-bit values."""

    values = [ord(ch) >> 5 for ch in "snx"] + [0] + [ord(ch) & 31 for ch in "snx"]
    accumulator = bits = 0
    for byte in canonical:
        accumulator = ((accumulator << 8) | byte) & 0xFFF
        bits += 8
        while bits >= 5:
            bits -= 5
            values.append((accumulator >> bits) & 31)
    if bits:
        values.append((accumulator << (5 - bits)) & 31)
    values += [0] * I105_CHECKSUM_LEN
    generators = (0x3B6A57B2, 0x26508E6D, 0x1EA119FA, 0x3D4233DD, 0x2A1462B3)
    residue = 1
    for value in values:
        top = residue >> 25
        residue = ((residue & 0x1FFFFFF) << 5) ^ value
        for index, generator in enumerate(generators):
            if (top >> index) & 1:
                residue ^= generator
    residue ^= I105_BECH32M_CONST
    return [
        (residue >> (5 * (I105_CHECKSUM_LEN - 1 - index))) & 31 for index in range(I105_CHECKSUM_LEN)
    ]


def i105_payload(canonical: bytes) -> str:
    """The text after an I105 literal's sentinel: the base-105 digits of ``canonical``
    (one ``0`` digit per leading zero byte) and its six checksum digits."""

    zeros = len(canonical) - len(canonical.lstrip(b"\x00"))
    number = int.from_bytes(canonical, "big")
    digits = []
    while number:
        number, digit = divmod(number, I105_BASE)
        digits.append(digit)
    digits = [0] * zeros + digits[::-1] + _i105_checksum_digits(canonical)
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

    if not isinstance(encoded, str) or not isinstance(canonical, bytes):
        raise TypeError("an I105 literal and its canonical address bytes are required")
    payload = i105_payload(canonical)
    if not encoded.endswith(payload):
        raise ValueError("i105 literal does not spell its decoded account address")
    sentinel = encoded[: len(encoded) - len(payload)]
    if sentinel in I105_SENTINEL_DISCRIMINANTS:
        return sentinel, I105_SENTINEL_DISCRIMINANTS[sentinel]
    digits = sentinel[len(I105_NUMERIC_SENTINEL_PREFIX) :]
    if (
        sentinel.startswith(I105_NUMERIC_SENTINEL_PREFIX)
        and 1 <= len(digits) <= I105_MAX_NUMERIC_SENTINEL_DIGITS
        and digits.isascii()
        and digits.isdigit()
        and int(digits) <= I105_DISCRIMINANT_MAX
        and i105_sentinel(int(digits)) == sentinel
    ):
        return sentinel, int(digits)
    raise ValueError("i105 address is missing the expected chain-discriminant sentinel")


def _native_account_codec():
    try:
        from iroha_native import require_account_codec_v1
    except ImportError as error:
        raise RuntimeError(
            "account identities require the installed ABI-34 iroha-native wheel"
        ) from error
    return require_account_codec_v1()


def _discriminant(value: int) -> int:
    if isinstance(value, bool) or not isinstance(value, int) or not 0 <= value <= I105_DISCRIMINANT_MAX:
        raise ValueError("i105 chain discriminant must fit in an unsigned 16-bit integer")
    return value


def validate_canonical_account_id_bytes(canonical: bytes) -> None:
    """Admit full controller bytes with complete Rust key and policy validation."""
    if not isinstance(canonical, bytes):
        raise TypeError("canonical account-address bytes must be bytes")
    _native_account_codec()._validate_account_address_v1(canonical)


def encode_i105_account_id(canonical: bytes, discriminant: int) -> str:
    """Render an admitted full controller with its exact canonical I105 sentinel."""
    if not isinstance(canonical, bytes):
        raise TypeError("canonical account-address bytes must be bytes")
    return _native_account_codec()._render_account_address_v1(canonical, _discriminant(discriminant))


def decode_i105_account_id(encoded: str, *, expected_discriminant: Optional[int] = None) -> bytes:
    """Decode one exact canonical I105 identity using the Rust address owner."""
    if not isinstance(encoded, str):
        raise ValueError("i105 address must be a string")
    if expected_discriminant is not None:
        expected_discriminant = _discriminant(expected_discriminant)
    return bytes(_native_account_codec()._parse_account_address_v1(encoded, expected_discriminant))


def decode_canonical_i105_account_id(encoded: str, *, expected_discriminant: Optional[int] = None) -> bytes:
    """Admit an exact canonical I105 identity and return its full controller."""
    return decode_i105_account_id(encoded, expected_discriminant=expected_discriminant)


# --- Structural readers over admitted canonical bytes -------------------------------

ACCOUNT_CLASS_SINGLE_KEY = 0
ACCOUNT_CLASS_MULTISIG = 1
_ACCOUNT_HEADER_CLASSES = {0x02: ACCOUNT_CLASS_SINGLE_KEY, 0x0A: ACCOUNT_CLASS_MULTISIG}

# Account curve identifier -> ``iroha_crypto::Algorithm`` wire tag, the first byte of a
# Norito ``PublicKey``. The two numberings differ (specs/account_id_commitment.md
# section 3.2); every assigned curve is listed.
ACCOUNT_CURVE_WIRE_TAGS = {
    0x01: 0,  # Ed25519
    0x04: 1,  # secp256k1
    0x03: 2,  # BLS normal
    0x05: 3,  # BLS small
    0x02: 4,  # ML-DSA
    0x0A: 5,  # GOST R 34.10-2012 256 A
    0x0B: 6,  # GOST R 34.10-2012 256 B
    0x0C: 7,  # GOST R 34.10-2012 256 C
    0x0D: 8,  # GOST R 34.10-2012 512 A
    0x0E: 9,  # GOST R 34.10-2012 512 B
    0x0F: 10,  # SM2
    0x10: 11,  # ML-DSA-87
    0x11: 12,  # AIGIS-sig2-SM3
}
_ACCOUNT_CURVE_BY_WIRE_TAG = {tag: curve for curve, tag in ACCOUNT_CURVE_WIRE_TAGS.items()}
# Longest public-key payload any algorithm admits, plus its wire tag byte.
_PUBLIC_KEY_NORITO_MAX_ELEMENTS = 8259
_MULTISIG_MAX_MEMBERS = 0xFFFF


class AccountIdLayoutError(ValueError):
    """The bytes are not a well-formed account ID of the current layout.

    ``reason`` names a controller layout fault (``"truncated"``, ``"trailing"``,
    ``"short-extended"`` or ``"unknown-tag"``) so callers can report it as Rust
    does; every other fault has ``"header"``.
    """

    def __init__(self, message: str, reason: str = "header") -> None:
        super().__init__(message)
        self.reason = reason


@dataclass(frozen=True)
class AccountKey:
    """A single key read out of an account ID: curve identifier and key payload."""

    curve: int
    public_key: bytes


@dataclass(frozen=True)
class AccountMultisigMember:
    """One member of a multisig policy read out of an account ID."""

    curve: int
    weight: int
    public_key: bytes


@dataclass(frozen=True)
class AccountMultisigPolicy:
    """The multisig policy read out of an account ID, members in encoded order."""

    version: int
    threshold: int
    members: Tuple[AccountMultisigMember, ...]


AccountController = Union[AccountKey, AccountMultisigPolicy]


def account_curve_wire_tag(curve: int) -> int:
    """The ``Algorithm`` wire tag of an account curve identifier."""

    try:
        return ACCOUNT_CURVE_WIRE_TAGS[curve]
    except KeyError as error:
        raise AccountIdLayoutError(f"unsupported public-key curve {curve}") from error


def account_curve_for_wire_tag(tag: int) -> int:
    """The account curve identifier of an ``Algorithm`` wire tag."""

    try:
        return _ACCOUNT_CURVE_BY_WIRE_TAG[tag]
    except KeyError as error:
        raise AccountIdLayoutError(f"unknown public-key algorithm tag {tag}") from error


def account_id_class(canonical: bytes) -> int:
    """``ACCOUNT_CLASS_SINGLE_KEY`` or ``ACCOUNT_CLASS_MULTISIG``, read from the header.

    Every single-key account is single-key whatever its curve or key length; the
    controller tag (compact or extended) is a width detail, not a class.
    """

    if not canonical or canonical[0] not in _ACCOUNT_HEADER_CLASSES:
        raise AccountIdLayoutError("unsupported account id header")
    return _ACCOUNT_HEADER_CLASSES[canonical[0]]


def account_id_is_single_key(canonical: bytes) -> bool:
    """Whether the account is controlled by one key (the Rust ``AccountClass::SingleKey``)."""

    return account_id_class(canonical) == ACCOUNT_CLASS_SINGLE_KEY


_PAYLOAD_FAULT = "invalid account address payload"
_SINGLE_KEY_FAULT = "invalid single-key controller"
_MULTISIG_FAULT = "invalid multisig account width"


def read_account_controller_prefix(
    canonical: bytes, check_curve: Optional[Callable[[int], object]] = None
) -> Tuple[AccountController, int]:
    """Read the controller after the header in the order Rust's ``decode::controller`` does.

    A missing byte or an unknown tag is reported where the walk meets it, and
    ``check_curve`` runs as each curve byte is read, before any later byte is
    checked. Bytes after the controller are not a fault here: the second value is
    where the controller ends, so a caller can check keys and the policy before
    trailing bytes, as Rust does. The controller tag after the header is 0 for a
    key with a u8 length, 2 for a key longer than 255 bytes with a big-endian u16
    length, and 1 for a multisig policy (``account/address.rs``).
    """

    data = bytes(canonical)
    if len(data) < 2:
        raise AccountIdLayoutError(_PAYLOAD_FAULT, "truncated")
    tag = data[1]
    if tag not in (0, 1, 2):
        raise AccountIdLayoutError(_PAYLOAD_FAULT, "unknown-tag")
    if tag == 1:
        return _read_multisig_controller(data, check_curve)
    if len(data) < 3:
        raise AccountIdLayoutError(_PAYLOAD_FAULT, "truncated")
    if check_curve is not None:
        check_curve(data[2])
    if tag == 0:
        if len(data) < 4:
            raise AccountIdLayoutError(_PAYLOAD_FAULT, "truncated")
        length, cursor = data[3], 4
    else:
        if len(data) < 5:
            raise AccountIdLayoutError(_PAYLOAD_FAULT, "truncated")
        length, cursor = int.from_bytes(data[3:5], "big"), 5
        if length <= 0xFF:
            raise AccountIdLayoutError(
                "invalid single-key controller: short public keys must use the compact"
                " controller tag",
                "short-extended",
            )
    if len(data) - cursor < length:
        raise AccountIdLayoutError(_SINGLE_KEY_FAULT, "truncated")
    return AccountKey(data[2], data[cursor : cursor + length]), cursor + length


def _read_multisig_controller(
    data: bytes, check_curve: Optional[Callable[[int], object]]
) -> Tuple[AccountMultisigPolicy, int]:
    if len(data) < 4:
        raise AccountIdLayoutError(_PAYLOAD_FAULT, "truncated")
    if len(data) < 7:
        raise AccountIdLayoutError(_MULTISIG_FAULT, "truncated")
    version = data[2]
    threshold = int.from_bytes(data[3:5], "big")
    count = int.from_bytes(data[5:7], "big")
    cursor = 7
    members = []
    for _ in range(count):
        if cursor >= len(data):
            raise AccountIdLayoutError(_MULTISIG_FAULT, "truncated")
        if check_curve is not None:
            check_curve(data[cursor])
        if cursor + 5 > len(data):
            raise AccountIdLayoutError(_MULTISIG_FAULT, "truncated")
        curve = data[cursor]
        weight = int.from_bytes(data[cursor + 1 : cursor + 3], "big")
        length = int.from_bytes(data[cursor + 3 : cursor + 5], "big")
        cursor += 5
        if cursor + length > len(data):
            raise AccountIdLayoutError(_MULTISIG_FAULT, "truncated")
        members.append(AccountMultisigMember(curve, weight, data[cursor : cursor + length]))
        cursor += length
    return AccountMultisigPolicy(version, threshold, tuple(members)), cursor


def read_account_controller(canonical: bytes) -> AccountController:
    """Read the key or multisig policy out of admitted canonical account-ID bytes.

    The whole input after the header must be the controller
    (:func:`read_account_controller_prefix`).
    """

    data = bytes(canonical)
    controller, end = read_account_controller_prefix(data)
    if end != len(data):
        raise AccountIdLayoutError(
            _SINGLE_KEY_FAULT if isinstance(controller, AccountKey) else _MULTISIG_FAULT,
            "trailing",
        )
    return controller


def single_key_account_curve(canonical: bytes) -> int:
    """The curve of a single-key account, read from admitted canonical ID bytes.

    Raises :class:`AccountIdLayoutError` for any other account.

    TODO(account-id flip): the curve is the ID's clear curve byte (byte 1).
    """

    if not account_id_is_single_key(canonical):
        raise AccountIdLayoutError("account id is not single-key")
    controller = read_account_controller(canonical)
    assert isinstance(controller, AccountKey)
    return controller.curve


def account_id_binds_single_key(canonical: bytes, curve: int, public_key: bytes) -> bool:
    """Whether one key of ``curve`` controls the account.

    This is Rust ``AccountId::new(key) == account``, the binding step W4 and every
    carried-key check use (``specs/account_id_commitment.md`` sections 5.3 and 6.2).
    Any input that is not a single-key account bound to exactly these key bytes is
    ``False``; admitting the key is the caller's.

    TODO(account-id flip): compare with the commitment
    ``AccountIdBytes.single_key(algorithm, key)``.
    """

    try:
        if not account_id_is_single_key(canonical):
            return False
        controller = read_account_controller(canonical)
    except AccountIdLayoutError:
        return False
    return (
        isinstance(controller, AccountKey)
        and controller.curve == curve
        and controller.public_key == bytes(public_key)
    )


# --- Norito ``AccountId`` (compact-length layout) ----------------------------------


def _norito_compact_length(value: int) -> bytes:
    out = bytearray()
    while True:
        byte = value & 0x7F
        value >>= 7
        if value:
            byte |= 0x80
        out.append(byte)
        if not value:
            return bytes(out)


def _norito_field(value: bytes) -> bytes:
    return _norito_compact_length(len(value)) + value


def encode_account_public_key_norito(curve: int, public_key: bytes) -> bytes:
    """A Norito ``PublicKey``: ``ConstVec<u8>`` of the wire tag and the key payload."""

    raw = bytes((account_curve_wire_tag(curve),)) + bytes(public_key)
    encoded = bytearray(8 + 2 * len(raw))
    encoded[:8] = len(raw).to_bytes(8, "little")
    encoded[8::2] = b"\x01" * len(raw)
    encoded[9::2] = raw
    return bytes(encoded)


def encode_account_id_norito(canonical: bytes) -> bytes:
    """The Norito encoding of the Rust ``AccountId`` with these canonical bytes.

    Until the flip that is the controller enum: variant 0 a ``PublicKey``, variant 1 a
    ``MultisigPolicy {version: u8, threshold: u16, members: Vec<{PublicKey, u16}>}``.
    """

    controller = read_account_controller(canonical)
    if isinstance(controller, AccountKey):
        body = encode_account_public_key_norito(controller.curve, controller.public_key)
        return (0).to_bytes(4, "little") + _norito_field(body)
    members = b"".join(
        _norito_field(
            _norito_field(encode_account_public_key_norito(member.curve, member.public_key))
            + _norito_field(member.weight.to_bytes(2, "little"))
        )
        for member in controller.members
    )
    policy = (
        _norito_field(bytes((controller.version,)))
        + _norito_field(controller.threshold.to_bytes(2, "little"))
        + _norito_field(len(controller.members).to_bytes(8, "little") + members)
    )
    return (1).to_bytes(4, "little") + _norito_field(policy)


class _NoritoReader:
    def __init__(self, data: bytes) -> None:
        self.data = bytes(data)
        self.cursor = 0

    def take(self, count: int) -> bytes:
        if count < 0 or self.cursor + count > len(self.data):
            raise AccountIdLayoutError("truncated Norito account id")
        chunk = self.data[self.cursor : self.cursor + count]
        self.cursor += count
        return chunk

    def compact_length(self) -> int:
        # The compact-length reader of ``norito.varint.decode_varint``, which the SDK's
        # Norito decoders use for this layout.
        value = shift = 0
        while True:
            byte = self.take(1)[0]
            value |= (byte & 0x7F) << shift
            if not byte & 0x80:
                return value
            shift += 7
            if shift >= 64:
                raise AccountIdLayoutError("Norito length exceeds 64 bits")

    def field(self) -> bytes:
        return self.take(self.compact_length())

    def end(self) -> None:
        if self.cursor != len(self.data):
            raise AccountIdLayoutError("trailing Norito account id bytes")


def _decode_public_key_norito(payload: bytes) -> AccountKey:
    reader = _NoritoReader(payload)
    count = int.from_bytes(reader.take(8), "little")
    if not 1 <= count <= _PUBLIC_KEY_NORITO_MAX_ELEMENTS or count > len(payload) - 8:
        raise AccountIdLayoutError("invalid public key byte geometry")
    raw = bytearray()
    for _ in range(count):
        element = reader.field()
        if len(element) != 1:
            raise AccountIdLayoutError("invalid public key byte geometry")
        raw += element
    reader.end()
    return AccountKey(account_curve_for_wire_tag(raw[0]), bytes(raw[1:]))


def decode_account_id_norito(payload: bytes) -> bytes:
    """Canonical account-ID bytes of a Norito ``AccountId``; the whole input is read.

    The bytes are structural only: the caller admits them through the Rust owner
    before treating them as an account.
    """

    reader = _NoritoReader(payload)
    variant = int.from_bytes(reader.take(4), "little")
    body = _NoritoReader(reader.field())
    reader.end()
    if variant == 0:
        key = _decode_public_key_norito(body.data)
        if len(key.public_key) <= 0xFF:
            return bytes((0x02, 0x00, key.curve, len(key.public_key))) + key.public_key
        if len(key.public_key) > 0xFFFF:
            raise AccountIdLayoutError("public key exceeds the account id width")
        return bytes((0x02, 0x02, key.curve)) + len(key.public_key).to_bytes(2, "big") + key.public_key
    if variant != 1:
        raise AccountIdLayoutError("unknown account controller")
    version = body.field()
    threshold = body.field()
    member_vector = _NoritoReader(body.field())
    body.end()
    if len(version) != 1 or len(threshold) != 2:
        raise AccountIdLayoutError("invalid multisig policy field width")
    count = int.from_bytes(member_vector.take(8), "little")
    if count > _MULTISIG_MAX_MEMBERS or count > len(member_vector.data) - 8:
        raise AccountIdLayoutError("multisig member vector exceeds bound or source geometry")
    out = bytearray((0x0A, 0x01)) + version + int.from_bytes(threshold, "little").to_bytes(2, "big")
    out += count.to_bytes(2, "big")
    for _ in range(count):
        member = _NoritoReader(member_vector.field())
        key = _decode_public_key_norito(member.field())
        weight = member.field()
        member.end()
        if len(weight) != 2 or len(key.public_key) > 0xFFFF:
            raise AccountIdLayoutError("invalid multisig member width")
        out += bytes((key.curve,)) + weight[::-1] + len(key.public_key).to_bytes(2, "big") + key.public_key
    member_vector.end()
    return bytes(out)
