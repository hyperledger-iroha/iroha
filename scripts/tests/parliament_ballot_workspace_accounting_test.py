"""Cross-check occupancy, interval and worker source premises for cold verification."""

from copy import deepcopy
from itertools import combinations
from pathlib import Path
import shutil
import sys

import pytest

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts"))
import parliament_ballot_workspace_accounting as storage


@pytest.mark.parametrize("page", [32, 4096, 16384, 65536])
def test_workspace_counts_tree_both_guards_and_fatal_control(page):
    result = storage.partition(page)
    assert result["workspace_reserved_bytes"] == (41 << 20) + (64 << 10) + 3 * page
    assert result["tree_bytes_inside_metadata"] == (1 << 20) - 1
    assert result["max_tree_descent_edges"] == 19
    assert result["unassigned_bytes"] + result["workspace_reserved_bytes"] == 64 << 20


@pytest.mark.parametrize("page", [False, -1, 0, 1, 2, 4, 8, 16, 48, 131072])
def test_refuse_unsupported_or_inexact_page(page):
    with pytest.raises(ValueError, match="page size"):
        storage.partition(page)


def test_production_report_uses_conditional_prefix_and_replay():
    report = storage.report(ROOT)
    assert not report["profile_qualified"] and not report["complete_workspace_certificate"]
    assert not report["native_completion_proved"] and not report["all_typed_prefixes_proved"]
    assert report["provider_block_bytes"] == 1024
    assert len(report["cases"]) == 8
    for case in report["cases"]:
        placement = case["with_frontend"]
        assert placement["live_backend_owners_at_exit"] == 0
        assert case["isolated_backend"]["live_exit_block_bytes"] == 0
        assert placement["max_block_end_upper_bound"] <= 32 << 20
        expected = 22_001_664 if case["row"] == "candidate" else 12_449_792
        assert case["largest_sufficient_prefix_bytes"] == expected
        trace = storage.backend.backend_trace(case["row"], case["role"], 1000, case["accel"])
        assert storage.placement(trace, expected)["max_block_end_upper_bound"] <= 32 << 20
        with pytest.raises(ValueError, match="insufficient contiguous suffix"):
            storage.placement(trace, expected + storage.MIN_BLOCK)
        if case["row"] == "candidate" and case["role"] == "vote":
            assert placement["max_block_end_upper_bound"] == 31_768_576
            assert placement["provider_constructions_upper_bound"] == 19_133
            phase = case["canonical_backend_phase"]
            assert phase["typed_plus_backend_requested_upper_bytes"] == 4_694_691
            assert phase["typed_plus_backend_buddy_upper_bytes"] == 5_544_640
            assert phase["with_hooks_requested_upper_bytes"] == 4_694_771
            assert phase["with_hooks_buddy_upper_bytes"] == 5_544_832
            assert phase["scattered_placement"]["initially_free_regions_required"] == 3
            bins = phase["frontend_bins_before_free_regions"]
            assert bins["slots"] == 104 and bins["named_live_count_upper"] == 17
            assert bins["excluded_live_count_allowed"] == 87
            assert bins["prefix_bytes"] == 26 << 20
            assert bins["bin_bytes"] == 262144
            assert bins["premise"] == report["canonical_vote_phases"]["alternative_bin_bound"]["premise"]
        else:
            assert "canonical_backend_phase" not in case


def test_canonical_owners_are_distinct_and_exclude_stamp_temporaries():
    owners = storage.typed_retained(ROOT)
    sizes = owners["requested_upper_bytes"]
    assert sizes["owned_context"] == sizes["encoded_context"] == 130995
    assert sizes["owned_envelope"] == 233455 and sizes["envelope_proof_box"] == 233012
    for name in ("context_commitments", "proof_list", "vote_statement_list", "vote_public_concat"):
        assert sizes[name] == 128000
    assert len(sizes) == 11
    # Flatten the Arc allocation independently. Its five vector headers
    # include the bond's possible Heap variant, beside the required bodies,
    # commitments, encoded context and proof list. Four 32-byte identifiers
    # and nine 64-byte digests remain inline. Each scalar receives 16 bytes.
    arc = 5 * 32 + 4 * 32 + 9 * 64 + 41 * 16
    assert sizes["scoped_context_arc"] == sum(owners["scoped_context_arc_inline_upper_bytes"].values())
    assert sizes["scoped_context_arc"] == arc == 1520
    assert sizes["required_bodies"] == 10 * 4 * 16
    expected = 233455 + 233012 + 2 * 130995 + 4 * 128000 + 16 + 640 + arc
    assert owners["sum_requested_upper_bytes"] == expected == 1_242_633
    rounded = 2 * 262144 + 6 * 131072 + 64 + 1024 + 2048
    assert owners["sum_buddy_upper_bytes"] == rounded == 1_313_856
    assert owners["premises"] and owners["exclusions"]


