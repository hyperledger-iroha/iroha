"""Conformance and negative controls for the compiled mask sampler replay."""

import importlib
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[2]


@pytest.fixture
def replay(monkeypatch):
    """Import the replay and shared Rust item reader."""
    monkeypatch.syspath_prepend(str(ROOT / "scripts/formal"))
    return importlib.import_module("fastpq_sampling_replay")


def test_native_sampler(replay, capsys):
    """Run the real helper and the checked Lean reader on the entire suite."""
    replay.main()
    results = capsys.readouterr().out
    assert "Matched 25 compiled sample_base cases" in results
    assert "Matched all 573362 mask coordinates" in results


def test_extracted_source(replay):
    """The harness contains production tokens and no reimplementation."""
    source = replay.harness()
    assert source.count("fn sample_base(") == 1
    helper = source[source.index("fn sample_base("):].rstrip()
    assert helper in replay.REPLAY.read_text(encoding="utf-8")
    assert "const GOLDILOCKS_MODULUS: u64 = 0xffff_ffff_0000_0001;" in source
    assert "fn sample(plan: MaskedReplayPlan" in source
    assert "fn new(coefficients: [u64; 4])" in source


def test_full_stream_edges(replay):
    """Each buffer begins and ends with a success on the last allowed trial."""
    raw, expected = replay.full_input()
    inputs = iter(map(int, raw.split()))
    p = 2**64 - 2**32 + 1
    for i in range(573362):
        if i in {0, 48761, 48762, 49073, 49074, 573361}:
            assert all(next(inputs) >= p for _ in range(4))
        assert next(inputs) == i
    assert list(inputs) == [2**64 - 1, 17]
    counts, suffix, coordinates = expected.splitlines()
    assert counts == "48762 78 131072 573386"
    assert suffix == "18446744073709551615 17"
    assert coordinates == " ".join(map(str, range(573362)))


def test_cursor_cases(replay):
    """An extra word after exhaustion is visible only with a sixth attempt."""
    rows = {name: (limit, words) for name, limit, words in replay.cases()}
    assert len(rows) == 25
    for i in range(5):
        assert rows[f"failure-after-{i}"][1] == rows[f"zero-after-{i}"][1][:i]
    assert rows["forbidden-sixth"] == (5, rows["all-rejected"][1] + [1, 2])
    assert rows["six-attempts"] == (6, rows["forbidden-sixth"][1])


@pytest.mark.parametrize("changed", [
    "case 8 3 1 2", "case 7 4 1 2", "case 7 3 2", "case failed 3 1 2", "wrong 7 3 1 2", "",
])
def test_reject_stale_cursor(replay, changed):
    """Reject changed values, call counts, remaining words, labels or missing rows."""
    with pytest.raises(ValueError, match="case|incomplete"):
        replay.compare(["case"], "case 7 3 1 2", changed)
