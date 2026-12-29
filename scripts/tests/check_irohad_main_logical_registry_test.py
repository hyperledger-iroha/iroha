"""Mutation tests for the irohad main logical-registry guard."""

from __future__ import annotations

import importlib.util
import shutil
from pathlib import Path


ROOT = Path(__file__).resolve().parents[2]
SCRIPT = ROOT / "scripts/check_irohad_main_logical_registry.py"
SPEC = importlib.util.spec_from_file_location("irohad_main_registry", SCRIPT)
assert SPEC is not None and SPEC.loader is not None
GUARD = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(GUARD)


def _fixture(tmp_path: Path) -> Path:
    for relative in (*GUARD.SOURCES, GUARD.ASSET):
        target = tmp_path / relative
        target.parent.mkdir(parents=True, exist_ok=True)
        shutil.copy2(ROOT / relative, target)
    return tmp_path


def test_live_registry_passes() -> None:
    assert GUARD.check(ROOT) == []


def test_rejects_source_mutation(tmp_path: Path) -> None:
    root = _fixture(tmp_path)
    path = root / GUARD.MAIN
    path.write_text(path.read_text().replace("irohad_main_case_0001", "irohad_main_case_9999", 1))
    errors = GUARD.check(root)
    assert any("SHA-256 mismatch" in error for error in errors)
    assert any("typed source invocations" in error for error in errors)


def test_rejects_inventory_mutation(tmp_path: Path) -> None:
    root = _fixture(tmp_path)
    path = root / GUARD.ASSET
    path.write_text(path.read_text().replace("irohad_main_case_0001", "irohad_main_case_9999", 1))
    errors = GUARD.check(root)
    assert any("byte identity" in error for error in errors)
    assert any("stable IDs" in error for error in errors)


def test_rejects_missing_inventory_consumer(tmp_path: Path) -> None:
    root = _fixture(tmp_path)
    path = root / GUARD.MAIN
    path.write_text(
        path.read_text().replace(
            'include_str!("main/irohad_main_logical_case_inventory.v1.tsv")',
            '"removed"',
            1,
        )
    )
    assert any("three typed source consumers" in error for error in GUARD.check(root))


def test_rejects_new_operational_selector(tmp_path: Path) -> None:
    root = _fixture(tmp_path)
    internal = next(
        line.split("\t")[1]
        for line in (root / GUARD.ASSET).read_text().splitlines()
        if "\tregistry\t" in line
    )
    selector = root / "scripts/new_irohad_main_selector.sh"
    selector.parent.mkdir(parents=True, exist_ok=True)
    selector.write_text(f"cargo test -p irohad {internal}\n")
    assert any("became operational selectors" in error for error in GUARD.check(root))


def test_generated_environment_inventory_is_not_an_operational_selector(
    tmp_path: Path,
) -> None:
    root = _fixture(tmp_path)
    internal = next(
        line.split("\t")[1]
        for line in (root / GUARD.ASSET).read_text().splitlines()
        if "\tregistry\t" in line
    )
    inventory = root / "specs/agents/env_var_inventory.md"
    inventory.parent.mkdir(parents=True, exist_ok=True)
    inventory.write_text(f"generated context: {internal}\n")
    assert not any("became operational selectors" in error for error in GUARD.check(root))


def test_rejects_literal_wrapper_partition_mutation(tmp_path: Path) -> None:
    root = _fixture(tmp_path)
    wrapper = next(
        line.split("\t")[1]
        for line in (root / GUARD.ASSET).read_text().splitlines()
        if "\texternal_wrapper\t" in line
    )
    path = root / GUARD.MAIN
    path.write_text(path.read_text().replace(f"fn {wrapper}(", f"fn removed_{wrapper}(", 1))
    assert any("literal wrapper set drifted" in error for error in GUARD.check(root))
