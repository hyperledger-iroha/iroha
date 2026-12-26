"""Independent arithmetic and drift controls for the ordinary verifier schedule."""

from collections import Counter
from copy import deepcopy
import json
import os
from pathlib import Path
import struct
import subprocess

import pytest

import check_parliament_ballot_canonical_resources as canonical
import parliament_ballot_envelope_accounting as wire
import parliament_ballot_memory_supervisor as supervisor
import parliament_ballot_registration_accounting as registration
import parliament_ballot_verifier_schedule as schedule

ROOT = Path(__file__).resolve().parents[2]


@pytest.fixture(scope="module")
def cases():
    result = schedule.report(ROOT)
    assert not result["profile_qualified"] and not result["complete_physical_certificate"]
    assert len(result["cases"]) == 4
    return {(case["row"], case["role"]): case for case in result["cases"]}


def test_registration_message_profiles_and_authority(cases):
    item = cases["candidate", "registration"]
    standalone, typed = item["paths"]
    assert standalone["test_record_decoder"]["field_slice_pushes"] == 11
    assert standalone["profile"]["profile_compilations"] == 2
    assert typed["profile"]["profile_compilations"] == 1
    assert typed["test_record_decoder"] is None
    assert typed["diagnostic_worker"] is None
    assert typed["adapter"]["norito"]["adapter_header_checks"] == 8
    assert [entry["tag"] for entry in typed["frontend_hashes"][:3]] == [
        "PARL/AUTHORITY/v1", "PARL/BODY/v1", "CRT_BYTES"]
    reg = registration.registration()
    assert typed["adapter"]["norito_enc_bytes"] == [
        reg["account_frame_bytes"], reg["body_context_frame_bytes"], *reg["opaque_frames_bytes"].values()]
    assert typed["adapter"]["norito"]["schema_identity_requests_without_cache_discount"] == 16
    assert typed["adapter"]["norito"]["valid_alternative_modes"]["ordinary"] == {
        "comparison_serializations": 0, "crc64_payload_bytes": 58 + 118 + 32 + 64 + 3 * 39 + 4,
    }
    lengths = {row["tag"]: row["absorbed_bytes"] for row in typed["frontend_hashes"]}
    assert lengths["PARL/AUTHORITY/v1"] == reg["authority_hash_input_bytes"]
    assert lengths["PARL/REG-AUTH/v1"] == reg["authorization_hash_input_bytes"]
    assert lengths["PARL/MU/REG/v1"] == reg["proof_message_frame_bytes"] + 77 + 1
    assert lengths["PARL/BODY/v1"] == 4 + len("PARL/BODY/v1") + 8 + 16 + reg["body_context_frame_bytes"]


