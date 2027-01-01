"""Regenerate the compiled build state machine and block store and exercise their MIR trust boundary."""

import importlib
import os
from pathlib import Path

import pytest


@pytest.fixture
def gate(monkeypatch):
    monkeypatch.syspath_prepend(str(Path(__file__).resolve().parents[2] / "scripts/formal"))
    return importlib.import_module("sumeragi_build_state_mir")


@pytest.fixture
def reducer_mir(request):
    """The pinned reducer MIR: a retained file named by `SUMERAGI_REDUCER_MIR`, or a fresh compile."""
    retained = os.environ.get("SUMERAGI_REDUCER_MIR")
    if retained:
        return Path(retained).read_text(encoding="utf-8")
    return request.getfixturevalue("sumeragi_reducer_mir")


def replace_in_item(mir, header, old, new):
    """Require one mutation at one instruction in the named function or constant."""
    items = [line for line in mir.splitlines()
             if line.startswith(("fn ", "const ")) and header in line]
    assert len(items) == 1, (header, items)
    start = mir.index(items[0] + "\n")
    end = mir.index("\n}\n", start) + 2
    body = mir[start:end]
    assert body.count(old) == 1, (header, old)
    return mir[:start] + body.replace(old, new) + mir[end:]


AIM = "::aim_proposal(_1: &mut Core, _2: u64, _3: u64, _4: u64) -> ()"
REQUEST = "::request_build(_1: &mut Core) -> ()"
TICK = "::build_tick(_1: &mut Core) -> ()"
WAIT = "::wait_for_work(_1: &mut Core, _2: u64, _3: bool, _4: bool) -> ()"
BUILT = "::on_payload_built(_1: &mut Core, _2: u64, _3: std::option::Option<BuiltPayload>) -> ()"
WITNESS = "::on_control_witness_built(_1: &mut Core, _2: u64,"
READY = "::on_payload_ready(_1: &mut Core, _2: u64) -> ()"
RESET = "::reset_view(_1: &mut Core) -> ()"
RETRY = "::retry_excluded_high(_1: &mut Core, _2: Hash32)"
RESTORE = "::restore_round(_1: &mut Core, _2: SafetyRecord) -> ()"
ENTER = "::enter_height(_1: &mut Core, _2: u64, _3: bool) -> ()"
ADVANCE = "::advance_to(_1: &mut Core, _2: u64, _3: bool) -> ()"
PUT_BODY = "::put_body(_1: &mut Core, _2: Hash32, _3: AvailableBody) -> ()"
WANTED = "::wanted_body_hash(_1: &Core, _2: &AvailableBody)"
BLANK = "::blank(_1: LocalParams, _2: Init,"
MATCHES_TIP = "::record_matches_tip(_1: &Core, _2: &SafetyRecord) -> bool"
ON_STATUS = "::on_status(_1: &mut Core, _2: &types::PublicKey, _3: Status)"


def test_regenerates(gate, reducer_mir):
    assert gate.generate(reducer_mir) == gate.OUTPUT.read_text(encoding="utf-8")


def test_check_passes(gate, reducer_mir, monkeypatch):
    monkeypatch.setattr(gate.reader, "compile_mir", lambda: reducer_mir)
    assert gate.main(["--check"]) == 0


