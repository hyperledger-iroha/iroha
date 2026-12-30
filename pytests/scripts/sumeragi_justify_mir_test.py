"""Regenerate the compiled justification rule and exercise its MIR trust boundary."""

import importlib
import os
from pathlib import Path

import pytest


@pytest.fixture
def gate(monkeypatch):
    monkeypatch.syspath_prepend(str(Path(__file__).resolve().parents[2] / "scripts/formal"))
    return importlib.import_module("sumeragi_justify_mir")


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


JUSTIFY = "::justify_defect(_1: &message::Proposal"
HEADER = "::header_defect(_1: &message::Proposal"
HEADER_FILTER = "::header_defect::{closure#1}(_1:"
ACCEPT_FILTER = "::accept_proposal::{closure#0}(_1:"
ACCEPT_FIELD = "::accept_proposal::{closure#1}(_1:"
CERTIFIED = "::certified_results(_1: &Core, _2: Hash32)"
ON_PROPOSAL = "::on_proposal(_1: &mut Core, _2: &types::PublicKey, _3: message::Proposal"
CHECK_JUSTIFY = "::check_justify(_1: &mut Core, _2: &message::Proposal)"
ENABLED = "::check_header::{closure#0}(_1:"


def test_regenerates(gate, reducer_mir):
    assert gate.generate(reducer_mir) == gate.OUTPUT.read_text(encoding="utf-8")


def test_check_passes(gate, reducer_mir, monkeypatch):
    monkeypatch.setattr(gate.reader, "compile_mir", lambda: reducer_mir)
    assert gate.main(["--check"]) == 0


@pytest.mark.parametrize(("header", "old", "new", "lean"), [
    # A TC of another height would justify the proposal.
    (JUSTIFY, "_17 = Ne(move _18, copy _2)", "_17 = Eq(move _18, copy _2)", "tc.height == height"),
    # A TC two views below would justify the proposal.
    (JUSTIFY, "checked_sub(copy _14, const 1_u64)", "checked_sub(copy _14, const 2_u64)", "checkedSub view 2"),
    ("::permits_fresh_with(_1:", "_12 = Le(move _13, move _14)", "_12 = Lt(move _13, move _14)",
     "decide (w.tc.view < tc.view)"),
    ("::permits_fresh_with::{closure#0}(_1:", "_3 = Le(move _4, move _5)", "_3 = Ge(move _4, move _5)",
     "decide (q.fields.view ≥ w.tc.view)"),
    ("::permits_fresh_with::{closure#0}::{closure#0}(_1:",
     "_0 = <Hash32 as PartialEq>::ne(move _3, move _4)", "_0 = <Hash32 as PartialEq>::eq(move _3, move _4)",
     "a.fields.value.blockHash == q.fields.value.blockHash"),
    # The TC rule inverted.
    (HEADER, "_59 = <Hash32 as PartialEq>::ne(move _60, move _61)",
     "_59 = <Hash32 as PartialEq>::eq(move _60, move _61)", "if bh == q.fields.value.blockHash"),
    (HEADER_FILTER, "_3 = Gt(move _4, const 0_u64)", "_3 = Ge(move _4, const 0_u64)", "decide (view ≥ 0)"),
    (ACCEPT_FILTER, "_3 = Gt(move _4, const 0_u64)", "_3 = Ge(move _4, const 0_u64)", "decide (view ≥ 0) && !noTcRule)).map"),
    # The expected result taken from the block hash.
    (ACCEPT_FIELD, "_0 = copy ((*_2).6: types::Hash32);", "_0 = copy ((*_2).5: types::Hash32);", "(fun q => q.fields.value.blockHash)"),
    (CERTIFIED, "_23 = copy ((*_20).6: types::Hash32);", "_23 = copy ((*_20).5: types::Hash32);", "| some q => [q.fields.value.blockHash]"),
    (ON_PROPOSAL, "_66 = Gt(copy _5, move _67)", "_66 = Ge(copy _5, move _67)", "if i.view ≥ i.coreView"),
])
def test_changed_comparison_reaches_lean(gate, reducer_mir, header, old, new, lean):
    assert lean not in gate.generate(reducer_mir)
    assert lean in gate.generate(replace_in_item(reducer_mir, header, old, new))