def test_typed_vote_covers_model_stamp_scope_and_repeated_list_work(cases):
    standalone, typed = cases["candidate", "vote"]["paths"]
    assert typed["test_record_decoder"] is None
    assert standalone["test_record_decoder"]["field_slice_pushes"] == 10
    assert not standalone["model_frames"]
    canonical = wire.report(ROOT)
    adapter = typed["adapter"]
    assert adapter["norito_valid_input_bytes"] == [canonical["context_max_bytes"], canonical["envelope_bytes"]]
    assert adapter["authorization_proof_clone_bytes"] == canonical["envelope_decode"]["proof_copy_nominal_bytes"]
    assert adapter["ordered_list_pair_tests"] == (2 + 2 + 1 + 1) * 999
    assert adapter["stamp_search_iterations"] == 0
    assert adapter["stamp_leading_zero_byte_tests"] == 64
    assert adapter["norito"]["adapter_header_checks"] == 9
    order = [item["tag"] for item in typed["frontend_hashes"]]
    assert order[8:13] == ["PARL/STAMP-PAYLOAD/v1", "PARL/STAMP-WORK/v1",
                           "PARL/LIST/v1", "PARL/LIST/v1", "CRT_BYTES"]
    assert order[-2:] == ["PARL/MU/VOTE/v1", "PARL/ENVELOPE/v1"]
    assert [item["tag"] for item in standalone["frontend_hashes"][4:7]] == [
        "PARL/LIST/v1", "PARL/LIST/v1", "CRT_BYTES"]
    hashes = Counter(row["tag"] for row in typed["frontend_hashes"])
    assert hashes == Counter({
        "CRT_BYTES": 2, "PARL/DESC/v1": 2, "PARL/NS/v1": 4, "PARL/BODY/v1": 1,
        "PARL/LIST/v1": 3, "PARL/POLICY/v1": 1, "PARL/SCOPE/v1": 1, "PARL/VOTE-AUTH/v1": 1,
        "PARL/MU/VOTE/v1": 1, "PARL/STAMP-PAYLOAD/v1": 1, "PARL/STAMP-WORK/v1": 1,
        "PARL/ENVELOPE/v1": 1,
    })
    assert typed["public_preparation"]["list_concat_copy_bytes"] == (3 + 1 + 1 + 1) * 128000
    stamp = canonical["admission_stamp"]
    for frame, expected in zip(typed["model_frames"],
                               [stamp["payload_max"], stamp["work"], canonical["envelope_digest"]], strict=True):
        tag = expected["tag"].encode("ascii")
        fields = expected["field_bytes"]
        chunks = [struct.pack("<H", len(tag)), tag, struct.pack("<H", len(fields))]
        for width in fields:
            chunks.extend((struct.pack("<I", width), bytes(width)))
        assert frame["frame_bytes"] == len(b"".join(chunks))
        assert frame["sink_absorb_calls"] == len(chunks)
        assert frame["field_iterations"] == 2 * len(fields)


def test_copy_debit_and_recheck_cover_valid_and_malformed_inputs(cases):
    for case in cases.values():
        standalone = case["paths"][0]
        worker = standalone["diagnostic_worker"]
        statement_bytes = 6016 if case["role"] == "registration" else 128576
        assert worker["copy_order"] == ["test_record"]
        assert worker["valid_copy_bytes_max"] == 8 + statement_bytes + case["backend"]["codec_and_tree"]["proof_payload_bytes"]
        assert worker["explicit_zero_fill_before_copy_bytes_max"] == 425984
        assert worker["admitted_copy_bytes_max"] == 425984
        assert worker["owned_copy_calls"] == worker["individual_length_rechecks"] == worker["normal_return_input_drops"] == 1
        assert worker["admitted_call_units"] == 1 and worker["refunds"] == 0
    typed = cases["candidate", "vote"]["paths"][1]["diagnostic_worker"]
    assert typed["copy_order"] == ["envelope", "context"]
    assert typed["valid_copy_bytes_max"] == 233455 + 130995
    assert typed["admitted_copy_bytes_max"] == 262144 + 163840
    assert typed["explicit_zero_fill_before_copy_bytes_max"] == 0
    assert typed["admitted_call_units"] == 1 and typed["refunds"] == 0
    assert typed["budget_checks"] == typed["budget_subtractions"] == 2
    assert typed["owned_copy_calls"] == typed["individual_length_rechecks"] == typed["normal_return_input_drops"] == 2
    for lengths, caps in (((), ()), ((1,), (1, 2)), ((1, 3), (2, 2)), ((-1,), (10,))):
        with pytest.raises(ValueError, match="worker input"):
            schedule._worker(lengths, caps)


