"""Regenerate the compiled own-proposal path and exercise its MIR trust boundary."""

import importlib
import os
from pathlib import Path

import pytest


@pytest.fixture
def gate(monkeypatch):
    monkeypatch.syspath_prepend(str(Path(__file__).resolve().parents[2] / "scripts/formal"))
    return importlib.import_module("sumeragi_own_proposal_mir")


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


ELIGIBLE = "::leader_eligible(_1: &Core)"
ELIGIBLE_TIMEOUT = "::leader_eligible::{closure#2}(_1:"
PROPOSE = "::propose(_1: &mut Core) -> ()"
PROPOSE_NEXT = "::propose::{closure#0}(_1:"
PROPOSE_LOCK = "::propose::{closure#1}(_1:"
REPROPOSE = "::try_repropose(_1: &mut Core)"
AUTHORING = "::request_authoring(_1: &mut Core,"
AUTHORED = "::on_payload_authored(_1: &mut Core, _2: u64, _3: AvailableBody)"
SEND = "::send_proposal(_1: &mut Core, _2: Me, _3: AvailableBody, _4: std::option::Option<TimeoutCert>, _5: std::option::Option<Box<TimeoutCert>>)"
RESEND_MATCH = "::resend_recorded_proposal::{closure#1}(_1:"
ON_STATUS = "::on_status(_1: &mut Core, _2: &types::PublicKey, _3: Status)"
RESTORE = "::restore_round(_1: &mut Core, _2: SafetyRecord)"
PUT_BODY = "::put_body(_1: &mut Core, _2: Hash32, _3: AvailableBody)"


def test_regenerates(gate, reducer_mir):
    assert gate.generate(reducer_mir) == gate.OUTPUT.read_text(encoding="utf-8")


def test_check_passes(gate, reducer_mir, monkeypatch):
    monkeypatch.setattr(gate.reader, "compile_mir", lambda: reducer_mir)
    assert gate.main(["--check"]) == 0


@pytest.mark.parametrize(("header", "old", "new", "lean"), [
    # A non-leader would be eligible.
    (ELIGIBLE, "_14 = Eq(move _15, move _17)", "_14 = Ne(move _15, move _17)", "(i.leader != me.index)"),
    # A node that timed out of the view would still lead it.
    (ELIGIBLE_TIMEOUT, "_0 = Lt(copy _2, move _3)", "_0 = Le(copy _2, move _3)", "decide (t ≤ i.view)"),
    # The MS1 mutation constant: a recorded proposal no longer blocks a new one.
    (ELIGIBLE, "    bb15: {\n        _13 = const false;", "    bb15: {\n        _13 = const true;",
     "def recordedAllowed : Bool := true"),
    # The view-zero arm would run above view zero.
    (PROPOSE, "_6 = Eq(move _7, const 0_u64)", "_6 = Ne(move _7, const 0_u64)", "if i.view != 0 then .schedule"),
    # A TC two views back would justify the proposal.
    (PROPOSE_NEXT, "checked_add(move _5, const 1_u64)", "checked_add(move _5, const 2_u64)",
     "def proposeNext (tc : TcHead) (view : UInt64) : Bool := checkedAdd tc.view 2"),
    # The MS10a mutation constant: the TC's PrepareQC is ignored.
    (PROPOSE_LOCK, "_0 = Not(const false)", "_0 = Not(const true)", "def ignoreLock : Bool := true"),
    (REPROPOSE, "checked_add(move _17, const 1_u64)", "checked_add(move _17, const 2_u64)",
     "def reproposeNext (tc : TcHead) (view : UInt64) : Bool := checkedAdd tc.view 2"),
    (AUTHORING, "_11 = Eq(move _12, const 0_u64)", "_11 = Ne(move _12, const 0_u64)", "if i.view != 0 then some none"),
    # A template authored at another view would be proposed.
    (AUTHORED, "_48 = Ne(move _49, move _50)", "_48 = Eq(move _49, move _50)", "(i.originView == i.view)"),
    # The own proposal would replace a held proposal.
    (SEND, "_144 = std::option::Option::<machine::Held>::is_none(move _145)",
     "_144 = std::option::Option::<machine::Held>::is_some(move _145)", "if Option.isSome i.held then"),
    # A record of another view would be re-sent.
    (RESEND_MATCH, "_3 = Eq(move _4, move _5)", "_3 = Ne(move _4, move _5)", "(r.view != i.view)"),
])
def test_changed_comparison_reaches_lean(gate, reducer_mir, header, old, new, lean):
    # The unmutated program is the committed output (`test_regenerates`).
    assert lean not in gate.OUTPUT.read_text(encoding="utf-8")
    assert lean in gate.generate(replace_in_item(reducer_mir, header, old, new))


