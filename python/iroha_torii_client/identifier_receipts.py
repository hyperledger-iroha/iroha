"""Canonical identifier-resolution receipt encoding and verification."""

from __future__ import annotations

import base64
import binascii
from typing import Any, Callable, Dict, Mapping, Optional, Tuple, Union

from cryptography.exceptions import InvalidSignature
from cryptography.hazmat.primitives.asymmetric.mldsa import MLDSA87PublicKey

from ._account_id import AccountIdLayoutError, encode_account_id_norito


def _require_exact_non_empty_string(value: Any, context: str) -> str:
    if not isinstance(value, str):
        raise TypeError(f"{context} must be a string")
    stripped = value.strip()
    if not stripped:
        raise ValueError(f"{context} must be a non-empty string")
    if stripped != value:
        raise ValueError(f"{context} must not contain surrounding whitespace")
    return value


_IDENTIFIER_PUBLIC_KEY_MULTICODEC = {
    0xED: "ed25519",
    0xEE: "ml-dsa",
    0x1212: "ml-dsa-87",
    0x300011: "aigis-sig2-sm3",
    0xEA: "bls_normal",
    0xE7: "secp256k1",
    0xEB: "bls_small",
    0x1200: "gost3410-2012-256-paramset-a",
    0x1201: "gost3410-2012-256-paramset-b",
    0x1202: "gost3410-2012-256-paramset-c",
    0x1203: "gost3410-2012-512-paramset-a",
    0x1204: "gost3410-2012-512-paramset-b",
    0x1306: "sm2",
}


def _identifier_compact_length(value: int) -> bytes:
    if value < 0:
        raise ValueError("Norito compact length must be non-negative")
    remaining = int(value)
    out = bytearray()
    while remaining >= 0x80:
        out.append((remaining & 0x7F) | 0x80)
        remaining >>= 7
    out.append(remaining)
    return bytes(out)


def _identifier_sized_field(payload: Union[bytes, bytearray, memoryview]) -> bytes:
    data = bytes(payload)
    return _identifier_compact_length(len(data)) + data


def _identifier_u32(value: int, context: str) -> bytes:
    integer = _identifier_unsigned_integer(value, context)
    if integer > 0xFFFF_FFFF:
        raise ValueError(f"{context} must fit in u32")
    return integer.to_bytes(4, "little")


def _identifier_u64(value: Any, context: str) -> bytes:
    integer = _identifier_unsigned_integer(value, context)
    if integer > 0xFFFF_FFFF_FFFF_FFFF:
        raise ValueError(f"{context} must fit in u64")
    return integer.to_bytes(8, "little")


def _identifier_unsigned_integer(value: Any, context: str) -> int:
    if type(value) is not int:
        raise TypeError(f"{context} must be a non-negative integer")
    if value < 0:
        raise ValueError(f"{context} must be a non-negative integer")
    return value


def _identifier_exact_string(value: Any, context: str) -> bytes:
    text = _require_exact_non_empty_string(value, context)
    data = text.encode("utf-8")
    return _identifier_compact_length(len(data)) + data


def _identifier_byte_vec(payload: Union[bytes, bytearray, memoryview]) -> bytes:
    data = bytes(payload)
    encoded = bytearray(8 + 2 * len(data))
    encoded[:8] = len(data).to_bytes(8, "little")
    encoded[8::2] = b"\x01" * len(data)
    encoded[9::2] = data
    return bytes(encoded)


def _identifier_raw_byte_vec(payload: Union[bytes, bytearray, memoryview]) -> bytes:
    data = bytes(payload)
    return len(data).to_bytes(8, "little") + data


def _identifier_policy_id_payload(raw: Any) -> bytes:
    value = _require_exact_non_empty_string(raw, "payload.policy_id")
    parts = value.split("#", 1)
    if len(parts) != 2 or not parts[0] or not parts[1]:
        raise ValueError("payload.policy_id must use kind#rule")
    if parts[0].strip() != parts[0]:
        raise ValueError("payload.policy_id.kind must not contain surrounding whitespace")
    if parts[1].strip() != parts[1]:
        raise ValueError("payload.policy_id.rule must not contain surrounding whitespace")
    return b"".join(
        (
            _identifier_sized_field(_identifier_exact_string(parts[0], "payload.policy_id.kind")),
            _identifier_sized_field(_identifier_exact_string(parts[1], "payload.policy_id.rule")),
        )
    )


