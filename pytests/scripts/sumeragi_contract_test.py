"""Regression tests for the Sumeragi Lean-to-Rust source review gate."""

from __future__ import annotations

import importlib
import json
import re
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


def test_ordered_rows_and_payload_hash_bind_their_helpers(contract):
    """The availability-only check must cover the same hash and stop rules as Chain."""
    core = "crates/iroha_sumeragi/src"
    node = "crates/iroha_core/src/sumeragi"
    stop = {
        f"{core}/availability/artifact.rs::impl RowOutcome for Hash32 {{",
        f"{core}/availability/artifact.rs::impl RowOutcome for Result<(), AvailabilityError> {{",
    }
    digest = {
        f"{core}/preimage.rs::pub const TAG_PAY:",
        f"{core}/preimage.rs::pub fn payload_hash(",
        f"{core}/crypto.rs::fn hash_payload(",
        f"{core}/bytes/shared.rs::impl crate::availability::PayloadBytes {{",
        f"{core}/bytes/shared.rs::impl<D> Clone for SharedBytes<D> {{",
        f"{node}/crypto.rs::fn hash_payload(",
        f"{node}/crypto/funded.rs::fn hash_payload(",
        f"{node}/driver/mod.rs::fn hash_payload(",
    }
    for name in ("AvailabilitySafety", "AvailabilityCustody", "AvailabilityLiveness", "AvailabilityReturn", "Chain"):
        model = f"Sumeragi.{name}"
        pins = contract.reviewed_sources(model)[model]
        assert stop <= pins.keys()
        if name != "AvailabilitySafety":
            assert digest <= pins.keys()
        if name == "AvailabilityReturn":
            artifact = f"{core}/availability/artifact"
            assert {
                f"{artifact}/custody.rs::fn reconstruct(",
                f"{artifact}.rs::fn check_codeword(",
                f"{artifact}.rs::fn check_payload(",
                f"{artifact}.rs::impl HashedPayload<'_> {{",
            } <= pins.keys()


def test_build_rescheduling_and_held_refusals_are_reviewed(contract):
    """Track rescheduling wherever a writer inventory constrains the build state."""
    for name in ("Pacemaker", "CompiledOwnProposal", "CompiledBuildState"):
        model = f"Sumeragi.{name}"
        pins = contract.reviewed_sources(model)[model]
        assert "crates/iroha_sumeragi/src/machine/propose.rs::fn aim_proposal(" in pins
    lane = "Sumeragi.LaneSafety"
    assert "crates/iroha_core/src/tx.rs::fn regate(" in contract.reviewed_sources(lane)[lane]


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
    monkeypatch.setattr(contract, "UNREGISTERED", {})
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


def test_every_module_is_registered_or_has_a_reason(contract):
    assert contract.coverage(ROOT / "formal/lean") == []


@pytest.fixture
def small(contract, monkeypatch, tmp_path):
    """A folder with one registered module and one that has a reason."""
    folder = tmp_path / "formal/lean/Sumeragi"
    folder.mkdir(parents=True)
    for name in ("Committee", "Example"):
        (folder / f"{name}.lean").write_text("", encoding="utf-8")
    manifest = tmp_path / "manifest.json"
    manifest.write_text('{"Sumeragi.Committee": {}}', encoding="utf-8")
    monkeypatch.setattr(contract, "ROOT", tmp_path)
    monkeypatch.setattr(contract, "MANIFEST", manifest)
    monkeypatch.setattr(contract, "MODELS", {"Sumeragi.Committee": {}})
    monkeypatch.setattr(contract, "UNREGISTERED", {"witness or fixture": ("Sumeragi.Example",)})
    monkeypatch.setattr(sys, "argv", ["sumeragi_contract", "--check"])
    assert contract.main() == 0
    return folder


def test_check_rejects_a_module_in_neither_table(contract, small, capsys):
    (small / "Added.lean").write_text("", encoding="utf-8")
    assert contract.main() == 1
    assert "Sumeragi.Added: in neither MODELS nor UNREGISTERED" in capsys.readouterr().err
    (small / "Added.lean").unlink()
    (small / "Nested").mkdir()
    (small / "Nested/Added.lean").write_text("", encoding="utf-8")
    assert contract.main() == 1
    assert "Sumeragi.Nested.Added: in neither MODELS nor UNREGISTERED" in capsys.readouterr().err


@pytest.mark.parametrize("name", ["Committee", "Example"])
def test_check_rejects_an_entry_without_a_file(contract, small, capsys, name):
    (small / f"{name}.lean").unlink()
    assert contract.main() == 1
    assert f"missing Lean module Sumeragi.{name}" in capsys.readouterr().err


def test_check_rejects_a_module_in_both_tables(contract, small, monkeypatch, capsys):
    monkeypatch.setattr(contract, "MODELS", {"Sumeragi.Committee": {}, "Sumeragi.Example": {}})
    assert contract.main() == 1
    assert "Sumeragi.Example: both registered in MODELS and listed in UNREGISTERED" in capsys.readouterr().err


def test_check_accepts_one_known_reason_for_each_module(contract, small, monkeypatch, capsys):
    monkeypatch.setattr(contract, "UNREGISTERED", {"reviewed by hand": ("Sumeragi.Example",)})
    assert contract.main() == 1
    assert "unknown reason for unregistered modules: reviewed by hand" in capsys.readouterr().err
    twice = {reason: ("Sumeragi.Example",) for reason in ("witness or fixture", "design only")}
    monkeypatch.setattr(contract, "UNREGISTERED", twice)
    assert contract.main() == 1
    assert "Sumeragi.Example: listed in UNREGISTERED more than once" in capsys.readouterr().err


def test_the_named_scripts_compare_or_write_the_modules(contract):
    """A module is compared by the script its reason names, and one translator writes a generated one."""
    prefix = "compared by "
    for reason, names in contract.UNREGISTERED.items():
        if not reason.startswith(prefix):
            continue
        script = ROOT / "scripts/formal" / reason.removeprefix(prefix)
        (tool,) = set(re.findall(r"tools/(\w+\.lean)", script.read_text(encoding="utf-8")))
        text = (ROOT / "formal/lean/tools" / tool).read_text(encoding="utf-8")
        rules = set(re.findall(r"\b(\w+)\.(\w*(?:Rust|Rules))\b", text))
        for name in names:
            module = (ROOT / "formal/lean" / name.replace(".", "/")).with_suffix(".lean").read_text(encoding="utf-8")
            spaces = re.findall(r"^namespace Sumeragi\.(\w+)$", module, re.M)
            defined = re.findall(r"^def (\w+)", module, re.M)
            assert rules & {(space, rule) for space in spaces for rule in defined}, f"{tool} takes no rule from {name}"
    scripts = [path.read_text(encoding="utf-8") for path in (ROOT / "scripts/formal").glob("*.py")]
    for name in contract.UNREGISTERED["generated program"]:
        output = re.compile(rf"""(OUTPUT|"output")\s*[=:].*\b{name.removeprefix("Sumeragi.")}\.lean""")
        assert sum(bool(output.search(text)) for text in scripts) == 1, f"no single translator writes {name}"


def test_the_proof_guide_states_the_current_counts(contract):
    guide = (ROOT / "formal/lean/README.md").read_text(encoding="utf-8")
    unregistered = sum(map(len, contract.UNREGISTERED.values()))
    registered = len(contract.MODELS)
    assert f"The table lists {registered} of the {registered + unregistered} modules" in guide
    for reason, names in contract.UNREGISTERED.items():
        label = re.sub(r"(\w+\.py)", r"`\1`", reason)
        assert f"| {label} | {len(names)} |" in guide, reason
