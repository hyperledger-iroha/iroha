"""Mutation tests for the Connect bridge logical-registry guard."""

from __future__ import annotations

import importlib.util
import shutil
from pathlib import Path


ROOT = Path(__file__).resolve().parents[2]
SCRIPT = ROOT / "scripts" / "check_connect_bridge_logical_registry.py"
SPEC = importlib.util.spec_from_file_location("connect_bridge_registry", SCRIPT)
assert SPEC is not None and SPEC.loader is not None
GUARD = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(GUARD)


def _fixture(tmp_path: Path) -> Path:
    for relative in (*GUARD.SOURCES, GUARD.ASSET):
        target = tmp_path / relative
        target.parent.mkdir(parents=True, exist_ok=True)
        shutil.copy2(ROOT / relative, target)
    return tmp_path


def test_repository_registry_passes() -> None:
    assert GUARD.check(ROOT) == []


def test_rejects_source_mutation(tmp_path: Path) -> None:
    root = _fixture(tmp_path)
    path = root / GUARD.MAIN
    path.write_text(path.read_text().replace("connect_bridge_case_0001", "connect_bridge_case_9999", 1))
    errors = GUARD.check(root)
    assert any("SHA-256 mismatch" in error for error in errors)
    assert any("typed source invocations" in error for error in errors)


def test_rejects_inventory_mutation(tmp_path: Path) -> None:
    root = _fixture(tmp_path)
    path = root / GUARD.ASSET
    path.write_text(path.read_text().replace("connect_bridge_case_0001", "connect_bridge_case_9999", 1))
    errors = GUARD.check(root)
    assert any("SHA-256 mismatch" in error for error in errors)
    assert any("stable IDs" in error for error in errors)


def test_rejects_missing_external_wrapper(tmp_path: Path) -> None:
    root = _fixture(tmp_path)
    name = sorted(GUARD.EXTERNAL_WRAPPERS)[0]
    path = root / GUARD.MAIN
    path.write_text(path.read_text().replace(f"fn {name}(", "fn removed_external_wrapper(", 1))
    errors = GUARD.check(root)
    assert any(f"external wrapper {name}" in error for error in errors)


def test_rejects_duplicate_inventory_consumer(tmp_path: Path) -> None:
    root = _fixture(tmp_path)
    path = root / GUARD.MAIN
    marker = 'include_str!("connect_bridge_logical_case_inventory.v1.tsv")'
    path.write_text(path.read_text().replace(marker, f"({marker}, {marker}).0", 1))
    errors = GUARD.check(root)
    assert any("exactly one include_str" in error for error in errors)


def test_rejects_new_operational_selector(tmp_path: Path) -> None:
    root = _fixture(tmp_path)
    internal = next(
        line.split("\t")[1]
        for line in (root / GUARD.ASSET).read_text().splitlines()
        if line and not line.startswith("#") and "\tregistry\t" in line
    )
    selector = root / "scripts" / "new_selector.sh"
    selector.parent.mkdir(parents=True, exist_ok=True)
    selector.write_text(f"cargo test -p connect_norito_bridge {internal}\n")
    errors = GUARD.check(root)
    assert any("became operational selectors" in error for error in errors)