def test_vote_frame_growth_covers_every_append_and_roster_size():
    bounds = storage.vote_frame_growth()
    assert bounds == [8, 17, 34, 87, 174, 348, 128233, 256466]
    reached = set()
    for seats in range(3, 1001):
        writes = [2, 15, 2, 4, 64, 4, 64, 4, 64, 4, 2, 4, seats * 128,
                  4, 128, 4, 64, 4, 1, 4, 64]
        length = capacity = growth = 0
        for write in writes:
            length += write
            if length > capacity:
                capacity = max(length, 8, capacity * 2)
                assert capacity <= bounds[growth]
                if capacity == bounds[growth]:
                    reached.add(growth)
                growth += 1
        assert length == seats * 128 + 506
    assert reached == set(range(len(bounds)))


def test_bond_backing_covers_sign_extension_and_all_digit_boundaries():
    costs = storage.bond_storage()
    peak = [0, 0, 0]
    for bits in range(4096):
        # Positive top bit may require a separate zero sign byte. Negative
        # powers of two may instead use the high bit of the final byte.
        for value in ((1 << bits) - 1, -(1 << bits)):
            width = (max(0, value if value >= 0 else ~value).bit_length() + 8) // 8 if value else 0
            signed = value.to_bytes(width, "little", signed=True)
            magnitude = abs(int.from_bytes(signed, "little", signed=True))
            limbs = 0
            while magnitude:
                magnitude >>= 64
                limbs += 1
            backing = 0 if limbs <= 1 else limbs * 8
            assert len(range(0, width, 8)) <= costs["decode_chunks_upper"]
            peak[0] = max(peak[0], backing)
            if 0 <= value < (1 << 511):
                assert limbs <= costs["divisibility_probe_limbs_upper"]
                peak[1] = max(peak[1], backing)
                if 0 < value < (1 << 128):
                    peak[2] = max(peak[2], backing)
    assert peak == [costs[k + "_backing_bytes"] for k in ("raw", "decoded", "valid")] == [512, 64, 16]
    assert costs["decoded_and_limit_requested_bytes_upper"] == 80
    assert costs["decoded_and_limit_buddy_bytes_upper"] == 128
    assert costs["comparison_digit_copies_per_check_upper"] == [10, 4]
    assert costs["comparison_multiply_steps_per_check"] == 20 and costs["decimal_shift_passes"] == 0
    assert costs["comparison_product_limbs_per_operand"] == costs["comparison_aligned_limbs_per_operand"] + 1
    assert costs["native_digits_inline_buffer_bytes"] == costs["serialize_inline_buffer_bytes_per_call"] == 512
    retained = storage.typed_retained(ROOT)
    retained["requested_upper_bytes"]["bond_digits"] = 24
    with pytest.raises(ValueError, match="bond width"):
        storage.canonical_phases(retained, storage.wire.report(ROOT))


def test_prefix_accounting_separates_control_owners_and_releases_scratch():
    report = storage.report(ROOT)
    model = report["canonical_vote_phases"]
    stages = model["phases"]
    assert model["hook_requested_upper_bytes"] == {
        "original_hook_arc": 48, "forwarding_hook": 16, "decode_hook": 16,
    }
    assert stages["context_decode"]["scratch_requests_upper_bytes"] == [80, 80, 32000, 320]
    for stage in ("decoded_policy_validation", "derived_policy_validation"):
        assert stages[stage]["scratch_requests_upper_bytes"] == [16]
        assert stages[stage]["new_owners"] == []
    assert stages["decoded_policy_validation"]["including_prevalidation"]["requested_upper_bytes"] == (
        262144 + 163840 + 128000 + 64000 + 64 + 80 + 16
    )
    assert stages["derived_policy_validation"]["including_prevalidation"]["requested_upper_bytes"] == (
        262144 + 130995 + 128000 + 640 + 16 + 80 + 16
    )
    assert stages["body_digest"]["scratch_requests_upper_bytes"] == [158, 158]
    assert stages["policy_hash"]["scratch_requests_upper_bytes"] == [535]
    assert stages["scope"]["scratch_requests_upper_bytes"] == [72, 79, 79] * 2
    assert stages["stamp"]["scratch_requests_upper_bytes"] == [233012, 233418, 8, 8]
    assert stages["after_backend"]["scratch_requests_upper_bytes"] == [4, 480]
    profile = stages["vote_profile"]["scratch_requests_upper_bytes"]
    assert stages["context_profile"]["scratch_requests_upper_bytes"] == profile
    assert len(profile) == 16
    assert stages["stamp"]["buddy_upper_bytes"] == 1_576_320
    assert model["outside_backend_requested_upper_bytes"] == 1_756_080
    assert model["outside_backend_buddy_upper_bytes"] == 1_839_424
    assert stages["vote_message"]["buddy_upper_bytes"] == model["outside_backend_buddy_upper_bytes"]
    assert model["backend_entry_requested_upper_bytes"] == 1_242_633 + 80
    assert model["backend_entry_buddy_upper_bytes"] == 1_313_856 + 3 * 64

    # Scratch contributes to carried ends only in phases that can allocate
    # surviving storage after scratch. Include two decode scopes twice, two
    # span plans and the duplicate rosters overlapping the two conversions.
    overlap = 4 * 128 + 32768 + 512 + 2 * 131072
    end = 2 * (1_313_856 + 3 * 64 + overlap)
    assert model["backend_entry_end_above_excluded_prefix_upper_bytes"] == end
    base = model["sufficient_excluded_prefix_bytes"]
    assert base + end == 20 << 20
    for stage in stages.values():
        assert base + stage["end_above_excluded_prefix_upper_bytes"] <= storage.HEAP_BYTES
    assert model["premises"] and model["exclusions"]


