"""Regenerate the compiled timeout pool value links and exercise their MIR trust boundary."""

import importlib
import os
from pathlib import Path

import pytest


@pytest.fixture
def gate(monkeypatch):
    monkeypatch.syspath_prepend(str(Path(__file__).resolve().parents[2] / "scripts/formal"))
    return importlib.import_module("sumeragi_timeout_link_mir")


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


SIGN = "::sign_timeout(_1: &mut Core, _2: u64)"
RESERVED = "::sign_timeout::{closure#1}(_1:"
CARRY_LOCK = "::sign_timeout::{closure#4}(_1:"
CARRY_RECORD = "::sign_timeout::{closure#5}(_1:"
CARRY_FILTER = "::sign_timeout::{closure#6}(_1:"
BUILD = "::build_timeout(_1: &mut Core, _2: Me, _3: u64, _4: std::option::Option<Qc>)"
RESTORE = "::restore_round(_1: &mut Core, _2: SafetyRecord)"
RESTORE_BUILD = "::restore_round::{closure#2}(_1:"
RESTORE_SAME = "::restore_round::{closure#7}(_1:"
# A row of `restore_round` outside the blocks `sumeragi_timeout_pool_mir.py` pins.
UNPINNED = "_74 = copy (_2.7: std::option::Option<safety::RecordedVote>);"


def test_regenerates(gate, reducer_mir):
    assert gate.generate(reducer_mir) == gate.OUTPUT.read_text(encoding="utf-8")


def test_check_passes(gate, reducer_mir, monkeypatch):
    monkeypatch.setattr(gate.reader, "compile_mir", lambda: reducer_mir)
    assert gate.main(["--check"]) == 0


def test_reads_comparison_and_constant(gate, reducer_mir):
    assert gate.extracted(reducer_mir) == {"reserved": "Eq", "kept": "false"}


def test_changed_comparison_reaches_lean(gate, reducer_mir, monkeypatch):
    # The reservation of a different view would be reused. The signing tiles accept a changed
    # relation (it reaches their generated formula); here it reaches `ownReserved`.
    mutated = replace_in_item(reducer_mir, RESERVED, "_0 = Eq(move _3, move _4);", "_0 = Ne(move _3, move _4);")
    assert "decide (t.view ≠ w)" not in gate.generate(reducer_mir)
    assert "decide (t.view ≠ w)" in gate.generate(mutated)
    monkeypatch.setattr(gate.reader, "compile_mir", lambda: mutated)
    assert gate.main(["--check"]) == 1


@pytest.mark.parametrize(("header", "old", "new"), [
    # `timeout_insert` receives another value than `build_timeout`'s payload.
    (SIGN, "_62 = move _46;", "_62 = move _51;"),
    # The carried QC falls back to another `Core` field than the lock.
    (SIGN, "_36 = &((*_1).56: std::option::Option<message::Qc>);",
     "_36 = &((*_1).55: std::option::Option<message::Qc>);"),
    # The reservation's QC is dropped.
    (CARRY_RECORD, "_0 = move (_2.1: std::option::Option<message::Qc>);", "_0 = const std::option::Option::<Qc>::None;"),
    # The MS8 mutation: the carried QC is filtered out.
    (CARRY_FILTER, "_0 = Not(const false);", "_0 = Not(const true);"),
    # The fallback clones another value.
    (CARRY_LOCK, "_0 = <std::option::Option<Qc> as Clone>::clone(copy _2)",
     "_0 = <std::option::Option<Qc> as Default>::default()"),
    # The vote carries no QC, or the view as its height.
    (BUILD, "view: copy _3, high_pqc: move _25", "view: copy _3, high_pqc: const std::option::Option::<Qc>::None"),
    (BUILD, "_24 = copy ((*_1).20: u64);", "_24 = copy ((*_1).21: u64);"),
    # The restored insertion bypasses the `same_height(h0)` filter, or rebuilds without the QC.
    (RESTORE, "timeout_insert(copy _1, copy _128)", "timeout_insert(copy _1, copy _40)"),
    (RESTORE_BUILD, "_5 = move (_2.1: std::option::Option<message::Qc>);", "_5 = const std::option::Option::<Qc>::None;"),
    (RESTORE_SAME, "_0 = Core::same_height(copy _4, move _3)", "_0 = Core::same_height(copy _4, const 0_u64)"),
    # The record parameter is written outside the pinned blocks.
    (RESTORE, UNPINNED, "(_2.9: std::option::Option<safety::RecordedTimeout>) = "
     "const std::option::Option::<RecordedTimeout>::None;\n        " + UNPINNED),
])
def test_check_rejects_changed_semantics(gate, reducer_mir, monkeypatch, header, old, new):
    mutated = replace_in_item(reducer_mir, header, old, new)
    with pytest.raises(gate.Unsupported):
        gate.generate(mutated)
    monkeypatch.setattr(gate.reader, "compile_mir", lambda: mutated)
    assert gate.main(["--check"]) == 1


