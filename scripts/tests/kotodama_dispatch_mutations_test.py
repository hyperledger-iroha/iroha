"""Check the reserved-dispatch controls and reject unrelated Lean diagnostics."""

import json
import runpy
import subprocess
from pathlib import Path

import pytest


@pytest.fixture
def checker(monkeypatch):
    scripts = Path(__file__).resolve().parents[1] / "formal"
    monkeypatch.syspath_prepend(str(scripts))
    return runpy.run_path(str(scripts / "kotodama_dispatch_mutations.py"))


def test_dispatch_mutations_only_change_model_definitions(checker):
    source = checker["MODEL"].read_text(encoding="utf-8")
    flow = checker["flow"]
    variants = set()
    names = set()
    for name, theorem, old, new in checker["MUTATIONS"]:
        assert theorem == "checked"
        variant = flow.mutate(source, old, new)
        assert flow.theorem_lines(variant, theorem)
        assert variant.split("\ntheorem ", 1)[1] == source.split("\ntheorem ", 1)[1]
        names.add(name)
        variants.add(variant)
    assert len(variants) == len(names) == len(checker["MUTATIONS"]) == 26
    assert {"LoseSuccessBalance", "CreditTrap", "IgnoreCapture", "ReplaceShort"} <= names


def test_dispatch_checker_runs_all_mutations(checker, monkeypatch):
    script = checker["__file__"]
    calls = []
    monkeypatch.setattr(checker["flow"], "check_model", lambda *args: calls.append(args))
    monkeypatch.setattr("sys.argv", [script])
    runpy.run_path(script, run_name="__main__")
    assert calls == [(checker["MODEL"], checker["MUTATIONS"])]


@pytest.mark.parametrize(
    "fault",
    [
        "accepted",
        "crash",
        "stderr",
        "timeout",
        "wrong_file",
        "wrong_proof",
        "warning",
        "syntax",
        "type",
        "unsolved",
        "incomplete",
    ],
)
def test_dispatch_requires_a_false_proposition(checker, monkeypatch, fault):
    flow = checker["flow"]
    model = checker["MODEL"]
    original = model.read_text(encoding="utf-8")
    (change,) = [row for row in checker["MUTATIONS"] if row[0] == "WaiveZero"]

    def simulate(cmd, **kwargs):
        assert "-DwarningAsError=true" in cmd
        if "--json" not in cmd:
            assert kwargs["check"] and cmd[-1] == str(model)
            return subprocess.CompletedProcess(cmd, 0)
        path = Path(cmd[-1])
        assert path != model
        source = path.read_text(encoding="utf-8")
        assert source == flow.mutate(original, *change[2:])
        proof = "verdict" if fault == "wrong_proof" else change[1]
        line = flow.theorem_lines(source, proof).start
        prefix = "Tactic `decide` proved that the proposition"
        message = {
            "fileName": str(model if fault == "wrong_file" else path),
            "pos": {"line": line},
            "severity": "warning" if fault == "warning" else "error",
            "data": {
                "timeout": "deterministic timeout",
                "syntax": "unexpected token",
                "type": "Type mismatch",
                "unsolved": "unsolved goals",
                "incomplete": prefix,
            }.get(fault, prefix + " False is false"),
        }
        code = {"accepted": 0, "crash": 2}.get(fault, 1)
        stderr = "error" if fault == "stderr" else ""
        return subprocess.CompletedProcess(cmd, code, json.dumps(message), stderr)

    monkeypatch.setattr(subprocess, "run", simulate)
    with pytest.raises(RuntimeError, match=change[0]):
        flow.check_model(model, (change,))
    assert model.read_text(encoding="utf-8") == original
