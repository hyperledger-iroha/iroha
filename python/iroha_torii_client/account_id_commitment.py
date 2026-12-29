"""Account ID commitments (``specs/account_id_commitment.md``).

Every account ID is the fixed 50 bytes ``header · curve_id · BLAKE2b-384(preimage)``
with personalization ``iroha:acct:id:v1``. This module computes the single-key,
multisig and protocol preimages and IDs, parses IDs with the section 2.3 checks
and reads and writes their canonical hex and I105 forms. It uses the standard
library only.

TODO(account-id cutover): nothing uses this module yet and the package does not
export it. ``_account_id`` still admits the embedded-controller layout through
the native owner, with no resource bound; the
coordinated cutover (native bridge ABI 34) moves account IDs to
``AccountIdBytes`` and its section 2.4 text rules in the single codec.
"""
from __future__ import annotations

import builtins
import hashlib
from dataclasses import dataclass
from enum import IntEnum
from functools import total_ordering
from itertools import pairwise
from typing import Iterable, List, Optional, Sequence, Tuple, cast

ACCOUNT_ID_LENGTH = 50
DIGEST_LENGTH = 48
MULTISIG_POLICY_VERSION = 1
PERSONALIZATION = b"iroha:acct:id:v1"
# The most symbols an I105 payload (the text after its sentinel) may have (section 2.4).
MAX_I105_PAYLOAD_SYMBOLS = 16_384

_NORM_VERSION = 2
_MAX_U16 = 0xFFFF

# Spec section 3.2, by canonical algorithm name. Never the ``PublicKey`` wire tag.
_CURVE_IDS: Tuple[Tuple[str, int], ...] = (
    ("ed25519", 0x01),
    ("ml-dsa", 0x02),
    ("bls_normal", 0x03),
    ("secp256k1", 0x04),
    ("bls_small", 0x05),
    ("gost3410-2012-256-paramset-a", 0x0A),
    ("gost3410-2012-256-paramset-b", 0x0B),
    ("gost3410-2012-256-paramset-c", 0x0C),
    ("gost3410-2012-512-paramset-a", 0x0D),
    ("gost3410-2012-512-paramset-b", 0x0E),
    ("sm2", 0x0F),
    ("ml-dsa-87", 0x10),
    ("aigis-sig2-sm3", 0x11),
)
_CURVE_ID_BY_ALGORITHM = dict(_CURVE_IDS)
_ALGORITHM_BY_CURVE_ID = {curve: name for name, curve in _CURVE_IDS}


class AccountIdClass(IntEnum):
    """The class an account ID header names (spec section 2.2)."""

    SINGLE_KEY = 0
    MULTISIG = 1
    PROTOCOL = 2

    @property
    def header(self) -> int:
        """The only valid header byte of this class."""

        return (int(self) << 3) | (_NORM_VERSION << 1)


class AccountIdCommitmentError(ValueError):
    """Rejection of account ID bytes or text with a stable ``ERR_*`` code."""

    def __init__(self, code: str, message: str) -> None:
        super().__init__(message)
        self.code = code


class AccountIdCommitmentInputError(ValueError):
    """A controller the commitment refuses (framing and policy-shape rules only).

    ``reason`` is one of ``UnknownAlgorithm``, ``KeyTooLong``,
    ``UnsupportedPolicyVersion``, ``MemberCount``, ``ZeroWeight``,
    ``ZeroThreshold``, ``ThresholdAboveTotalWeight`` and
    ``NonCanonicalMemberOrder``.
    """

    def __init__(self, reason: str, message: str) -> None:
        super().__init__(message)
        self.reason = reason


@dataclass(frozen=True)
class AccountIdCommitmentMember:
    """One multisig member as the account commitment hashes it.

    ``public_key`` is the key payload without its algorithm tag (the algorithm's
    canonical public-key bytes).
    """

    algorithm: str
    public_key: bytes
    weight: int

    def __post_init__(self) -> None:
        _require_curve_id(self.algorithm)
        key = _require_bytes(self.public_key, "public_key")
        if len(key) > _MAX_U16:
            raise AccountIdCommitmentInputError("KeyTooLong", "member key exceeds 65535 bytes")
        if isinstance(self.weight, bool) or not isinstance(self.weight, int):
            raise TypeError("member weight must be an integer")
        if not 0 <= self.weight <= _MAX_U16:
            raise ValueError("member weight must be from 0 to 65535")
        if self.weight == 0:
            raise AccountIdCommitmentInputError("ZeroWeight", "member weight is zero")
        object.__setattr__(self, "public_key", key)


