"""Regenerate the compiled lock rule and exercise its MIR trust boundary."""

import importlib
import os
from pathlib import Path

import pytest


@pytest.fixture
def gate(monkeypatch):
    monkeypatch.syspath_prepend(str(Path(__file__).resolve().parents[2] / "scripts/formal"))
    return importlib.import_module("sumeragi_learn_mir")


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


ON_QC = "::on_qc(_1: &mut Core, _2: Qc, _3: PqcVia)"
CHEAP = "::on_qc::{closure#0}(_1:"
RAISE = "::on_qc::{closure#3}(_1:"
ON_TIMEOUT = "::on_timeout(_1: &mut Core, _2: TimeoutVote)"
ON_TC = "::on_tc(_1: &mut Core, _2: TimeoutCert)"
ON_VERIFIED_TC = "::on_verified_tc(_1: &mut Core, _2: TimeoutCert, _3: bool)"
ON_STATUS = "::on_status(_1: &mut Core, _2: &types::PublicKey, _3: Status)"


def test_regenerates(gate, reducer_mir):
    assert gate.generate(reducer_mir) == gate.OUTPUT.read_text(encoding="utf-8")


def test_check_passes(gate, reducer_mir, monkeypatch):
    monkeypatch.setattr(gate.reader, "compile_mir", lambda: reducer_mir)
    assert gate.main(["--check"]) == 0


@pytest.mark.parametrize(("header", "old", "new", "lean"), [
    # A non-strict lock increase would replace the lock by an equal view.
    (RAISE, "_0 = Gt(move _3, move _4)", "_0 = Ge(move _3, move _4)", "i.qc.fields.view ≥ c.fields.view"),
    # A certificate of another height would pass the guard.
    (ON_QC, "_14 = Ne(move _15, move _16)", "_14 = Eq(move _15, move _16)", "i.qc.fields.height == i.height"),
    # The wire cheap reject would let an equal view through to the verifier.
    (CHEAP, "_0 = Ge(move _3, move _4)", "_0 = Gt(move _3, move _4)", "c.fields.view > i.qc.fields.view"),
    (ON_QC, "_78 = Gt(copy _27, move _79)", "_78 = Ge(copy _27, move _79)", "decide (w ≥ i.viewA)"),
    (ON_QC, "_97 = Eq(copy _27, move _98)", "_97 = Ne(copy _27, move _98)", "decide (w != i.viewC)"),
    (ON_TIMEOUT, "_3 = Ne(move _4, move _5)", "_3 = Eq(move _4, move _5)", "i.height == i.coreHeight"),
    (ON_TC, "_4 = Ne(move _5, move _6)", "_4 = Eq(move _5, move _6)", "i.tcHeight == i.height"),
])
def test_changed_comparison_reaches_lean(gate, reducer_mir, header, old, new, lean):
    assert lean not in gate.generate(reducer_mir)
    assert lean in gate.generate(replace_in_item(reducer_mir, header, old, new))


@pytest.mark.parametrize(("header", "old", "new"), [
    # Skip verification on the wire route.
    (ON_QC, "switchInt(move _25) -> [0: bb80, otherwise: bb16];", "switchInt(move _25) -> [0: bb16, otherwise: bb16];"),
    # Store the lock whatever the comparison says.
    (ON_QC, "switchInt(move _59) -> [0: bb37, otherwise: bb33];", "switchInt(move _59) -> [0: bb33, otherwise: bb33];"),
    # Drop the awaiting guard.
    (ON_QC, "switchInt(move _13) -> [0: bb8, otherwise: bb80];", "switchInt(move _13) -> [0: bb8, otherwise: bb8];"),
    # on_timeout passes the carried QC on without verifying it.
    (ON_TIMEOUT, "switchInt(move _34) -> [0: bb34, otherwise: bb17];", "switchInt(move _34) -> [0: bb17, otherwise: bb17];"),
    # on_tc enters on_verified_tc whatever verify_tc_cached returned.
    (ON_TC, "switchInt(move _25) -> [0: bb17, otherwise: bb16];", "switchInt(move _25) -> [0: bb16, otherwise: bb16];"),
    # The TC route becomes the formed route.
    (ON_VERIFIED_TC, "_41 = PqcVia::Tc;", "_41 = PqcVia::Formed;"),
    # A status QC is passed as locally formed.
    (ON_STATUS, "_100 = PqcVia::Wire;", "_100 = PqcVia::Formed;"),
    # The promoted constant compared as the wire route changes.
    ("::on_qc::promoted[4]: &PqcVia", "_1 = PqcVia::Wire;", "_1 = PqcVia::Timeout;"),
])
def test_check_rejects_changed_semantics(gate, reducer_mir, monkeypatch, header, old, new):
    mutated = replace_in_item(reducer_mir, header, old, new)
    with pytest.raises(gate.Unsupported):
        gate.generate(mutated)
    monkeypatch.setattr(gate.reader, "compile_mir", lambda: mutated)
    assert gate.main(["--check"]) == 1


