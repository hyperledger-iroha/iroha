"""Regenerate the compiled own-message resends and exercise their MIR trust boundary."""

import importlib
import os
from pathlib import Path

import pytest


@pytest.fixture
def gate(monkeypatch):
    monkeypatch.syspath_prepend(str(Path(__file__).resolve().parents[2] / "scripts/formal"))
    return importlib.import_module("sumeragi_resend_mir")


@pytest.fixture
def reducer_mir(request):
    """The pinned reducer MIR: a retained file named by `SUMERAGI_REDUCER_MIR`, or a fresh compile."""
    retained = os.environ.get("SUMERAGI_REDUCER_MIR")
    if retained:
        return Path(retained).read_text(encoding="utf-8")
    return request.getfixturevalue("sumeragi_reducer_mir")


def replace_in_item(mir, header, old, new):
    """Require one mutation at one instruction in the named function."""
    items = [line for line in mir.splitlines()
             if line.startswith(("fn ", "const ")) and header in line]
    assert len(items) == 1, (header, items)
    start = mir.index(items[0] + "\n")
    end = mir.index("\n}\n", start) + 2
    body = mir[start:end]
    assert body.count(old) == 1, (header, old)
    return mir[:start] + body.replace(old, new) + mir[end:]


RAISE = "::raise_stage(_1: &mut Core, _2: u8)"
RAISE_FILTER = "::raise_stage::{closure#0}(_1:"
RETRANSMIT = "::retransmit_tick(_1: &mut Core)"
REBROADCAST = "::rebroadcast(_1: &mut Core)"
SAME_VIEW = "::rebroadcast::{closure#1}(_1:"
ROUTE = "::route(_1: &mut Core, _2: &Vote)"
REPUSH = "::repush_proposal(_1: &mut Core)"


def test_regenerates(gate, reducer_mir):
    assert gate.generate(reducer_mir) == gate.OUTPUT.read_text(encoding="utf-8")


def test_check_passes(gate, reducer_mir, monkeypatch):
    monkeypatch.setattr(gate.reader, "compile_mir", lambda: reducer_mir)
    assert gate.main(["--check"]) == 0


@pytest.mark.parametrize(("header", "old", "new", "before", "after"), [
    # raise_stage would route the own Commit in the Prepare slot.
    (RAISE, "_9 = &(((*_1).40: machine::Mine).1: ", "_9 = &(((*_1).40: machine::Mine).2: ",
     "(Slot.prepare, prepare.filter", "(Slot.prepare, commit.filter"),
    # retransmit_tick would retransmit the own Prepare in the Commit slot.
    (RETRANSMIT, "_25 = &(((*_1).40: machine::Mine).2: ", "_25 = &(((*_1).40: machine::Mine).1: ",
     "| .commit => commit)", "| .commit => prepare)"),
    # rebroadcast would send another Mine field.
    (REBROADCAST, "_33 = &(((*_1).40: machine::Mine).3: ", "_33 = &(((*_1).40: machine::Mine).0: ",
     "then timeout.filter", "then proposal.filter"),
])
def test_changed_source_reaches_lean(gate, reducer_mir, header, old, new, before, after):
    original = gate.generate(reducer_mir)
    assert before in original and after not in original
    assert after in gate.generate(replace_in_item(reducer_mir, header, old, new))


@pytest.mark.parametrize(("header", "old", "new", "message"), [
    # The Prepare would be re-sent although its phase QC is held.
    (RAISE_FILTER, "_0 = Not(move _3);", "_0 = copy _3;", "raise_stage::{closure#0} body"),
    # raise_stage routes the slot index's option instead of the present vote.
    (RAISE, "_32 = &_29;", "_32 = &_28;", "raise_stage bb16"),
    # rebroadcast sends whatever the fence says.
    (REBROADCAST, "switchInt(move _36) -> [0: bb30, otherwise: bb25];",
     "switchInt(move _36) -> [0: bb25, otherwise: bb25];", "rebroadcast bb24"),
    # The re-sent timeout need not be of the current view.
    (SAME_VIEW, "_0 = Eq(move _3, move _4);", "_0 = Ne(move _3, move _4);", "rebroadcast::{closure#1} body"),
    # A timeout continues to run, but the old Prepare recovery pulse disappears.
    (REBROADCAST, "prepare_replay::<impl Core>::replay_prepare(copy _1)",
     "timers::<impl Core>::repush_proposal(copy _1)", "signing trace MIR: release sites"),
    # The same release site is still reachable, but now runs twice per tick.
    (REBROADCAST, "timers::<impl Core>::repush_proposal(copy _1)",
     "prepare_replay::<impl Core>::replay_prepare(copy _1)", "rebroadcast bb31"),
    # route starts signing.
    (ROUTE, "    bb14: {\n        return;",
     "    bb14: {\n        _30 = timeout::<impl Core>::sign_timeout(copy _1, const 0_u64) -> [return: bb11, unwind continue];",
     None),
    # A new normal block in retransmit_tick.
    (RETRANSMIT, "    bb0: {\n", "    bb900: {\n        return;\n    }\n\n    bb0: {\n", None),
])
def test_check_rejects_changed_semantics(gate, reducer_mir, monkeypatch, header, old, new, message):
    mutated = replace_in_item(reducer_mir, header, old, new)
    with pytest.raises(gate.Unsupported) as raised:
        gate.generate(mutated)
    if message:
        assert message in str(raised.value)
    monkeypatch.setattr(gate.reader, "compile_mir", lambda: mutated)
    assert gate.main(["--check"]) == 1


def test_proposal_resend_reaching_a_signer_is_unsupported(gate, reducer_mir):
    mutated = replace_in_item(
        reducer_mir, REPUSH, "    bb0: {\n",
        "    bb0: {\n        _900 = proposal::<impl Core>::try_prepare(copy _1) -> [return: bb1, unwind continue];\n    }\n\n    bb901: {\n")
    with pytest.raises(gate.Unsupported):
        gate.generate(mutated)


def test_cloned_vote_cannot_substitute_another_signature(gate, reducer_mir):
    altered = replace_in_item(
        reducer_mir, "::clone(_1: &Vote)", "sig: move _18", "sig: move _16")
    with pytest.raises(gate.Unsupported, match="unreviewed vote clone"):
        gate.generate(altered)