def _identifier_hash_bytes(raw: Any, context: str) -> bytes:
    value = _require_exact_non_empty_string(raw, context)
    if len(value) != 64 or any(character not in "0123456789abcdef" for character in value):
        raise ValueError(f"{context} must be an exact 32-byte lowercase hex literal")
    if int(value[-1], 16) % 2 == 0:
        raise ValueError(f"{context} must be a marked hash")
    return bytes.fromhex(value)


def _identifier_signature_bytes(raw: Any, context: str, *, uppercase: bool) -> bytes:
    value = _require_exact_non_empty_string(raw, context)
    digits = "0123456789ABCDEF" if uppercase else "0123456789abcdef"
    if len(value) % 2 or any(character not in digits for character in value):
        case = "uppercase" if uppercase else "lowercase"
        raise ValueError(f"{context} must be an exact {case} hex signature")
    return bytes.fromhex(value)


def _identifier_exact_tag(raw: Any, context: str) -> str:
    value = _require_exact_non_empty_string(raw, context)
    if value != value.lower():
        raise ValueError(f"{context} must be an exact lowercase RAM-LFE tag")
    return value


def _identifier_backend_tag(raw: Any) -> int:
    value = _identifier_exact_tag(raw, "payload.execution.backend")
    tags = {
        "hkdf-sha3-512-prf-v1": 0,
        "bfv-affine-v1": 1,
        "bfv-programmed-v1": 2,
    }
    try:
        return tags[value]
    except KeyError as exc:
        raise ValueError(f"unsupported RAM-LFE backend: {value}") from exc


def _identifier_verification_mode_tag(raw: Any) -> int:
    value = _identifier_exact_tag(raw, "payload.execution.verification_mode")
    tags = {"signed": 0, "proof": 1}
    try:
        return tags[value]
    except KeyError as exc:
        raise ValueError(f"unsupported RAM-LFE verification mode: {value}") from exc


def _identifier_optional_u64(value: Any, context: str) -> bytes:
    if value is None:
        return b"\x00"
    return b"\x01" + _identifier_sized_field(_identifier_u64(value, context))


def _identifier_program_id_payload(raw: Any, context: str) -> bytes:
    return _identifier_sized_field(_identifier_exact_string(raw, context))


def _identifier_prefixed_hash_payload(raw: Any, prefix: str, context: str) -> bytes:
    value = _require_exact_non_empty_string(raw, context)
    if not value.startswith(prefix):
        raise ValueError(f"{context} requires the exact {prefix} prefix")
    digest = _identifier_hash_bytes(value[len(prefix):], context)
    return _identifier_compact_length(len(digest)) + digest


def _identifier_execution_payload(execution: Any) -> bytes:
    record = _receipt_fields(
        execution,
        "payload.execution",
        {
            "program_id", "program_digest", "backend", "verification_mode",
            "input_ciphertext_hash", "output_ciphertext_hash", "parameter_digest",
            "evaluation_key_digest", "output_hash", "associated_data_hash", "executed_at_ms",
        },
        ("expires_at_ms",),
    )
    return b"".join(
        (
            _identifier_sized_field(
                _identifier_program_id_payload(
                    record.get("program_id"), "payload.execution.program_id"
                )
            ),
            _identifier_sized_field(
                _identifier_hash_bytes(
                    record.get("program_digest"), "payload.execution.program_digest"
                )
            ),
            _identifier_sized_field(
                _identifier_u32(
                    _identifier_backend_tag(record.get("backend")), "payload.execution.backend"
                )
            ),
            _identifier_sized_field(
                _identifier_u32(
                    _identifier_verification_mode_tag(record.get("verification_mode")),
                    "payload.execution.verification_mode",
                )
            ),
            _identifier_sized_field(
                _identifier_hash_bytes(
                    record.get("input_ciphertext_hash"), "payload.execution.input_ciphertext_hash"
                )
            ),
            _identifier_sized_field(
                _identifier_hash_bytes(
                    record.get("output_ciphertext_hash"), "payload.execution.output_ciphertext_hash"
                )
            ),
            _identifier_sized_field(
                _identifier_hash_bytes(
                    record.get("parameter_digest"), "payload.execution.parameter_digest"
                )
            ),
            _identifier_sized_field(
                _identifier_hash_bytes(
                    record.get("evaluation_key_digest"), "payload.execution.evaluation_key_digest"
                )
            ),
            _identifier_sized_field(
                _identifier_hash_bytes(record.get("output_hash"), "payload.execution.output_hash")
            ),
            _identifier_sized_field(
                _identifier_hash_bytes(
                    record.get("associated_data_hash"), "payload.execution.associated_data_hash"
                )
            ),
            _identifier_sized_field(
                _identifier_u64(record.get("executed_at_ms"), "payload.execution.executed_at_ms")
            ),
            _identifier_sized_field(
                _identifier_optional_u64(
                    record.get("expires_at_ms"), "payload.execution.expires_at_ms"
                )
            ),
        )
    )


