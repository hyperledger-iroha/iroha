"""Regenerate the `on_vote` guard program and exercise its MIR trust boundary."""

import importlib
import os
from pathlib import Path

import pytest


@pytest.fixture
def gate(monkeypatch):
    monkeypatch.syspath_prepend(str(Path(__file__).resolve().parents[2] / "scripts/formal"))
    return importlib.import_module("sumeragi_on_vote_mir")


@pytest.fixture
def reducer_mir(request):
    """The pinned reducer MIR: a retained file named by `SUMERAGI_REDUCER_MIR`, or a fresh compile."""
    retained = os.environ.get("SUMERAGI_REDUCER_MIR")
    if retained:
        return Path(retained).read_text(encoding="utf-8")
    return request.getfixturevalue("sumeragi_reducer_mir")


def replace_in_item(mir, header, old, new):
    """Require one mutation at one instruction in the named function."""
    items = [line for line in mir.splitlines() if line.startswith("fn ") and header in line]
    assert len(items) == 1, (header, items)
    start = mir.index(items[0] + "\n")
    end = mir.index("\n}\n", start) + 2
    body = mir[start:end]
    assert body.count(old) == 1, (header, old)
    return mir[:start] + body.replace(old, new) + mir[end:]


ON_VOTE = "::on_vote(_1: &mut Core, _2: Vote)"


def test_regenerates(gate, reducer_mir):
    assert gate.generate(reducer_mir) == gate.OUTPUT.read_text(encoding="utf-8")


def test_check_passes(gate, reducer_mir, monkeypatch):
    monkeypatch.setattr(gate.reader, "compile_mir", lambda: reducer_mir)
    assert gate.main(["--check"]) == 0


def test_guards(gate, reducer_mir):
    text = gate.generate(reducer_mir)
    verify = text.split("def reachesVerify", 1)[1].split("def reachesInsert", 1)[0]
    insert = text.split("def reachesInsert", 1)[1].split("def guardedCalls", 1)[0]
    for guard in ("(decide (x.fields.view.toNat ≤ (min (2^64-1) (s.view.toNat+1))))",
                  "!(decide (x.fields.height ≠ s.height))",
                  "(decide ((min (2^64-1) (x.fields.view.toNat+1)) ≥ s.view.toNat))",
                  "!(decide (x.signer ≥ n))",
                  "!(slot.any (fun old => poolSameValue old x))"):
        assert guard in verify and guard in insert, guard
    assert "verify x" not in verify
    assert "(!(!(verify x))" in insert and "(!slot.isSome && true)" in insert
    assert '("Verifier::verify_vote", 36, "x"), ("Core::pool_insert", 40, "x")' in text


@pytest.mark.parametrize(("old", "new"), [
    # Remove the height guard: a share of another height would reach the insert.
    ("switchInt(move _10) -> [0: bb6, otherwise: bb42];", "switchInt(move _10) -> [0: bb6, otherwise: bb6];"),
    # Remove the verification guard.
    ("switchInt(move _69) -> [0: bb39, otherwise: bb42];", "switchInt(move _69) -> [0: bb39, otherwise: bb39];"),
    # Remove the signer-range guard.
    ("switchInt(move _14) -> [0: bb10, otherwise: bb42];", "switchInt(move _14) -> [0: bb10, otherwise: bb10];"),
    # Swap the verification guard's polarity: a refused share would be inserted.
    ("switchInt(move _69) -> [0: bb39, otherwise: bb42];", "switchInt(move _69) -> [0: bb42, otherwise: bb39];"),
    # Accept any height except the current one.
    ("_10 = Ne(move _11, move _12);", "_10 = Eq(move _11, move _12);"),
    # Pool a different vote than the one verified.
    ("_86 = &_2;", "_86 = &_78;"),
    # Verify under a different configuration field.
    ("_75 = &((*_1).22: types::HeightConfig);", "_75 = &((*_1).23: types::HeightConfig);"),
    # A second insert on the equivocation path.
    ("_79 = Core::report(copy _1, move _80, move _84) -> [return: bb42, unwind continue];",
     "_79 = votes::<impl Core>::pool_insert(copy _1, copy _86) -> [return: bb42, unwind continue];"),
])
def test_check_rejects_changed_semantics(gate, reducer_mir, monkeypatch, old, new):
    mutated = replace_in_item(reducer_mir, ON_VOTE, old, new)
    monkeypatch.setattr(gate.reader, "compile_mir", lambda: mutated)
    assert gate.main(["--check"]) == 1


def test_swapped_verification_reaches_lean(gate, reducer_mir):
    mutated = replace_in_item(reducer_mir, ON_VOTE, "switchInt(move _69) -> [0: bb39, otherwise: bb42];",
                              "switchInt(move _69) -> [0: bb42, otherwise: bb39];")
    text = gate.generate(mutated)
    insert = text.split("def reachesInsert", 1)[1]
    assert "((!(verify x)) &&" in insert


@pytest.mark.parametrize(("old", "new"), [
    ("        resume;", "        opaque_pool_write();\n        resume;"),
    ("    bb46: {", "    bb900: {\n        return;\n    }\n\n    bb46: {"),
])
def test_unknown_statement_or_block_is_unsupported(gate, reducer_mir, old, new):
    mutated = replace_in_item(reducer_mir, ON_VOTE, old, new)
    with pytest.raises(gate.Unsupported):
        gate.generate(mutated)


def test_unique_calls(gate, reducer_mir):
    blocks = gate.body_blocks(reducer_mir)
    assert gate.check_calls(reducer_mir, blocks) == (36, 40)
    doubled = dict(blocks)
    cleanup, body = doubled[41]
    doubled[41] = (cleanup, body[:-1] + ["_79 = votes::<impl Core>::pool_insert(copy _1, copy _86) -> "
                                         "[return: bb42, unwind continue];"])
    with pytest.raises(gate.Unsupported, match="exactly one pool_insert"):
        gate.check_calls(reducer_mir, doubled)
