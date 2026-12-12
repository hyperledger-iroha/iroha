"""The transaction authority witness (``specs/account_id_commitment.md`` section 5.2).

The controller as algorithm-tagged key bytes, carried as the fourth and last field
of a ``SignedTransaction``. This module is the Python SDK's one codec for it. It
loads no native code and decodes no key: decoding checks the framing and the
``Algorithm`` wire tag only, as Rust's derived decoder does, and
:func:`check_authority_witness_structure` is step W3 (section 5.3). Binding a
witness to an account (step W4) is the account-ID owner's
(:func:`iroha_torii_client._account_id.account_id_binds_single_key`).

Layout (``norito.md`` "Derived Record Layout"; the SDK reads and writes only the
default compact-length layout, it has no dense signed-transaction path):
``Single`` is variant 0 and ``Multisig`` variant 1, a little-endian ``u32``; every
record field is framed with a compact length; ``algorithm`` is the
``iroha_crypto::Algorithm`` wire tag as a little-endian ``u32`` in its field;
``key`` is a ``Vec<u8>``, a ``u64`` count then the raw bytes; the member count is a
``u64``; ``version`` is one byte and ``threshold`` and ``weight`` are
little-endian ``u16``.
"""

from __future__ import annotations

from dataclasses import dataclass
from typing import Any, Dict, Mapping, Sequence, Tuple, Union

from .account_id_commitment import (
    AccountIdCommitmentInputError,
    AccountIdCommitmentMember,
    account_curve_id,
    algorithm_of_curve_id,
    multisig_preimage,
)
from ._account_id import (
    AccountIdLayoutError,
    account_curve_for_wire_tag,
    account_curve_wire_tag,
)
from ._public_key_multihash import _PUBLIC_KEY_SHAPES, decode_canonical_public_key_multihash

# Largest structurally valid public-key payload (Rust ``MAX_PUBLIC_KEY_PAYLOAD_BYTES``).
MAX_WITNESS_PUBLIC_KEY_BYTES = 2 + 0xFFFF // 8 + 65

# Largest encoding of a single-key witness that passes step W3, with the compact
# length that frames it as a record field: field prefix (3), variant tag (4),
# framed algorithm (1 + 4), key field prefix (3), key count (8) and the key.
MAX_SINGLE_AUTHORITY_WITNESS_FIELD_BYTES = 3 + 4 + 5 + 3 + 8 + MAX_WITNESS_PUBLIC_KEY_BYTES

MALFORMED = "malformed_witness"
"""Framing, variant tag, algorithm tag or a trailing byte."""
MALFORMED_KEY = "malformed_key"
"""A key outside its algorithm's structural envelope (``MalformedKey``)."""
POLICY = "policy"
"""A multisig shape rule (``Policy``)."""


class AuthorityWitnessError(ValueError):
    """A witness that is not well framed or fails step W3; ``code`` names which."""

    def __init__(self, code: str, message: str) -> None:
        super().__init__(message)
        self.code = code


@dataclass(frozen=True)
class SingleAuthorityWitness:
    """``AuthorityWitness::Single``: one key of ``algorithm`` (a canonical algorithm name)."""

    algorithm: str
    public_key: bytes

    def __post_init__(self) -> None:
        _wire_tag_of(self.algorithm, "algorithm")
        object.__setattr__(self, "public_key", _require_bytes(self.public_key, "public_key"))


@dataclass(frozen=True)
class AuthorityWitnessMember:
    """One multisig member, in the order the witness carries it."""

    algorithm: str
    public_key: bytes
    weight: int

    def __post_init__(self) -> None:
        _wire_tag_of(self.algorithm, "member.algorithm")
        object.__setattr__(self, "public_key", _require_bytes(self.public_key, "member.public_key"))
        _require_uint(self.weight, "member.weight", 0xFFFF)


@dataclass(frozen=True)
class MultisigAuthorityWitness:
    """``AuthorityWitness::Multisig``: the policy, members in the order given."""

    version: int
    threshold: int
    members: Tuple[AuthorityWitnessMember, ...]

    def __post_init__(self) -> None:
        _require_uint(self.version, "version", 0xFF)
        _require_uint(self.threshold, "threshold", 0xFFFF)
        members = tuple(self.members)
        for member in members:
            if not isinstance(member, AuthorityWitnessMember):
                raise TypeError("members must be AuthorityWitnessMember values")
        object.__setattr__(self, "members", members)


AuthorityWitness = Union[SingleAuthorityWitness, MultisigAuthorityWitness]


def _require_bytes(value: object, name: str) -> bytes:
    if not isinstance(value, (bytes, bytearray, memoryview)):
        raise TypeError(f"{name} must be bytes")
    return bytes(value)


