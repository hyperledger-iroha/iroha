"""Tests for the source translation of verify_bound and the typed transcript."""

import importlib
from pathlib import Path
import sys

import pytest

ROOT = Path(__file__).resolve().parents[2]


@pytest.fixture
def schedule(monkeypatch):
    """Use the repository Rust tokenizer and the checked Lean interpreter."""
    monkeypatch.syspath_prepend(str(ROOT / "scripts/formal"))
    return importlib.import_module("fastpq_schedule_refinement")


def test_program(schedule, monkeypatch, capsys):
    """Run both commands against the actual Rust owners."""
    monkeypatch.setattr(sys, "argv", ["fastpq_schedule_refinement.py", "--check"])
    schedule.main()
    assert "Matched verify_bound" in capsys.readouterr().out
    monkeypatch.setattr(sys, "argv", ["fastpq_schedule_refinement.py", "--print"])
    schedule.main()
    lean = schedule.LEAN.read_text(encoding="utf-8")
    assert capsys.readouterr().out == lean.split(schedule.BEGIN)[1].split(schedule.END)[0]


@pytest.mark.parametrize(("path", "before", "after", "expected"), [
    ("deep_engine.rs", "Oracle::Row, proof.row_root", "Oracle::QuotientAndMask, proof.row_root",
     "[(0,.quotient)"),
    ("deep_geometry.rs", "CONSTRAINTS: usize = 923", "CONSTRAINTS: usize = 922",
     "(922,.quotient)"),
    ("deep_binding.rs", "1,\n            5,\n            0,", "1,\n            6,\n            0,",
     "leaf ctx 6"),
])
def test_specialized_program(schedule, path, before, after, expected):
    """Changing a captured Rust operand must change the generated definition."""
    files = schedule.sources()
    assert before in files[path]
    files[path] = files[path].replace(before, after)
    assert expected in schedule.translate(files)
    with pytest.raises(ValueError, match="differs"):
        schedule.check(files, schedule.LEAN.read_text(encoding="utf-8"))


@pytest.mark.parametrize(("path", "before", "after"), [
    ("deep_engine.rs", "proof.fri_roots[5].as_fastpq()", "proof.fri_roots[4].as_fastpq()"),
    ("deep_engine.rs", "F::ZERO; 5", "F::ZERO; 4"),
    ("deep_engine.rs", "decoded.plans_for(&queries)?", "decoded.plans_for(&[])?"),
    ("deep_engine.rs", "proof.ood.current, &proof.ood.next", "proof.ood.next, &proof.ood.current"),
    ("deep_engine.rs", "values.len() == expected", "values.len() >= expected"),
    ("deep_engine.rs", "authenticate(binding, proof, plans)?", "(0, 0)"),
    ("deep_binding.rs", "4..=8 =>", "4..=7 =>"),
    ("deep_binding.rs", "round: Round(3)", "round: Round(4)"),
    ("deep_binding.rs", "raw.as_bytes(), root", "&[], root"),
    ("deep_binding.rs", "Phase::Ready(Round(1))", "Phase::Ready(Round(2))"),
    ("deep_binding.rs", "BodyFields::One(&predecessor)", "BodyFields::One(&[])"),
])
def test_changed_schedule_refused(schedule, path, before, after):
    """The recognized subset must reject unreviewed branches and wrong phases."""
    files = schedule.sources()
    assert before in files[path]
    files[path] = files[path].replace(before, after)
    with pytest.raises(ValueError):
        schedule.translate(files)


def test_lean_drift(schedule):
    """Rewriting the verified checkpoint order invalidates the check."""
    lean = schedule.LEAN.read_text(encoding="utf-8")
    with pytest.raises(ValueError, match="differs"):
        schedule.check(schedule.sources(), lean.replace("o.authenticate &&", ""))
    with pytest.raises(ValueError, match="duplicated"):
        schedule.check(schedule.sources(), lean + schedule.BEGIN)
