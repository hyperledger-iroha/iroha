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
def test_codecs_stop_before_provider_construction(cases, row, trees, leaves, grind, opening):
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


def test_provider_receipt_and_workspace_dependency_edges(monkeypatch):
    source = schedule._provider_inputs(ROOT)
    assert source["compile_only"] and not source["compiled_call_graph_verified"]
    assert len(source["targets_and_modes"]) == 8
    assert source["probe_packages"]["cipher"] == "0.5.2"
    original = Path.read_text
    for before, after in [('version = "0.5.2"\nsource', 'version = "0.5.99"\nsource'),
                          (' "cipher",\n "cpubits",', ' "other",\n "cpubits",')]:
        def changed(file, *args, **kwargs):
            value = original(file, *args, **kwargs)
            return value.replace(before, after) if file == ROOT / "Cargo.lock" else value

        monkeypatch.setattr(Path, "read_text", changed)
        with pytest.raises(ValueError, match="provider layout .* changed"):
            schedule._provider_inputs(ROOT)


@pytest.mark.parametrize("count", [0, 1, 3, 8])
def test_key_expansion_uses_constructions_and_counts_interior_keys(count):
    modes = schedule._provider_dispatch([1] * 8, count)
    costs = {k: v["key_expansion"] for k, v in modes.items()}
    # Replay each hardware key from the original two 128-bit blocks.
    words = range(8, 60)
    transformed = sum(i % 8 in (0, 4) for i in words)
    rotated = sum(i % 8 == 0 for i in words)
    common = {"forward_array_bytes": 240 * count, "inverse_array_bytes": 240 * count,
              "inverse_mix_columns": len(range(1, 14)) * count}
    assert costs["aarch64_aes"] == {
        **common, "le_u32_loads": 8 * count, "generated_words": len(words) * count,
        "column_xors": len(words) * count, "sub_word_aese": transformed * count,
        "rotate_right": rotated * count, "round_constant_xors": rotated * count,
    }
    assists = sum(min(2, 15 - pos) for pos in range(2, 15, 2)) * count
    for name in ("x86_aes", "x86_vaes256", "x86_vaes512"):
        assert costs[name] == {
            **common, "block_loads": 2 * count, "keygen_assists": assists,
            "shuffles": assists, "byte_shifts": 3 * assists, "vector_xors": 4 * assists,
        }
    halves = sum(1 + int(i < 7) for i in range(1, 8)) * count
    assert costs["soft_u64"] == {
        "round_key_array_bytes": 960 * count, "broadcasts": 2 * count, "bitslices": 2 * count,
        "memshift32": halves, "sub_bytes": halves, "sub_bytes_nots": halves + 14 * count,
        "xor_columns": halves, "add_round_constant_bit": 7 * count,
        "inverse_row_shifts_default": (3 * len(range(8, 104, 32)) + 1) * count,
        "inverse_row_shifts_compact": len(range(8, 120, 16)) * count,
    }
    assert costs == {k: v["key_expansion"] for k, v in
                     schedule._provider_dispatch([0] * 7 + [count], count).items()}


def test_candidate_key_totals_and_invalid_provider_refusal(cases):
    providers = cases["candidate", "vote"]["backend"]["prg_detail"]["alternative_provider_paths"]
    assert providers["aarch64_aes"]["key_expansion"]["generated_words"] == 994_916
    assert providers["x86_vaes512"]["key_expansion"]["inverse_mix_columns"] == 248_729
    for bad in (True, -1, 1.5):
        with pytest.raises(ValueError, match="key count"):
            schedule._key_expansion("soft_u64", bad)
    with pytest.raises(ValueError, match="provider"):
        schedule._key_expansion("other", 1)


def test_each_provider_slice_starts_a_new_tail():
    for size in range(1, 9):
        modes = schedule._provider_dispatch([int(size == n) for n in range(1, 9)], 1)
        assert set(modes) == {"soft_u64", "aarch64_aes", "x86_aes", "x86_vaes256", "x86_vaes512"}
        for name, width, broadcast in (("soft_u64", 4, 0), ("aarch64_aes", 8, 0),
                                       ("x86_aes", 8, 0), ("x86_vaes256", 30, 480),
                                       ("x86_vaes512", 64, 960)):
            mode = modes[name]
            left = size
            full = 0
            while left >= width:
                left -= width
                full += 1
            assert mode["parallel_calls"] == full
            assert mode["tail_calls"] == 1 and mode["tail_single_calls"] == left
            assert mode["key_broadcast_output_bytes"] == broadcast
            assert mode["forward_key_schedule_calls"] == 1
            assert mode["inverse_key_schedule_calls"] == int(width != 4)
            assert mode["lane_rounds"] == 14 * (size + (3 * left if width == 4 else 0))
            assert mode["tail_scratch_init_bytes"] == (64 * left if width == 4 else 0)
    for batches, count in (([0], 1), ([-1] * 8, 1), ([True] * 8, 1), ([0] * 8, 1)):
        with pytest.raises(ValueError, match="workload"):
            schedule._provider_dispatch(batches, count)


