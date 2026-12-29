"""Mutation tests for the Core SoraCloud logical-case registry guard."""

from __future__ import annotations

import importlib.util
import shutil
from pathlib import Path


ROOT = Path(__file__).resolve().parents[2]
SCRIPT = ROOT / "scripts" / "check_core_soracloud_logical_registry.py"
SPEC = importlib.util.spec_from_file_location("core_soracloud_registry", SCRIPT)
assert SPEC is not None and SPEC.loader is not None
GUARD = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(GUARD)


def _fixture(tmp_path: Path) -> Path:
    for relative in (GUARD.MAIN, GUARD.TAIL, GUARD.ASSET):
        target = tmp_path / relative
        target.parent.mkdir(parents=True, exist_ok=True)
        shutil.copy2(ROOT / relative, target)
    return tmp_path


def test_repository_registry_passes() -> None:
    assert GUARD.check(ROOT) == []


def test_rejects_source_mutation(tmp_path: Path) -> None:
    root = _fixture(tmp_path)
    path = root / GUARD.MAIN
    path.write_text(path.read_text().replace("soracloud_case_0001", "soracloud_case_9999", 1))
    errors = GUARD.check(root)
    assert any("SHA-256 mismatch" in error for error in errors)
    assert any("typed source invocations" in error for error in errors)


def test_rejects_asset_mutation(tmp_path: Path) -> None:
    root = _fixture(tmp_path)
    path = root / GUARD.ASSET
    path.write_text(path.read_text().replace("soracloud_case_0001", "soracloud_case_9999", 1))
    errors = GUARD.check(root)
    assert any("SHA-256 mismatch" in error for error in errors)
    assert any("stable case IDs" in error for error in errors)


def test_rejects_missing_external_wrapper(tmp_path: Path) -> None:
    root = _fixture(tmp_path)
    row = next(
        row
        for row in __import__("csv").DictReader(
            (root / GUARD.ASSET).read_text().splitlines(), delimiter="\t"
        )
        if row["classification"] == "external"
    )
    path = root / GUARD.MAIN
    source = path.read_text()
    path.write_text(source.replace(f"fn {row['opening_name']}(", "fn removed_wrapper(", 1))
    errors = GUARD.check(root)
    assert any("external wrapper" in error for error in errors)


def test_rejects_duplicated_inventory_consumer(tmp_path: Path) -> None:
    root = _fixture(tmp_path)
    path = root / GUARD.MAIN
    source = path.read_text()
    marker = 'include_str!("soracloud_logical_case_inventory.v1.tsv")'
    path.write_text(source.replace(marker, f"({marker}, {marker}).0", 1))
    errors = GUARD.check(root)
    assert any("exactly one include_str" in error for error in errors)
