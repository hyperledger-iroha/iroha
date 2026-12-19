"""NEON source changes must reach the Lean rules or fail token correspondence."""

import importlib
from pathlib import Path
import subprocess

import pytest


ROOT = Path(__file__).resolve().parents[2]


@pytest.fixture
def adapter(monkeypatch):
    monkeypatch.syspath_prepend(str(ROOT / "scripts/formal"))
    return importlib.import_module("sumeragi_neon_refinement")


def change_neon(adapter, old, new):
    sources = adapter.scalar.load_sources()
    path = adapter.scalar.kernel.KERNEL
    before, after = sources[path].split("mod neon {", 1)
    scope, following = after.split("mod avx2 {", 1)
    assert scope.count(old) == 1, old
    sources[path] = before + "mod neon {" + scope.replace(old, new) + "mod avx2 {" + following
    return sources


@pytest.mark.parametrize(("old", "new"), [
    ("vld2q_u8(input.add(32))", "vld2q_u8(input.add(16))"),
    ("offset += 64", "offset += 32"),
    ("if offset + 32 <= len", "if offset + 32 < len"),
    ("vqtbl1q_u8(high.2, n2)", "vqtbl1q_u8(high.3, n2)"),
    ("vst2q_u8(output.add(offset + 32), second)", "vst2q_u8(output.add(offset + 32), first)"),
    ("tail(tables, sources, destination, offset, accumulate);", "tail(tables, sources, destination, 0, accumulate);"),
])
def test_neon_displacements_tables_and_tail_bound(adapter, old, new):
    with pytest.raises(ValueError):
        adapter.generate(change_neon(adapter, old, new))


@pytest.mark.parametrize(("old", "new", "field"), [
    ("vdupq_n_u8(0x0F)", "vdupq_n_u8(0x07)", "mask"),
    ("vld1q_u8_x4(base.add(64))", "vld1q_u8_x4(base.add(32))", "highOffset"),
])
def test_translated_operand_changes_break_neon_proof(adapter, tmp_path, old, new, field):
    original = adapter.generate(adapter.scalar.load_sources())
    assert original == adapter.OUTPUT.read_text()
    rules = adapter.generate(change_neon(adapter, old, new))
    assert rules != original
    proof = (adapter.OUTPUT.parent / "AvailabilityNeon.lean").read_text()
    path = tmp_path / "Neon.lean"
    path.write_text(proof.replace("import Sumeragi.AvailabilityNeonRules", rules))
    result = subprocess.run(["lake", "env", "lean", str(path)], cwd=ROOT / "formal/lean", check=False,
                            capture_output=True, text=True, timeout=120)
    assert result.returncode and "is false" in result.stdout + result.stderr, (field, result.stdout, result.stderr)