def test_first_refusal_preserves_admission_and_cannot_return_a_proof_verdict(cases):
    paths = cases["candidate", "vote"]["paths"]
    for path in paths:
        worker = path["diagnostic_worker"]
        admit = worker["fatal_admission"]
        refusal = worker["first_arena_refusal"]
        assert admit["published_state"] == supervisor.ADMITTED
        assert admit["relaxed_charge_stores"] == 2 and refusal["charge_rewrites"] == 0
        assert refusal["failed_request_tree_byte_reads"] == 1
        assert refusal["failed_request_tree_byte_writes"] == refusal["fatal_allocations"] == 0
        assert not refusal["destructor_completion_assumed"]
        assert refusal["fatal_acquire_loads"] == 2 and refusal["fatal_release_state_stores"] == 1
        size = worker["admitted_copy_bytes_max"]
        slot = bytearray(os.sysconf("SC_PAGESIZE"))
        child = subprocess.CompletedProcess([], refusal["exit_code"], "", "")
        for state in (refusal["published_state"], admit["published_state"]):
            supervisor.HEADER.pack_into(slot, 0, supervisor.MAGIC, state, 1, size)
            result = supervisor.finish(child, bytes(slot), size)
            if state == supervisor.EXHAUSTED:
                value = json.loads(result.stdout)
                assert value["outcome"] == "resource_exhausted" and result.returncode == 73
                assert value["charged_units"] == 1 and value["charged_bytes"] == size
            else:
                assert result.returncode == refusal["invalid_control_exit_code"] == 74
    assert paths[0]["diagnostic_worker"]["canonical_recovered_unwind"] is None
    recovery = paths[1]["diagnostic_worker"]["canonical_recovered_unwind"]
    assert recovery["take_hook_calls"] == recovery["set_hook_calls"] == 2
    assert recovery["payload_drops"] == 1 and recovery["outcome"] == "verification_panic"


def test_named_outcomes_cover_all_canonical_control_shapes(cases):
    """Exercise the control generator and accounting only, without starting a worker."""
    entry = cases["candidate", "vote"]["paths"][1]
    limits = entry["diagnostic_worker"]["outcome_bounds"]
    calls = []
    for context_size in (1352, 65963, 130995):
        calls.extend(canonical.cases(bytes(233455), bytes(context_size), "valid", "other"))
    calls.extend(canonical.cases(bytes(233455), bytes(130995), "late-invalid", "other"))
    assert len(calls) == 55
    for call in calls:
        limit = limits[call.stage or call.outcome]
        assert limit["exit_code"] == call.code
        charged = call.code not in (2, 3)
        assert limit["charged_units"] == int(charged)
        assert limit["charged_and_copy_bytes_max"] >= (sum(call.lengths) if charged else 0)
        if not charged:
            assert limit["charged_and_copy_bytes_max"] == limit["bounded_decodes"] == 0
        if call.code not in (0, 73) and call.stage != "proof":
            assert limit["aes_blocks"] == limit["backend_hash_calls"] == 0
    assert limits["context_decode"]["initial_crc64_bytes"] == 163840 - 40
    assert limits["context_decode"]["charged_and_copy_bytes_max"] == 425984
    assert limits["context_decode"]["frontend_hash_calls"] == 0
    assert limits["context_network"]["initial_crc64_bytes"] == 130995 - 40
    assert limits["envelope_decode"]["initial_crc64_bytes"] == 130995 + 262144 - 80
    assert limits["envelope_network"]["initial_crc64_bytes"] == 364450 - 80
    assert limits["proof"]["charged_and_copy_bytes_max"] == 364450
    for stage in ("verification_unavailable", "verification_panic", "resource_exhausted"):
        assert limits[stage]["charged_and_copy_bytes_max"] == 425984
        assert limits[stage]["keccak_f1600"] == limits["complete"]["keccak_f1600"]