def account_curve_id(algorithm: str) -> Optional[int]:
    """The account curve identifier of a canonical algorithm name, else ``None``."""

    return _CURVE_ID_BY_ALGORITHM.get(algorithm)


def algorithm_of_curve_id(curve_id: int) -> Optional[str]:
    """The canonical algorithm name of an assigned account curve identifier, else ``None``."""

    return _ALGORITHM_BY_CURVE_ID.get(curve_id)


def account_id_digest(preimage: bytes) -> bytes:
    """The 48-byte commitment digest of ``preimage``: unkeyed BLAKE2b, zero salt."""

    data = _require_bytes(preimage, "preimage")
    return hashlib.blake2b(data, digest_size=DIGEST_LENGTH, person=PERSONALIZATION).digest()


def single_key_preimage(algorithm: str, public_key: bytes) -> bytes:
    """The preimage of a single-key ID.

    The header ``0x04``, then the single-key controller payload with the account
    curve identifier. The key bytes are hashed, not decoded.
    """

    curve = _require_curve_id(algorithm)
    key = _require_bytes(public_key, "public_key")
    if len(key) > _MAX_U16:
        raise AccountIdCommitmentInputError("KeyTooLong", "public key exceeds 65535 bytes")
    header = AccountIdClass.SINGLE_KEY.header
    if len(key) <= 0xFF:
        prefix = bytes((header, 0x00, curve, len(key)))
    else:
        prefix = bytes((header, 0x02, curve)) + len(key).to_bytes(2, "big")
    return prefix + key


def multisig_preimage(
    version: int, threshold: int, members: Sequence[AccountIdCommitmentMember]
) -> bytes:
    """The preimage of a multisig ID over ``members`` in the order given.

    The policy must pass the shape rules of
    ``MultisigPolicy::validate_canonical_members``: version 1, 1 to 65,535
    members strictly increasing in ``canonical_members`` order (so no key
    repeats), non-zero weights and a threshold from 1 to the total weight.
    Members out of canonical order are refused, so no ID is ever computed over a
    non-canonical member list.
    """

    if version != MULTISIG_POLICY_VERSION:
        raise AccountIdCommitmentInputError(
            "UnsupportedPolicyVersion", f"unsupported multisig policy version {version!r}"
        )
    members = list(members)
    if not 1 <= len(members) <= _MAX_U16:
        raise AccountIdCommitmentInputError("MemberCount", "multisig needs 1 to 65535 members")
    for member in members:
        if not isinstance(member, AccountIdCommitmentMember):
            raise TypeError("multisig members must be AccountIdCommitmentMember values")
    for previous, member in pairwise(members):
        if _member_key(previous) >= _member_key(member):
            raise AccountIdCommitmentInputError(
                "NonCanonicalMemberOrder",
                "multisig members must be strictly increasing in canonical order",
            )
    if isinstance(threshold, bool) or not isinstance(threshold, int):
        raise TypeError("threshold must be an integer")
    if not 0 <= threshold <= _MAX_U16:
        raise ValueError("threshold must be from 0 to 65535")
    if threshold == 0:
        raise AccountIdCommitmentInputError("ZeroThreshold", "multisig threshold is zero")
    if threshold > sum(member.weight for member in members):
        raise AccountIdCommitmentInputError(
            "ThresholdAboveTotalWeight", "multisig threshold exceeds the total weight"
        )
    out = bytearray((AccountIdClass.MULTISIG.header, 0x01, version))
    out += threshold.to_bytes(2, "big") + len(members).to_bytes(2, "big")
    for member in members:
        out.append(_CURVE_ID_BY_ALGORITHM[member.algorithm])
        out += member.weight.to_bytes(2, "big") + len(member.public_key).to_bytes(2, "big")
        out += member.public_key
    return bytes(out)


