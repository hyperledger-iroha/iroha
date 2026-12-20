"""MIR controls for action ownership, durable watermarks and FIFO iteration."""

import sys
from pathlib import Path

import pytest

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "scripts/formal"))
import sumeragi_commit_route_ir as gate


def test_release_requires_the_returned_watermark():
    graph = {
        "bb0": ["_4 = PersistQueue::done(copy _1, copy _2) -> [return: bb1, unwind continue];"],
        "bb1": ["_5 = barrier::Barrier::release(copy _3, copy _4) -> [return: bb2, unwind continue];"],
        "bb2": ["return;"],
    }
    leaves = {
        ("PersistQueue::done", "writer", "seq"): ("watermark", "done"),
        ("barrier::Barrier::release", "barrier", "watermark"): ("batch", "release"),
    }
    args = ["writer", "seq", "barrier"]
    assert gate.observe(graph, args, {}, leaves)[0] == ["done", "release"]
    graph["bb1"][0] = graph["bb1"][0].replace("copy _4", "copy _2")
    with pytest.raises(gate.Unsupported):
        gate.observe(graph, args, {}, leaves)


def test_prepare_ack_uses_both_reported_sequence_and_returned_watermark():
    graph = {
        "bb0": ["_5 = PersistQueue::done(copy _2, copy _3) -> [return: bb1, unwind continue];"],
        "bb1": ["_6 = driver::Kernel::acknowledge_dispatched_prepare(copy _1, copy _3, copy _5)"
                " -> [return: bb2, unwind continue];"],
        "bb2": ["return;"],
    }
    leaves = {
        ("PersistQueue::done", "writer", "reported"): ("watermark", "done"),
        ("driver::Kernel::acknowledge_dispatched_prepare", "kernel", "reported", "watermark"):
            (None, "ack prepare"),
    }
    args = ["kernel", "writer", "reported"]
    assert gate.observe(graph, args, {}, leaves)[0] == ["done", "ack prepare"]
    for src, dst in [("copy _5", "copy _3"), ("copy _3", "copy _5")]:
        changed = graph | {"bb1": [graph["bb1"][0].replace(src, dst)]}
        with pytest.raises(gate.Unsupported):
            gate.observe(changed, args, {}, leaves)


def test_commit_preserves_body_and_qc_in_the_same_arc():
    # Use the same value representation as the production commit path.
    graph = {
        "bb0": [
            "_4 = exec::Commit { block: move _2, qc: move _3 };",
            "_5 = Arc::new(move _4) -> [return: bb1, unwind continue];",
        ],
        "bb1": ["_6 = VecDeque::push_back(copy _1, move _5) -> [return: bb2, unwind continue];"],
        "bb2": ["return;"],
    }
    leaves = {
        ("Arc::new", ("job", "body", "qc")): ("original arc", "new"),
        ("VecDeque::push_back", "fifo", "original arc"): (None, "append"),
    }
    args = ["fifo", "body", "qc"]
    assert gate.observe(graph, args, {}, leaves)[0] == ["new", "append"]
    for old, new in [("move _2", "move _3"), ("move _3", "move _2")]:
        mutated = {**graph, "bb0": [graph["bb0"][0].replace(old, new), graph["bb0"][1]]}
        with pytest.raises(gate.Unsupported):
            gate.observe(mutated, args, {}, leaves)
    graph["bb1"][0] = graph["bb1"][0].replace("push_back", "push_front")
    with pytest.raises(gate.Unsupported):
        gate.observe(graph, args, {}, leaves)


def test_iteration_proof_requires_the_same_iterator_and_fresh_element():
    next_call = f"<{gate.ITER} as Iterator>::next"
    graph = {
        "bb0": ["_4 = move _2;", "goto -> bb1;"],
        "bb1": ["_5 = &mut _4;", f"_6 = {next_call}(copy _5) -> [return: bb2, unwind continue];"],
        "bb2": ["_7 = discriminant(_6);", "switchInt(move _7) -> [1: bb3, otherwise: bb4];"],
        "bb3": [
            "_8 = move ((_6 as Some).0: Action);",
            "_9 = Kernel::effect(copy _1, copy _8) -> [return: bb5, unwind continue];",
        ],
        "bb4": ["return;"],
        "bb5": ["goto -> bb1;"],
    }
    args = ["kernel", "iterator"]
    leaves = {
        (next_call, "iterator"): (gate.some("head"), "next"),
        ("Kernel::effect", "kernel", "head"): (None, "effect"),
    }
    assert gate.observe(graph, args, {}, leaves, "repeat")[0] == ["next", "effect"]
    leaves[(next_call, "iterator")] = (gate.NONE, "next")
    assert gate.observe(graph, args, {}, leaves)[0] == ["next"]
    leaves[(next_call, "iterator")] = (gate.some("head"), "next")
    for bad in ["_4 = move _8;", "_4 = const false;"]:
        with pytest.raises(gate.Unsupported):
            gate.observe({**graph, "bb5": [bad, "goto -> bb1;"]}, args, {}, leaves, "repeat")
    # No temporary from an earlier iteration is available at this cut.
    graph["bb3"][1] = graph["bb3"][1].replace("copy _8", "copy _9")
    with pytest.raises(gate.Unsupported):
        gate.observe(graph, args, {}, leaves, "repeat")


