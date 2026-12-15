"""Regeneration and negative controls for the pinned height validator."""

import importlib
import os
from pathlib import Path

import pytest


@pytest.fixture
def gate(monkeypatch):
    monkeypatch.syspath_prepend(str(Path(__file__).resolve().parents[2] / "scripts/formal"))
    return importlib.import_module("sumeragi_validate_height_mir")


@pytest.fixture(scope="module")
def compiled(request):
    retained = os.environ.get("SUMERAGI_VALIDATE_HEIGHT_MIR")
    if retained:
        return Path(retained).read_text()
    return request.getfixturevalue("sumeragi_reducer_mir")


def chain_body(gate, mir):
    return gate.item(mir, "fn validate_chain(_1: &ChainParams, _2: u64) -> " + gate.RESULT + " {")


def test_regeneration_and_changed_budget_rejected_by_check(gate, compiled, monkeypatch):
    monkeypatch.setattr(gate.mirlib, "compile_mir", lambda: compiled)
    gate.main(["--check"])
    chain = chain_body(gate, compiled)
    old = "_16 = Gt(copy _10, copy _2);"
    assert chain.count(old) == 1
    changed = compiled.replace(chain, chain.replace(old, "_16 = Ge(copy _10, copy _2);"))
    monkeypatch.setattr(gate.mirlib, "compile_mir", lambda: changed)
    with pytest.raises(SystemExit, match="differs from reducer MIR"):
        gate.main(["--check"])


@pytest.fixture(scope="module")
def translator(compiled):
    with pytest.MonkeyPatch.context() as patch:
        patch.syspath_prepend(str(Path(__file__).resolve().parents[2] / "scripts/formal"))
        return importlib.import_module("sumeragi_validate_height_mir").Program(compiled)


@pytest.mark.parametrize("old,new", [
    ("checked_add(", "unrecognized_add("),
    ("_4 = copy ((*_1).0: u64);", "((*_1).0: u64) = const 0_u64;"),
    ("_4 = copy ((*_1).0: u64);", "_4 = copy ((*_1).4: u64);"),
    ("_4 = copy ((*_1).0: u64);", "_4 = copy _999;"),
    ("goto -> bb11;", "goto -> bb0;"),
    ("\n}", "\n    bb91: {\n        return;\n    }\n}"),
    ("\n}", "\n    bb91 (cleanup): {\n        resume;\n    }\n}"),
])
def test_unknown_and_unvisited_code_fails_closed(gate, compiled, translator, old, new):
    body = chain_body(gate, compiled)
    assert old in body
    args = {"_1": gate.Val("ChainParams", "c"), "_2": gate.Val("u64", "budget")}
    with pytest.raises(gate.Unsupported):
        translator.lower(body.replace(old, new, 1), args, "result:unit")


def test_layout_projection_and_budget_are_read_from_their_native_operands(gate, compiled, translator):
    body = gate.item(compiled, "fn validate_height_parts(_1: &EpochConfig, _2: &ChainParams, _3: u64) -> " + gate.RESULT + " {")
    args = {"_1": gate.Val("EpochConfig", "l"), "_2": gate.Val("ChainParams", "c"), "_3": gate.Val("u64", "budget")}
    original = translator.lower(body, args, "result:unit")
    old = "_14 = Gt(move _15, move _17);"
    assert old in body
    assert translator.lower(body.replace(old, "_14 = Gt(move _17, move _15);"), args, "result:unit") != original
    with pytest.raises(gate.Unsupported):
        translator.lower(body.replace("DataAvailabilityLayout::validate(", "DataAvailabilityLayout::unchecked("),
                         args, "result:unit")


def test_pointer_assertion_operand_and_frame_arithmetic(gate, compiled, translator):
    header = gate.item(compiled, "fn validate_height(_1: &HeightConfig, _2: u64) -> " + gate.RESULT + " {")
    with pytest.raises(gate.Unsupported):
        translator.lower(header.replace('assert(copy _17, "null reference produced")',
                                        'assert(copy _12, "null reference produced")'),
                         {"_1": gate.Val("HeightConfig", "h"), "_2": gate.Val("u64", "budget")}, "result:unit")
    frame = gate.item(compiled, "fn minimum_transport_frame_bytes(_1: u32) -> u64 {", runtime=True)
    size = {"_1": gate.Number("size", 2**32-1, "u32")}
    assert translator.frame.evaluate(frame, size.copy()).code == "(size + 11940244)"
    assert translator.frame.evaluate(frame.replace("const 2_u64", "const 1_u64"), size.copy()).code == "(size + 5970122)"
    with pytest.raises(gate.Unsupported):
        translator.frame.evaluate(frame.replace("const 2_u64", "const 18446744073709551615_u64"), size.copy())


@pytest.mark.parametrize("constant,width,additional", [
    ("MAX_PUBLIC_KEY_LEN", 1952, 1024),
    ("ML_DSA_SIGNATURE_LEN", 3309, 1 + 1024 + 4 * 31 + 1),
    ("MAX_ML_DSA_SIGNATURES", 31, 4 * 3309),
])
def test_detached_frame_capacity_follows_each_native_constant(gate, compiled, constant, width, additional):
    old = f"const {constant}: usize = const {width}_usize;"
    assert compiled.count(old) == 1
    changed = compiled.replace(old, f"const {constant}: usize = const {width + 1}_usize;")
    overhead = gate.Frame(changed).constant("pacemaker::FRAME_OVERHEAD")
    assert overhead.high == 5_970_122 + additional
