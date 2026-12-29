"""Mutation tests for the SoraFS orchestrator CLI logical-registry guard."""

from __future__ import annotations

import importlib.util
import shutil
from pathlib import Path


ROOT = Path(__file__).resolve().parents[2]
SCRIPT = ROOT / "scripts/check_sorafs_orchestrator_cli_logical_registry.py"
SPEC = importlib.util.spec_from_file_location("sorafs_orchestrator_cli_registry", SCRIPT)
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


def test_rejects_source_id_mutation(tmp_path: Path) -> None:
    root = _fixture(tmp_path)
    path = root / GUARD.MAIN
    path.write_text(
        path.read_text().replace(
            "sorafs_orchestrator_cli_case_0001",
            "sorafs_orchestrator_cli_case_9999",
            1,
        )
    )
    errors = GUARD.check(root)
    assert any("SHA-256 mismatch" in error for error in errors)
    assert any("typed source invocations" in error for error in errors)


def test_rejects_companion_body_mutation(tmp_path: Path) -> None:
    root = _fixture(tmp_path)
    relative = next(
        path for path in GUARD.SOURCES if path.name == "appeal_verdict_parser_tests.rs"
    )
    path = root / relative
    path.write_text(path.read_text().replace('"pending"', '"pending-v2"', 1))
    errors = GUARD.check(root)
    assert any("SHA-256 mismatch" in error for error in errors)
    assert any("attrs, bodies, or assertions drifted" in error for error in errors)


def test_rejects_inventory_mutation(tmp_path: Path) -> None:
    root = _fixture(tmp_path)
    path = root / GUARD.ASSET
    path.write_text(
        path.read_text().replace(
            "sorafs_orchestrator_cli_case_0001",
            "sorafs_orchestrator_cli_case_9999",
            1,
        )
    )
    errors = GUARD.check(root)
    assert any("byte identity" in error for error in errors)
    assert any("stable IDs" in error for error in errors)


def test_rejects_external_wrapper_mutation(tmp_path: Path) -> None:
    root = _fixture(tmp_path)
    relative = next(
        path for path in GUARD.SOURCES if path.name == "canonical_argument_tests.rs"
    )
    path = root / relative
    path.write_text(
        path.read_text().replace(
            "fn authority_payload_literal_preserves_explicit_i105_discriminant()",
            "fn authority_payload_literal_preserves_explicit_i105_discriminant_changed()",
            1,
        )
    )
    assert any(
        "literal external wrappers" in error for error in GUARD.check(root)
    )


def test_rejects_noncase_mutation(tmp_path: Path) -> None:
    root = _fixture(tmp_path)
    path = root / GUARD.MAIN
    path.write_text(
        path.read_text().replace(
            "#![allow(unexpected_cfgs)]",
            "#![allow(unused_imports)]",
            1,
        )
    )
    errors = GUARD.check(root)
    assert any("production/non-case bytes drifted" in error for error in errors)


def test_rejects_missing_inventory_consumer(tmp_path: Path) -> None:
    root = _fixture(tmp_path)
    path = root / GUARD.MAIN
    path.write_text(
        path.read_text().replace(
            'include_str!("sorafs_cli/sorafs_orchestrator_cli_logical_case_inventory.v1.tsv")',
            '"removed logical inventory"',
            1,
        )
    )
    assert any("exactly one source consumer" in error for error in GUARD.check(root))


def test_rejects_missing_companion_binding(tmp_path: Path) -> None:
    root = _fixture(tmp_path)
    path = root / GUARD.MAIN
    path.write_text(
        path.read_text().replace(
            'include!("sorafs_cli/appeal_verdict_parser_tests.rs");',
            "// removed appeal verdict companion",
            1,
        )
    )
    assert any("companion binding drifted" in error for error in GUARD.check(root))


def test_rejects_new_operational_selector(tmp_path: Path) -> None:
    root = _fixture(tmp_path)
    internal = next(
        line.split("\t")[1]
        for line in (root / GUARD.ASSET).read_text().splitlines()
        if "\tregistry\t" in line
    )
    selector = root / "scripts/new_sorafs_orchestrator_cli_selector.sh"
    selector.parent.mkdir(parents=True, exist_ok=True)
    selector.write_text(
        f"cargo test -p sorafs_orchestrator --bin sorafs_cli {internal}\n"
    )
    errors = GUARD.check(root)
    assert any("became operational selectors" in error for error in errors)
