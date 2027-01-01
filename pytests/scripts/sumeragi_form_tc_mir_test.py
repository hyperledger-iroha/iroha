"""Regenerate the compiled local TC formation and exercise its MIR trust boundary."""

import importlib
import os
from pathlib import Path

import pytest


@pytest.fixture
def gate(monkeypatch):
    monkeypatch.syspath_prepend(str(Path(__file__).resolve().parents[2] / "scripts/formal"))
    return importlib.import_module("sumeragi_form_tc_mir")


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


FORM_TC = "fn form_tc(_1: &dyn crypto::Crypto, _2: usize, _3: &[&TimeoutVote])"
SR11 = "fn form_tc::{closure#0}("
TRY_FORM = "::try_form_tc(_1: &mut Core, _2: u64)"
HIGH_TC = "::try_form_tc::{closure#0}(_1:"
SAME_VIEW = "::try_form_tc::{closure#1}(_1:"
SIGNATURE = "::verify_timeout_signature(_1: &Verifier<'_>, _2: &TimeoutVote)"
TIMEOUT_KIND = "::verify_timeout_signature::promoted[0]: &VoteKind"
VERIFY_TIMEOUT = "::verify_timeout(_1: &Verifier<'_>, _2: &TimeoutVote)"
VERIFY_QC = "::verify_qc(_1: &Verifier<'_>, _2: &Qc)"
BITMAP_SET = "::set(_1: &mut types::Bitmap, _2: u32)"


def test_regenerates(gate, reducer_mir):
    assert gate.generate(reducer_mir) == gate.OUTPUT.read_text(encoding="utf-8")


def test_check_passes(gate, reducer_mir, monkeypatch):
    monkeypatch.setattr(gate.reader, "compile_mir", lambda: reducer_mir)
    assert gate.main(["--check"]) == 0


@pytest.mark.parametrize(("header", "old", "new", "lean"), [
    # Formation from exactly q timeouts would be refused.
    (FORM_TC, "_14 = Lt(move _15, copy _11)", "_14 = Le(move _15, copy _11)", "timeouts.length ≤ committeeQ n then none"),
    # Timeouts of different views would be combined.
    (FORM_TC, "_28 = Ne(move _38, move _39)", "_28 = Eq(move _38, move _39)", "t.view = first.view"),
    (TRY_FORM, "_16 = Ge(move _17, move _19)", "_16 = Gt(move _17, move _19)", "length > committeeQ members.length"),
    (HIGH_TC, "_0 = Lt(move _3, move _4)", "_0 = Le(move _3, move _4)", "decide (w ≤ view)"),
    (SAME_VIEW, "_0 = Eq(move _3, move _4)", "_0 = Ne(move _3, move _4)", "decide (t.view ≠ view)"),
    # A carried QC at the timeout's view would be refused.
    (SIGNATURE, "_33 = Gt(move _34, move _35)", "_33 = Ge(move _34, move _35)",
     "qc.fields.view ≥ t.view then .error .hqAboveView"),
    (SIGNATURE, "_16 = Ne(move _26, move _27)", "_16 = Eq(move _26, move _27)", "qc.fields.height = t.height"),
    (TIMEOUT_KIND, "_1 = VoteKind::Prepare;", "_1 = VoteKind::Commit;", "qc.fields.kind ≠ .commit"),
])
def test_changed_comparison_reaches_lean(gate, reducer_mir, header, old, new, lean):
    assert lean not in gate.generate(reducer_mir)
    assert lean in gate.generate(replace_in_item(reducer_mir, header, old, new))


@pytest.mark.parametrize(("header", "old", "new"), [
    # MS11-like: the lowest hq first.
    (SR11, "_12 = no_retag copy (*_3);", "_12 = no_retag copy (*_2);"),
    # Keep n timeouts instead of q.
    (FORM_TC, "truncate(move _62, copy _11)", "truncate(move _62, copy _2)"),
    # Attach the QC of the last kept timeout.
    (FORM_TC, "core::slice::<impl [&TimeoutVote]>::first(copy _65)", "core::slice::<impl [&TimeoutVote]>::last(copy _65)"),
    # A signer already seen is accepted.
    (FORM_TC, "switchInt(move _46) -> [0: bb30, otherwise: bb33];", "switchInt(move _46) -> [0: bb30, otherwise: bb30];"),
    # The hq check reports a different error (a dropped or merged check).
    (SIGNATURE, "_36 = CertError::HqAboveView;", "_36 = CertError::HighQcMismatch;"),
    # verify_timeout no longer verifies the carried QC.
    (VERIFY_TIMEOUT, ">(move _7, move _9, move _10)", ">(move _7, move _9, move _9)"),
    # The formed TC is entered as a justify TC.
    (TRY_FORM, "on_verified_tc(copy _1, move _36, const false)", "on_verified_tc(copy _1, move _36, const true)"),
    # A changed verify_qc (reviewed by sumeragi_verifier_mir.py).
    (VERIFY_QC, "_41 = Not(const false);", "_41 = Not(const true);"),
    # A changed Bitmap::set (lowered by sumeragi_pool_mir.py).
    (BITMAP_SET, "_7 = Div(copy _3, const 8_usize);", "_7 = Div(copy _3, const 4_usize);"),
])
def test_check_rejects_changed_semantics(gate, reducer_mir, monkeypatch, header, old, new):
    mutated = replace_in_item(reducer_mir, header, old, new)
    with pytest.raises(gate.Unsupported):
        gate.generate(mutated)
    monkeypatch.setattr(gate.reader, "compile_mir", lambda: mutated)
    assert gate.main(["--check"]) == 1


@pytest.mark.parametrize(("header", "old", "new"), [
    # An unknown block.
    (FORM_TC, "    bb0: {", "    bb900: {\n        return;\n    }\n\n    bb0: {"),
    (TRY_FORM, "    bb0: {", "    bb900: {\n        return;\n    }\n\n    bb0: {"),
])
def test_unknown_shapes_are_unsupported(gate, reducer_mir, header, old, new):
    mutated = replace_in_item(reducer_mir, header, old, new)
    with pytest.raises(gate.Unsupported):
        gate.generate(mutated)


@pytest.mark.parametrize(("header", "old", "new"), [
    ("::clone(_1: &IndividualWire)", "IndividualWire(move _2)", "IndividualWire(move _3)"),
    ("::clone(_1: &AggregateWire)", "_3 = &((*_1).0: types::signatures::SignatureBytes<102579>);",
     "_3 = &((*_1).0: types::signatures::SignatureBytes<3309>);"),
    ("::clone(_1: &signatures::Storage)", "Storage::Pq(move _6)", "Storage::Pq(move _4)"),
    ("::clone(_1: &SharedBytes<D>)", "Owner::<1>::Admitted(move _10, move _11)",
     "Owner::<1>::Admitted(move _6, move _11)"),
    ("::clone(_1: &SharedBytes<D>)", "<[OnceLock<Hash32>; 1] as Clone>::clone(copy _9)",
     "<[OnceLock<Hash32>; 1] as Clone>::clone(copy _8)"),
    ("::clone(_1: &SharedBytes<D>)", "Option::<ChargedBuffer<u8>>::None",
     "Option::<ChargedBuffer<u8>>::Some(move _10)"),
])
def test_signature_clone_keeps_original_authenticated_material(gate, reducer_mir, header, old, new):
    mutated = replace_in_item(reducer_mir, header, old, new)
    with pytest.raises(gate.Unsupported, match="signature clone"):
        gate.reader.check_signature_clones(mutated)
