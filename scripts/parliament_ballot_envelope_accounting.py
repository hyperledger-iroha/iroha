"""Source-bound V1 signerless ballot wire and admission-stamp accounting.

Lengths are derived from the fixed model fields and canonical layout, independently
of Rust's length hints. Only structurally valid contexts attain the domain below.
Malformed input is admitted against the larger outer caps before typed decoding.
No chain authentication, proof acceptance or production qualification is implied.
"""

from __future__ import annotations

import hashlib
from pathlib import Path


# Recheck the field order, scalar widths, encoders, typed limits, authorization
# projection, stamp and block-clock rules before changing this pin.
SOURCES = (
    "crates/norito/src/lib.rs",
    "crates/norito/src/core.rs",
    "crates/norito/src/core/encode_frames.rs",
    "crates/norito/src/core/simd_crc64.rs",
    "crates/norito/src/schema/identity.rs",
    "crates/norito_derive/src/lib.rs",
    "crates/iroha_crypto/src/hash.rs",
    "crates/iroha_primitives/src/bigint.rs",
    "crates/iroha_primitives/src/numeric.rs",
    "crates/iroha_data_model/src/id.rs",
    "crates/iroha_data_model/src/governance/types.rs",
    "crates/iroha_data_model/src/transaction/signed.rs",
    "crates/iroha_data_model/src/transaction/signed/wire_v1.rs",
    "crates/iroha_data_model/src/transaction/signed/wire_v1_api.rs",
    "crates/iroha_data_model/src/parameter/parliament_ballot.rs",
    "crates/iroha_data_model/src/governance/anonymous_ballot.rs",
    *(f"crates/iroha_data_model/src/governance/anonymous_ballot/{name}.rs"
      for name in ("ballot", "bytes", "context", "digests", "framing", "policy")),
    *(f"crates/iroha_parliament_ballot/src/{name}.rs"
      for name in ("ballot", "ballot/admission", "ballot/block", "board", "context", "corpus", "inputs")),
    *(f"crates/iroha_parliament_ballot_proof/src/{name}.rs" for name in ("credential", "framing", "profile")),
    "crates/norito/src/core/byte_sequence.rs",
    "crates/norito/src/core/encoder.rs",
    "crates/norito_derive/src/binary_decode.rs",
    "crates/norito_derive/Cargo.toml",
    "crates/norito_derive/src/decode_validation.rs",
    "crates/norito_derive/src/field_destination.rs",
    "crates/norito_derive/src/field_destination/enum_destination.rs",
    "crates/norito_derive/src/slice_decode.rs",
    "crates/norito_derive_syntax/Cargo.toml",
    "crates/norito_derive_syntax/src/attributes.rs",
    "crates/norito_derive_syntax/src/enum_index.rs",
    "crates/norito_derive_syntax/src/lib.rs",
    "crates/norito_derive_syntax/src/rename.rs",
    # The frozen policy delegates the integral u128 bond check here.
    "crates/iroha_data_model/src/parameter/parliament_lifecycle.rs",
)
SOURCE_SHA256 = "d882ab8b433722763b96f41806163e8619db03e578f9efcf42011c03caa4d66d"
HEADER = 40
PROOF = 233_012
ENVELOPE_CAP = 262_144
CONTEXT_CAP = 163_840
ENTRYPOINT_CAP = 263_168


def source_sha256(repo: Path) -> str:
    """Bind exact relative names and file contents with an unambiguous boundary."""
    digest = hashlib.sha256()
    for name in SOURCES:
        digest.update(name.encode("ascii") + b"\0")
        digest.update(hashlib.sha256((repo / name).read_bytes()).digest())
    return digest.hexdigest()


