"""Check the loop mutation roster and require proof failures at the specified theorem."""

import json
import runpy
import subprocess
from pathlib import Path

import pytest


@pytest.fixture
def checker(monkeypatch):
    scripts = Path(__file__).resolve().parents[1] / "formal"
    monkeypatch.syspath_prepend(str(scripts))
    return runpy.run_path(str(scripts / "kotodama_loop_mutations.py"))


def test_loop_mutations_have_unique_sources_and_proofs(checker):
    original = checker["MODEL"].read_text(encoding="utf-8")
    changes = checker["MUTATIONS"]
    variants = set()
    for _, theorem, old, new in changes:
        source = checker["flow"].mutate(original, old, new)
        assert source != original
        assert checker["flow"].theorem_lines(source, theorem)
        variants.add(source)
    assert len(variants) == len(changes) == len({row[0] for row in changes}) == 9


@pytest.mark.parametrize("failure", ["none", "unrelated", "timeout"])
def test_loop_checker_fails_closed(checker, monkeypatch, failure):
    def simulate(cmd, **kwargs):
        if "--json" not in cmd:
            assert kwargs["check"] and cmd[-1] == str(checker["MODEL"])
            return subprocess.CompletedProcess(cmd, 0)
        assert Path(cmd[-1]) != checker["MODEL"]
        if failure == "none":
            return subprocess.CompletedProcess(cmd, 0, "", "")
        name = checker["MUTATIONS"][0][1]
        source = Path(cmd[-1]).read_text(encoding="utf-8")
        body = checker["flow"].theorem_lines(source, name)
        message = {
            "fileName": cmd[-1],
            "pos": {"line": body.start if failure == "timeout" else 1},
            "severity": "error",
            "data": "timeout" if failure == "timeout" else "unsolved goals",
        }
        return subprocess.CompletedProcess(cmd, 1, json.dumps(message), "")

    monkeypatch.setattr(subprocess, "run", simulate)
    with pytest.raises(RuntimeError, match="LostFinal"):
        checker["check"]()


@pytest.mark.parametrize(
    ("key", "expected"),
    [
        ("PROGRESS", {"ZeroCopy", "OtherExit", "FreeBackedge"}),
        ("REDUCTION", {"RewindInput", "TruncateSpill"}),
    ],
)
def test_loop_extensions_have_distinct_targets(checker, key, expected):
    original = checker[key].read_text(encoding="utf-8")
    changes = checker[key + "_MUTATIONS"]
    assert {row[0] for row in changes} == expected
    variants = set()
    for _, theorem, old, new in changes:
        source = checker["flow"].mutate(original, old, new)
        assert source != original
        assert checker["flow"].theorem_lines(source, theorem)
        variants.add(source)
    assert len(variants) == len(changes) == len(expected)


def test_all_loop_models_are_checked(checker, monkeypatch):
    calls = []
    monkeypatch.setattr(checker["flow"], "check_model", lambda *args: calls.append(args))
    checker["check"]()
    assert calls == [
        (checker["MODEL"], checker["MUTATIONS"]),
        (checker["PROGRESS"], checker["PROGRESS_MUTATIONS"]),
        (checker["REDUCTION"], checker["REDUCTION_MUTATIONS"]),
    ]
