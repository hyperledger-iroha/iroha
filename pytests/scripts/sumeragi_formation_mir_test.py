"""Regenerate the retry formation program and exercise its MIR trust boundary."""

import importlib
from pathlib import Path

import pytest


@pytest.fixture
def gate(monkeypatch):
    monkeypatch.syspath_prepend(str(Path(__file__).resolve().parents[2] / "scripts/formal"))
    return importlib.import_module("sumeragi_formation_mir")


def replace_in_item(mir, header, old, new, count=1):
    """Require `count` occurrences of one instruction in the named function and replace them."""
    items = [line for line in mir.splitlines()
             if line.startswith("fn ") and header in line]
    assert len(items) == 1, (header, items)
    start = mir.index(items[0])
    end = mir.index("\n}", start) + 2
    body = mir[start:end]
    assert body.count(old) == count, (header, old)
    return mir[:start] + body.replace(old, new) + mir[end:]


RETRY = "::retry_certificates(_1: &mut Core"
ROW = "::retry_certificates::{closure#0}(_1:"
INITIAL = "::retry_certificates::{closure#0}::{closure#0}(_1:"
PICK = "::retry_certificates::{closure#0}::{closure#1}(_1:"
TIMEOUT = "::retry_certificates::{closure#1}(_1:"
SAME = "::same_height(_1: &Core"
FAULT = "::local_fault(_1: &mut Core"
VALUE = "::value(_1: &Vote)"
FORM = "::try_form_qc(_1: &mut Core"


def test_regenerates(gate, sumeragi_reducer_mir):
    assert gate.program(sumeragi_reducer_mir) == gate.OUTPUT.read_text(encoding="utf-8")


def test_check_accepts_retained(gate):
    assert gate.main(["--check"]) == 0


# Each mutation changes what a retry forms or when the loop stops.
SEMANTIC = [
    # A value with exactly q votes is no longer a candidate.
    (PICK, "_5 = Ge(copy _3, move _6);", "_5 = Gt(copy _3, move _6);", 1),
    # The candidate loop stops while still at the same height and runs on after leaving it.
    (RETRY, "switchInt(move _19) -> [0: bb14, otherwise: bb13];",
     "switchInt(move _19) -> [0: bb13, otherwise: bb14];", 1),
    # Every vote counts twice.
    (ROW, "const 1_usize", "const 2_usize", 2),
    # A value's first vote counts twice.
    (INITIAL, "_0 = (const 0_usize, move _2);", "_0 = (const 1_usize, move _2);", 1),
    # same_height holds exactly when the height changed.
    (SAME, "_3 = Eq(move _4, copy _2);", "_3 = Ne(move _4, copy _2);", 1),
    # Values keyed by block hash twice: distinct results would merge.
    (VALUE, "_3 = copy ((*_1).6: types::Hash32);", "_3 = copy ((*_1).5: types::Hash32);", 1),
]


@pytest.mark.parametrize(("header", "old", "new", "count"), SEMANTIC)
def test_check_rejects_changed_semantics(gate, sumeragi_reducer_mir, monkeypatch, header, old, new, count):
    mutated = replace_in_item(sumeragi_reducer_mir, header, old, new, count)
    monkeypatch.setattr(gate.mir_reader, "compile_mir", lambda: mutated)
    assert gate.main(["--check"]) == 1


@pytest.mark.parametrize(("header", "old", "new", "count", "text"), [
    (PICK, "_5 = Ge(copy _3, move _6);", "_5 = Gt(copy _3, move _6);", 1, "(decide (entry.1 > q))"),
    (RETRY, "switchInt(move _19) -> [0: bb14, otherwise: bb13];",
     "switchInt(move _19) -> [0: bb13, otherwise: bb14];", 1,
     "(if stay (attempt s v) then [] else retryCalls attempt stay (attempt s v) rest)"),
    (ROW, "const 1_usize", "const 2_usize", 2, "(e.1, e.2.1 + 2, e.2.2)"),
    (INITIAL, "_0 = (const 0_usize, move _2);", "_0 = (const 1_usize, move _2);", 1,
     "[(v.fields.value, 1 + 1, v)]"),
    (SAME, "_3 = Eq(move _4, copy _2);", "_3 = Ne(move _4, copy _2);", 1, "(decide (s.height ≠ h0))"),
])
def test_changed_semantics_reach_lean(gate, sumeragi_reducer_mir, header, old, new, count, text):
    original = gate.program(sumeragi_reducer_mir)
    assert text not in original
    assert text in gate.program(replace_in_item(sumeragi_reducer_mir, header, old, new, count))


@pytest.mark.parametrize(("header", "old", "new", "count"), [
    # The loop calls something other than the reviewed try_form_qc.
    (RETRY, "votes::<impl Core>::try_form_qc(copy _1, copy _18)", "votes::<impl Core>::retry_fake(copy _1, copy _18)", 1),
    (RETRY, "    bb28: {", "    bb900: {\n        return;\n    }\n\n    bb28: {", 1),
    (ROW, "        resume;", "        opaque_pool_write();\n        resume;", 1),
    # The two increments of one count must agree.
    (ROW, "AddWithOverflow(copy ((*_13).0: usize), const 1_usize)",
     "AddWithOverflow(copy ((*_13).0: usize), const 2_usize)", 1),
    # local_fault writes the vote pools instead of the action vector.
    (FAULT, "_4 = &mut ((*_1).13: std::vec::Vec<api::Action>);",
     "_4 = &mut ((*_1).54: std::vec::Vec<api::Action>);", 1),
    # try_form_qc reports its refusal through an unreviewed call.
    (FORM, "Core::local_fault(copy _1, move _31)", "Core::opaque_fault(copy _1, move _31)", 1),
    (VALUE, "_3 = copy ((*_1).6: types::Hash32);", "_3 = copy ((*_1).5: types::Hash32);", 1),
    (TIMEOUT, "_0 = copy ((*_2).3: u64);", "_0 = copy ((*_2).2: u64);", 1),
    (SAME, "_5 = copy ((*_1).19: bool);", "_5 = copy ((*_1).18: bool);", 1),
])
def test_unknown_call_block_or_slot_is_unsupported(gate, sumeragi_reducer_mir, header, old, new, count):
    mutated = replace_in_item(sumeragi_reducer_mir, header, old, new, count)
    with pytest.raises(gate.Unsupported):
        gate.program(mutated)


def test_write_fails_closed(gate, sumeragi_reducer_mir, monkeypatch, tmp_path):
    target = tmp_path / "CompiledFormationProgram.lean"
    monkeypatch.setattr(gate, "OUTPUT", target)
    mutated = replace_in_item(sumeragi_reducer_mir, FAULT, "_4 = &mut ((*_1).13: std::vec::Vec<api::Action>);",
                              "_4 = &mut ((*_1).54: std::vec::Vec<api::Action>);")
    monkeypatch.setattr(gate.mir_reader, "compile_mir", lambda: mutated)
    assert gate.main(["--write"]) == 1
    assert not target.exists()
    monkeypatch.setattr(gate.mir_reader, "compile_mir", lambda: sumeragi_reducer_mir)
    assert gate.main(["--write"]) == 0
    assert target.read_text(encoding="utf-8") == gate.program(sumeragi_reducer_mir)
    assert gate.main(["--check"]) == 0
