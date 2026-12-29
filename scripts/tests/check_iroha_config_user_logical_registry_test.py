"""Mutation tests for the ``iroha_config`` user logical-registry guard."""

from __future__ import annotations

import importlib.util
import shutil
from pathlib import Path


ROOT = Path(__file__).resolve().parents[2]
SCRIPT = ROOT / "scripts/check_iroha_config_user_logical_registry.py"
SPEC = importlib.util.spec_from_file_location("iroha_config_user_registry", SCRIPT)
assert SPEC is not None and SPEC.loader is not None
GUARD = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(GUARD)


def _fixture(tmp_path: Path) -> Path:
    paths = [*GUARD.SOURCES, GUARD.ASSET, GUARD.FIXTURE_INVENTORY]
    for row in (ROOT / GUARD.FIXTURE_INVENTORY).read_text().splitlines():
        if row and not row.startswith("#") and row.split("\t", 1)[0].isdigit():
            paths.append(GUARD.FIXTURE_BASE / row.split("\t")[1])
    for relative in paths:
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
        path.read_text().replace("config_user_case_0001", "config_user_case_9999", 1)
    )
    errors = GUARD.check(root)
    assert any("SHA-256 mismatch" in error for error in errors)
    assert any("typed source invocations" in error for error in errors)


def test_rejects_inventory_mutation(tmp_path: Path) -> None:
    root = _fixture(tmp_path)
    path = root / GUARD.ASSET
    path.write_text(
        path.read_text().replace("config_user_case_0001", "config_user_case_9999", 1)
    )
    errors = GUARD.check(root)
    assert any("byte identity" in error for error in errors)
    assert any("stable IDs" in error for error in errors)


def test_rejects_missing_inventory_consumer(tmp_path: Path) -> None:
    root = _fixture(tmp_path)
    path = root / GUARD.MAIN
    path.write_text(
        path.read_text().replace(
            'include_str!("user/logical_case_inventory.v1.tsv")', '"removed"', 1
        )
    )
    assert any("exactly one source consumer" in error for error in GUARD.check(root))


def test_rejects_new_operational_selector(tmp_path: Path) -> None:
    root = _fixture(tmp_path)
    internal = next(
        row.split("\t")[3]
        for row in (root / GUARD.ASSET).read_text().splitlines()[1:]
        if row.split("\t")[5].startswith("config_user_case_")
    )
    selector = root / "scripts/new_iroha_config_user_selector.sh"
    selector.parent.mkdir(parents=True, exist_ok=True)
    selector.write_text(f"cargo test -p iroha_config {internal}\n")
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


def test_rejects_config_fixture_mutation(tmp_path: Path) -> None:
    root = _fixture(tmp_path)
    row = next(
        line.split("\t")
        for line in (root / GUARD.FIXTURE_INVENTORY).read_text().splitlines()
        if line and not line.startswith("#") and line.split("\t", 1)[0].isdigit()
    )
    path = root / GUARD.FIXTURE_BASE / row[1]
    path.write_bytes(path.read_bytes() + b"# drift\n")
    assert any("byte identity drifted" in error for error in GUARD.check(root))


def test_rejects_config_fixture_consumer_loss(tmp_path: Path) -> None:
    root = _fixture(tmp_path)
    row = next(
        line.split("\t")
        for line in (root / GUARD.FIXTURE_INVENTORY).read_text().splitlines()
        if line and not line.startswith("#") and line.split("\t", 1)[0].isdigit()
    )
    path = root / GUARD.MAIN
    path.write_text(path.read_text().replace(row[1], "missing.conf", 1))
    assert any("source consumer count drifted" in error for error in GUARD.check(root))