def test_eight_blocks_can_be_an_in_place_batch_or_a_short_copy():
    for width in (113, 127, 128, 129, 256):
        # One internal node, one leaf, one VOLE expansion.
        sizes = (64, 144, width)
        prg = {
            "aes256_input_blocks_upper_bound": sum(len(range(0, size, 16)) for size in sizes),
            "encrypt_slice_calls_upper_bound": sum(len(range(0, size, 128)) for size in sizes),
            "aes256_provider_constructions_upper_bound": len(sizes),
            "expanded_output_bytes_upper_bound": sum(sizes),
        }
        result = schedule._prg_costs({"prg": prg}, 2, 1, width)
        assert result["output_piece_copies"] == (2 if width in (128, 256) else 3)
        assert result["output_copy_bytes"] == 80 + width % 128
        assert result["full_batches_in_place"] == 1 + width // 128
        assert result["block_array_init_and_zeroize_bytes_each"] == 128 * result["output_piece_copies"]
        assert result["in_place_output_bytes"] + result["output_copy_bytes"] == sum(sizes)


@pytest.mark.parametrize("row", ["candidate", "comparator"])
@pytest.mark.parametrize("role", ["registration", "vote"])
def test_tree_work_bounds_all_backend_refusal_prefixes(cases, row, role):
    backend = cases[row, role]["backend"]
    totals = backend["diagnostic_arena"]
    constructors = backend["prg_detail"]["provider_drops"]
    assert totals["provider_box_drop_zeroize_bytes"] == 960 * constructors
    for seats in (3, 4, 500, 1000):
        trace = schedule.workspace.backend.backend_trace(row, role, seats)
        reads = writes = requests = 0
        for event in trace:
            if event["op"] == "free":
                continue
            n = 1
            if event["op"] == "repeat_restoring":
                n, event = event["max"], event["body"][0]
            # Charge complete release for each successful prefix owner.
            # A failed request can only read the root and writes nothing.
            assert reads + 1 <= totals["tree_byte_reads"] and writes <= totals["tree_byte_writes"]
            size = 32 << 20
            requests += n
            reads += n
            writes += 2 * n
            while size // 2 >= max(64, event["size"], event["align"]):
                size //= 2
                reads += n * (1 + 2 + 2)
                writes += n * (1 + 1)
        assert requests == totals["allocation_attempts"] == totals["releases"]
        assert totals["arena_lock_acquisitions"] == 3 * requests
        assert reads <= totals["tree_byte_reads"] and writes <= totals["tree_byte_writes"]
        if seats == 3:
            assert reads == totals["tree_byte_reads"] and writes == totals["tree_byte_writes"]
    with pytest.raises(ValueError, match="counts"):
        schedule._arena_costs(row, role, constructors - 1, 960)
    with pytest.raises(ValueError, match="layout"):
        schedule._arena_costs(row, role, constructors, 959)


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
def test_backend_batches_crt_control_and_arithmetic(cases, row, depths, gates, role, ell, outputs):
    item = cases[row, role]
    backend = item["backend"]
    leaf_counts = [2 ** depth for depth in depths]
    revealed = sum(count - 1 for count in leaf_counts)
    tau = len(depths)
    width = (ell + 10 * max(depths) + 7) // 8
    batches = Counter()
    direct = tails = copied = 0
    for length, count in ((64, sum(leaf_counts) - 1), (144, revealed), (width, revealed)):
        for offset in range(0, length, 128):
            chunk = min(128, length - offset)
            batches[len(range(0, chunk, 16))] += count
            if chunk == 128:
                direct += count
            else:
                tails += count
                copied += chunk * count
    prg = backend["prg_detail"]
    assert prg["encrypt_calls_by_slice_length_1_to_8"] == [batches[n] for n in range(1, 9)]
    assert prg["provider_drops"] == sum(leaf_counts) - 1 + 2 * revealed
    assert prg["full_batches_in_place"] == direct and prg["in_place_output_bytes"] == 128 * direct
    assert prg["output_piece_copies"] == tails and prg["output_copy_bytes"] == copied
    assert prg["block_array_init_and_zeroize_bytes_each"] == 128 * tails
    assert prg["fill_bits_last_byte_masks"] == revealed
    blocks = sum(n * k for n, k in batches.items())
    assert prg["logical_aes256_encryption_rounds"] == 14 * blocks
    assert prg["fixslice_soft_lane_rounds_upper_bound"] == 14 * (
        blocks + 3 * sum((n % 4) * k for n, k in batches.items()))
    if row == "candidate":
        assert blocks == (1872026 if role == "registration" else 2750672)
    else:
        assert len(item["paths"]) == 1
    crt = backend["crt_and_vole"]
    tiles = len(range(0, ell, 8)) * len(range(0, 256, 8))
    assert crt["transpose_tiles"] == crt["transpose_le_u64_decodes_and_encodes_each"] == tiles
    assert crt["transpose_byte_reads_and_writes_each"] == ell * 32
    assert crt["transpose_input_index_products_and_sums_each"] == ell * 32
    swaps = len((7, 14, 28)) * tiles
    assert crt["transpose_u64_masks"] == swaps
    assert crt["transpose_u64_shifts"] == 2 * swaps
    assert crt["transpose_u64_xors"] == 3 * swaps
    assert crt["modulus_degree_calls"] == sum(len(depths[:i]) + 1 for i in range(tau))
    assert crt["modulus_reads"] == crt["modulus_degree_calls"] + tau
    assert crt["matrix_vector_output_zero_words"] == (gates + 63) // 64 + 21 * 4
    assert crt["correction_index_bit_tests"] == sum(depths[1:])
    assert crt["column_zeroize_bytes"] == sum(depths) * width
    assert crt["packed_load_copy_bytes"] == 32 + 10 * gates // 8
    assert crt["packed_load_word_and_scratch_init_bytes_each"] == 32 + 10 * 88
    assert crt["packed_store_fill_and_copy_bytes_each"] == 32 + 320
    codec = backend["codec_and_tree"]
    assert codec["witness_size_validations"] == (
        codec["quicksilver_witness_size_validations"] + codec["proof_params_witness_size_validations"]) == 3
    assert codec["proof_params_constraint_range_validations"] == 1
    assert codec["leaf_hash_key_vector_hash_and_commitment_scratch_init_bytes"] == 304
    assert backend["field"]["decode_limb_array_init_bytes"] == 8 * backend["field"]["field_decode_le_words"]
    assert backend["codec_and_tree"]["counter_evaluations"] == 1
    assert backend["codec_and_tree"]["grinding_retries"] == 0
    assert backend["codec_and_tree"]["proof_payload_bytes"] == schedule.front.PROOF_BYTES[row, role]
    field, relation = backend["field"], backend["relation"]
    assert field["degree_operand_option_tests"] == (
        relation["constraint_system_additions"] + relation["multiplications"])
    assert field["degree_alignment_comparisons"] == relation["constraint_system_additions"]
    assert field["stream_error_checks"] == relation["constraints"] + ell + 1
    assert field["stream_first_error_writes"] == 1
    control = backend["relation_control"]
    nonlinear = sum(sum([1600] * 23 + [out]) for out in outputs)
    selectors = 1000 if role == "vote" else 0
    relation_constraints = sum(1600 * 11 + out for out in outputs) + (67 if selectors else 0)
    constraints = relation_constraints + ell
    assert control["nonlinear_output_entries"] == nonlinear
    assert control["selector_products"] == selectors
    assert control["public_list_bit_tests"] == 1024 * selectors
    products = backend["field"]["full_products_by_phase"]
    assert products["stream_lifts"] == products["zk_hash"] == constraints
    assert products["relation"] == nonlinear + selectors + (64 if selectors else 0)
    full = (revealed + 4 * (ell + 6) + 4 + 4 + 7 + ell + products["relation"]
            + (289864 if selectors else 192044) + constraints * 2 + 6 + 2 + 6)
    assert sum(products.values()) == full
    tail = constraints + ell + 6
    alternatives = backend["field"]["alternative_word_product_paths"]
    words = 4 * (4 * full + tail + 12 * revealed)
    assert alternatives["hardware_carryless_products"] == words
    assert alternatives["portable"]["wrapping_mul"] == 2 * 4 * 4 * words
    assert backend["field"]["reduction_shift_xor_pairs"] == (4 + 3) * (4 * full + tail + 4 * revealed)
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


