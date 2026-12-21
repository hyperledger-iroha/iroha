#!/usr/bin/env python3
"""Source-level cost schedule for one ordinary Parliament verification.

No timing, pricing or qualification is inferred. Each front end composes with
one shared backend. Counts are logical calls, iterations and payload bytes,
not additive instruction costs. See report() for the precise boundaries.
"""

from __future__ import annotations

import ast
import hashlib
import importlib.util
import json
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
MODEL = "scripts/check_parliament_ballot_resource_accounting.py"
FRONT = "scripts/parliament_ballot_frontend_accounting.py"
BALLOT = "crates/iroha_parliament_ballot/src/"
DATA = "crates/iroha_data_model/src/"
DEPENDENCIES = (
    FRONT, DATA + "account.rs", DATA + "id.rs", DATA + "governance/types.rs",
    DATA + "governance/anonymous_ballot.rs", DATA + "parameter/parliament_ballot.rs",
    *(BALLOT + name + ".rs" for name in (
        "lib", "registration", "ballot", "ballot/block", "inputs", "context")),
    *(DATA + "governance/anonymous_ballot/" + name + ".rs" for name in (
        "ballot", "bytes", "context", "context_wire_size_tests", "digests", "framing", "policy")),
    *(f"crates/norito/src/{name}.rs" for name in (
        "lib", "core", "core/encode_frames", "schema/identity")),
    "scripts/prepare_parliament_ballot_memory_entry.py",
    *(f"crates/iroha_parliament_ballot_proof/examples/resource_contract/{name}.rs"
      for name in ("budget", "workspace")),
    *(f"crates/iroha_parliament_ballot/examples/canonical_resource_probe/{name}.rs"
      for name in ("budget", "workspace", "verify")),
)
# Bind the shared calculations independently of the driver's output formatting.
SHARED = {
    "ROWS", "ROLES", "REVIEWED_RUST_SOURCE_SHA256", "reviewed_source_inventory",
    "sponge_permutations", "parse_rust_array", "matrix_weight", "table_inventory",
    "relation_operations", "backend_schedule", "proof_layout",
}
REVIEWED = "3b95a70181ffa6f15251203e5e20cb22dc8459b95cef470bdf7db4c8721dda2d"


def _module(relative: str):
    """Load the driver's sibling modules, never code from a supplied input tree."""
    path = ROOT / relative
    spec = importlib.util.spec_from_file_location(path.stem, path)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


model = _module(MODEL)
front = _module(FRONT)


def _source(repo: Path) -> dict:
    """Require the reviewed proof, adapter and charge calculations together."""
    digest = hashlib.sha256()
    try:
        for path in DEPENDENCIES:
            digest.update(path.encode() + b"\0" + hashlib.sha256((repo / path).read_bytes()).digest())
        source = (repo / MODEL).read_text(encoding="utf-8")
        for node in ast.parse(source).body:
            if isinstance(node, ast.FunctionDef):
                name = node.name
            elif isinstance(node, ast.Assign) and isinstance(node.targets[0], ast.Name):
                name = node.targets[0].id
            else:
                continue
            if name in SHARED:
                digest.update(ast.get_source_segment(source, node).encode() + b"\0")
    except (OSError, SyntaxError) as error:
        raise ValueError("missing or invalid verifier schedule input") from error
    if digest.hexdigest() != REVIEWED:
        raise ValueError("verifier adapter or shared schedule changed, review the call path before repinning")
    inventory = model.reviewed_source_inventory(repo)
    return {"proof_and_provider_sha256": inventory["aggregate_sha256"],
            "adapter_and_formulas_sha256": digest.hexdigest(),
            "adapter_paths": list(DEPENDENCIES), "shared_definitions": sorted(SHARED)}