@pytest.mark.parametrize(("header", "old", "new", "lean"), [
    # Retiming must name the next height, including at the u64 boundary.
    (AIM, "const 1_u64", "const 2_u64", "checkedAdd i.tipHeight 2 != some i.height"),
    (AIM, ">::ne(", ">::eq(", "checkedAdd i.tipHeight 1 == some i.height"),
    # A retry at the exact deadline is eligible only with the right checked witness and body.
    (RETRY, "_7 = Ge(move _8, move _9)", "_7 = Gt(move _8, move _9)", "i.now.toNat > min"),
    ("::retry_excluded_high::{closure#0}(_1:", ">::eq(move _4, move _7)", ">::ne(move _4, move _7)",
     "tc.view.toNat + 1 != s.view.toNat"),
    ("::retry_excluded_high::{closure#0}::{closure#0}(_1:", ">::eq(move _3, copy _4)", ">::ne(move _3, copy _4)",
     "q.fields.value.blockHash != i.hash"),
    # A Scheduled build would wait one tick past its due time.
    (TICK, "_5 = Ge(move _6, move _7)", "_5 = Gt(move _6, move _7)", "decide (i.now > due)"),
    # Only an infinite deadline would expire.
    (TICK, "_14 = Ne(move _15, const core::num::<impl u64>::MAX)",
     "_14 = Eq(move _15, const core::num::<impl u64>::MAX)", "(deadline == u64Max)"),
    # An expired deadline would be treated as an oversized payload.
    (TICK, "wait_for_work(copy _1, copy _8, copy _12, const false)",
     "wait_for_work(copy _1, copy _8, copy _12, const true)", "waitForWork req ready true i.request i.wake s"),
    # A new request would start ready.
    (REQUEST, "deadline: move _34, ready: const false }", "deadline: move _34, ready: const true }",
     "build := .requested r.req r.deadline true"),
    # on_payload_built would act on another request's payload.
    (BUILT, "_12 = Ne(copy _2, copy _5)", "_12 = Eq(copy _2, copy _5)", "if i.req == r then s else"),
    (WITNESS, "_12 = Ne(copy _2, copy _6)", "_12 = Eq(copy _2, copy _6)", "!(i.req == r)"),
    # on_payload_ready would not mark the build ready.
    (READY, "(*_12) = const true;", "(*_12) = const false;", ".requested r deadline false } else s"),
    # A record resuming at the current view would write it.
    (RESTORE, "_44 = Gt(copy _31, move _45)", "_44 = Ge(copy _31, move _45)", "decide (r.resume ≥ s.view)"),
])
def test_changed_comparison_reaches_lean(gate, reducer_mir, header, old, new, lean):
    # The unmutated program is the committed output (`test_regenerates`).
    assert lean not in gate.OUTPUT.read_text(encoding="utf-8")
    actual, ops = gate.extracted(replace_in_item(reducer_mir, header, old, new))
    assert lean in gate.render(ops, actual, "Le")


@pytest.mark.parametrize(("header", "old", "new"), [
    # A hint must use the pacemaker's due time and preserve the scheduled state.
    (AIM, "Option::<u64>::Some(copy _3)", "Option::<u64>::Some(copy _2)"),
    (AIM, "switchInt(move _17) -> [0: bb8, otherwise: bb14];", "goto -> bb8;"),
    (AIM, "switchInt(move _19) -> [1: bb10, otherwise: bb9];",
     "switchInt(move _19) -> [2: bb10, otherwise: bb9];"),
    (AIM, "::propose_time(", "::pace("),
    (AIM, "Build::Scheduled(copy _20)", "Build::Scheduled(copy _2)"),
    # Retry must compare with Idle, use the actual local fetch delay and call the TC verifier.
    ("::retry_excluded_high::promoted[0]: &Build", "_1 = Build::Idle;", "_1 = Build::Scheduled(const 0_u64);"),
    (RETRY, "api::LocalParams).7: u64", "api::LocalParams).6: u64"),
    (RETRY, "let mut _18: &types::Hash32;", "let mut _18: &u64;"),
    (RETRY, "switchInt(move _12) -> [0: bb9, otherwise: bb8]", "switchInt(move _12) -> [0: bb8, otherwise: bb8]"),
    ("::retry_excluded_high::{closure#0}::{closure#1}(_1:", "permits_fresh_with(copy _3, copy _2)",
     "permits_fresh_with(copy _3, copy _3)"),
    # request_build requests a build although the leader is not eligible.
    (REQUEST, "switchInt(move _2) -> [0: bb3, otherwise: bb4];", "switchInt(move _2) -> [0: bb4, otherwise: bb4];"),
    # wait_for_work requests a build for an oversized payload.
    (WAIT, "switchInt(copy _4) -> [0: bb4, otherwise: bb5];", "switchInt(copy _4) -> [0: bb5, otherwise: bb4];"),
    # on_control_witness_built calls request_authoring for another request.
    (WITNESS, "switchInt(move _12) -> [0: bb5, otherwise: bb14];",
     "switchInt(move _12) -> [0: bb5, otherwise: bb5];"),
    # on_payload_built keeps the deadline of an admitted payload.
    (BUILT, "deadline: const core::num::<impl u64>::MAX", "deadline: copy _2"),
    # reset_view leaves a build state behind.
    (RESET, "_11 = Build::Idle;", "_11 = Build::Scheduled(const 0_u64);"),
    # put_body stores a body under a key other than its argument.
    (PUT_BODY, "insert(move _16, copy _2, move _17)", "insert(move _16, copy _18, move _17)"),
    # on_body would store a body under a hash it did not compute.
    (WANTED, "_0 = std::option::Option::<Hash32>::Some(copy _3);", "_0 = std::option::Option::<Hash32>::Some(copy _4);"),
    # enter_height changes the view without reset_view.
    (ENTER, "_46 = round::<impl Core>::reset_view(copy _1) -> [return: bb23, unwind: bb90];", "goto -> bb23;"),
    # advance_to changes the view without reset_view (the reused view-invariant check).
    (ADVANCE, "_7 = round::<impl Core>::reset_view(copy _1) -> [return: bb3, unwind continue];", "goto -> bb3;"),
])
def test_check_rejects_changed_semantics(gate, reducer_mir, monkeypatch, header, old, new):
    mutated = replace_in_item(reducer_mir, header, old, new)
    with pytest.raises(gate.Unsupported):
        gate.generate(mutated)
    monkeypatch.setattr(gate.reader, "compile_mir", lambda: mutated)
    assert gate.main(["--check"]) == 1