def test_rejection_hash_order_and_full_charge_for_late_invalid(cases):
    case = cases["candidate", "vote"]
    entry = case["paths"][1]
    limits = entry["diagnostic_worker"]["outcome_bounds"]
    # Pre-stamp work comprises profile, body, list, policy and scope.
    scoped = 620 + 4 + 2 + 2 + 3 + 1780 + 9 + 5
    assert limits["envelope_scope"]["keccak_f1600"] == scoped
    assert limits["stamp"]["keccak_f1600"] == scoped + 5062 + 2
    assert limits["proof_length"]["keccak_f1600"] == scoped + 5062 + 2 + 1780
    assert limits["proof"]["aes_blocks"] == limits["complete"]["aes_blocks"] == 2750672
    assert limits["proof"]["backend_hash_calls"] == limits["complete"]["backend_hash_calls"] == 743
    assert limits["proof"]["keccak_f1600"] + (233455 + 4 + 16 + 4) // 72 + 1 == (
        limits["complete"]["keccak_f1600"]) == 26021
    hashes = entry["frontend_hashes"].copy()
    hashes[-2], hashes[-1] = hashes[-1], hashes[-2]
    with pytest.raises(ValueError, match="hash order"):
        schedule._canonical_vote_outcomes(entry["adapter"], hashes, case["backend"])


@pytest.mark.parametrize("row,trees,leaves,grind,opening", [
    ("candidate", 33, 17 * 256 + 16 * 128, 8, 229),
    ("comparator", 22, 8 * 4096 + 14 * 2048, 6, 225),
])
def test_codecs_stop_before_the_first_cipher_key(cases, row, trees, leaves, grind, opening):
    backend = cases[row, "vote"]["backend"]
    prefixes = backend["codec_refusal_prefixes"]
    assert prefixes == cases[row, "registration"]["backend"]["codec_refusal_prefixes"]
    assert prefixes["invalid_length"] == {"proof_length_checks": 1, "field_width_lookups": 18}
    assert prefixes["counter_out_of_range"]["field_width_lookups"] == 28
    assert "correction_row_visits" not in prefixes["counter_out_of_range"]
    assert prefixes["grinding_bits_set"]["challenge_bit_tests"] == grind
    assert "allocation_requests" not in prefixes["grinding_bits_set"]
    assert "padding_byte_tests" not in prefixes["opening_too_large"]
    late = prefixes["nonzero_opening_padding"]
    assert late["padding_byte_tests"] == 32 * opening and late["challenge_bit_tests"] == 256
    assert late["mark_child_reads"] == 2 * (leaves - 1)
    assert late["mark_leaf_and_parent_writes"] == trees + leaves - 1
    trace = schedule.workspace.backend.backend_trace(row, "vote")
    assert [event["op"] for event in trace[:4]] == ["alloc", "alloc", "free", "free"]
    assert late["allocation_requests"] == late["normal_return_releases"] == 2
    assert late["requested_bytes"] == sum(event["size"] for event in trace[:2])
    changed = deepcopy(backend)
    changed["bounded_loops"]["mark_hidden_parent_visits"] += 1
    with pytest.raises(ValueError, match="refusal bounds"):
        schedule._codec_refusal_prefixes(row, changed)


@pytest.mark.parametrize("row", ["candidate", "comparator"])
@pytest.mark.parametrize("role", ["registration", "vote"])
def test_tree_work_bounds_all_backend_refusal_prefixes(cases, row, role):
    backend = cases[row, role]["backend"]
    totals = backend["diagnostic_arena"]
    for seats in (3, 4, 500, 1000):
        reads = writes = requests = 0
        for event in schedule.workspace.backend.backend_trace(row, role, seats):
            if event["op"] == "free":
                continue
            # Charge complete release for each successful prefix owner.
            # A failed request can only read the root and writes nothing.
            assert reads + 1 <= totals["tree_byte_reads"] and writes <= totals["tree_byte_writes"]
            size = 32 << 20
            requests, reads, writes = requests + 1, reads + 1, writes + 2
            while size // 2 >= max(64, event["size"], event["align"]):
                size //= 2
                reads, writes = reads + 1 + 2 + 2, writes + 1 + 1
        assert requests == totals["allocation_attempts"] == totals["releases"]
        assert requests == (43 if role == "vote" else 40)  # No request depends on the challenge.
        assert totals["arena_lock_acquisitions"] == 3 * requests
        assert reads <= totals["tree_byte_reads"] and writes <= totals["tree_byte_writes"]
        if seats == 3:
            assert reads == totals["tree_byte_reads"] and writes == totals["tree_byte_writes"]


