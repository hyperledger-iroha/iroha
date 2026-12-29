"""Differential and unsupported-MIR controls for the safety-record check translator."""

import importlib
import os
import re
from pathlib import Path

import pytest


@pytest.fixture
def gate(monkeypatch):
    scripts = Path(__file__).resolve().parents[2] / "scripts/formal"
    monkeypatch.syspath_prepend(str(scripts))
    return importlib.import_module("sumeragi_record_check_mir")


@pytest.fixture
def mir(request):
    """A retained MIR file named by `SUMERAGI_REDUCER_MIR`, else the compiled reducer."""
    path = os.environ.get("SUMERAGI_REDUCER_MIR")
    if path:
        return Path(path).read_text(encoding="utf-8")
    return request.getfixturevalue("sumeragi_reducer_mir")


def change(mir, header, before, after):
    """Replace one explicit instruction inside one rustc item."""
    (start,) = re.compile(header, re.M).finditer(mir)
    end = mir.index("\n}", start.end())
    body = mir[start.end():end]
    assert body.count(before) == 1, (header, before)
    return mir[:start.end()] + body.replace(before, after) + mir[end:]


SAFETY = r"^fn safety::<impl at crates/iroha_sumeragi/src/safety\.rs:[^\n>]+>::"
PROMOTED = r"^const safety::<impl at crates/iroha_sumeragi/src/safety\.rs:[^\n>]+>::"
RESTART = r"^fn restart::<impl at crates/iroha_sumeragi/src/machine/restart\.rs:[^\n>]+>::"
ROUND = r"^fn round::<impl at crates/iroha_sumeragi/src/machine/round\.rs:[^\n>]+>::"
INTAKE = r"^fn intake::<impl at crates/iroha_sumeragi/src/machine/intake\.rs:[^\n>]+>::"
CHECK = SAFETY + r"check_consistency\("
TIMEOUT_QC = SAFETY + r"check_consistency::\{closure#3\}::\{closure#0\}\("
DECODE = SAFETY + r"decode\("


def test_regenerates_checked_program(gate, mir):
    assert gate.generate(mir) == gate.OUTPUT.read_text(encoding="utf-8")


@pytest.mark.parametrize("header,call", [
    (r"^fn predecessor::decode\(", "_45 = SafetyRecord::check_consistency(move _46)"),
    (r"^fn give_back\(", "_12 = read_record(copy _1, copy _2, copy _3, copy _13)"),
])
def test_handoff_calls_are_required_exactly_once(gate, mir, header, call):
    """Dropping or duplicating either handoff call changes the reviewed inventory."""
    with pytest.raises(gate.Unsupported, match="callers of"):
        gate.callers(change(mir, header, call, "_0 = other(copy _1)"))
    with pytest.raises(gate.Unsupported, match="callers of"):
        gate.callers(change(mir, header, call, call + " -> [return: bb1, unwind continue];\n        " + call))


def test_check_flag_accepts_and_rejects(gate, mir, tmp_path, monkeypatch):
    source = tmp_path / "reducer.mir"
    source.write_text(mir, encoding="utf-8")
    assert gate.main(["--check", "--mir", str(source)]) == 0
    stale = tmp_path / "Stale.lean"
    stale.write_text("stale\n", encoding="utf-8")
    monkeypatch.setattr(gate, "OUTPUT", stale)
    assert gate.main(["--check", "--mir", str(source)]) == 1


def test_program_states_every_conjunct(gate, mir):
    text = gate.generate(mir)
    for conjunct in [
        "(r.prepareSignature.isNone || r.prepare.isSome)",
        "(r.proposalSignature.isNone || r.proposal.isSome)",
        "(chk.keyWellFormed r.key)",
        "(r.parentCommitQc.all (parentOk chk r))",
        "(r.lock.all (prepareQcHere chk r))",
        "(r.highTc.all (tcHere chk r))",
        "(r.timeout.all (timeoutOk chk r))",
        "(r.proposal.all (proposalOk chk r))",
        "(decide (qc.fields.view ≤ timeout.view))",
        "(qc.fields.kind == .prepare)",
        "(qc.fields.kind == .commit)",
        "((some qc.fields.height) == (checkedSub r.height 1))",
        "(tc2.view == prev3)",
        "(qc.fields.blockHash == proposal.blockHash)",
    ]:
        assert conjunct in text, conjunct


