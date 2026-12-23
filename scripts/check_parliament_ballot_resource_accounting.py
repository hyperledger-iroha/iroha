#!/usr/bin/env python3
"""Recompute canonical V1 and standalone ballot resource schedules.

Requires Python 3.11+ and the repository fixtures, without environment variables
or third-party packages. This read-only diagnostic keeps conditional source
bounds separate from a full physical certificate. --require-complete fails
while any required evidence is missing. Run --help for options.
"""

from __future__ import annotations

import argparse
import hashlib
import json
from pathlib import Path
import re
import tomllib

ROOT = Path(__file__).resolve().parents[1]
ROWS = {"candidate": (33, 8, 229, 704), "comparator": (22, 6, 225, 696)}
ROLES = {"registration": (35840, 72576), "vote": (53504, 108931)}
OPEN_TERMS = (
    "Verifier schedule correspondence for compiled providers and exceptional paths",
    "All-input typed allocation correspondence and occupied prefix, native stack completion and TLS/direct-system storage",
)

RUST_REVISION = "58cf8f9c35b355199727627d07ae34a4e2846d67"
# Updating this pin requires reviewing the symbolic schedules against the new
# implementation, not merely accepting changed hashes.
# See docs/validation/parliament_ballot_resource_bindings_20261221. The field
# multiplier still takes one carry-less product per ordered pair of limbs.
# clmul64_calls_upper_bound counts those logical products on both paths.
REVIEWED_RUST_SOURCE_SHA256 = "3ad210059dec9f429b40d7f3929aac62b0bb3e21638c8c61656e7f3887a6f935"
SOURCE_DIRECTORIES = ("crates/iroha_zkp_vole/src", "crates/iroha_parliament_ballot_proof/src", "vendor/aes/src")
SOURCE_MANIFESTS = ("Cargo.toml", "rust-toolchain.toml", "vendor/aes/Cargo.toml",
                    "crates/iroha_zkp_vole/Cargo.toml", "crates/iroha_parliament_ballot_proof/Cargo.toml")
# The workspace crates built from those directories. Their locked dependencies,
# including the vendored aes package, are pinned as resolved. Other workspace
# members can change Cargo.lock freely.
LOCKED_ROOTS = ("iroha_parliament_ballot_proof", "iroha_zkp_vole")
PROVIDER_LAYOUT_RECEIPT = Path(
    "docs/validation/parliament_ballot_resource_accounting_20261104/provider-layout.json"
)
REVIEWED_PROVIDER_LAYOUT_SHA256 = "3483a68bc29109f62a05dd266d10db36e026f63c258bb02ebfca72b55d4ec42c"
# Rust 1.99.1 runtime allocation review and fresh eight-target/mode provider
# probes are retained beside PROVIDER_LAYOUT_RECEIPT. Formulas are unchanged.
# Requested Layout sizes do not include malloc rounding or internal storage.
ALLOC_SOURCE_SHA256 = {
    "raw_vec/mod.rs": "cda0e96514e65a55b8ed559b02b7bc5f2dcb7854695a501ac0b03b0eeab0361c",
    "vec/mod.rs": "e0c798ff16cf1770ef3266d28440d93dd65402b3afe1df4e184f15af17fb1e3e",
    "vec/spec_extend.rs": "a0816ad0f39b947889771bf06930bf8e0c4ce794846d83863349697ec7c415ec",
    "vec/spec_from_iter.rs": "393d1f28cfc8d28d80e142cef6b612aae9b484160969cfa0c9f97bb894534807",
    "vec/spec_from_iter_nested.rs": "f3c1a06f43734a65e102b6a107e2fd5adadd7d94d9a226d6ffe1610d1e7e1466",
    "alloc.rs": "3949baaebc3310d1a88a097d3b31b02445bfcad74b196ea4f6ea776de368ab97",
}


def sponge_permutations(input_bytes: int, output_bytes: int, rate: int = 136) -> int:
    """Count this implementation's absorb, pad and squeeze permutations."""
    if input_bytes < 0 or output_bytes < 0 or rate <= 0:
        raise ValueError("invalid sponge dimensions")
    return input_bytes // rate + 1 + max(0, (output_bytes - 1) // rate)