def _field_costs(backend: dict, ell: int, constraints: int) -> dict:
    """Expand field.rs, universal_hash.rs and quicksilver/verifier.rs by phase."""
    relation = backend["relation"]
    revealed = backend["arithmetic"]["gf256_times_gf768"]
    fetches = ell + relation["witness_fetches"]
    products = {
        "leaf_affine": revealed, "vole_hash_rows_and_head_masks": 4 * (ell + 6),
        "vole_finalize": 4, "d_tilde": 4, "delta_powers": 7, "booleanity": ell,
        "relation": relation["multiplications"], "alignment": relation["degree_alignment_multiplications"],
        "stream_lifts": constraints, "zk_hash": constraints, "mask_keys": 6,
        "zk_finalize": 2, "coefficients": 6,
    }
    full = sum(products.values())
    scalar = ell + 6 + constraints
    adds = (5 * (ell + 6) + 8 + 4 + fetches + ell + relation["constraint_system_additions"]
            + 2 * constraints + 6 + 2 + 6)
    bits = fetches + relation["public_bit_constructions"]
    limbs = 16 * full + 4 * scalar + 48 * revealed
    checks = {"gf256_full_multiply_upper_bound": full, "gf256_mul_u64": scalar, "gf256_mul_bit": bits,
              "gf256_add_upper_bound": adds, "clmul64_calls_upper_bound": limbs}
    if constraints != ell + relation["constraints"] or any(
            backend["arithmetic"][key] != value for key, value in checks.items()):
        raise ValueError("inconsistent verifier arithmetic")
    # LeafHash + affine check. Remaining decodes are delta twice, ten masks,
    # two hash seeds, Q, u_tilde, every coordinate and six masks/coefficients.
    decoded256 = 3 * revealed + 2 + 10 + (8 + 3) + ell + 4 + fetches + 6 + 6
    decoded_words = 4 * decoded256 + 12 * 2 * revealed
    encoded_words = 4 * (revealed + 4 + 1) + 12 * revealed
    product_words = 8 * full + 5 * scalar + 16 * revealed
    high = 4 * full + scalar + 4 * revealed
    return {
        "full_products_by_phase": products,
        "coordinate_checked_multiply_and_add_pairs": fetches,
        "coordinate_masked_bit_reads": fetches,
        "degree_sum_checks": relation["constraint_system_additions"],
        "degree_product_checks": relation["multiplications"],
        "constraint_admissions": constraints, "stream_finishes": 1,
        "addition_word_xors": 4 * adds + 12 * revealed, "bit_mask_word_ands": 4 * bits,
        "field_decode_le_words": decoded_words, "field_encode_le_words": encoded_words,
        "decode_limb_array_init_bytes": 8 * decoded_words,
        "decode_word_scratch_zero_init_copy_and_zeroize_bytes_each": 8 * decoded_words,
        "encoded_array_init_and_copy_bytes_each": 8 * encoded_words,
        "product_buffer_init_and_zeroize_bytes_each": 8 * product_words,
        "reduced_output_init_and_copy_bytes_each": 8 * (product_words - high),
        "reduction_high_word_clears": high, "reduction_tap_visits": 4 * high,
        "reduction_shift_xor_pairs": 7 * high, "accumulation_word_xors": 2 * limbs,
        "field_products": full + scalar + revealed,
        "alternative_word_product_paths": {
            "hardware_carryless_products": limbs,
            "portable": {"bmul64": 2 * limbs, "wrapping_mul": 32 * limbs, "reverse_bits": 3 * limbs,
                         "ands": 24 * limbs, "xors": 24 * limbs, "ors": 6 * limbs, "shifts": limbs},
        },
    }


