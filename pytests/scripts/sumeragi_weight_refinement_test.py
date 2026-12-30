"""Mutation controls for the native RS16 weight workspace correspondence."""

import importlib
from pathlib import Path

import pytest


ROOT = Path(__file__).resolve().parents[2]


@pytest.fixture
def adapter(monkeypatch):
    monkeypatch.syspath_prepend(str(ROOT / "scripts/formal"))
    return importlib.import_module("sumeragi_weight_refinement")


def changed(sources, path, old, new):
    """Anchor each substitution to one occurrence in the intended source file."""
    assert sources[path].count(old) == 1, (path, old)
    return sources | {path: sources[path].replace(old, new)}


@pytest.mark.parametrize(("path", "old", "new", "lean"), [
    ("RS16", "1 << 16;", "1 << 15;", "maxNodes : Nat := 2 ^ 15 - 1"),
    ("RS16", "FIELD_ORDER - 1;", "FIELD_ORDER - 2;", "maxNodes : Nat := 2 ^ 16 - 2"),
    ("RS16", "weights[0] = gf_inv(first)", "weights[1] = gf_inv(first)", "firstSlot : Nat := 1"),
    ("RS16", "weights[i - 1], ratio", "weights[i - 2], ratio", "previous (i : Nat) : Nat := i - 2"),
    ("RS16", "weights[i] = gf_mul", "weights[0] = gf_mul", "systematicSlot (_i : Nat) : Nat := 0"),
    ("COMPACT", "data.len() - missing.len()", "data.len() + missing.len()",
     "presentCount (k missing : Nat) : Nat := k + missing"),
    ("COMPACT", "let x = nodes[slot]", "let x = nodes[index]", "compactNode (_slot index : Nat) : Nat := index"),
    ("COMPACT", "weights[index],", "weights[slot],", "compactRead (slot _index : Nat) : Nat := slot"),
    ("COMPACT", "weights[slot] = gf_mul(", "weights[index] = gf_mul(",
     "compactWrite (_slot index : Nat) : Nat := index"),
    ("COMPACT", "weights[slot] = gf_inv(denominator)", "weights[0] = gf_inv(denominator)",
     "parityWrite (_slot : Nat) : Nat := 0"),
])
def test_actual_operands_reach_coordinate_rules(adapter, path, old, new, lean):
    generated = adapter.generate(changed(adapter.load_sources(), getattr(adapter, path), old, new))
    assert lean in generated
    assert generated != adapter.OUTPUT.read_text()


@pytest.mark.parametrize(("path", "old", "new"), [
    ("RS16", "1 << 16;", "1 << 32;"),
    ("RS16", "if k == 0 || k > ORDER_MINUS_ONE", "if k == 0 || k >= ORDER_MINUS_ONE"),
    ("RS16", "gf_pow(k - 1 - i)", "gf_pow(k - i)"),
    ("RS16", "gf_inv(divisor).ok_or(Rs16Error)?", "gf_inv(divisor).unwrap_or(1)"),
    ("COMPACT", "let parity_nodes = &nodes[present..]", "let parity_nodes = &nodes[..present]"),
    ("COMPACT", "data[i].is_some()).enumerate()", "data[i].is_some()).rev().enumerate()"),
    ("COMPACT", "gf_mul(removed, gf_inv(added)", "gf_mul(added, gf_inv(removed)"),
    ("COMPACT", "filter(|&&node| node != x)", "filter(|&&node| node == x)"),
    ("COMPACT", "nodes.iter().enumerate().skip(present)", "nodes.iter().skip(present).enumerate()"),
    ("LINE", "if bytes.len() != width", "if bytes.len() < width"),
    ("LINE", "if selected < k", "if selected <= k"),
    ("LINE", "nodes[selected] = gf_pow(index)", "nodes[selected] = gf_pow(selected)"),
    ("LINE", "if selected != k", "if selected > k"),
    ("LINE", "rows[..k].iter().enumerate()", "rows.iter().take(k).rev().enumerate()"),
    ("LINE", "coefficients[missing] = gf_pow(index)", "coefficients[index] = gf_pow(index)"),
    ("LINE", "if missing != 0", "if missing == 0"),
    ("LINE", "nodes, &coefficients[..missing], weights)?", "nodes, &coefficients[..missing], weights).ok()"),
    ("LINE", "    Ok(missing)\n}", "    weights.reverse();\n    Ok(missing)\n}"),
])
def test_untranslated_arithmetic_guard_or_order_is_rejected(adapter, path, old, new):
    with pytest.raises(ValueError):
        adapter.generate(changed(adapter.load_sources(), getattr(adapter, path), old, new))


