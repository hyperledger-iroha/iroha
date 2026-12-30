"""Regenerate the compiled certificate cache and exercise its MIR trust boundary."""

import importlib
import os
from pathlib import Path

import pytest


@pytest.fixture
def gate(monkeypatch):
    monkeypatch.syspath_prepend(str(Path(__file__).resolve().parents[2] / "scripts/formal"))
    return importlib.import_module("sumeragi_cert_cache_mir")


@pytest.fixture
def reducer_mir(request):
    """The pinned reducer MIR: a retained file named by `SUMERAGI_REDUCER_MIR`, or a fresh compile."""
    retained = os.environ.get("SUMERAGI_REDUCER_MIR")
    if retained:
        return Path(retained).read_text(encoding="utf-8")
    return request.getfixturevalue("sumeragi_reducer_mir")


def test_proposal_projection_is_bound_to_machine_held(gate):
    """Identical short names must not give the predecessor a proposal layout."""
    mir = (
        "        _1 = machine::Held { p: move _2, bh: copy _3 };\n"
        "        _4 = predecessor::Held { height: copy _5, view: copy _6 };\n"
    )
    place = "((*_1).1: types::Hash32)"
    assert gate.rename_fields(place, {"_1": "&machine::Held"}, mir, gate.STRUCTS) == "Held.bh"
    for other in ("&Held", "&predecessor::Held", "&safety::predecessor::Held", "&machine::Held<u64>"):
        with pytest.raises(gate.Unsupported, match="unexpected Held owner"):
            gate.rename_fields(place, {"_1": other}, mir, gate.STRUCTS)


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


INSERT = "::insert(_1: &mut CertCache, _2: Hash32)"
VERIFY_QC = "::verify_qc_cached(_1: &mut Core, _2: &Qc)"
VERIFY_TC = "::verify_tc_cached(_1: &mut Core, _2: &TimeoutCert)"
RESTORE = "::restore_round(_1: &mut Core, _2: SafetyRecord)"


def test_regenerates(gate, reducer_mir):
    assert gate.generate(reducer_mir) == gate.OUTPUT.read_text(encoding="utf-8")


def test_check_passes(gate, reducer_mir, monkeypatch):
    monkeypatch.setattr(gate.reader, "compile_mir", lambda: reducer_mir)
    assert gate.main(["--check"]) == 0


@pytest.mark.parametrize(("header", "old", "new", "lean"), [
    # Evict one entry early: the cache would hold cap - 1 digests.
    (INSERT, "_11 = Gt(move _12, move _14)", "_11 = Ge(move _12, move _14)", "c₂.order.length ≥ c₂.cap"),
    # A zero-capacity cache would store digests.
    (INSERT, "_3 = Eq(move _4, const 0_usize)", "_3 = Ne(move _4, const 0_usize)", "if c.cap != 0 then c"),
    # A TC for another height would pass the guard.
    (VERIFY_TC, "_4 = Ne(move _5, move _6)", "_4 = Eq(move _5, move _6)", "i.tcHeight == i.height"),
    (VERIFY_TC, "_7 = <EpochId as PartialEq>::ne(move _8, move _9)",
     "_7 = <EpochId as PartialEq>::eq(move _8, move _9)", "i.tcEpoch == i.cfgEpoch"),
    (VERIFY_QC, "_8 = <EpochId as PartialEq>::ne(move _9, move _10)",
     "_8 = <EpochId as PartialEq>::eq(move _9, move _10)", "i.qcEpoch == i.activeEpoch"),
])
def test_changed_comparison_reaches_lean(gate, reducer_mir, header, old, new, lean):
    assert lean not in gate.generate(reducer_mir)
    assert lean in gate.generate(replace_in_item(reducer_mir, header, old, new))


@pytest.mark.parametrize(("header", "old", "new"), [
    # A hit and a miss swap: the verifier result would be cached on a hit only.
    (VERIFY_QC, "switchInt(move _16) -> [0: bb12, otherwise: bb11];",
     "switchInt(move _16) -> [0: bb11, otherwise: bb12];"),
    # Drop the insertion after a successful verification.
    (VERIFY_QC, "_30 = CertCache::insert(move _31, copy _14) -> [return: bb20, unwind continue];",
     "goto -> bb20;"),
    # Cache the digest whether or not the verifier accepted it.
    (VERIFY_QC, "switchInt(copy _24) -> [0: bb20, otherwise: bb19];",
     "switchInt(copy _24) -> [0: bb19, otherwise: bb19];"),
    # Call the cheaper verifier unconditionally.
    (VERIFY_TC, "switchInt(copy _15) -> [0: bb14, otherwise: bb13];",
     "switchInt(copy _15) -> [0: bb13, otherwise: bb13];"),
    # Insert the TC digest before the result is checked.
    (VERIFY_TC, "switchInt(copy _27) -> [0: bb21, otherwise: bb17];",
     "switchInt(copy _27) -> [0: bb17, otherwise: bb17];"),
    # Insert the restored certificates without the tip check.
    (RESTORE, "switchInt(move _3) -> [0: bb3, otherwise: bb2];",
     "switchInt(move _3) -> [0: bb2, otherwise: bb2];"),
    # Make the locally formed QC a Commit certificate.
    ("::try_form_qc::promoted[0]: &VoteKind", "_1 = VoteKind::Prepare;", "_1 = VoteKind::Commit;"),
])
def test_check_rejects_changed_semantics(gate, reducer_mir, monkeypatch, header, old, new):
    mutated = replace_in_item(reducer_mir, header, old, new)
    with pytest.raises(gate.Unsupported):
        gate.generate(mutated)
    monkeypatch.setattr(gate.reader, "compile_mir", lambda: mutated)
    assert gate.main(["--check"]) == 1


@pytest.mark.parametrize(("header", "old", "new"), [
    # An unknown block.
    (VERIFY_TC, "    bb0: {", "    bb900: {\n        return;\n    }\n\n    bb0: {"),
    # An unknown call before return.
    (VERIFY_QC, "    bb21: {\n        return;", "    bb21: {\n        _0 = opaque_cache_write() -> [return: bb26, unwind continue];\n    }\n\n    bb27: {\n        return;"),
    # A block outside the restore region jumps to the restored-QC insert.
    (RESTORE, "_42 = SafetyRecord::timeout_view(move _43) -> [return: bb22, unwind: bb85];",
     "_42 = SafetyRecord::timeout_view(move _43) -> [return: bb13, unwind: bb85];"),
    # A new reference to the certificate cache in another handler.
    ("::on_qc(_1: &mut Core, _2: Qc, _3: PqcVia)", "    bb0: {\n",
     "    bb0: {\n        _98 = &mut ((*_1).59: machine::CertCache);\n"),
    # A new call of cache_cert_qc.
    ("::on_qc(_1: &mut Core, _2: Qc, _3: PqcVia)", "    bb0: {\n",
     "    bb0: {\n        _98 = Core::cache_cert_qc(copy _1, copy _97) -> [return: bb1, unwind continue];\n    }\n\n    bb901: {\n"),
])
def test_unknown_shapes_and_sites_are_unsupported(gate, reducer_mir, header, old, new):
    mutated = replace_in_item(reducer_mir, header, old, new)
    with pytest.raises(gate.Unsupported):
        gate.generate(mutated)
