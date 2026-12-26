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


def test_terminal_projection(walk, monkeypatch, capsys):
    """The same profile generates the proof's domain folds and degree check."""
    monkeypatch.setattr(sys, "argv", ["fastpq_walk_refinement.py", "--print-terminal"])
    walk.main()
    generated = capsys.readouterr().out
    proof = walk.TERMINAL.read_text(encoding="utf-8")
    assert generated == proof.split(walk.BEGIN_TERMINAL)[1].split(walk.END_TERMINAL)[0]
    assert "[16,16,8,8,4].foldl" in generated
    assert "let bound := 2" in generated


@pytest.mark.parametrize(("original", "changed", "fragment"), [
    ("0x35c4_528b_4aa6_2eb8", "0x35c4_528b_4aa6_2eb7", "0x35c4528b4aa62eb7"),
    ("512, 64, 8, 2]", "512, 64, 8, 1]", "let bound := 1"),
])
def test_degree_specialization(walk, original, changed, fragment):
    """Changes to the degree or root must move the projected implementation."""
    files = walk.sources()
    assert original in files[walk.GEOMETRY]
    files[walk.GEOMETRY] = files[walk.GEOMETRY].replace(original, changed)
    _, terminal = walk.projections(files)
    assert fragment in terminal
    with pytest.raises(ValueError, match="degree scan differs"):
        walk.check(files, walk.LEAN.read_text(encoding="utf-8"))


@pytest.mark.parametrize(("path", "before", "after"), [
    ("deep_geometry.rs", "from_lde_parameters(LDE_ROOT, 23", "from_lde_parameters(LDE_ROOT, 22"),
    ("deep_geometry.rs", "LDE_ROWS: usize = 8_388_608;", "LDE_ROWS: usize = 4_194_304;"),
    ("deep_geometry.rs", "0x35c4_528b_4aa6_2eb8", "0x135c4_528b_4aa6_2eb8"),
    ("../backend.rs", "lde_log_size - domain_log", "lde_log_size + domain_log"),
    ("../backend.rs", "field_pow(self.generator, exponent)", "field_pow(self.offset, exponent)"),
    ("../backend.rs", "degree_bound..values.len()", "degree_bound + 1..values.len()"),
    ("../backend.rs", "let mut twiddle = FIELD_ONE;", "let mut twiddle = 0;"),
    ("../backend.rs", "value.mul_base(twiddle)", "value.mul_base(inverse_len)"),
    ("../backend.rs", "twiddle, inverse_frequency", "twiddle, inverse_generator"),
    ("../backend.rs", "coefficient.mul_base(inverse_len)", "coefficient.mul_base(inverse_generator)"),
    ("../backend.rs", "mul_mod(inverse_frequency, inverse_generator)",
     "mul_mod(inverse_frequency, self.generator)"),
])
def test_terminal_rust_changes_refused(walk, path, before, after):
    """Check every stage from the initial generator through the two loops."""
    files = walk.sources()
    assert before in files[path]
    files[path] = files[path].replace(before, after)
    with pytest.raises(ValueError):
        walk.translate(files)


def test_terminal_region_unique(walk):
    """The degree projection cannot be skipped by dropping its delimiter."""
    lean = walk.LEAN.read_text(encoding="utf-8")
    terminal = walk.TERMINAL.read_text(encoding="utf-8").replace(walk.END_TERMINAL, "")
    with pytest.raises(ValueError, match="missing or duplicated terminal"):
        walk.check(walk.sources(), lean, terminal)