def test_deleting_the_carried_view_conjunct_changes_the_program(gate, mir):
    """`qc.view <= timeout.view` deleted from the recorded timeout's carried-QC check."""
    original = gate.generate(mir)
    mutated = gate.generate(change(mir, TIMEOUT_QC, "_0 = Le(move _5, move _6);", "_0 = const true;"))
    assert mutated != original
    assert "timeout.view" not in mutated.split("def timeoutQcOk", 1)[1].split("\n\n", 1)[0]


@pytest.mark.parametrize("header,before,after", [
    # `<=` becomes `<` in the carried-QC check.
    (TIMEOUT_QC, "_0 = Le(move _5, move _6);", "_0 = Lt(move _5, move _6);"),
    # The carried QC's height compared in place of its view.
    (TIMEOUT_QC, "_5 = copy ((*_2).4: u64);", "_5 = copy ((*_2).3: u64);"),
    # The lock's height test inverted.
    (SAFETY + r"check_consistency::\{closure#0\}\(", "_6 = Eq(move _7, move _8);", "_6 = Ne(move _7, move _8);"),
    # The justification's view test inverted.
    (SAFETY + r"check_consistency::\{closure#4\}\(", "_14 = Eq(move _15, copy _11);", "_14 = Ne(move _15, copy _11);"),
    # The justification of view `v - 2`.
    (SAFETY + r"check_consistency::\{closure#4\}\(", "checked_sub(move _6, const 1_u64)", "checked_sub(move _6, const 2_u64)"),
    # The lock conjunct short-circuited.
    (CHECK, "switchInt(move _19) -> [0: bb23, otherwise: bb16];", "switchInt(move _19) -> [0: bb16, otherwise: bb16];"),
    # The kind of `prepare_qc_here` changed.
    (PROMOTED + r"check_consistency::\{closure#0\}::promoted\[0\]", "_1 = VoteKind::Prepare;", "_1 = VoteKind::Commit;"),
    # `decode` continuing past an `Err` from `check_consistency`.
    (DECODE, "switchInt(move _47) -> [0: bb32, 1: bb33, otherwise: bb6];",
     "switchInt(move _47) -> [0: bb32, 1: bb32, otherwise: bb6];"),
    # `decode` skipping the proposal signature check.
    (DECODE, "switchInt(move _51) -> [0: bb38, otherwise: bb37];", "switchInt(move _51) -> [0: bb37, otherwise: bb37];"),
])
def test_semantic_mutations_change_the_program(gate, mir, header, before, after):
    original = gate.generate(mir)
    try:
        mutated = gate.generate(change(mir, header, before, after))
    except gate.Unsupported:
        return
    assert mutated != original