def protocol_preimage(domain: bytes, fields: Iterable[bytes]) -> bytes:
    """The preimage of a protocol ID.

    The header ``0x14``, the framed ``domain``, the field count and the framed
    ``fields``, where a frame is ``len:u64 BE · bytes``. ``domain`` must be one of
    the versioned constants of the data model's protocol-domain registry.
    """

    framed = [_frame(_require_bytes(domain, "domain"))]
    field_list = [_require_bytes(field, "field") for field in fields]
    framed.append(len(field_list).to_bytes(8, "big"))
    framed.extend(_frame(field) for field in field_list)
    return bytes((AccountIdClass.PROTOCOL.header,)) + b"".join(framed)


def canonical_members(
    members: Iterable[AccountIdCommitmentMember],
) -> List[AccountIdCommitmentMember]:
    """``members`` in ``MultisigPolicy`` canonical order.

    Ascending by the algorithm's canonical name in ASCII bytes (a name sorts
    before any longer name it prefixes), then by key bytes. ``PublicKey``
    wire-tag order differs and must not be used.
    """

    return sorted(members, key=_member_key)


@total_ordering
class AccountIdBytes:
    """The 50 bytes of an account ID (spec section 2.2), accepted by the section 2.3 parser.

    Ordering is the lexicographic order of the bytes: single-key IDs sort before
    multisig IDs, which sort before protocol IDs. Constructing an instance runs
    the parser, so every instance is a valid ID.
    """

    __slots__ = ("_bytes",)

    def __init__(self, data: bytes) -> None:
        self._bytes = _parse(_require_bytes(data, "data"))

    @classmethod
    def parse(cls, data: bytes) -> "AccountIdBytes":
        """Parse exactly one ID (section 2.3).

        Checks, in order: empty input; the header's extension bit, class, version
        and normalization version; the length; the curve byte. Nothing else is
        read: any non-zero curve byte of a single-key ID parses.
        """

        return cls(data)

    @classmethod
    def single_key(cls, algorithm: str, public_key: bytes) -> "AccountIdBytes":
        """The ID of the single key ``public_key`` of the canonical ``algorithm`` name."""

        preimage = single_key_preimage(algorithm, public_key)
        return cls._assemble(AccountIdClass.SINGLE_KEY, _CURVE_ID_BY_ALGORITHM[algorithm], preimage)

    @classmethod
    def multisig(
        cls, version: int, threshold: int, members: Sequence[AccountIdCommitmentMember]
    ) -> "AccountIdBytes":
        """The ID of a multisig policy; ``members`` must be in canonical order."""

        return cls._assemble(AccountIdClass.MULTISIG, 0, multisig_preimage(version, threshold, members))

    @classmethod
    def protocol(cls, domain: bytes, fields: Iterable[bytes]) -> "AccountIdBytes":
        """The protocol ID derived from a registry ``domain`` and its ``fields``."""

        return cls._assemble(AccountIdClass.PROTOCOL, 0, protocol_preimage(domain, fields))

    @classmethod
    def from_canonical_hex(cls, text: str) -> "AccountIdBytes":
        """Parse the canonical hex form (``0x`` and lowercase hex), then the bytes.

        Only a form of exactly 100 digits is decoded; any other digit count gives
        the parser's error for that many bytes: empty input, then the header
        byte, then the length.
        """

        if not isinstance(text, str):
            raise TypeError("account ID hex must be a string")
        digits = text[2:]
        if (
            not text.startswith("0x")
            or len(digits) % 2 != 0
            or any(digit not in "0123456789abcdef" for digit in digits)
        ):
            raise AccountIdCommitmentError(
                "ERR_INVALID_HEX_ADDRESS",
                "account ID hex must be 0x followed by an even number of lowercase hex digits",
            )
        if len(digits) != 2 * ACCOUNT_ID_LENGTH:
            if not digits:
                raise AccountIdCommitmentError("ERR_INVALID_LENGTH", "account ID is empty")
            _header_class(int(digits[:2], 16))
            raise AccountIdCommitmentError(
                "ERR_INVALID_LENGTH",
                f"account ID has {len(digits) // 2} bytes, expected {ACCOUNT_ID_LENGTH}",
            )
        return cls(bytes.fromhex(digits))

    @classmethod
    def from_i105(cls, literal: str) -> Tuple[int, "AccountIdBytes"]:
        """Parse an I105 literal under the chain sentinel it carries (section 2.4).

        Returns the chain discriminant and the ID. A numeric sentinel
        (``n<decimal>``) is read with each canonical sentinel of one to five
        digits. Every reading whose payload is no longer than an ID literal's (66
        symbols) is converted to bytes; of the longer readings only the first
        that passes the alphabet and length checks is. Two readings that both
        give an ID are refused with ``ERR_UNSUPPORTED_ADDRESS_FORMAT``.

        Errors: the text errors of section 2.4 (resource bound, alphabet,
        length, checksum, sentinel) or the parser's errors for the decoded
        bytes. For a numeric sentinel, the first parser error of a converted
        reading, else the first reading's text error.
        """

        if not isinstance(literal, str):
            raise TypeError("I105 literal must be a string")
        return _decode_i105(literal, None)

    @classmethod
    def from_i105_for_discriminant(cls, literal: str, expected: int) -> "AccountIdBytes":
        """Parse an I105 literal that must carry the sentinel of ``expected``.

        As :meth:`from_i105`, except that for a numeric sentinel the reading
        under ``expected``, when the literal carries it, is the one long reading
        converted, and its text error is reported first. A valid literal of
        another chain is refused with ``ERR_UNEXPECTED_NETWORK_PREFIX``; the
        prefix is compared only after the literal decodes.
        """

        if not isinstance(literal, str):
            raise TypeError("I105 literal must be a string")
        _require_discriminant(expected)
        found, account_id = _decode_i105(literal, expected)
        if found != expected:
            raise AccountIdCommitmentError(
                "ERR_UNEXPECTED_NETWORK_PREFIX",
                f"expected chain discriminant {expected}, found {found}",
            )
        return account_id

    @property
    def bytes(self) -> bytes:
        """The ID bytes."""

        return self._bytes

    @property
    def account_class(self) -> AccountIdClass:
        """The class named by the header."""

        return AccountIdClass((self._bytes[0] >> 3) & 0b11)

    @property
    def curve_id(self) -> Optional[int]:
        """The curve byte of a single-key ID; ``None`` for other classes."""

        return self._bytes[1] if self.account_class is AccountIdClass.SINGLE_KEY else None

    @property
    def single_key_algorithm(self) -> Optional[str]:
        """The algorithm of a single-key ID's curve byte.

        ``None`` for other classes and for a curve byte no algorithm has (such an
        ID parses, section 2.3).
        """

        curve = self.curve_id
        return None if curve is None else _ALGORITHM_BY_CURVE_ID.get(curve)

    @property
    def digest(self) -> builtins.bytes:
        """The commitment digest, the last 48 bytes."""

        return self._bytes[2:]

    @property
    def canonical_hex(self) -> str:
        """The canonical hex form: ``0x`` and 100 lowercase hex digits."""

        return "0x" + self._bytes.hex()

    def to_i105(self, chain_discriminant: int) -> str:
        """The I105 literal for ``chain_discriminant`` (section 2.4)."""

        _require_discriminant(chain_discriminant)
        digits = _base105_digits(self._bytes) + _checksum(self._bytes)
        return _sentinel_of(chain_discriminant) + "".join(_SYMBOLS[digit] for digit in digits)

    def __eq__(self, other: object) -> bool:
        if not isinstance(other, AccountIdBytes):
            return NotImplemented
        return self._bytes == other._bytes

    def __lt__(self, other: object) -> bool:
        if not isinstance(other, AccountIdBytes):
            return NotImplemented
        return self._bytes < other._bytes

    def __hash__(self) -> int:
        return hash(self._bytes)

    def __repr__(self) -> str:
        return f"AccountIdBytes({self.canonical_hex})"

    @classmethod
    def _assemble(cls, account_class: AccountIdClass, curve: int, preimage: builtins.bytes) -> "AccountIdBytes":
        return cls(bytes((account_class.header, curve)) + account_id_digest(preimage))


