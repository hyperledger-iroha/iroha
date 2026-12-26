"""Compiler-bounded source-key projection and negative controls on actual Rust MIR."""

from pathlib import Path
import sys

import pytest

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "scripts/formal"))
import sumeragi_signer_keys_mir as gate


@pytest.fixture(scope="module")
def actual(sumeragi_reducer_mir):
    return gate.programs(sumeragi_reducer_mir)


def test_production_programs_match_the_audited_operations(actual):
    gate.check(actual, gate.EXPECTED)


@pytest.mark.parametrize(("name", "old", "new"), [
    ("signer_keys", "copy Qc.height", "const 0_u64"),
    ("ready", "0: bb3, 1: bb2", "0: bb2, 1: bb3"),
    ("select", "&Qc.signers", "&(!Qc.signers)"),
    ("keys_of", "0: bb4, otherwise: bb3", "0: bb3, otherwise: bb4"),
    ("well_formed", "Eq(move _14, const 0_u8)", "Ne(move _14, const 0_u8)"),
    ("well_formed", "div_ceil(copy _2, const 8_usize)", "div_ceil(copy _2, const 7_usize)"),
    ("ones", "::enumerate(move _3)", "::rev(move _3)"),
    ("bit", "BitAnd(move _4, const 1_u8)", "BitAnd(move _4, const 2_u8)"),
    ("index", "saturating_add(move _3, copy _2)", "saturating_sub(move _3, copy _2)"),
    ("member", "Committee::get(copy _3, copy _2)", "Committee::get(copy _3, const 0_u32)"),
    ("clone_key", "PublicKey(move _2)", "PublicKey(move _3)"),
    ("own", "Iterator>::cloned", "Iterator>::rev"),
])
def test_changed_height_bitmap_order_and_operands_are_rejected(actual, name, old, new):
    assert actual[name].count(old) == 1
    with pytest.raises(gate.Unsupported, match=name):
        gate.check(actual | {name: actual[name].replace(old, new)}, gate.EXPECTED)


def test_closures_preserve_receiver_location_and_operand_identity():
    source = """fn machine::<impl at crates/iroha_sumeragi/src/machine/mod.rs:22:2: 23:5>::signer_keys::{closure#0}(_1: {closure@a}, _2: &HeightConfig) -> usize {
    bb0: {
        return;
    }
}"""
    pattern = r"(\{closure@a\}), _2: \&HeightConfig"
    raw, match = gate.item(source, gate.MACHINE, "signer_keys::{closure#0}", pattern)
    assert raw == source and match[1] == "{closure@a}"
    with pytest.raises(gate.Unsupported):
        gate.item(source + "\n" + source, gate.MACHINE, "signer_keys::{closure#0}", pattern)
    captured = gate.normalize("map::<@k>(move _2, {closure@a});", {"{closure@a}": "@own"})
    assert captured == "map::<@k>(move _2, @own);"