def _identifier_output_opening_payload(payload: Any) -> bytes:
    record = _receipt_fields(
        payload,
        "payload.opening.payload",
        {
            "program_id", "input_ciphertext_hash", "output_ciphertext_hash",
            "parameter_digest", "evaluation_key_digest", "opened_output_hash", "opened_at_ms",
        },
        ("expires_at_ms",),
    )
    return b"".join(
        (
            _identifier_sized_field(
                _identifier_program_id_payload(
                    record.get("program_id"), "payload.opening.payload.program_id"
                )
            ),
            _identifier_sized_field(
                _identifier_hash_bytes(
                    record.get("input_ciphertext_hash"),
                    "payload.opening.payload.input_ciphertext_hash",
                )
            ),
            _identifier_sized_field(
                _identifier_hash_bytes(
                    record.get("output_ciphertext_hash"),
                    "payload.opening.payload.output_ciphertext_hash",
                )
            ),
            _identifier_sized_field(
                _identifier_hash_bytes(
                    record.get("parameter_digest"), "payload.opening.payload.parameter_digest"
                )
            ),
            _identifier_sized_field(
                _identifier_hash_bytes(
                    record.get("evaluation_key_digest"),
                    "payload.opening.payload.evaluation_key_digest",
                )
            ),
            _identifier_sized_field(
                _identifier_hash_bytes(
                    record.get("opened_output_hash"), "payload.opening.payload.opened_output_hash"
                )
            ),
            _identifier_sized_field(
                _identifier_u64(record.get("opened_at_ms"), "payload.opening.payload.opened_at_ms")
            ),
            _identifier_sized_field(
                _identifier_optional_u64(
                    record.get("expires_at_ms"), "payload.opening.payload.expires_at_ms"
                )
            ),
        )
    )


def _identifier_output_opening(opening: Any) -> bytes:
    record = _receipt_fields(opening, "payload.opening", {"payload", "signature"})
    return b"".join(
        (
            _identifier_sized_field(_identifier_output_opening_payload(record.get("payload"))),
            _identifier_sized_field(
                _identifier_byte_vec(
                    _identifier_signature_bytes(
                        record.get("signature"), "payload.opening.signature", uppercase=False
                    )
                )
            ),
        )
    )


def _identifier_account_id_payload(
    account_id: Any,
    decode_i105: Callable[[str], bytes],
) -> bytes:
    literal = _require_exact_non_empty_string(account_id, "payload.account_id")
    if "@" in literal:
        raise ValueError("payload.account_id must be a canonical I105 account id")
    canonical = decode_i105(literal)
    # Every account class is a 50-byte ID, so a multisig account is encoded like
    # any other (specs/account_id_commitment.md section 2.3).
    try:
        return encode_account_id_norito(canonical)
    except AccountIdLayoutError as error:
        raise ValueError(f"payload.account_id is not an account ID: {error}") from error


def _identifier_normalize_attestation(attestation: Any) -> Dict[str, Any]:
    record = _require_mapping(attestation, "identifier receipt attestation")
    kind = _require_exact_non_empty_string(
        record.get("kind"), "identifier receipt attestation.kind"
    )
    if kind == "signed":
        if set(record) != {"kind", "signature"}:
            raise ValueError("signed attestation requires exactly kind and signature")
        _identifier_signature_bytes(
            record["signature"], "identifier receipt attestation.signature", uppercase=True
        )
        return {"kind": "signed", "signature": record["signature"]}
    if kind == "proof":
        if set(record) != {"kind", "proof_backend", "proof_b64"}:
            raise ValueError("proof attestation requires exactly kind, proof_backend and proof_b64")
        proof_backend = _require_exact_non_empty_string(
            record.get("proof_backend"),
            "identifier receipt attestation.proof_backend",
        )
        proof_b64 = _require_exact_non_empty_string(
            record.get("proof_b64"), "identifier receipt attestation.proof_b64"
        )
        return {"kind": "proof", "proof_backend": proof_backend, "proof_b64": proof_b64}
    raise ValueError("identifier receipt attestation.kind must be signed or proof")


