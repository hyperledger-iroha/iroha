"""Signing MIR regeneration, rejection controls and the direct-writer inventory."""
import os
from pathlib import Path
import re
import sys

import pytest

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "scripts/formal"))
import sumeragi_signing_mir as signing


@pytest.fixture(scope="module")
def signing_mir(request):
    path = os.environ.get("SUMERAGI_SIGNING_RETAINED_MIR")
    if path:
        return Path(path).read_text()
    return request.getfixturevalue("sumeragi_reducer_mir")


def test_compiled_program(signing_mir):
    signing.check_signing(signing_mir, signing.OUTPUT.read_text())


def mutate_item(mir, method, old, new):
    headers = list(re.finditer(r"^fn [^\n]*<impl at crates/iroha_sumeragi/src/machine/"
        r"[^\n]+>::" + re.escape(method) + r"\(", mir, re.M))
    assert len(headers) == 1, method
    start = headers[0].start()
    end = mir.index("\n}", start) + 2
    body = mir[start:end]
    assert body.count(old) == 1, (method, old)
    return mir[:start] + body.replace(old, new) + mir[end:]


@pytest.mark.parametrize(("method", "old", "new"), [
    ("try_commit::{closure#1}", "_3 = Eq(move _4, move _5);", "_3 = const true;"),
    ("try_prepare::{closure#1}", "_3 = Eq(move _4, move _5);", "_3 = Ne(move _4, move _5);"),
    ("try_prepare::{closure#2}", "_2: &machine::Held", "_2: &predecessor::Held"),
    # Rewire both calls and the incoming Some/None join, preserving operand definitions.
    ("try_commit", "PERSIST_AFTER_CAST", ""),
    ("record_vote", "bb52: {\n        _135 = const false;\n        ((*_88).8: std::option::Option<types::signatures::IndividualWire>) = move _81;",
                    "bb52: {\n        _135 = const false;\n        ((*_88).8: std::option::Option<types::signatures::IndividualWire>) = const std::option::Option::<IndividualWire>::None;"),
    ("persist", "_14 = &((*_1).58:", "_14 = &((*_1).57:"),
    ("persist", "_19 = <SafetyRecord as Clone>::clone(move _20)", "_19 = unreviewed_snapshot(move _20)"),
    ("sign_timeout::{closure#3}", "_3 = Gt(copy _2, move _4);", "_3 = Ge(copy _2, move _4);"),
    ("record_vote", "resume;", "unrecognized_cleanup();"),
    ("try_prepare", "bb54: {\n        unreachable;", "bb55: {\n        return;\n    }\n\n    bb54: {\n        unreachable;"),
    ("build_timeout::{closure#0}", "((*_2).4: u64)", "((*_2).3: u64)"),
])
def test_check_rejects_mir_change(signing_mir, monkeypatch, method, old, new):
    if old == "PERSIST_AFTER_CAST":
        # Move the persist call behind cast_vote by exchanging the complete blocks
        # and retaining their original successors. There is one normal return path.
        start = signing_mir.index("::try_commit(_1: &mut Core)")
        fn = signing_mir[start:signing_mir.index("\n}", start)]
        original = re.search(r"    bb15: \{\n([\s\S]*?)\n    \}\n\n    bb16: \{\n([\s\S]*?)\n    \}", fn)
        assert original and "Core::persist(" in original[1] and "::cast_vote(" in original[2]
        old = original[0]
        new = ("    bb15: {\n" + original[2].replace("return: bb17", "return: bb16")
               + "\n    }\n\n    bb16: {\n" + original[1].replace("return: bb16", "return: bb17")
               + "\n    }")
    mutated = mutate_item(signing_mir, method, old, new)
    monkeypatch.setattr(signing.reader, "compile_mir", lambda: mutated)
    with pytest.raises(SystemExit) as exc:
        signing.main(["--check"])
    assert exc.value.code == 1