def _field(width: int) -> int:
    """Count a raw payload and its minimal unsigned LEB128 field prefix."""
    if not 0 <= width < 1 << 64:
        raise ValueError("field length must fit u64")
    return width + max(1, (width.bit_length() + 6) // 7)


def _record(*widths: int) -> int:
    return sum(map(_field, widths))


# HashWire32, FrozenBindingAttemptPolicyV1 and the fixed tail of FrozenBallotPolicyV1.
HASH_ID = _record(2, 2, 32)
BINDING_FIELDS = {"profile_id": 64, "vote_notice_ms": 8, "casting_window_ms": 8,
                  "stamp_difficulty_bits": 1, "capacity_commitment": _record(2, 4, 8, 4, 8, 8)}
POLICY_TAIL = (4, 4, 2, 2, 2, 2, 4, 2)


def context_bytes(seats: int, bodies: int, signed_bond_bytes: int) -> int:
    """Count the complete context used in the stamp, including both u64 counts.

    The frozen sortition bond is an integral Quantity with a length-prefixed
    signed BigInt (u32 length plus K bytes) and u32 scale. The two attempt IDs
    each contain a u16 version, u16 width and 32 raw bytes. Every fixed record
    below uses the same prefix rule as the envelope.
    """
    if not (3 <= seats <= 1_000 and 2 <= bodies <= 10 and 1 <= signed_bond_bytes <= 17):
        raise ValueError("outside V1 structural context size domain")
    body = _record(32, HASH_ID, HASH_ID, 4)
    commitments = 8 + seats * _field(128)
    required_bodies = 8 + bodies * _field(_record(4, 4, 2, 2))
    quantity = _record(4 + signed_bond_bytes, 4)
    sortition = _record(8, 4, 4, 4, quantity, 8, 4)
    lifecycle = _record(*([8] * 9))
    binding = _record(*BINDING_FIELDS.values())
    policy = _record(8, required_bodies, sortition, lifecycle, binding, *POLICY_TAIL)
    return HEADER + _record(body, 64, 64, 64, 2, commitments, 64, policy, 64)


def _layout(fields: dict, offset: int = HEADER) -> tuple[dict, int]:
    """Map nested positional records to absolute payload offsets within Enc."""
    positions = {}
    for name, value in fields.items():
        if isinstance(value, dict):
            children, width = _layout(value, 0)
        else:
            children, width = {}, value
        prefix = _field(width) - width
        offset += prefix
        positions[name] = {"prefix_bytes": prefix, "offset": offset, "bytes": width}
        for path, child in children.items():
            positions[f"{name}.{path}"] = {**child, "offset": child["offset"] + offset}
        offset += width
    return positions, offset


def _frame(tag: str, *widths: int) -> dict:
    """One SHA3-512 digest over the model's two u16s, tag and u32-sized fields."""
    size = 2 + len(tag.encode("ascii")) + 2 + 4 * len(widths) + sum(widths)
    return {"tag": tag, "field_bytes": list(widths), "frame_bytes": size,
            "sha3_512_permutations": size // 72 + 1}


def report(repo: Path) -> dict:
    """Compute exact wire lengths, mappings and per-stamp verification work."""
    source = source_sha256(repo)
    if source != SOURCE_SHA256:
        raise ValueError(f"V1 ballot envelope accounting source drift: {source}")
    schemas = {}
    for name in ("AnonymousBallotEnvelopeV1", "AnonymousBallotAuthorizationV1",
                 "AuthenticatedBallotContextV1"):
        nominal = f"iroha_data_model::governance::anonymous_ballot::{name}"
        schemas[name] = hashlib.sha256(b"norito:v1:type-name\0" + nominal.encode()).hexdigest()[:32]

    # In the envelope only, the ballot and stamp are nested records. The
    # authorization flattens all fields except stamp, retaining the exact proof.
    shared = {"scope": 64, "vote": 4, "nullifier": 128, "auth_v": 64, "profile_id": 64}
    ballot = {**shared, "stamp": {"nonce": 32}, "proof": PROOF}
    envelope, size = _layout({"network_id": 32, "ballot": ballot})
    authorization, auth_size = _layout({"network_id": 32, **shared, "proof": PROOF})
    # TransactionEntrypoint::AnonymousBallot is a version byte and bare
    # default-layout payload. Variant tag 4 wraps the carrier's single Vec<u8>.
    entrypoint = 1 + 4 + _field(_field(8 + size))
    # All terms and prefix widths are nondecreasing over the structural domain.
    context_min = context_bytes(3, 2, 1)
    context_max = context_bytes(1_000, 10, 17)
    if size > ENVELOPE_CAP or entrypoint > ENTRYPOINT_CAP or context_max > CONTEXT_CAP:
        raise ValueError("V1 ballot wire exceeds its committed cap")
    # Variable-length items all precede binding. Its offsets from the context
    # end are independent of the roster, body count and bond width.
    binding, binding_bytes = _layout(BINDING_FIELDS, 0)
    suffix = binding_bytes + _record(*POLICY_TAIL) + _field(64)
    scope = _frame("PARL/SCOPE/v1", 16, HEADER + 32, 64, HEADER + HASH_ID, HEADER + HASH_ID)
    payload = _frame("PARL/STAMP-PAYLOAD/v1", auth_size, context_max)
    work = _frame("PARL/STAMP-WORK/v1", 64, 32)
    return {
        "source_sha256": source,
        "profile_qualified": False,
        "complete_certificate": False,
        "header": {
            "bytes": HEADER, "magic": "NRT0", "version": [0, 0],
            "schema_hash_hex": schemas, "compression": 0, "padding_bytes": 0,
            "payload_length": "u64_le@23", "payload_checksum": "CRC64-XZ u64_le@31",
            "flags": 2, "field_lengths": "minimal unsigned LEB128", "sequence_counts": "u64_le",
        },
        "envelope_bytes": size,
        "envelope_nonproof_bytes": size - PROOF,
        "envelope_headroom_bytes": ENVELOPE_CAP - size,
        "authorization_bytes": auth_size,
        "envelope_fields": envelope,
        "authorization_fields": authorization,
        "public_vote": {"norito": "u32_le", "proof": "u8", "codes": {"Aye": 0, "Nay": 1, "Abstain": 2}},
        "envelope_decode": {"sequence_elements": 0, "proof_copy_nominal_bytes": PROOF},
        "entrypoint_bytes": entrypoint,
        "entrypoint": {"version": 1, "variant_u32_le": 4, "overhead_bytes": entrypoint - size},
        "context_min_bytes": context_min,
        "context_max_bytes": context_max,
        "pair_max_bytes": size + context_max,
        "caps": {"entrypoint": ENTRYPOINT_CAP, "envelope": ENVELOPE_CAP,
                 "context": CONTEXT_CAP, "pair": ENVELOPE_CAP + CONTEXT_CAP},
        "chain_binding": {
            "network_id": "genesis consensus header hash",
            "raw_bytes": 32, "matches": ["executing network", "context.body_context.network_id"],
            "account_authority_bytes": 0,
            "scope_digest": scope,
            "scope_fields": ["P16", "Enc(network_id)", "proposal_digest",
                             "Enc(governance_attempt_id)", "Enc(body_instance_id)"],
            "scope_enc_flags": {"network_id": 0, "governance_attempt_id": 2, "body_instance_id": 2},
        },
        "casting_window": {
            "envelope_bytes": 0, "source": "scope board and context.policy.binding",
            "casting_window_ms": "u64_le", "structural_range_ms": [60_000, 604_800_000],
            "context_offset_from_end": binding["casting_window_ms"]["offset"] - suffix,
            "opening_block_included": True, "closure_block_included": False,
            "later_blocks_require_clock": True,
            "exclusive_deadline_ms": "checked u64 sum of t(h_open + 1) and casting_window_ms",
        },
        "admission_stamp": {
            "nonce_bytes": 32, "stamp_field_bytes": _field(_field(32)),
            "submitted_difficulty_bytes": 0, "difficulty": "context.policy.binding.stamp_difficulty_bits",
            "difficulty_bits_range": [28, 32], "difficulty_storage_bytes": 1,
            "difficulty_offset_from_context_end": binding["stamp_difficulty_bits"]["offset"] - suffix,
            "payload_max": payload, "work": work,
            "sha3_512_permutations_max": payload["sha3_512_permutations"] + work["sha3_512_permutations"],
            "predicate": "leading zero bits from byte zero (MSB first) >= frozen difficulty",
            "leading_zero_scan_max_bytes": 64, "nonce_trials_per_verification": 1,
        },
        "envelope_digest": _frame("PARL/ENVELOPE/v1", size),
    }