@pytest.mark.parametrize("role,encoded,decoded", [
    ("registration", [63, 87, 58, 92, 68, 75, 77, 70], []),
    ("vote", [87, 88, 58, 75, 70, 96, 98], [96, 93]),
])
def test_outer_schema_hashes_charge_each_independent_frame(cases, role, encoded, decoded):
    result = cases["candidate", role]["paths"][1]["adapter"]["norito"]
    costs = result["schema_identity_without_cache_discount"]
    declarations = "\n".join((ROOT / name).read_text() for name in schedule.DEPENDENCIES
                             if name.startswith(schedule.DATA))
    for op, widths in (("encoded", encoded), ("decoded", decoded)):
        roots = costs[op + "_roots"]
        assert [len(b"norito:v1:type-name\0" + name.encode()) for name in roots] == widths
        for name in roots:
            assert f'"{name}"' in declarations
    inputs = encoded * 2 + decoded * 3
    assert costs["sha256_calls"] == result["schema_identity_requests_without_cache_discount"] == len(inputs)
    assert costs["sha256_input_bytes"] == sum(inputs)
    # Each independent padded message consumes exactly two blocks.
    assert all(55 < n <= 119 for n in inputs)
    assert costs["sha256_compression_blocks"] == 2 * len(inputs)
    assert costs["digest_prefix_bytes"] == 16 * len(inputs)
    assert costs["memo_slot_read_upper"] == costs["memo_slot_write_upper"] == len(inputs)
    assert costs["dynamic_root_name_allocations"] == 0
    with pytest.raises(ValueError, match="frame count"):
        schedule._schema_work(role, len(encoded) - 1, len(decoded))
    with pytest.raises(ValueError, match="frame count"):
        schedule._schema_work(role, len(encoded), len(decoded) + 1)
    with pytest.raises(ValueError, match="unknown schema"):
        schedule._schema_work("other", 0, 0)


def test_canonical_vote_outer_norito_passes(cases):
    adapter = cases["candidate", "vote"]["paths"][1]["adapter"]
    seal = registration.seal(1000, 10, 17)
    envelope = wire.report(ROOT)
    costs = adapter["norito"]
    context = seal["context_frame_bytes"]
    list_bytes = seal["list_frame_bytes"]
    assert adapter["norito_validation_length_frames"] == [context, context, list_bytes, list_bytes]
    assert costs["validation_count_only_payload_bytes"] == 2 * (context - 40 + list_bytes - 40)
    payloads = [118, seal["policy_frame_bytes"] - 40, 32, 39, 39, context - 40, envelope["authorization_bytes"] - 40]
    assert costs["encode_measure_and_write_payload_bytes_each"] == sum(payloads)
    assert costs["encode_header_zero_init_bytes"] == 7 * 40
    assert costs["schema_identity_requests_without_cache_discount"] == 2 * 7 + 3 * 2
    assert costs["initial_decode_crc64_input_cap_bytes"] == envelope["caps"]["pair"] - 80
    assert costs["valid_exact_compare_frame_bytes"] == envelope["pair_max_bytes"]
    decoded = [context - 40, envelope["envelope_bytes"] - 40]
    assert costs["valid_decode_payload_bytes"] == sum(decoded)
    for mode, passes in (("ordinary", 1), ("thread_work_accounting", 2)):
        charges = costs["valid_alternative_modes"][mode]
        assert charges["comparison_serializations"] == passes * len(decoded)
        assert charges["crc64_payload_bytes"] == sum(payloads + decoded + decoded * passes)


