"""Mutation tests for the Kotodama diagnostic-fixture guard."""

from __future__ import annotations

import importlib.util
import shutil
import sys
from pathlib import Path

import pytest

REPO_ROOT = Path(__file__).resolve().parents[2]
GUARD_PATH = REPO_ROOT / "scripts/check_kotodama_diagnostic_assets.py"
SPEC = importlib.util.spec_from_file_location("kotodama_diagnostic_asset_guard", GUARD_PATH)
assert SPEC and SPEC.loader
GUARD = importlib.util.module_from_spec(SPEC)
sys.modules[SPEC.name] = GUARD
SPEC.loader.exec_module(GUARD)
OPENINGS = {
    pin.path: GUARD.git_preimage(REPO_ROOT, pin.path) for pin in GUARD.SOURCE_PINS
} | {
    path: GUARD.git_preimage(REPO_ROOT, path) for path in GUARD.OPENING_OWNER_PINS
}


def copy_fixture(tmp_path: Path) -> Path:
    root = tmp_path / "repo"
    for pin in GUARD.SOURCE_PINS:
        target = root / pin.path
        target.parent.mkdir(parents=True, exist_ok=True)
        shutil.copy2(REPO_ROOT / pin.path, target)
    shutil.copytree(REPO_ROOT / GUARD.FIXTURE_ROOT, root / GUARD.FIXTURE_ROOT)
    return root


def test_repository_contract_passes(tmp_path: Path) -> None:
    assert GUARD.check(copy_fixture(tmp_path), opening_sources=OPENINGS) == {
        "compile_fail_cases": 59,
        "semantic_cases": 222,
        "secret_cases": 13,
        "asset_bytes": 101_416,
    }


def test_asset_mutation_fails_closed(tmp_path: Path) -> None:
    root = copy_fixture(tmp_path)
    asset = root / GUARD.FIXTURE_ROOT / "secret_security_diagnostics_v1.json"
    asset.write_bytes(asset.read_bytes().replace(b"secret-log", b"secret-lag", 1))
    with pytest.raises(GUARD.GuardError, match="SHA-256 changed"):
        GUARD.check(root, opening_sources=OPENINGS)


def test_missing_asset_fails_closed(tmp_path: Path) -> None:
    root = copy_fixture(tmp_path)
    (root / GUARD.FIXTURE_ROOT / "compile_fail_goldens_v1.json").unlink()
    with pytest.raises(FileNotFoundError):
        GUARD.check(root, opening_sources=OPENINGS)


def test_opening_preimage_mutation_fails_closed(tmp_path: Path) -> None:
    openings = dict(OPENINGS)
    openings[GUARD.SECRET_SOURCE] += b"\n"
    with pytest.raises(GUARD.GuardError, match="opening line count changed"):
        GUARD.check(copy_fixture(tmp_path), opening_sources=openings)
