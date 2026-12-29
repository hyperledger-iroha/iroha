"""Mutation tests for the IVM test-consolidation guard."""

from __future__ import annotations

import importlib.util
import shutil
import sys
from pathlib import Path

import pytest

REPO_ROOT = Path(__file__).resolve().parents[2]
GUARD_PATH = REPO_ROOT / "scripts/check_ivm_test_consolidations.py"
SPEC = importlib.util.spec_from_file_location("ivm_test_consolidation_guard", GUARD_PATH)
assert SPEC and SPEC.loader
GUARD = importlib.util.module_from_spec(SPEC)
sys.modules[SPEC.name] = GUARD
SPEC.loader.exec_module(GUARD)


def copy_fixture(tmp_path: Path) -> Path:
    root = tmp_path / "repo"
    for relative in [
        "crates/ivm/tests/axt_host_flow.rs",
        "crates/ivm/tests/sm_syscalls.rs",
        "crates/ivm/tests/kotodama_lists.rs",
        "crates/ivm/tests/kotodama_v1_runtime_acceptance.rs",
        "crates/ivm/tests/kotodama_state_scalar.rs",
        "crates/ivm/tests/kotodama_state_aggregate_literal_runtime.rs",
        "crates/ivm/tests/fixtures/axt_host_flow_inventory.v1.tsv",
        "crates/ivm/tests/fixtures/axt_host_flow_inventory.v1.md",
        "crates/ivm/tests/fixtures/sm_syscalls_inventory.v1.tsv",
        "crates/ivm/tests/fixtures/sm_syscalls_inventory.v1.md",
        "crates/ivm/tests/fixtures/kotodama_lists_inventory.v1.tsv",
        "crates/ivm/tests/fixtures/kotodama_lists_assets.v1.tsv",
        "crates/ivm/tests/fixtures/kotodama_lists_inventory.v1.md",
        "crates/ivm/tests/fixtures/kotodama_v1_runtime/inventory.v1.tsv",
        "crates/ivm/tests/fixtures/kotodama_v1_runtime/README.md",
        "crates/ivm/tests/fixtures/kotodama_state_assets/inventory.v1.tsv",
        "crates/ivm/tests/fixtures/kotodama_state_assets/README.md",
    ]:
        target = root / relative
        target.parent.mkdir(parents=True, exist_ok=True)
        shutil.copy2(REPO_ROOT / relative, target)
    shutil.copytree(
        REPO_ROOT / "crates/ivm/tests/fixtures/kotodama_lists",
        root / "crates/ivm/tests/fixtures/kotodama_lists",
    )
    shutil.copytree(
        REPO_ROOT / "crates/ivm/tests/fixtures/kotodama_v1_runtime",
        root / "crates/ivm/tests/fixtures/kotodama_v1_runtime",
        dirs_exist_ok=True,
    )
    shutil.copytree(
        REPO_ROOT / "crates/ivm/tests/fixtures/kotodama_state_assets",
        root / "crates/ivm/tests/fixtures/kotodama_state_assets",
        dirs_exist_ok=True,
    )
    return root


def test_repository_contract_passes(tmp_path: Path) -> None:
    assert GUARD.check(copy_fixture(tmp_path)) == {
        "axt_opening_lines": 2_634,
        "axt_closing_lines": 1_781,
        "axt_tests": 38,
        "sm_opening_lines": 1_455,
        "sm_closing_lines": 1_043,
        "sm_tests": 33,
        "lists_opening_lines": 849,
        "lists_closing_lines": 749,
        "lists_tests": 16,
        "lists_asset_bytes": 4_302,
        "runtime_opening_lines": 713,
        "runtime_closing_lines": 399,
        "runtime_tests": 14,
        "runtime_asset_bytes": 9_055,
        "state_asset_opening_lines": 297,
        "state_asset_closing_lines": 119,
        "state_asset_tests": 5,
        "state_asset_bytes": 6_559,
    }


def test_source_mutation_fails_closed(tmp_path: Path) -> None:
    root = copy_fixture(tmp_path)
    source = root / "crates/ivm/tests/axt_host_flow.rs"
    source.write_text(source.read_text().replace("orders/{suffix}", "orders/v2/{suffix}", 1))
    with pytest.raises(GUARD.GuardError, match="AXT host-flow closing source changed"):
        GUARD.check(root)


def test_inventory_mutation_fails_closed(tmp_path: Path) -> None:
    root = copy_fixture(tmp_path)
    inventory = root / "crates/ivm/tests/fixtures/axt_host_flow_inventory.v1.tsv"
    inventory.write_bytes(inventory.read_bytes() + b"\n")
    with pytest.raises(GUARD.GuardError, match="AXT host-flow inventory changed"):
        GUARD.check(root)


def test_sm_source_mutation_fails_closed(tmp_path: Path) -> None:
    root = copy_fixture(tmp_path)
    source = root / "crates/ivm/tests/sm_syscalls.rs"
    source.write_text(source.read_text().replace('b"ivm-sm2"', 'b"ivm-sm2-v2"', 1))
    with pytest.raises(GUARD.GuardError, match="SM syscalls closing source changed"):
        GUARD.check(root)


def test_list_asset_mutation_fails_closed(tmp_path: Path) -> None:
    root = copy_fixture(tmp_path)
    asset = root / "crates/ivm/tests/fixtures/kotodama_lists/get_gas_program.ko"
    asset.write_bytes(asset.read_bytes().replace(b"values", b"vxlues", 1))
    with pytest.raises(GUARD.GuardError, match="get_gas_program.ko preimage changed"):
        GUARD.check(root)


def test_list_asset_consumer_mutation_fails_closed(tmp_path: Path) -> None:
    root = copy_fixture(tmp_path)
    source = root / "crates/ivm/tests/kotodama_lists.rs"
    source.write_text(
        source.read_text().replace("fixtures/kotodama_lists/get_gas_program.ko", "fixtures/kotodama_lists/get_gas_control.ko", 1)
    )
    with pytest.raises(GUARD.GuardError, match="Kotodama Lists closing source changed"):
        GUARD.check(root)


def test_runtime_asset_mutation_fails_closed(tmp_path: Path) -> None:
    root = copy_fixture(tmp_path)
    asset = root / "crates/ivm/tests/fixtures/kotodama_v1_runtime/result_if_let_acceptance_e4865353.ko"
    asset.write_bytes(asset.read_bytes().replace(b"ResultIfLetRuntime", b"ResultIfLetRuntimf", 1))
    with pytest.raises(GUARD.GuardError, match="result_if_let_acceptance_e4865353.ko preimage changed"):
        GUARD.check(root)


def test_runtime_inventory_mutation_fails_closed(tmp_path: Path) -> None:
    root = copy_fixture(tmp_path)
    inventory = root / "crates/ivm/tests/fixtures/kotodama_v1_runtime/inventory.v1.tsv"
    inventory.write_bytes(inventory.read_bytes() + b"\n")
    with pytest.raises(GUARD.GuardError, match="V1 runtime inventory changed"):
        GUARD.check(root)


def test_state_asset_preimage_mutation_fails_closed(tmp_path: Path) -> None:
    root = copy_fixture(tmp_path)
    asset = root / "crates/ivm/tests/fixtures/kotodama_state_assets/kotodama_state_scalar_0_378b20a6.ko"
    asset.write_bytes(asset.read_bytes().replace(b"ScalarState", b"ScalarStatt", 1))
    with pytest.raises(GUARD.GuardError, match="kotodama_state_scalar_0_378b20a6.ko preimage changed"):
        GUARD.check(root)
