"""Operand, callback-order and arithmetic controls for the BlockApplied tail."""

import importlib
from pathlib import Path

import pytest


@pytest.fixture
def gate(monkeypatch):
    monkeypatch.syspath_prepend(str(Path(__file__).resolve().parents[2] / "scripts/formal"))
    return importlib.import_module("sumeragi_resume_mir")


def graph():
    def call(dst, name, args, target):
        return f"_{dst} = {name}({args}) -> [return: bb{target}, unwind continue];"

    sat = "core::num::<impl u64>::saturating_add"
    tip = "copy (((*_1).14: machine::Tip).0: u64);"
    site = "{closure@crates/iroha_sumeragi/src/machine/round.rs:446:29: 446:35}"
    return {
        "bb0": [call(58, f"BTreeMap::<u64, ConfigSlot>::retain::<{site}>", "move _59, move _60", 1)],
        "bb1": [call(63, sat, "copy _2, const 2_u64", 2)],
        "bb2": ["_65 = " + tip, call(64, sat, "move _65, const 2_u64", 3)],
        "bb3": ["_62 = Eq(move _63, move _64);", "switchInt(move _62) -> [0: bb5, otherwise: bb4];"],
        "bb4": [call(66, "intake::<impl Core>::check_anchoring", "copy _1", 18)],
        "bb5": ["_67 = copy ((*_1).19: bool);", "switchInt(move _67) -> [0: bb11, otherwise: bb6];"],
        "bb6": ["_69 = " + tip, call(68, sat, "move _69, const 1_u64", 7)],
        "bb7": ["_73 = &(*_1);", call(72, "Core::config", "move _73, copy _68", 8)],
        "bb8": ["_71 = &_72;", call(70, "std::option::Option::<&HeightConfig>::is_some", "move _71", 9)],
        "bb9": ["switchInt(move _70) -> [0: bb14, otherwise: bb10];"],
        "bb10": [call(74, "round::<impl Core>::enter_height", "copy _1, copy _68, const true", 19)],
        "bb11": [call(76, sat, "copy _2, const 1_u64", 12)],
        "bb12": ["_77 = copy ((*_1).20: u64);", "_75 = Eq(move _76, move _77);",
                 "switchInt(move _75) -> [0: bb14, otherwise: bb13];"],
        "bb13": [call(78, "proposal::<impl Core>::maybe_execute", "copy _1", 20)],
        "bb14": ["_81 = const false;", "goto -> bb15;"], "bb15": ["return;"],
        "bb18": ["goto -> bb5;"], "bb19": ["goto -> bb14;"], "bb20": ["goto -> bb14;"],
    }


def lower(gate, flow):
    return gate.tail(flow, {"tip": 14, "awaiting": 19, "height": 20}, {"height": 0})


@pytest.mark.parametrize(("block", "pos", "old", "new", "index", "expected"), [
    ("bb1", 0, "2_u64", "1_u64", 0, 1),
    ("bb2", 1, "2_u64", "3_u64", 2, 3),
    ("bb3", 0, "Eq(", "Ne(", 1, "!="),
    ("bb6", 1, "1_u64", "0_u64", 3, 0),
    ("bb10", 0, "const true", "const false", 4, "false"),
    ("bb11", 0, "1_u64", "4_u64", 5, 4),
    ("bb12", 1, "Eq(", "Ne(", 6, "!="),
])
def test_translated_guards_offsets_and_late_flag(gate, block, pos, old, new, index, expected):
    flow = graph()
    assert lower(gate, flow) == (2, "==", 2, 1, "true", 1, "==")
    flow[block][pos] = flow[block][pos].replace(old, new)
    assert lower(gate, flow)[index] == expected


@pytest.mark.parametrize(("block", "pos", "old", "new"), [
    ("bb1", 0, "copy _2", "copy _65"),
    ("bb2", 1, "saturating_add", "checked_add"),
    ("bb3", 1, "0: bb5, otherwise: bb4", "0: bb4, otherwise: bb5"),
    ("bb4", 0, "copy _1", "copy _2"),
    ("bb5", 0, ".19: bool", ".20: bool"),
    ("bb6", 1, "move _69", "move _65"),
    ("bb7", 1, "copy _68", "copy _65"),
    ("bb8", 0, "&_72", "&_68"),
    ("bb9", 0, "0: bb14, otherwise: bb10", "0: bb10, otherwise: bb14"),
    ("bb10", 0, "copy _68", "copy _69"),
    ("bb12", 0, ".20: u64", ".15: u64"),
    ("bb13", 0, "maybe_execute", "check_anchoring"),
    ("bb18", 0, "bb5", "bb6"),
    ("bb19", 0, "bb14", "bb13"),
    ("bb20", 0, "bb14", "bb13"),
])
def test_moved_reads_wrong_callees_substituted_targets_and_cycles_fail_closed(gate, block, pos, old, new):
    flow = graph()
    assert old in flow[block][pos]
    flow[block][pos] = flow[block][pos].replace(old, new)
    with pytest.raises(gate.Unsupported):
        lower(gate, flow)


def test_new_effect_after_callback_is_rejected(gate):
    flow = graph()
    flow["bb14"].insert(0, "((*_1).19: bool) = const true;")
    with pytest.raises(gate.Unsupported):
        lower(gate, flow)
