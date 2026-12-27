"""Mutation controls for the compiled BlockApplied window install suffix."""

import importlib
from pathlib import Path

import pytest


@pytest.fixture
def gate(monkeypatch):
    monkeypatch.syspath_prepend(str(Path(__file__).resolve().parents[2] / "scripts/formal"))
    return importlib.import_module("sumeragi_window_mir")


SITE = "{closure@crates/iroha_sumeragi/src/machine/round.rs:300:10: 300:20}"
TYPES = {"applied": 2, "tip": 4, "configs": 5}


def flow():
    return {
        "bb0": ["_39 = round::<impl Core>::applied_config_updates(move _40, copy _2, copy _41, move _42) -> [return: bb1, unwind continue];"],
        "bb1": ["_43 = discriminant(_39);", "switchInt(move _43) -> [1: bb2, 0: bb3, otherwise: bb4];"],
        "bb2": ["_81 = const true;", "_38 = move ((_39 as Some).0: std::vec::Vec<(u64, types::ConfigSlot)>);",
                "((*_1).2: u64) = copy _2;", "_81 = const false;", "_45 = move _38;",
                "_44 = <std::vec::Vec<(u64, ConfigSlot)> as IntoIterator>::into_iter(move _45) -> [return: bb5, unwind continue];"],
        "bb3": ["return;"], "bb4": ["unreachable;"],
        "bb5": ["_46 = move _44;", "goto -> bb6;"],
        "bb6": ["_48 = &mut _46;", "_47 = <std::vec::IntoIter<(u64, ConfigSlot)> as Iterator>::next(copy _48) -> [return: bb7, unwind continue];"],
        "bb7": ["_49 = discriminant(_47);", "switchInt(move _49) -> [0: bb9, 1: bb8, otherwise: bb4];"],
        "bb8": ["_50 = copy (((_47 as Some).0: (u64, types::ConfigSlot)).0: u64);",
                "_51 = move (((_47 as Some).0: (u64, types::ConfigSlot)).1: types::ConfigSlot);",
                "_53 = &mut ((*_1).5: std::collections::BTreeMap<u64, types::ConfigSlot>);",
                "_52 = BTreeMap::<u64, ConfigSlot>::insert(move _53, copy _50, copy _51) -> [return: bb10, unwind continue];"],
        "bb9": ["drop(_46) -> [return: bb11, unwind continue];"],
        "bb10": ["drop(_52) -> [return: bb6, unwind continue];"],
        "bb11": ["_82 = const false;", "_55 = move _4;",
                 "_54 = round::<impl Core>::remember_header(copy _1, move _55) -> [return: bb12, unwind continue];"],
        "bb12": ["_57 = copy (((*_1).4: machine::Tip).0: u64);",
                 "_56 = core::num::<impl u64>::saturating_sub(move _57, const 1_u64) -> [return: bb13, unwind continue];"],
        "bb13": ["_59 = &mut ((*_1).5: std::collections::BTreeMap<u64, types::ConfigSlot>);", "_61 = &_56;",
                 f"_60 = {SITE} {{ floor: move _61 }};",
                 f"_58 = BTreeMap::<u64, ConfigSlot>::retain::<{SITE}>(move _59, move _60) -> [return: bb14, unwind continue];"],
        "bb14": ["_63 = core::num::<impl u64>::saturating_add(copy _2, const 2_u64) -> [return: bb15, unwind continue];"],
        "bb15": ["return;"],
    }


def translate(gate, graph):
    return gate.lower(graph, TYPES, {"height": 0}, SITE)


def test_floor_comes_from_the_compiled_constant(gate):
    graph = flow()
    assert translate(gate, graph) == 1
    graph["bb12"][1] = graph["bb12"][1].replace("1_u64", "3_u64")
    assert translate(gate, graph) == 3


@pytest.mark.parametrize(("block", "i", "old", "new"), [
    ("bb1", 0, "_39", "_38"),
    ("bb2", 1, "_39 as Some", "_42 as Some"),
    ("bb2", 2, "copy _2", "copy _57"),
    ("bb2", 4, "move _38", "move _44"),
    ("bb6", 1, "::next(", "::next_back("),
    ("bb7", 1, "0: bb9, 1: bb8", "0: bb8, 1: bb9"),
    ("bb8", 1, ".1: types::ConfigSlot", ".0: types::ConfigSlot"),
    ("bb8", 2, ".5:", ".6:"),
    ("bb8", 3, "copy _50", "copy _2"),
    ("bb8", 3, "copy _51", "copy _5"),
    ("bb9", 0, "drop(_46)", "drop(_47)"),
    ("bb10", 0, "bb6", "bb11"),
    ("bb11", 1, "move _4", "move _5"),
    ("bb11", 2, "copy _1", "copy _4"),
    ("bb12", 0, ".4: machine::Tip", ".3: machine::Tip"),
    ("bb13", 1, "&_56", "&_57"),
    ("bb13", 3, "::retain", "::extract_if"),
    ("bb14", 0, "const 2_u64", "const 1_u64"),
])
def test_shifted_operands_and_broken_loop_are_rejected(gate, block, i, old, new):
    graph = flow()
    assert old in graph[block][i]
    graph[block][i] = graph[block][i].replace(old, new)
    with pytest.raises(gate.Unsupported):
        translate(gate, graph)


def test_second_reachable_watermark_is_rejected(gate):
    graph = flow()
    graph["bb3"].insert(0, "((*_1).2: u64) = copy _2;")
    with pytest.raises(gate.Unsupported):
        translate(gate, graph)


def test_retain_decodes_strictness_direction_and_capture(gate):
    owner = "crates/iroha_sumeragi/src/machine/round.rs:10:1: 10:10"
    header = f"fn round::<impl at {owner}>::on_block_applied::{{closure#1}}(_1: &mut {SITE}, _2: &u64, _3: &mut ConfigSlot) -> bool {{"
    body = """
    bb0: {
        _4 = copy (*_2);
        _6 = no_retag copy ((*_1).0: &u64);
        _5 = copy (*_6);
        _0 = Ge(move _4, move _5);
        return;
    }
}"""
    item = f"BTreeMap::<u64, ConfigSlot>::retain::<{SITE}>"
    assert gate.retain_predicate(header + body, item) == (SITE, "i ≥ floor")
    assert gate.retain_predicate(header + body.replace("Ge(move _4, move _5)", "Gt(move _5, move _4)"), item) == (SITE, "floor > i")
    for mutation in (body.replace(".0: &u64", ".1: &u64"), body.replace("copy (*_2)", "copy (*_3)")):
        with pytest.raises(gate.Unsupported):
            gate.retain_predicate(header + mutation, item)
