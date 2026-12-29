"""Replay ordered allocations from a fresh production FASTPQ arena."""

import importlib
import os
from pathlib import Path
import subprocess

import pytest


@pytest.fixture(scope="module")
def replay():
    with pytest.MonkeyPatch.context() as patch:
        patch.syspath_prepend(str(Path(__file__).resolve().parents[2] / "scripts/formal"))
        yield importlib.import_module("fastpq_funded_paths")


def test_whole_allocator_and_prepaid_storage_survive_extraction(replay):
    linked = replay.render(False)
    standalone = replay.render(True)
    original = replay.PATHS.read_text(encoding="utf-8")
    audit = replay.PATHS.with_suffix("") / "tests.rs"
    for source in (linked, standalone):
        assert "// @extract" not in source
        assert source.count(original) == 1
        assert replay.item(audit.read_text(encoding="utf-8"), "fn audit(") in source
        for helper in ("invariant", "checked_add", "check_limit"):
            assert replay.item(replay.PUBLIC.read_text(encoding="utf-8"), f"fn {helper}(") in source
    for module in ("allocation/buffer.rs", "release.rs", "shared.rs"):
        text = (replay.ALLOCATION / module).read_text(encoding="utf-8")
        assert text not in linked and text in standalone


def test_incomplete_and_ambiguous_assembly_fails(replay, monkeypatch, tmp_path):
    template = tmp_path / "probe.rs"
    original = replay.TEMPLATE.read_text(encoding="utf-8")
    monkeypatch.setattr(replay, "TEMPLATE", template)
    for bad in (original.replace("// @extract audit", ""), original + "// @extract audit\n"):
        template.write_text(bad, encoding="utf-8")
        with pytest.raises(ValueError, match="template markers"):
            replay.render(False)
    monkeypatch.setattr(replay, "ALLOCATION", tmp_path)
    for bad in ("", "pub mod release;\npub mod release;\n"):
        (tmp_path / "lib.rs").write_text(bad, encoding="utf-8")
        with pytest.raises(ValueError, match="declaration for release"):
            replay.allocation_source()


def test_linked_and_archived_rust_budget_boundaries(replay, tmp_path):
    case = replay.Case
    top = replay.U32_MAX
    samples = {
        case(2, 1, None): "none",
        case(3, 1, None): "some 1",
        case(3, 1, 1): "none",
        case(5, 2, 1): "none",
        case(6, 2, 1): "some 2 1",
        case(6, 1, 2): "some 1 2",
        case(6, 1, 1): "some 1 2",
        case(6, top, 0): f"some {top} 0",
        case(6, top, top): "none",
        case(7, top, top): f"some {top} 0",
    }
    rows = replay.vectors()
    assert len(rows) == len(set(rows)) == 1820
    assert set(samples).issubset(rows)
    inputs = replay.encode(list(samples))
    assert inputs.startswith("2 1 -\n3 1 -\n3 1 1\n")
    traces = replay.traces()
    expected = [replay.expected_trace(row) for row in traces]
    for binary in replay.compile_probe(tmp_path):
        # Both builds exercise all four checked additions before reading input.
        assert subprocess.check_output([binary], input="", text=True) == ""
        output = subprocess.check_output([binary], input=inputs, text=True)
        assert output.splitlines() == list(samples.values())
        longer = subprocess.check_output([binary], input=replay.encode_traces(traces), text=True)
        assert longer.splitlines() == expected


def test_replay_checks_each_stream_and_independent_result(replay):
    rows = [replay.Case(6, 7, 7)]
    good = "some 7 8\n"
    assert "1 accepted" in replay.validate(rows, good, good, good)
    for bad in ("", good * 2, "none", "some 7", "some 7 7", "some 8 7"):
        for index in range(3):
            streams = [good] * 3
            streams[index] = bad
            with pytest.raises(ValueError):
                replay.validate(rows, *streams)
        with pytest.raises(ValueError):
            replay.validate(rows, bad, bad, bad)
    with pytest.raises(ValueError, match="empty"):
        replay.validate([], "", "", "")


def test_tree_prefixes_include_shapes_rotations_merges_and_refusals(replay, tmp_path):
    top = replay.U32_MAX
    inputs = f"0 1 -\n9 10 2 6\n8 2 6 4\n9 2 4 3\n7 {top} {top}\n"
    expected = [
        "0 0 1 - -",
        "1 0 3 10 10:10:1,-,-",
        "1 1 6 2 10:10:2,2:2:1,-,-,-",
        "1 2 9 6 6:6:2,2:2:1,-,-,10:10:1,-,-",
        "2 0 3 2 2:2:1,-,-",
        "2 1 6 6 2:2:2,-,6:6:1,-,-",
        "2 2 9 - 2:2:2,-,6:6:1,-,-",
        "3 0 3 2 2:2:1,-,-",
        "3 1 6 4 2:2:2,-,4:4:1,-,-",
        "3 2 9 3 2:4:1,-,-",
        f"4 0 3 {top} {top}:{top}:1,-,-",
        f"4 1 7 0 {top}:{top}:2,0:0:1,-,-,-",
    ]
    for binary in replay.compile_probe(tmp_path):
        actual = subprocess.check_output([binary, "--tree"], input=inputs, text=True)
        assert actual.splitlines() == expected


