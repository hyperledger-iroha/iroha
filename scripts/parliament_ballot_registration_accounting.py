"""Canonical byte arithmetic for the candidate's direct registrations and seals.

No keys, statements, proofs or ledger are needed. This counts typed inputs and
their framing. It neither validates a signature nor authenticates a supplied seal.
"""

from __future__ import annotations

import hashlib
from itertools import chain
import json
from pathlib import Path


MODEL = "crates/iroha_data_model/src/"
BALLOT = MODEL + "governance/anonymous_ballot/"
SOURCES = (
    "crates/norito/src/core.rs", "crates/norito/src/lib.rs", "crates/norito_derive/src/lib.rs",
    "crates/iroha_primitives/src/const_vec.rs", "crates/iroha_primitives/src/numeric.rs",
    "crates/iroha_primitives/src/bigint.rs", "crates/iroha_crypto/src/hash.rs",
    "crates/iroha_crypto/src/algorithm.rs", "crates/iroha_crypto/src/lib.rs",
    "crates/iroha_crypto/src/signature/mod.rs", "crates/iroha_aigis/src/lib.rs",
    "crates/iroha_core/src/gas.rs", "crates/iroha_core/src/tx.rs",
    "crates/iroha_core/src/state/parliament_registration.rs",
    "crates/iroha_parliament_ballot/src/registration.rs",
    "crates/iroha_parliament_ballot/src/inputs.rs", "crates/iroha_parliament_ballot/src/board.rs",
    "crates/iroha_parliament_ballot_proof/src/credential.rs",
    "crates/iroha_parliament_ballot_proof/src/framing.rs",
    "crates/iroha_parliament_ballot_proof/src/registration.rs",
    *(MODEL + name + ".rs" for name in (
        "account", "account/commitment", "account/controller", "account/witness", "id",
        "governance/anchor", "governance/types", "governance/anonymous_ballot",
        "isi/mod", "isi/registry/wire_ids", "parameter/system", "transaction/executable",
        "transaction/signed", "transaction/signed/wire_v1",
    )),
    *(BALLOT + name + ".rs" for name in (
        "board_record", "bytes", "context", "digests", "framing", "outcome", "output",
        "policy", "registration_input",
    )),
    "crates/norito/src/core/byte_sequence.rs",
    "crates/norito/src/core/encoder.rs",
    "crates/norito_derive/src/binary_decode.rs",
    "crates/norito/src/core/encode_frames.rs",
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
    MODEL + "parameter/parliament_lifecycle.rs",
)
# Review the corresponding field layout and admission rule before updating.
REVIEWED_SOURCE_SHA256 = "efead155d3b846dd939c63bfcbacc03a42ecd3c06cf76299c80c9845c4482224"
HEADER = 40
COUNT = 8
ENUM = 4
PROOF = 160_148
REGISTER = b"iroha.governance.parliament.credential.register.v1"
PROOF_ENVELOPE_CAP = 262_144
POLICY_CAP = 262_144
TX_FLOOR = 1_048_576
CONTEXT_CAP = 163_840
ROW_CAP = 262_144


def source_inventory(repo: Path) -> dict:
    """Bind widths, layout, policy and ingress assumptions to their Rust sources."""
    try:
        files = {p: hashlib.sha256((repo / p).read_bytes()).hexdigest() for p in sorted(SOURCES)}
    except OSError as error:
        raise ValueError("registration accounting source missing") from error
    digest = hashlib.sha256(json.dumps(files, sort_keys=True, separators=(",", ":")).encode()).hexdigest()
    if digest != REVIEWED_SOURCE_SHA256:
        raise ValueError("registration or seal sources changed, review the byte arithmetic")
    return {"aggregate_sha256": digest, "files": files}


