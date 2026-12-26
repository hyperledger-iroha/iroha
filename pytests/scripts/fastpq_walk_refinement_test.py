"""Source extraction tests for folded q77 groups and complete terminal comparison."""

import importlib
from pathlib import Path
import sys

import pytest

ROOT = Path(__file__).resolve().parents[2]


@pytest.fixture
def walk(monkeypatch):
    """Use the checkout's routing and compressed-group owners."""
    monkeypatch.syspath_prepend(str(ROOT / "scripts/formal"))
    return importlib.import_module("fastpq_walk_refinement")


def test_checked_program(walk, monkeypatch, capsys):
    """Exercise the executable check and printed projection."""
    monkeypatch.setattr(sys, "argv", ["fastpq_walk_refinement.py", "--check"])
    walk.main()
    assert "Matched walk_chains" in capsys.readouterr().out
    monkeypatch.setattr(sys, "argv", ["fastpq_walk_refinement.py", "--print"])
    walk.main()
    generated = capsys.readouterr().out
    lean = walk.LEAN.read_text(encoding="utf-8")
    assert generated == lean.split(walk.BEGIN)[1].split(walk.END)[0]
    assert "[(524288,16),(32768,16),(4096,8),(512,8),(128,4)]" in generated


def test_geometry_specialization(walk):
    """A coherent change to the final geometry must still change Lean."""
    files = walk.sources()
    files[walk.GEOMETRY] = (files[walk.GEOMETRY]
                            .replace("[16, 16, 8, 8, 4]", "[16, 16, 8, 8, 8]")
                            .replace("4_096, 512, 128]", "4_096, 512, 64]"))
    program = walk.translate(files)
    assert "(64,8)]" in program and "terminal.length = 64" in program
    with pytest.raises(ValueError, match="walk differs"):
        walk.check(files, walk.LEAN.read_text(encoding="utf-8"))


@pytest.mark.parametrize(("path", "before", "after"), [
    ("deep_engine.rs", "for &(index, value) in &known", "for &(index, value) in &known[..1]"),
    ("deep_engine.rs", "full[index / next_len]", "full[index % next_len]"),
    ("deep_engine.rs", "proof.terminal[index] != value", "proof.terminal[index] == value"),
    ("deep_engine.rs", "FRI_DEGREES[5]", "FRI_DEGREES[4]"),
    ("deep_proof.rs", "index / next)", "index % next)"),
    ("deep_proof.rs", "queries.iter().copied()", "queries.iter().rev().copied()"),
    ("deep_proof/fri_values.rs", "i - 1", "i + 1"),
    ("deep_geometry.rs", "4_096, 512, 128]", "4_096, 512, 64]"),
])
def test_walk_changes_refused(walk, path, before, after):
    """Refuse alternate comparison, expansion, traversal and dimension rules."""
    files = walk.sources()
    assert before in files[path]
    files[path] = files[path].replace(before, after)
    with pytest.raises(ValueError):
        walk.translate(files)
