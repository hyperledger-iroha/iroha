"""Mutation tests for the current-aware Iroha client registry guard."""

from __future__ import annotations

import importlib.util
import shutil
from pathlib import Path


REPO_ROOT = Path(__file__).resolve().parents[2]
SCRIPT = REPO_ROOT / "scripts/check_iroha_client_test_registry.py"
SPEC = importlib.util.spec_from_file_location("client_registry_guard", SCRIPT)
assert SPEC is not None and SPEC.loader is not None
guard = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(guard)


def _fixture(tmp_path: Path) -> Path:
    for relative in (
        guard.SOURCE,
        guard.INVENTORY,
        guard.FULL_INVENTORY,
        *guard.TEST_COMPANIONS,
    ):
        destination = tmp_path / relative
        destination.parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(REPO_ROOT / relative, destination)
    return tmp_path


def test_live_registry_passes() -> None:
    assert guard.check(REPO_ROOT) == []


def test_missing_inventory_fails_closed(tmp_path: Path) -> None:
    root = _fixture(tmp_path)
    (root / guard.INVENTORY).unlink()
    assert any("missing or non-regular" in finding for finding in guard.check(root))


def test_source_drift_is_rejected(tmp_path: Path) -> None:
    root = _fixture(tmp_path)
    source = root / guard.SOURCE
    source.write_text(source.read_text().replace("case: page=", "case: exact-page=", 1))
    assert any("source SHA-256 drifted" in finding for finding in guard.check(root))


def test_stable_id_drift_is_rejected(tmp_path: Path) -> None:
    root = _fixture(tmp_path)
    inventory = root / guard.INVENTORY
    inventory.write_text(inventory.read_text().replace("client-case-034", "client-case-099", 1))
    assert any("stable IDs" in finding for finding in guard.check(root))


def test_full_inventory_stable_id_drift_is_rejected(tmp_path: Path) -> None:
    root = _fixture(tmp_path)
    inventory = root / guard.FULL_INVENTORY
    inventory.write_text(
        inventory.read_text().replace("client-logical-0402", "client-logical-9999", 1)
    )
    assert any("full client registry stable IDs" in finding for finding in guard.check(root))


def test_companion_drift_is_rejected(tmp_path: Path) -> None:
    root = _fixture(tmp_path)
    companion = root / guard.TEST_COMPANIONS[0]
    companion.write_text(companion.read_text().replace("signed", "signed-drift", 1))
    assert any("companion SHA-256 drifted" in finding for finding in guard.check(root))


def test_external_wrapper_cannot_be_reclassified(tmp_path: Path) -> None:
    root = _fixture(tmp_path)
    inventory = root / guard.INVENTORY
    inventory.write_text(inventory.read_text().replace("\texternal-wrapper\n", "\tinternal\n", 1))
    findings = guard.check(root)
    assert any("exposure classes" in finding for finding in findings)
    assert any("externally selected transaction wrapper" in finding for finding in findings)


def test_candidate_target_must_remain_a_registered_test(tmp_path: Path) -> None:
    root = _fixture(tmp_path)
    inventory = root / guard.INVENTORY
    inventory.write_text(
        inventory.read_text().replace(
            "account_permissions_reads_are_exact_and_canonically_signed",
            "missing_account_permissions_target",
            1,
        )
    )
    assert any("targets are not tests" in finding for finding in guard.check(root))
