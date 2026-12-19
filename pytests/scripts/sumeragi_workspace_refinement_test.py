"""Source and proof controls for the compact RS16 mutable workspace."""

import importlib
from pathlib import Path
import subprocess

import pytest


ROOT = Path(__file__).resolve().parents[2]


@pytest.fixture
def adapter(monkeypatch):
    monkeypatch.syspath_prepend(str(ROOT / "scripts/formal"))
    return importlib.import_module("sumeragi_workspace_refinement")


def changed(adapter, path, old, new, count=1):
    sources = adapter.load_sources()
    file = getattr(adapter, path)
    assert sources[file].count(old) == count, old
    sources[file] = sources[file].replace(old, new)
    return sources


@pytest.mark.parametrize(("path", "old", "new", "definition"), [
    ("COMPACT", "k.checked_mul(m + 3)", "k.checked_mul(m + 2)", "required (k m : Nat) : Nat := k * (m + 2)"),
    ("COMPACT", "workspace.split_at_mut(shape.k)", "workspace.split_at_mut(shape.m)", "nodes (_k m : Nat) : Nat := m"),
    ("COMPACT", "(weights, rest) = rest.split_at_mut(shape.k)", "(weights, rest) = rest.split_at_mut(shape.m)",
     "weights (_k m : Nat) : Nat := m"),
    ("COMPACT", "(coefficients, rest) = rest.split_at_mut(shape.k)", "(coefficients, rest) = rest.split_at_mut(shape.m)",
     "coefficients (_k m : Nat) : Nat := m"),
    ("COMPACT", "rest[..shape.k * shape.m]", "rest[..shape.k * shape.k]", "parity (k _m : Nat) : Nat := k * k"),
    ("RS16", "gf_pow(k + row), (0..k).map(gf_pow), weights, coefficients",
     "gf_pow(row + row), (0..k).map(gf_pow), weights, coefficients", "target (_k row : Nat) : Nat := row + row"),
])
def test_native_extent_and_address_operands_reach_lean(adapter, path, old, new, definition):
    generated = adapter.generate(changed(adapter, path, old, new))
    assert definition in generated and generated != adapter.OUTPUT.read_text()


@pytest.mark.parametrize(("path", "old", "new", "count"), [
    ("COMPACT", "k.checked_mul(m + 3).ok_or(Rs16Error)?", "k.saturating_mul(m + 3)", 1),
    ("COMPACT", "impl<'a> Work<'a> {", "#[cfg(test)] impl<'a> Work<'a> {", 1),
    ("COMPACT", "weights,\n            coefficients,\n            parity: &mut rest",
     "weights: coefficients,\n            coefficients: weights,\n            parity: &mut rest", 1),
    ("COMPACT", "workspace.len() < self.workspace", "workspace.len() + 1 < self.workspace", 2),
    ("COMPACT", "prepare(work.weights, work.parity)?", "prepare(work.nodes, work.parity)?", 2),
    ("COMPACT", "work.nodes, work.weights, work.coefficients)?", "work.weights, work.nodes, work.coefficients)?", 1),
    ("LINE", "coefficients[missing] = gf_pow(index)", "coefficients[missing + 1] = gf_pow(index)", 1),
    ("RS16", "in parity.chunks_exact_mut(k).enumerate()", "in parity.chunks_exact_mut(k + 1).enumerate()", 1),
    ("RS16", 'path = "rs16/compact.rs"', 'path = "other/compact.rs"', 1),
])
def test_broken_splits_guards_or_binding_rejected(adapter, path, old, new, count):
    with pytest.raises(ValueError):
        adapter.generate(changed(adapter, path, old, new, count))


def test_kernel_rejects_a_short_allocation(adapter, tmp_path):
    original = adapter.generate(adapter.load_sources())
    assert original == adapter.OUTPUT.read_text()
    short = adapter.generate(changed(adapter, "COMPACT", "k.checked_mul(m + 3)", "k.checked_mul(m + 2)"))
    # Use the actual constructor rules and partition theorem source in the same module.
    # The unchanged dependencies resolve to the pinned Lean artifacts.
    proofs = (adapter.OUTPUT.parent / "AvailabilityWorkPartition.lean").read_text()
    import_rules = "import Sumeragi.AvailabilityWorkRules"
    assert proofs.count(import_rules) == 1
    for generated, succeeds in ((original, True), (short, False)):
        path = tmp_path / "WorkPartition.lean"
        path.write_text(proofs.replace(import_rules, generated))
        check = subprocess.run(["lake", "env", "lean", str(path)], cwd=ROOT / "formal/lean",
                               text=True, capture_output=True, timeout=120, check=False)
        assert (check.returncode == 0) == succeeds, check.stdout + check.stderr
        if not succeeds:
            assert "unsolved goals" in check.stdout + check.stderr
