"""Regenerate the vote pool writer inventory and exercise its MIR trust boundary."""

import importlib
import os
from pathlib import Path

import pytest


@pytest.fixture
def gate(monkeypatch):
    monkeypatch.syspath_prepend(str(Path(__file__).resolve().parents[2] / "scripts/formal"))
    return importlib.import_module("sumeragi_vote_pool_writers_mir")


@pytest.fixture
def reducer_mir(request):
    """The pinned reducer MIR: a retained file named by `SUMERAGI_REDUCER_MIR`, or a fresh compile."""
    retained = os.environ.get("SUMERAGI_REDUCER_MIR")
    if retained:
        return Path(retained).read_text(encoding="utf-8")
    return request.getfixturevalue("sumeragi_reducer_mir")


def replace_in_item(mir, header, old, new):
    """Require one mutation at one instruction in the named function."""
    items = [line for line in mir.splitlines() if line.startswith("fn ") and header in line]
    assert len(items) == 1, (header, items)
    start = mir.index(items[0] + "\n")
    end = mir.index("\n}\n", start) + 2
    body = mir[start:end]
    assert body.count(old) == 1, (header, old)
    return mir[:start] + body.replace(old, new) + mir[end:]


ON_QC = "::on_qc(_1: &mut Core, _2: Qc, _3: PqcVia)"
ON_VOTE = "::on_vote(_1: &mut Core, _2: Vote)"
ADVANCE = "::advance_to(_1: &mut Core, _2: u64, _3: bool)"
ENTER = "::enter_height(_1: &mut Core, _2: u64, _3: bool)"
RETAIN_CLOSURE = "::retain_views::{closure#0}("
ON_VOTE_GET = "_60 = &((*_1).54: machine::votes::Pools);"
ON_VOTE_INSERT = "_85 = votes::<impl Core>::pool_insert(copy _1, copy _86) -> [return: bb42, unwind continue];"
ADVANCE_BORROW = "_19 = &mut ((*_1).54: machine::votes::Pools);"
ADVANCE_RETAIN = "_18 = Pools::retain_views(move _19, copy _13, move _20) -> [return: bb14, unwind continue];"
ENTER_NEW = "_54 = Pools::new(move _55) -> [return: bb32, unwind: bb88];"
CLOSURE_RANGE = "_6 = std::ops::RangeInclusive::<u64>::new(move _7, move _8) -> [return: bb1, unwind continue];"


def test_regenerates(gate, reducer_mir):
    assert gate.generate(reducer_mir) == gate.OUTPUT.read_text(encoding="utf-8")


def test_check_passes(gate, reducer_mir, monkeypatch):
    monkeypatch.setattr(gate.reader, "compile_mir", lambda: reducer_mir)
    assert gate.main(["--check"]) == 0


def test_inventory(gate, reducer_mir):
    text = gate.generate(reducer_mir)
    for row in ('("timeout.rs::advance_to", .borrowMut)', '("votes.rs::pool_insert", .borrowMut)',
                '("restart.rs::blank", "new")', '("timeout.rs::advance_to", "retain_views")',
                '("votes.rs::on_vote", .remote)', '("votes.rs::cast_vote", .own)',
                '("restart.rs::restore_round", .own)'):
        assert row in text
    assert sum(1 for line in text.splitlines() if line.startswith('  ("')) == (
        len(gate.MUTATIONS) + len(gate.POOL_CALLS) + len(gate.POOL_INSERT_CALLERS))


@pytest.mark.parametrize(("header", "old", "new"), [
    # A new function that borrows the vote pool mutably.
    (ON_QC, "_25 = Core::verify_qc_cached(copy _1, copy _26) -> [return: bb15, unwind: bb89];",
     "_999 = &mut ((*_1).54: machine::votes::Pools);\n"
     "        _25 = Core::verify_qc_cached(copy _1, copy _26) -> [return: bb15, unwind: bb89];"),
    # A shared borrow turned into a mutable one.
    (ON_VOTE, ON_VOTE_GET, "_60 = &mut ((*_1).54: machine::votes::Pools);"),
    # A raw borrow escapes the inventory.
    (ON_VOTE, ON_VOTE_GET, "_60 = &raw const ((*_1).54: machine::votes::Pools);"),
    # A dropped writer access.
    (ADVANCE, ADVANCE_BORROW, "_19 = &mut _999;"),
    # A direct insertion that bypasses `pool_insert`.
    (ADVANCE, ADVANCE_RETAIN, "_18 = Pools::insert(move _19, move _20) -> [return: bb14, unwind continue];"),
    # A new caller of `pool_insert`.
    (ON_QC, "_25 = Core::verify_qc_cached(copy _1, copy _26) -> [return: bb15, unwind: bb89];",
     "_25 = votes::<impl Core>::pool_insert(copy _1, copy _26) -> [return: bb15, unwind: bb89];"),
    # A dropped caller of `pool_insert`.
    (ON_VOTE, ON_VOTE_INSERT, "goto -> bb42;"),
    # A function value of `pool_insert` may be called indirectly.
    (ON_VOTE, ON_VOTE_INSERT, ON_VOTE_INSERT + "\n        _999 = votes::<impl Core>::pool_insert as for<'a, 'b> "
     "fn(&'a mut Core, &'b Vote) (PointerCoercion(ReifyFnPointer, Implicit));"),
    # `enter_height` installs a pool that is not fresh.
    (ENTER, ENTER_NEW, "_54 = <Pools as std::clone::Clone>::clone(move _55) -> [return: bb32, unwind: bb88];"),
    # The retain predicate writes the retained value.
    (RETAIN_CLOSURE, CLOSURE_RANGE, "_99 = std::vec::Vec::<std::option::Option<Vote>>::clear(copy _3) "
     "-> [return: bb3, unwind continue];\n    }\n\n    bb3: {\n        " + CLOSURE_RANGE),
    # A whole `Core` written through the receiver replaces the pool without naming it.
    (ON_VOTE, ON_VOTE_GET, ON_VOTE_GET + "\n        (*_1) = move _999;"),
])
def test_unsupported_shape_is_rejected(gate, reducer_mir, header, old, new):
    mutated = replace_in_item(reducer_mir, header, old, new)
    with pytest.raises(gate.Unsupported):
        gate.generate(mutated)


def test_check_fails_closed(gate, reducer_mir, monkeypatch):
    mutated = replace_in_item(reducer_mir, ON_VOTE, ON_VOTE_GET, "_60 = &mut ((*_1).54: machine::votes::Pools);")
    monkeypatch.setattr(gate.reader, "compile_mir", lambda: mutated)
    assert gate.main(["--check"]) == 1