def _identifier_proof_box_payload(attestation: Mapping[str, Any]) -> bytes:
    proof_backend = _require_exact_non_empty_string(
        attestation.get("proof_backend"), "attestation.proof_backend"
    )
    try:
        proof = base64.b64decode(
            _require_exact_non_empty_string(attestation.get("proof_b64"), "attestation.proof_b64"),
            validate=True,
        )
    except binascii.Error as exc:
        raise ValueError("attestation.proof_b64 must be valid base64") from exc
    if base64.b64encode(proof).decode("ascii") != attestation["proof_b64"]:
        raise ValueError("attestation.proof_b64 must be canonical standard base64")
    return b"".join(
        (
            _identifier_sized_field(_identifier_exact_string(proof_backend, "attestation.proof_backend")),
            _identifier_sized_field(_identifier_raw_byte_vec(proof)),
        )
    )


def _identifier_decode_varint(data: bytes, offset: int, context: str) -> Tuple[int, int]:
    value = 0
    shift = 0
    index = offset
    while index < len(data):
        byte = data[index]
        value |= (byte & 0x7F) << shift
        index += 1
        if (byte & 0x80) == 0:
            if data[offset:index] != _identifier_compact_length(value):
                raise ValueError(f"{context} contains a noncanonical multihash varint")
            return value, index
        shift += 7
        if shift > 63:
            raise ValueError(f"{context} contains an invalid multihash varint")
    raise ValueError(f"{context} contains a truncated multihash varint")


def _identifier_decode_public_key(value: Any, context: str) -> Tuple[str, bytes]:
    literal = _require_exact_non_empty_string(value, context)
    prefixed_algorithm: Optional[str] = None
    multihash_literal = literal
    if ":" in literal:
        prefix, multihash_literal = literal.split(":", 1)
        if not prefix:
            raise ValueError(f"{context} has an empty algorithm prefix")
        prefixed_algorithm = prefix.lower()
    if any(char.isspace() for char in multihash_literal):
        raise ValueError(f"{context} multihash must not contain whitespace")
    if multihash_literal.startswith(("0x", "0X")):
        raise ValueError(f"{context} must be a bare multihash hex literal")
    if len(multihash_literal) % 2 != 0:
        raise ValueError(f"{context} must contain an even number of hex characters")
    try:
        data = bytes.fromhex(multihash_literal)
    except ValueError as exc:
        raise ValueError(f"{context} contains non-hex characters") from exc
    code, offset = _identifier_decode_varint(data, 0, context)
    digest_len, offset = _identifier_decode_varint(data, offset, context)
    payload = data[offset:]
    if len(payload) != digest_len:
        raise ValueError(f"{context} multihash payload length does not match its digest header")
    try:
        algorithm = _IDENTIFIER_PUBLIC_KEY_MULTICODEC[code]
    except KeyError as exc:
        raise ValueError(f"{context} uses unsupported multihash code 0x{code:x}") from exc
    if prefixed_algorithm and prefixed_algorithm != algorithm:
        raise ValueError(f"{context} algorithm prefix does not match the multihash payload")
    return algorithm, payload


def _require_mapping(value: Any, context: str) -> Mapping[str, Any]:
    if not isinstance(value, Mapping):
        raise TypeError(f"{context} must be an object")
    return value


def _receipt_fields(
    value: Any,
    context: str,
    required: set[str],
    optional: tuple[str, ...] = (),
) -> Mapping[str, Any]:
    record = _require_mapping(value, context)
    if not required.issubset(record) or set(record).difference(required, optional):
        raise ValueError(f"{context} must contain exactly the current receipt fields")
    for field in optional:
        if field in record and record[field] is None:
            raise ValueError(f"{context}.{field} must be omitted when absent")
    return record


def encode_identifier_resolution_receipt_payload(
    payload: Mapping[str, Any],
    *,
    decode_i105: Callable[[str], bytes],
) -> bytes:
    """Encode the current receipt layout, including its signed network identity.

    ``network_id`` is the marked genesis hash as exactly 64 lowercase hexadecimal
    characters. It is the first Norito field, as in the shared Rust/SDK vectors.
    """

    record = _receipt_fields(
        payload,
        "identifier resolution payload",
        {
            "network_id", "policy_id", "execution", "opening",
            "opaque_id", "receipt_hash", "uaid", "account_id",
        },
    )
    return b"".join(
        (
            _identifier_sized_field(
                _identifier_hash_bytes(record.get("network_id"), "payload.network_id")
            ),
            _identifier_sized_field(_identifier_policy_id_payload(record.get("policy_id"))),
            _identifier_sized_field(_identifier_execution_payload(record.get("execution"))),
            _identifier_sized_field(_identifier_output_opening(record.get("opening"))),
            _identifier_sized_field(
                _identifier_prefixed_hash_payload(
                    record.get("opaque_id"), "opaque:", "payload.opaque_id"
                )
            ),
            _identifier_sized_field(
                _identifier_hash_bytes(record.get("receipt_hash"), "payload.receipt_hash")
            ),
            _identifier_sized_field(
                _identifier_prefixed_hash_payload(record.get("uaid"), "uaid:", "payload.uaid")
            ),
            _identifier_sized_field(
                _identifier_account_id_payload(record.get("account_id"), decode_i105)
            ),
        )
    )