@pytest.mark.parametrize(("header", "old", "new"), [
    # A fresh build although the TC carries a PrepareQC.
    (PROPOSE, "switchInt(move _23) -> [0: bb13, 1: bb14, otherwise: bb12];",
     "switchInt(move _23) -> [0: bb13, 1: bb13, otherwise: bb12];"),
    # The TC filter is skipped above view zero.
    (PROPOSE, "switchInt(move _6) -> [0: bb5, otherwise: bb4];", "switchInt(move _6) -> [0: bb5, otherwise: bb5];"),
    # The re-proposal carries no TC.
    (PROPOSE, "_32 = std::option::Option::<TimeoutCert>::Some(move _33);",
     "_32 = std::option::Option::<TimeoutCert>::None;"),
    # try_repropose proposes whatever the TC's view.
    (REPROPOSE, "switchInt(move _14) -> [0: bb11, otherwise: bb10];",
     "switchInt(move _14) -> [0: bb10, otherwise: bb10];"),
    # request_authoring stores the TC whatever its view.
    (AUTHORING, "switchInt(move _18) -> [0: bb7, otherwise: bb11];",
     "switchInt(move _18) -> [0: bb11, otherwise: bb11];"),
    # on_payload_authored proposes a template authored at another view.
    (AUTHORED, "switchInt(move _48) -> [0: bb26, otherwise: bb63];",
     "switchInt(move _48) -> [0: bb26, otherwise: bb26];"),
    # An unready admission must return to the builder before reservation.
    (AUTHORED, "ProposalAdmission::defer_reservation(move _75)", "ProposalAdmission::other(move _75)"),
    (AUTHORED, "switchInt(move _74) -> [0: bb47, otherwise: bb42];",
     "switchInt(move _74) -> [0: bb47, otherwise: bb47];"),
    (AUTHORED, "<u64 as std::cmp::Ord>::min(copy _76, move _78)",
     "<u64 as std::cmp::Ord>::max(copy _76, move _78)"),
    (AUTHORED, "saturating_add(move _82, copy _77)", "saturating_add(move _82, copy _76)"),
    (AUTHORED, "Build::IdleWait { req: copy _2, until: move _81 }",
     "Build::IdleWait { req: copy _2, until: copy _82 }"),
    # Both the authoring condition and the transmitted exclusion are pinned.
    ("::on_payload_authored::{closure#2}(_1:", "permits_fresh_with(copy _4, move _3)",
     "permits_fresh_with(move _3, copy _4)"),
    (SEND, "exclusion: move _118", "exclusion: move _117"),
    # send_proposal accepts its own proposal over a held one.
    (SEND, "switchInt(move _144) -> [0: bb70, otherwise: bb69];",
     "switchInt(move _144) -> [0: bb69, otherwise: bb69];"),
    # accept_proposal is called as for a received proposal.
    (SEND, "_147 = std::option::Option::<&types::PublicKey>::None;", "_147 = std::option::Option::<&types::PublicKey>::Some(copy _2);"),
])
def test_check_rejects_changed_semantics(gate, reducer_mir, monkeypatch, header, old, new):
    mutated = replace_in_item(reducer_mir, header, old, new)
    with pytest.raises(gate.Unsupported):
        gate.generate(mutated)
    monkeypatch.setattr(gate.reader, "compile_mir", lambda: mutated)
    assert gate.main(["--check"]) == 1