@pytest.mark.parametrize("extra, prefix_mib", [(51, 20), (87, 26)])
def test_prevalidation_widths_and_bin_occupancy_across_all_phases(extra, prefix_mib):
    report = storage.report(ROOT)
    model = report["canonical_vote_phases"]
    stages = model["phases"]
    admission = model["alternative_bin_bound"]
    assert admission["raw_owner_widths"] == {
        "owned_envelope": 262144, "owned_context": 163840,
        "required_bodies": 64000, "bond_digits": 512,
    }
    before = stages["context_decode"]["including_prevalidation"]
    assert before["requested_upper_bytes"] == (
        262144 + 163840 + 128000 + 64000 + 512 + 80 + 2 * 80 + 2 * 32000
    )
    assert before["buddy_upper_bytes"] == 787392
    assert stages["envelope_decode"]["including_prevalidation"]["requested_upper_bytes"] == (
        stages["envelope_decode"]["requested_upper_bytes"] + 262144 - 233455
    )
    assert stages["stamp"]["including_prevalidation"]["requested_upper_bytes"] == (
        stages["stamp"]["requested_upper_bytes"]
    )
    assert admission["named_live_count_upper"] == 29
    assert admission["excluded_live_count_allowed"] == 51
    assert admission["bin_bytes"] == 262144
    assert admission["prefix_bytes"] == 20 << 20
    assert len(stages) == 20
    for name, expected in (("context_profile", 12), ("vote_profile", 17), ("vote_message", 17)):
        assert stages[name]["including_prevalidation"]["simultaneous_owner_count_upper"] == expected

    # Maximize occupancy by filling one entire bin per excluded owner and
    # per named request, even for tiny temporaries. Keep the new owners and
    # drop only scratch between stages. The most crowded phase fills the
    # prefix exactly. The backend has to fit without moving its inputs.
    arena = storage.Buddy()
    for i in range(extra):
        arena.allocate(f"excluded.{i}", 262144, 16)
    peak = 0
    assert model["phase_order"] == list(stages)
    for name in model["phase_order"]:
        stage = stages[name]
        if name == "after_backend":
            before = arena.state()
            for accel in (False, True):
                arena.replay(storage.backend.backend_trace("candidate", "vote", 1000, accel))
                assert arena.state() == before
        for owner in stage["new_owners"]:
            arena.allocate(owner, 262144, 16)
        if extra == 87 and name in ("context_profile", "vote_profile", "vote_message"):
            if name == "vote_message":
                writes = (2, 15, 2, 4, 64, 4, 64, 4, 64, 4, 2, 4, 128000,
                          4, 128, 4, 64, 4, 1, 4, 64)
                events, last, _ = storage.backend.vec_trace(writes, "frame", "test")
                events = [{"op": "alloc", "id": "concat"}, *events, {"op": "free", "id": last},
                          {"op": "free", "id": "concat"}]
            else:
                events = storage.backend.profile_trace("candidate")
            before = arena.state()
            high = len(arena.live)
            for event in events:
                if event["op"] == "alloc":
                    arena.allocate(event["id"], 262144, 16)
                else:
                    arena.release(event["id"])
                high = max(high, len(arena.live))
                peak = max(peak, max(block.offset + block.block for block in arena.live.values()))
            assert arena.state() == before
            assert high == extra + stage["including_prevalidation"]["simultaneous_owner_count_upper"]
            continue
        scratch = [f"scratch.{i}" for i in range(len(stage["scratch_requests_upper_bytes"]))]
        for owner in scratch:
            arena.allocate(owner, 262144, 16)
        assert len(arena.live) == extra + stage["including_prevalidation"]["owner_count_upper"]
        peak = max(peak, max(block.offset + block.block for block in arena.live.values()))
        for owner in scratch:
            arena.release(owner)
    assert peak == prefix_mib << 20


