"""Mutation tests for the Sumeragi v2 logical-case registry guard."""

from __future__ import annotations

import importlib.util
import json
import shutil
from pathlib import Path


ROOT = Path(__file__).resolve().parents[2]
SCRIPT = ROOT / "scripts" / "check_sumeragi_v2_logical_registries.py"
SPEC = importlib.util.spec_from_file_location("sumeragi_v2_registries", SCRIPT)
assert SPEC is not None and SPEC.loader is not None
GUARD = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(GUARD)


def _fixture(tmp_path: Path) -> Path:
    manifest = json.loads((ROOT / GUARD.MANIFEST).read_text())
    paths = [GUARD.MANIFEST]
    paths.extend(Path(item["path"]) for item in manifest["sources"])
    paths.extend(Path(item["inventory"]) for item in manifest["families"])
    for relative in paths:
        target = tmp_path / relative
        target.parent.mkdir(parents=True, exist_ok=True)
        shutil.copy2(ROOT / relative, target)
    return tmp_path


def test_repository_registries_pass() -> None:
    assert GUARD.check(ROOT) == []


def test_rejects_source_mutation(tmp_path: Path) -> None:
    root = _fixture(tmp_path)
    manifest = json.loads((root / GUARD.MANIFEST).read_text())
    path = next(
        root / Path(item["path"])
        for item in manifest["sources"]
        if "sumeragi_worker_case_0001"
        in (root / Path(item["path"])).read_text()
    )
    path.write_text(path.read_text().replace("sumeragi_worker_case_0001", "sumeragi_worker_case_9999", 1))
    errors = GUARD.check(root)
    assert any("SHA-256 mismatch" in error for error in errors)


def test_rejects_inventory_mutation(tmp_path: Path) -> None:
    root = _fixture(tmp_path)
    manifest = json.loads((root / GUARD.MANIFEST).read_text())
    path = root / Path(manifest["families"][0]["inventory"])
    path.write_text(path.read_text().replace("sumeragi_worker_case_0001", "sumeragi_worker_case_9999", 1))
    errors = GUARD.check(root)
    assert any("SHA-256 mismatch" in error for error in errors)
    assert any("stable IDs" in error for error in errors)


def test_rejects_manifest_mutation(tmp_path: Path) -> None:
    root = _fixture(tmp_path)
    path = root / GUARD.MANIFEST
    manifest = json.loads(path.read_text())
    manifest["sources"][0]["closing_lines"] += 1
    path.write_text(json.dumps(manifest, indent=2, sort_keys=True) + "\n")
    errors = GUARD.check(root)
    assert any("line" in error or "manifest SHA-256" in error for error in errors)


def test_rejects_duplicate_consumer(tmp_path: Path) -> None:
    root = _fixture(tmp_path)
    manifest = json.loads((root / GUARD.MANIFEST).read_text())
    family = manifest["families"][0]["name"]
    source = root / "crates/iroha_core/src/sumeragi/v2_worker.rs"
    marker = f'include_str!("{family}_logical_case_inventory.v1.tsv")'
    source.write_text(source.read_text().replace(marker, f"({marker}, {marker}).0", 1))
    errors = GUARD.check(root)
    assert any("exactly one include_str" in error for error in errors)


def test_rejects_external_rename_map_mutation(tmp_path: Path) -> None:
    root = _fixture(tmp_path)
    path = root / GUARD.MANIFEST
    manifest = json.loads(path.read_text())
    opening = next(iter(manifest["external_renames"]))
    manifest["external_renames"][opening] = "forged_external_target"
    path.write_text(json.dumps(manifest, indent=2, sort_keys=True) + "\n")
    errors = GUARD.check(root)
    assert any("authorized external rename map drifted" in error for error in errors)


def test_rejects_reviewed_postimage_provenance_mutation(tmp_path: Path) -> None:
    root = _fixture(tmp_path)
    path = root / GUARD.MANIFEST
    manifest = json.loads(path.read_text())
    manifest["reviewed_postimage_provenance"]["overlay_revision"] = "0" * 40
    path.write_text(json.dumps(manifest, indent=2, sort_keys=True) + "\n")
    errors = GUARD.check(root)
    assert any("reviewed postimage provenance drifted" in error for error in errors)
