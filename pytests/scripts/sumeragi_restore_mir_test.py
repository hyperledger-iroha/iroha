"""Differential and unsupported-MIR controls for the startup restore translator."""

import importlib
import os
import re
from pathlib import Path

import pytest


@pytest.fixture
def gate(monkeypatch):
    scripts = Path(__file__).resolve().parents[2] / "scripts/formal"
    monkeypatch.syspath_prepend(str(scripts))
    return importlib.import_module("sumeragi_restore_mir")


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
RESTART = r"^fn restart::<impl at crates/iroha_sumeragi/src/machine/restart\.rs:[^\n>]+>::"


def test_regenerates_checked_program(gate, mir):
    assert gate.generate(mir) == gate.OUTPUT.read_text(encoding="utf-8")


def test_check_flag_accepts_and_rejects(gate, mir, tmp_path, monkeypatch):
    source = tmp_path / "reducer.mir"
    source.write_text(mir, encoding="utf-8")
    assert gate.main(["--check", "--mir", str(source)]) == 0
    stale = tmp_path / "Stale.lean"
    stale.write_text("stale\n", encoding="utf-8")
    monkeypatch.setattr(gate, "OUTPUT", stale)
    assert gate.main(["--check", "--mir", str(source)]) == 1


@pytest.mark.parametrize("header,before,after", [
    # A changed comparison in `classify`.
    (SAFETY + r"classify\(", "_7 = Le(move _8, copy _2);", "_7 = Lt(move _8, copy _2);"),
    # The R4 test against `t + 1`.
    (SAFETY + r"classify\(", "_11 = Eq(move _12, move _13);", "_11 = Ne(move _12, move _13);"),
    # A different abstention floor.
    (SAFETY + r"abstain_below\(", "_0 = copy ((*_5).3: u64);", "_0 = copy ((*_5).0: u64);"),
    # The entered height.
    (RESTART + r"restore\(", "saturating_add(copy _58, const 1_u64)", "saturating_add(copy _58, const 2_u64)"),
    # The late-entry flag.
    (RESTART + r"restore\(", "enter_height(copy _1, move _93, const true)", "enter_height(copy _1, move _93, const false)"),
    # Missing the repeated record check or visiting the high twice would leave an alternate unchecked.
    (RESTART + r"record_round_certificates_verify\(", "switchInt(move _18) -> [0: bb17, otherwise: bb16]",
     "switchInt(move _18) -> [0: bb17, otherwise: bb17]"),
    (RESTART + r"record_round_certificates_verify\(", "_26 = &((*_2).12:", "_26 = &((*_2).11:"),
    (RESTART + r"record_round_certificates_verify::\{closure#3\}\(", "_6 = &((*_2).3:", "_6 = &((*_2).2:"),
    # Two signature checks in the other order.
    (RESTART + r"record_round_certificates_verify\(",
     "_3 = SafetyRecord::prepare_signature_verifies(copy _2, copy _4)",
     "_3 = SafetyRecord::proposal_signature_verifies(copy _2, copy _4)"),
    # The tip read after the R5 install replaced by the one before it.
    (RESTART + r"restore\(", "_93 = core::num::<impl u64>::saturating_add(copy _58,",
     "_93 = core::num::<impl u64>::saturating_add(copy _25,"),
])
def test_semantic_mutations_change_the_program(gate, mir, header, before, after):
    original = gate.generate(mir)
    try:
        mutated = gate.generate(change(mir, header, before, after))
    except gate.Unsupported:
        return
    assert mutated != original


@pytest.mark.parametrize("header,before,after", [
    # Dropping the `unanchored` store.
    (RESTART + r"restore\(", "        ((*_70).3: bool) = move _75;\n", ""),
    # Dropping the `restore` store.
    (RESTART + r"restore\(", "        ((*_70).4: std::option::Option<safety::SafetyRecord>) = move _77;\n        _81 = &mut _59;",
     "        _81 = &mut _59;"),
])
def test_dropped_store_changes_the_program(gate, mir, header, before, after):
    original = gate.generate(mir)
    try:
        mutated = gate.generate(change(mir, header, before, after))
    except gate.Unsupported:
        return
    assert mutated != original


def test_reordered_calls_change_the_program(gate, mir):
    """Swap the two R5 halts' reasons and the order of the two key-field writes."""
    original = gate.generate(mir)
    swapped = change(mir, RESTART + r"restore\(",
                     "        ((*_70).2: u64) = move _73;\n        _76 = &_72;\n        _75 = RestartPlan::unanchored(move _76) -> [return: bb47, unwind: bb67];",
                     "        _76 = &_72;\n        _75 = RestartPlan::unanchored(move _76) -> [return: bb47, unwind: bb67];")
    swapped = change(swapped, RESTART + r"restore\(",
                     "        ((*_70).3: bool) = move _75;\n",
                     "        ((*_70).3: bool) = move _75;\n        ((*_70).2: u64) = move _73;\n")
    try:
        mutated = gate.generate(swapped)
    except gate.Unsupported:
        return
    assert mutated != original


@pytest.mark.parametrize("header,before,after", [
    # An unknown statement.
    (SAFETY + r"classify\(", "_18 = const false;\n        _4 = discriminant(_1);",
     "_18 = const false;\n        _19 = Frobnicate(copy _2);\n        _4 = discriminant(_1);"),
    # An unknown call.
    (SAFETY + r"unanchored\(", "_0 = const false;\n        goto -> bb3;",
     "_0 = core::hint::black_box::<bool>(const false) -> [return: bb3, unwind continue];"),
    # An unknown terminator.
    (RESTART + r"restore\(", "        goto -> bb6;\n    }\n\n    bb78", "        tailcall bb6;\n    }\n\n    bb78"),
    # A write to an unexpected key field.
    (RESTART + r"restore\(", "((*_70).2: u64) = move _73;", "((*_70).1: u64) = move _73;"),
    # A new local fault outside the plan.
    (SAFETY + r"local_fault\(", "_3 = LocalFault::RecordMissing;", "_3 = LocalFault::KeyConflict { height: const 0_u64 };"),
])
def test_unknown_shapes_are_rejected(gate, mir, header, before, after):
    with pytest.raises(gate.Unsupported):
        gate.generate(change(mir, header, before, after))


def test_unreachable_extra_block_is_rejected(gate, mir):
    header = SAFETY + r"unanchored\("
    (start,) = re.compile(header, re.M).finditer(mir)
    end = mir.index("\n}", start.end())
    mutated = mir[:end] + "\n\n    bb9: {\n        _0 = const true;\n        return;\n    }" + mir[end:]
    with pytest.raises(gate.Unsupported):
        gate.generate(mutated)


def test_loop_body_without_backedge_is_rejected(gate, mir):
    mutated = change(mir, RESTART + r"restore\(", "    bb81: {\n        goto -> bb56;", "    bb81: {\n        goto -> bb59;")
    with pytest.raises(gate.Unsupported):
        gate.generate(mutated)