@pytest.mark.skipif(not os.environ.get("LEAN_PATH"), reason="requires compiled Lean replay modules")
def test_both_rust_builds_match_lean(replay, tmp_path):
    replay.compare(tmp_path)
    assert sorted(path.name for path in tmp_path.iterdir()) == [
        "funded-comparison.log", "funded-indexed-lean.txt", "funded-input.txt",
        "funded-lean.txt", "funded-rust.txt",
        "funded-slots-lean.txt", "funded-slots-rust.txt", "funded-tree-lean.txt",
        "funded-tree-rust.txt", "funded.rs"]
    assert (tmp_path / "funded.rs").read_text(encoding="utf-8") == replay.render(True)
    assert (tmp_path / "funded-input.txt").read_text() == (
        replay.encode(replay.vectors()) + replay.encode_traces(replay.traces()))
    assert (tmp_path / "funded-rust.txt").read_bytes() == (tmp_path / "funded-lean.txt").read_bytes()
    assert (tmp_path / "funded-indexed-lean.txt").read_bytes() == (tmp_path / "funded-tree-rust.txt").read_bytes()
    assert "766 accepted, 1054 refused" in (tmp_path / "funded-comparison.log").read_text()


def test_tree_rejects_missing_steps_and_failed_mutation(replay):
    rows = "3 1 2\n"
    good = "0 0 3 1 1:1:1,-,-\n0 1 4 - 1:1:1,-,-\n"
    assert "1 assignments and 1 refusals" in replay.validate_tree(rows, good, good, good)
    for bad in ("", good * 2, good.splitlines()[0], good.replace("4 - 1", "4 - 0"),
                good.replace("3 1", "3 2")):
        with pytest.raises(ValueError):
            replay.validate_tree(rows, bad, bad, bad)
    with pytest.raises(ValueError):
        replay.validate_tree(rows, good, good, good.replace("1:1:1", "1:1:2"))


def test_detached_slots_verify_every_physical_cell(replay, tmp_path):
    linked, standalone = (subprocess.check_output([binary, "--slots"], text=True)
                          for binary in replay.compile_probe(tmp_path))
    assert len(linked.splitlines()) == 2048
    assert "506 reuses" in replay.validate_slots(linked, standalone, linked)
    first = list(map(int, linked.splitlines()[0].split()))
    assert first[8:-1] == [255] * 16 + [0] * 4 + [11, 0, 0, 0, 1]
    corrupted = linked.replace(" 255 ", " 254 ", 1)
    for bad in (corrupted, linked.replace(" 11 ", " 12 ", 1), linked + linked, "", linked[:-50]):
        with pytest.raises(ValueError):
            replay.validate_slots(bad, bad, bad)
    with pytest.raises(ValueError):
        replay.validate_slots(linked, standalone, linked[:-1])


def test_long_traces_preserve_committed_prefix_and_charge(replay):
    top = replay.U32_MAX
    rows = replay.traces()
    assert len(rows) == len(set(rows))
    assert len({row.bases for row in rows}) == 15
    assert min(len(row.bases) for row in rows) == 3
    assert max(len(row.bases) for row in rows) == 12
    assert replay.encode_traces([replay.Trace(9, (5, 7, 6))]) == "9 5 7 6\n"
    assert replay.expected_trace(replay.Trace(9, (5, 7, 6))) == "ok 9 5 7 6"
    assert replay.expected_trace(replay.Trace(0, (5, 7, 6))) == "stop 0 1"
    for limit in range(7, 11):
        assert replay.expected_trace(replay.Trace(limit, (top,) * 3)) == (
            f"stop 7 {limit + 1} {top} 0")
    assert replay.expected_trace(replay.Trace(11, (top,) * 3)) == f"ok 11 {top} 0 1"
    assert replay.expected_trace(replay.Trace(12, (0, 2, 1, 0))) == "ok 12 0 2 1 3"


def test_interval_validation_refuses_drift(replay):
    rows = [replay.Trace(8, (0, 2, 1))]
    good = "stop 6 9 0 2\n"
    assert "1 refused" in replay.validate_traces(rows, good, good, good)
    for bad in ("", good * 2, "stop 6 0 2", "stop 7 9 0 2", "stop 6 8 0 2",
                "stop 9 6 0 2", "stop 6 9 0 1", "ok 6 0 2"):
        for index in range(3):
            streams = [good] * 3
            streams[index] = bad
            with pytest.raises(ValueError):
                replay.validate_traces(rows, *streams)
        with pytest.raises(ValueError):
            replay.validate_traces(rows, bad, bad, bad)
    with pytest.raises(ValueError, match="empty"):
        replay.validate_traces([], "", "", "")
