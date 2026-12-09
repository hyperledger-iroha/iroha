"""Rust source and Lean proof controls for the portable RS16 byte writes."""

import importlib
from pathlib import Path
import subprocess

import pytest


ROOT = Path(__file__).resolve().parents[2]


@pytest.fixture
def adapter(monkeypatch):
    monkeypatch.syspath_prepend(str(ROOT / "scripts/formal"))
    return importlib.import_module("sumeragi_scalar_refinement")


def changed(adapter, path, old, new):
    sources = adapter.load_sources()
    assert sources[path].count(old) == 1, old
    sources[path] = sources[path].replace(old, new)
    return sources


@pytest.mark.parametrize(("old", "new"), [
    ("if index == 0 && !accumulate", "if index == 0 && accumulate"),
    ("if coefficient == 0 {", "if coefficient == 1 {"),
    ("coefficients[pending] = coefficient;", "coefficients[0] = coefficient;"),
    ("&coefficients[..pending]", "&coefficients[1..pending]"),
    ("destination.fill(0);", "destination.fill(1);"),
    ("destination.as_chunks_mut::<2>()", "destination.as_chunks_mut::<4>()"),
    ("destination[position..position + 2].copy_from_slice(&value.to_le_bytes());",
     "destination[position..position + 2].copy_from_slice(&value.to_be_bytes());"),
    ("Backend::Scalar => scalar(coefficients, sources, destination, accumulate),",
     "Backend::Scalar => scalar(coefficients, sources, destination, true),"),
])
def test_scalar_write_mutations_rejected(adapter, old, new):
    path = adapter.kernel.KERNEL
    if "destination.as_chunks_mut::<2>()" == old:
        old = "destination\n            .as_chunks_mut::<2>()"
    with pytest.raises(ValueError):
        adapter.generate(changed(adapter, path, old, new))


def test_checked_source_regenerates_scalar_rules(adapter):
    assert adapter.generate(adapter.load_sources()) == adapter.OUTPUT.read_text()
    source = changed(adapter, adapter.kernel.KERNEL, "SMALL_ROW_BYTES: usize = 512", "SMALL_ROW_BYTES: usize = 256")
    assert "smallRowBytes : Nat := 256" in adapter.generate(source)


def test_protocol_cannot_outgrow_single_group(adapter, tmp_path):
    source = changed(adapter, adapter.DA, "MAX_DA_DATA_SHARDS: u16 = 16", "MAX_DA_DATA_SHARDS: u16 = 17")
    rules = adapter.generate(source)
    assert "maxDataShards : Nat := 17" in rules
    proofs = (adapter.OUTPUT.parent / "AvailabilityScalarWrites.lean").read_text()
    bound = proofs[proofs.index("theorem protocol_group_bound"):].split("\n\n", 1)[0]
    test = tmp_path / "GroupBounds.lean"
    test.write_text(rules + "\nnamespace Sumeragi.Availability.ScalarWrites\n" + bound + "\n")
    result = subprocess.run(["lake", "env", "lean", str(test)], cwd=ROOT / "formal/lean", capture_output=True,
                            text=True, timeout=120, check=False)
    assert result.returncode and "is false" in result.stdout + result.stderr, result.stdout + result.stderr
