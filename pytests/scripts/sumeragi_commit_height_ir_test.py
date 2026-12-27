"""Negative controls for the native reducer's MIR-to-Lean commit decision."""

import importlib
from pathlib import Path

import pytest


@pytest.fixture
def gate(monkeypatch):
    monkeypatch.syspath_prepend(str(Path(__file__).resolve().parents[2] / "scripts/formal"))
    return importlib.import_module("sumeragi_commit_height_ir")


def test_trusted_uses_the_compiled_discriminant(gate):
    graph = {
        "bb0": ["_2 = discriminant(_1);", "switchInt(move _2) -> [0: bb2, 4: bb2, otherwise: bb1];"],
        "bb1": ["_0 = const false;", "return;"], "bb2": ["_0 = const true;", "return;"],
    }
    assert [gate.trusted(graph, i) for i in range(5)] == [True, False, False, False, True]
    graph["bb0"][1] = graph["bb0"][1].replace("4: bb2", "3: bb2")
    assert [gate.trusted(graph, i) for i in range(5)] == [True, False, False, True, False]
    with pytest.raises(gate.Unsupported):
        gate.switch("switchInt(move _2) -> [0: bb2, 0: bb1, otherwise: bb1];")


def graph():
    return {
        "bb0": ["_4 = copy ((*_1).19: bool);", "switchInt(move _4) -> [0: bb1, otherwise: bb9];"],
        "bb1": ["_5 = &_2;", "_6 = Core::verify_qc_cached(copy _1, copy _5) -> [return: bb2, unwind: bb10];"],
        "bb2": ["switchInt(move _6) -> [0: bb9, otherwise: bb3];"],
        "bb3": ["_7 = <Via as PartialEq>::eq(move _8, move _9) -> [return: bb4, unwind: bb10];"],
        "bb4": ["switchInt(move _7) -> [0: bb5, otherwise: bb6];"],
        "bb5": ["goto -> bb6;"],
        "bb6": ["_10 = move _2;", "_11 = round::<impl Core>::install_commit(copy _1, move _10) -> [return: bb9, unwind: bb10];"],
        "bb9": ["return;"],
    }


def lift(gate, flow):
    return gate.guard_program(flow, gate.install_corridor(flow), {"awaiting": 19, "height": 20},
                              {"height": 3, "kind": 0}, "1", "commit")


def test_early_reject_skips_verification_and_preserves_the_receivers_answer(gate):
    flow = graph()
    expected = "if awaiting then\n  (false, false)\nelse\n  if verified then\n    (true, true)\n  else\n    (true, false)"
    assert lift(gate, flow) == expected
    flow["bb2"][0] = flow["bb2"][0].replace("bb9, otherwise: bb3", "bb3, otherwise: bb9")
    assert lift(gate, flow) != expected


@pytest.mark.parametrize(("block", "pos", "old", "new"), [
    ("bb0", 0, ".19", ".21"),
    ("bb1", 0, "&_2", "&_8"),
    ("bb1", 1, "copy _1", "copy _3"),
    ("bb4", 0, "0: bb5", "0: bb9"),
    ("bb4", 0, "0: bb5", "0: bb4"),
    ("bb6", 0, "move _2", "move _3"),
    ("bb6", 1, "move _10", "move _42"),
])
def test_shifted_fields_bypasses_cycles_and_operand_substitutions_fail_closed(gate, block, pos, old, new):
    flow = graph()
    flow[block][pos] = flow[block][pos].replace(old, new)
    with pytest.raises(gate.Unsupported):
        lift(gate, flow)


@pytest.mark.parametrize("extra", ["_12 = &mut (_2.0: message::VoteKind);", "_1 = move _12;",
                                  "(_2.3: u64) = const 3_u64;"])
def test_replacement_of_the_retained_original_is_rejected(gate, extra):
    flow = graph()
    flow["bb5"].insert(0, extra)
    with pytest.raises(gate.Unsupported):
        lift(gate, flow)


def test_core_height_cannot_be_projected_from_before_mutable_verification(gate):
    flow = graph()
    flow["bb2"].insert(0, "_19 = copy ((*_1).20: u64);")
    with pytest.raises(gate.Unsupported):
        lift(gate, flow)


def test_compiler_named_aggregates_determine_field_positions(gate):
    whole = "        _0 = Qc { height: move _7, kind: copy _3 };\n"
    assert gate.fields(whole, "Qc") == {"height": 0, "kind": 1}
    with pytest.raises(gate.Unsupported):
        gate.fields(whole + "        _1 = Qc { kind: move _7, height: copy _3 };\n", "Qc")
