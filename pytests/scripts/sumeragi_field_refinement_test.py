"""Production RS16 table constructor and reader correspondence mutation controls."""

import importlib
from pathlib import Path

import pytest


ROOT = Path(__file__).resolve().parents[2]


@pytest.fixture(scope="module")
def adapter():
    with pytest.MonkeyPatch.context() as patch:
        patch.syspath_prepend(str(ROOT / "scripts/formal"))
        yield importlib.import_module("sumeragi_field_refinement")


@pytest.fixture(scope="module")
def sources(adapter):
    return adapter.load_sources()


def change(sources, path, old, new):
    assert sources[path].count(old) == 1, (path, old)
    return sources | {path: sources[path].replace(old, new)}


def test_actual_constructor_and_reader_operands_reach_lean(adapter, sources):
    assert adapter.generate(sources) == adapter.OUTPUT.read_text()
    edits = [
        ("1 << 16;", "1 << 15;"),
        ("FIELD_ORDER - 1;", "FIELD_ORDER - 2;"),
        ("FIELD_MASK: u32 = 0x1_0000;", "FIELD_MASK: u32 = 0x8000;"),
        ("FIELD_POLY: u32 = 0x1_100B;", "FIELD_POLY: u32 = 0x1100D;"),
        ("ORDER_MINUS_ONE * 2]", "ORDER_MINUS_ONE * 3]"),
        ("let mut value: u32 = 1;", "let mut value: u32 = 2;"),
        ("value <<= 1;", "value <<= 2;"),
        ("(value & FIELD_MASK) != 0", "(value & FIELD_MASK) == 0"),
        ("value &= FIELD_MASK - 1;", "value &= FIELD_MASK - 2;"),
        ("a == 0 || b == 0", "a != 0 && b != 0"),
        ("if value == 0 {\n        return None;", "if value != 0 {\n        return None;"),
        ("exp[log_a + log_b]", "exp[log_a ^ log_b]"),
        ("exp[ORDER_MINUS_ONE - log_v]", "exp[ORDER_MINUS_ONE + log_v]"),
        ("exp[exp % ORDER_MINUS_ONE]", "exp[exp / ORDER_MINUS_ONE]"),
    ]
    for old, new in edits:
        sources = change(sources, adapter.RS16, old, new)
    rules = adapter.generate(sources)
    for fragment in [
        "order : Nat := 2 ^ 15", "period : Nat := order - 2", "expSize : Nat := period * 3",
        "initial : BitVec 32 := 2", "let shifted := v <<< 2", "shifted &&& 0x8000 == 0",
        "shifted ^^^ 0x1100D", "reduced &&& (0x8000 - 2)", "a != 0 && b != 0",
        "invZero (a : UInt16) : Bool := a != 0", "Nat := a ^^^ b",
        "Nat := period + a", "Nat := i / period",
    ]:
        assert fragment in rules


