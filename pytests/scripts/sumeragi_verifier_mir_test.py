"""Regenerate the compiled QC and TC verifiers and exercise their MIR trust boundary."""

import importlib
import os
from pathlib import Path

import pytest


@pytest.fixture
def gate(monkeypatch):
    monkeypatch.syspath_prepend(str(Path(__file__).resolve().parents[2] / "scripts/formal"))
    return importlib.import_module("sumeragi_verifier_mir")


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


VERIFY_QC = "::verify_qc(_1: &Verifier<'_>, _2: &Qc)"
HEADER = "::verify_commit_qc::{closure#0}(_1:"
INNER = "::verify_tc_inner(_1: &Verifier<'_>, _2: &TimeoutCert, _3: bool)"
UNORDERED = "::verify_tc_inner::{closure#0}(_1:"
HQ_ABOVE = "::verify_tc_inner::{closure#1}(_1:"
PREPARE = "::verify_tc_inner::promoted[0]: &VoteKind"
KEYS_OF = "::keys_of(_1: &Committee, _2: &types::Bitmap)"
MAX_HQ = "::max_hq(_1: &TimeoutCert)"


def test_regenerates(gate, reducer_mir):
    assert gate.generate(reducer_mir) == gate.OUTPUT.read_text(encoding="utf-8")
    assert gate.generate_tc(reducer_mir) == gate.TC_OUTPUT.read_text(encoding="utf-8")
    assert gate.tc.generate(reducer_mir) == gate.tc.OUTPUT.read_text(encoding="utf-8")


def test_check_passes(gate, reducer_mir, monkeypatch):
    monkeypatch.setattr(gate.reader, "compile_mir", lambda: reducer_mir)
    assert gate.main(["--check"]) == 0


@pytest.mark.parametrize(("header", "old", "new", "lean", "tc"), [
    # A non-strict signer-count test would reject an exact quorum.
    (VERIFY_QC, "_33 = Lt(move _34, copy _30)", "_33 = Le(move _34, copy _30)",
     "pks.length ≤ committeeQ v.members.length then .error .tooFewSigners", False),
    (VERIFY_QC, "_42 = Gt(move _43, move _45)", "_42 = Ge(move _43, move _45)",
     "pks.length ≥ committeeQ v.members.length then .error .tooManySigners", False),
    (HEADER, "_5 = Eq(move _6, move _7)", "_5 = Ne(move _6, move _7)", "decide (h.height ≠ q.fields.height)", False),
    (INNER, "_24 = Lt(move _25, move _27)", "_24 = Le(move _25, move _27)",
     "tc.entries.length ≤ committeeQ v.members.length then .error .tooFewSigners", True),
    (INNER, "_34 = Gt(move _35, move _37)", "_34 = Ge(move _35, move _37)",
     "tc.entries.length ≥ committeeQ v.members.length then .error .tooManySigners", True),
    # Equal signer indices would pass the order test.
    (UNORDERED, "_0 = Le(move _3, copy _2)", "_0 = Lt(move _3, copy _2)", "decide (e.signer < p)", True),
    # An entry reporting hq = view would be rejected.
    (HQ_ABOVE, "_0 = Gt(copy _2, move _3)", "_0 = Ge(copy _2, move _3)", "decide (hq ≥ view)", True),
    # The attached QC need not be at max_hq.
    (INNER, "_122 = Ne(move _123, copy _105)", "_122 = Eq(move _123, copy _105)", "qc.fields.view = m", True),
    (INNER, "_119 = Ne(move _120, move _121)", "_119 = Eq(move _120, move _121)", "qc.fields.height = tc.height", True),
    # The attached QC must be a Commit QC.
    (PREPARE, "_1 = VoteKind::Prepare;", "_1 = VoteKind::Commit;", "qc.fields.kind ≠ .commit", True),
])
def test_changed_comparison_reaches_lean(gate, reducer_mir, header, old, new, lean, tc):
    render = gate.generate_tc if tc else gate.generate
    assert lean not in render(reducer_mir)
    assert lean in render(replace_in_item(reducer_mir, header, old, new))


@pytest.mark.parametrize(("header", "old", "new"), [
    # The MS40 over-quorum acceptance turned on.
    (VERIFY_QC, "_41 = Not(const false);", "_41 = Not(const true);"),
    # The aggregate verified over the preimage as keys and the keys as preimage.
    (VERIFY_QC, "verify_aggregate(copy _61, copy _51, copy _53, copy _56)",
     "verify_aggregate(copy _61, copy _53, copy _51, copy _56)"),
    # verify_tc skips the nested verify_qc whatever check_high_qc says.
    (INNER, "switchInt(copy _3) -> [0: bb84, otherwise: bb83];", "switchInt(copy _3) -> [0: bb84, otherwise: bb84];"),
    # The multi-aggregate is not called with the signature.
    (INNER, "verify_aggregate_multi(copy _159, copy _149, copy _151)",
     "verify_aggregate_multi(copy _159, copy _149, copy _149)"),
    # max_hq takes the minimum.
    (MAX_HQ, "as Iterator>::max(move _2)", "as Iterator>::min(move _2)"),
    # keys_of no longer checks the bitmap shape.
    (KEYS_OF, "switchInt(move _3) -> [0: bb4, otherwise: bb3];", "switchInt(move _3) -> [0: bb3, otherwise: bb3];"),
])
def test_check_rejects_changed_semantics(gate, reducer_mir, monkeypatch, header, old, new):
    mutated = replace_in_item(reducer_mir, header, old, new)
    with pytest.raises(gate.Unsupported):
        gate.generate(mutated)
    with pytest.raises(gate.Unsupported):
        gate.generate_tc(mutated)
    monkeypatch.setattr(gate.reader, "compile_mir", lambda: mutated)
    assert gate.main(["--check"]) == 1


@pytest.mark.parametrize(("header", "old", "new"), [
    # An unknown block.
    (VERIFY_QC, "    bb0: {", "    bb900: {\n        return;\n    }\n\n    bb0: {"),
    (INNER, "    bb0: {", "    bb900: {\n        return;\n    }\n\n    bb0: {"),
])
def test_unknown_shapes_are_unsupported(gate, reducer_mir, header, old, new):
    mutated = replace_in_item(reducer_mir, header, old, new)
    with pytest.raises(gate.Unsupported):
        gate.generate(mutated)
