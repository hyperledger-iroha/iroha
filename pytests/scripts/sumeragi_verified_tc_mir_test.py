"""Regenerate the compiled `on_verified_tc` and exercise its MIR trust boundary."""

import importlib
import os
from pathlib import Path

import pytest


@pytest.fixture
def gate(monkeypatch):
    monkeypatch.syspath_prepend(str(Path(__file__).resolve().parents[2] / "scripts/formal"))
    return importlib.import_module("sumeragi_verified_tc_mir")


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


def replace_all_in_item(mir, header, pairs):
    """Apply several single-instruction mutations to one item, in order."""
    for old, new in pairs:
        mir = replace_in_item(mir, header, old, new)
    return mir


VERIFIED_TC = "::on_verified_tc(_1: &mut Core, _2: TimeoutCert, _3: bool)"
NEWER = "::on_verified_tc::{closure#0}(_1:"
ADVANCE = "::advance_to(_1: &mut Core, _2: u64, _3: bool)"
ON_TC = "::on_tc(_1: &mut Core, _2: TimeoutCert)"
LOCAL_FAULT = "::local_fault(_1: &mut Core, _2: LocalFault)"

CHECKED = "switchInt(move _21) -> [1: bb12, 0: bb13, otherwise: bb34];"
HIGH_TC_STORE = "((*_1).57: std::option::Option<message::TimeoutCert>) = move _9;\n        goto -> bb7;"

# `checked_add` and its `None` return run before `on_qc`: the TC's view is checked first, so an
# overflowing TC returns without learning its QC.
SWAPPED = (
    ("switchInt(move _4) -> [0: bb7, otherwise: bb3];", "switchInt(move _4) -> [0: bb10, otherwise: bb3];"),
    ("        goto -> bb7;", "        goto -> bb10;"),
    (CHECKED, "switchInt(move _21) -> [1: bb7, 0: bb13, otherwise: bb34];"),
    ("switchInt(move _14) -> [1: bb9, 0: bb10, otherwise: bb34];",
     "switchInt(move _14) -> [1: bb9, 0: bb12, otherwise: bb34];"),
    ("        goto -> bb10;\n    }\n\n    bb36", "        goto -> bb12;\n    }\n\n    bb36"),
)


def test_regenerates(gate, reducer_mir):
    assert gate.generate(reducer_mir) == gate.OUTPUT.read_text(encoding="utf-8")


def test_check_passes(gate, reducer_mir, monkeypatch):
    monkeypatch.setattr(gate.reader, "compile_mir", lambda: reducer_mir)
    assert gate.main(["--check"]) == 0


def test_inventories(gate, reducer_mir):
    found = gate.extracted(reducer_mir)
    assert (found["newer"], found["tc"], found["advance"]) == ("Gt", "Ge", "Le")
    assert gate.callers(reducer_mir) == [
        "proposal.rs::check_justify | on_verified_tc | const true",
        "timeout.rs::try_form_tc | on_verified_tc | const false",
        "timeout.rs::on_tc | on_verified_tc | const false",
    ]
    lean = gate.generate(reducer_mir)
    assert 'def callers : List (String × Bool) := [("check_justify", true), ("try_form_tc", false), ("on_tc", false)]' in lean
    assert 'def forwardWindow : List String := ["member_key", "my_index", "send"]' in lean


def test_swapped_order_is_a_different_program(reducer_mir):
    swapped = replace_all_in_item(reducer_mir, VERIFIED_TC, SWAPPED)
    assert swapped != reducer_mir
    assert "_19 = core::num::<impl u64>::checked_add(move _20, const 1_u64) -> [return: bb11" in swapped