def _parse(data: bytes) -> bytes:
    if not data:
        raise AccountIdCommitmentError("ERR_INVALID_LENGTH", "account ID is empty")
    account_class = _header_class(data[0])
    if len(data) != ACCOUNT_ID_LENGTH:
        raise AccountIdCommitmentError(
            "ERR_INVALID_LENGTH", f"account ID has {len(data)} bytes, expected {ACCOUNT_ID_LENGTH}"
        )
    curve = data[1]
    if (account_class is AccountIdClass.SINGLE_KEY) == (curve == 0):
        raise AccountIdCommitmentError(
            "ERR_INVALID_CURVE_BYTE",
            f"curve byte 0x{curve:02x} is invalid for a {account_class.name} account ID",
        )
    return data


# Section 2.3 steps on the header byte: extension bit, class, version, normalization version.
def _header_class(header: int) -> AccountIdClass:
    if header & 1:
        raise AccountIdCommitmentError(
            "ERR_UNEXPECTED_EXTENSION_FLAG", "account ID header sets the extension bit"
        )
    class_bits = (header >> 3) & 0b11
    if class_bits == 3:
        raise AccountIdCommitmentError("ERR_UNKNOWN_ADDRESS_CLASS", f"unknown account ID class {class_bits}")
    version = header >> 5
    if version != 0:
        raise AccountIdCommitmentError("ERR_INVALID_HEADER_VERSION", f"unsupported header version {version}")
    norm_version = (header >> 1) & 0b11
    if norm_version != _NORM_VERSION:
        raise AccountIdCommitmentError("ERR_INVALID_NORM_VERSION", f"unsupported norm version {norm_version}")
    return AccountIdClass(class_bits)


