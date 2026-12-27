"""Check each binding between the q77 arithmetic owners and the typed trace."""

import importlib
from pathlib import Path
import sys

import pytest

ROOT = Path(__file__).resolve().parents[2]


@pytest.fixture
def composition(monkeypatch):
    """Load the source projection and its common rustc matcher."""
    monkeypatch.syspath_prepend(str(ROOT / "scripts/formal"))
    return importlib.import_module("fastpq_composition_refinement")


def test_projection(composition, monkeypatch, capsys):
    """Check and print both the pure evaluator and its masked call site."""
    monkeypatch.setattr(sys, "argv", ["fastpq_composition_refinement.py", "--check"])
    composition.main()
    assert "Matched the q77" in capsys.readouterr().out
    monkeypatch.setattr(sys, "argv", ["fastpq_composition_refinement.py", "--print"])
    composition.main()
    program = capsys.readouterr().out
    assert "def optimizedValue" in program
    assert "theorem native_evaluation_eq_reference" in program
    assert "atPoint * a.lam + pair.mask" in program


def test_width(composition):
    """Two trace components per retained column precede the quotient."""
    files = composition.sources()
    files[composition.PUBLIC] = files[composition.PUBLIC].replace(
        "PUBLIC_COLUMN_COUNT: usize = 41;", "PUBLIC_COLUMN_COUNT: usize = 42;")
    program = "\n".join(composition.translate(files))
    assert "Fin 300 → F" in program
    assert "l^600*(1+l*x)" in program
    with pytest.raises(ValueError, match="projection differs"):
        composition.check(files, composition.LEAN.read_text(), composition.TRACE.read_text())


@pytest.mark.parametrize(("path", "before", "after"), [
    ("deep_composition.rs", "second.sub(first)", "first.sub(second)"),
    ("deep_composition.rs", "slope.mul(self.points[0])", "slope.mul(self.points[1])"),
    ("deep_composition.rs", "lambda.mul(lambda)", "lambda"),
    ("deep_composition.rs", "let mut weight = F::ONE", "let mut weight = lambda"),
    ("deep_composition.rs", "weight.mul(lambda_squared)", "weight.mul(lambda)"),
    ("deep_composition.rs", "weight.mul(second)", "weight.mul(first)"),
    ("deep_composition.rs", "lane[column] = word", "lane[column + 1] = word"),
    ("deep_composition.rs", "quotient_weight: weight", "quotient_weight: lambda_squared"),
    ("deep_composition.rs", "self.quotient_ood[1]", "self.quotient_ood[0]"),
    ("deep_composition.rs", "dot_base(trace, lane)", "dot_base(lane, trace)"),
    ("deep_composition.rs", "mul_base(point, point)", "point"),
    ("deep_composition.rs", "row.sub(interpolated)", "interpolated.sub(row)"),
    ("deep_composition.rs", "x.sub(self.points[1])", "x.sub(self.points[0])"),
    ("deep_composition.rs", "self.lambda_squared.mul(quotient[1])", "self.lambda_squared.mul(quotient[0])"),
    ("deep_composition.rs", "quotient_value.sub(self.quotient_ood)", "self.quotient_ood.sub(quotient_value)"),
    ("deep_composition.rs", "quotient_numerator.mul(second_factor)", "quotient_numerator"),
    ("deep_composition.rs", ".mul(inverse))", ".add(inverse))"),
    ("deep_composition.rs", "pub(super) fn for_challenge(", "#[cfg(test)] pub(super) fn for_challenge("),
    ("deep_engine.rs", "&[pair.low, pair.high]", "&[pair.high, pair.low]"),
    ("deep_engine.rs", ".mul(lambda)\n            .add(pair.composition_mask)",
     ".add(pair.composition_mask).mul(lambda)"),
    ("deep_engine.rs", ".add(pair.composition_mask)", ""),
    ("deep_geometry.rs", "new(points, current, next, quotient)", "new(points, next, current, quotient)"),
    ("../field.rs", "wraps << 32", "wraps << 31"),
])
def test_rust_owner(composition, path, before, after):
    """Reject semantic changes to the source expression or call order."""
    files = composition.sources()
    assert before in files[path]
    files[path] = files[path].replace(before, after)
    with pytest.raises(ValueError):
        composition.translate(files)


@pytest.mark.parametrize(("before", "after"), [
    ("(second - first)", "(first - second)"),
    ("b.weight*(lambda*lambda)", "b.weight*lambda"),
    ("(1+lambda*(x*x))", "(1+lambda*x)"),
    ("l^602", "l^601"),
    ("(l*l)*queryQuot.2", "(l*l)*queryQuot.1"),
    ("lane p Coefficients.c3", "lane p Coefficients.c1"),
    ("pair.low,pair.high", "pair.high,pair.low"),
    ("atPoint * a.lam + pair.mask", "(atPoint + pair.mask) * a.lam"),
])
def test_lean_owner(composition, before, after):
    """Reject edits to either the Lean projection or its typed caller."""
    lean, trace = composition.LEAN.read_text(), composition.TRACE.read_text()
    assert before in lean or before in trace
    with pytest.raises(ValueError, match="projection differs"):
        composition.check(composition.sources(), lean.replace(before, after), trace.replace(before, after))
