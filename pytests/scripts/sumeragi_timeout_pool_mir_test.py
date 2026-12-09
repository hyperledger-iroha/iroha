"""Regenerate the compiled timeout pool writers and exercise their MIR trust boundary."""

import importlib
import os
from pathlib import Path

import pytest


@pytest.fixture
def gate(monkeypatch):
    monkeypatch.syspath_prepend(str(Path(__file__).resolve().parents[2] / "scripts/formal"))
    return importlib.import_module("sumeragi_timeout_pool_mir")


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


INSERT = "::timeout_insert(_1: &mut Core, _2: TimeoutVote)"
INSERT_NEWER = "::timeout_insert::{closure#0}(_1:"
ON_TIMEOUT = "::on_timeout(_1: &mut Core, _2: TimeoutVote)"
STALE = "::on_timeout::{closure#0}(_1:"
SAME_VIEW = "::on_timeout::{closure#1}(_1:"
SLOT = "::timeout_slot(_1: &Core, _2: u32)"
RESTORE = "::restore_round(_1: &mut Core, _2: SafetyRecord)"
RESTORE_BUILD = "::restore_round::{closure#2}(_1:"
RESTORE_SAME = "::restore_round::{closure#7}(_1:"
ENTER = "::enter_height(_1: &mut Core, _2: u64, _3: bool)"
BLANK = "::blank(_1: LocalParams,"
VERIFIED_TC = "::on_verified_tc(_1: &mut Core, _2: TimeoutCert, _3: bool)"
ON_TC = "::on_tc(_1: &mut Core, _2: TimeoutCert)"
SIGN_TIMEOUT = "::sign_timeout(_1: &mut Core, _2: u64)"
TRY_FORM = "::try_form_tc(_1: &mut Core, _2: u64)"
LOCAL_FAULT = "::local_fault(_1: &mut Core, _2: LocalFault)"
FAULT_LOAN = "_4 = &mut ((*_1).13: std::vec::Vec<api::Action>);"


def test_regenerates(gate, reducer_mir):
    assert gate.generate(reducer_mir) == gate.OUTPUT.read_text(encoding="utf-8")


def test_check_passes(gate, reducer_mir, monkeypatch):
    monkeypatch.setattr(gate.reader, "compile_mir", lambda: reducer_mir)
    assert gate.main(["--check"]) == 0


def test_inventories(gate, reducer_mir):
    assert gate.writers(reducer_mir) == {
        "blank": {"construct Core"},
        "enter_height": {"write Core.height", "write Core.timeouts"},
        "timeout_insert": {"loan Core.timeouts"},
    }
    assert gate.insert_callers(reducer_mir) == gate.INSERT_CALLERS


@pytest.mark.parametrize(("header", "old", "new", "lean"), [
    # A timeout of the same view would no longer replace the stored one.
    (INSERT_NEWER, "_0 = Le(move _3, move _4);", "_0 = Lt(move _3, move _4);", "decide (o.view < view)"),
    # The stale test: a stored timeout of the same view rejects every new one.
    (STALE, "_3 = Gt(move _4, move _5);", "_3 = Ge(move _4, move _5);", "decide (o.view ≥ t.view)"),
    (STALE, "_6 = Eq(move _7, move _8);", "_6 = Ne(move _7, move _8);", "decide (o.view ≠ t.view) && hq o == hq t"),
    # Equivocation evidence for timeouts of different views.
    (SAME_VIEW, "_0 = Eq(move _3, move _4);", "_0 = Ne(move _3, move _4);", "decide (o.view ≠ t.view))).isSome"),
    # The height guard inverted.
    (ON_TIMEOUT, "_3 = Ne(move _4, move _5);", "_3 = Eq(move _4, move _5);", "if t.height = i.coreHeight then false"),
])
def test_changed_comparison_reaches_lean(gate, reducer_mir, header, old, new, lean):
    assert lean not in gate.generate(reducer_mir)
    assert lean in gate.generate(replace_in_item(reducer_mir, header, old, new))