def fields(*sizes: int) -> int:
    """Canonical minor-0 COMPACT_LEN positional fields, including each unsigned LEB128."""
    if any(type(size) is not int or not 0 <= size < 1 << 64 for size in sizes):
        raise ValueError("invalid Norito field length")
    return sum(size + max(1, (size.bit_length() + 6) // 7) for size in sizes)


def frame(tag: bytes, *sizes: int) -> int:
    """The separate Parliament digest Frame uses u16 tag/count and u32 lengths."""
    if (len(tag) >= 1 << 16 or len(sizes) >= 1 << 16
            or any(type(n) is not int or not 0 <= n < 1 << 32 for n in sizes)):
        raise ValueError("invalid digest frame")
    return 4 + len(tag) + 4 * len(sizes) + sum(sizes)


HASH_ID = fields(2, 2, 32)  # HashWire32 for attempt, election, assignment and body IDs
ACCOUNT = COUNT + 50
BODY = fields(32, HASH_ID, HASH_ID, ENUM)


def registration() -> dict:
    """The ISI carries one proof. The verifier re-derives six fields from State."""
    credential = fields(128, 64, PROOF)
    bare = fields(HASH_ID, HASH_ID, credential)
    instruction = HEADER + bare
    # InstructionBox encodes (wire ID string, Vec<u8> carrying the full Enc frame).
    boxed = fields(fields(len(REGISTER)), COUNT + instruction)
    executable = ENUM + fields(COUNT + fields(boxed))
    body = HEADER + BODY
    opaque = {
        "network": HEADER + 32, "authority": HEADER + 64, "assignment": HEADER + HASH_ID,
        "governance": HEADER + HASH_ID, "election": HEADER + HASH_ID, "role": HEADER + ENUM,
    }
    if instruction > 164 * 1024 or body > 4096 or max(opaque.values()) > 256:
        raise ValueError("registration exceeds its typed bounds")
    # verify_registration_v1 receives borrowed values. Compare the sum of their
    # individual canonical frames, without implying a contiguous copy or charge.
    typed = body + HEADER + ACCOUNT + opaque["assignment"] + HEADER + credential
    if max(instruction, typed) > PROOF_ENVELOPE_CAP:
        raise ValueError("registration proof envelope exceeds the design cap")
    source = fields(8, 8, 4, 32)
    return {
        "proof_bytes": PROOF,
        "credential_frame_bytes": HEADER + credential,
        "instruction_bare_bytes": bare,
        "instruction_frame_bytes": instruction,
        "instruction_frame_cap": 164 * 1024,
        "proof_envelope_cap": PROOF_ENVELOPE_CAP,
        "sum_of_individually_framed_verifier_arguments_bytes": typed,
        "boxed_instruction_bare_bytes": boxed,
        "executable_bare_bytes": executable,
        "stored_credential_frame_bytes": HEADER + fields(128, 64, source),
        "account_frame_bytes": HEADER + ACCOUNT,
        "authority_hash_input_bytes": frame(b"PARL/AUTHORITY/v1", HEADER + ACCOUNT),
        "body_context_frame_bytes": body,
        "opaque_frames_bytes": opaque,
        "authorization_hash_input_bytes": frame(
            b"PARL/REG-AUTH/v1", 16, 3, 64, body, *opaque.values(), 64, 128,
        ),
        "proof_message_frame_bytes": frame(b"PARL/MU/REG/v1", body, *opaque.values(), 64, 128, 64),
        "instruction_gas": 1_000 + 5 * bare + 250_000 + 750_000,
    }


# (key, signature) payload lengths from the key envelope and Algorithm. GOST
# parameter sets of the same width coincide. SM2 permits 0..=8191 ID bytes.
FIXED = ((32, 64), (33, 64), (48, 96), (96, 48), (64, 64), (128, 128),
         (1312, 2445), (1952, 3309), (2592, 4627))


def signer_bounds() -> dict:
    """Bound all mixed multisig policies, allowing every member to sign.

    The policy code charges a tagged PublicKey in a length-prefixed element
    sequence. The authority witness has a raw Vec<u8>. Signature uses
    ConstVec<u8> with an individual length prefix on *each* byte. A missing
    signature removes a positive term. The first signature is also the primary.
    """
    combined = 0
    largest_single = 0
    primary = 0
    for key, sig in chain(FIXED, ((67 + n, 64) for n in range(8192))):
        policy_member = fields(fields(COUNT + 2 * (1 + key), 2))
        witness_member = fields(fields(ENUM, COUNT + key, 2))
        signature_entry = fields(fields(2, COUNT + 2 * sig))
        if 2 * (witness_member + signature_entry) > 5 * policy_member:
            raise ValueError("multisig expansion exceeds the policy bound")
        combined = max(combined, witness_member + signature_entry)
        signature = fields(COUNT + 2 * sig)  # TransactionSignature tuple
        primary = max(primary, signature)
        witness = ENUM + fields(ENUM, COUNT + key)
        largest_single = max(largest_single, fields(signature, 1, witness))

    # The sum of both variable parts has one common bound. For the nested
    # prefixes only, each part can independently use the whole amount.
    entries = 5 * POLICY_CAP // 2
    bundle = 1 + fields(fields(COUNT + entries))  # Some(MultisigSignatures)
    witness = ENUM + fields(fields(1, 2, COUNT + entries))
    multisig = fields(primary, bundle, witness) - entries
    return {
        "canonical_policy_cap": POLICY_CAP,
        "key_signature_width_pairs_checked": len(FIXED) + 8192,
        "max_witness_member_plus_signature_entry_bytes": combined,
        "single_signed_fields_max_bytes": largest_single,
        "multisig_signed_fields_upper_bytes": multisig,
    }


def transaction() -> dict:
    """Count a complete direct Ed25519 transaction and a bound with variable fields.

    Fee, metadata and attachments are already encoded field payload widths.
    Their outer prefixes, like a nonce's full Option encoding, count towards L.
    """
    signer = signer_bounds()
    executable = registration()["executable_bare_bytes"]
    fixed = fields(ENUM + fields(32), ACCOUNT, 8, executable, 1 + fields(8))
    # A direct Ed25519 geometry with no nonce or attachments, empty metadata
    # and a 70-byte fee intent. No network measurements are inferred here.
    payload = fixed + fields(1, 70, COUNT, 1)
    signature = fields(COUNT + 2 * 64)
    witness = ENUM + fields(ENUM, COUNT + 32)
    signed = fields(signature, payload, 1, witness)
    # The policy-bound tests allow 50 ML-DSA-87 members. Show the enclosing
    # geometry if all of them sign and the chain's signer limit admits them.
    member = fields(ENUM, COUNT + 2592, 2)
    policy = fields(1, 2, COUNT + 50 * fields(member))
    primary = COUNT + 2 * 4627
    entries = COUNT + 50 * fields(fields(2, primary))
    bundle = 1 + fields(fields(entries))
    multiple = fields(fields(primary), payload, bundle, ENUM + fields(policy))
    upper = max(signer["single_signed_fields_max_bytes"], signer["multisig_signed_fields_upper_bytes"])
    # The direct registration ISI and TTL are mandatory. Other payload fields
    # share the remainder, including their own prefixes. Find the last byte
    # fitting the signed frame even in the largest allowed signature geometry.
    remaining = TX_FLOOR - HEADER - upper - fixed
    while remaining >= 0 and HEADER + upper + fields(fixed + remaining) > TX_FLOOR:
        remaining -= 1
    if remaining < 0:
        raise ValueError("registration no longer fits the minimum transaction cap")
    return {
        **signer, "fixed_payload_fields_bytes": fixed,
        "transaction_limit_floor_bytes": TX_FLOOR,
        "guaranteed_space_at_floor_for_prefixed_nonce_fee_metadata_attachments": remaining,
        "ed25519_example": {
            "nonce_present": False, "fee_intent_bytes": 70, "metadata_bytes": COUNT,
            "attachments_present": False, "payload_bytes": payload,
            "transaction_signature_bytes": signature, "witness_bytes": witness,
            "signed_frame_bytes": HEADER + signed, "signed_wire_v1_bytes": 1 + signed,
            "external_entrypoint_wire_v1_bytes": 1 + ENUM + fields(signed),
        },
        "same_payload_width_mldsa87_50_of_50_signed_frame_bytes": HEADER + multiple,
        "admission": "For P payload bytes and A prefixed signature, bundle and witness bytes, "
                     "L checks 40 + A + P + uleb_len(P) against committed max_tx_bytes. "
                     "Signature count has its own committed limit. The floor is not an upper cap.",
    }


def seal(seats: int, bodies: int, bond_bytes: int) -> dict:
    """Canonical lengths for binding juries, through the positioned publication."""
    if any(type(n) is not int for n in (seats, bodies, bond_bytes)) or not (
        3 <= seats <= 1000 and 2 <= bodies <= 10 and 1 <= bond_bytes <= 17
    ):
        raise ValueError("outside sealed context geometry")
    commitments = COUNT + seats * fields(128)
    sealed = HEADER + fields(64, 64, 2, commitments)
    # The mapping and roster hash preimages are separate from verifier input.
    pairs = HEADER + COUNT + seats * fields(fields(HASH_ID, 128))
    assignments = COUNT + seats * fields(fields(HASH_ID, ACCOUNT))
    binding = fields(64, 2, 64)
    roster = HEADER + fields(HASH_ID, assignments, 1 + fields(binding))
    # SealedCredentialListBytesV1 is a struct containing one Vec<u8>.
    published = fields(BODY, HASH_ID, 64, 64, 64, fields(COUNT + sealed))
    anchor = ENUM + fields(fields(8, 4, 8))
    output = HEADER + fields(anchor, ENUM + fields(published))

    required = COUNT + bodies * fields(fields(ENUM, ENUM, 2, 2))
    quantity = fields(4 + bond_bytes, 4)
    sortition = fields(8, 4, 4, 4, quantity, 8, 4)
    lifecycle = fields(*([8] * 9))
    capacity = fields(2, 4, 8, 4, 8, 8)
    frozen = fields(64, 8, 8, 1, capacity)
    policy = fields(8, required, sortition, lifecycle, frozen, ENUM, ENUM, 2, 2, 2, 2, ENUM, 2)
    context = HEADER + fields(BODY, 64, 64, 64, 2, commitments, 64, policy, 64)
    if max(sealed, context) > CONTEXT_CAP or output + 64 > ROW_CAP:
        raise ValueError("seal exceeds a committed size bound")
    return {
        "seats": seats, "required_bodies": bodies, "bond_signed_bytes": bond_bytes,
        "list_frame_bytes": sealed, "pairs_frame_bytes": pairs,
        "registration_mapping_hash_input_bytes": frame(b"PARL/REGMAP/v1", 64, 64, 64, 2, pairs),
        "roster_frame_bytes": roster,
        "roster_hash_input_bytes": frame(b"PARL/ROSTER/v1", roster),
        "published_frame_bytes": HEADER + published, "positioned_row_frame_bytes": output,
        "policy_frame_bytes": HEADER + policy, "context_frame_bytes": context,
    }


def report(repo: Path) -> dict:
    """Bound typed candidate sizes, preserving the separate qualification boundary."""
    sources = source_inventory(repo)
    # All lengths and their prefix widths are monotone in these three variables.
    maximum = seal(1000, 10, 17)
    return {
        "sources": sources, "registration": registration(), "transaction": transaction(),
        "seals_by_seats": {str(n): seal(n, 10, 17) for n in (3, 500, 1000)},
        "context_max_bytes": maximum["context_frame_bytes"], "context_cap_bytes": CONTEXT_CAP,
        "publication_row_cap_bytes": ROW_CAP,
        "scope": "Typed direct original and authenticated inputs only. The full signed transaction "
                 "uses ordinary transaction admission. Mapping and roster preimages are seal work. "
                 "No proof of eligibility, chain finality, per-block enforcement or physical cost.",
        "profile_qualified": False,
    }
