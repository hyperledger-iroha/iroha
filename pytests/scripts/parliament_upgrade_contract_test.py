"""Ensure unreviewed handlers and proofs outside the audited root fail the source check."""

import importlib
import sys
from pathlib import Path

import pytest


def test_reviewed_proof_and_handler_coverage(monkeypatch, tmp_path, capsys):
    monkeypatch.syspath_prepend(str(Path(__file__).resolve().parents[2] / "scripts/formal"))
    contract = importlib.import_module("parliament_upgrade_contract")
    name = contract.LIBRARY
    root = tmp_path / f"{name}.lean"
    root.write_text(f"import {name}.Decision\n")
    folder = tmp_path / name
    folder.mkdir()
    model = folder / "Decision.lean"
    model.write_text("-- Rust: decision.rs::fn decide(\n")
    rust = tmp_path / "decision.rs"
    rust.write_text("fn decide() { quorum() }\n")
    monkeypatch.setattr(importlib.import_module("isi_catalog"), "ROOT", tmp_path)
    monkeypatch.setattr(contract, "LEAN", tmp_path)
    monkeypatch.setattr(contract, "MANIFEST", tmp_path / "pins.json")
    monkeypatch.setattr(sys, "argv", ["contract", "--refresh"])
    assert contract.main() == 0
    pinned = contract.MANIFEST.read_bytes()
    monkeypatch.setattr(sys, "argv", ["contract", "--check"])
    assert contract.main() == 0
    rust.write_text("fn decide() { true }\n")
    assert contract.main() == 1
    assert "Rust source changed" in capsys.readouterr().err
    assert contract.MANIFEST.read_bytes() == pinned
    root.write_text(f"/-\nimport {name}.Decision\n-/\n")
    with pytest.raises(contract.CatalogError, match="omits proof modules"):
        contract.reviewed_sources(tmp_path)
