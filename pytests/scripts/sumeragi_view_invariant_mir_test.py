"""Regenerate the compiled view invariant inputs and exercise their MIR trust boundary."""

import importlib
import os
from pathlib import Path

import pytest


@pytest.fixture
def gate(monkeypatch):
    monkeypatch.syspath_prepend(str(Path(__file__).resolve().parents[2] / "scripts/formal"))
    return importlib.import_module("sumeragi_view_invariant_mir")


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


ADVANCE_TO = "::advance_to(_1: &mut Core, _2: u64, _3: bool)"
ON_QC = "::on_qc(_1: &mut Core, _2: Qc, _3: PqcVia)"
ON_VERIFIED_TC = "::on_verified_tc(_1: &mut Core, _2: TimeoutCert, _3: bool)"
TIMEOUT_INSERT = "::timeout_insert(_1: &mut Core, _2: TimeoutVote)"
SIGNED_DEFECT = "::signed_defect(_1: &mut Core, _2: message::Proposal, _3: Defect)"
ON_TICK = "::on_tick(_1: &mut Core)"
RETRANSMIT_TICK = "::retransmit_tick(_1: &mut Core)"
ON_STATUS = "::on_status(_1: &mut Core, _2: &types::PublicKey, _3: Status)"
PRUNE_BODIES = "::prune_bodies(_1: &mut Core)"
ENTER_HEIGHT = "::enter_height(_1: &mut Core, _2: u64, _3: bool)"
SELECT_KEYS = "::select_keys(_1: &mut Core)"
FRESH = ">::fresh(_1: Hash32, _2: EpochId, _3: types::PublicKey, _4: u64, _5: std::option::Option<Qc>) -> SafetyRecord"
RETAIN = "::retain_first_prepare(_1: &Core, _2: &mut SafetyRecord)"


def test_regenerates(gate, reducer_mir):
    assert gate.generate(reducer_mir) == gate.OUTPUT.read_text(encoding="utf-8")


def test_check_passes(gate, reducer_mir, monkeypatch):
    monkeypatch.setattr(gate.reader, "compile_mir", lambda: reducer_mir)
    assert gate.main(["--check"]) == 0


def test_inventory(gate, reducer_mir):
    sites = gate.sites(reducer_mir)
    assert {f: (kind, rel) for f, (_, kind, rel) in sites.items()} == {
        "check_held": ("view", None), "signed_defect": ("guarded", "Eq"), "reject_payload": ("view", None),
        "timeout_insert": ("guarded", "Ge"), "on_tick": ("view", None), "rebroadcast": ("view", None)}
    assert gate.inventory(reducer_mir) == gate.WRITERS
    assert gate.routes(reducer_mir)["on_verified_tc"] == "tc"


@pytest.mark.parametrize(("header", "old", "new", "before", "after"), [
    # advance_to would also return on an equal view... or move on a lower one.
    (ADVANCE_TO, "_4 = Le(copy _2, move _5);", "_4 = Lt(copy _2, move _5);",
     "(decide (w ≤ view))", "(decide (w < view))"),
    # on_qc would advance to an equal view.
    (ON_QC, "_78 = Gt(copy _27, move _79);", "_78 = Ge(copy _27, move _79);",
     "(decide (c > view))", "(decide (c ≥ view))"),
    # on_verified_tc would skip the advance for a TC of the current view.
    (ON_VERIFIED_TC, "_42 = Ge(move _43, move _44);", "_42 = Gt(move _43, move _44);",
     "(decide (t ≥ view))", "(decide (t > view))"),
    # timeout_insert would sign below the view.
    (TIMEOUT_INSERT, "_39 = Ge(copy _38, move _40);", "_39 = Le(copy _38, move _40);",
     "(decide (x ≥ view))", "(decide (x ≤ view))"),
    # signed_defect would sign the timeout of another view.
    (SIGNED_DEFECT, "_9 = Eq(copy _4, move _10);", "_9 = Ne(copy _4, move _10);",
     "(x == view)", "(x != view)"),
])
def test_changed_comparison_reaches_lean(gate, reducer_mir, header, old, new, before, after):
    original = gate.generate(reducer_mir)
    assert before in original and after not in original
    changed = gate.generate(replace_in_item(reducer_mir, header, old, new))
    assert after in changed


