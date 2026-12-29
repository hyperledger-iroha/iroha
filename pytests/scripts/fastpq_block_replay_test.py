"""Conformance tests for FASTPQ's committed and candidate transaction heights."""

from importlib import import_module
from pathlib import Path
import shutil

import pytest

ROOT = Path(__file__).resolve().parents[2]


@pytest.fixture
def replay(monkeypatch):
    monkeypatch.syspath_prepend(str(ROOT / "scripts/formal"))
    return import_module("fastpq_block_replay")


def test_extracts_both_original_declarations(replay):
    harness = replay.source()
    for anchor in (
        "crates/iroha_core/src/state/storage_transactions.rs::fn membership_at_cut<Q>(",
        "crates/iroha_core/src/block.rs::fn committed_transaction_heights<'b>(",
    ):
        path, line, body = replay.rust_item(anchor)
        original = (ROOT / path).read_text().splitlines(keepends=True)
        assert "".join(original[line - 1:]).startswith(body)
        assert body.rstrip().endswith("}")
        assert harness.count(body) == 1


def test_projection_order_and_edge_heights(replay):
    rows = list(replay.expected_rows())
    assert len(rows) == replay.COUNT == 4096
    assert len({tuple(line.split()[:6]) for line in rows}) == 4096
    assert rows[0] == "0 0 0 0 0 0 0 0 0 0 0 0"
    # Reveal, external, commitment. The reveal's inner height is absent.
    # Its carrier is in the tip, and its history row at height 4 is hidden.
    assert "4 0 2 1 0 2 0 2 4 2 1" in rows
    assert "4 1 2 1 0 2 0 2 0 2 1" in rows
    max64 = 2**64 - 1
    assert rows[-1] == f"{max64} 1 7 3 3 3 {max64-1} {max64-1} {max64-1}"


def test_compiled_rust_matches_lean(replay, tmp_path):
    if not shutil.which("rustc") or not shutil.which("lake"):
        pytest.skip("requires rustc and lake")
    rust = replay.rust_rows(tmp_path)
    lean = replay.lean_rows()
    replay.compare(rust, lean)
    # Move one reveal carrier height onto its signed identity slot.
    changed = lean.copy()
    line = changed.index("4 0 2 1 0 2 0 2 4 2 1")
    changed[line] = "4 0 2 1 0 2 4 2 0 2 1"
    with pytest.raises(ValueError, match=f"mismatch on row {line + 1}"):
        replay.compare(rust, changed)


def test_rejects_missing_or_jointly_wrong_rows(replay):
    rows = list(replay.expected_rows())
    with pytest.raises(ValueError, match="Rust produced 4095"):
        replay.compare(rows[1:], rows)
    with pytest.raises(ValueError, match="Lean produced 4097"):
        replay.compare(rows, [*rows, rows[-1]])
    rows[0] = rows[1]
    with pytest.raises(ValueError, match="mismatch on row 1"):
        replay.compare(rows, rows)
