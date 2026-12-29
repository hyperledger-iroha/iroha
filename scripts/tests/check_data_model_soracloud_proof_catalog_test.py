"""Tests for the SoraCloud proof-schema expectation catalog guard."""

from __future__ import annotations

import importlib.util
import json
import shutil
from pathlib import Path


ROOT = Path(__file__).resolve().parents[2]
SCRIPT = ROOT / "scripts/check_data_model_soracloud_proof_catalog.py"
SPEC = importlib.util.spec_from_file_location("soracloud_proof_catalog", SCRIPT)
assert SPEC is not None and SPEC.loader is not None
GUARD = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(GUARD)


def _copy_inputs(tmp_path: Path) -> Path:
    (tmp_path / GUARD.SOURCE.parent).mkdir(parents=True)
    (tmp_path / GUARD.ASSET.parent).mkdir(parents=True)
    shutil.copy2(ROOT / GUARD.SOURCE, tmp_path / GUARD.SOURCE)
    shutil.copy2(ROOT / GUARD.ASSET, tmp_path / GUARD.ASSET)
    for relative, *_ in GUARD.MIGRATION_SOURCES:
        (tmp_path / relative.parent).mkdir(parents=True, exist_ok=True)
        shutil.copy2(ROOT / relative, tmp_path / relative)
    shutil.copytree(ROOT / GUARD.FIXTURE_ROOT, tmp_path / GUARD.FIXTURE_ROOT)
    return tmp_path


def test_repository_catalog_passes() -> None:
    report = GUARD.check(ROOT)
    assert report["case_count"] == 5
    assert report["test_count"] == 215
    assert report["consumer_count"] == 6
    assert report["fixture_count"] == 5
    assert report["net_reduction"] == 1_403


def test_rejects_catalog_byte_mutation(tmp_path: Path) -> None:
    root = _copy_inputs(tmp_path)
    asset = root / GUARD.ASSET
    asset.write_bytes(asset.read_bytes() + b"\n")

    try:
        GUARD.check(root)
    except ValueError as error:
        assert "byte length drifted" in str(error)
    else:  # pragma: no cover - defensive
        raise AssertionError("mutated catalog passed")


def test_rejects_manifest_fixture_preimage_mutation(tmp_path: Path) -> None:
    root = _copy_inputs(tmp_path)
    fixture = root / GUARD.FIXTURE_ROOT / GUARD.FIXTURES[0][0]
    fixture.write_bytes(fixture.read_bytes()[:-1] + b"X")

    try:
        GUARD.check(root)
    except ValueError as error:
        assert "fixture SHA-256 drifted" in str(error)
    else:  # pragma: no cover - defensive
        raise AssertionError("mutated manifest fixture passed")


def test_rejects_extra_manifest_fixture(tmp_path: Path) -> None:
    root = _copy_inputs(tmp_path)
    (root / GUARD.FIXTURE_ROOT / "untracked.json").write_text("{}", encoding="utf-8")

    try:
        GUARD.check(root)
    except ValueError as error:
        assert "package inventory drifted" in str(error)
    else:  # pragma: no cover - defensive
        raise AssertionError("extra manifest fixture passed")


def test_rejects_case_order_mutation(tmp_path: Path, monkeypatch) -> None:
    root = _copy_inputs(tmp_path)
    asset = root / GUARD.ASSET
    catalog = json.loads(asset.read_text(encoding="utf-8"))
    catalog["cases"][0], catalog["cases"][1] = catalog["cases"][1], catalog["cases"][0]
    payload = json.dumps(catalog, separators=(",", ":")).encode()
    payload += b" " * (GUARD.ASSET_BYTES - len(payload))
    asset.write_bytes(payload)
    monkeypatch.setattr(GUARD, "ASSET_SHA256", GUARD._sha256(payload))

    try:
        GUARD.check(root)
    except ValueError as error:
        assert "ordered logical case inventory drifted" in str(error)
    else:  # pragma: no cover - defensive
        raise AssertionError("reordered cases passed")


def test_rejects_removed_consumer(tmp_path: Path, monkeypatch) -> None:
    root = _copy_inputs(tmp_path)
    source = root / GUARD.SOURCE
    payload = source.read_text(encoding="utf-8").replace(
        'include_bytes!("fixtures/proof_schema_expectations.v1.json")',
        'include_bytes!("fixtures/missing.v1.json")',
        1,
    )
    source.write_text(payload, encoding="utf-8")
    monkeypatch.setattr(
        GUARD, "CLOSING_SOURCE_SHA256", GUARD._sha256(source.read_bytes())
    )

    try:
        GUARD.check(root)
    except ValueError as error:
        assert "exactly one Rust consumer" in str(error)
    else:  # pragma: no cover - defensive
        raise AssertionError("removed consumer passed")


def test_rejects_named_wrapper_mutation(tmp_path: Path, monkeypatch) -> None:
    root = _copy_inputs(tmp_path)
    source = root / GUARD.SOURCE
    payload = source.read_text(encoding="utf-8").replace(
        "fn soracloud_fhe_input_admission_schema_advertises_backend(",
        "fn renamed_input_admission_schema_case(",
        1,
    )
    source.write_text(payload, encoding="utf-8")
    monkeypatch.setattr(
        GUARD, "CLOSING_SOURCE_SHA256", GUARD._sha256(source.read_bytes())
    )

    try:
        GUARD.check(root)
    except ValueError as error:
        assert "externally named test inventory drifted" in str(error)
    else:  # pragma: no cover - defensive
        raise AssertionError("renamed wrapper passed")