@pytest.mark.parametrize(("old", "new"), [
    ("FIELD_ORDER: usize = 1 << 16;", "FIELD_ORDER: u16 = 1 << 15;"),
    ("FIELD_ORDER - 1;", "FIELD_ORDER - 65536;"),
    ("FIELD_POLY: u32 = 0x1_100B;", "FIELD_POLY: u32 = 0x1_FFFF_FFFF;"),
    ("FIELD_MASK: u32 = 0x1_0000;", "FIELD_MASK: u32 = 0;"),
    ("value <<= 1;", "value <<= 32;"),
    ("OnceLock<FieldTables> = OnceLock::new()", "OnceLock<FieldTables> = other()"),
    ("exp: Vec<u16>,", "exp: Vec<u32>,"),
    ("vec![0u16; FIELD_ORDER]", "vec![1u16; FIELD_ORDER]"),
    ("exp.iter_mut().take(ORDER_MINUS_ONE).enumerate()", "exp.iter_mut().enumerate()"),
    ('u16::try_from(idx).expect("rs16 log index out of range")',
     'u16::try_from(value).expect("rs16 log index out of range")'),
    ("rs16 field element out of range", "incorrect conversion"),
    ("*slot = value_u16;", "*slot = idx_u16;"),
    ("log[usize::from(value_u16)] = idx_u16", "log[usize::from(idx_u16)] = value_u16"),
    ("value ^= FIELD_POLY;", "value |= FIELD_POLY;"),
    ("let (lower, upper) = exp.split_at_mut", "let (upper, lower) = exp.split_at_mut"),
    ("upper.copy_from_slice(lower);", "upper.fill(lower[0]);"),
    ("FieldTables { exp, log }", "FieldTables { exp: log, log: exp }"),
    ("tables.log[a as usize]", "tables.log[b as usize]"),
    ("tables.log[value as usize]", "tables.exp[value as usize]"),
    ("return None;\n    }\n    let tables", "return Some(0);\n    }\n    let tables"),
    ("tables.exp[exp % ORDER_MINUS_ONE]", "tables.log[exp % ORDER_MINUS_ONE]"),
    ("coefficients.iter_mut().zip(weights).zip(nodes)", "coefficients.iter_mut().zip(nodes).zip(weights)"),
    ("gf_inv(at ^ node).ok_or(Rs16Error)?", "gf_inv(at ^ node).unwrap_or(0)"),
    ("*out = gf_mul(gf_mul(numerator, reciprocal), *weight);", "*out = gf_mul(numerator, *weight);"),
    ("fn tables() ->", "#[cfg(test)] fn tables() ->"),
    ("#[inline]\nfn gf_mul(", "#[cfg(test)] #[inline] fn gf_mul("),
    ("use std::{", "use replacement::{"),
    ("use std::{", "use replacement::Extension;\nuse std::{"),
    ("use std::{", "type r#Vec<T> = replacement::Vec<T>;\nuse std::{"),
    ("use std::{", "macro_rules! vec { ($x:expr) => { undefined } }\nuse std::{"),
    ("use std::{", 'include!("other_fields.rs");\nuse std::{'),
])
def test_unsupported_or_inactive_items_are_rejected(adapter, sources, old, new):
    with pytest.raises(ValueError):
        adapter.generate(change(sources, adapter.RS16, old, new))


def test_unsigned_subtraction_is_checked(adapter, sources):
    sources = change(sources, adapter.RS16, "FIELD_MASK: u32 = 0x1_0000;", "FIELD_MASK: u32 = 1;")
    sources = change(sources, adapter.RS16, "value &= FIELD_MASK - 1;", "value &= FIELD_MASK - 2;")
    with pytest.raises(ValueError, match="subtraction"):
        adapter.generate(sources)


@pytest.mark.parametrize(("filename", "old", "new"), [
    ("Cargo.toml", "[lints]", '[lib]\npath = "alternate.rs"\n[lints]'),
    ("src/lib.rs", "pub mod erasure;", '#[path = "elsewhere.rs"] pub mod erasure;'),
    ("src/erasure/mod.rs", "pub mod rs16;", "#[cfg(test)] pub mod rs16;"),
    ("src/erasure/mod.rs", "pub mod rs16;", "#[macro_use] mod alternate; pub mod rs16;"),
    ("src/lib.rs", "pub mod erasure;", "macro_rules! vec { () => {} } pub mod erasure;"),
])
def test_production_target_and_ancestor_scope(adapter, sources, filename, old, new):
    with pytest.raises(ValueError):
        adapter.generate(change(sources, adapter.MANIFEST.parent / filename, old, new))


def test_comments_literals_and_layout_keep_the_rules(adapter, sources):
    sources = change(sources, adapter.RS16, "value <<= 1;", "value /* active */ <<= 1;")
    sources = change(sources, adapter.RS16, "fn tables() ->", 'const _: &str = "fn tables()";\nfn tables() ->')
    assert adapter.generate(sources) == adapter.OUTPUT.read_text()


def test_cli_detects_stale_rules_and_regenerates(adapter, sources, monkeypatch, tmp_path):
    for path, content in sources.items():
        source = tmp_path / path
        source.parent.mkdir(parents=True, exist_ok=True)
        source.write_text(content)
    read = adapter.load_sources
    assert read(tmp_path) == sources
    monkeypatch.setattr(adapter, "load_sources", lambda: read(tmp_path))
    output = tmp_path / "rules.lean"
    monkeypatch.setattr(adapter, "OUTPUT", output)
    output.write_text("old\n")
    monkeypatch.setattr("sys.argv", ["rules", "--check"])
    with pytest.raises(SystemExit) as stale:
        adapter.main()
    assert stale.value.code == 1
    assert output.read_text() == "old\n"
    monkeypatch.setattr("sys.argv", ["rules", "--write"])
    adapter.main()
    monkeypatch.setattr("sys.argv", ["rules", "--check"])
    adapter.main()