def test_prefix_accounting_rejects_owner_or_wire_drift():
    retained = storage.typed_retained(ROOT)
    widths = storage.wire.report(ROOT)
    with pytest.raises(ValueError, match="policy length"):
        storage.canonical_phases(retained, {**widths, "context_max_bytes": 130520})
    with pytest.raises(ValueError, match="exceeds one bin"):
        storage.canonical_phases(retained, {**widths, "authorization_bytes": (1 << 18) + 1})
    retained["requested_upper_bytes"]["unmodelled"] = 64
    with pytest.raises(ValueError, match="missing"):
        storage.canonical_phases(retained, widths)


@pytest.mark.parametrize("vacancies, accel", [(4, True), (3, False), (3, True)])
def test_scattered_bound_survives_every_region_choice_and_partial_occupancy(vacancies, accel):
    trace = storage.backend.backend_trace("candidate", "vote", 1000, accel)
    retained = list(storage.typed_retained(ROOT)["buddy_upper_bytes"].values())
    proof = storage.scattered_placement(trace, retained)
    region = 2 << 20
    assert proof["region_bytes"] == region
    assert proof["whole_region_allocations"] == ["backend.columns", "backend.lifted", "backend.q"]
    assert proof["small_trace_end_upper_bytes"] == 1_687_552
    assert proof["initially_free_regions_required"] == proof["peak_regions_with_release_credit"] == 3
    assert proof["intervals_charged_for_scratch"] == 2
    assert proof["typed_regions_upper"] == 11 and proof["additional_occupied_regions_allowed"] == 2
    # Pre-fill all regions. In a subset of the layouts retain only a small
    # buddy in each occupied region, allowing small allocations outside the
    # projection and a final occupied block above the sufficient prefix.
    for vacant in combinations(range(16), vacancies):
        arena = storage.Buddy()
        filler = []
        for i in range(16):
            name = str(i)
            if i in vacant:
                arena.allocate(name, region, 16)
                filler.append(name)
            elif vacant[:2] == (1, 3):
                arena.allocate(name, 64, 16)
                for order in range(6, 21):
                    filler.append(f"{i}.{order}")
                    arena.allocate(filler[-1], 1 << order, 16)
            else:
                arena.allocate(name, region, 16)
        for name in filler:
            arena.release(name)
        before = arena.state()
        arena.replay(trace)
        assert arena.state() == before


def test_region_credit_needs_release_and_accounts_for_intervening_scratch():
    trace = storage.backend.backend_trace("candidate", "vote", 1000)
    arena = storage.Buddy()
    for i in range(14):
        arena.allocate(str(i), 2 << 20, 16)
    with pytest.raises(ValueError, match=r"backend\.lifted"):
        arena.replay(trace)

    release = trace.index({"op": "free", "id": "backend.columns"})
    delayed = trace.copy()
    delayed[release], delayed[release + 1] = delayed[release + 1], delayed[release]
    intervening = trace.copy()
    intervening[release + 1:release + 1] = [
        {"op": "alloc", "id": "extra", "size": 64, "align": 8},
        {"op": "free", "id": "extra"},
    ]
    for changed in (delayed, intervening):
        assert storage.scattered_placement(changed, [])["initially_free_regions_required"] == 4
        with pytest.raises(ValueError, match="insufficient free regions"):
            storage.scattered_placement(changed, [64] * 13)


def test_scattered_proof_refuses_oversized_owners_or_uncovered_trace():
    trace = storage.backend.backend_trace("candidate", "vote", 1000)
    for blocks in ([4 << 20], [65], [64] * 14):
        with pytest.raises(ValueError, match="scattered placement"):
            storage.scattered_placement(trace, blocks)
    # The small trace alone would need two regions.
    trace = [{"op": "alloc", "id": str(i), "size": size, "align": 8}
             for i, size in enumerate([4096, 2048, 2048, 2048])]
    trace += [{"op": "free", "id": str(i)} for i in range(4)]
    with pytest.raises(ValueError, match="insufficient free regions"):
        storage.scattered_placement(trace, [64])


