"""Differential and unsupported-MIR controls for the restored-view translator."""

import importlib
import os
import re
from pathlib import Path

import pytest


@pytest.fixture
def gate(monkeypatch):
    scripts = Path(__file__).resolve().parents[2] / "scripts/formal"
    monkeypatch.syspath_prepend(str(scripts))
    return importlib.import_module("sumeragi_restore_view_mir")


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


RESTART = r"^fn restart::<impl at crates/iroha_sumeragi/src/machine/restart\.rs:[^\n>]+>::"
MAIN = RESTART + r"restore_round\("


def closure(n):
    return RESTART + r"restore_round::\{closure#" + str(n) + r"\}\("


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
    # The view guard `view > self.view` with another comparison.
    (MAIN, "_44 = Gt(copy _31, move _45);", "_44 = Lt(copy _31, move _45);"),
    (MAIN, "_44 = Gt(copy _31, move _45);", "_44 = Ge(copy _31, move _45);"),
    # Its operands swapped.
    (MAIN, "_44 = Gt(copy _31, move _45);", "_44 = Gt(move _45, copy _31);"),
    # The prepare filter `v.view == view` negated.
    (closure(3), "_0 = Eq(move _3, move _4);", "_0 = Ne(move _3, move _4);"),
    # The re-sign as a Commit.
    (closure(5), "_5 = VoteKind::Prepare;", "_5 = VoteKind::Commit;"),
    # The re-signed value's two hashes swapped.
    (closure(5), "_7 = copy (_2.1: types::Hash32);\n        _8 = copy (_2.2: types::Hash32);",
     "_7 = copy (_2.2: types::Hash32);\n        _8 = copy (_2.1: types::Hash32);"),
])
def test_semantic_mutations_change_the_program(gate, mir, header, before, after):
    original = gate.generate(mir)
    try:
        mutated = gate.generate(change(mir, header, before, after))
    except gate.Unsupported:
        return
    assert mutated != original


@pytest.mark.parametrize("header,before,after", [
    # `high_pqc` cloned from `record.parent_commit_qc` instead of `record.lock`.
    (MAIN, "_35 = &(_2.10: std::option::Option<message::Qc>);", "_35 = &(_2.4: std::option::Option<message::Qc>);"),
    # Aliases cannot replace either source of the restored pair.
    (MAIN, "_41 = &(_2.12:", "_41 = &(_2.11:"),
    (MAIN, "_38 = &(_2.11:", "_38 = &(_2.12:"),
    # The view written from the current view instead of the resumed one.
    (MAIN, "((*_1).21: u64) = copy _31;", "((*_1).21: u64) = copy _45;"),
    # The guard reads `Core.height` instead of `Core.view`.
    (MAIN, "_45 = copy ((*_1).21: u64);", "_45 = copy ((*_1).20: u64);"),
    # The prepare filter against the current view instead of the resumed one.
    (MAIN, "_76 = &_31;", "_76 = &_45;"),
    # The re-sign gated on the proposal signature.
    (MAIN, "_78 = &(_2.8: std::option::Option<types::signatures::IndividualWire>);",
     "_78 = &(_2.6: std::option::Option<types::signatures::IndividualWire>);"),
    # The kept Prepare read from another record field.
    (MAIN, "_74 = copy (_2.7: std::option::Option<safety::RecordedVote>);",
     "_74 = copy (_2.5: std::option::Option<safety::RecordedVote>);"),
    # A second view write before the guard.
    (MAIN, "_45 = copy ((*_1).21: u64);", "((*_1).21: u64) = const 0_u64;\n        _45 = copy ((*_1).21: u64);"),
    # A mutable borrow of the record.
    (MAIN, "_43 = &_2;", "_43 = &mut _2;"),
    # The record copied instead of moved into `safety`.
    (MAIN, "_85 = move _2;", "_85 = copy _2;"),
    # An unknown callee for `timeout_view`.
    (MAIN, "_42 = SafetyRecord::timeout_view(move _43)", "_42 = SafetyRecord::frob(move _43)"),
    # A raw pointer to a Core field.
    (MAIN, "_34 = &mut ((*_1).56: std::option::Option<message::Qc>);",
     "_34 = &raw mut ((*_1).56: std::option::Option<message::Qc>);"),
    # A different call in the re-sign closure's unsigned branch.
    (closure(5), "_9 = machine::sync::<impl Core>::want(copy _16, move _10, move _11, move _12)",
     "_9 = propose::<impl Core>::propose(copy _16)"),
    # A call after the restoration writes that reaches the signer state.
    (MAIN, "_100 = machine::sync::<impl Core>::want(copy _1, move _101, move _102, copy _97)",
     "_100 = votes::<impl Core>::try_prepare(copy _1, move _101, move _102, copy _97)"),
    # The rebuilt timeout's view replaced by a constant.
    (closure(2), "_4 = copy (_2.0: u64);", "_4 = const 0_u64;"),
])
def test_unknown_shapes_are_rejected(gate, mir, header, before, after):
    with pytest.raises(gate.Unsupported):
        gate.generate(change(mir, header, before, after))


def test_post_call_reaching_the_signer_state_is_rejected(gate, mir):
    """`want`, called after the restoration writes, must reach no signer or view writer."""
    want = r"^fn machine::sync::<impl at crates/iroha_sumeragi/src/machine/sync\.rs:[^\n>]+>::want\("
    mutated = change(mir, want, "_9 = Core::n(move _10)", "_9 = votes::<impl Core>::try_commit(move _10)")
    with pytest.raises(gate.Unsupported, match="after the safety store"):
        gate.generate(mutated)


def test_unreachable_extra_block_is_rejected(gate, mir):
    (start,) = re.compile(MAIN, re.M).finditer(mir)
    end = mir.index("\n}", start.end())
    mutated = mir[:end] + "\n\n    bb99: {\n        ((*_1).21: u64) = const 0_u64;\n        return;\n    }" + mir[end:]
    with pytest.raises(gate.Unsupported):
        gate.generate(mutated)
