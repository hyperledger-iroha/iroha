"""Check the q77 compiler capture, phase grouping and replay controls."""

import importlib
from pathlib import Path
import sys

import pytest


@pytest.fixture
def replay(monkeypatch):
    monkeypatch.syspath_prepend(str(Path(__file__).resolve().parents[2] / "scripts/formal"))
    return importlib.import_module("fastpq_concrete_air_replay")


def test_both_compiler_passes_use_the_production_equations(replay):
    source = replay.harness()
    compile_fn = replay.items(replay.HASH, "fn compile()")
    assert compile_fn in source
    assert source.count("hash::local_residues(") == 2
    assert source.count("hash::transition_residues(") == 2
    assert "assert_eq!(ledger, CompiledLedger::capture(&mut sheet))" in source
    assert replay.items(replay.HASH, "fn evaluate_masks_with_scratch<") in source


@pytest.mark.parametrize("text", ["", "token token"])
def test_instrument_once(replay, text):
    with pytest.raises(ValueError, match="one occurrence"):
        replay.once(text, "token", "changed")


def test_phase_groups(replay):
    """Check ordered IDs, disjoint runs, mask reuse and the transition boundary."""
    rows = [[0] * 680 for _ in range(512)]
    for i in (0, 1, 3, 511):
        rows[i][0] = 6
        rows[i][597] = 1
    rows[2][0] = 2
    masks, terms = replay.schedule(rows)
    assert masks == [[1, 2, 3], [3, 0, 2, 3, 4, 511, 512]]
    assert terms[0] == [2, 1, 0, 5, 1]
    assert terms[596] == [0]
    assert terms[597] == [1, 0, 1]
    assert terms[679] == [0]


@pytest.mark.parametrize("rows", [[], [[0] * 680] * 511, [[0] * 679] * 512])
def test_reject_incomplete_phase_table(replay, rows):
    with pytest.raises(ValueError, match="phase table dimensions"):
        replay.schedule(rows)


def test_capture_and_replay(replay, tmp_path, monkeypatch):
    """One fresh Rust compilation supplies the controls for each mismatch."""
    work = tmp_path / "compiled"
    run = replay.subprocess.run
    calls = []

    def capture(args, **kwargs):
        if args[0] == "lake":
            assert kwargs["check"] and kwargs["cwd"] == replay.ROOT / "formal/lean"
            calls.append(args)
            return None
        return run(args, **kwargs)

    monkeypatch.setattr(replay.subprocess, "run", capture)
    monkeypatch.setattr(sys, "argv", ["replay", "--work", str(work)])
    replay.main()
    assert calls[0][-1] == "Fastpq.Security.ConcreteAir"
    assert calls[1][-2:] == ["tools/FastpqConcreteAirReplay.lean", str(work / "graph.txt")]
    lines = (work / "graph.txt").read_text().splitlines()
    count, masks, _, _ = map(int, lines[0].split())
    first_phase = 1 + count
    first_mask = first_phase + 512
    first_slot = first_mask + masks
    for line, col, reason in (
        (0, 3, "compiler dimensions"),
        (first_phase, 0, "mask pool|compiled term"),
        (first_mask, 1, "mask pool"),
        (first_slot, 1, "compiled term"),
        (first_slot, 2, "compiled term"),
        (first_slot + 597, 1, "compiled term"),
    ):
        altered = lines.copy()
        fields = altered[line].split()
        fields[col] = str(int(fields[col]) + 1)
        altered[line] = " ".join(fields)
        mutated = tmp_path / "mutated.txt"
        mutated.write_text("\n".join(altered))
        with pytest.raises(ValueError, match=reason):
            replay.check(mutated)