@pytest.mark.parametrize(("header", "old", "new"), [
    # `checked_add`'s `None` no longer returns: the call goes on to the advance guard.
    (VERIFIED_TC, CHECKED, "switchInt(move _21) -> [1: bb12, 0: bb12, otherwise: bb34];"),
    # `on_qc` learns the Core's own lock instead of `tc.high_pqc`.
    (VERIFIED_TC, "_13 = &(_2.6: std::option::Option<message::Qc>);",
     "_13 = &((*_1).56: std::option::Option<message::Qc>);"),
    # `on_qc` on another route.
    (VERIFIED_TC, "_17 = PqcVia::Tc;", "_17 = PqcVia::Wire;"),
    # `checked_add` and the advance guard read the TC's height instead of its view.
    (VERIFIED_TC, "_20 = copy (_2.3: u64);", "_20 = copy (_2.2: u64);"),
    (VERIFIED_TC, "_23 = copy (_2.3: u64);", "_23 = copy (_2.2: u64);"),
    # The advance guard against another `Core` field, with another comparison, without the
    # awaiting test.
    (VERIFIED_TC, "_24 = copy ((*_1).21: u64);", "_24 = copy ((*_1).20: u64);"),
    (VERIFIED_TC, "_22 = Ge(move _23, move _24);", "_22 = Gt(move _23, move _24);"),
    (VERIFIED_TC, "switchInt(move _25) -> [0: bb15, otherwise: bb26];",
     "switchInt(move _25) -> [0: bb15, otherwise: bb15];"),
    # `advance_to` without the TC flag, or to another view.
    (VERIFIED_TC, "advance_to(copy _1, copy _18, const true)", "advance_to(copy _1, copy _18, const false)"),
    (VERIFIED_TC, "advance_to(copy _1, copy _18, const true)", "advance_to(copy _1, copy _20, const true)"),
    # `advance_to`'s own guard changed.
    (ADVANCE, "_4 = Le(copy _2, move _5);", "_4 = Lt(copy _2, move _5);"),
    # The high-TC write: the guard reads the TC's height, the store writes the lock field, the
    # newer test accepts a TC of the same view.
    (VERIFIED_TC, "_8 = &(_2.3: u64);", "_8 = &(_2.2: u64);"),
    (VERIFIED_TC, HIGH_TC_STORE,
     "((*_1).56: std::option::Option<message::TimeoutCert>) = move _9;\n        goto -> bb7;"),
    (NEWER, "_0 = Gt(move _3, move _4);", "_0 = Ge(move _3, move _4);"),
    # The TC parameter is written before it is read again.
    (VERIFIED_TC, "        _18 = copy ((_19 as Some).0: u64);",
     "        (_2.3: u64) = const 0_u64;\n        _18 = copy ((_19 as Some).0: u64);"),
    # The forward branch: `justify` no longer suppresses it; `send` replaced by another call.
    (VERIFIED_TC, "switchInt(copy _3) -> [0: bb20, otherwise: bb25];",
     "switchInt(copy _3) -> [0: bb20, otherwise: bb20];"),
    (VERIFIED_TC, "_38 = Core::send(copy _1, move _39, move _40)", "_38 = Core::broadcast(copy _1, move _40)"),
    # A new caller of `on_verified_tc` (from `on_tc`, entered as a justify TC).
    (ON_TC, "on_verified_tc(copy _1, move _18, const false)", "on_verified_tc(copy _1, move _18, const true)"),
    # An unknown block.
    (VERIFIED_TC, "    bb0: {", "    bb900: {\n        return;\n    }\n\n    bb0: {"),
    # A function-pointer use of `on_verified_tc`.
    (LOCAL_FAULT, "        return;",
     "        _9 = timeout::<impl Core>::on_verified_tc as fn(&mut Core, TimeoutCert, bool) (PointerCoercion);\n"
     "        return;"),
])
def test_check_rejects_changed_semantics(gate, reducer_mir, monkeypatch, header, old, new):
    mutated = replace_in_item(reducer_mir, header, old, new)
    with pytest.raises(gate.Unsupported):
        gate.generate(mutated)
    monkeypatch.setattr(gate.reader, "compile_mir", lambda: mutated)
    assert gate.main(["--check"]) == 1


def test_check_rejects_swapped_on_qc_and_checked_add(gate, reducer_mir, monkeypatch):
    mutated = replace_all_in_item(reducer_mir, VERIFIED_TC, SWAPPED)
    with pytest.raises(gate.Unsupported):
        gate.generate(mutated)
    monkeypatch.setattr(gate.reader, "compile_mir", lambda: mutated)
    assert gate.main(["--check"]) == 1


def test_new_caller_fails_the_inventory(gate, reducer_mir):
    mutated = replace_in_item(reducer_mir, ON_TC, "on_verified_tc(copy _1, move _18, const false)",
                              "on_verified_tc(copy _1, move _18, const true)")
    with pytest.raises(gate.Unsupported, match="callers"):
        gate.callers(mutated)


def test_function_pointer_is_unclassified(gate, reducer_mir):
    mutated = replace_in_item(
        reducer_mir, LOCAL_FAULT, "        return;",
        "        _9 = timeout::<impl Core>::on_verified_tc as fn(&mut Core, TimeoutCert, bool) (PointerCoercion);\n"
        "        return;")
    with pytest.raises(gate.Unsupported, match="unclassified use of on_verified_tc"):
        gate.callers(mutated)


def test_written_parameter_fails(gate, reducer_mir):
    mutated = replace_in_item(reducer_mir, VERIFIED_TC, "        _18 = copy ((_19 as Some).0: u64);",
                              "        _42 = &mut _2;\n        _18 = copy ((_19 as Some).0: u64);")
    with pytest.raises(gate.Unsupported):
        gate.generate(mutated)
    with pytest.raises(gate.Unsupported, match="parameter _2 written"):
        gate._unwritten(mutated)
