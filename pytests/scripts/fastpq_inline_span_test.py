"""Check the source extractor and the standalone Norito span replay."""

import importlib
from pathlib import Path
import shutil

import pytest


@pytest.fixture
def replay(monkeypatch):
    monkeypatch.syspath_prepend(str(Path(__file__).resolve().parents[2] / "scripts/formal"))
    return importlib.import_module("fastpq_inline_span")


def test_extractor_requires_unique_item(replay):
    snippet = "    fn plan() {\n        if true {\n        }\n    }\n"
    assert replay.item(snippet, "fn plan(") == snippet.rstrip()
    for source in ("", snippet * 2):
        with pytest.raises(ValueError, match="definitions"):
            replay.item(source, "fn plan(")


def test_extracts_live_parser_and_reservation(replay):
    source = replay.rust_source()
    core = replay.source_at(replay.CORE, False)
    for key in ("fn read_sequence_source(", "fn read_prefix(", "fn visit_sequence_plan<",
                "fn decode_sequence_values<", "pub(crate) fn reserve_decode_sequence_storage<",
                "fn charge_atomic_budget(", "fn reserve_allocation_in(",
                "pub(crate) fn enforce_decode_sequence_length("):
        assert replay.item(core, key) in source
    assert "reserve_capacity(count, bytes, Self::try_reserve)" in source
    assert "out.capacity()*stride" in source


@pytest.mark.skipif(not shutil.which("rustc"), reason="requires rustc")
def test_ordered_sequence_replay(replay):
    rows = replay.replay()
    assert len(rows) == 285
    # Compact singleton, including the one-byte sequence metadata debit.
    assert ("Ok(41) 81 [('p', 8), ('c', 1), ('c', 16), ('s', 64), ('p', 1), ('c', 32), "
            "('u', 41), ('c', 32), ('v', 128), ('r', 32)]") in rows
    plan = "[('p', 8), ('c', 1), ('c', 16)]"
    assert f"Err(TotalAllocationExceeded {{ attempted: 17, limit: 16 }}) 1 {plan}" in rows
    assert f"Err(AllocationFailed {{ bytes: 16 }}) 17 {plan}" in rows
    assert "Err(LengthMismatch) 17 [('p', 8), ('c', 1), ('c', 16), ('s', 64)]" in rows
    assert any(line.startswith("Err(Child) 80 ") for line in rows)
