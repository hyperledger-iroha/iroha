"""Mutation tests for the current-aware core ZK consolidation guard."""

from __future__ import annotations

import importlib.util
from pathlib import Path


REPO_ROOT = Path(__file__).resolve().parents[2]
SCRIPT = REPO_ROOT / "scripts/check_zk_current_aware_consolidation.py"
SPEC = importlib.util.spec_from_file_location("zk_current_aware_guard", SCRIPT)
assert SPEC is not None and SPEC.loader is not None
guard = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(guard)


def _fixture(tmp_path: Path, monkeypatch) -> Path:
    for relative in (guard.SOURCE, guard.INVENTORY):
        destination = tmp_path / relative
        destination.parent.mkdir(parents=True, exist_ok=True)
        destination.write_bytes((REPO_ROOT / relative).read_bytes())
    revisions = {
        guard.OPENING_REVISION: guard._revision(REPO_ROOT, guard.OPENING_REVISION, []),
        guard.DONOR_BASE_REVISION: guard._revision(
            REPO_ROOT, guard.DONOR_BASE_REVISION, []
        ),
    }
    assert all(payload is not None for payload in revisions.values())
    monkeypatch.setattr(
        guard,
        "_revision",
        lambda root, revision, findings: revisions[revision],
    )
    return tmp_path


def _accept_source_identity(root: Path, monkeypatch) -> None:
    payload = (root / guard.SOURCE).read_bytes()
    monkeypatch.setattr(guard, "CLOSING_SHA256", guard._sha256(payload))
    monkeypatch.setattr(guard, "CLOSING_LINES", len(payload.splitlines()))
    monkeypatch.setattr(
        guard,
        "REPLACEMENT_RUST_LINES",
        guard.GROSS_DELETION - (guard.OPENING_LINES - guard.CLOSING_LINES),
    )
    monkeypatch.setattr(
        guard, "NET_REDUCTION", guard.OPENING_LINES - guard.CLOSING_LINES
    )


def test_live_consolidation_passes() -> None:
    assert guard.check(REPO_ROOT) == []


def test_missing_source_fails_closed(tmp_path: Path, monkeypatch) -> None:
    root = _fixture(tmp_path, monkeypatch)
    (root / guard.SOURCE).unlink()
    assert any("missing or non-regular" in finding for finding in guard.check(root))


def test_inventory_provenance_drift_is_rejected(tmp_path: Path, monkeypatch) -> None:
    root = _fixture(tmp_path, monkeypatch)
    inventory = root / guard.INVENTORY
    inventory.write_text(inventory.read_text().replace("schema=1", "schema=2", 1))
    monkeypatch.setattr(guard, "INVENTORY_SHA256", guard._sha256(inventory.read_bytes()))
    assert any("provenance header drifted" in finding for finding in guard.check(root))


def test_body_preimage_drift_is_rejected(tmp_path: Path, monkeypatch) -> None:
    root = _fixture(tmp_path, monkeypatch)
    inventory = root / guard.INVENTORY
    source = inventory.read_text()
    source = source.replace(
        "3d2464a1fbfc2af861c67c0961cb7b526f1eb715bed9772a56d10c8a976e5a6a",
        "0" * 64,
        1,
    )
    inventory.write_text(source)
    monkeypatch.setattr(guard, "INVENTORY_SHA256", guard._sha256(inventory.read_bytes()))
    monkeypatch.setattr(
        guard,
        "INVENTORY_DATA_SHA256",
        guard._sha256("\n".join(inventory.read_text().splitlines()[2:]).encode() + b"\n"),
    )
    assert any("opening body digest drifted" in finding for finding in guard.check(root))


def test_test_attribute_drift_is_rejected(tmp_path: Path, monkeypatch) -> None:
    root = _fixture(tmp_path, monkeypatch)
    source = root / guard.SOURCE
    source.write_text(source.read_text().replace("#[test]\n", "#[ignore]\n", 1))
    _accept_source_identity(root, monkeypatch)
    assert any("test name/attribute" in finding for finding in guard.check(root))


def test_public_declaration_drift_is_rejected(tmp_path: Path, monkeypatch) -> None:
    root = _fixture(tmp_path, monkeypatch)
    source = root / guard.SOURCE
    text = source.read_text()
    marker = "pub fn is_trusted_setup_backend_label"
    assert marker in text
    source.write_text(text.replace(marker, "fn     is_trusted_setup_backend_label", 1))
    _accept_source_identity(root, monkeypatch)
    assert any("public declaration" in finding for finding in guard.check(root))


def test_helper_definition_drift_is_rejected(tmp_path: Path, monkeypatch) -> None:
    root = _fixture(tmp_path, monkeypatch)
    source = root / guard.SOURCE
    text = source.read_text()
    marker = "fn assign_known_pasta_advice("
    assert marker in text
    source.write_text(text.replace(marker, "fn assign_known_pasta_advice_removed(", 1))
    _accept_source_identity(root, monkeypatch)
    assert any("helper definition delta drifted" in finding for finding in guard.check(root))


def test_current_only_behavior_drift_is_rejected(tmp_path: Path, monkeypatch) -> None:
    root = _fixture(tmp_path, monkeypatch)
    source = root / guard.SOURCE
    text = source.read_text()
    marker = "record_preparation_rejects_oversized_off_ledger_declaration"
    assert text.count(marker) == 1
    source.write_text(text.replace(marker, marker[:-1] + "x", 1))
    _accept_source_identity(root, monkeypatch)
    assert any("current-only behavior marker drifted" in finding for finding in guard.check(root))
