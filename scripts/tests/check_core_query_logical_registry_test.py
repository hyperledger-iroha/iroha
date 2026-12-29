"""Mutation tests for the Core query logical-registry guard."""

from __future__ import annotations

import importlib.util
import shutil
from pathlib import Path


ROOT = Path(__file__).resolve().parents[2]
SCRIPT = ROOT / "scripts/check_core_query_logical_registry.py"
SPEC = importlib.util.spec_from_file_location("core_query_registry", SCRIPT)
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


def test_rejects_source_or_body_mutation(tmp_path: Path) -> None:
    root = _fixture(tmp_path)
    path = root / GUARD.MAIN
    path.write_text(
        path.read_text().replace("core_query_case_0001", "core_query_case_9999", 1)
    )
    errors = GUARD.check(root)
    assert any("SHA-256 mismatch" in error for error in errors)
    assert any("typed source invocations" in error for error in errors)


def test_rejects_inventory_mutation(tmp_path: Path) -> None:
    root = _fixture(tmp_path)
    path = root / GUARD.ASSET
    path.write_text(
        path.read_text().replace("core_query_case_0001", "core_query_case_9999", 1)
    )
    errors = GUARD.check(root)
    assert any("byte identity" in error for error in errors)
    assert any("stable IDs" in error for error in errors)


def test_rejects_missing_inventory_consumer(tmp_path: Path) -> None:
    root = _fixture(tmp_path)
    path = root / GUARD.MAIN
    path.write_text(
        path.read_text().replace(
            'include_str!("query_logical_case_inventory.v1.tsv")', '"removed"', 1
        )
    )
    errors = GUARD.check(root)
    assert any("exactly one source consumer" in error for error in errors)


def test_rejects_new_operational_selector(tmp_path: Path) -> None:
    root = _fixture(tmp_path)
    internal = next(
        row.split("\t")[3]
        for row in (root / GUARD.ASSET).read_text().splitlines()[1:]
        if row.split("\t")[5].startswith("core_query_case_")
    )
    selector = root / "scripts/new_core_query_selector.sh"
    selector.parent.mkdir(parents=True, exist_ok=True)
    selector.write_text(f"cargo test -p iroha_core {internal}\n")
    assert any("became operational selectors" in error for error in GUARD.check(root))


def test_rejects_external_wrapper_removal(tmp_path: Path) -> None:
    root = _fixture(tmp_path)
    external = next(
        row.split("\t")[3]
        for row in (root / GUARD.ASSET).read_text().splitlines()[1:]
        if row.split("\t")[5] == "external"
    )
    path = root / GUARD.MAIN
    path.write_text(path.read_text().replace(f"fn {external}(", f"fn removed_{external}(", 1))
    assert any("must remain literal once" in error for error in GUARD.check(root))