# Exact reviewed direct sites, including closure bodies, derived codec/copy
# functions and the generic action/wire constructors. A new writer must be reviewed.
# The offline predecessor decoder constructs a local record. take_over updates that
# record before encoding it for restore and has no reference to a running Core.
EXPECTED_WRITERS = """\
WireMessage::Timeout | construct WireMessage::Timeout
WireMessage::Vote | construct WireMessage::Vote
api::Action::clone | construct Action::Broadcast, construct Action::Send
local_keys | construct LocalKey
machine::Core::broadcast | construct Action::Broadcast
machine::Core::persist | loan Core.safety, loan SafetyRecord.alternate_tc, loan SafetyRecord.high_tc, loan SafetyRecord.lock
machine::Core::send | construct Action::Send
message::TimeoutVote::clone | construct TimeoutVote
message::TimeoutVote::try_deserialize | construct TimeoutVote
message::Vote::clone | construct Vote
message::Vote::try_deserialize | construct Vote
message::WireMessage::clone | construct WireMessage::Timeout, construct WireMessage::Vote
message::WireMessage::try_deserialize | construct WireMessage::Timeout, construct WireMessage::Vote
predecessor::SafetyRecord::from | construct SafetyRecord
prepare_replay::Core::replay_prepare | construct WireMessage::Vote
prepare_replay::Core::retain_first_prepare | write SafetyRecord.first_prepare
prepare_replay::Core::stored_prepare | construct Vote
proposal::Core::try_prepare | call cast_vote, loan Core.safety, write SafetyRecord.prepare, write SafetyRecord.prepare_signature
propose::Core::propose_block | loan Core.safety, write SafetyRecord.proposal, write SafetyRecord.proposal_signature
propose::Core::send_proposal | loan Core.safety, write SafetyRecord.proposal_signature
restart::Core::blank | construct Core
restart::Core::restore | write LocalKey.restore
restart::Core::restore_round | loan Core.high_pqc, write Core.safety, write Core.timeout_view
restart::Core::restore_round::{closure#2} | call build_timeout
restart::Core::restore_round::{closure#5} | call record_vote
round::Core::enter_height | write Core.high_pqc, write Core.timeout_view
round::Core::select_keys | write Core.safety
round::Core::take_restore | loan LocalKey.restore, write LocalKey.restore
safety::SafetyRecord::clone | construct SafetyRecord
safety::SafetyRecord::fresh | construct SafetyRecord
safety::SafetyRecord::try_deserialize | construct SafetyRecord
take_over | loan SafetyRecord.timeout, write SafetyRecord.high_tc, write SafetyRecord.proposal_signature
timeout::Core::build_timeout | construct TimeoutVote
timeout::Core::sign_timeout | call build_timeout, construct WireMessage::Timeout, loan Core.safety, write Core.timeout_view, write SafetyRecord.timeout
timers::Core::rebroadcast | construct WireMessage::Timeout
votes::Core::cast_vote | call record_vote
votes::Core::on_qc | write Core.high_pqc
votes::Core::record_vote | construct Vote, loan Core.safety, write SafetyRecord.prepare_signature
votes::Core::route | construct WireMessage::Vote
votes::Core::try_commit | call cast_vote""".splitlines()


def test_writers_inventory(signing_mir):
    assert signing.writers(signing_mir) == EXPECTED_WRITERS


def test_inventory_detects_new_cleanup_alias(signing_mir):
    # Make a mutating library call through a field reference in cleanup. The
    # potential write must be visible even without an assignment to the field.
    new_function = """
fn new_timeout_writer(_1: &mut SafetyRecord) -> () {
    let mut _2: &mut std::option::Option<safety::RecordedTimeout>;
    let mut _3: std::option::Option<safety::RecordedTimeout>;

    bb0: {
        _0 = f() -> [return: bb1, unwind: bb2];
    }

    bb1: {
        return;
    }

    bb2 (cleanup): {
        _2 = &mut ((*_1).9: std::option::Option<safety::RecordedTimeout>);
        _3 = std::option::Option::<RecordedTimeout>::take(move _2) -> [return: bb3, unwind terminate(cleanup)];
    }

    bb3 (cleanup): {
        resume;
    }
}
"""
    assert signing.writers(signing_mir + new_function) == sorted(
        [*EXPECTED_WRITERS, "new_timeout_writer | loan SafetyRecord.timeout"]
    )


