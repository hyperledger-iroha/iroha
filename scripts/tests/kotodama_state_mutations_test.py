"""Keep every state-read model covered by theorem-local mutation checks."""

import runpy
from pathlib import Path

import pytest


@pytest.fixture
def checker(monkeypatch):
    scripts = Path(__file__).resolve().parents[1] / "formal"
    monkeypatch.syspath_prepend(str(scripts))
    return runpy.run_path(str(scripts / "kotodama_state_mutations.py"))


def test_state_mutations_have_unique_targets(checker):
    flow = checker["flow"]
    expected = {"Budget.lean": 22, "AccessLog.lean": 8, "StateRead.lean": 10}
    labels = set()
    for model, changes in checker["MODELS"]:
        original = model.read_text(encoding="utf-8")
        variants = set()
        for name, theorem, old, new in changes:
            assert name not in labels
            labels.add(name)
            source = flow.mutate(original, old, new)
            assert flow.theorem_lines(source, theorem)
            variants.add(source)
        assert len(variants) == len(changes) == expected.pop(model.name)
    assert not expected


def test_state_checker_runs_every_model(checker, monkeypatch):
    script = checker["__file__"]
    calls = []
    monkeypatch.setattr(checker["flow"], "check_model", lambda path, rows: calls.append((path, rows)))
    monkeypatch.setattr("sys.argv", [script])
    runpy.run_path(script, run_name="__main__")
    assert tuple(calls) == checker["MODELS"]
