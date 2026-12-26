"""Mutation controls for the Rust proof arrays and their Lean projections."""

import importlib
from pathlib import Path
import sys

import pytest

ROOT = Path(__file__).resolve().parents[2]


@pytest.fixture
def arrays(monkeypatch):
    """Load the Rust owner checks with the shared token reader."""
    monkeypatch.syspath_prepend(str(ROOT / "scripts/formal"))
    return importlib.import_module("fastpq_arrays_refinement")


def test_current(arrays, monkeypatch, capsys):
    """Check the two commands against the actual checkout."""
    monkeypatch.setattr(sys, "argv", ["fastpq_arrays_refinement.py", "--check"])
    arrays.main()
    assert "Matched q77 proof fields" in capsys.readouterr().out
    monkeypatch.setattr(sys, "argv", ["fastpq_arrays_refinement.py", "--print"])
    arrays.main()
    text = capsys.readouterr().out
    assert "def preflight" in text
    assert "d.quotients.map QuotientMaskOpening.index = positions d" in text
    assert "d.pairSiblings regs.pair" in text


@pytest.mark.parametrize(("path", "before", "after", "term"), [
    ("QUERY", "QUERY_COUNT: usize = 77;", "QUERY_COUNT: usize = 76;", "(positions d).length = 76"),
    ("PUBLIC", "PUBLIC_COLUMN_COUNT: usize = 41;", "PUBLIC_COLUMN_COUNT: usize = 42;", "Fin 300 → Base"),
])
def test_geometry(arrays, path, before, after, term):
    """Changing an owner dimension must also change the specialized Lean type or test."""
    files = arrays.sources()
    key = getattr(arrays, path)
    files[key] = files[key].replace(before, after)
    assert term in arrays.translate(files)
    with pytest.raises(ValueError, match="projection differs"):
        arrays.check(files, arrays.LEAN.read_text(), arrays.TRACE.read_text())


@pytest.mark.parametrize(("path", "before", "after"), [
    ("deep_proof.rs", "row_root: Digest,", "row_root: Vec<Digest>,"),
    ("deep_proof.rs", "low: Fp4,\n    pub(super) high: Fp4,", "high: Fp4,\n    pub(super) low: Fp4,"),
    ("deep_proof.rs", "pub(super) index: u32,", "pub(super) index: u64,"),
    ("deep_proof.rs", "plans: OpeningPlans,", "plans: Vec<OpeningPlans>,"),
    ("deep_proof.rs", "round_indices: [Vec<usize>; 5]", "round_indices: [Vec<usize>; 4]"),
    ("deep_proof.rs", "pub(super) fn proof(&self)", "#[cfg(test)] pub(super) fn proof(&self)"),
    ("deep_proof.rs", "proof.rows.len() != QUERY_COUNT", "proof.rows.len() > QUERY_COUNT"),
    ("deep_proof.rs", "proof.rows.iter().map(|row| row.index as usize)",
     "proof.quotients.iter().map(|row| row.index as usize)"),
    ("deep_proof.rs", "preflight(&proof, &positions)", "preflight(&proof, &positions[1..])"),
    ("deep_proof.rs", "values.len() != length", "values.len() < length"),
    ("deep_proof.rs", "value.validate(context, &[index])?", "value.validate(context, &[index]).ok()"),
    ("deep_proof.rs", "proof_round.siblings.len() !=", "proof_round.siblings.len() >"),
    ("deep_proof.rs", "ARITIES[round] - 1", "ARITIES[round]"),
    ("deep_proof/row_values.rs", "self.0.iter().enumerate()", "self.0.iter().skip(1).enumerate()"),
    ("deep_proof/fri_values.rs", "Four([Fp4; 3])", "Four([Fp4; 4])"),
    ("polynomial_field.rs", "self >= GOLDILOCKS_MODULUS", "self > GOLDILOCKS_MODULUS"),
    ("polynomial_field.rs", "value >= GOLDILOCKS_MODULUS", "value > GOLDILOCKS_MODULUS"),
    ("merkle_multiproof.rs", "index: index ^ 1,", "index: index ^ 2,"),
    ("deep_engine.rs", "&proof.quotient_siblings", "&proof.row_siblings"),
    ("deep_engine.rs", "proof.rounds[round].siblings", "proof.rounds[0].siblings"),
    ("deep_engine.rs", "proof.quotients[ordinal]", "proof.quotients[0]"),
])
def test_rust(arrays, path, before, after):
    """Reject changed fields, ignored errors, wrong sibling vectors and unchecked positions."""
    files = arrays.sources()
    assert before in files[path]
    files[path] = files[path].replace(before, after)
    with pytest.raises(ValueError):
        arrays.translate(files)


@pytest.mark.parametrize(("before", "after"), [
    ("Fin 301 → Base", "Fin 300 → Base"),
    ("j.index ^^^ 1", "j.index ^^^ 2"),
    ("layout h (l+1)", "layout h l"),
    ("i+1 => groups d i", "i+1 => groups d 0"),
    ("row.values.length + 1", "row.values.length + 2"),
    ("d.rounds.length = 5", "d.rounds.length = 4"),
    ("(positions d).Pairwise (· < ·)", "(positions d).Pairwise (· ≤ ·)"),
    (".zip siblings", ".zip siblings.reverse"),
    ("⟨x.low,x.high,x.mask⟩", "⟨x.high,x.low,x.mask⟩"),
    ("d.pairSiblings regs.pair", "d.rowSiblings regs.pair"),
    ("d.friRoots[5]?", "d.friRoots[4]?"),
    ("(round d i).siblings (regs.fri i)", "(round d 0).siblings (regs.fri i)"),
    ("qs = x.queries", "qs.length = x.queries.length"),
    ("p.pair,fun i", "p.row,fun i"),
    ("branch p s₄ a.β4", "branch p s₄ a.β3"),
])
def test_lean(arrays, before, after):
    """The compiled proof model and its callers must use exactly the projected arrays."""
    lean, trace = arrays.LEAN.read_text(), arrays.TRACE.read_text()
    assert before in lean or before in trace
    with pytest.raises(ValueError, match="projection differs"):
        arrays.check(arrays.sources(), lean.replace(before, after), trace.replace(before, after))
