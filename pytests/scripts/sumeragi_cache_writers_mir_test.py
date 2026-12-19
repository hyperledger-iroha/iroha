"""Regenerate the certificate cache writer inventory and exercise its MIR trust boundary."""

import importlib
import os
from pathlib import Path

import pytest


@pytest.fixture
def gate(monkeypatch):
    monkeypatch.syspath_prepend(str(Path(__file__).resolve().parents[2] / "scripts/formal"))
    return importlib.import_module("sumeragi_cache_writers_mir")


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
ENTER = "::enter_height(_1: &mut Core, _2: u64, _3: bool)"
VERIFIER = "::verifier(_1: &Core, _2: &HeightConfig)"
CONFIG = "mod.rs:458:1: 458:10>::config(_1: &Core, _2: u64)"
VERIFY_QC = "::verify_qc_cached(_1: &mut Core, _2: &Qc)"
ON_QC_CALL = "_25 = Core::verify_qc_cached(copy _1, copy _26) -> [return: bb15, unwind: bb89];"


def test_regenerates(gate, reducer_mir):
    assert gate.generate(reducer_mir) == gate.OUTPUT.read_text(encoding="utf-8")


def test_check_passes(gate, reducer_mir, monkeypatch):
    monkeypatch.setattr(gate.reader, "compile_mir", lambda: reducer_mir)
    assert gate.main(["--check"]) == 0


def test_inventory(gate, reducer_mir):
    text = gate.generate(reducer_mir)
    for row in ("(.tryFormQc, .cacheCertQc)", "(.restoreRound, .cacheCertQc)", "(.enterHeight, .restoreRound)",
                "(.processSyncBuffer, .verifyQcCached)", "(.onTc, .verifyTcCached)"):
        assert row in text
    assert sum(1 for line in text.splitlines() if line.startswith("  (.")) == len(gate.CALLS)
    assert 'def wholeCoreWrites : List String := []' in text


@pytest.mark.parametrize(("header", "old", "new"), [
    # A new caller of the unconditional insertion `cache_cert_qc`.
    (ON_QC, ON_QC_CALL, "_25 = Core::cache_cert_qc(copy _1, copy _26) -> [return: bb15, unwind: bb89];"),
    # A dropped writer call.
    (ON_QC, ON_QC_CALL, "goto -> bb15;"),
    # A function value of a writer may be called indirectly.
    (ON_QC, ON_QC_CALL, ON_QC_CALL + "\n        _999 = Core::verify_qc_cached as for<'a, 'b> fn(&'a mut Core, "
     "&'b Qc) -> bool (PointerCoercion(ReifyFnPointer, Implicit));"),
    # A path into the restore that skips the cache reset.
    (ENTER, "switchInt(move _8) -> [1: bb3, 0: bb4, otherwise: bb68];",
     "switchInt(move _8) -> [1: bb3, 0: bb46, otherwise: bb68];"),
    # No reset at height entry.
    (ENTER, "_65 = CertCache::reset(move _66, move _67) -> [return: bb46, unwind: bb88];", "goto -> bb46;"),
    # The verifier binds the authority generation instead of the epoch id.
    (VERIFIER, "_5 = &((*_10).1: types::EpochId);", "_5 = &((*_10).2: types::EpochId);"),
    # `Core::config` stops filtering slots through `ConfigSlot::ready`.
    (CONFIG, "{ConfigSlot::ready}>(move _3, ConfigSlot::ready)", "{ConfigSlot::pending}>(move _3, ConfigSlot::pending)"),
    # A whole `Core` written through the receiver replaces the cache without naming it.
    (ON_QC, ON_QC_CALL, ON_QC_CALL + "\n        (*_1) = move _999;"),
    (ON_QC, ON_QC_CALL, ON_QC_CALL + "\n        _998 = std::mem::replace::<Core>(copy _1, move _999) "
     "-> [return: bb15, unwind: bb89];"),
    # The certificate cache translator's own checks are a precondition.
    (VERIFY_QC, "_30 = CertCache::insert(move _31, copy _14) -> [return: bb20, unwind continue];", "goto -> bb20;"),
])
def test_unsupported_shape_is_rejected(gate, reducer_mir, header, old, new):
    mutated = replace_in_item(reducer_mir, header, old, new)
    with pytest.raises(gate.Unsupported):
        gate.generate(mutated)


def test_check_fails_closed(gate, reducer_mir, monkeypatch):
    mutated = replace_in_item(reducer_mir, ENTER, "switchInt(move _8) -> [1: bb3, 0: bb4, otherwise: bb68];",
                              "switchInt(move _8) -> [1: bb3, 0: bb46, otherwise: bb68];")
    monkeypatch.setattr(gate.reader, "compile_mir", lambda: mutated)
    assert gate.main(["--check"]) == 1
