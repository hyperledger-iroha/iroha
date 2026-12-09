"""Regression tests for the Sumeragi Lean-to-Rust source review gate."""

from __future__ import annotations

import importlib
import json
import sys
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[2]


@pytest.fixture
def contract(monkeypatch):
    monkeypatch.syspath_prepend(str(ROOT / "scripts/formal"))
    return importlib.import_module("sumeragi_contract")


def test_repository_matches_reviewed_models(contract):
    actual = contract.reviewed_sources()
    pinned = json.loads(contract.MANIFEST.read_text(encoding="utf-8"))
    assert contract.differences(actual, pinned) == []


def test_availability_checks_all_its_pins_without_changing_other_models(contract, monkeypatch, tmp_path, capsys):
    manifest = tmp_path / "manifest.json"
    pins = {"Sumeragi.AvailabilityWeightRules": {"source": "reviewed"}, "Sumeragi.Safety": {}}
    manifest.write_text(json.dumps(pins))
    monkeypatch.setattr(contract, "MANIFEST", manifest)
    monkeypatch.setattr(sys, "argv", ["sumeragi_contract", "--check-availability"])

    def sources(prefix):
        assert prefix == "Sumeragi.Availability"
        return {"Sumeragi.AvailabilityWeightRules": {"source": "reviewed"}}

    monkeypatch.setattr(contract, "reviewed_sources", sources)
    assert contract.main() == 0
    pins["Sumeragi.AvailabilityRemoved"] = {}
    manifest.write_text(json.dumps(pins))
    assert contract.main() == 1
    assert "Sumeragi.AvailabilityRemoved" in capsys.readouterr().err
    assert json.loads(manifest.read_text()) == pins


def test_missing_extra_and_malformed_pins(contract):
    actual = {"Safety": {"a": "1", "b": "2"}, "Rotation": {"c": "3"}}
    pinned = {"Safety": {"b": "0", "d": "2"}, "Extra": {}, "Rotation": []}
    assert contract.differences(actual, pinned) == [
        "Extra: changed set of reviewed models",
        "Rotation: malformed source anchor table",
        "Safety: changed set of Rust anchors: a",
        "Safety: Rust source changed: b",
        "Safety: changed set of Rust anchors: d",
    ]
    assert contract.differences(actual, {}) == [
        "Rotation: changed set of reviewed models",
        "Safety: changed set of reviewed models",
    ]


def test_only_changes_inside_a_reviewed_item_invalidate_it(contract, monkeypatch, tmp_path, capsys):
    """Keep checks read-only and force re-review for changes inside the anchored body."""
    monkeypatch.setattr(importlib.import_module("isi_catalog"), "ROOT", tmp_path)
    monkeypatch.setattr(contract, "ROOT", tmp_path)
    module = tmp_path / "formal/lean/Sumeragi/Committee.lean"
    module.parent.mkdir(parents=True)
    module.write_text("namespace Sumeragi\nend Sumeragi\n", encoding="utf-8")
    monkeypatch.setattr(contract, "MODELS", {"Sumeragi.Committee": {"types": ("fn quorum(",)}})
    manifest = tmp_path / "manifest.json"
    monkeypatch.setattr(contract, "MANIFEST", manifest)
    source = tmp_path / "crates/iroha_sumeragi/src/types.rs"
    source.parent.mkdir(parents=True)
    original = "fn quorum(n: usize) -> usize {\n    let f = (n - 1) / 3;\n    n - f\n}\n"
    source.write_text(original, encoding="utf-8")
    monkeypatch.setattr(sys, "argv", ["sumeragi_contract", "--refresh"])
    assert contract.main() == 0
    initial_pins = manifest.read_bytes()

    monkeypatch.setattr(sys, "argv", ["sumeragi_contract", "--check"])
    source.write_text(original + "fn unrelated() {}\n", encoding="utf-8")
    assert contract.main() == 0
    source.write_text(original.replace("n - f", "n"), encoding="utf-8")
    assert contract.main() == 1
    message = capsys.readouterr().err
    assert "Sumeragi.Committee: Rust source changed: crates/iroha_sumeragi/src/types.rs::fn quorum(" in message
    assert manifest.read_bytes() == initial_pins

    source.write_text("fn renamed() {}\n", encoding="utf-8")
    assert contract.main() == 1
    assert "matches 0 lines" in capsys.readouterr().err

    module.unlink()
    assert contract.main() == 1
    assert "missing Lean module Sumeragi.Committee" in capsys.readouterr().err
