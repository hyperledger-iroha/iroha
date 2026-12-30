"""Check that the compact decoder return gate follows the active Rust checks and ranges."""

import importlib
from pathlib import Path
import subprocess

import pytest


ROOT = Path(__file__).resolve().parents[2]
LEAN = ROOT / "formal/lean"


@pytest.fixture
def adapter(monkeypatch):
    monkeypatch.syspath_prepend(str(ROOT / "scripts/formal"))
    return importlib.import_module("sumeragi_return_refinement")


def changed(adapter, old, new):
    sources = adapter.load_sources()
    assert sources[adapter.COMPACT].count(old) == 1
    sources[adapter.COMPACT] = sources[adapter.COMPACT].replace(old, new)
    return sources


@pytest.mark.parametrize(("old", "new"), [
    ("received != row", "received == row"),
    ("|| !verify_original_row", "&& !verify_original_row"),
    ("any(|byte| *byte != 0)", "any(|byte| *byte == 0)"),
])
def test_native_rejection_changes_break_lean_spec(adapter, old, new, tmp_path):
    source = adapter.generate(changed(adapter, old, new))
    assert source != adapter.OUTPUT.read_text()
    # Recheck the actual return proof against each changed native predicate.
    proof = (LEAN / "Sumeragi/AvailabilityReturn.lean").read_text()
    proof = proof.replace("import Sumeragi.AvailabilityReturnRules", source)
    variant = tmp_path / "Return.lean"
    variant.write_text(proof)
    check = subprocess.run(["lake", "env", "lean", str(variant)], cwd=LEAN, capture_output=True, text=True)
    assert check.returncode != 0 and "unsolved goals" in check.stdout + check.stderr


@pytest.mark.parametrize(("old", "new"), [
    ("for index in stripe * n..(stripe + 1) * n {", "for index in stripe * n..stripe * n + self.k {"),
    ("verify_original_row(index, row)", "verify_original_row(0, row)"),
    ("payload[offset..offset + remaining].copy_from_slice(&data[..remaining]);",
     "payload[..remaining].copy_from_slice(&data[..remaining]);"),
    ("(index % n) * row_bytes", "(index % n) * self.maximum_row"),
    ("pub fn chunk_range(self, index: usize)", "#[cfg(test)] pub fn chunk_range(self, index: usize)"),
])
def test_incomplete_walk_or_substituted_slice_rejected(adapter, old, new):
    with pytest.raises(ValueError):
        adapter.generate(changed(adapter, old, new))


def test_checked_in_rules_match(adapter):
    assert adapter.generate(adapter.load_sources()) == adapter.OUTPUT.read_text()