@pytest.mark.parametrize(("header", "old", "new"), [
    # The replacement rule reads the new timeout's height instead of its view.
    (INSERT, "_3 = copy (_2.3: u64);", "_3 = copy (_2.2: u64);"),
    # The closure compares the old timeout's height.
    (INSERT_NEWER, "_3 = copy ((*_2).3: u64);", "_3 = copy ((*_2).2: u64);"),
    # The slot of a different signer index.
    (SLOT, "_5 = usize_of(copy _2)", "_5 = usize_of(const 0_u32)"),
    # The carried QC is pooled without `verify_qc_cached`.
    (ON_TIMEOUT, "switchInt(move _34) -> [0: bb34, otherwise: bb17];", "switchInt(move _34) -> [0: bb17, otherwise: bb17];"),
    # A failed timeout signature no longer rejects.
    (ON_TIMEOUT, "switchInt(move _17) -> [0: bb11, otherwise: bb34];", "switchInt(move _17) -> [0: bb11, otherwise: bb11];"),
    # The stale closure compares two copies of the old timeout.
    (STALE, "_5 = copy ((*_13).3: u64);", "_5 = copy ((*_2).3: u64);"),
    # The restored timeout carries no QC whatever the record holds.
    (RESTORE_BUILD, "build_timeout(copy _6, move _3, move _4, move _5)",
     "build_timeout(copy _6, move _3, move _4, const Option::<Qc>::None)"),
    # The restored timeout is inserted without the `same_height(h0)` filter.
    (RESTORE, "_124 = timeout::<impl Core>::timeout_insert(copy _1, copy _123)",
     "_124 = timeout::<impl Core>::timeout_insert(copy _1, copy _40)"),
    (RESTORE_SAME, "_0 = Core::same_height(copy _4, move _3)", "_0 = Core::same_height(copy _4, const 0_u64)"),
    # The reset pool is not of committee size.
    (ENTER, "from_elem::<std::option::Option<TimeoutVote>>(move _58, move _59)",
     "from_elem::<std::option::Option<TimeoutVote>>(move _58, const 0_usize)"),
    (BLANK, "from_elem::<std::option::Option<TimeoutVote>>(move _113, copy _49)",
     "from_elem::<std::option::Option<TimeoutVote>>(move _113, const 0_usize)"),
    # `on_verified_tc` advances from the TC's height instead of its view.
    (VERIFIED_TC, "_20 = copy (_2.3: u64);", "_20 = copy (_2.2: u64);"),
    # A new caller of `on_verified_tc` (from `on_tc`, entered as a justify TC).
    (ON_TC, "on_verified_tc(copy _1, move _18, const false)", "on_verified_tc(copy _1, move _18, const true)"),
    # The own insertion pools a different value (reviewed by `sumeragi_signing_mir.py`).
    (SIGN_TIMEOUT, "timeout_insert(copy _1, move _62)", "timeout_insert(copy _1, move _61)"),
    # A changed formation (reviewed by `sumeragi_form_tc_mir.py`).
    (TRY_FORM, "on_verified_tc(copy _1, move _36, const false)", "on_verified_tc(copy _1, move _36, const true)"),
    # A new writer of the pool, of the height, a whole-`Core` loan, a pool drop.
    (LOCAL_FAULT, FAULT_LOAN, "_4 = &mut ((*_1).55: std::vec::Vec<api::Action>);"),
    (LOCAL_FAULT, FAULT_LOAN, FAULT_LOAN + "\n        ((*_1).20: u64) = const 0_u64;"),
    (LOCAL_FAULT, FAULT_LOAN, "_4 = &mut (*_1);"),
    (LOCAL_FAULT, FAULT_LOAN, FAULT_LOAN.replace("&mut", "&raw mut")),
    (LOCAL_FAULT, "        return;", "        drop(((*_1).55: std::vec::Vec<std::option::Option<message::TimeoutVote>>)) -> [return: bb1, unwind continue];\n        return;"),
])
def test_check_rejects_changed_semantics(gate, reducer_mir, monkeypatch, header, old, new):
    mutated = replace_in_item(reducer_mir, header, old, new)
    with pytest.raises(gate.Unsupported):
        gate.generate(mutated)
    monkeypatch.setattr(gate.reader, "compile_mir", lambda: mutated)
    assert gate.main(["--check"]) == 1


def test_new_writer_fails_the_inventory(gate, reducer_mir):
    mutated = replace_in_item(reducer_mir, LOCAL_FAULT, FAULT_LOAN, "_4 = &mut ((*_1).55: std::vec::Vec<api::Action>);")
    assert gate.writers(mutated)["local_fault"] == {"loan Core.timeouts"}
    with pytest.raises(gate.Unsupported, match="writers"):
        gate.generate(mutated)


def test_new_caller_fails_the_inventory(gate, reducer_mir):
    mutated = replace_in_item(reducer_mir, ON_TC, "on_verified_tc(copy _1, move _18, const false)",
                              "timeout_insert(copy _1, move _18)")
    assert "on_tc bb9 | move _18" in gate.insert_callers(mutated)


@pytest.mark.parametrize(("header", "old", "new"), [
    # An unknown block.
    (INSERT, "    bb0: {", "    bb900: {\n        return;\n    }\n\n    bb0: {"),
    # An unknown instruction form in an unpinned function.
    (LOCAL_FAULT, "        return;", "        Deinit(_5);\n        return;"),
    # A function-pointer use of `timeout_insert`.
    (LOCAL_FAULT, "        return;",
     "        _9 = timeout::<impl Core>::timeout_insert as fn(&mut Core, TimeoutVote) (PointerCoercion);\n        return;"),
])
def test_unknown_shapes_are_unsupported(gate, reducer_mir, header, old, new):
    mutated = replace_in_item(reducer_mir, header, old, new)
    with pytest.raises(gate.Unsupported):
        gate.generate(mutated)
