"""Require each counted-loop mutation to target the intended Lean theorem."""

import runpy
from pathlib import Path

import pytest


@pytest.fixture
def checker(monkeypatch):
    scripts = Path(__file__).resolve().parents[1] / "formal"
    monkeypatch.syspath_prepend(str(scripts))
    return runpy.run_path(str(scripts / "kotodama_counted_mutations.py"))


def test_counted_mutations_are_distinct_and_located(checker):
    changes = checker["MUTATIONS"]
    original = checker["MODEL"].read_text(encoding="utf-8")
    variants = set()
    for _, theorem, old, new in changes:
        source = checker["flow"].mutate(original, old, new)
        assert checker["flow"].theorem_lines(source, theorem)
        variants.add(source)
    assert len(variants) == len(changes) == len({row[0] for row in changes}) == 10
    assert {row[1] for row in changes} == {
        "startsZero",
        "joined",
        "entryFacts",
        "traced",
        "followsReply",
        "delayed",
        "fold",
        "advances",
        "earlyExit",
    }


def test_counted_check_propagates_proof_failure(checker, monkeypatch):
    def failed(model, changes):
        assert model.name == "CountedBudget.lean"
        assert changes == checker["MUTATIONS"]
        raise RuntimeError("counted mutation survived")

    monkeypatch.setattr(checker["flow"], "check_model", failed)
    with pytest.raises(RuntimeError, match="counted mutation survived"):
        checker["check"]()