def test_retained_owner_model_rejects_changed_collection_source(tmp_path):
    for name in storage.TYPED_FILES:
        (tmp_path / name).parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(ROOT / name, tmp_path / name)
    assert storage.source_digest(tmp_path, storage.TYPED_FILES) == storage.TYPED_REVIEWED
    (tmp_path / "crates/norito/src/core/collection.rs").write_bytes(b"")
    with pytest.raises(ValueError, match="typed frontend sources changed"):
        storage.typed_retained(tmp_path)


def test_prefix_search_distinguishes_no_allocations_failed_bounds_and_bad_traces():
    assert storage.largest_sufficient_prefix([]) == storage.HEAP_BYTES
    full = {"op": "alloc", "id": "all", "size": storage.HEAP_BYTES, "align": 8}
    release = {"op": "free", "id": "all"}
    assert storage.largest_sufficient_prefix([full, release]) == 0
    with pytest.raises(ValueError, match="insufficient contiguous suffix"):
        storage.largest_sufficient_prefix([{**full, "size": storage.HEAP_BYTES + 1}, release])
    with pytest.raises(ValueError, match="unowned release"):
        storage.largest_sufficient_prefix([release])


def test_placement_bound_survives_holes_and_preserves_existing_owners():
    for row in storage.backend.ROWS:
        for seats in (3, 409, 410, 819, 820, 1000):
            events = storage.backend.backend_trace(row, "vote", seats, True)
            arena = storage.Buddy()
            for i in range(8):
                arena.allocate(str(i), 1 << 20, 16)
            for i in (2, 6, 4):
                arena.release(str(i))
            original = arena.state()
            high = 8 << 20
            bound = storage.placement(events, high)["max_block_end_upper_bound"]
            for event in events:
                for item in event.get("body", [event]):
                    arena.replay([item])
                    if item["op"] == "alloc":
                        live = arena.live[item["id"]]
                        high = max(high, live.offset + live.block)
            assert high <= bound
            assert arena.state() == original


def test_unknown_lifetime_or_exhausted_suffix_is_not_a_bound():
    trace = storage.backend.backend_trace("candidate", "vote", 1000)
    box = next(t for t in trace if t["op"] == "repeat_restoring")
    wrong = deepcopy(box)
    wrong["body"][1]["id"] = "other"
    for events in ([wrong], [trace[0]], [trace[0]] * 2, [{"op": "free", "id": "lost"}]):
        with pytest.raises(ValueError):
            storage.placement(events, 0)
    for prefix in (True, -1, storage.HEAP_BYTES):
        with pytest.raises(ValueError):
            storage.placement(trace, prefix)


def test_changed_mapping_or_routing_requires_new_review(tmp_path):
    for name in storage.FILES:
        (tmp_path / name).parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(ROOT / name, tmp_path / name)
    assert storage.source_digest(tmp_path) == storage.REVIEWED
    for name in (storage.WORKER + "workspace.rs", storage.PROOF + "resource_contract/native.rs"):
        path = tmp_path / name
        path.write_bytes(path.read_bytes() + b"\n")
        with pytest.raises(ValueError, match="workspace source changed"):
            storage.report(tmp_path)
        shutil.copyfile(ROOT / name, path)


@pytest.mark.parametrize("row", ["candidate", "comparator"])
@pytest.mark.parametrize("accel", [False, True])
def test_only_product_vector_varies_across_all_vote_rosters(row, accel):
    """Compare every lifetime trace and both placement bounds for each rounded size."""
    trace = storage.backend.backend_trace(row, "vote", 1000, accel)
    products, = (event for event in trace
                 if event["op"] == "alloc" and event["id"] == "backend.relation.products")
    assert products["size"] == 40_000 and products["align"] == 8
    prefix = (20 if row == "candidate" else 8) << 20
    maximum = storage.placement(trace, prefix)["max_block_end_upper_bound"]
    limit = storage.largest_sufficient_prefix(trace)
    ends = {}
    for seats in range(3, 1001):
        actual = storage.backend.backend_trace(row, "vote", seats, accel)
        if row == "candidate":
            assert storage.scattered_placement(actual, [])["initially_free_regions_required"] == 3
        products["size"] = 40 * seats
        assert actual == trace
        block = storage.block_bytes(40 * seats, 8)
        if block not in ends:
            ends[block] = storage.placement(actual, prefix)["max_block_end_upper_bound"]
            assert storage.largest_sufficient_prefix(actual) == limit
    assert list(ends) == [1 << bits for bits in range(7, 17)]
    assert list(ends.values()) == [maximum - (1 << 16)] * 9 + [maximum]