@pytest.mark.parametrize(("header", "old", "new"), [
    # An unknown block.
    (ON_QC, "    bb0: {", "    bb900: {\n        return;\n    }\n\n    bb0: {"),
    # A new writer of the lock in another handler.
    (ON_STATUS, "    bb0: {\n", "    bb0: {\n        _98 = &mut ((*_1).56: std::option::Option<message::Qc>);\n"),
    # A new writer of the held proposal.
    (ON_STATUS, "    bb0: {\n", "    bb0: {\n        ((*_1).34: std::option::Option<machine::Held>) = move _98;\n"),
])
def test_unknown_shapes_and_writers_are_unsupported(gate, reducer_mir, header, old, new):
    mutated = replace_in_item(reducer_mir, header, old, new)
    with pytest.raises(gate.Unsupported):
        gate.generate(mutated)


def test_unclassified_call_is_unsupported(gate, reducer_mir):
    # A new on_qc call with an argument shape the inventory does not know.
    mutated = replace_in_item(reducer_mir, ON_STATUS, "    bb0: {\n",
                              "    bb0: {\n        _97 = votes::<impl Core>::on_qc(copy _1, copy _96, copy _95) -> [return: bb1, unwind continue];\n    }\n\n    bb902: {\n")
    with pytest.raises(gate.Unsupported):
        gate.generate(mutated)


def one_statement(statement):
    return ("fn handler(_1: &mut Core, _2: Core) -> () {\n    let mut _3: Core;\n\n"
            f"    bb0: {{\n        {statement}\n        return;\n    }}\n}}\n")


@pytest.fixture
def layout(gate, monkeypatch):
    monkeypatch.setattr(gate.common, "layout", lambda mir, typ: {"high_pqc": 56, "high_tc": 57, "proposal": 34})


LOCK = "((*_1).56: std::option::Option<message::Qc>)"
CERT = "((*_1).57: std::option::Option<message::TimeoutCert>)"
HELD = "((*_1).34: std::option::Option<machine::Held>)"
CAPTURED = "((*(_1.0: &mut machine::Core)).56: std::option::Option<message::Qc>)"


@pytest.mark.parametrize(("statement", "rows"), [
    (f"{LOCK} = move _2;", ["handler | Core.high_pqc = move _;"]),
    (f"_3 = &mut {CERT};", ["handler | _ = &mut Core.high_tc;"]),
    (f"drop({HELD}) -> [return: bb1, unwind: bb2];", ["handler | drop(Core.proposal);"]),
    # Reads leave the field unchanged through any projection.
    (f"_3 = &{CAPTURED};", []),
    (f"_3 = copy ((({LOCK} as Some).0: message::Qc).2: u64);", []),
    (f"_3 = discriminant({HELD});", []),
])
def test_writer_scan_lists_direct_writes_and_skips_reads(gate, layout, statement, rows):
    assert gate.writers(one_statement(statement)) == rows


@pytest.mark.parametrize("statement", [
    f"(({LOCK} as Some).0: message::Qc) = move _2;",
    f"((({LOCK} as Some).0: message::Qc).2: u64) = const 7_u64;",
    f"((({LOCK} as Some).0: message::Qc).3: [u8; 32])[_3] = const 0_u8;",
    f"_3 = &mut (({LOCK} as Some).0: message::Qc);",
    f"_3 = &raw mut (({CERT} as Some).0: message::TimeoutCert);",
    f"drop((({CERT} as Some).0: message::TimeoutCert)) -> [return: bb1, unwind: bb2];",
    f"{CAPTURED} = move _2;",
    f"_3 = &mut {CAPTURED};",
    f"_3 = &raw const {LOCK};",
    f"discriminant({HELD}) = 0;",
])
def test_writer_scan_refuses_nested_and_unknown_projections(gate, layout, statement):
    with pytest.raises(gate.Unsupported, match="nested projection|unknown use"):
        gate.writers(one_statement(statement))