@pytest.mark.parametrize("row", [
    # A new writer of Core.build.
    "_98 = &mut ((*_1).42: machine::Build);",
    # A new writer of Core.fresh_build.
    "_98 = &mut ((*_1).43: std::option::Option<machine::FreshBuild>);",
    # A new writer of Core.blocks.
    "_98 = &mut ((*_1).61: std::collections::BTreeMap<types::Hash32, availability::artifact::custody::AvailableBody>);",
    # A new writer of Core.crypto (the hash function would change).
    "_98 = &mut ((*_1).1: std::boxed::Box<dyn crypto::Crypto>);",
    # A new writer of Core.view.
    "((*_1).21: u64) = const 7_u64;",
])
def test_unlisted_writer_is_unsupported(gate, reducer_mir, row):
    mutated = replace_in_item(reducer_mir, ON_STATUS, "    bb0: {\n", f"    bb0: {{\n        {row}\n")
    with pytest.raises(gate.Unsupported):
        gate.writers(mutated)


@pytest.mark.parametrize(("header", "old", "new"), [
    # Core::blank starts with a scheduled build.
    (BLANK, "_100 = Build::Idle;", "_100 = Build::Scheduled(const 0_u64);"),
    # A second Core aggregate.
    (ON_STATUS, "    bb0: {\n", "    bb0: {\n        (*_1) = Core { view: const 0_u64 };\n"),
])
def test_changed_blank_is_unsupported(gate, reducer_mir, header, old, new):
    with pytest.raises(gate.Unsupported):
        gate.blank(replace_in_item(reducer_mir, header, old, new))


@pytest.mark.parametrize("call", [
    # A new request_build call site (outside its inlined callers).
    "propose::<impl Core>::request_build(copy _1)",
    "propose::<impl Core>::wait_for_work(copy _1, copy _96, copy _95, copy _94)",
    "round::<impl Core>::reset_view(copy _1)",
    "restart::<impl Core>::restore_round(copy _1, move _96)",
    # A third insertion into Core.blocks, under a key from the message.
    "proposal::<impl Core>::put_body(copy _1, copy _96, move _95)",
])
def test_unclassified_call_is_unsupported(gate, reducer_mir, call):
    mutated = replace_in_item(reducer_mir, ON_STATUS, "    bb0: {\n",
                              f"    bb0: {{\n        _97 = {call} -> [return: bb1, unwind continue];\n    }}\n\n    bb902: {{\n")
    with pytest.raises(gate.Unsupported, match="call sites"):
        gate.calls(mutated)


def test_restore_region_callee_reaching_a_model_is_unsupported(gate, reducer_mir):
    # record_matches_tip runs before restore_round's view write; a view change there splits the step
    # (enter_height also calls it, so the reach check rejects it first).
    mutated = replace_in_item(reducer_mir, MATCHES_TIP, "    bb0: {\n",
                              "    bb0: {\n        _97 = timeout::<impl Core>::advance_to(copy _1, copy _96, const false)"
                              " -> [return: bb1, unwind continue];\n    }\n\n    bb903: {\n")
    with pytest.raises(gate.Unsupported, match="reaches modeled"):
        gate.calls(mutated)


def test_restore_region_rejects_an_unreviewed_callee(gate, reducer_mir):
    # A new Core call between restore_round's high_tc write and its view write.
    mutated = replace_in_item(reducer_mir, RESTORE, "    bb0: {\n",
                              "    bb0: {\n        _97 = Core::prune_bodies(copy _1) -> [return: bb1, unwind continue];"
                              "\n    }\n\n    bb903: {\n")
    with pytest.raises(gate.Unsupported, match="region calls"):
        gate.calls(mutated)


def test_enter_height_dominance(gate, reducer_mir):
    # A path from enter_height's entry to its propose call that skips the resets.
    mutated = replace_in_item(reducer_mir, ENTER, "((*_1).19: bool) = const true;\n        goto -> bb78;",
                              "((*_1).19: bool) = const true;\n        goto -> bb71;")
    with pytest.raises(gate.Unsupported, match="around"):
        gate.calls(mutated)