def _require_uint(value: object, name: str, maximum: int) -> int:
    if isinstance(value, bool) or not isinstance(value, int) or not 0 <= value <= maximum:
        raise TypeError(f"{name} must be an integer from 0 to {maximum}")
    return value


def _wire_tag_of(algorithm: object, name: str) -> int:
    curve = account_curve_id(algorithm) if isinstance(algorithm, str) else None
    if curve is None:
        raise TypeError(f"{name} is not a supported algorithm")
    return account_curve_wire_tag(curve)


def _algorithm_of_wire_tag(tag: int) -> Union[str, None]:
    try:
        return algorithm_of_curve_id(account_curve_for_wire_tag(tag))
    except AccountIdLayoutError:
        return None


def _compact_length(value: int) -> bytes:
    out = bytearray()
    while True:
        byte = value & 0x7F
        value >>= 7
        if value:
            byte |= 0x80
        out.append(byte)
        if not value:
            return bytes(out)


def _field(payload: bytes) -> bytes:
    return _compact_length(len(payload)) + payload


def _encode_key(public_key: bytes) -> bytes:
    return _field(len(public_key).to_bytes(8, "little") + public_key)


def _encode_algorithm(algorithm: str) -> bytes:
    return _field(_wire_tag_of(algorithm, "algorithm").to_bytes(4, "little"))


def encode_authority_witness(witness: AuthorityWitness) -> bytes:
    """The bare Norito payload of a witness that passes step W3.

    A witness that does not is refused: the SDK writes no witness admission would refuse.
    """

    check_authority_witness_structure(witness)
    if isinstance(witness, SingleAuthorityWitness):
        return (0).to_bytes(4, "little") + _encode_algorithm(witness.algorithm) + _encode_key(
            witness.public_key
        )
    members = len(witness.members).to_bytes(8, "little") + b"".join(
        _field(
            _encode_algorithm(member.algorithm)
            + _encode_key(member.public_key)
            + _field(member.weight.to_bytes(2, "little"))
        )
        for member in witness.members
    )
    record = (
        _field(bytes((witness.version,)))
        + _field(witness.threshold.to_bytes(2, "little"))
        + _field(members)
    )
    return (1).to_bytes(4, "little") + _field(record)


class _Reader:
    def __init__(self, data: bytes, context: str) -> None:
        self.data = data
        self.context = context
        self.offset = 0

    def fail(self, message: str) -> AuthorityWitnessError:
        return AuthorityWitnessError(MALFORMED, f"{self.context}{message}")

    def take(self, count: int, what: str) -> bytes:
        if count < 0 or self.offset + count > len(self.data):
            raise self.fail(f".{what} is truncated")
        chunk = self.data[self.offset : self.offset + count]
        self.offset += count
        return chunk

    def compact_length(self, what: str) -> int:
        start = self.offset
        value = shift = 0
        for _ in range(10):
            byte = self.take(1, what)[0]
            value |= (byte & 0x7F) << shift
            if not byte & 0x80:
                if _compact_length(value) != self.data[start : self.offset]:
                    raise self.fail(f".{what} is not a shortest varint")
                return value
            shift += 7
        raise self.fail(f".{what} is not a varint")

    def u32(self, what: str) -> int:
        return int.from_bytes(self.take(4, what), "little")

    def u64(self, what: str) -> int:
        return int.from_bytes(self.take(8, what), "little")

    def field(self, what: str) -> "_Reader":
        return _Reader(self.take(self.compact_length(f"{what}.length"), what), f"{self.context}.{what}")

    def end(self) -> None:
        if self.offset != len(self.data):
            raise self.fail(f" has {len(self.data) - self.offset} trailing bytes")


def _read_algorithm(reader: _Reader) -> str:
    inner = reader.field("algorithm")
    tag = inner.u32("tag")
    inner.end()
    algorithm = _algorithm_of_wire_tag(tag)
    if algorithm is None:
        raise reader.fail(f".algorithm has unknown wire tag {tag}")
    return algorithm


def _read_key(reader: _Reader) -> bytes:
    inner = reader.field("key")
    key = inner.take(inner.u64("count"), "bytes")
    inner.end()
    return key


def _read_fixed(reader: _Reader, what: str, width: int) -> int:
    inner = reader.field(what)
    value = int.from_bytes(inner.take(width, "value"), "little")
    inner.end()
    return value


