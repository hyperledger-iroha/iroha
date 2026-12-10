"""Canonical account identities admitted exclusively by the Rust native owner.

Anonymous HTTP transport does not load native code. Account construction,
parsing, and controller inspection require the separate ``iroha-native`` wheel.
"""
from __future__ import annotations

from typing import Optional, Tuple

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
            "account identities require the installed ABI-33 iroha-native wheel"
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
