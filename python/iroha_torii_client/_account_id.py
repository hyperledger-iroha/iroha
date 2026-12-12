"""The Python SDK's one owner of account-ID encoding and of every read out of an ID.

The Rust native owner admits, parses and renders identities: anonymous HTTP
transport does not load native code, and account construction, parsing and
I105 rendering require the separate ``iroha-native`` wheel. The pure readers in
this module (class, curve, key, multisig policy, I105 text) and the Norito
``AccountId`` codec work on bytes that owner already admitted; every SDK site
that writes or reads an ``AccountId`` by hand calls them
(``specs/account_id_commitment.md`` section 6.7).

An ``AccountId`` is the 50-byte commitment of ``account_id_commitment.py``: it
carries no key or policy, so this module reads only its class and curve, binds
a carried key by recomputing the ID, and writes the Norito ``AccountId`` as the
50 bytes of one byte string.
"""
from __future__ import annotations

from typing import Optional, Tuple

from .account_id_commitment import (
    AccountIdBytes,
    AccountIdClass,
    AccountIdCommitmentError,
    AccountIdCommitmentInputError,
    algorithm_of_curve_id,
)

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
    """Admit one canonical 50-byte account ID through the Rust owner."""
    if not isinstance(canonical, bytes):
        raise TypeError("canonical account-address bytes must be bytes")
    _native_account_codec()._validate_account_address_v1(canonical)


def encode_i105_account_id(canonical: bytes, discriminant: int) -> str:
    """Render an admitted account ID with its exact canonical I105 sentinel."""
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
    """Admit an exact canonical I105 identity and return its 50 ID bytes."""
    return decode_i105_account_id(encoded, expected_discriminant=expected_discriminant)


# --- Structural readers over admitted canonical bytes -------------------------------
#
# An account ID is the 50-byte commitment of specs/account_id_commitment.md section
# 2: a header byte, a curve byte and a 48-byte digest. It carries no key and no
# policy; a carried key is bound by recomputing the ID from it.

ACCOUNT_CLASS_SINGLE_KEY = int(AccountIdClass.SINGLE_KEY)
ACCOUNT_CLASS_MULTISIG = int(AccountIdClass.MULTISIG)
ACCOUNT_CLASS_PROTOCOL = int(AccountIdClass.PROTOCOL)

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


class AccountIdLayoutError(ValueError):
    """The bytes are not one well-formed account ID (section 2.3).

    ``code`` is the parser's stable ``ERR_*`` code.
    """

    def __init__(self, message: str, code: str = "ERR_INVALID_LENGTH") -> None:
        super().__init__(message)
        self.code = code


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


def _parsed(canonical: bytes) -> AccountIdBytes:
    if not isinstance(canonical, (bytes, bytearray, memoryview)):
        raise TypeError("canonical account-ID bytes must be bytes")
    try:
        return AccountIdBytes.parse(bytes(canonical))
    except AccountIdCommitmentError as error:
        raise AccountIdLayoutError(str(error), error.code) from error


def account_id_class(canonical: bytes) -> int:
    """``ACCOUNT_CLASS_SINGLE_KEY``, ``ACCOUNT_CLASS_MULTISIG`` or ``ACCOUNT_CLASS_PROTOCOL``.

    The whole ID is parsed (section 2.3), so any malformed input is refused.
    """

    return int(_parsed(canonical).account_class)


def account_id_is_single_key(canonical: bytes) -> bool:
    """Whether the account is controlled by one key (the Rust ``AccountClass::SingleKey``)."""

    return account_id_class(canonical) == ACCOUNT_CLASS_SINGLE_KEY


def single_key_account_curve(canonical: bytes) -> int:
    """The clear curve byte of a single-key account ID.

    Raises :class:`AccountIdLayoutError` for any other account.
    """

    parsed = _parsed(canonical)
    if parsed.account_class != AccountIdClass.SINGLE_KEY or parsed.curve_id is None:
        raise AccountIdLayoutError("account id is not single-key", "ERR_UNEXPECTED_ACCOUNT_CLASS")
    return parsed.curve_id


def account_id_binds_single_key(canonical: bytes, curve: int, public_key: bytes) -> bool:
    """Whether one key of ``curve`` controls the account.

    This is Rust ``AccountId::new(key) == account``: the ID recomputed from the
    key equals the given bytes. Step W4 and every carried-key check use it
    (``specs/account_id_commitment.md`` sections 5.3 and 6.2). Any input that is
    not exactly that ID is ``False``; admitting the key is the caller's.
    """

    algorithm = (
        algorithm_of_curve_id(curve)
        if isinstance(curve, int) and not isinstance(curve, bool)
        else None
    )
    if algorithm is None or not isinstance(canonical, (bytes, bytearray, memoryview)):
        return False
    try:
        bound = AccountIdBytes.single_key(algorithm, bytes(public_key))
    except (AccountIdCommitmentError, AccountIdCommitmentInputError, TypeError):
        return False
    return bound.bytes == bytes(canonical)


# --- Norito ``AccountId`` -----------------------------------------------------------
#
# The payload of a ``Vec<u8>`` holding the 50 ID bytes (section 2.3): in both minor-0
# layouts an 8-byte little-endian count of 50, then the bytes. A containing value
# frames it like any other child (its per-value length prefix comes first).


def encode_account_id_norito(canonical: bytes) -> bytes:
    """The Norito encoding of the Rust ``AccountId`` with these canonical bytes."""

    data = _parsed(canonical).bytes
    return len(data).to_bytes(8, "little") + data


def decode_account_id_norito(payload: bytes) -> bytes:
    """Canonical account-ID bytes of a Norito ``AccountId``; the whole input is read.

    The counted bytes go to the section 2.3 parser, so any count other than 50
    gets the parser's error for those bytes. There is no other form.
    """

    if not isinstance(payload, (bytes, bytearray, memoryview)):
        raise TypeError("Norito AccountId payload must be bytes")
    data = bytes(payload)
    if len(data) < 8:
        raise AccountIdLayoutError("Norito AccountId count is truncated", "ERR_INVALID_LENGTH")
    count = int.from_bytes(data[:8], "little")
    if count != len(data) - 8:
        raise AccountIdLayoutError(
            "Norito AccountId count does not match its bytes", "ERR_INVALID_LENGTH"
        )
    return _parsed(data[8:]).bytes