@pytest.mark.parametrize(("header", "old", "new", "message"), [
    # A new sign_timeout call site.
    (RETRANSMIT_TICK, "    bb7: {\n        return;",
     "    bb7: {\n        _99 = timeout::<impl Core>::sign_timeout(copy _1, copy _4) -> [return: bb5, unwind continue];",
     None),
    # on_tick signs the height instead of the view.
    (ON_TICK, "_14 = copy ((*_1).21: u64);", "_14 = copy ((*_1).20: u64);", "fresh view read"),
    # timeout_insert signs whatever the guard says.
    (TIMEOUT_INSERT, "switchInt(move _39) -> [0: bb27, otherwise: bb24];",
     "switchInt(move _39) -> [0: bb24, otherwise: bb24];", "both edges"),
    # A new writer of the view.
    (ON_STATUS, "    bb0: {\n", "    bb0: {\n        ((*_1).21: u64) = const 7_u64;\n", "writers"),
    # A new mutable loan of the lock.
    (ON_STATUS, "    bb0: {\n", "    bb0: {\n        _98 = &mut ((*_1).56: std::option::Option<message::Qc>);\n", None),
    # A window callee signs a timeout.
    (PRUNE_BODIES, "    bb0: {\n",
     "    bb0: {\n        _900 = timeout::<impl Core>::sign_timeout(copy _1, const 0_u64) -> [return: bb1, unwind continue];\n    }\n\n    bb901: {\n",
     None),
    # The TC-route return of on_qc calls a Core method.
    (ON_QC, "    bb71: {\n        _120 = const false;\n        goto -> bb80;",
     "    bb71: {\n        _120 = const false;\n        _130 = Core::prune_bodies(copy _1) -> [return: bb80, unwind continue];",
     "TC-route return"),
    # A status QC enters on_qc as a TC's high PrepareQC.
    (ON_STATUS, "_100 = PqcVia::Wire;", "_100 = PqcVia::Tc;", "routes"),
    # enter_height keeps the previous lock.
    (ENTER_HEIGHT, "((*_1).56: std::option::Option<message::Qc>) = move _61;\n        _62",
     "((*_1).56: std::option::Option<message::Qc>) = move _60;\n        _62", "enter_height"),
    # select_keys installs a record on a key conflict.
    (SELECT_KEYS, "((*_1).32: std::option::Option<safety::SafetyRecord>) = move _29;\n        _32",
     "((*_1).32: std::option::Option<safety::SafetyRecord>) = move _47;\n        _32", "select_keys"),
    # The key lookup must use the filtered selection.
    (SELECT_KEYS, ">(move _43, move _45) -> [return: bb28, unwind: bb36];",
     ">(move _44, move _45) -> [return: bb28, unwind: bb36];", "select_keys"),
    # SafetyRecord::fresh starts with a timeout reservation.
    (FRESH, "timeout: move _12,", "timeout: move _5,", "not None"),
    # A fresh key cannot carry an alternate TC. The older-TC path must still run the lock step.
    (FRESH, "alternate_tc: move _10", "alternate_tc: move _5", "not None"),
    (ON_VERIFIED_TC, "bb62: {\n        goto -> bb29;", "bb62: {\n        goto -> bb32;", "on_verified_tc"),
    # Fresh records have no supplemental vote. Dispatch can only update that field.
    (FRESH, "first_prepare: move _11", "first_prepare: move _5", "not None"),
    (RETAIN, "((*_2).13: std::option::Option<(safety::RecordedVote, types::signatures::IndividualWire)>) = move _53;\n        goto",
     "((*_2).8: std::option::Option<types::signatures::IndividualWire>) = move _53;\n        goto", "replay dispatch effects"),
])
def test_check_rejects_changed_semantics(gate, reducer_mir, monkeypatch, header, old, new, message):
    mutated = replace_in_item(reducer_mir, header, old, new)
    with pytest.raises(gate.Unsupported) as raised:
        gate.generate(mutated)
    if message:
        assert message in str(raised.value)
    monkeypatch.setattr(gate.reader, "compile_mir", lambda: mutated)
    assert gate.main(["--check"]) == 1


def test_own_checks_reject_without_the_trace_frame(gate, reducer_mir):
    # The signing-trace frame runs first and also rejects these; the view checks must too.
    loan = replace_in_item(reducer_mir, ON_STATUS, "    bb0: {\n",
                           "    bb0: {\n        _98 = &mut ((*_1).56: std::option::Option<message::Qc>);\n")
    assert gate.inventory(loan)["on_status"] == {"loan Core.high_pqc"}
    signs = replace_in_item(
        reducer_mir, PRUNE_BODIES, "    bb0: {\n",
        "    bb0: {\n        _900 = timeout::<impl Core>::sign_timeout(copy _1, const 0_u64) -> [return: bb1, unwind continue];\n    }\n\n    bb901: {\n")
    with pytest.raises(gate.Unsupported, match=r"prune_bodies reaches \[.*'sign_timeout'"):
        gate.windows(signs)


def test_unknown_instruction_is_unsupported(gate, reducer_mir):
    mutated = replace_in_item(reducer_mir, ADVANCE_TO, "    bb1: {\n", "    bb1: {\n        nonsense;\n")
    with pytest.raises(gate.Unsupported):
        gate.generate(mutated)


def test_writer_inventory_follows_parameter_after_callback(gate):
    mir = """fn construct(_1: u64) -> Core {
    bb0: {
        _0 = Core { view: copy _1 };
        return;
    }
}
fn callback_writer(_1: impl Fn((u8, u8)) -> bool, _2: &mut Core) -> () {
    let _3: &mut u64;
    bb0: {
        _3 = &mut ((*_2).0: u64);
        return;
    }
}
"""
    assert gate.inventory(mir) == {"callback_writer": {"loan Core.view"}}
    with pytest.raises(gate.Unsupported, match="undeclared MIR local in writer inventory: _4"):
        gate.inventory(mir.replace("(*_2)", "(*_4)"))