def _prg_costs(backend: dict, leaves: int, revealed: int, width: int) -> dict:
    """Prg::fill uses batches of eight blocks, including short final batches."""
    batches = [0] * 8
    for count, size in ((leaves - 1, 64), (revealed, 144), (revealed, width)):
        groups, tail = divmod((size + 15) // 16, 8)
        batches[7] += count * groups
        if tail:
            batches[tail - 1] += count
    calls = leaves - 1 + 2 * revealed
    blocks = sum(index * count for index, count in enumerate(batches, 1))
    prg = backend["prg"]
    if (blocks != prg["aes256_input_blocks_upper_bound"]
            or sum(batches) != prg["encrypt_slice_calls_upper_bound"]
            or calls != prg["aes256_provider_constructions_upper_bound"]):
        raise ValueError("inconsistent AES schedule")
    # vendored fixslice u64 has four parallel lanes. An individual block
    # can still execute an entire batch. Do not assume tail coalescing.
    return {
        "encrypt_calls_by_slice_length_1_to_8": batches,
        "aes256_key_inputs_bytes": 32 * calls,
        "provider_drops": calls, "length_checks_fill_and_fill_bits": calls + revealed,
        "iv_le_u32_decodes": 2 * calls, "tweak_and_counter_u32_adds": calls + 2 * blocks,
        "block_setup_copy_bytes": 16 * blocks,
        "block_array_init_and_zeroize_bytes_each": 128 * calls,
        "output_piece_copies": blocks, "output_copy_bytes": prg["expanded_output_bytes_upper_bound"],
        "logical_aes256_encryption_rounds": 14 * blocks,
        "fixslice_soft_lane_rounds_upper_bound": 4 * 14 * blocks,
    }


def _backend(row: str, role: str, seats: int, tables: dict) -> dict:
    """One proof::verify, including fixed field decode and reconstruction."""
    work = model.backend_schedule(row, role, seats, tables)
    tau, grind, opening, gates = model.ROWS[row]
    ell, constraints = model.ROLES[role]
    delta = 256 - grind
    depth, longer = divmod(delta, tau)
    leaves = (tau + longer) << depth
    revealed = leaves - tau
    width = (ell + 10 * (depth + bool(longer)) + 7) // 8
    gate_words = (gates + 63) // 64
    nodes = 2 * leaves - 1
    # raw codec slices decommitment as one field, then checks both parts.
    layout = model.proof_layout(row, role)
    if sum(layout.values()) != front.PROOF_BYTES[row, role]:
        raise ValueError("inconsistent verification proof length")
    work["codec_and_tree"] = {
        "proof_length_checks_before_backend": 2, "proof_length_checks_in_codec": 1,
        "namespace_length_checks": 2, "extended_context_nonempty_checks": 1,
        # params_for calls total_constraints -> sizes and ProofParams::new.
        # QuickSilver later calls sizes a second time when checking the keys.
        "proof_parameter_derivations": 1, "witness_size_validations": 3,
        "quicksilver_witness_size_validations": 2, "proof_params_witness_size_validations": 1,
        "proof_params_constraint_range_validations": 1, "proof_mu_length_checks": 1,
        "tree_shape_validations": 2, "transcript_input_and_output_length_checks": 1 + 4 + 4 + 2 + 1,
        "transcript_iv_and_challenge_zero_init_bytes": 16 + 264 + 104 + 32,
        "borrowed_proof_field_slices": len(layout), "proof_payload_bytes": sum(layout.values()),
        "fixed_iv_salt_counter_conversions": 3, "counter_limit_tests": 1, "counter_evaluations": 1,
        "grinding_retries": 0, "mult_correction_padding_row_visits": 10,
        "mult_correction_padding_bit_tests": 20 * (-gates % 8),
        "challenge_decodes": 2, "hidden_u16_pushes": 2 * tau, "hidden_index_checks": 2 * tau,
        "mark_flag_initializations": 2 * nodes, "marked_leaf_writes": 2 * tau,
        "key_seed_commitment_zero_init_bytes": 32 * (nodes + leaves) + 64,
        "revealed_node_key_copy_bytes": 32 * opening, "seed_copy_bytes": 32 * revealed,
        "offset_entries": tau + 1, "hidden_index_copy_bytes": 2 * tau,
        "leaf_expansion_init_and_zeroize_bytes_each": 144 * revealed,
        "leaf_field_and_affine_zeroize_bytes": (3 * 96 + 32 + 4 * 32) * revealed,
        "leaf_hash_output_copy_bytes": 96 * revealed,
        "leaf_key_seed_commitment_length_checks": (3 + 3 + 4) * revealed,
        "leaf_hash_key_vector_hash_and_commitment_scratch_init_bytes": 128 + 64 + 112,
        "commitment_scratch_zeroize_bytes": 112,
    }
    # Layout::new calls tree_degree(i), residue_offset(i), tree_modulus(i).
    # residue_offset sums each earlier degree, it is not a constant lookup.
    prefixes = tau * (tau - 1) // 2
    work["crt_and_vole"] = {
        "runtime_embedded_table_lookups": 1, "layout_dimension_and_tree_checks": 4 + 2 * tau,
        "modulus_reads": 2 * tau + prefixes, "modulus_degree_calls": tau + prefixes,
        "residue_prefix_additions": prefixes, "tree_pushes": tau,
        "matrix_vector_calls": 2 + 2 * 10, "matrix_column_calls": 2,
        "matrix_length_checks": 2 * (2 + 2 * 10 + 2),
        "matrix_vector_output_zero_words": 4 + gate_words + 2 * 10 * 4,
        "matrix_column_output_zero_bytes": gates * 32 + 256 * width,
        "instance_seed_and_column_length_checks": 2 * tau, "hidden_checks": tau,
        "conversion_fold_while_tests": leaves + revealed, "correction_index_bit_tests": delta - depth - bool(longer),
        "fold_stack_current_init_and_zeroize_bytes_each": (delta + tau) * width,
        "hidden_current_fill_bytes": tau * width,
        "column_init_and_fold_fill_bytes_each": delta * width, "column_zeroize_bytes": delta * width,
        "packed_load_word_decodes": 4 + 10 * gate_words, "packed_store_word_encodes": 4 * 11,
        "packed_load_word_and_scratch_init_bytes_each": 8 * (4 + 10 * gate_words),
        "packed_load_copy_bytes": 32 + 10 * ((gates + 7) // 8),
        "packed_store_fill_and_copy_bytes_each": 32 * 11,
        "delta_init_bytes": 32, "h5_output_init_bytes": 2 * gates,
        "head_copy_bytes": 32 * delta, "head_label_init_and_zeroize_bytes_each": 32 * (delta + gates),
        "h5_level_label_and_bit_count_checks": 3 * gates, "h5_output_zeroize_bytes": 2 * gates,
        "mask_product_init_and_zeroize_bytes_each": 2 * 32, "lifted_init_and_zeroize_bytes_each": 256 * width,
        "row_and_mask_output_init_bytes": 32 * (ell + 10), "commitment_copy_bytes": 64,
        "selector_share_delta_gate_init_words": 4 + 10 * 4 + 4 + 12 * gate_words,
    }
    permutations = 2 if role == "registration" else 3
    selectors = 0 if role == "registration" else seats
    work["relation_control"] = {
        "linear_source_init_and_assignment_entries_each": 1600,
        "scratch_and_selector_key_init_and_zeroize_each": 3840 + selectors,
        "selector_temporary_key_zeroize": 6 if selectors else 0,
        "transition_input_wires": 1600 * permutations, "committed_state_coordinates": 17600 * permutations,
        "theta_parity_entries": 320 * 24 * permutations, "theta_column_entries": 320 * 24 * permutations,
        "theta_output_entries": 1600 * 24 * permutations,
        "nonlinear_output_entries": 23 * 1600 * permutations + (2560 if selectors else 1536),
        "iota_bit_tests": 64 * 24 * permutations,
        "selector_prefix_entries": 64 if selectors else 0, "selector_products": selectors,
        "public_list_bit_tests": 1024 * selectors,
        "booleanity_coordinates": ell, "quicksilver_input_length_checks": 5,
        "hash_seed_decode_elements": 8 + 3, "hash_seed_point_u64_decodes": 2,
        "hash_and_seed_zeroize_bytes": 32 * (8 + 13 + 5) + 4 * 8,
        "decoded_and_tail_mask_zeroize_bytes": 32 * (10 + 4),
        "d_tilde_and_coefficient_copy_bytes": 128 + 224,
    }
    work["field"] = _field_costs(work, ell, constraints)
    work["prg_detail"] = _prg_costs(work, leaves, revealed, width)
    return work


def _model_frame(tag: bytes, fields: tuple[int, ...]) -> dict:
    """The model's write_frame precomputes prefixes before its second loop."""
    return {
        "tag": tag.decode("ascii"), "fields": list(fields),
        "frame_bytes": 4 + len(tag) + 4 * len(fields) + sum(fields),
        "sink_absorb_calls": 3 + 2 * len(fields), "field_iterations": 2 * len(fields),
        "length_le_encode_bytes": 4 + 4 * len(fields), "tag_ascii_bytes_upper_bound": len(tag),
        "fallible_integer_conversions": 2 + len(fields), "prefix_pushes": len(fields),
    }


def _worker(valid_lengths: tuple[int, ...], caps: tuple[int, ...]) -> dict:
    """One normal-return in-memory diagnostic invocation, in copy order.

    Both workers check the borrowed lengths, debit before copying and retain
    that full debit even on rejection. The standalone preparer replaces file
    I/O with a copy into a zero-filled Vec. The V1 worker uses two to_vec calls.
    """
    if len(caps) not in (1, 2) or len(valid_lengths) != len(caps) or any(
            not 0 <= size <= cap for size, cap in zip(valid_lengths, caps, strict=True)):
        raise ValueError("invalid worker input lengths")
    return {
        "copy_order": ["test_record"] if len(caps) == 1 else ["envelope", "context"],
        "input_cap_checks": len(caps), "budget_checks": 2, "budget_subtractions": 2,
        "admitted_call_units": 1, "byte_debit": "sum of actual borrowed lengths",
        "refunds": 0, "owned_copy_calls": len(caps),
        "valid_copy_bytes_max": sum(valid_lengths), "admitted_copy_bytes_max": sum(caps),
        "explicit_zero_fill_before_copy_bytes_max": sum(caps) if len(caps) == 1 else 0,
        "individual_length_rechecks": len(caps), "normal_return_input_drops": len(caps),
    }


def _norito(adapter: dict) -> dict:
    """Outer V1 frame passes, excluding nested serializer and provider internals.

    to_bytes_bounded measures, writes and checksums. An admission decode
    checksums its payload, decodes it, then compares its exact re-encoding.
    compare_typed_frame normally checksums the matching payload once more.
    With thread work accounting it calls write_typed_payload_frame instead,
    computing both a measured and a written checksum. Keep those modes apart.
    """
    encoded = adapter["norito_enc_bytes"]
    decoded = adapter.get("norito_valid_input_bytes", [])
    measured = adapter.get("norito_validation_length_frames", [])
    written = sum(size - 40 for size in encoded)
    read = sum(size - 40 for size in decoded)
    return {
        "adapter_header_checks": len(encoded) + len(decoded),
        "schema_identity_requests_without_cache_discount": 2 * len(encoded) + 3 * len(decoded),
        "encode_measure_and_write_payload_bytes_each": written,
        "encode_header_zero_init_bytes": 40 * len(encoded),
        "validation_count_only_payload_bytes": sum(size - 40 for size in measured),
        "valid_decode_payload_bytes": read, "valid_exact_compare_frame_bytes": sum(decoded),
        "initial_decode_crc64_input_cap_bytes": sum(size - 40 for size in adapter.get("norito_decode_input_caps", [])),
        "valid_alternative_modes": {
            "ordinary": {"comparison_serializations": len(decoded), "crc64_payload_bytes": written + 2 * read},
            "thread_work_accounting": {"comparison_serializations": 2 * len(decoded),
                                       "crc64_payload_bytes": written + 3 * read},
        },
    }


def _canonical(role: str, seats: int) -> tuple[list, list, dict]:
    """Additional work around ordinary verification in the V1 typed adapters."""
    # HashWire32 has three compact prefixes, two u16s and 32 bytes.
    network, identifier, authority, body_role = 40 + 32, 40 + 39, 40 + 64, 40 + 4
    body = 40 + 4 + 32 + 2 * 39 + 4
    body_hash = front.frame_charge(b"PARL/BODY/v1", (16, body), "hash")
    frames = front.frames(role, seats, False)
    if role == "registration":
        # RegistrationStatement::new constructs B, verify compiles one profile.
        fields = (body, network, authority, identifier, identifier, identifier, body_role, 64, 128)
        proof = [body_hash, *frames[:3],
                 front.frame_charge(b"PARL/REG-AUTH/v1", (16, 3, 64, *fields), "hash"),
                 front.frame_charge(b"PARL/MU/REG/v1", (*fields, 64), "vec")]
        account = 40 + 8 + 50
        return proof, [_model_frame(b"PARL/AUTHORITY/v1", (account,))], {
            "entry": "verify_registration_v1", "outer_proof_length_checks": 1,
            "binding_body_checks": 2, "opaque_bound_checks": 7,
            "opaque_field_copy_bytes": sum(fields[:7]), "norito_enc_bytes": [account, *fields[:7]],
        }

    # decode_canonical_bounded, ScopedBallotContextV1::new, check_block_ballot_v1.
    # Use the maximum N=10, K=17. Compact prefixes grow at 2**14 for L.
    roster = 8 + 130 * seats
    roster_prefix = 2 if roster < 16384 else 3
    context = 803 + 130 * seats + 170 + 17 + roster_prefix + 2
    sealed_list = 40 + 65 + 65 + 3 + roster_prefix + roster
    policy = 40 + 306 + 170 + 17 + 2
    authorization, envelope = 233418, 233455
    list_hash = front.frame_charge(b"PARL/LIST/v1", (16, 64, 2, 128 * seats), "hash")
    scope_hash = front.frame_charge(b"PARL/SCOPE/v1", (16, network, 64, identifier, identifier), "hash")
    # PreimageDigest::policy + one update has the whole-field charges except
    # that finalize checks only the outstanding byte count, not field count.
    policy_hash = front.frame_charge(b"PARL/POLICY/v1", (16, policy), "hash")
    policy_hash["explicit_incomplete_or_missing_checks"] -= 1
    proof = [*frames[:3], body_hash, list_hash, policy_hash, scope_hash, list_hash,
             frames[3], *frames[:3], *frames[4:]]
    model_frames = [
        _model_frame(b"PARL/STAMP-PAYLOAD/v1", (authorization, context)),
        _model_frame(b"PARL/STAMP-WORK/v1", (64, 32)),
        _model_frame(b"PARL/ENVELOPE/v1", (envelope,)),
    ]
    return proof, model_frames, {
        "entry": "bounded context decode + ScopedBallotContextV1::new + check_block_ballot_v1",
        "norito_decode_input_caps": [163840, 262144], "norito_valid_input_bytes": [context, envelope],
        "norito_enc_bytes": [body, policy, network, identifier, identifier, context, authorization],
        "norito_context_and_sealed_list_length_walks_each": 2,
        "norito_validation_length_frames": [context, context, sealed_list, sealed_list],
        "context_validations": 2, "policy_validations": 2, "lifecycle_window_checks": 2 * 8,
        "enactment_delay_range_checks": 2, "binding_capacity_validations": 2,
        "required_body_order_pair_tests": 2 * 9,
        "required_body_visits_after_order_check": 2 * 10 * (1 + 1 + 2 + 1),
        "required_body_rejection_walk_cap_per_decode": 1000,
        "derived_digest_comparison_bytes": 3 * 64, "compiled_profile_comparison_bytes": 64,
        "network_comparisons": 3, "scope_comparisons_including_lookup": 3,
        "envelope_profile_comparisons": 2, "stamp_leading_zero_byte_tests": 64,
        "stamp_difficulty_tests": 1, "stamp_search_iterations": 0,
        "authorization_proof_clone_bytes": 233012,
        "opaque_field_copy_bytes": body + network + 2 * identifier,
        # context.validate twice, sealed_list and proof_list_v1 validate the
        # model list, then SealedList::new and VoteStatement::validate.
        "ordered_list_checks": 6, "ordered_list_pair_tests": 6 * (seats - 1),
        "ordered_list_compare_bytes": 6 * (seats - 1) * 128,
        "sealed_model_clone_proof_conversion_statement_copy_bytes": 3 * 128 * seats,
    }


def _path(row: str, role: str, seats: int, path: str, backend: dict) -> dict:
    """Compose one entry with its hashes and the shared proof verification."""
    cold = path == "standalone_test_record"
    public = front.case_charge(row, role, seats, cold)
    frames, model_frames = public["frames"], []
    adapter = {"outer_proof_length_checks": 1}
    worker = None
    prep = public["public_preparation"]
    if path == "canonical_v1":
        if row != "candidate":
            raise ValueError("V1 has no comparator path")
        frames, model_frames, adapter = _canonical(role, seats)
        adapter["norito"] = _norito(adapter)
        if role == "vote":
            # Copy order is envelope then context, opposite the decode order.
            worker = _worker(tuple(reversed(adapter["norito_valid_input_bytes"])),
                             tuple(reversed(adapter["norito_decode_input_caps"])))
            # All list concatenations, including derive_checked and statement.new.
            prep.update(list_concat_calls=6, list_concat_copy_bytes=6 * 128 * seats,
                        list_concat_entry_iterations=6 * seats, list_size_u16_encode_bytes=2 * 5)
            # Stamp after derivation of the scope, envelope digest after proof.
            ordered = frames[:7] + model_frames[:2] + frames[7:] + model_frames[2:]
        else:
            ordered = model_frames + frames
    elif cold:
        worker = _worker((public["canonical_record_bytes_max"],), (425984,))
        # Decode a statement before compiling the second profile. Vote
        # validates the decoded list again before Profile::new in verify.
        ordered = frames[:3] + frames[6:-2] + frames[3:6] + frames[-2:]
    else:
        raise ValueError("unknown verifier entry")
    profiles = sum(frame["tag"] == "PARL/DESC/v1" for frame in frames)
    profile = front.profile_charge(row, profiles)
    # A CRT SHAKE is not framed. Every DESC vector is SHA3 hashed after
    # construction. Each MU vector is SHAKE hashed with PREFIX and suffix.
    totals = {key: sum(item[key] for item in backend["sponges"].values())
              for key in ("calls", "absorbed_bytes", "squeezed_bytes", "keccak_f1600")}
    shake = totals["calls"] + profiles + 1
    proof_sha3 = len(frames) - 1
    inputs = []
    for frame in ordered:
        tag = frame["tag"]
        if tag == "PARL/DESC/v1":
            inputs.append(("CRT_BYTES", profile["crt_byte_collect_bytes"] // profiles, 136))
        message = tag.startswith("PARL/MU/")
        inputs.append((tag, frame["frame_bytes"] + (78 if message else 0), 136 if message else 72))
    hashes = []
    for tag, size, rate in inputs:
        permutations = model.sponge_permutations(size, 64, rate)
        hashes.append({"tag": tag, "absorbed_bytes": size, "rate": rate, "keccak_f1600": permutations})
        totals["calls"] += 1
        totals["absorbed_bytes"] += size
        totals["squeezed_bytes"] += 64
        totals["keccak_f1600"] += permutations
    totals["logical_rounds"] = 24 * totals["keccak_f1600"]
    totals["padding_byte_xors"] = 2 * totals["calls"]
    # Only the proof implementation uses the erasing sponge. SHAKE finalization
    # also drops an XofOutput. Challenge3::at clones the pre-counter state once.
    totals["proof_state_init_bytes"] = 200 * (shake + proof_sha3)
    totals["proof_state_clone_bytes"] = 200
    totals["proof_state_zeroize_bytes"] = 200 * (2 * shake + proof_sha3 + 1)
    return {
        "entry": path, "adapter": adapter, "diagnostic_worker": worker, "test_record_decoder": public["decoder"],
        "profile": profile, "profile_table_lookups": profiles,
        "profile_and_runtime_table_search_visits": 8 * (profiles + 1),
        "public_preparation": prep, "model_frames": model_frames,
        "proof_frame_charges": {key: sum(frame[key] for frame in frames)
                                for key, value in frames[0].items() if isinstance(value, int)},
        "frontend_hashes": hashes, "all_hashes_including_backend": totals,
    }


def report(repo: Path = ROOT) -> dict:
    """Return the reviewed source schedule, refusing drift before and after."""
    source = _source(repo)
    cases = []
    for row in model.ROWS:
        tables = model.table_inventory(repo, row)
        if tables["canonical_words"] != front.ROWS[row][1]:
            raise ValueError("profile word count differs from embedded tables")
        for role in model.ROLES:
            seats = 1000 if role == "vote" else 3
            backend = _backend(row, role, seats, tables)
            entries = ["standalone_test_record"]
            if row == "candidate":
                entries.append("canonical_v1")
            cases.append({"row": row, "role": role, "seats": seats if role == "vote" else None,
                          "backend": backend,
                          "paths": [_path(row, role, seats, path, backend) for path in entries]})
    if _source(repo) != source:
        raise ValueError("verifier sources changed while preparing the schedule")
    return {
        "schema": "parliament-ballot-verifier-schedule-v1", "source": source, "cases": cases,
        "profile_qualified": False, "complete_physical_certificate": False,
        "backend_after_mu": [
            "proof context and parameters", "codec and opening shape", "CRT lookup", "H4",
            "VOLE layout", "BAVC reconstruction with H0 and H1", "small VOLE folding",
            "gate labels and H5", "mask tags", "CRT lift and transpose", "challenge_1",
            "VOLEHash and D_tilde", "challenge_2", "Booleanity and relation with ZKHash",
            "coefficient evaluation", "challenge_3 and final comparison",
        ],
        "boundary": [
            "Use one path and one backend. Every count is an upper bound in the named source units. "
            "Breakdowns overlap their totals. Never sum unlike units or alternative provider paths.",
            "One full reservation covers early refusal and late challenge mismatch. The largest list "
            "and opaque fields bound shorter paths. Roster order tests in public_preparation concern "
            "statement validation only and are included in the canonical adapter total.",
            "The typed registration starts at verify_registration_v1 after transaction admission "
            "and has no canonical worker. The diagnostic debit and copy operations apply only to "
            "the in-memory workers. The recorded caps include admitted malformed inputs.",
            "The Norito pass breakdown covers the outer frames of structurally valid inputs. "
            "Only the initial decode CRC ceiling applies to arbitrary admitted bytes. Schema "
            "identity requests and CRC checks are separate from the SHA3/SHAKE totals.",
            "The vote starts with externally authenticated context and trusted body/network. "
            "It excludes history authentication, stamp mining, execution and nullifier lookup.",
            "Norito calls, provider construction, encryption, permutations, typed validation, drops and "
            "buffer operations are source interfaces. Logical zeroization covers named payloads only. "
            "Compiler moves, iterator lowering, provider-internal setup and batching, allocator, "
            "exceptional diagnostics and physical costs require separate evidence.",
        ],
    }


if __name__ == "__main__":
    print(json.dumps(report(), sort_keys=True, indent=2))
