"""Check that Lean gas mutation evidence identifies the intended theorem."""

import json
import runpy
import subprocess
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[2]
CHECK = runpy.run_path(str(ROOT / "scripts/formal/kotodama_flow_mutations.py"))
MODEL = ROOT / "formal/lean/Kotodama/FlowBudget.lean"


def test_every_mutation_is_an_unambiguous_edit_and_names_a_theorem():
    original = MODEL.read_text(encoding="utf-8")
    changes = CHECK["MUTATIONS"]
    sources = set()
    for _, theorem, old, new in changes:
        source = CHECK["mutate"](original, old, new)
        assert source != original
        assert CHECK["theorem_lines"](source, theorem)
        sources.add(source)
    assert len(sources) == len(changes) == len({row[0] for row in changes}) == 23


@pytest.mark.parametrize("needle", ["unknown", "a", ""])
def test_ambiguous_or_missing_mutation_is_a_checker_failure(needle):
    with pytest.raises(ValueError):
        CHECK["mutate"]("aaa", needle, "b")


def test_duplicate_theorem_or_missing_target_is_a_checker_failure():
    for source in ["theorem x : False := by", "theorem t : A\ntheorem t : A"]:
        with pytest.raises(ValueError):
            CHECK["theorem_lines"](source, "t")


@pytest.mark.parametrize(
    "code, line, data, accepted",
    [
        (1, 2, "unsolved goals", True),
        (1, 2, "omega could not prove the goal:", True),
        (1, 2, "unknown identifier", False),
        (1, 2, "unexpected token", False),
        (1, 3, "unsolved goals", False),
        (1, 4, "unsolved goals", False),
        (0, 2, "unsolved goals", False),
        (2, 2, "unsolved goals", False),
    ],
)
def test_rejection_needs_a_proof_failure_at_the_target(code, line, data, accepted):
    source = "theorem target : False := by\n  omega\n/-- Later. -/\ntheorem later : True := by trivial"
    message = {"fileName": str(MODEL), "pos": {"line": line}, "severity": "error", "data": data}
    result = subprocess.CompletedProcess([], code, json.dumps(message), "")
    check = CHECK["rejected"]
    assert check(MODEL, source, "target", result) is accepted
    assert not check(ROOT / "other.lean", source, "target", result)
    result.stderr = "module unavailable"
    assert not check(MODEL, source, "target", result)


def test_workflow_check_follows_module_build_and_has_path_filters():
    workflow = (ROOT / ".github/workflows/formal_lean.yml").read_text(encoding="utf-8")
    for path in ("scripts/formal/kotodama_flow_mutations.py", "scripts/tests/kotodama_flow_mutations_test.py"):
        assert f'      - "{path}"' in workflow
    assert workflow.index("lake build --wfail Kotodama") < workflow.index(
        "lake env leanchecker Kotodama.FlowBudget"
    ) < workflow.index("lake env python3 -B ../../scripts/formal/kotodama_flow_mutations.py")


def test_clean_compilation_cannot_be_counted_as_a_rejection(monkeypatch):
    calls = []

    def simulate_success(cmd, **kwargs):
        calls.append((cmd, kwargs))
        return subprocess.CompletedProcess(cmd, 0, "", "")

    monkeypatch.setattr(subprocess, "run", simulate_success)
    with pytest.raises(RuntimeError, match="did not fail the proof"):
        CHECK["check"]()
    baseline, mutant = calls
    assert baseline[0][-1] == str(MODEL) and baseline[1]["check"]
    assert "--json" in mutant[0] and mutant[0][-1] != str(MODEL)


def test_emitted_word_controls_include_both_branch_directions():
    model = CHECK["GUARDED"]
    original = model.read_text(encoding="utf-8")
    changes = CHECK["GUARD_MUTATIONS"]
    sources = {CHECK["mutate"](original, old, new) for _, _, old, new in changes}
    assert len(sources) == len(changes) == 10
    assert {"AbortFallthrough", "SkipChild", "LostResume", "WrongGuard", "ZeroSecondArm"} <= {
        name for name, _, _, _ in changes
    }
    assert all(CHECK["theorem_lines"](source, "checked") for source in sources)


def test_guarded_word_failure_requires_a_false_decision_on_the_checked_table():
    path = ROOT / "Mutant.lean"
    source = "theorem checked : False := by\n  decide\n"
    message = {
        "fileName": str(path), "pos": {"line": 2}, "severity": "error",
        "data": "Tactic `decide` proved that the proposition\n  False\nis false",
    }
    result = subprocess.CompletedProcess([], 1, json.dumps(message), "")
    assert CHECK["rejected"](path, source, "checked", result)
    for data in ["unsolved goals", "Type mismatch", "Tactic `decide` failed", "timeout"]:
        result.stdout = json.dumps({**message, "data": data})
        assert not CHECK["rejected"](path, source, "checked", result)
