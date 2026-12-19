"""Rust-to-Lean controls for the portable RS16 coefficient tables and test oracle."""

import importlib
from pathlib import Path

import pytest


ROOT = Path(__file__).resolve().parents[2]


@pytest.fixture(scope="module")
def adapter():
    with pytest.MonkeyPatch.context() as patch:
        patch.syspath_prepend(str(ROOT / "scripts/formal"))
        yield importlib.import_module("sumeragi_kernel_refinement")


@pytest.fixture(scope="module")
def sources(adapter):
    return adapter.load_sources()


def change(sources, path, old, new):
    assert sources[path].count(old) == 1, (path, old)
    return sources | {path: sources[path].replace(old, new)}


def test_generated_rules_are_current(adapter, sources):
    assert adapter.generate(sources) == adapter.OUTPUT.read_text()


def test_accepted_operands_reach_lean(adapter, sources):
    edits = [
        ("(value << 1) ^ if value & 0x8000 != 0 { 0x100B }",
         "(value << 2) ^ if value & 0x4000 == 0 { 0x100D }"),
        ("products[value & (value - 1)]", "products[value & (value - 0)]"),
        ("basis[offset + value.trailing_zeros()", "basis[offset ^ value.trailing_zeros()"),
        ("low: products::<256>(&basis, 0)", "low: products::<256>(&basis, 1)"),
        ("high: products::<256>(&basis, 8)", "high: products::<256>(&basis, 7)"),
        ("products::<16>(&basis, 4 * position)", "products::<16>(&basis, 3 * position)"),
        ("tables.0[4 + position][value]", "tables.0[3 + position][value]"),
        ("[low & 0x0F, low >> 4, high & 0x0F, high >> 4]",
         "[high & 0x0E, high >> 5, low & 7, low >> 6]"),
        ("table[2][nibbles[2]]", "table[1][nibbles[3]]"),
        ("table[7][nibbles[3]]", "table[6][nibbles[1]]"),
    ]
    for old, new in edits:
        sources = change(sources, adapter.KERNEL, old, new)
    output = adapter.generate(sources)
    for fragment in [
        "(word <<< 2) ^^^ (if word &&& 0x4000 == 0 then 0x100D else 0)",
        "value &&& (value - 0)", "offset ^^^ trailing", "byteLowOffset : Nat := 1",
        "byteHighOffset : Nat := 7", ":= 3 * p", ":= 3 + p",
        "[(high &&& 0x0E).toNat, (high >>> 5).toNat, (low &&& 0x07).toNat, (low >>> 6).toNat]",
        "[(0, 0), (1, 1), (1, 3), (3, 3)]", "[(4, 0), (5, 1), (6, 2), (6, 1)]",
    ]:
        assert fragment in output


@pytest.mark.parametrize(("old", "new"), [
    ("(value << 1) ^ if", "(value << 1) | if"),
    ("(value << 1) ^ if", "(value << 16) ^ if"),
    ("*slot = value;\n        value = xtime(value);", "value = xtime(value);\n        *slot = value;"),
    ("for value in 1..N", "for value in (1..N).rev()"),
    ("products[value & (value - 1)]", "products[value | (value - 1)]"),
    ("value.trailing_zeros() as usize", "value.leading_zeros() as usize"),
    ("Self([[0; 16]; 8])", "Self([[1; 16]; 8])"),
    ("tables.0[position][value] = low", "tables.0[position][value] = high"),
    ("let [low, high] = product.to_le_bytes()", "let [low, high] = product.to_be_bytes()"),
    ("map(usize::from);", "map(|_| 0);"),
    ("table[4][nibbles[0]]", "table[8][nibbles[0]]"),
    ("table[5][nibbles[1]]", "table[5][nibbles[4]]"),
    ("high: products::<256>(&basis, 8)", "high: products::<256>(&basis, 9)"),
    ("self.low[usize::from(low)]", "self.low[usize::from(high)]"),
    ("impl NibbleTables {", "#[cfg(test)] impl NibbleTables {"),
    ("pub(super) struct ByteTables {", "#[cfg(test)] pub(super) struct ByteTables {"),
    ("use super::Backend;", "use other::Backend;"),
    ("use super::Backend;", "use super::Backend;\nuse other::Extension;"),
    ("use super::Backend;", "use super::Backend;\ntype r#u16 = usize;"),
    ("use super::Backend;", "use super::Backend;\ninclude!(\"decoy.rs\");"),
])
def test_kernel_changes_fail_closed(adapter, sources, old, new):
    with pytest.raises(ValueError):
        adapter.generate(change(sources, adapter.KERNEL, old, new))


@pytest.mark.parametrize(("old", "new"), [
    ("const POLY: u32 = 0x1_100B;", "const POLY: u32 = 0x1_100D;"),
    ("let mut shifted = u32::from(a)", "let mut shifted = u32::from(b)"),
    ("if remaining & 1 == 1", "if remaining & 1 != 1"),
    ("while remaining != 0", "while remaining > 1"),
    ("if shifted & 0x1_0000 != 0", "if shifted & 0x8000 != 0"),
])
def test_widened_reference_operands_are_independently_checked(adapter, sources, old, new):
    with pytest.raises(ValueError):
        adapter.generate(change(sources, adapter.REFERENCE, old, new))


@pytest.mark.parametrize(("path", "old", "new"), [
    ("MANIFEST", "[lints]", '[lib]\npath = "elsewhere.rs"\n[lints]'),
    ("RS16", '#[path = "rs16/kernel.rs"]', '#[path = "other/kernel.rs"]'),
    ("RS16", '#[path = "rs16/kernel.rs"]', '#[cfg(test)] #[path = "rs16/kernel.rs"]'),
    ("RS16", '#[cfg(test)]\n#[path = "rs16/reference.rs"]', '#[path = "rs16/reference.rs"]'),
])
def test_production_and_oracle_module_owners(adapter, sources, path, old, new):
    with pytest.raises(ValueError):
        adapter.generate(change(sources, getattr(adapter, path), old, new))


def test_nonsemantic_layout_and_lexical_decoys(adapter, sources):
    inputs = change(sources, adapter.KERNEL, "for value in 1..N", "for /* slots */ value in 1 .. N")
    inputs = change(inputs, adapter.KERNEL, "use super::Backend;",
                    'const _: &str = r#"impl ByteTables { }"#; /* fn products< */ use super::Backend;')
    assert adapter.generate(inputs) == adapter.OUTPUT.read_text()


def test_cli_stale_write_check(adapter, sources, monkeypatch, tmp_path):
    for path, content in sources.items():
        target = tmp_path / path
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_text(content)
    read = adapter.load_sources
    assert read(tmp_path) == sources
    monkeypatch.setattr(adapter, "load_sources", lambda: read(tmp_path))
    output = tmp_path / "rules.lean"
    monkeypatch.setattr(adapter, "OUTPUT", output)
    output.write_text("stale\n")
    monkeypatch.setattr("sys.argv", ["rules", "--check"])
    with pytest.raises(SystemExit) as stale:
        adapter.main()
    assert stale.value.code == 1
    assert output.read_text() == "stale\n"
    monkeypatch.setattr("sys.argv", ["rules", "--write"])
    adapter.main()
    monkeypatch.setattr("sys.argv", ["rules", "--check"])
    adapter.main()