def test_inconsistent_work_and_non_candidate_adapters_refused(cases):
    changed = deepcopy(cases["candidate", "vote"]["backend"])
    changed["arithmetic"]["gf256_full_multiply_upper_bound"] -= 1
    with pytest.raises(ValueError, match="arithmetic"):
        schedule._field_costs(changed, 53504, 108931)
    changed["prg"]["aes256_input_blocks_upper_bound"] -= 1
    with pytest.raises(ValueError, match="AES"):
        schedule._prg_costs(changed, 6400, 6367, 6698)
    with pytest.raises(ValueError, match="comparator"):
        schedule._path("comparator", "vote", 1000, "canonical_v1", changed)
    with pytest.raises(ValueError, match="entry"):
        schedule._path("candidate", "vote", 1000, "warm", changed)


@pytest.mark.parametrize("path", [
    schedule.MODEL, schedule.FRONT, schedule.BALLOT + "context.rs", "crates/iroha_zkp_vole/src/vole.rs",
    "crates/norito/src/core/encode_frames.rs", "scripts/prepare_parliament_ballot_memory_entry.py",
    "crates/iroha_parliament_ballot/examples/canonical_resource_probe/workspace.rs",
    "crates/iroha_parliament_ballot_proof/examples/memory_entry/fatal.rs",
    "crates/iroha_parliament_ballot_proof/examples/resource_contract/arena.rs",
    "crates/iroha_parliament_ballot/examples/canonical_resource_probe/hook_scope.rs",
    "vendor/aes/src/backends/soft.rs", "crates/iroha_zkp_vole/src/prg.rs",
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
            return source.replace("340780", "0") if file == ROOT / path else source

        monkeypatch.setattr(Path, "read_text", changed_text)
    else:
        monkeypatch.setattr(Path, "read_bytes", changed_bytes)
    with pytest.raises(ValueError, match="changed"):
        schedule.report(ROOT)