@pytest.mark.parametrize(("header", "old", "new"), [
    # An unknown block.
    (PROPOSE, "    bb0: {", "    bb900: {\n        return;\n    }\n\n    bb0: {"),
    # A new writer of Core.high_tc in another handler.
    (ON_STATUS, "    bb0: {\n", "    bb0: {\n        _98 = &mut ((*_1).57: std::option::Option<message::TimeoutCert>);\n"),
    # A whole store of the Core.
    (ON_STATUS, "    bb0: {\n", "    bb0: {\n        (*_1) = move _98;\n"),
    # A new writer of the record's proposal.
    (RESTORE, "    bb0: {\n",
     "    bb0: {\n        (_2.5: std::option::Option<safety::RecordedProposal>) = const Option::<RecordedProposal>::None;\n"),
    # Only the live proposal type can supply the leader's held-proposal check.
    (SEND, "Option::<machine::Held>::is_none", "Option::<Held>::is_none"),
    (SEND, "Option::<machine::Held>::is_none", "Option::<predecessor::Held>::is_none"),
    # The predecessor cleanup path must retain its own audited proposal drop.
    ("fn give_back(", "drop((_8.5: std::option::Option<safety::RecordedProposal>)) -> [return: bb90, unwind terminate(cleanup)];",
     "goto -> bb90;"),
    ("fn give_back(", "drop((_8.5: std::option::Option<safety::RecordedProposal>)) -> [return: bb113, unwind terminate(cleanup)];",
     "goto -> bb113;"),
    # A function between the decision and accept_proposal writes Core.view.
    (PUT_BODY, "    bb0: {\n", "    bb0: {\n        ((*_1).21: u64) = const 7_u64;\n"),
    # A function between the decision and accept_proposal mutably borrows Core.high_tc.
    (PUT_BODY, "    bb0: {\n", "    bb0: {\n        _99 = &mut ((*_1).57: std::option::Option<message::TimeoutCert>);\n"),
])
def test_unknown_shapes_and_writers_are_unsupported(gate, reducer_mir, header, old, new):
    mutated = replace_in_item(reducer_mir, header, old, new)
    with pytest.raises(gate.Unsupported):
        gate.generate(mutated)


@pytest.mark.parametrize("call", [
    # A new path to send_proposal.
    "propose::<impl Core>::send_proposal(copy _1, copy _96, move _95, move _94)",
    # A new accept_proposal caller.
    "proposal::<impl Core>::accept_proposal(copy _1, move _96, move _95, copy _94, copy _93)",
    # A new fresh-build request.
    "propose::<impl Core>::request_authoring(copy _1, copy _96, move _95, copy _94)",
])
def test_unclassified_call_is_unsupported(gate, reducer_mir, call):
    mutated = replace_in_item(reducer_mir, ON_STATUS, "    bb0: {\n",
                              f"    bb0: {{\n        _97 = {call} -> [return: bb1, unwind continue];\n    }}\n\n    bb902: {{\n")
    with pytest.raises(gate.Unsupported):
        gate.generate(mutated)


def test_frame_rejects_a_forbidden_callee(gate, reducer_mir):
    # put_body runs between the decision and accept_proposal; a view change there breaks the frame.
    mutated = replace_in_item(reducer_mir, PUT_BODY, "    bb0: {\n",
                              "    bb0: {\n        _97 = round::<impl Core>::reset_view(copy _1) -> [return: bb1, unwind continue];\n    }\n\n    bb903: {\n")
    with pytest.raises(gate.Unsupported):
        gate.frame(mutated)


def test_outgoing_clone_preserves_proposal_signature(gate, reducer_mir):
    mutated = replace_in_item(reducer_mir, "::clone(_1: &message::Proposal)", "sig: move _16", "sig: move _14")
    with pytest.raises(gate.Unsupported, match="proposal clone"):
        gate.generate(mutated)


