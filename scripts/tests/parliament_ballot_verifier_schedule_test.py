"""Independent arithmetic and drift controls for the ordinary verifier schedule."""

from collections import Counter
from copy import deepcopy
from pathlib import Path
import struct

import pytest

import parliament_ballot_envelope_accounting as wire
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
    for length, count in ((64, sum(leaf_counts) - 1), (144, revealed), (width, revealed)):
        for offset in range(0, length, 128):
            batches[len(range(0, min(128, length - offset), 16))] += count
    assert backend["prg_detail"]["encrypt_calls_by_slice_length_1_to_8"] == [batches[n] for n in range(1, 9)]
    assert backend["prg_detail"]["provider_drops"] == sum(leaf_counts) - 1 + 2 * revealed
    assert backend["prg_detail"]["output_piece_copies"] == sum(n * k for n, k in batches.items())
    if row == "candidate":
        assert backend["prg_detail"]["output_piece_copies"] == (1872026 if role == "registration" else 2750672)
    else:
        assert len(item["paths"]) == 1
    crt = backend["crt_and_vole"]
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
