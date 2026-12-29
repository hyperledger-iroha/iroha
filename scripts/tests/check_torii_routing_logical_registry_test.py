"""Mutation tests for the Torii routing logical-case registry guard."""

from __future__ import annotations

import importlib.util
import shutil
from pathlib import Path


ROOT = Path(__file__).resolve().parents[2]
SCRIPT = ROOT / "scripts" / "check_torii_routing_logical_registry.py"
SPEC = importlib.util.spec_from_file_location("torii_routing_registry", SCRIPT)
assert SPEC is not None and SPEC.loader is not None
GUARD = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(GUARD)


def _fixture(tmp_path: Path) -> Path:
    for relative in (
        *GUARD.SOURCES,
        GUARD.V1,
        GUARD.V2,
        GUARD.ROUTED_READS_WRAPPER,
        *GUARD.ROUTED_READS_PARTS,
    ):
        target = tmp_path / relative
        target.parent.mkdir(parents=True, exist_ok=True)
        shutil.copy2(ROOT / relative, target)
    return tmp_path


def test_repository_registry_passes() -> None:
    assert GUARD.check(ROOT) == []


def test_rejects_source_mutation(tmp_path: Path) -> None:
    root = _fixture(tmp_path)
    path = root / GUARD.MAIN
    path.write_text(path.read_text().replace("routing_case_v2_0001", "routing_case_v2_9999", 1))
    errors = GUARD.check(root)
    assert any("SHA-256 mismatch" in error for error in errors)
    assert any("typed source invocations" in error for error in errors)


def test_rejects_inventory_mutation(tmp_path: Path) -> None:
    root = _fixture(tmp_path)
    path = root / GUARD.V2
    path.write_text(path.read_text().replace("routing_case_v2_0001", "routing_case_v2_9999", 1))
    errors = GUARD.check(root)
    assert any("SHA-256 mismatch" in error for error in errors)
    assert any("stable case IDs" in error for error in errors)


def test_rejects_missing_external_wrapper(tmp_path: Path) -> None:
    root = _fixture(tmp_path)
    row = next(
        row
        for row in __import__("csv").DictReader(
            (root / GUARD.V2).read_text().splitlines(), delimiter="\t"
        )
        if row["classification"] == "external"
    )
    path = root / Path(row["source_path"])
    path.write_text(
        path.read_text().replace(f"fn {row['current_target']}(", "fn removed_wrapper(", 1)
    )
    errors = GUARD.check(root)
    assert any("external wrapper" in error for error in errors)


def test_rejects_duplicate_inventory_consumer(tmp_path: Path) -> None:
    root = _fixture(tmp_path)
    path = root / GUARD.MAIN
    marker = 'include_str!("routing/logical_case_inventory.v2.tsv")'
    path.write_text(path.read_text().replace(marker, f"({marker}, {marker}).0", 1))
    errors = GUARD.check(root)
    assert any("exactly one include_str" in error for error in errors)


def test_rejects_orphaned_routed_read_split(tmp_path: Path) -> None:
    root = _fixture(tmp_path)
    path = root / GUARD.ROUTED_READS_WRAPPER
    path.write_text(
        path.read_text().replace('    include!("lib_routed_reads/part_2.rs");\n', "", 1)
    )
    errors = GUARD.check(root)
    assert any("split files must each have one include! consumer" in error for error in errors)