def growing_vec_bound(length: int, element_bytes: int = 1, reallocating: bool = False) -> int:
    """Bound a grow-only Vec from empty under the pinned RawVec algorithm.

    Every reserve's requested length must be at most the final length. The
    extra old allocation during realloc is included when requested. This is
    not a bound on allocations made internally by the system allocator.
    """
    if length < 0 or element_bytes <= 0:
        raise ValueError("invalid vector dimensions")
    if length == 0:
        return 0
    minimum = 8 if element_bytes == 1 else 4 if element_bytes <= 1024 else 1
    capacity = max(minimum, 2 * length)
    return (capacity + (capacity // 2 if reallocating else 0)) * element_bytes


def vec_append_schedule(parts: tuple[int, ...], element_bytes: int = 1, initial: int = 0) -> dict[str, int]:
    """Model pinned RawVec reserve calls for a known sequence of appends."""
    if initial < 0 or element_bytes <= 0 or any(part < 0 for part in parts):
        raise ValueError("invalid append schedule")
    length = capacity = initial
    peak = initial
    requests = initial
    count = int(initial > 0)
    minimum = 8 if element_bytes == 1 else 4 if element_bytes <= 1024 else 1
    for part in parts:
        length += part
        if length > capacity:
            new = max(minimum, 2 * capacity, length)
            peak = max(peak, capacity + new)
            capacity = new
            requests += capacity
            count += 1
    return {"length_bytes": length * element_bytes, "capacity_bytes": capacity * element_bytes,
            "with_realloc_overlap_bytes": peak * element_bytes,
            "sum_requested_bytes": requests * element_bytes, "allocation_or_reallocation_calls": count}


def frame_allocation(tag: bytes, fields: tuple[int, ...]) -> dict[str, int]:
    """Capacity/overlap for frame_bytes' separate prefix and field appends."""
    frame_size(tag, fields)
    parts = (2, len(tag), 2) + tuple(part for length in fields for part in (4, length))
    return vec_append_schedule(parts)


def parse_rust_array(source: str, name: str, element: str = "u64") -> list[int]:
    """Read only a generated integer array, rejecting missing/ambiguous syntax."""
    matches = re.findall(rf"pub static {re.escape(name)}: \[{element}; (\d+)\] = \[(.*?)\];", source, re.S)
    if len(matches) != 1:
        raise ValueError(f"expected exactly one {name} array")
    count, body = matches[0]
    tokens = [token.strip().replace("_", "") for token in body.split(",") if token.strip()]
    if len(tokens) != int(count) or any(not re.fullmatch(r"0x[0-9a-fA-F]+|[0-9]+", token) for token in tokens):
        raise ValueError(f"malformed {name} array")
    values = [int(token, 0) for token in tokens]
    if any(value >= 1 << int(element[1:]) for value in values):
        raise ValueError(f"overflow in {name}")
    return values


def matrix_weight(words: list[int], rows: int, columns: int) -> int:
    """Count actual fixed public matrix entries, checking shape and padding."""
    stride = (columns + 63) // 64
    if rows <= 0 or columns <= 0 or len(words) != rows * stride:
        raise ValueError("invalid matrix shape")
    for row in range(rows):
        if columns % 64 and words[(row + 1) * stride - 1] >> (columns % 64):
            raise ValueError("nonzero matrix padding")
    return sum(word.bit_count() for word in words)


def table_inventory(repo: Path, row: str) -> dict:
    """Derive the CRT byte count and weights from the frozen embedded tables."""
    suffix = "f" if row == "candidate" else "s"
    path = Path(f"crates/iroha_zkp_vole/src/crt/generated/faest_256{suffix}_tables.rs")
    source = (repo / path).read_text()
    tau, grind, _, gates = ROWS[row]
    delta = 256 - grind
    arrays = {name: parse_rust_array(source, name, "u16" if name == "TREE_MODULI" else "u64")
              for name in ("TREE_MODULI", "M_TREE", "F", "G", "W_TREE", "W_GATE", "W_CRT")}
    if len(arrays["TREE_MODULI"]) != tau:
        raise ValueError("wrong CRT row")
    dimensions = {"G": (gates, delta), "W_TREE": (256, delta),
                  "W_GATE": (256, gates), "W_CRT": (256, delta)}
    matrices = {}
    for name, (height, width) in dimensions.items():
        matrices[name] = {"rows": height, "columns": width,
                          "set_bits": matrix_weight(arrays[name], height, width),
                          "all_bits_upper_bound": height * width}
    return {"source": str(path), "sha256": hashlib.sha256((repo / path).read_bytes()).hexdigest(),
            "canonical_words": 5 + sum(map(len, arrays.values())), "matrices": matrices}


def relation_operations(role: str, seats: int = 3) -> dict[str, int]:
    """Bound the actual evaluator schedule, including degree alignment.

    P is the list's bit weight and Z its nonempty bit columns. We use safe
    P<=1024*S and Z<=1024; these maxima need not be jointly realizable by a
    valid sorted distinct list. Constraint lifting/hash is counted separately.
    """
    if not 3 <= seats <= 1000:
        raise ValueError("seats must be in 3..=1000")
    if role == "registration":
        return {"constraint_system_additions": 340780, "multiplications": 75136,
                "degree_alignment_multiplications": 192044, "witness_fetches": 35968,
                "constraints": 36736, "public_list_bit_tests": 0,
                "public_bit_constructions": 2 * 1216 + 75136 + 2 * 86 + 1536}
    if role != "vote":
        raise ValueError("invalid role")
    return {"constraint_system_additions": 512005 + seats + 1024 * seats,
            "multiplications": 113024 + seats, "degree_alignment_multiplications": 288840 + 1024,
            "witness_fetches": 54016 + 2 * seats, "constraints": 55427,
            "public_list_bit_tests": 1024 * seats,
            "public_bit_constructions": 3 * 1216 + 112960 + 3 * 86 + 1536 + 3}


def backend_schedule(row: str, role: str, seats: int, tables: dict) -> dict:
    """Separate arithmetic, PRG, sponge and loop units without cycle prices."""
    tau, grind, opening, gates = ROWS[row]
    ell, constraints = ROLES[role]
    delta = 256 - grind
    short, long_count = divmod(delta, tau)
    depths = [short + 1] * long_count + [short] * (tau - long_count)
    leaves = sum(1 << depth for depth in depths)
    revealed = leaves - tau
    width = (ell + 10 * max(depths) + 7) // 8
    relation = relation_operations(role, seats)
    # Every internal GGM node is an upper bound; hidden paths are skipped.
    internal = leaves - 1
    matrix = tables["matrices"]
    full = (revealed + 4 * (ell + 6) + 8 + 7 + 2 * ell + constraints + 14
            + relation["multiplications"] + relation["degree_alignment_multiplications"]
            + relation["constraints"])
    additions = (5 * (ell + 6) + 12 + 2 * ell + 2 * constraints + 14
                 + relation["constraint_system_additions"] + relation["witness_fetches"])
    # Input lengths include the 77-byte prefix and one domain byte. H5 is
    # two permutations here, despite squeezing only two bytes.
    hashes = {
        "H0": [(77 + 16 + 1, 128)],
        "H1_vectors": [(77 + (1 << depth) * 112 + 1, 64) for depth in depths],
        "H1_outer": [(77 + 64 * tau + 1, 64)],
        "H4": [(77 + 16 + 64 + 1, 16)],
        "challenge_1": [(77 + 64 + 64 + (tau - 1) * (ell // 8) + 10 * ((gates + 7) // 8) + 16 + 32 + 1, 264)],
        "challenge_2": [(77 + 264 + 128 + 128 + ell // 8 + 1, 104)],
        "challenge_3": [(77 + 104 + 224 + 4 + 1, 32)],
        "H5": [(77 + 16 + 32 + 4 + 32 + 1, 2)] * gates,
    }
    sponge = {name: {"calls": len(parts), "absorbed_bytes": sum(x for x, _ in parts),
                     "squeezed_bytes": sum(y for _, y in parts),
                     "keccak_f1600": sum(sponge_permutations(x, y) for x, y in parts)}
              for name, parts in hashes.items()}
    return {
        "arithmetic": {"gf256_full_multiply_upper_bound": full,
                       "gf256_mul_u64": ell + 6 + constraints,
                       "gf256_mul_bit": ell + relation["witness_fetches"] + relation["public_bit_constructions"],
                       "gf256_add_upper_bound": additions,
                       "gf256_times_gf768": revealed, "gf768_add": revealed,
                       "affine_check_byte_xors": 16 * revealed,
                       "clmul64_calls_upper_bound": 16 * full + 4 * (ell + 6 + constraints) + 48 * revealed},
        "prg": {"aes256_provider_constructions_upper_bound": internal + 2 * revealed,
                "aes256_box_allocations_upper_bound": internal + 2 * revealed,
                "aes256_input_blocks_upper_bound": 4 * internal + revealed * (9 + (width + 15) // 16),
                "encrypt_slice_calls_upper_bound": internal + revealed * (2 + (width + 127) // 128),
                "expanded_output_bytes_upper_bound": 64 * internal + revealed * (144 + width),
                "simultaneously_live_provider_boxes": 1},
        "sponges": sponge,
        "relation": relation,
        "bounded_loops": {
            "decode_challenge_bit_tests": 2 * 256,
            "mark_hidden_parent_visits": 2 * (leaves - 1),
            "revealed_node_parent_visits": leaves - 1,
            "internal_node_tests": leaves - 1,
            "leaf_hash_slots": leaves,
            "opening_padding_byte_tests_upper_bound": 2 * opening * 32,
            "conversion_leaf_visits": leaves,
            "conversion_fold_byte_xors": 2 * revealed * width,
            "conversion_stack_copy_bytes": revealed * width,
            "correction_byte_xors_upper_bound": (delta - depths[0]) * (ell // 8),
            "fold_mask_read_windows": 10 * delta,
            "fold_mask_read_window_byte_tests": 30 * delta,
            "fold_mask_modular_reduction_steps": 10 * sum(depth - 1 for depth in depths),
            "fold_mask_or_windows": 10 * tau,
            "gate_spread_bit_updates": 10 * gates,
            "gate_correction_word_and_xors": 10 * ((gates + 63) // 64),
            "matrix_column_tests": gates * delta + 256 * delta,
            "matrix_column_byte_xors_fixed_tables": 32 * matrix["G"]["set_bits"] + width * matrix["W_CRT"]["set_bits"],
            "matrix_column_byte_xors_all_bits_bound": 32 * gates * delta + width * 256 * delta,
            "matrix_vector_word_and_xors": 256 * 4 + gates * 4 + 10 * (256 * 4 + 256 * ((gates + 63) // 64)),
            "matrix_vector_word_parities": 256 + gates + 10 * (256 + 256),
            "matrix_vector_output_bit_updates": 256 + gates + 10 * (256 + 256),
            "mask_tag_word_xors": 10 * 4,
            "transpose_bit_updates": ell * 256,
            "final_challenge_byte_comparisons_upper_bound": 32,
        },
    }


def statement_schedule(role: str, seats: int, tables: dict, cold: bool) -> dict:
    """Hash schedule before the backend for ordinary or cold test-record verify."""
    if not 3 <= seats <= 1000:
        raise ValueError("seats must be in 3..=1000")
    profiles = 2 if cold else 1
    crt = tables["canonical_words"] * 8
    calls = {
        "profile_crt_shake256": (profiles, crt, 64, 136),
        "profile_descriptor_sha3_512": (profiles, 286, 64, 72),
        "profile_namespace_reg_sha3_512": (profiles, 89, 64, 72),
        "profile_namespace_vote_sha3_512": (profiles, 90, 64, 72),
    }
    if role == "registration":
        calls["body_digest_sha3_512"] = (int(cold), 4136, 64, 72)
        calls["registration_authorization_sha3_512"] = (1, 5975, 64, 72)
        calls["message_shake256"] = (1, 6024, 64, 136)
        comparisons = 0
    elif role == "vote":
        calls["list_sha3_512"] = (2 if cold else 1, 128 * seats + 114, 64, 72)
        calls["vote_authorization_sha3_512"] = (1, 128 * seats + 536, 64, 72)
        calls["message_shake256"] = (1, 128 * seats + 584, 64, 136)
        comparisons = (2 if cold else 1) * (seats - 1) * 128
    else:
        raise ValueError("invalid role")
    return {"hashes": {name: {"calls": count, "absorbed_bytes": count * size,
                              "squeezed_bytes": count * output,
                              "keccak_f1600": count * sponge_permutations(size, output, rate)}
                       for name, (count, size, output, rate) in calls.items()},
            "list_order_byte_comparisons_upper_bound": comparisons,
            "test_decoder_field_slices": (11 if role == "registration" else 10) if cold else 0,
            "test_decoder_fixed_digest_comparisons_upper_bound": (128 if role == "registration" else 64) if cold else 0}


def allocation_schedule(row: str, role: str, seats: int, tables: dict) -> dict:
    """Conservative live requested allocations for cold standalone decoding.

    Assumes 64-bit usize, Key<Gf256> size 40 and Tree size at most 24. Provider
    Box storage remains an explicit additive symbol: no repr(Rust)/provider
    layout, allocator-internal memory, stack or process bound is inferred.
    """
    tau, grind, _, gates = ROWS[row]
    ell, _ = ROLES[role]
    delta = 256 - grind
    short, long_count = divmod(delta, tau)
    depth = short + 1
    leaves = long_count * 2**depth + (tau - long_count) * 2**short
    nodes = 2 * leaves - 1
    width = (ell + 10 * depth + 7) // 8
    list_bytes = 0 if role == "registration" else 128 * seats
    typed = 5632 if role == "registration" else list_bytes
    public = list_bytes
    reg_fields = (4096,) + (256,) * 6 + (64, 128, 64)
    vote_fields = (64, 64, 64, 2, list_bytes, 128, 64, 1, 64)
    frame = frame_allocation(b"PARL/MU/REG/v1" if role == "registration" else b"PARL/MU/VOTE/v1",
                             reg_fields if role == "registration" else vote_fields)
    # encode_words grows; serialization collects. The 3*n bound allows one
    # old buffer during reallocation. The two serializations coexist.
    crt_bytes = tables["canonical_words"] * 8
    crt_peak = growing_vec_bound(tables["canonical_words"], 8) + growing_vec_bound(crt_bytes, reallocating=True)
    descriptor_allocation = frame_allocation(b"PARL/DESC/v1", (16, 9, 12, 64, 16, 129))
    descriptor_peak = 12 + 16 + descriptor_allocation["with_realloc_overlap_bytes"]
    profile_peak = max(crt_peak, descriptor_peak)
    tree_metadata = 24 * tau
    hidden = 2 * tau
    bavc_return_metadata = 8 * (tau + 1) + hidden
    reconstructed = 32 * ell + 320 + hidden + 32 + 64
    persistent_vole = tree_metadata + hidden + 32 + 320 + 64 + 32 + 32 + gates * 32 + 880 + 88 + 88
    base = typed + public
    phases = {
        "profile_before_decode": {"buffers": {"profile_compilation_peak": profile_peak}},
        "decode_statement": {"buffers": {"field_slices": (11 if role == "registration" else 10) * 16,
                                         "typed_statement": typed, "list_digest_concat": list_bytes}},
        "profile_inside_verify": {"buffers": {"typed_statement": typed, "profile_compilation_peak": profile_peak}},
        "statement_authorization": {"buffers": {"typed_statement": typed, "digest_concat": list_bytes}},
        "statement_frame_and_mu": {"buffers": {"typed_statement": typed, "public_list": public,
                                              "frame_input_concat": list_bytes,
                                              "frame_with_realloc": frame["with_realloc_overlap_bytes"], "mu": 64}},
        "raw_proof_decode": {"buffers": {"retained_statement_and_public": base, "hidden": hidden, "marks": nodes}},
        "bavc_reconstruct": {"buffers": {"retained_statement_and_public": base, "tree_metadata": tree_metadata,
                                         "hidden": hidden, "marks": nodes, "keys": nodes * 32,
                                         "seeds": leaves * 32, "commitment": 64, "return_metadata": bavc_return_metadata},
                             "provider_boxes": 1},
        "vole_conversion": {"buffers": {"retained_statement_and_public": base, "tree_metadata": tree_metadata,
                                        "hidden": hidden, "bavc_return_metadata": bavc_return_metadata,
                                        "seeds": leaves * 32, "commitment_and_copy": 128, "selector": 32,
                                        "columns": delta * width, "shares": 320, "fold_scratch": (depth + 1) * width},
                            "provider_boxes": 1},
        "gate_labels": {"buffers": {"retained_statement_and_public": base, "tree_metadata": tree_metadata,
                                     "hidden": hidden, "selector": 32, "shares": 320, "commitment": 64,
                                     "delta_words_and_bytes": 64, "columns": delta * width,
                                     "heads": delta * 32, "labels": gates * 32}},
        "mask_tags": {"buffers": {"retained_statement_and_public": base, "persistent_vole": persistent_vole,
                                   "columns": delta * width, "mask_tags": 320, "two_mask_products": 64}},
        "lift_columns": {"buffers": {"retained_statement_and_public": base, "persistent_vole": persistent_vole,
                                      "mask_tags": 320, "columns": delta * width, "lifted": 256 * width}},
        "transpose_rows": {"buffers": {"retained_statement_and_public": base, "persistent_vole": persistent_vole,
                                       "mask_tags": 320, "lifted": 256 * width, "rows": 32 * ell}},
        "transcript_and_relation": {"buffers": {"retained_statement_and_public": base, "reconstruction": reconstructed,
                                                "challenge_1_and_2": 264 + 104, "decoded_masks": 320,
                                                "relation_scratch": 3840 * 40 + 1600 * 8,
                                                "selector_products": 40 * seats if role == "vote" else 0,
                                                "serialized_d_tilde": 128, "coefficients_with_realloc": 256}},
    }
    for phase in phases.values():
        phase["requested_bytes_excluding_provider"] = sum(phase["buffers"].values())
        phase.setdefault("provider_boxes", 0)
    # Counting some disjoint small temporaries together makes this an upper
    # bound, not a claim that all buffers in a phase reach their maxima at once.
    maximum = max(phase["requested_bytes_excluding_provider"] for phase in phases.values())
    record_bytes = 8 + sum(proof_layout(row, role).values()) + (
        encoding_inventory(seats)["registration_test_statement_max"] if role == "registration"
        else encoding_inventory(seats)["vote_test_statement"])
    return {"phases": phases, "frame_allocation": frame,
            "profile_disjoint_subphases": {"crt_and_serialization_with_realloc": crt_peak,
                                           "descriptor_parameters_dimensions_and_frame": descriptor_peak},
            "verifier_requested_bytes_upper_bound_excluding_provider": maximum,
            "provider_bytes_additive_symbol": "size_of::<selected AES256 provider>() (at most one live Box)",
            "canonical_exact_capacity_record_bytes_optional": record_bytes,
            "with_exact_capacity_record_excluding_provider": maximum + record_bytes,
            "process_or_stack_bound": False}


def provider_layout_inventory(repo: Path) -> dict:
    """Check the separate compile-only provider-size receipt and retained IR."""
    path = PROVIDER_LAYOUT_RECEIPT
    encoded = (repo / path).read_bytes()
    if hashlib.sha256(encoded).hexdigest() != REVIEWED_PROVIDER_LAYOUT_SHA256:
        raise ValueError("provider layout receipt changed; review fresh compiler evidence")
    data = json.loads(encoded)
    for name, digest in data["source_sha256"].items():
        if hashlib.sha256((repo / name).read_bytes()).hexdigest() != digest:
            raise ValueError(f"provider layout source changed: {name}")
    seen = set()
    for target in data["targets"]:
        key = (target["target"], target["mode"])
        if key in seen:
            raise ValueError("duplicate provider target")
        seen.add(key)
        ir = (repo / path.parent / target["llvm_ir_file"]).read_bytes()
        if hashlib.sha256(ir).hexdigest() != target["llvm_ir_sha256"]:
            raise ValueError("provider IR changed")
        expected = {"SOFT_SIZE": 960, "AUTO_SIZE": 960, "SOFT_ALIGN": 8,
                    "AUTO_ALIGN": 8 if target["mode"] == "portable" else 16}
        for name, size in expected.items():
            matches = re.findall(rf"@B6_{name} = [^\n]*constant \[(\d+) x i8\]", ir.decode())
            if len(matches) != 1 or int(matches[0]) != target["bytes"].get(name) or int(matches[0]) != size:
                raise ValueError("provider size does not match reviewed layout")
    expected = {(target, mode) for target in ("aarch64-apple-darwin", "aarch64-apple-ios", "aarch64-linux-android", "x86_64-unknown-linux-musl") for mode in ("portable", "accel")}
    if seen != expected or data["maximum_simultaneous_verifier_provider_boxes"] != 1:
        raise ValueError("incomplete provider receipt")
    return {"receipt": str(path), "sha256": hashlib.sha256((repo / path).read_bytes()).hexdigest(),
            "bytes_per_box": 960, "targets_and_modes": sorted(seen), "compile_only": True}


def standalone_case(repo: Path, row: str, role: str, seats: int, tables: dict) -> dict:
    """Compose phase schedules for a bounded cold test-record verification."""
    backend = backend_schedule(row, role, seats, tables)
    cold = statement_schedule(role, seats, tables, True)
    warm = statement_schedule(role, seats, tables, False)
    return {"row": row, "role": role, "seats": seats if role == "vote" else None,
            "registration_fields": "maximum permitted" if role == "registration" else None,
            "backend": backend, "cold_statement": cold, "ordinary_statement": warm,
            "cold_keccak_f1600_total": sum(v["keccak_f1600"] for v in backend["sponges"].values()) + sum(v["keccak_f1600"] for v in cold["hashes"].values()),
            "ordinary_keccak_f1600_total": sum(v["keccak_f1600"] for v in backend["sponges"].values()) + sum(v["keccak_f1600"] for v in warm["hashes"].values()),
            "allocation": allocation_schedule(row, role, seats, tables)}


def locked_dependency_closure(lock: str) -> dict:
    """Identify every locked package the covered crates can reach.

    Each package contributes its name, version, source, checksum and resolved
    edges. Cargo.lock does not mark development dependencies, so they are
    included. Refuse an unknown lock format and any edge that does not select
    exactly one package. Features are outside the lockfile and this identity.
    """
    try:
        data = tomllib.loads(lock)
        if data["version"] != 4:
            raise ValueError("unreviewed lockfile format")
        named = {}
        for package in data["package"]:
            named.setdefault(package["name"], []).append(package)

        def select(edge: str) -> tuple:
            name, _, rest = edge.partition(" ")
            version, _, source = rest.partition(" ")
            matches = [p for p in named.get(name, ()) if version in ("", p["version"])
                       and source in ("", f"({p.get('source')})")]
            if len(matches) != 1:
                raise ValueError(f"locked dependency is missing or ambiguous: {edge}")
            package, = matches
            return (name, package["version"], package.get("source") or ""), package

        pending = [select(name) for name in LOCKED_ROOTS]
        packages = {}
        while pending:
            key, package = pending.pop()
            if key not in packages:
                edges = [select(edge) for edge in package.get("dependencies", ())]
                packages[key] = [package.get("checksum") or "", sorted(edge for edge, _ in edges)]
                pending += edges
    except (AttributeError, KeyError, TypeError, tomllib.TOMLDecodeError) as error:
        raise ValueError("malformed lockfile") from error
    encoded = json.dumps([[*key, *packages[key]] for key in sorted(packages)], separators=(",", ":"))
    return {"roots": list(LOCKED_ROOTS), "packages": len(packages),
            "sha256": hashlib.sha256(encoded.encode()).hexdigest()}


def source_inventory(repo: Path) -> dict:
    """Identify the covered sources and manifests by content and the lockfile by closure.

    The aggregate leaves out the lockfile's own digest. That digest stays in
    "files" so a build receipt can still be matched to the exact file.
    """
    paths = [path.relative_to(repo).as_posix()
             for directory in SOURCE_DIRECTORIES for path in (repo / directory).rglob("*.rs")]
    paths += [*SOURCE_MANIFESTS, "Cargo.lock"]
    if any(not (repo / path).is_file() for path in paths):
        raise ValueError("standalone resource model source changed or missing")
    blobs = {path: (repo / path).read_bytes() for path in sorted(paths)}
    hashes = {path: hashlib.sha256(data).hexdigest() for path, data in blobs.items()}
    locked = locked_dependency_closure(blobs["Cargo.lock"].decode())
    identity = {"files": {path: digest for path, digest in hashes.items() if path != "Cargo.lock"},
                "locked_packages": locked}
    digest = hashlib.sha256(json.dumps(identity, sort_keys=True, separators=(",", ":")).encode()).hexdigest()
    return {"aggregate_sha256": digest, "files": hashes, "locked_packages": locked}


def reviewed_source_inventory(repo: Path) -> dict:
    """Fail closed if a source underlying the schedules changed since review."""
    inventory = source_inventory(repo)
    if inventory["aggregate_sha256"] != REVIEWED_RUST_SOURCE_SHA256:
        raise ValueError("standalone resource model source changed; review formulas before updating the pin")
    return inventory


def standalone_inventory(repo: Path) -> dict:
    """Publish bounds only for the explicit standalone model and source set."""
    sources = reviewed_source_inventory(repo)
    # Publish only what the aggregate binds. Unrelated lock edits keep the report identical.
    del sources["files"]["Cargo.lock"]
    provider = provider_layout_inventory(repo)
    tables = {row: table_inventory(repo, row) for row in ROWS}
    cases = [standalone_case(repo, row, role, seats, tables[row])
             for row in ROWS for role in ROLES for seats in ((3,) if role == "registration" else (3, 500, 1000))]
    for case in cases:
        allocation = case["allocation"]
        maximum = max(phase["requested_bytes_excluding_provider"] + 960 * phase["provider_boxes"]
                      for phase in allocation["phases"].values())
        allocation["provider_specialized_requested_bytes_upper_bound"] = maximum
        allocation["provider_specialized_with_exact_capacity_record"] = maximum + allocation["canonical_exact_capacity_record_bytes_optional"]
    return {
        "scope": "cold bounded TEST_RECORD decode followed by ordinary standalone verify; ordinary prelude also reported",
        "complete_production_certificate": False,
        "instruction_cycle_or_deadline_bound": False,
        "assumptions": [
            "Frozen reviewed Rust sources and Rust 1.99.1 Global/Vec allocation policy",
            "Source and manifest bytes and the resolved locked packages identify the reviewed inputs, not a compiled binary; dependency source integrity follows Cargo package checksums",
            "Both fixed extended rows in test/diagnostics builds; production exposes only the candidate. Registration fields at caps, vote S in 3..=1000",
            "64-bit usize; Key<Gf256> size 40 and Tree size at most 24 are explicit layout assumptions",
            "Input slices already exist; arbitrary caller spare capacity is excluded",
            "Optional owned record total assumes an allocation with exactly the canonical record length",
            "Requested allocation sizes only; one AES256 provider Box is an additional symbolic term",
            "Allocator metadata/rounding/internal temporary storage, stack, compiler spills, globals, code and concurrency excluded",
            "Abstract source operations remain separate; AES provider internal batching/key schedule costs are not equal to block counts",
            "Primitive arithmetic/hash/loop counts do not include compiler instructions or price allocator/system calls",
        ],
        "rust_alloc": {"revision": RUST_REVISION, "source_sha256": ALLOC_SOURCE_SHA256,
                       "url_prefix": f"https://github.com/rust-lang/rust/blob/{RUST_REVISION}/library/alloc/src/"},
        "sources": sources, "provider_layout": provider, "tables": tables, "cases": cases,
    }


def frame_size(tag: bytes, fields: tuple[int, ...]) -> int:
    """Count the exact standalone Frame bytes after validating length words."""
    if not tag.isascii() or len(tag) > 0xFFFF or len(fields) > 0xFFFF:
        raise ValueError("invalid Frame tag or count")
    if any(size < 0 or size > 0xFFFFFFFF for size in fields):
        raise ValueError("invalid Frame field length")
    return 2 + len(tag) + 2 + 4 * len(fields) + sum(fields)


def proof_layout(row: str, role: str) -> dict[str, int]:
    """Return the independent byte inventory for the frozen extended proof."""
    tau, _, opening, multiplications = ROWS[row]
    witness, _ = ROLES[role]
    return {
        "corrections": (tau - 1) * (witness // 8),
        "multiplication_corrections": 10 * ((multiplications + 7) // 8),
        "u_tilde": 128,
        "masked_witness": witness // 8,
        "coefficients": 6 * 32,
        "challenge": 32,
        "opening": tau * 112 + opening * 32,
        "iv_pre": 16,
        "salt": 32,
        "counter": 4,
    }


def encoding_inventory(seats: int) -> dict[str, int]:
    """Count maximal registration and exact vote/list frames at a valid size."""
    if not 3 <= seats <= 1000:
        raise ValueError("seats must be in 3..=1000")
    registration = (4096,) + (256,) * 6 + (64, 128, 64)
    vote = (64, 64, 64, 2, 128 * seats, 128, 64, 1, 64)
    list_frame = frame_size(b"PARL/LIST/v1", (16, 64, 2, 128 * seats))
    return {
        "registration_mu_frame_max": frame_size(b"PARL/MU/REG/v1", registration),
        "registration_test_statement_max": frame_size(b"PARL/TEST/REG/v1", (64,) + registration),
        "vote_mu_frame": frame_size(b"PARL/MU/VOTE/v1", vote),
        "vote_test_statement": frame_size(b"PARL/TEST/VOTE/v1", (64,) + vote),
        "raw_list": 128 * seats,
        "list_digest_frame": list_frame,
        "list_frame_sha3_permutations": list_frame // 72 + 1,
        "vote_authorization_digest_frame": 128 * seats + 536,
        "vote_authorization_digest_sha3_permutations": (128 * seats + 536) // 72 + 1,
        "ballot_fixed_cryptographic_fields_including_profile": 467,
        "remaining_list_cap_after_digest_frame": 163840 - list_frame,
    }


def work_components(row: str, role: str) -> dict[str, int]:
    """Bound selected source loops; these components are not a total charge."""
    tau, grind, _, multiplications = ROWS[row]
    witness, constraints = ROLES[role]
    delta = 256 - grind
    short, long_count = divmod(delta, tau)
    depth = short + 1
    leaves = long_count * 2**depth + (tau - long_count) * 2**short
    width = (witness + 10 * depth + 7) // 8
    return {
        "leaf_slots": leaves,
        "reconstructed_leaves": leaves - tau,
        "ggm_nodes": 2 * leaves - 1,
        "small_vole_max_depth": depth,
        "column_bytes": width,
        # fold() performs two width-byte XORs for each binary-tree merge,
        # including the zero hidden slot. Sum_i (N_i - 1) = leaves - tau.
        "conversion_fold_byte_xors": 2 * (leaves - tau) * width,
        "conversion_scratch_payload_max": (depth + 1) * width,
        "aes_blocks_conservative": 4 * (leaves - 1) + (leaves - tau) * (9 + (witness + 10 * depth + 127) // 128),
        # These mix full GF(2^256) products and scalar mul_u64 operations;
        # neither counter is a count of equally costly full-field products.
        "volehash_mixed_field_products": 5 * (witness + 6) + 4,
        "zkhash_mixed_field_products": 2 * constraints + 2,
        "backend_shake_calls_including_mu": multiplications + tau + 7,
        "raw_column_payload": delta * width,
        "lifted_column_payload": 256 * width,
        "lifted_row_payload": 32 * witness,
    }


def production_inventory(repo: Path) -> dict:
    """Join the five V1 obligations and cross-check their common boundaries."""
    # Keep the standalone arithmetic importable by the separate request models.
    if __package__ == "scripts":
        from . import (parliament_ballot_envelope_accounting as wire,
                       parliament_ballot_registration_accounting as registration,
                       parliament_ballot_verifier_schedule as schedule,
                       parliament_ballot_workspace_accounting as workspace)
    else:
        import parliament_ballot_envelope_accounting as wire
        import parliament_ballot_registration_accounting as registration
        import parliament_ballot_verifier_schedule as schedule
        import parliament_ballot_workspace_accounting as workspace

    envelope = wire.report(repo)
    seals = registration.report(repo)
    operations = schedule.report(repo)
    storage = workspace.report(repo)
    if any(component["profile_qualified"] is not False
           for component in (envelope, seals, operations, storage)):
        raise ValueError("unexpected qualification claim")
    if (envelope["context_max_bytes"] != seals["context_max_bytes"]
            or envelope["caps"]["context"] != seals["context_cap_bytes"]
            or envelope["caps"]["pair"] != 425984
            or envelope["envelope_decode"]["proof_copy_nominal_bytes"] != sum(proof_layout("candidate", "vote").values())
            or seals["registration"]["proof_bytes"] != sum(proof_layout("candidate", "registration").values())):
        raise ValueError("inconsistent V1 wire and proof bounds")
    cases = {(case["row"], case["role"]): case for case in operations["cases"]}
    expected = {(row, role) for row in ROWS for role in ROLES}
    if set(cases) != expected or len(operations["cases"]) != len(expected):
        raise ValueError("missing or duplicate verifier schedule")
    for role in ROLES:
        typed, = (path["adapter"] for path in cases["candidate", role]["paths"] if path["entry"] == "canonical_v1")
        if role == "vote":
            if (typed["norito_valid_input_bytes"] != [envelope["context_max_bytes"], envelope["envelope_bytes"]]
                    or typed["norito_decode_input_caps"] != [envelope["caps"]["context"], envelope["caps"]["envelope"]]
                    or typed["norito_enc_bytes"][-1] != envelope["authorization_bytes"]):
                raise ValueError("vote schedule disagrees with wire inventory")
        else:
            reg = seals["registration"]
            if typed["norito_enc_bytes"] != [reg["account_frame_bytes"], reg["body_context_frame_bytes"],
                                              *reg["opaque_frames_bytes"].values()]:
                raise ValueError("registration schedule disagrees with wire inventory")
    pending = {(row, role, mode) for row, role in expected for mode in (False, True)}
    for case in storage["cases"]:
        row, role, mode = case["row"], case["role"], case["accel"]
        if type(mode) is not bool or (row, role, mode) not in pending:
            raise ValueError("duplicate or unexpected allocation schedule")
        pending.remove((row, role, mode))
        prg = cases[row, role]["backend"]["prg"]
        if (case["with_frontend"]["provider_constructions_upper_bound"] != prg["aes256_box_allocations_upper_bound"]
                or storage["simultaneous_provider_boxes"] != prg["simultaneously_live_provider_boxes"]):
            raise ValueError("provider work disagrees with allocation lifetimes")
    if pending:
        raise ValueError("missing allocation schedule")
    return {"wire_and_admission": envelope, "registration_and_seal": seals,
            "verifier_schedule": operations, "workspace": storage}


def report(repo: Path = ROOT) -> dict:
    """Cross-check all raw proof fixtures and retain unknown terms explicitly."""
    fixtures = repo / "crates/iroha_parliament_ballot_proof/tests/fixtures"
    cases = []
    for row in ROWS:
        suffix = "fast" if row == "candidate" else "comparator"
        for role in ROLES:
            layout = proof_layout(row, role)
            proof_bytes = sum(layout.values())
            names = [f"reg_{suffix}.proof"] if role == "registration" else [
                f"vote_S{seats}_i{index}_{suffix}.proof" for seats, index in ((3, 1), (500, 250), (1000, 500))
            ]
            for name in names:
                actual = (fixtures / name).stat().st_size
                if actual != proof_bytes:
                    raise ValueError(f"{name}: expected {proof_bytes} proof bytes, got {actual}")
            case = {"row": row, "role": role, "proof_fields": layout, "proof_bytes": proof_bytes,
                    "envelope_budget_after_proof": 262144 - proof_bytes,
                    "work_components": work_components(row, role)}
            if role == "vote":
                case["envelope_budget_after_fixed_crypto_fields"] = 262144 - proof_bytes - 467
                case["test_records"] = {
                    str(seats): 8 + encoding_inventory(seats)["vote_test_statement"] + proof_bytes
                    for seats in (3, 500, 1000)
                }
            else:
                case["test_record_max"] = 8 + encoding_inventory(3)["registration_test_statement_max"] + proof_bytes
            cases.append(case)
    return {"schema": "parliament-ballot-b6-resource-accounting-v1", "profile_qualified": False,
            "complete_certificate": False, "production_terms_remaining": list(OPEN_TERMS),
            "production_inventory": production_inventory(repo),
            "cases_scope": "Standalone proof and test statement estimates. The 467-byte fixed "
                           "field estimate does not describe the V1 wire. Use production_inventory."
                           "wire_and_admission.envelope_headroom_bytes for canonical capacity.",
            "combined_input_cap": 262144 + 163840,
            "encoding_inventory": {str(n): encoding_inventory(n) for n in (3, 500, 1000)}, "cases": cases,
            "standalone_symbolic_bounds": standalone_inventory(repo)}


def main(argv: list[str] | None = None) -> int:
    """Print the diagnostic and optionally require the currently missing certificate."""
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--require-complete", action="store_true", help="fail until every full-certificate term is established")
    args = parser.parse_args(argv)
    result = report()
    print(json.dumps(result, indent=2, sort_keys=True))
    return int(args.require_complete and not result["complete_certificate"])


if __name__ == "__main__":
    raise SystemExit(main())