@pytest.mark.parametrize("header,before,after", [
    # `decode` no longer calls `check_consistency`.
    (DECODE, "_45 = SafetyRecord::check_consistency(move _46)", "_45 = SafetyRecord::check_other(move _46)"),
    # An `Ok` returned before the check.
    (DECODE, "_0 = std::result::Result::<SafetyRecord, safety::RecordError>::Err(move _5);",
     "_0 = std::result::Result::<SafetyRecord, safety::RecordError>::Ok(move _43);"),
    # A different envelope field checked.
    (DECODE, "_43 = move (_24.2: safety::SafetyRecord);", "_43 = move (_24.3: safety::SafetyRecord);"),
    # The suite selected for an ML-DSA key cannot be replaced by the pairing suite.
    (r"^fn signature_suite\(", "const safety::ML_DSA_SIGNATURE_SUITE;", "const safety::BLS_SIGNATURE_SUITE;"),
    # A mismatched suite may never reach the record check.
    (DECODE, "switchInt(move _31) -> [0: bb25, otherwise: bb28];",
     "switchInt(move _31) -> [0: bb25, otherwise: bb25];"),
    (DECODE, "_36 = &((_24.2: safety::SafetyRecord).2: types::PublicKey);",
     "_36 = &((_24.2: safety::SafetyRecord).3: types::PublicKey);"),
    # An unknown statement before the signature read, independent of source line numbers.
    (CHECK, "_6 = &((*_1).8: std::option::Option<types::signatures::IndividualWire>);",
     "_37 = Frobnicate(copy _1);\n        _6 = &((*_1).8: std::option::Option<types::signatures::IndividualWire>);"),
    # The earlier vote is read by the signature verifier, outside this MIR fragment.
    (CHECK, "_6 = &((*_1).8: std::option::Option<types::signatures::IndividualWire>);",
     "_6 = &((*_1).12: std::option::Option<(safety::RecordedVote, types::signatures::IndividualWire)>);"),
    # An unknown call.
    (SAFETY + r"check_consistency::\{closure#4\}::\{closure#0\}\(", "<Hash32 as PartialEq>::eq", "<Hash32 as PartialEq>::ne"),
    # An unknown terminator.
    (CHECK, "_4 = const false;\n        goto -> bb25;", "_4 = const false;\n        tailcall bb25;"),
    # A different record field read.
    (SAFETY + r"check_consistency::\{closure#0\}\(", "_8 = copy ((*_17).3: u64);", "_8 = copy ((*_17).4: u64);"),
    # A new caller of `read_record`.
    (ROUND + r"take_restore\(", "        _2 = copy ((*_1).20: u64);\n",
     "        _2 = copy ((*_1).20: u64);\n        _99 = read_record(copy _1, copy _1, copy _1, copy _1) -> [return: bb1, unwind continue];\n"),
    # The offline handover uses the record checks too. Neither call is optional.
    (r"^fn predecessor::decode\(", "SafetyRecord::check_consistency(move _46)", "SafetyRecord::other(move _46)"),
    (r"^fn give_back\(", "read_record(copy _1, copy _2, copy _3, copy _13)", "other(copy _1, copy _2, copy _3, copy _13)"),
    # A function value of `restore_round`.
    (ROUND + r"take_restore\(", "        _2 = copy ((*_1).20: u64);\n",
     "        _2 = copy ((*_1).20: u64);\n        _98 = restart::<impl Core>::restore_round as fn(&mut Core, SafetyRecord) (PointerCoercion(ReifyFnPointer, Implicit));\n"),
    # A new mutable borrow of `Core.keys`.
    (INTAKE + r"answer_probe\(", "_18 = &((*_1).6: std::vec::Vec<machine::LocalKey>);",
     "_18 = &mut ((*_1).6: std::vec::Vec<machine::LocalKey>);"),
    # `Core::restore` storing a record other than the plan's.
    (RESTART + r"restore\(", "_78 = RestartPlan::record(move _79)", "_78 = RestartPlan::other(move _79)"),
    # `take_restore` leaving a record in the slot.
    (ROUND + r"take_restore\(", "_15 = std::option::Option::<SafetyRecord>::None;", "_15 = copy _99;"),
    # `enter_height` passing `restore_round` another record.
    (ROUND + r"enter_height\(", "_94 = move ((_90 as Some).0: safety::SafetyRecord);", "_94 = move _95;"),
])
def test_unknown_shapes_are_rejected(gate, mir, header, before, after):
    with pytest.raises(gate.Unsupported):
        gate.generate(change(mir, header, before, after))


def test_unreachable_extra_block_is_rejected(gate, mir):
    (start,) = re.compile(TIMEOUT_QC, re.M).finditer(mir)
    end = mir.index("\n}", start.end())
    mutated = mir[:end] + "\n\n    bb9: {\n        _0 = const true;\n        return;\n    }" + mir[end:]
    with pytest.raises(gate.Unsupported):
        gate.generate(mutated)


def test_new_closure_is_rejected(gate, mir):
    """An eighth closure of `check_consistency`."""
    (start,) = re.compile(TIMEOUT_QC, re.M).finditer(mir)
    end = mir.index("\n}", start.end()) + 2
    item = mir[start.start():end].replace("{closure#3}::{closure#0}(", "{closure#3}::{closure#1}(", 1)
    item = item.replace("267:33: 267:37", "268:33: 268:37")
    with pytest.raises(gate.Unsupported):
        gate.generate(mir[:end] + "\n\n" + item + mir[end:])