def test_disabled_tc_rule_reaches_lean(gate, reducer_mir):
    mutated = reducer_mir.replace("const NO_TC_RULE: bool = const false;", "const NO_TC_RULE: bool = const true;")
    assert "def noTcRule : Bool := true" in gate.generate(mutated)


@pytest.mark.parametrize(("header", "old", "new"), [
    # A field index on the predecessor record must never identify a proposal field.
    ("::certified_results::{closure#0}(_1:", "let mut _4: &machine::Held;",
     "let mut _4: &safety::predecessor::Held;"),
    # The callback type is part of the audited argument list.
    (JUSTIFY, "_3: impl FnMut(&TimeoutCert) -> bool", "_3: impl Fn(&TimeoutCert) -> bool"),
    (HEADER, "_8: impl Fn(Defect) -> bool", "_8: impl FnMut(Defect) -> bool"),
    # Skip the verifier in the justification closure.
    ("::check_justify::{closure#0}(_1:", "switchInt(move _3) -> [0: bb3, otherwise: bb2];",
     "switchInt(move _3) -> [0: bb2, otherwise: bb2];"),
    # Accept whatever justify_defect returned.
    (ON_PROPOSAL, "switchInt(move _39) -> [1: bb16, 0: bb17, otherwise: bb76];",
     "switchInt(move _39) -> [1: bb17, 0: bb17, otherwise: bb76];"),
    # check_justify runs the TC handler whatever the defect.
    (CHECK_JUSTIFY, "switchInt(move _5) -> [0: bb10, otherwise: bb3];", "switchInt(move _5) -> [0: bb3, otherwise: bb3];"),
    # Reject replacing a comparison with a self-comparison, even at the same field offset.
    ("::permits_fresh_with(_1:", "_13 = copy ((*_2).3: u64)", "_13 = copy ((*_1).3: u64)"),
    ("::permits_fresh_with(_1:", "_13 = copy ((*_2).3: u64)", "_13 = copy ((*_2).30: u64)"),
    ("::permits_fresh_with(_1:", "_13 = copy ((*_2).3: u64)", "_13 = copy ((*_2).3: u32)"),
    ("::permits_fresh_with(_1:", "_8 = &((*_2).1: types::EpochId)", "_8 = &((*_1).1: types::EpochId)"),
    ("::justify_defect::{closure#0}(_1:", "switchInt(move _3) -> [0: bb3, otherwise: bb2]",
     "switchInt(move _3) -> [0: bb3, otherwise: bb3]"),
    ("::required_high::{closure#0}(_1:", "is_none(move _3)", "is_some(move _3)"),
    ("::att_digest(_1: &message::Proposal", "move _5, move _7", "move _5, move _3"),
    # A missing justification is accepted above view zero.
    (JUSTIFY, "switchInt(move _8) -> [0: bb5, 1: bb4, otherwise: bb3];",
     "switchInt(move _8) -> [0: bb7, 1: bb4, otherwise: bb3];"),
    # The enabled closure maps another defect to the TC-rule switch.
    (ENABLED, "12: bb2", "13: bb2"),
])
def test_check_rejects_changed_semantics(gate, reducer_mir, monkeypatch, header, old, new):
    mutated = replace_in_item(reducer_mir, header, old, new)
    with pytest.raises(gate.Unsupported):
        gate.generate(mutated)
    monkeypatch.setattr(gate.reader, "compile_mir", lambda: mutated)
    assert gate.main(["--check"]) == 1


def test_unknown_block_is_unsupported(gate, reducer_mir):
    mutated = replace_in_item(reducer_mir, "::accept_proposal(_1: &mut Core", "    bb0: {",
                              "    bb900: {\n        return;\n    }\n\n    bb0: {")
    with pytest.raises(gate.Unsupported):
        gate.generate(mutated)
