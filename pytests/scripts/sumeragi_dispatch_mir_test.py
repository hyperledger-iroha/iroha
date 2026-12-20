"""Regression checks for the observable MIR projection of Core's event dispatcher."""

from pathlib import Path
import sys

import pytest

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts/formal"))
import sumeragi_dispatch_mir as mir


LAYOUT = {"halted": 11, "now": 12, "out": 13}
OBSERVE = [
    "_3 = &((*_1).11: std::option::Option<api::HaltReason>);",
    "_2 = std::option::Option::<HaltReason>::is_none(move _3) -> [return: bb1, unwind continue];",
]
PUSH = [
    "_5 = std::option::Option::<HaltReason>::Some(copy _2);",
    "((*_1).11: std::option::Option<api::HaltReason>) = move _5;",
    "_7 = &mut ((*_1).13: std::vec::Vec<api::Action>);",
    "_8 = Action::Halt(copy _2);",
    "_6 = std::vec::Vec::<Action>::push(move _7, move _8) -> [return: bb3, unwind continue];",
]


def test_source_tags_bind_field_names_and_discriminants():
    source = (ROOT / "crates/iroha_sumeragi/src/api.rs").read_text()
    tags = mir.tags(source)
    assert tags[12:15] == ["BlockApplied", "PublicationRecoveryRequired", "ApplyDiverged"]
    with pytest.raises(ValueError):
        mir.tags(source.replace("pub enum Event {", "pub enum Event { Unexpected = 99,"))
    start = source.index("    BlockApplied {", source.index("pub enum Event {"))
    with pytest.raises(ValueError):
        mir.tags(source[:start] + source[start:].replace("block_hash: Hash32", "other_hash: Hash32", 1))


def test_finish_rechecks_after_sync():
    graph = {
        "bb0": OBSERVE,
        "bb1": ["switchInt(move _2) -> [0: bb3, otherwise: bb2];"],
        "bb2": ["_8 = machine::sync::<impl Core>::process_sync_buffer(copy _1) -> [return: bb3, unwind continue];"],
        "bb3": [OBSERVE[0], OBSERVE[1].replace("bb1", "bb4")],
        "bb4": ["switchInt(move _2) -> [0: bb6, otherwise: bb5];"],
        "bb5": ["_8 = intake::<impl Core>::request_proposal(copy _1) -> [return: bb6, unwind continue];"],
        "bb6": ["return;"],
    }
    def run(graph):
        return mir.trace(graph, LAYOUT, "finish", "", 0, [False, True])
    assert run(graph) == [".observe", ".processSync", ".observe"]
    cleanup = {
        "bb6": ["_9 = prepare_replay::<impl Core>::retire_prepare_replay(copy _1)"
                " -> [return: bb7, unwind continue];"],
        "bb7": ["return;"],
    }
    assert run(graph | cleanup) == [".observe", ".processSync", ".observe", ".retirePrepareReplay"]
    reversed_guard = {"bb4": ["switchInt(move _2) -> [0: bb5, otherwise: bb6];"]}
    assert run(graph | reversed_guard) == [".observe", ".processSync", ".observe", ".requestProposal"]
    for changed in ["_0 = unknown(copy _1) -> [return: bb6, unwind continue];",
                    "goto -> bb1;", "((*_1).12: u64) = const 0_u64;"]:
        with pytest.raises(ValueError):
            run(graph | {"bb2": [changed]})


def test_first_halt_uses_original_reason_and_output_field():
    graph = {"bb0": [line.replace("_3", "_4").replace("_2", "_3") for line in OBSERVE],
             "bb1": ["switchInt(move _3) -> [0: bb3, otherwise: bb2];"],
             "bb2": PUSH, "bb3": ["return;"]}
    def run(graph, halted=False):
        return mir.trace(graph, LAYOUT, "halt", "", 0, [halted])
    assert run(graph) == [".observe", ".saveReason", ".publishHalt"]
    assert run(graph, halted=True) == [".observe"]
    wrong_field = [line.replace(").13:", ").12:") for line in PUSH]
    with pytest.raises(ValueError):
        run(graph | {"bb2": wrong_field})
    wrong_reason = [line.replace("Action::Halt(copy _2)", "Action::Halt(copy _5)") for line in PUSH]
    with pytest.raises(ValueError):
        run(graph | {"bb2": wrong_reason})


def test_event_downcast_and_handler_argument_order_are_observed():
    call = "_11 = proposal::<impl Core>::on_executed(copy _1, copy _25, copy _26, copy _28)"
    graph = {
        "bb0": ["_25 = copy ((_3 as Executed).0: types::Hash32);",
                "_26 = copy ((_3 as Executed).1: u64);",
                "_27 = move ((_3 as Executed).2: api::ExecOutcome);", "_28 = &_27;",
                call + " -> [return: bb1, unwind: bb30];"],
        "bb1": ["_10 = &mut ((*_1).13: std::vec::Vec<api::Action>);",
                "_0 = std::mem::take::<std::vec::Vec<Action>>(copy _10) -> [return: bb2, unwind: bb56];"],
        "bb2": ["return;"],
    }
    def run(graph):
        return mir.trace(graph, LAYOUT, "handle", "Executed", 9, [])
    assert run(graph) == [".invoke .executed [0, 1, 2]", ".take"]
    swapped = [s.replace("copy _25, copy _26", "copy _26, copy _25") for s in graph["bb0"]]
    assert run(graph | {"bb0": swapped}) == [".invoke .executed [1, 0, 2]", ".take"]
    invalid = [s.replace("_3 as Executed", "_3 as BlockApplied") for s in graph["bb0"]]
    with pytest.raises(ValueError):
        run(graph | {"bb0": invalid})
    with pytest.raises(ValueError):
        run(graph | {"bb1": ["return;"]})


def test_compiled_discriminant_switch_and_box_assertions_fail_closed():
    assert mir.jump("switchInt(move _9) -> [12: bb3, otherwise: bb4];", {"_9": 12}) == "bb3"
    with pytest.raises(ValueError):
        mir.jump("switchInt(move _9) -> [12: bb3, 12: bb1, otherwise: bb4];", {"_9": 12})
    graph = {"bb0": ["_76 = const true;",
                     'assert(copy _76, "null pointer dereference occurred") -> [success: bb2, unwind unreachable];'],
             "bb2": ["return;"]}
    with pytest.raises(ValueError):
        mir.trace(graph, LAYOUT, "handle", "BlockApplied", 12, [])

def test_event_dispatch_checks_even_unvisited_discriminants():
    graph = {"bb0": ["_9 = discriminant(_3);", "switchInt(move _9) -> [0: bb1, otherwise: bb2];"],
             "bb1": ["return;"], "bb2": ["unreachable;"]}
    mir.check_event_switch(graph, 1)
    with pytest.raises(ValueError):
        mir.check_event_switch(graph, 2)
    with pytest.raises(ValueError):
        mir.check_event_switch(graph | {"bb2": ["return;"]}, 1)