def _require_bytes(value: object, name: str) -> bytes:
    if not isinstance(value, (bytes, bytearray, memoryview)):
        raise TypeError(f"{name} must be bytes")
    return bytes(value)


def _require_curve_id(algorithm: object) -> int:
    curve = _CURVE_ID_BY_ALGORITHM.get(algorithm) if isinstance(algorithm, str) else None
    if curve is None:
        raise AccountIdCommitmentInputError("UnknownAlgorithm", f"unknown account algorithm {algorithm!r}")
    return curve


def _require_discriminant(value: object) -> None:
    if isinstance(value, bool) or not isinstance(value, int) or not 0 <= value <= _MAX_U16:
        raise ValueError("chain discriminant must be an integer from 0 to 65535")


def _member_key(member: AccountIdCommitmentMember) -> Tuple[bytes, bytes]:
    return (member.algorithm.encode("ascii"), member.public_key)


def _frame(data: bytes) -> bytes:
    return len(data).to_bytes(8, "big") + data


# I105 (section 2.4): Base58 followed by the 47 half-width katakana of the Iroha poem.
_CHECKSUM_LENGTH = 6
_SYMBOLS: Tuple[str, ...] = tuple(
    "123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz"
    "ｲﾛﾊﾆﾎﾍﾄﾁﾘﾇﾙｦﾜｶﾖﾀﾚｿﾂﾈﾅﾗﾑｳヰﾉｵｸﾔﾏｹﾌｺｴﾃｱｻｷﾕﾒﾐｼヱﾋﾓｾｽ"
)
_BASE = len(_SYMBOLS)
_SYMBOL_INDEX = {symbol: index for index, symbol in enumerate(_SYMBOLS)}
_NAMED_SENTINELS: Tuple[Tuple[str, int], ...] = (("sora", 0x02F1), ("test", 0x0171), ("dev", 0x0000))
_NUMERIC_SENTINEL_PREFIX = "n"
_MAX_NUMERIC_SENTINEL_DIGITS = 5
# The longest payload of an ID literal: 60 digits of a protocol ID and the checksum.
_LONGEST_ID_PAYLOAD_SYMBOLS = 60 + _CHECKSUM_LENGTH


def _sentinel_of(discriminant: int) -> str:
    for name, value in _NAMED_SENTINELS:
        if value == discriminant:
            return name
    return f"{_NUMERIC_SENTINEL_PREFIX}{discriminant}"


