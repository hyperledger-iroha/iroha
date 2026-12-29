"""Mutation tests for the CLI SoraFS logical-registry guard."""

from __future__ import annotations

import importlib.util
import shutil
from pathlib import Path


ROOT = Path(__file__).resolve().parents[2]
SCRIPT = ROOT / "scripts/check_cli_sorafs_logical_registry.py"
SPEC = importlib.util.spec_from_file_location("cli_sorafs_registry", SCRIPT)
assert SPEC is not None and SPEC.loader is not None
GUARD = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(GUARD)


def _fixture(tmp_path: Path) -> Path:
    for relative in (GUARD.SOURCE, GUARD.ASSET):
        target = tmp_path / relative
        target.parent.mkdir(parents=True, exist_ok=True)
        shutil.copy2(ROOT / relative, target)
    return tmp_path


def test_live_registry_passes() -> None:
    assert GUARD.check(ROOT) == []


def test_rejects_source_id_mutation(tmp_path: Path) -> None:
    root = _fixture(tmp_path)
    path = root / GUARD.SOURCE
    path.write_text(path.read_text().replace("cli_sorafs_case_0001", "cli_sorafs_case_9999", 1))
    errors = GUARD.check(root)
    assert any("SHA-256 mismatch" in error for error in errors)
    assert any("typed source invocations" in error for error in errors)


def test_rejects_compacted_body_mutation(tmp_path: Path) -> None:
    root = _fixture(tmp_path)
    path = root / GUARD.SOURCE
    path.write_text(
        path.read_text().replace('expected_dir.join("scoreboard.json")', 'expected_dir.join("scoreboard-v2.json")', 1)
    )
    errors = GUARD.check(root)
    assert any("SHA-256 mismatch" in error for error in errors)
    assert any("attrs, bodies, or assertions drifted" in error for error in errors)


def test_rejects_inventory_mutation(tmp_path: Path) -> None:
    root = _fixture(tmp_path)
    path = root / GUARD.ASSET
    path.write_text(path.read_text().replace("cli_sorafs_case_0001", "cli_sorafs_case_9999", 1))
    errors = GUARD.check(root)
    assert any("byte identity" in error for error in errors)
    assert any("stable IDs" in error for error in errors)


def test_rejects_external_wrapper_mutation(tmp_path: Path) -> None:
    root = _fixture(tmp_path)
    path = root / GUARD.SOURCE
    path.write_text(
        path.read_text().replace(
            "fn handshake_update_accepts_pow_overrides()",
            "fn handshake_update_accepts_pow_overrides_changed()",
            1,
        )
    )
    errors = GUARD.check(root)
    assert any("literal external wrappers" in error for error in errors)


def test_rejects_noncase_mutation(tmp_path: Path) -> None:
    root = _fixture(tmp_path)
    path = root / GUARD.SOURCE
    path.write_text(
        path.read_text().replace(
            "#![allow(clippy::size_of_ref)]",
            "#![allow(clippy::large_enum_variant)]",
            1,
        )
    )
    errors = GUARD.check(root)
    assert any("production/non-case bytes drifted" in error for error in errors)


def test_rejects_missing_inventory_consumer(tmp_path: Path) -> None:
    root = _fixture(tmp_path)
    path = root / GUARD.SOURCE
    path.write_text(
        path.read_text().replace(
            'include_str!("sorafs/cli_sorafs_logical_case_inventory.v1.tsv")',
            '"removed inventory binding"',
            1,
        )
    )
    errors = GUARD.check(root)
    assert any("exactly one source consumer" in error for error in errors)


def test_rejects_new_operational_selector(tmp_path: Path) -> None:
    root = _fixture(tmp_path)
    internal = next(
        line.split("\t")[1]
        for line in (root / GUARD.ASSET).read_text().splitlines()
        if "\tregistry\t" in line
    )
    selector = root / "scripts/new_cli_sorafs_selector.sh"
    selector.parent.mkdir(parents=True, exist_ok=True)
    selector.write_text(f"cargo test -p iroha_cli {internal}\n")
    errors = GUARD.check(root)
    assert any("became operational selectors" in error for error in errors)


def test_generated_environment_inventory_is_not_an_operational_selector(
    tmp_path: Path,
) -> None:
    root = _fixture(tmp_path)
    internal = next(
        line.split("\t")[1]
        for line in (root / GUARD.ASSET).read_text().splitlines()
        if "\tregistry\t" in line
    )
    inventory = root / "specs/agents/env_var_inventory.json"
    inventory.parent.mkdir(parents=True, exist_ok=True)
    inventory.write_text(f'{{"context":"{internal}"}}\n')
    assert not any("became operational selectors" in error for error in GUARD.check(root))
