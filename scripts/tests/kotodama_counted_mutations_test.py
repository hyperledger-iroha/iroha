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
    assert len(variants) == len(changes) == len({row[0] for row in changes}) == 12
    assert {row[1] for row in changes} == {
        "startsZero",
        "joined",
        "entryFacts",
        "traced",
        "followsReply",
        "delayed",
        "fold",
        "advances",
        "recognizedTransition",
        "earlyExit",
        "scannedProgress",
    }


def test_counted_check_propagates_proof_failure(checker, monkeypatch):
    def failed(model, changes):
        assert model.name == "CountedBudget.lean"
        assert changes == checker["MUTATIONS"] + checker["source_cases"]()
        raise RuntimeError("counted mutation survived")

    monkeypatch.setattr(checker["flow"], "check_model", failed)
    with pytest.raises(RuntimeError, match="counted mutation survived"):
        checker["check"]()


def test_counted_scan_projection_and_coverage(checker):
    model = checker["MODEL"].read_text(encoding="utf-8")
    cases = checker["source_cases"]()
    expected = {
        "StaleStart": "initScan",
        "InvertPreheaderJoin": "initScan",
        "OverwriteHeader": "recordScan",
        "ForgetTarget": "recordScan",
        "ExtendSearch": "recognized",
        "ShortIteration": "recognized",
        "SkipFirstTarget": "recognized",
        "ClobberedIndex": "recognized",
        "BreakAtTail": "recognized",
        "ExitPastImage": "recognized",
        "DifferentBreak": "recognized",
        "SkipCopy": "traceScan",
        "SkipZero": "traceScan",
        "ReadStatus": "recognizedIncrement",
        "Subtract": "recognizedIncrement",
        "EnterSetup": "recognizedIncrement",
        "WriteTemporary": "recognizedIncrement",
        "DifferentOperand": "recognizedIncrement",
        "AdvanceTwo": "recognizedIncrement",
        "UnclearedInput": "recognizedIncrement",
        "UnclearedScale": "recognizedIncrement",
        "Nontrapping": "recognizedIncrement",
    }
    assert {name: theorem for name, theorem, *_ in cases} == expected
    variants = set()
    for _, theorem, old, new in cases:
        source = checker["flow"].mutate(model, old, new)
        assert checker["flow"].theorem_lines(source, theorem)
        variants.add(source)
    assert len(variants) == len(cases) == len(expected)


@pytest.mark.parametrize(
    ("path", "old", "new", "reason"),
    [
        ("COUNTED", "2..=9 | 16..=30", "2..=10 | 16..=30", "stale projection"),
        ("COUNTED", "if !advanced {", "if false {", "unreviewed"),
        ("COUNTED", "return source == 10", "return source == 11", "stale projection"),
        ("COUNTED", "at - first >= 5", "at - first >= 4", "stale projection"),
        ("COUNTED", "wide::imm14(current) == 0", "wide::imm14(current) == 1", "unreviewed"),
        ("COUNTED", "source = wide::rs1(current)", "source = wide::rd(current)", "unreviewed"),
        ("MODEL", "word 0 = .intAdd ∧ offset", "word 0 = .intSub ∧ offset", "stale projection"),
        ("COUNTED", "Some(0);", "Some(0) || true;", "unreviewed"),
        ("COUNTED", "head.saturating_sub(32)", "head.saturating_sub(033)", "unreviewed"),
        (
            "COUNTED",
            "head.saturating_sub(32)",
            "head.saturating_sub(32).saturating_sub(32)",
            "unreviewed",
        ),
        ("COUNTED", "return None;", "return None; // head.saturating_sub(32)", "unreviewed"),
        ("GAS", "(!joins[target])", "(joins[target])", "stale projection"),
        ("GAS", "(!joins[target])", "(true)", "unreviewed"),
        ("GAS", "counted::summarize(pc,", "counted::summarize(0,", "unreviewed"),
        ("MODEL", "n == 0", "n == 1", "stale projection"),
    ],
)
def test_counted_scan_fails_before_lean(checker, tmp_path, monkeypatch, path, old, new, reason):
    def unexpected(*args):
        pytest.fail("ran mutation checks with a stale scanner")

    monkeypatch.setattr(checker["flow"], "check_model", unexpected)
    target = checker[path]
    original = target.read_text(encoding="utf-8")
    assert old in original
    changed = tmp_path / target.name
    changed.write_text(original.replace(old, new, 1), encoding="utf-8")
    monkeypatch.setitem(checker["check"].__globals__, path, changed)
    with pytest.raises(ValueError, match=reason):
        checker["check"]()
