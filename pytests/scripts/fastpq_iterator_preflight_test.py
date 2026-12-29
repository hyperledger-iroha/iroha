"""Regression checks for the compact bundle preflight differential replay."""

import importlib
from pathlib import Path

import pytest


@pytest.fixture(scope="module")
def replay():
    with pytest.MonkeyPatch.context() as patch:
        patch.syspath_prepend(str(Path(__file__).resolve().parents[2] / "scripts/formal"))
        yield importlib.import_module("fastpq_iterator_preflight")


@pytest.mark.parametrize("n,expected", [(1, 71), (2, 265), (5, 33364), (128, 17735)])
def test_wire_sizes_match_norito_fixtures(replay, n, expected):
    lengths = tuple(range(1, 129)) if n == 128 else (1, 119, 120, 16375, 16376)[:n]
    case = replay.Case("fixture", count=n, markers=(1,) * (n - 1), lengths=lengths)
    assert replay.wire_size(case) == expected


def test_extracts_unmodified_gates(replay):
    source = replay.rust_source(())
    for name in ("check_limit", "shape", "preflight_count_for", "preflight_wire_parts_for"):
        item = replay.rust_item(f"{replay.BUNDLE}::fn {name}(")[2]
        assert source.count(item) == 1
    assert "max_deltas: verifier.max_transitions / 2," in source
    assert "super::deep_geometry::QUERY_COUNT" in source


@pytest.mark.parametrize("path,fragment", [
    ("compact_bundle.rs", "max_bundle_wire_bytes"),
    ("execution_effect.rs", "max_bundle_wire_bytes"),
    ("proof.rs", "max_transitions: DEFAULT_MAX_VERIFY_TRANSITIONS"),
])
def test_rejects_changed_caller_checks(replay, monkeypatch, path, fragment):
    original = replay.rust_item

    def changed(anchor):
        filename, line, source = original(anchor)
        if filename.endswith(path):
            source = source.replace(fragment, "different")
        return filename, line, source

    monkeypatch.setattr(replay, "rust_item", changed)
    with pytest.raises(ValueError, match="review"):
        replay.rust_source(())


def test_compiled_preflight(replay, tmp_path):
    cases = replay.CASES
    assert len({c.name for c in cases}) == len(cases)
    assert {c.stage for c in cases} == {"ok", "wire", "count", "parts"}
    results = replay.rust_results(tmp_path, cases)
    assert results == [f"{c.name} {c.stage}" for c in cases]
    runner = replay.lean_source(cases, results)
    assert runner.count('  sample "') == len(cases)
    assert "#eval do" in runner and "def main" not in runner
    assert "Relation.effect" in runner and "Relation.transfer" in runner
    assert "preflight r limits l count bs" in runner
    assert "body.put (version,roots,frames)" in runner


@pytest.mark.parametrize("rows", [[], ["case ok", "extra ok"], ["case count"], ["other ok"]])
def test_rejects_mismatched_rust_rows(replay, rows):
    with pytest.raises(ValueError, match="expected"):
        replay.lean_source((replay.Case("case"),), rows)


def test_requires_lean_path(replay, monkeypatch):
    monkeypatch.delenv("LEAN_PATH", raising=False)
    with pytest.raises(SystemExit, match="LEAN_PATH"):
        replay.main()