def _check_payload(payload: str) -> int:
    """The section 2.4 checks that need no base conversion, in order: the resource
    bound, the alphabet and the minimum length. Returns the symbol count."""

    symbols = len(payload)
    if symbols > MAX_I105_PAYLOAD_SYMBOLS:
        raise AccountIdCommitmentError(
            "ERR_DECODE_RESOURCE_LIMIT",
            f"I105 payload has {symbols} symbols, more than {MAX_I105_PAYLOAD_SYMBOLS}",
        )
    for symbol in payload:
        if symbol not in _SYMBOL_INDEX:
            raise AccountIdCommitmentError("ERR_INVALID_I105_CHAR", f"invalid I105 symbol {symbol!r}")
    if symbols <= _CHECKSUM_LENGTH:
        raise AccountIdCommitmentError("ERR_I105_TOO_SHORT", "I105 literal is too short")
    return symbols


def _decode_payload(payload: str) -> bytes:
    """Bytes of an I105 payload (digits, then checksum) whose checksum matches.

    The parser has not run on them yet."""

    _check_payload(payload)
    digits = [_SYMBOL_INDEX[symbol] for symbol in payload]
    data = _bytes_of_base105(digits[:-_CHECKSUM_LENGTH])
    if _checksum(data) != digits[-_CHECKSUM_LENGTH:]:
        raise AccountIdCommitmentError("ERR_CHECKSUM_MISMATCH", "I105 checksum mismatch")
    return data


def _decode_i105(literal: str, expected: Optional[int]) -> Tuple[int, AccountIdBytes]:
    """Section 2.4 decoding. For a numeric sentinel, ``expected`` selects the reading
    that is converted and reported first."""

    for name, discriminant in _NAMED_SENTINELS:
        if literal.startswith(name):
            return discriminant, AccountIdBytes(_decode_payload(literal[len(name) :]))
    if not literal.startswith(_NUMERIC_SENTINEL_PREFIX):
        raise AccountIdCommitmentError("ERR_MISSING_I105_SENTINEL", "I105 literal has no sentinel")
    return _decode_numeric_i105(literal[len(_NUMERIC_SENTINEL_PREFIX) :], expected)


# What one reading of a numeric-sentinel literal gives: ("id", AccountIdBytes), or why
# none: ("refused", error) when the parser refuses the decoded bytes, ("undecodable",
# error) when the payload does not decode, ("unread", None) for a payload longer than
# any ID literal's that was not converted.
_Reading = Tuple[str, object]


def _numeric_sentinel(rest: str, digits: int) -> Optional[Tuple[int, str]]:
    """A canonical numeric sentinel of ``digits`` decimal digits at the start of
    ``rest`` (the text after ``n``), and the payload after it."""

    text = rest[:digits]
    if len(text) != digits or any(digit not in "0123456789" for digit in text):
        return None
    discriminant = int(text)
    # A leading zero, or a named chain spelled as a number, is not canonical.
    if discriminant > _MAX_U16 or _sentinel_of(discriminant) != _NUMERIC_SENTINEL_PREFIX + text:
        return None
    return discriminant, rest[digits:]


def _decode_numeric_i105(rest: str, expected: Optional[int]) -> Tuple[int, AccountIdBytes]:
    """Read ``rest`` under each canonical sentinel of one to five digits (shortest
    first, so longest payload first) and resolve the readings.

    The resource bound is checked on every reading before any conversion. Each
    payload no longer than an ID literal's is converted. Of the longer ones only one
    is: the reading under ``expected`` when there is one, otherwise the first that
    passes the alphabet and length checks.
    """

    candidates = [
        _numeric_sentinel(rest, digits) for digits in range(1, _MAX_NUMERIC_SENTINEL_DIGITS + 1)
    ]
    checks: List[object] = []
    for candidate in candidates:
        if candidate is None:
            checks.append(None)
            continue
        try:
            checks.append(_check_payload(candidate[1]))
        except AccountIdCommitmentError as error:
            checks.append(error)
    for check in checks:
        if isinstance(check, AccountIdCommitmentError) and check.code == "ERR_DECODE_RESOURCE_LIMIT":
            raise check

    def long(index: int) -> bool:
        check = checks[index]
        return isinstance(check, int) and check > _LONGEST_ID_PAYLOAD_SYMBOLS

    indices = range(_MAX_NUMERIC_SENTINEL_DIGITS)
    preferred = next(
        (index for index, candidate in enumerate(candidates) if candidate and candidate[0] == expected),
        None,
    )
    if preferred is not None and long(preferred):
        converted_long: Optional[int] = preferred
    else:
        converted_long = next((index for index in indices if long(index)), None)

    readings: List[Optional[Tuple[int, _Reading]]] = []
    for index, candidate in enumerate(candidates):
        if candidate is None:
            readings.append(None)
            continue
        discriminant, payload = candidate
        check = checks[index]
        reading: _Reading
        if isinstance(check, AccountIdCommitmentError):
            reading = ("undecodable", check)
        elif long(index) and index != converted_long:
            reading = ("unread", None)
        else:
            try:
                data = _decode_payload(payload)
            except AccountIdCommitmentError as error:
                reading = ("undecodable", error)
            else:
                try:
                    reading = ("id", AccountIdBytes(data))
                except AccountIdCommitmentError as error:
                    reading = ("refused", error)
        readings.append((discriminant, reading))
    return _resolve_numeric_readings(readings, expected)


