"""Operand provenance and normal-control-flow controls for the installation translator."""

import importlib
from pathlib import Path

import pytest


@pytest.fixture
def gate(monkeypatch):
    monkeypatch.syspath_prepend(str(Path(__file__).resolve().parents[2] / "scripts/formal"))
    return importlib.import_module("sumeragi_install_mir")


def test_enum_discriminants_follow_declaration(gate):
    text = "enum ExecState { Invalid, RetryAt { attempt: u32, }, Pending { req: u64, }, Valid { a: A, }, }"
    assert gate.execution_tags(text) == {"Invalid": 0, "RetryAt": 1, "Pending": 2, "Valid": 3}
    for variant in ("Invalid = 2", "Invalid, Surprise", "#[cfg(test)] Invalid"):
        with pytest.raises(gate.Unsupported):
            gate.execution_tags(text.replace("Invalid", variant))


def test_prior_tip_writes_and_fifo_entry_keep_operand_provenance(gate):
    layout = {"Core": {"tip": 2, "pending_apply": 4}, "Tip": {name: i for i, name in enumerate(gate.TIP)},
              "Qc": {"height": 1, "block_hash": 3, "result": 4},
              "PendingApply": {"height": 0, "block_hash": 1, "qc": 2, "parent_hash": 3, "parent_result": 4}}
    p = gate.Path(layout, {}, "None", False)
    replacement = {name: "none" for name in gate.TIP}
    replacement["block_hash"] = p.read("copy (_2.3: types::Hash32)")
    p.effects = ["get", "signers"]
    p.local["_3"] = p.call("std::mem::replace::<Tip>", ["@tip", replacement])
    old_hash = "copy (_3.1: types::Hash32)"
    old_result = "copy (_3.2: types::Hash32)"
    p.local["_4"] = p.read(old_hash)
    p.local["_5"] = p.read(old_result)
    p.assignment("_6", "(move _4, move _5)")
    p.assignment("_7", "std::option::Option::<(Hash32, Hash32)>::Some(move _6)")
    p.assignment("(((*_1).2: machine::Tip).6: std::option::Option<(types::Hash32, types::Hash32)>)", "move _7")
    assert p.tip["prev"] == "(some ⟨s.tip.value.blockHash, s.tip.value.result⟩)"
    current = p.read("copy (((*_1).2: machine::Tip).1: types::Hash32)")
    assert current == "qc.fields.value.blockHash"
    p.assignment("_8", "PendingApply { height: copy (_2.1: u64), block_hash: copy (_2.3: types::Hash32), "
                 "qc: move _2, parent_hash: copy _4, parent_result: copy _5 }")
    p.call("VecDeque::<PendingApply>::push_back", ["@pending_apply", p.read("move _8")])
    assert (p.entry["qc"], p.entry["parent_hash"], p.entry["parent_result"]) == (
        "qc", "s.tip.value.blockHash", "s.tip.value.result")
    with pytest.raises(gate.Unsupported):
        p.call("VecDeque::<PendingApply>::push_front", ["@pending_apply", p.entry])
    with pytest.raises(gate.Unsupported):
        p.assignment("(((*_1).2: machine::Tip).1: types::Hash32)", "copy _5")


def test_wrong_pending_field_and_wrong_downcast_fail_closed(gate):
    p = gate.Path({"ExecState::Pending": {"since": 0, "req": 1}}, {}, "Pending", False)
    p.local["_3"] = "@execState"
    assert p.read("&(((*_3) as Pending).1: u64)") == "request"
    with pytest.raises(gate.Unsupported):
        p.read("&(((*_3) as Pending).0: u64)")
    with pytest.raises(gate.Unsupported):
        p.read("&(((*_3) as Valid).0: prepare_admission::ExecutionAdmission)")


def test_body_presence_branch_and_flush_order(gate):
    def observe(present, branch, final):
        p = gate.Path({}, {}, "None", present)
        p.local.update({"_20": "@blocks", "_21": "hash", "_22": "height", "_23": "sources"})
        p.flags = ("false", "none")
        p.effects = ["get", "signers", "replace", "push"]
        graph = {
            "bb0": ["_5 = BTreeMap::<Hash32, AvailableBody>::contains_key::<Hash32>(move _20, copy _21)"
                    " -> [return: bb1, unwind continue];"],
            "bb1": [branch],
            "bb2": ["_3 = machine::sync::<impl Core>::want(copy _1, copy _21, move _22, move _23)"
                    " -> [return: bb3, unwind continue];"],
            "bb3": [final], "bb4": ["return;"],
        }
        p.walk(graph, set())
        return p.want

    branch = "switchInt(move _5) -> [0: bb2, otherwise: bb3];"
    flush = "_6 = round::<impl Core>::flush_pending_apply(copy _1) -> [return: bb4, unwind continue];"
    assert observe(False, branch, flush) == "some ⟨hash, height, sources⟩"
    assert observe(True, branch, flush) == "none"
    assert observe(True, branch.replace("0: bb2, otherwise: bb3", "0: bb3, otherwise: bb2"), flush) != "none"
    for end in ("goto -> bb4;", "goto -> bb1;", flush.replace("copy _1", "copy _22")):
        with pytest.raises(gate.Unsupported):
            observe(False, branch, end)
