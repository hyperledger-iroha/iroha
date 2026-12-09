"""Check acknowledgement lowering against mutations of the pinned production MIR."""

import importlib
import re
from pathlib import Path

import pytest


@pytest.fixture(scope="module")
def production(sumeragi_reducer_mir):
    with pytest.MonkeyPatch.context() as patch:
        patch.syspath_prepend(str(Path(__file__).resolve().parents[2] / "scripts/formal"))
        gate = importlib.import_module("sumeragi_applied_mir")
        mir = sumeragi_reducer_mir
        item = gate.method(mir, gate.ROUND, "on_block_applied", gate.SIGNATURE)
        return gate, mir, item


def test_generated_acknowledgement_is_current(production):
    gate, mir, _ = production
    assert gate.generate(mir) == gate.OUTPUT.read_text(encoding="utf-8")


@pytest.mark.parametrize(("pattern", "replacement"), [
    (r"::checked_add\(([^,]+), const 1_u64\)", r"::checked_add(\1, const 2_u64)"),
    (r" = HaltReason::DriverAnomaly;", " = HaltReason::SafetyRecordInconsistent;"),
    (r" = BlockHeader::hash\(", " = another::hash("),
    (r"(as Some\)\.0: std::vec::Vec<\(u64, types::ConfigSlot\)>\);\n        )"
     r"(\(\(\*_1\)\.\d+: u64\)) = copy _2;", r"\1\2 = const 0_u64;"),
    (r" = &\(\*_1\);\n        (_\d+) = &_4;", r" = &(*_1);\n        \1 = &_3;"),
])
def test_wrong_operations_are_rejected(production, pattern, replacement):
    gate, mir, item = production
    changed, count = re.subn(pattern, replacement, item, count=1)
    assert count == 1
    with pytest.raises(gate.Unsupported):
        gate.generate(mir.replace(item, changed))


def test_reversed_header_guard_changes_the_lean_program(production):
    gate, mir, item = production
    pattern = r"(= copy \(_4\.\d+: u64\);\n        _\d+ = )Eq(\(move _\d+, copy _2\);)"
    changed, count = re.subn(pattern, r"\1Ne\2", item, count=1)
    assert count == 1
    program = gate.generate(mir.replace(item, changed))
    assert "(hd.height e.header != e.height)" in program
    assert program != gate.OUTPUT.read_text(encoding="utf-8")


def test_parent_hash_cannot_be_replaced_by_the_execution_result(production):
    gate, mir, item = production
    site = gate.previous_hash(mir, item)
    closure = gate.method(mir, gate.ROUND, "on_block_applied::{closure#0}",
                          f"(_1: {site}, _2: (Hash32, Hash32)) -> bool")
    other = closure.replace("copy (_2.0: types::Hash32)", "copy (_2.1: types::Hash32)")
    assert closure != other
    with pytest.raises(gate.Unsupported):
        gate.generate(mir.replace(closure, other))


def test_post_halt_writes_and_cycles_fail_closed(production):
    gate, _, _ = production
    graph = {"bb0": ["goto -> bb1;"], "bb1": ["return;"]}
    gate.after_halt(graph, "bb0")
    for body in (["((*_1).15: u64) = copy _2;", "return;"], ["goto -> bb0;"]):
        with pytest.raises(gate.Unsupported):
            gate.after_halt({**graph, "bb1": body}, "bb0")