def test_all_accepted_roster_lengths_and_prefix_transition():
    prior = 0
    for seats in range(3, 1001):
        proof, _, adapter = schedule._canonical("vote", seats)
        encoded = wire.context_bytes(seats, 10, 17)
        assert encoded == adapter["norito_valid_input_bytes"][0]
        if prior:
            assert encoded - prior == 130 + (seats == 126)
        prior = encoded
        assert adapter["ordered_list_compare_bytes"] == 6 * 128 * (seats - 1)
        sizes = {item["tag"]: item["frame_bytes"] for item in proof}
        assert sizes["PARL/LIST/v1"] == 114 + 128 * seats
        assert sizes["PARL/MU/VOTE/v1"] == 506 + 128 * seats
        assert sizes["PARL/VOTE-AUTH/v1"] == 536 + 128 * seats
    for invalid in (2, 1001):
        with pytest.raises(ValueError):
            schedule._canonical("vote", invalid)


@pytest.mark.parametrize("row,depths,gates", [
    ("candidate", [8] * 17 + [7] * 16, 704),
    ("comparator", [12] * 8 + [11] * 14, 696),
])
@pytest.mark.parametrize("role,ell,outputs", [
    ("registration", 35840, (1024, 512)), ("vote", 53504, (1024, 1024, 512)),
])
def test_backend_cipher_hash_and_relation_work(cases, row, depths, gates, role, ell, outputs):
    item = cases[row, role]
    backend = item["backend"]
    leaf_counts = [2 ** depth for depth in depths]
    revealed = sum(count - 1 for count in leaf_counts)
    tau = len(depths)
    width = (ell + 10 * max(depths) + 7) // 8
    # One key for each internal node, leaf expansion and column expansion. Each ends on a block.
    keys = blocks = output = 0
    for length, count in ((64, sum(leaf_counts) - 1), (144, revealed), (width, revealed)):
        keys += count
        blocks += count * len(range(0, length, 16))
        output += count * length
    assert backend["prg"] == {"aes256_keys_upper_bound": keys, "aes256_input_blocks_upper_bound": blocks,
                              "expanded_output_bytes_upper_bound": output}
    if row == "candidate":
        assert keys == 19_133 and blocks == (1_872_026 if role == "registration" else 2_750_672)
    else:
        assert len(item["paths"]) == 1
    codec = backend["codec_and_tree"]
    assert codec["witness_size_validations"] == (
        codec["quicksilver_witness_size_validations"] + codec["proof_params_witness_size_validations"]) == 3
    assert codec["proof_params_constraint_range_validations"] == 1
    assert codec["leaf_hash_key_vector_hash_and_commitment_scratch_init_bytes"] == 304
    assert codec["counter_evaluations"] == 1 and codec["grinding_retries"] == 0
    assert codec["proof_payload_bytes"] == schedule.front.PROOF_BYTES[row, role]
    # Every Keccak output bit of 23 rounds and of the last output is a product.
    relation = backend["relation"]
    selectors = 1000 if role == "vote" else 0
    assert relation["constraints"] == sum(1600 * 11 + out for out in outputs) + (67 if selectors else 0) + ell
    # Replay individual absorb and squeeze blocks, including the extra output
    # permutation for challenge 1. Charge each call exactly once.
    backend_sizes = [(94, 128), (158, 16), (78 + 64 * tau, 64)]
    backend_sizes += [(78 + 112 * n, 64) for n in leaf_counts]
    backend_sizes += [(162, 2)] * gates
    backend_sizes += [(78 + 64 + 64 + (tau - 1) * (ell // 8) + 10 * gates // 8 + 16 + 32, 264),
                      (78 + 264 + 256 + ell // 8, 104), (78 + 104 + 224 + 4, 32)]
    for path in item["paths"]:
        sponges = [(size, out, 136) for size, out in backend_sizes]
        sponges += [(entry["absorbed_bytes"], 64, entry["rate"]) for entry in path["frontend_hashes"]]
        hashes = path["all_hashes_including_backend"]
        assert hashes["calls"] == len(sponges)
        assert hashes["absorbed_bytes"] == sum(size for size, _, _ in sponges)
        assert hashes["squeezed_bytes"] == sum(out for _, out, _ in sponges)
        assert hashes["keccak_f1600"] == sum(len(range(0, size + 1, rate)) + len(range(rate, out, rate))
                                             for size, out, rate in sponges)


def test_non_candidate_adapters_and_unknown_entries_refused(cases):
    backend = cases["candidate", "vote"]["backend"]
    with pytest.raises(ValueError, match="comparator"):
        schedule._path("comparator", "vote", 1000, "canonical_v1", backend)
    with pytest.raises(ValueError, match="entry"):
        schedule._path("candidate", "vote", 1000, "warm", backend)


def test_canonical_vote_permutations_follow_each_outcome_and_list_size(cases):
    largest = schedule.canonical_vote_permutations(ROOT, 1000)
    bounds = cases["candidate", "vote"]["paths"][1]["diagnostic_worker"]["outcome_bounds"]
    assert largest == {stage: bound["keccak_f1600"] for stage, bound in bounds.items()}
    # A list entry adds 128 bytes to several frames of the statement and to one of the proof message.
    small = schedule.canonical_vote_permutations(ROOT, 3)
    assert (small["complete"], small["proof"], small["stamp"]) == (16_191, 12_948, 3_916)
    assert (largest["complete"], largest["proof"], largest["stamp"]) == (26_021, 22_778, 7_489)
    assert small["complete"] - small["proof"] == largest["complete"] - largest["proof"] == 3_243
    for seats in (2, 1001):
        with pytest.raises(ValueError):
            schedule.canonical_vote_permutations(ROOT, seats)


@pytest.mark.parametrize("path", [
    schedule.MODEL, schedule.FRONT, "scripts/parliament_ballot_field_products.py",
    "crates/iroha_zkp_vole/src/field/accel.rs", "crates/iroha_zkp_vole/src/vole/convert.rs",
    schedule.BALLOT + "context.rs", "crates/iroha_zkp_vole/src/vole.rs",
    "crates/norito/src/core/encode_frames.rs", "scripts/prepare_parliament_ballot_memory_entry.py",
    "crates/iroha_parliament_ballot/examples/canonical_resource_probe/workspace.rs",
    "crates/iroha_parliament_ballot_proof/examples/memory_entry/fatal.rs",
    "crates/iroha_parliament_ballot_proof/examples/resource_contract/arena.rs",
    "crates/iroha_parliament_ballot/examples/canonical_resource_probe/hook_scope.rs",
    "vendor/aes/src/backends/soft.rs", "crates/iroha_zkp_vole/src/prg.rs", "crates/iroha_zkp_vole/src/prg/accel.rs",
    "vendor/aes/src/backends/fixslice/aes256.rs",
    "vendor/aes/src/backends/x86_aes/expand.rs", "vendor/aes/src/backends/aarch64_aes/expand.rs",
    "crates/norito/src/core/encoder.rs", "crates/norito/src/core/byte_sequence.rs",
    "crates/norito_derive/src/binary_decode.rs",
    "crates/norito_derive/src/schema_identity.rs",
    "crates/norito_derive/src/lib.rs",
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
])
def test_refuses_changed_implementation_or_formula(path, monkeypatch):
    original = Path.read_bytes

    def changed_bytes(file):
        return original(file) + (b"\n" if file == ROOT / path else b"")

    if path == schedule.MODEL:
        original_text = Path.read_text

        def changed_text(file, *args, **kwargs):
            source = original_text(file, *args, **kwargs)
            if file != ROOT / path:
                return source
            assert source.count('"u_tilde": 128') == 1
            return source.replace('"u_tilde": 128', '"u_tilde": 127')

        monkeypatch.setattr(Path, "read_text", changed_text)
    else:
        monkeypatch.setattr(Path, "read_bytes", changed_bytes)
    with pytest.raises(ValueError, match="changed"):
        schedule.report(ROOT)
