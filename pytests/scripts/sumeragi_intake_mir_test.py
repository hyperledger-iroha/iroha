"""Regenerate the CommitQC intake program and exercise its MIR trust boundary."""

import importlib
from pathlib import Path

import pytest


@pytest.fixture
def gate(monkeypatch):
    monkeypatch.syspath_prepend(str(Path(__file__).resolve().parents[2] / "scripts/formal"))
    return importlib.import_module("sumeragi_intake_mir")


def replace_in_item(mir, header, old, new):
    """Require one mutation at one instruction in the named function."""
    items = [line for line in mir.splitlines()
             if line.startswith("fn ") and header in line]
    assert len(items) == 1, (header, items)
    start = mir.index(items[0])
    end = mir.index("\n}", start) + 2
    body = mir[start:end]
    assert body.count(old) == 1, (header, old)
    return mir[:start] + body.replace(old, new) + mir[end:]


def test_regenerates(gate, sumeragi_reducer_mir):
    assert gate.program(sumeragi_reducer_mir) == gate.OUTPUT.read_text(encoding="utf-8")


@pytest.mark.parametrize(("header", "old", "new", "lean"), [
    # A Status QC would take the trusted sync bypass; `complete` then fails.
    ("::on_status(_1: &mut Core", "_57 = Via::Status;", "_57 = Via::Sync;",
     "⟨.onStatus, .const .sync, .statusCommitted⟩"),
    # A proposal's parent QC would take the trusted formation bypass.
    ("::on_next_proposal(_1: &mut Core", "_17 = Via::ParentQc;", "_17 = Via::Formed;",
     "⟨.onNextProposal, .const .formed, .proposalParent⟩"),
    # on_qc would mark a wire QC as formed; `onQc_peer` then fails.
    ("::on_qc(_1: &mut Core", "switchInt(move _8) -> [0: bb5, otherwise: bb4];",
     "switchInt(move _8) -> [0: bb4, otherwise: bb5];",
     "if (r.kind == .commit) && !(r.pqc == .formed) then some .formed"),
    # The sync loop would skip the parent-hash link to the tip.
    ("::process_sync_buffer(_1: &mut Core", "switchInt(move _31) -> [0: bb20, otherwise: bb17];",
     "switchInt(move _31) -> [0: bb17, otherwise: bb17];",
     "(r.height == (TipWindow.sat r.tipHeight 1)) && r.present && (r.parentResult == r.tipResult)"),
    # Restart would recommit without verifying the round certificates.
    ("::restore(_1: &mut Core", "switchInt(move _37) -> [0: bb24, otherwise: bb23];",
     "switchInt(move _37) -> [0: bb23, otherwise: bb23];",
     "(r.candidate && !r.recordConfig && !r.roundCerts && r.nextConfig"),
])
def test_changed_route_reaches_lean(gate, sumeragi_reducer_mir, header, old, new, lean):
    mutated = replace_in_item(sumeragi_reducer_mir, header, old, new)
    text = gate.program(mutated)
    assert lean in text
    assert text != gate.OUTPUT.read_text(encoding="utf-8")


@pytest.mark.parametrize(("header", "old", "new"), [
    # Recommit two heights ahead of the tip.
    ("fn check_recommit(", "checked_add(copy _4, const 1_u64)", "checked_add(copy _4, const 2_u64)"),
    # Verify the sync QC under the authority generation instead of the epoch id.
    ("::process_sync_buffer(_1: &mut Core", "_53 = &((*_111).1: types::EpochId);",
     "_53 = &((*_111).2: types::EpochId);"),
    # Write Core.awaiting on the sync path.
    ("::process_sync_buffer(_1: &mut Core", "        _28 = &(_20.0: message::SyncEntry);",
     "        ((*_1).19: bool) = const false;\n        _28 = &(_20.0: message::SyncEntry);"),
    # An unmodelled call on the sync path.
    ("::process_sync_buffer(_1: &mut Core", "BTreeMap::<u64, BufferedSyncEntry>::remove::<u64>(move _22, copy _23)",
     "BTreeMap::<u64, BufferedSyncEntry>::pop_first(move _22)"),
    # Compare the PqcVia with a VoteKind constant.
    ("::on_qc(_1: &mut Core", "_10 = const machine::votes::<impl machine::Core>::on_qc::promoted[0];",
     "_10 = const machine::votes::<impl machine::Core>::on_qc::promoted[5];"),
    # A function value of commit_height may be called indirectly.
    ("::on_status(_1: &mut Core", "        _57 = Via::Status;",
     "        _57 = Via::Status;\n        _999 = machine::round::<impl machine::Core>::commit_height as fn(&mut Core, Qc, Via) (PointerCoercion(ReifyFnPointer, Implicit));"),
    # A closure body is not a Core method; its calls cannot be placed in the graph.
    ("::on_next_proposal::{closure#0}(", "        return;",
     "        _9 = round::<impl Core>::commit_height(copy _1, move _2, move _3) -> [return: bb1, unwind continue];"),
    # The sync loop installs a QC other than the buffered entry's.
    ("::process_sync_buffer(_1: &mut Core", "_96 = move ((_20.0: message::SyncEntry).1: message::Qc);",
     "_96 = move ((_20.0: message::SyncEntry).0: message::PayloadManifest);"),
])
def test_unsupported_shape_is_rejected(gate, sumeragi_reducer_mir, header, old, new):
    mutated = replace_in_item(sumeragi_reducer_mir, header, old, new)
    with pytest.raises(gate.Unsupported):
        gate.program(mutated)


@pytest.mark.parametrize(("header", "old", "new"), [
    ("::on_status(_1: &mut Core", "_57 = Via::Status;", "_57 = Via::Sync;"),
    ("fn check_recommit(", "checked_add(copy _4, const 1_u64)", "checked_add(copy _4, const 2_u64)"),
])
def test_check_fails_closed(gate, sumeragi_reducer_mir, monkeypatch, header, old, new):
    mutated = replace_in_item(sumeragi_reducer_mir, header, old, new)
    monkeypatch.setattr(gate.mir_reader, "compile_mir", lambda: mutated)
    assert gate.main(["--check"]) == 1


def test_formation_entries_are_listed(gate, sumeragi_reducer_mir):
    text = gate.program(sumeragi_reducer_mir)
    for edge in ("(.onVote, .poolInsert)", "(.castVote, .poolInsert)", "(.restoreRound, .poolInsert)",
                 "(.retryCertificates, .tryFormQc)", "(.poolInsert, .tryFormQc)"):
        assert edge in text
    assert "def roots : List Fn := [.handle, .new]" in text