def decode_authority_witness(data: bytes, *, context: str = "authority witness") -> AuthorityWitness:
    """Decode one complete bare witness payload.

    Like Rust's derived decoder it checks the framing and the algorithm wire tag and
    validates no key and no policy shape; run :func:`check_authority_witness_structure`
    (step W3) on the result.
    """

    reader = _Reader(_require_bytes(data, context), context)
    variant = reader.u32("variant")
    witness: AuthorityWitness
    if variant == 0:
        algorithm = _read_algorithm(reader)
        witness = SingleAuthorityWitness(algorithm, _read_key(reader))
    elif variant == 1:
        record = reader.field("policy")
        version = _read_fixed(record, "version", 1)
        threshold = _read_fixed(record, "threshold", 2)
        sequence = record.field("members")
        total = sequence.u64("count")
        # A member field takes more than 8 bytes; refuse an impossible count before
        # reading any member.
        if total > (len(sequence.data) - sequence.offset) // 8:
            raise reader.fail(".members count exceeds its bytes")
        members = []
        for index in range(total):
            entry = sequence.field(f"members[{index}]")
            member_algorithm = _read_algorithm(entry)
            public_key = _read_key(entry)
            weight = _read_fixed(entry, "weight", 2)
            entry.end()
            members.append(AuthorityWitnessMember(member_algorithm, public_key, weight))
        sequence.end()
        record.end()
        witness = MultisigAuthorityWitness(version, threshold, tuple(members))
    else:
        raise reader.fail(f" has unknown variant {variant}")
    reader.end()
    return witness


_FIXED_KEY_LENGTHS = {
    "ed25519": 32,
    "secp256k1": 33,
    "ml-dsa": 1952,
    "ml-dsa-87": 2592,
    "bls_normal": 48,
    "bls_small": 96,
    "gost3410-2012-256-paramset-a": 64,
    "gost3410-2012-256-paramset-b": 64,
    "gost3410-2012-256-paramset-c": 64,
    "gost3410-2012-512-paramset-a": 128,
    "gost3410-2012-512-paramset-b": 128,
}


def is_structurally_valid_public_key(algorithm: str, public_key: bytes) -> bool:
    """``iroha_crypto::validate_public_key_structure``: the key's structural envelope.

    It decodes nothing: exact length and non-zero material for every fixed-length
    algorithm, the secp256k1 compression prefix, the Aigis-Sig2-SM3 envelope, and for
    SM2 the identifier length prefix, the UTF-8 identifier, the total length and the
    SEC1 tag.
    """

    key = bytes(public_key)
    fixed = _FIXED_KEY_LENGTHS.get(algorithm)
    if fixed is not None:
        if len(key) != fixed or not any(key):
            return False
        return algorithm != "secp256k1" or key[0] in (0x02, 0x03)
    if algorithm == "aigis-sig2-sm3":
        coefficients = key[32:]
        return len(key) == 1312 and all(value <= 236 for value in coefficients) and any(coefficients)
    if algorithm == "sm2":
        if len(key) < 2:
            return False
        distid_length = int.from_bytes(key[:2], "big")
        if (
            distid_length > 0xFFFF // 8
            or len(key) != 2 + distid_length + 65
            or key[2 + distid_length] != 0x04
        ):
            return False
        try:
            key[2 : 2 + distid_length].decode("utf-8", errors="strict")
        except UnicodeDecodeError:
            return False
        return True
    return False


def check_authority_witness_structure(witness: AuthorityWitness) -> None:
    """Step W3 (section 5.3).

    A single key passes its algorithm's structural envelope; a multisig witness passes
    the commitment's shape rules (version 1, 1 to 65,535 members strictly increasing in
    canonical order, non-zero weights, a non-zero threshold at most the total weight,
    keys of at most 65,535 bytes), then every member key passes its envelope. Raises
    :class:`AuthorityWitnessError` with code ``malformed_key`` or ``policy``.
    """

    if isinstance(witness, SingleAuthorityWitness):
        if not is_structurally_valid_public_key(witness.algorithm, witness.public_key):
            raise AuthorityWitnessError(
                MALFORMED_KEY,
                f"authority witness key is not a structurally valid {witness.algorithm} key",
            )
        return
    if not isinstance(witness, MultisigAuthorityWitness):
        raise TypeError("authority witness must be a single or multisig witness")
    try:
        multisig_preimage(
            witness.version,
            witness.threshold,
            [
                AccountIdCommitmentMember(member.algorithm, member.public_key, member.weight)
                for member in witness.members
            ],
        )
    except AccountIdCommitmentInputError as error:
        raise AuthorityWitnessError(POLICY, f"authority witness policy: {error}") from error
    for index, member in enumerate(witness.members):
        if not is_structurally_valid_public_key(member.algorithm, member.public_key):
            raise AuthorityWitnessError(
                MALFORMED_KEY,
                f"authority witness member {index} key is not a structurally valid "
                f"{member.algorithm} key",
            )


def single_authority_witness(algorithm: str, public_key: bytes) -> SingleAuthorityWitness:
    """A single-key witness."""

    return SingleAuthorityWitness(algorithm, public_key)


