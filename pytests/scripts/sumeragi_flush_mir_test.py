"""Mutation controls for the normal-return MIR translation of the apply FIFO."""

import importlib
import re
from pathlib import Path

import pytest


@pytest.fixture
def gate(monkeypatch):
    monkeypatch.syspath_prepend(str(Path(__file__).resolve().parents[2] / "scripts/formal"))
    return importlib.import_module("sumeragi_flush_mir")


def option(reg, some, none):
    return [f"_99 = discriminant({reg});",
            f"switchInt(move _99) -> [1: bb{some}, 0: bb{none}, otherwise: bb19];"]


def layout():
    return {"Core": {"pending_apply": 18, "out": 13, "blocks": 60},
            "BlockHeader": {"height": 2, "parent_hash": 4, "parent_result": 5},
            "PendingApply": {"height": 0, "block_hash": 1, "qc": 2, "parent_hash": 3, "parent_result": 4}}


def graph(g):
    # Minimal complete loop using the same MIR grammar and distinct borrowed
    # and owned registers. One equality is sufficient for the CFG controls.
    return {
        "bb0": ["goto -> bb1;"],
        "bb1": [f"_3 = &((*_1).18: {g.QUEUE});",
                "_2 = VecDeque::<PendingApply>::front(move _3) -> [return: bb2, unwind continue];"],
        "bb2": option("_2", 3, 18),
        "bb3": ["_5 = copy ((_2 as Some).0: &machine::PendingApply);", f"_8 = &((*_1).60: {g.TABLE});",
                "_9 = &((*_5).1: types::Hash32);",
                "_7 = BTreeMap::<Hash32, AvailableBody>::get::<Hash32>(move _8, copy _9) -> [return: bb4, unwind continue];"],
        "bb4": option("_7", 5, 18),
        "bb5": [f"_6 = copy ((_7 as Some).0: &{g.BODY});",
                "_12 = AvailableBody::header(copy _6) -> [return: bb6, unwind continue];"],
        "bb6": ["_14 = &((*_12).4: types::Hash32);", "_15 = &((*_5).3: types::Hash32);",
                "_16 = <Hash32 as PartialEq>::ne(move _14, move _15) -> [return: bb7, unwind continue];"],
        "bb7": ["switchInt(move _16) -> [0: bb9, otherwise: bb8];"],
        "bb8": ["_22 = HaltReason::SafetyRecordInconsistent;",
                "_0 = Core::halt(copy _1, move _22) -> [return: bb18, unwind continue];"],
        "bb9": [f"_25 = &mut ((*_1).18: {g.QUEUE});",
                "_24 = VecDeque::<PendingApply>::pop_front(move _25) -> [return: bb10, unwind continue];"],
        "bb10": option("_24", 11, 18),
        "bb11": ["_23 = move ((_24 as Some).0: machine::PendingApply);",
                 f"_29 = &mut ((*_1).60: {g.TABLE});", "_30 = &(_23.1: types::Hash32);",
                 "_28 = BTreeMap::<Hash32, AvailableBody>::remove::<Hash32>(move _29, copy _30) -> [return: bb12, unwind continue];"],
        "bb12": option("_28", 13, 18),
        "bb13": [f"_27 = move ((_28 as Some).0: {g.BODY});", f"_33 = &mut ((*_1).13: {g.OUT});",
                 "_36 = move (_23.2: message::Qc);",
                 "_34 = Action::CommitBlock { block: move _27, commit_qc: move _36 };",
                 "_32 = std::vec::Vec::<Action>::push(move _33, move _34) -> [return: bb1, unwind continue];"],
        "bb18": ["return;"],
        "bb19": ["unreachable;"],
    }


def test_flush_reads_compiled_field_and_guard_polarity(gate):
    flow = graph(gate)
    program = gate.translate(flow, layout())
    assert re.search(r"if body\.parent\.blockHash != front\.parent\.blockHash then\s+\.stop \.inconsistent", program)
    assert ".emit ⟨taken,entry.qc⟩ tail (erase store entry.blockHash)" in program
    assert ".stop .missing tail store" in program  # remove None after pop succeeds
    flow["bb6"][0] = flow["bb6"][0].replace(".4:", ".5:")
    assert "if body.parent.result != front.parent.blockHash then" in gate.translate(flow, layout())
    flow["bb7"][0] = flow["bb7"][0].replace("bb9, otherwise: bb8", "bb8, otherwise: bb9")
    assert re.search(r"else\s+\.stop \.inconsistent", gate.translate(flow, layout()))


@pytest.mark.parametrize(("block", "line", "original", "mutation"), [
    ("bb1", 1, "::front", "::back"),
    ("bb3", 1, ".60:", ".13:"),
    ("bb3", 2, ".1:", ".4:"),
    ("bb5", 1, "copy _6", "copy _5"),
    ("bb8", 0, "SafetyRecordInconsistent", "Recovered"),
    ("bb8", 1, "return: bb18", "return: bb9"),
    ("bb9", 1, "::pop_front", "::pop_back"),
    ("bb9", 1, "return: bb10", "return: bb18"),
    ("bb10", 0, "_24", "_2"),
    ("bb11", 2, ".1:", ".3:"),
    ("bb11", 3, "copy _30", "copy _9"),
    ("bb12", 1, "1: bb13", "1: bb1"),
    ("bb13", 0, "_28 as Some", "_7 as Some"),
    ("bb13", 1, ".13:", ".60:"),
    ("bb13", 2, ".2:", ".3:"),
    ("bb13", 3, "block: move _27", "block: move _6"),
    ("bb13", 3, "commit_qc: move _36", "commit_qc: move _23"),
    ("bb13", 4, "return: bb1", "return: bb18"),
])
def test_incompatible_collection_calls_dataflow_and_backedges_fail_closed(gate, block, line, original, mutation):
    flow = graph(gate)
    assert original in flow[block][line]
    flow[block][line] = flow[block][line].replace(original, mutation)
    with pytest.raises(gate.Unsupported):
        gate.translate(flow, layout())


def test_new_side_effect_is_rejected(gate):
    flow = graph(gate)
    flow["bb6"].insert(0, "((*_1).60: arbitrary) = move _7;")
    with pytest.raises(gate.Unsupported):
        gate.translate(flow, layout())