def test_inventory_rejects_unknown_store(signing_mir):
    from sumeragi_reducer_mir import Unsupported
    inserted = """
fn new_writer(_1: &mut SafetyRecord) -> () {
    bb0: {
        Deinit(((*_1).7: std::option::Option<safety::RecordedVote>));
        return;
    }
}
"""
    with pytest.raises(Unsupported, match="unknown instruction in writer inventory"):
        signing.writers(signing_mir + inserted)

@pytest.mark.parametrize(("owner", "original", "replacement"), [
    ("build_timeout::{closure#0}", "_0 = copy ((*_2).4: u64);", "_0 = copy ((*_2).3: u64);"),
    ("build_timeout", "_15 = SigningKind::Timeout;", "_15 = SigningKind::Commit;"),
    ("build_timeout", "height: move _24, view: copy _3", "height: copy _3, view: move _24"),
    ("build_timeout", "high_pqc: move _25", "high_pqc: move _4"),
])
def test_build_timeout_rejects_changed_signed_fields(signing_mir, owner, original, replacement):
    from sumeragi_reducer_mir import Unsupported
    head = re.search(
        r"^fn timeout::<impl at [^\n]+>::" + re.escape(owner) + r"\(", signing_mir, re.M
    )
    assert head
    end = signing_mir.index("\n}", head.end())
    body = signing_mir[head.end():end]
    assert body.count(original) == 1
    changed = signing_mir[:head.end()] + body.replace(original, replacement) + signing_mir[end:]
    with pytest.raises(Unsupported):
        signing.generate_build_timeout(changed)

@pytest.mark.parametrize(("old", "new"), [
    ("_19 = &((*_1).8: std::option::Option<types::signatures::IndividualWire>);",
     "_19 = &((*_1).6: std::option::Option<types::signatures::IndividualWire>);"),
    ("_23 = &((*_1).10: std::option::Option<message::Qc>);",
     "_23 = &((*_1).4: std::option::Option<message::Qc>);"),
    ("proposal_signature: move _14, prepare: move _16, prepare_signature: move _18",
     "proposal_signature: move _18, prepare: move _16, prepare_signature: move _14"),
    ("alternate_tc: move _26", "alternate_tc: move _24"),
    ("first_prepare: move _28", "first_prepare: move _18"),
    ("drop(_26) -> [return: bb15, unwind terminate(cleanup)];",
     "drop(_26) -> [return: bb16, unwind terminate(cleanup)];"),
    ("drop(_24) -> [return: bb16, unwind terminate(cleanup)];",
     "drop(_24) -> [return: bb17, unwind terminate(cleanup)];"),
    ("drop(_22) -> [return: bb17, unwind terminate(cleanup)];",
     "drop(_22) -> [return: bb18, unwind terminate(cleanup)];"),
])
def test_clone_mutations_fail_check(signing_mir, monkeypatch, old, new):
    item = signing.reader.method(signing_mir, "crates/iroha_sumeragi/src/safety.rs", "clone",
                                 "(_1: &SafetyRecord) -> SafetyRecord")
    assert item.count(old) == 1
    mutated = signing_mir.replace(item, item.replace(old, new))
    monkeypatch.setattr(signing.reader, "compile_mir", lambda: mutated)
    with pytest.raises(SystemExit) as exc:
        signing.main(["--check"])
    assert exc.value.code == 1