def multisig_authority_witness(
    version: int, threshold: int, members: Sequence[AuthorityWitnessMember]
) -> MultisigAuthorityWitness:
    """A multisig witness, members in the order given."""

    return MultisigAuthorityWitness(version, threshold, tuple(members))


# ``PublicKey`` multihash code of each ``Algorithm`` wire tag.
_MULTICODEC_BY_WIRE_TAG = {
    wire_tag: code for code, (wire_tag, _length) in _PUBLIC_KEY_SHAPES.items()
}


def _multihash_varint(value: int) -> bytes:
    out = bytearray()
    while True:
        byte = value & 0x7F
        value >>= 7
        if value:
            out.append(byte | 0x80)
        else:
            out.append(byte)
            return bytes(out)


def _public_key_text(algorithm: str, public_key: bytes) -> str:
    """A key in the canonical ``PublicKey`` multihash spelling: lowercase header, uppercase payload."""

    code = _MULTICODEC_BY_WIRE_TAG[_wire_tag_of(algorithm, "algorithm")]
    header = _multihash_varint(code) + _multihash_varint(len(public_key))
    return header.hex() + public_key.hex().upper()


def authority_witness_json(witness: AuthorityWitness) -> Dict[str, Any]:
    """The JSON form of a witness that passes step W3 (section 11 item 10).

    It is the ``AccountController`` JSON: ``{"kind": "Single", "payload": "<key>"}`` or
    ``{"kind": "Multisig", "payload": {"version", "threshold", "members": [{"public_key",
    "weight"}]}}``, members in the witness's order and each key in the canonical
    ``PublicKey`` multihash spelling. A fee quote request names the witness this way.
    """

    check_authority_witness_structure(witness)
    if isinstance(witness, SingleAuthorityWitness):
        return {"kind": "Single", "payload": _public_key_text(witness.algorithm, witness.public_key)}
    return {
        "kind": "Multisig",
        "payload": {
            "version": witness.version,
            "threshold": witness.threshold,
            "members": [
                {"public_key": _public_key_text(member.algorithm, member.public_key), "weight": member.weight}
                for member in witness.members
            ],
        },
    }


def _closed_json_object(value: object, keys: Tuple[str, ...], context: str) -> Mapping[str, Any]:
    if not isinstance(value, Mapping) or set(value) != set(keys) or len(value) != len(keys):
        raise TypeError(f"{context} must be an object with exactly {', '.join(keys)}")
    return value


def _parse_public_key_text(value: object, context: str) -> Tuple[str, bytes]:
    _literal, (wire_tag, public_key) = decode_canonical_public_key_multihash(value, context)
    algorithm = _algorithm_of_wire_tag(wire_tag)
    if algorithm is None:
        raise TypeError(f"{context} has an unsupported public-key algorithm")
    return algorithm, public_key


def normalize_authority_witness_json(
    value: object, context: str = "authority witness"
) -> Dict[str, Any]:
    """Read a witness from its JSON form, or take a witness value, and require step W3.

    A request never names a witness admission would refuse. Returns the canonical JSON
    form; raises ``TypeError`` or :class:`AuthorityWitnessError` naming ``context``.
    """

    try:
        if isinstance(value, (SingleAuthorityWitness, MultisigAuthorityWitness)):
            return authority_witness_json(value)
        record = _closed_json_object(value, ("kind", "payload"), context)
        if record["kind"] == "Single":
            witness: AuthorityWitness = SingleAuthorityWitness(
                *_parse_public_key_text(record["payload"], f"{context}.payload")
            )
        elif record["kind"] == "Multisig":
            policy = _closed_json_object(
                record["payload"], ("version", "threshold", "members"), f"{context}.payload"
            )
            members = policy["members"]
            if not isinstance(members, list):
                raise TypeError(f"{context}.payload.members must be an array")
            parsed = []
            for index, entry in enumerate(members):
                label = f"{context}.payload.members[{index}]"
                member = _closed_json_object(entry, ("public_key", "weight"), label)
                algorithm, public_key = _parse_public_key_text(member["public_key"], f"{label}.public_key")
                parsed.append(AuthorityWitnessMember(algorithm, public_key, member["weight"]))
            witness = MultisigAuthorityWitness(policy["version"], policy["threshold"], tuple(parsed))
        else:
            raise TypeError(f"{context}.kind must be Single or Multisig")
        return authority_witness_json(witness)
    except AuthorityWitnessError as error:
        raise AuthorityWitnessError(error.code, f"{context}: {error}") from error
    except TypeError as error:
        if str(error).startswith(context):
            raise
        raise TypeError(f"{context}: {error}") from error
