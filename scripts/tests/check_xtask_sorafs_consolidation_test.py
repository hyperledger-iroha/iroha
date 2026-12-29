"""Mutation tests for the SoraFS xtask consolidation guard."""

from __future__ import annotations

import importlib.util
import json
import shutil
from pathlib import Path


REPO_ROOT = Path(__file__).resolve().parents[2]
SCRIPT = REPO_ROOT / "scripts/check_xtask_sorafs_consolidation.py"
SPEC = importlib.util.spec_from_file_location("xtask_sorafs_guard", SCRIPT)
assert SPEC is not None and SPEC.loader is not None
guard = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(guard)


def _fixture(tmp_path: Path) -> Path:
    for relative in (guard.SOURCE, guard.ASSET, guard.LEDGER):
        destination = tmp_path / relative
        destination.parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(REPO_ROOT / relative, destination)
    return tmp_path


def test_live_consolidation_passes() -> None:
    assert guard.check(REPO_ROOT) == []


def test_missing_asset_fails_closed(tmp_path: Path) -> None:
    root = _fixture(tmp_path)
    (root / guard.ASSET).unlink()
    assert any("missing or non-regular" in finding for finding in guard.check(root))


def test_asset_drift_is_rejected(tmp_path: Path) -> None:
    root = _fixture(tmp_path)
    asset = root / guard.ASSET
    asset.write_bytes(asset.read_bytes().replace(b'"canary"', b'"stable"', 1))
    assert any("fixture SHA-256 drifted" in finding for finding in guard.check(root))


def test_include_consumer_drift_is_rejected(tmp_path: Path) -> None:
    root = _fixture(tmp_path)
    source = root / guard.SOURCE
    source.write_text(source.read_text().replace("taikai-01.json", "taikai-02.json", 1))
    assert any("one literal include_str" in finding for finding in guard.check(root))


def test_test_name_drift_is_rejected(tmp_path: Path) -> None:
    root = _fixture(tmp_path)
    source = root / guard.SOURCE
    source.write_text(
        source.read_text().replace(
            "fn taikai_cache_bundle_writes_artifacts",
            "fn taikai_cache_bundle_writes_changed_artifacts",
            1,
        )
    )
    assert any("test-name/attribute inventory drifted" in finding for finding in guard.check(root))


def test_postimage_test_drift_is_rejected(tmp_path: Path) -> None:
    root = _fixture(tmp_path)
    source = root / guard.SOURCE
    source.write_text(
        source.read_text().replace(
            f"fn {guard.POSTIMAGE_TEST_NAME}",
            f"fn changed_{guard.POSTIMAGE_TEST_NAME}",
            1,
        )
    )
    findings = guard.check(root)
    assert any("redirect postimage test evidence drifted" in finding for finding in findings)
    assert any("accepted candidate function-definition inventory drifted" in finding for finding in findings)


def test_redirect_policy_postimage_drift_is_rejected(tmp_path: Path) -> None:
    root = _fixture(tmp_path)
    source = root / guard.SOURCE
    source.write_text(
        source.read_text().replace(
            "reqwest::redirect::Policy::none()",
            "reqwest::redirect::Policy::limited(1)",
            1,
        )
    )
    assert any(
        "redirect-policy postimage drifted" in finding for finding in guard.check(root)
    )


def test_source_reduction_ledger_postimage_drift_is_rejected(tmp_path: Path) -> None:
    root = _fixture(tmp_path)
    ledger_path = root / guard.LEDGER
    document = json.loads(ledger_path.read_text())
    entry = next(item for item in document["tranches"] if item["id"] == guard.LEDGER_ID)
    entry["postimage"]["added_rust_lines"] += 1
    ledger_path.write_text(json.dumps(document, indent=2) + "\n")
    assert any(
        "ledger postimage provenance drifted" in finding for finding in guard.check(root)
    )


def test_duplicate_source_reduction_ledger_entry_is_rejected(tmp_path: Path) -> None:
    root = _fixture(tmp_path)
    ledger_path = root / guard.LEDGER
    document = json.loads(ledger_path.read_text())
    entry = next(item for item in document["tranches"] if item["id"] == guard.LEDGER_ID)
    document["tranches"].append(dict(entry))
    ledger_path.write_text(json.dumps(document, indent=2) + "\n")
    assert any(
        "must contain exactly one" in finding for finding in guard.check(root)
    )


def test_duplicate_definition_drift_is_rejected(tmp_path: Path) -> None:
    root = _fixture(tmp_path)
    source = root / guard.SOURCE
    source.write_text(
        source.read_text()
        + "\nfn accidental_duplicate_helper() {}\nfn accidental_duplicate_helper() {}\n"
    )
    findings = guard.check(root)
    assert any("function-definition inventory drifted" in finding for finding in findings)
    assert any("duplicate function names drifted" in finding for finding in findings)