def encode_identifier_resolution_receipt_attestation(attestation: Mapping[str, Any]) -> bytes:
    """Encode an identifier-resolution receipt attestation with the shared canonical layout."""

    normalized = _identifier_normalize_attestation(attestation)
    if normalized["kind"] == "signed":
        return _identifier_u32(0, "attestation.kind") + _identifier_sized_field(
            _identifier_byte_vec(bytes.fromhex(normalized["signature"]))
        )
    return _identifier_u32(1, "attestation.kind") + _identifier_sized_field(
        _identifier_proof_box_payload(normalized)
    )


def _identifier_authority_key(policy: Mapping[str, Any], role: str) -> Optional[bytes]:
    if policy.get(role) is None:
        return None
    algorithm, key = _identifier_decode_public_key(policy[role], "policy." + role)
    if algorithm != "ml-dsa-87" or len(key) != 2592 or not any(key):
        return None
    return key


def verify_identifier_resolution_receipt(
    receipt: Mapping[str, Any],
    policy_summary: Mapping[str, Any],
    *,
    decode_i105: Callable[[str], bytes],
) -> bool:
    """Verify the ML-DSA-87 resolver signature with a trusted policy summary.

    This authenticates the full compact payload. Callers must separately verify
    the intended network, opening, any phone attestation, current policy and
    expiry. The resolver verifier rejects all proof attestations.
    """

    receipt_record = _receipt_fields(
        receipt, "identifier resolution receipt", {"payload", "attestation"},
        ("phone_retail_canonicality",),
    )
    payload = _require_mapping(
        receipt_record.get("payload"), "identifier resolution receipt.payload"
    )
    attestation = _identifier_normalize_attestation(receipt_record.get("attestation"))
    policy = _require_mapping(policy_summary, "identifier policy summary")
    _identifier_policy_id_payload(payload.get("policy_id"))
    receipt_policy_id = _require_exact_non_empty_string(
        payload.get("policy_id"), "receipt.payload.policy_id"
    )
    policy_id = _require_exact_non_empty_string(policy.get("policy_id"), "policy.policy_id")
    _identifier_policy_id_payload(policy_id)
    if receipt_policy_id != policy_id:
        raise ValueError(
            f"verify_identifier_resolution_receipt: receipt policy {receipt_policy_id} does not match policy {policy_id}"
        )
    if attestation["kind"] != "signed":
        raise RuntimeError(
            "verify_identifier_resolution_receipt: proof attestations require an external verifier"
        )
    public_key = _identifier_authority_key(policy, "resolver_public_key")
    opening_key = _identifier_authority_key(policy, "output_opening_public_key")
    signed_payload = encode_identifier_resolution_receipt_payload(
        payload,
        decode_i105=decode_i105,
    )
    signature = bytes.fromhex(attestation["signature"])
    execution = payload["execution"]
    opening = payload["opening"]
    program_id = policy.get("program_id")
    if (
        public_key is None
        or opening_key is None
        or policy.get("active") is not True
        or policy.get("backend") != "hkdf-sha3-512-prf-v1"
        or execution["backend"] != policy["backend"]
        or execution["verification_mode"] != "signed"
        or execution["program_id"] != program_id
        or opening["payload"]["program_id"] != program_id
        or len(opening["signature"]) != 2 * 4627
        or len(signature) != 4627
    ):
        return False
    phone = (policy_id == "phone#retail", program_id == "phone_retail",
             policy.get("normalization") == "phone_e164")
    if policy_id.startswith("phone#") or any(phone):
        attestor = _identifier_authority_key(policy, "phone_retail_attestor_public_key")
        if not all(phone) or attestor is None or attestor in (public_key, opening_key):
            return False
    elif policy.get("phone_retail_attestor_public_key") is not None:
        return False
    try:
        MLDSA87PublicKey.from_public_bytes(public_key).verify(
            signature, b"iroha.identifier.resolution.v1\x00" + signed_payload
        )
    except (InvalidSignature, ValueError):
        return False
    return True