LAYOUTS = {
    "Core": {"safety": 32, "build": 42, "fresh_build": 43, "high_pqc": 56, "high_tc": 57, "proposal": 34},
    "FreshBuild": {"context": 0, "payload": 1, "admission": 2, "authoring": 3},
    "SafetyRecord": {"proposal": 5},
}


@pytest.fixture
def layout(gate, monkeypatch):
    monkeypatch.setattr(gate.common, "layout", lambda mir, typ: LAYOUTS[typ])
    monkeypatch.setattr(gate.learn, "call_sites", lambda mir: [])


def one_statement(statement):
    params = ("_1: &mut Core, _2: &mut FreshBuild, _3: SafetyRecord, _4: *mut SafetyRecord, "
              "_5: [FreshBuild; 2], _6: Slots, _7: &mut std::option::Option<FreshBuild>")
    return (f"fn handler({params}) -> () {{\n    let mut _8: usize;\n\n"
            f"    bb0: {{\n        {statement}\n        return;\n    }}\n}}\n")


FRESH = "((*_1).43: std::option::Option<machine::FreshBuild>)"
INNER = f"(({FRESH} as Some).0: machine::FreshBuild)"
RECORD = "((((*_1).32: std::option::Option<safety::SafetyRecord>) as Some).0: safety::SafetyRecord)"
PROPOSAL = "5: std::option::Option<safety::RecordedProposal>"


@pytest.mark.parametrize(("statement", "rows"), [
    (f"{FRESH} = move _8;", ["handler | Core.fresh_build = move _;"]),
    (f"_8 = &mut {FRESH};", ["handler | _ = &mut Core.fresh_build;"]),
    ("((*_2).3: bool) = const true;", ["handler | FreshBuild.authoring = const true;"]),
    (f"(_3.{PROPOSAL}) = move _8;", ["handler | SafetyRecord.proposal = move _;"]),
    # A record behind a raw pointer is the same record.
    (f"((*_4).{PROPOSAL}) = move _8;", ["handler | SafetyRecord.proposal = move _;"]),
    (f"_8 = copy ({INNER}.3: bool);", []),
    (f"_8 = &({RECORD}.{PROPOSAL});", []),
    # The same field number of another type.
    ("((*_2).2: std::option::Option<Admission>) = move _8;", []),
])
def test_field_scan_lists_direct_writes_and_skips_reads(gate, layout, statement, rows):
    assert gate.state_writers(one_statement(statement)) == rows


@pytest.mark.parametrize("statement", [
    f"({INNER}.3: bool) = const true;",
    f"{INNER} = move _8;",
    f"_8 = &mut ({INNER}.3: bool);",
    f"_8 = &mut {INNER};",
    f"({RECORD}.{PROPOSAL}) = move _8;",
    f"drop({RECORD}) -> [return: bb1, unwind: bb2];",
    "((*(_8.0: &mut machine::Core)).42: std::option::Option<u64>) = move _8;",
    "(_5[_8].3: bool) = const true;",
    # The element type of a Slots value is unknown, and field 3 may be `authoring`.
    "(_6[_8].3: bool) = const true;",
    "discriminant(((*_1).42: std::option::Option<u64>)) = 0;",
])
def test_field_scan_refuses_nested_and_unknown_projections(gate, layout, statement):
    with pytest.raises(gate.Unsupported, match="nested projection|unknown use"):
        gate.state_writers(one_statement(statement))


@pytest.mark.parametrize("statement", [
    "(*_1) = move _8;",
    "(*_7) = move _8;",
    f"{INNER} = move _8;",
    "(*(_8.0: &mut machine::Core)) = move _8;",
    "(_8.1: machine::Core) = move _8;",
])
def test_whole_stores_are_refused_through_any_projection(gate, layout, statement):
    with pytest.raises(gate.Unsupported, match="whole store"):
        gate.high_tc_writers(one_statement(statement))
    # A field of type Option<FreshBuild> is a row of `state_writers` instead.
    assert gate.high_tc_writers(one_statement(f"{FRESH} = move _8;")) == []
