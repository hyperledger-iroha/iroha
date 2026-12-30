"""Source and kernel regression checks for the native DA/RBC readiness rule."""

import importlib
import os
from pathlib import Path
import subprocess

import pytest


ROOT = Path(__file__).resolve().parents[2]
LEAN = ROOT / "formal/lean"


@pytest.fixture
def adapter(monkeypatch):
    monkeypatch.syspath_prepend(str(ROOT / "scripts/formal"))
    return importlib.import_module("sumeragi_availability_refinement")


def change(text, old, new):
    """Keep each mutation tied to one unambiguous production expression."""
    assert text.count(old) == 1
    return text.replace(old, new)


@pytest.mark.parametrize(("old", "new", "expression"), [
    ("ready_stripes: 0,", "ready_stripes: 1,", "⟨1, 0⟩"),
    ("index / width ==", "index % width ==", "index % width"),
    ("if self.frontier_rows == k", "if self.frontier_rows != k", "rows != k"),
    ("self.ready_stripes * width..", "self.ready_stripes + width..", "ready + width"),
    ("if self.frontier_rows < k", "if self.frontier_rows <= k", "count <= k"),
    ("if self.ready_stripes != self.shape", "if self.ready_stripes == self.shape", "ready == stripes"),
])
def test_supported_rule_changes_reach_lean(adapter, old, new, expression):
    source = adapter.SOURCE.read_text()
    output = adapter.generate(change(source, old, new))
    assert expression in output
    assert output != adapter.OUTPUT.read_text()


@pytest.mark.parametrize(("old", "new"), [
    ("if slot.is_some()", "if slot.is_none()"),
    ("*slot = Some(chunk.bytes);", "*slot = None;"),
    ("chunk.bytes.admit(budget).map_err(AcquisitionError::Bytes)?;",
     "let _ = chunk.bytes.admit(budget);"),
    ("rows.push_reserved(None);", "rows.push_reserved(Some(RowBytes::default()));"),
    ("if self.shape.is_none()", "if self.shape.is_some()"),
    (".chunks_exact(width)", ".chunks(width)"),
    ("stripe.iter().flatten().count()", "stripe.len()"),
    ("self.rows = None;", "self.rows = None; self.ready_stripes = 0;"),
    ("impl PayloadAcquisition {", "#[cfg(test)]\nimpl PayloadAcquisition {"),
    ("use iroha_allocation::{AllocationBudget", "type usize = u8;\nuse iroha_allocation::{AllocationBudget"),
    ("use iroha_primitives::erasure::rs16::compact", "use crate::unreviewed::compact"),
])
def test_unsupported_token_or_binding_changes_are_rejected(adapter, old, new):
    with pytest.raises(ValueError):
        adapter.generate(change(adapter.SOURCE.read_text(), old, new))


def test_redirected_module_rejected(adapter, tmp_path):
    owner = Path("crates/iroha_sumeragi/src/lib.rs")
    target = tmp_path / owner
    target.parent.mkdir(parents=True)
    target.write_text(change((ROOT / owner).read_text(), "pub mod availability;",
                             '#[path="other.rs"] pub mod availability;'))
    with pytest.raises(ValueError):
        adapter.generate(adapter.SOURCE.read_text(), root=tmp_path)


def test_check_detects_stale_rules_without_rewriting(adapter, tmp_path, monkeypatch):
    source = tmp_path / "acquisition.rs"
    output = tmp_path / "AvailabilityRustRules.lean"
    source.write_text(adapter.SOURCE.read_text())
    output.write_text(adapter.OUTPUT.read_text())
    monkeypatch.setattr(adapter, "SOURCE", source)
    monkeypatch.setattr(adapter, "OUTPUT", output)
    monkeypatch.setattr("sys.argv", ["refinement", "--check"])
    adapter.main()
    source.write_text(change(source.read_text(), "frontier_rows: 0,", "frontier_rows: 2,"))
    before = output.read_bytes()
    with pytest.raises(SystemExit) as stale:
        adapter.main()
    assert stale.value.code != 0
    assert output.read_bytes() == before
    monkeypatch.setattr("sys.argv", ["refinement", "--write"])
    adapter.main()
    assert "⟨0, 2⟩" in output.read_text()


def test_changed_guards_break_the_kernel_proof(adapter, tmp_path):
    """Type-check the unmodified general theorem against original and mutated Rust rules."""
    subprocess.run(["lake", "build", "Sumeragi.AvailabilityNativeFrontier"], cwd=LEAN, check=True)
    lean_path = subprocess.check_output(["lake", "env", "printenv", "LEAN_PATH"], cwd=LEAN, text=True).strip()
    # Prepend only the generated module. All other imports come from the pinned project.
    env = f"LEAN_PATH={tmp_path}{os.pathsep}{lean_path}"
    run_lean = ["lake", "env", "env", env, "lean"]
    # A separate root module lets Lean resolve the original Sumeragi imports
    # through Lake while substituting just the rules under test.
    module = tmp_path / "RulesUnderTest.lean"
    probe = tmp_path / "FrontierProof.lean"
    proof_source = (LEAN / "Sumeragi/AvailabilityNativeFrontier.lean").read_text()
    probe.write_text(change(proof_source, "import Sumeragi.AvailabilityRustRules", "import RulesUnderTest"))
    source = adapter.SOURCE.read_text()
    incomplete = change(source, "if self.ready_stripes != self.shape", "if self.ready_stripes == self.shape")
    gap = change(source, "if self.frontier_rows < k", "if self.frontier_rows <= k")
    for rust, expected_error in [(source, None), (incomplete, "Ready"), (gap, "scan")]:
        module.write_text(adapter.generate(rust))
        subprocess.run([*run_lean, f"--root={tmp_path}", "-o", module.with_suffix(".olean"), module],
                       cwd=LEAN, check=True, capture_output=True, text=True)
        proof = subprocess.run([*run_lean, f"--root={tmp_path}", probe],
                               cwd=LEAN, capture_output=True, text=True)
        if expected_error is None:
            assert proof.returncode == 0, proof.stdout + proof.stderr
        else:
            assert proof.returncode != 0
            assert "error:" in proof.stdout + proof.stderr
            assert expected_error in proof.stdout + proof.stderr