def test_body_release_keeps_the_durable_watermark_across_the_effect_loop():
    next_call = f"<{gate.ITER} as Iterator>::next"
    graph = {
        "bb0": ["_4 = PersistQueue::done(copy _1, copy _2) -> [return: bb1, unwind continue];"],
        "bb1": ["_5 = &mut _3;", f"_6 = {next_call}(copy _5) -> [return: bb2, unwind continue];"],
        "bb2": ["_7 = discriminant(_6);", "switchInt(move _7) -> [1: bb3, otherwise: bb4];"],
        "bb3": [
            "_8 = move ((_6 as Some).0: Action);",
            "_9 = Kernel::effect(copy _1, copy _8) -> [return: bb5, unwind continue];",
        ],
        "bb4": ["_10 = Kernel::release_bodies(copy _1, copy _4) -> [return: bb6, unwind continue];"],
        "bb5": ["goto -> bb1;"],
        "bb6": ["return;"],
    }
    leaves = {
        ("PersistQueue::done", "kernel", "reported"): ("durable", "done"),
        (next_call, "batch"): (gate.NONE, "next"),
        ("Kernel::effect", "kernel", "effect"): (None, "effect"),
        ("Kernel::release_bodies", "kernel", "durable"): (None, "reclaim"),
    }
    args = ["kernel", "reported", "batch"]
    trace, _ = gate.observe(graph, args, {}, leaves, live_across_loop=("durable",))
    assert trace == ["done", "next", "reclaim"]
    wrong_seq = {**graph, "bb4": [graph["bb4"][0].replace("copy _4", "copy _2")]}
    with pytest.raises(gate.Unsupported):
        gate.observe(wrong_seq, args, {}, leaves, live_across_loop=("durable",))

    leaves[(next_call, "batch")] = (gate.some("effect"), "next")
    trace, _ = gate.observe(graph, args, {}, leaves, "repeat", ("durable",))
    assert trace == ["done", "next", "effect"]
    overwritten = {**graph, "bb5": ["_4 = const false;", "goto -> bb1;"]}
    with pytest.raises(gate.Unsupported, match="changed loop input"):
        gate.observe(overwritten, args, {}, leaves, "repeat", ("durable",))


@pytest.mark.parametrize(
    "bad",
    [
        ["return;"],
        ["_10 = &mut _4;", "goto -> bb1;"],
        ["_10 = move _5;", "goto -> bb1;"],
        ["goto -> bb5;"],
    ],
)
def test_unrelated_match_arms_cannot_skip_the_next_occurrence(bad):
    next_call = f"<{gate.ITER} as Iterator>::next"
    graph = {
        "bb1": ["_5 = &mut _4;", f"_6 = {next_call}(copy _5) -> [return: bb2, unwind continue];"],
        "bb2": ["_7 = discriminant(_6);", "switchInt(move _7) -> [1: bb3, 0: bb4, otherwise: bb6];"],
        "bb3": ["switchInt(move _8) -> [0: bb5, otherwise: bb1];"],
        "bb4": ["return;"],
        "bb5": ["goto -> bb1;"],
        "bb6": ["unreachable;"],
    }
    gate.check_loop(graph)
    graph["bb5"] = bad
    with pytest.raises(gate.Unsupported):
        gate.check_loop(graph)


def test_a_retained_emission_is_read_without_compiling(tmp_path, monkeypatch):
    retained = tmp_path / "node.mir"
    monkeypatch.setattr(gate, "compile_library", lambda *_: pytest.fail("compiled despite --mir"))
    monkeypatch.setattr(gate, "program", lambda path: f"program of {path}")
    assert gate.current_program(retained) == f"program of {retained}"


def test_without_a_retained_emission_the_node_library_is_compiled(monkeypatch):
    compiled = []
    monkeypatch.setattr(gate, "compile_library", lambda package, output: compiled.append(package))
    monkeypatch.setattr(gate, "program", lambda path: "fresh")
    assert gate.current_program(None) == "fresh"
    assert compiled == ["iroha_core"]