def test_record_write_is_caught_by_the_own_check(gate, reducer_mir):
    mutated = replace_in_item(reducer_mir, RESTORE, UNPINNED,
                              "(_2.9: std::option::Option<safety::RecordedTimeout>) = "
                              "const std::option::Option::<RecordedTimeout>::None;\n        " + UNPINNED)
    with pytest.raises(gate.Unsupported, match="timeout link MIR: restore_round: write through _2"):
        gate.generate(mutated)


@pytest.mark.parametrize(("header", "old", "new", "message"), [
    (SIGN, "_62 = move _46;", "_62 = move _51;", "sign_timeout: _62 = move _51"),
    (SIGN, "_52 = &_46;", "_52 = &mut _46;", "sign_timeout: _46 borrowed mutably"),
    (SIGN, "        _62 = move _46;", "        Deinit(_46);\n        _62 = move _46;", "sign_timeout: _46 reset"),
    (SIGN, "_48 = move _32;", "_48 = move _33;", "sign_timeout: _48 = move _33"),
    (SIGN, "switchInt(move _49) -> [1: bb27, 0: bb28, otherwise: bb50];",
     "switchInt(move _49) -> [0: bb27, 1: bb28, otherwise: bb50];", "sign_timeout: bb27 is not arm 1"),
    (BUILD, "_24 = copy ((*_1).20: u64);", "_24 = copy ((*_1).21: u64);", "build_timeout: _24"),
    (BUILD, "_25 = move _4;", "_25 = const std::option::Option::<Qc>::None;", "build_timeout: _25"),
    (RESERVED, "_3 = copy ((*_5).0: u64);", "_3 = copy ((*_5).1: u64);", "unreviewed sign_timeout::{closure#1}"),
    (RESTORE, "_103 = copy ((*_1).20: u64);", "_103 = copy ((*_1).21: u64);", "restore_round: _103"),
    (RESTORE, "_123 = move _68;", "_123 = move _69;", "restore_round: _123 = move _69"),
    (RESTORE, "_128 = move ((_122 as Some).0: message::TimeoutVote);",
     "_128 = move ((_122 as None).0: message::TimeoutVote);", "restore_round: _128"),
    (RESTORE_BUILD, "_4 = copy (_2.0: u64);", "_4 = const 0_u64;", "unreviewed restore_round::{closure#2}"),
])
def test_own_checks_fail_closed(gate, reducer_mir, monkeypatch, header, old, new, message):
    """With the reused tile and pool checks disabled, the translator's own flow checks still reject."""
    monkeypatch.setattr(gate.signing, "_ct_checked", lambda mir: None)
    monkeypatch.setattr(gate.timeout_pool, "generate", lambda mir: None)
    mutated = replace_in_item(reducer_mir, header, old, new)
    with pytest.raises(gate.Unsupported, match="timeout link MIR: " + message.replace("(", r"\(")
                       .replace(")", r"\)").replace("[", r"\[").replace("{", r"\{").replace("}", r"\}")):
        gate.generate(mutated)


def test_own_reading_of_the_filter_constant(gate, reducer_mir, monkeypatch):
    """The MS8 constant is read, not assumed: without the reused tile check it reaches Lean."""
    monkeypatch.setattr(gate.signing, "_ct_checked", lambda mir: None)
    monkeypatch.setattr(gate.timeout_pool, "generate", lambda mir: None)
    mutated = replace_in_item(reducer_mir, CARRY_FILTER, "_0 = Not(const false);", "_0 = Not(const true);")
    assert "fun _ => !true" in gate.generate(mutated)
    assert "fun _ => !false" in gate.generate(reducer_mir)


@pytest.mark.parametrize(("header", "old", "new"), [
    # An unknown statement form on the insertion path.
    (SIGN, "        _62 = move _46;", "        Deinit(_46);\n        _62 = move _46;"),
    # A changed field layout of the pooled vote.
    (BUILD, "signer: move _26, sig: copy _20 }", "sig: copy _20, signer: move _26 }"),
])
def test_unknown_shapes_are_unsupported(gate, reducer_mir, header, old, new):
    mutated = replace_in_item(reducer_mir, header, old, new)
    with pytest.raises(gate.Unsupported):
        gate.generate(mutated)
