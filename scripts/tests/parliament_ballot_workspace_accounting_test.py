"""Cross-check occupancy, interval and worker source premises for cold verification."""

from copy import deepcopy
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
        products["size"] = 40 * seats
        assert actual == trace
        block = storage.block_bytes(40 * seats, 8)
        if block not in ends:
            ends[block] = storage.placement(actual, prefix)["max_block_end_upper_bound"]
            assert storage.largest_sufficient_prefix(actual) == limit
    assert list(ends) == [1 << bits for bits in range(7, 17)]
    assert list(ends.values()) == [maximum - (1 << 16)] * 9 + [maximum]