def _resolve_numeric_readings(
    readings: Sequence[Optional[Tuple[int, _Reading]]], expected: Optional[int]
) -> Tuple[int, AccountIdBytes]:
    """The result of a numeric-sentinel literal's readings, shortest sentinel first:
    its one ID; two IDs are ambiguous; otherwise the text error of the reading under
    ``expected``, the first parser error, the first text error."""

    present = [reading for reading in readings if reading is not None]
    decoded: Optional[Tuple[int, AccountIdBytes]] = None
    for discriminant, (kind, value) in present:
        if kind == "id":
            if decoded is not None:
                raise AccountIdCommitmentError(
                    "ERR_UNSUPPORTED_ADDRESS_FORMAT", "I105 literal reads as an ID under two sentinels"
                )
            decoded = (discriminant, cast(AccountIdBytes, value))
    if decoded is not None:
        return decoded
    preferred = next((reading for discriminant, reading in present if discriminant == expected), None)
    if preferred is not None and preferred[0] == "undecodable":
        raise _reading_error(preferred)
    for kind in ("refused", "undecodable"):
        for _, reading in present:
            if reading[0] == kind:
                raise _reading_error(reading)
    raise AccountIdCommitmentError("ERR_MISSING_I105_SENTINEL", "I105 literal has no sentinel")


def _reading_error(reading: _Reading) -> AccountIdCommitmentError:
    return cast(AccountIdCommitmentError, reading[1])


def _base105_digits(data: bytes) -> List[int]:
    zeros = len(data) - len(data.lstrip(b"\x00"))
    number = int.from_bytes(data, "big")
    digits: List[int] = []
    while number:
        number, digit = divmod(number, _BASE)
        digits.append(digit)
    return [0] * zeros + digits[::-1]


def _bytes_of_base105(digits: Sequence[int]) -> bytes:
    zeros = 0
    while zeros < len(digits) and digits[zeros] == 0:
        zeros += 1
    number = 0
    for digit in digits:
        number = number * _BASE + digit
    body = number.to_bytes((number.bit_length() + 7) // 8, "big") if number else b""
    return b"\x00" * zeros + body


# Bech32m over hrp ``snx`` and the bytes regrouped into five-bit values.
def _checksum(data: bytes) -> List[int]:
    values = [3, 3, 3, 0, 19, 14, 24]
    accumulator = 0
    bits = 0
    for byte in data:
        accumulator = ((accumulator << 8) | byte) & 0xFFF
        bits += 8
        while bits >= 5:
            bits -= 5
            values.append((accumulator >> bits) & 31)
    if bits:
        values.append((accumulator << (5 - bits)) & 31)
    values += [0] * _CHECKSUM_LENGTH
    generators = (0x3B6A57B2, 0x26508E6D, 0x1EA119FA, 0x3D4233DD, 0x2A1462B3)
    residue = 1
    for value in values:
        top = residue >> 25
        residue = ((residue & 0x1FFFFFF) << 5) ^ value
        for index, generator in enumerate(generators):
            if (top >> index) & 1:
                residue ^= generator
    residue ^= 0x2BC830A3
    return [(residue >> (5 * (_CHECKSUM_LENGTH - 1 - index))) & 31 for index in range(_CHECKSUM_LENGTH)]