@pytest.mark.parametrize(("path", "old", "new"), [
    ("MANIFEST", "[lints]", '[lib]\npath = "alternate.rs"\n[lints]'),
    ("RS16", '#[path = "rs16/compact.rs"]', '#[path = "other/compact.rs"]'),
    ("COMPACT", '#[path = "compact/line.rs"]', '#[path = "other/line.rs"]'),
    ("LINE", "use super::{", "use crate::other::{"),
    ("LINE", "use super::{", "use unknown::Extension;\nuse super::{"),
    ("COMPACT", "use std::ops::Range;", "type r#u16 = u32;\nuse std::ops::Range;"),
    ("LINE", "use super::{", "trait LocalSliceMethods {}\nuse super::{"),
    ("LINE", "use super::{", "include!(\"alternative.rs\");\nuse super::{"),
    ("RS16", "#[inline]\nfn gf_inv", "#[cfg(test)]\n#[inline]\nfn gf_inv"),
    ("RS16", "const FIELD_ORDER: usize", "#[cfg(test)]\nconst FIELD_ORDER: usize"),
    ("COMPACT", "fn selected_weights(", "#[cfg(test)]\nfn selected_weights("),
])
def test_active_owners_and_bindings(adapter, path, old, new):
    with pytest.raises(ValueError):
        adapter.generate(changed(adapter.load_sources(), getattr(adapter, path), old, new))


def test_basis_moved_to_nested_owner_is_rejected(adapter):
    sources = changed(adapter.load_sources(), adapter.LINE, "pub(super) fn select_basis(",
                      "mod test_only { pub(super) fn select_basis(")
    sources = changed(sources, adapter.LINE, "    Ok(missing)\n}", "    Ok(missing)\n} }")
    with pytest.raises(ValueError, match="file module"):
        adapter.generate(sources)


def test_inactive_crate_module_is_rejected(adapter):
    owner = adapter.CRATE / "lib.rs"
    sources = changed(adapter.load_sources(), owner, "pub mod erasure;", "#[cfg(test)] pub mod erasure;")
    with pytest.raises(ValueError, match="unconditional"):
        adapter.generate(sources)


def test_source_layout_and_decoys(adapter):
    sources = adapter.load_sources()
    owner = adapter.CRATE / "lib.rs"
    decoy = 'const _: &str = r#"pub mod erasure;"#;'
    sources = changed(sources, owner, "pub mod erasure;", decoy + "\n/* pub mod erasure; */ pub mod erasure;")
    sources = changed(sources, adapter.RS16, "weights[i - 1], ratio", "weights[i /* step */ - 1], ratio")
    assert adapter.generate(sources) == adapter.OUTPUT.read_text()


def test_stale_rules_and_refresh(adapter, monkeypatch, tmp_path):
    sources = adapter.load_sources()
    for path, contents in sources.items():
        target = tmp_path / path
        target.parent.mkdir(exist_ok=True, parents=True)
        target.write_text(contents)
    load_sources = adapter.load_sources
    assert load_sources(tmp_path) == sources
    output = tmp_path / "rules.lean"
    output.write_text("stale")
    monkeypatch.setattr(adapter, "OUTPUT", output)
    monkeypatch.setattr(adapter, "load_sources", lambda: load_sources(tmp_path))
    monkeypatch.setattr("sys.argv", ["weight-rules", "--check"])
    with pytest.raises(SystemExit) as result:
        adapter.main()
    assert result.value.code == 1
    assert output.read_text() == "stale"
    monkeypatch.setattr("sys.argv", ["weight-rules", "--write"])
    adapter.main()
    assert output.read_text() == adapter.generate(sources)
    monkeypatch.setattr("sys.argv", ["weight-rules", "--check"])
    adapter.main()
