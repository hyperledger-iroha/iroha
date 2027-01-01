"""Signing-trace MIR: regeneration, the Core::handle frame and rejection controls."""
import os
from pathlib import Path
import re
import sys

import pytest

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "scripts/formal"))
import sumeragi_signing_trace_mir as trace


@pytest.fixture(scope="module")
def trace_mir(request):
    path = os.environ.get("SUMERAGI_SIGNING_RETAINED_MIR")
    if path:
        return Path(path).read_text()
    return request.getfixturevalue("sumeragi_reducer_mir")


def test_compiled_program(trace_mir):
    trace.check_trace(trace_mir, trace.OUTPUT.read_text())


def test_frame_inventory(trace_mir):
    facts = trace.frame(trace_mir)
    assert facts["cuts"] == ["commit_height", "on_block_applied"]
    assert set(facts["dynamic"]) == trace.DYNAMIC_CALLEES
    assert ("request_authoring", "<dyn crypto::Crypto as crypto::Crypto>::hash_payload") in facts["dynamic"]
    assert {family for family, _ in facts["writers"].values()} == {
        "prepare", "vote", "timeout", "persist", "proposal", "advance", "learn"}


def mutate_item(mir, method, old, new, count=1):
    headers = list(re.finditer(r"^fn [^\n]*<impl at crates/iroha_sumeragi/src/machine/"
                               r"[^\n]+>::" + re.escape(method) + r"\(", mir, re.M))
    assert len(headers) == 1, method
    start = headers[0].start()
    end = mir.index("\n}", start) + 2
    body = mir[start:end]
    assert body.count(old) == count, (method, old)
    return mir[:start] + body.replace(old, new) + mir[end:]


def swap_rows(mir, method, first, second):
    """Exchange two complete rows inside one block (a reordering)."""
    marker = "\0"
    mir = mutate_item(mir, method, first, marker)
    mir = mutate_item(mir, method, second, first)
    return mutate_item(mir, method, marker, second)


MUTATIONS = {
    # A comparison in the lock decision: the raise becomes a non-strict raise.
    "lock comparison": lambda m: mutate_item(
        m, "on_qc::{closure#3}", "_0 = Gt(move _3, move _4);", "_0 = Ge(move _3, move _4);"),
    # The height guard compares with a different relation.
    "height comparison": lambda m: mutate_item(
        m, "on_qc", "_14 = Ne(move _15, move _16);", "_14 = Lt(move _15, move _16);"),
    # Drop the lock store on the normal path.
    "drop lock store": lambda m: mutate_item(
        m, "on_qc", "        ((*_1).56: std::option::Option<message::Qc>) = move _64;\n"
                    "        _67 = Core::prune_bodies", "        _67 = Core::prune_bodies"),
    # Drop the Mine reset in advance_to.
    "drop Mine reset": lambda m: mutate_item(
        m, "advance_to", "        ((*_1).40: machine::Mine) = move _9;\n"
        "        drop((_12.3: std::option::Option<message::TimeoutVote>)) -> [return: bb10",
        "        drop((_12.3: std::option::Option<message::TimeoutVote>)) -> [return: bb10"),
    # Reorder the verification and the cheap rejection reads of on_qc.
    "reorder calls": lambda m: swap_rows(
        m, "on_qc", "_26 = &_2;", "_33 = &(*_1);"),
    # An unknown block in the pinned prefix.
    "unknown block": lambda m: mutate_item(
        m, "on_qc", "    bb91: {\n        goto -> bb80;\n    }",
        "    bb91: {\n        goto -> bb80;\n    }\n\n    bb999: {\n        return;\n    }"),
    # A new signer write in a frame function (raise_stage writes the timeout fence).
    "new frame writer": lambda m: mutate_item(
        m, "raise_stage", "    bb0: {\n", "    bb0: {\n        ((*_1).33: std::option::Option<u64>) = const std::option::Option::<u64>::None;\n"),
    # A new trait-object callee reached from handle.
    "new dynamic callee": lambda m: mutate_item(
        m, "route", "_4 = copy ((*_1).35: u8);", "_4 = copy ((*_1).35: u8);\n        _99 = <dyn Fn() as Fn<()>>::call(copy _98, const ()) -> [return: bb1, unwind continue];"),
    # Even a previously reviewed trait method is forbidden at the hashing site.
    "wrong authoring method": lambda m: mutate_item(
        m, "request_authoring", "<dyn crypto::Crypto as crypto::Crypto>::hash_payload(",
        "<dyn crypto::Crypto as crypto::Crypto>::verify("),
    # advance_to proposes unconditionally.
    "unconditional propose": lambda m: mutate_item(
        m, "advance_to", "switchInt(copy _3) -> [0: bb30, otherwise: bb29];", "goto -> bb29;"),
    # A Core reference escapes into a non-Core function.
    "Core escape": lambda m: mutate_item(
        m, "route", "_4 = copy ((*_1).35: u8);", "_4 = copy ((*_1).35: u8);\n        _99 = leak(copy _1) -> [return: bb1, unwind continue];"),
    # A pure helper inside a joined unit starts writing signer state through persist.
    "impure helper": lambda m: mutate_item(
        m, "build_timeout", "    bb1: {\n",
        "    bb1: {\n        _98 = Core::persist(copy _1) -> [return: bb1, unwind continue];\n"),
    # The cached verifier before the lock store starts writing signer state.
    "impure verifier": lambda m: mutate_item(
        m, "verify_qc_cached", "    bb0: {\n",
        "    bb0: {\n        _98 = Core::persist(copy _1) -> [return: bb0, unwind continue];\n"),
}


@pytest.mark.parametrize("name", sorted(MUTATIONS))
def test_check_rejects_mir_change(trace_mir, monkeypatch, name):
    mutated = MUTATIONS[name](trace_mir)
    assert mutated != trace_mir
    trace.frame.cache_clear()
    trace.lock_checked.cache_clear()
    trace._functions.cache_clear()
    monkeypatch.setattr(trace.reader, "compile_mir", lambda: mutated)
    with pytest.raises(SystemExit) as stop:
        trace.main(["--check"])
    assert stop.value.code == 1
    trace.frame.cache_clear()
    trace.lock_checked.cache_clear()
    trace._functions.cache_clear()
