"""Mutation tests for the Kotodama source-registry guard."""

from __future__ import annotations

import importlib.util
import shutil
import sys
from pathlib import Path

import pytest

REPO_ROOT = Path(__file__).resolve().parents[2]
GUARD_PATH = REPO_ROOT / "scripts/check_kotodama_source_registries.py"
SPEC = importlib.util.spec_from_file_location("kotodama_source_guard", GUARD_PATH)
assert SPEC and SPEC.loader
GUARD = importlib.util.module_from_spec(SPEC)
sys.modules[SPEC.name] = GUARD
SPEC.loader.exec_module(GUARD)


def copy_fixture(tmp_path: Path) -> Path:
    root = tmp_path / "repo"
    for relative in [
        "crates/kotodama_lang/src/compiler.rs",
        "crates/kotodama_lang/src/ir.rs",
        "crates/kotodama_lang/src/semantic.rs",
    ]:
        target = root / relative
        target.parent.mkdir(parents=True, exist_ok=True)
        shutil.copy2(REPO_ROOT / relative, target)
    for relative in [
        "crates/kotodama_lang/src/compiler/fixtures/v1",
        "crates/kotodama_lang/src/ir/fixtures/v1",
        "crates/kotodama_lang/src/semantic/case_sources",
    ]:
        target = root / relative
        target.parent.mkdir(parents=True, exist_ok=True)
        shutil.copytree(REPO_ROOT / relative, target)
    return root


def test_repository_contract_passes(tmp_path: Path) -> None:
    report = GUARD.check(copy_fixture(tmp_path))
    assert report["compiler_opening_tests"] == 254
    assert report["compiler_current_wrappers"] == 13
    assert report["compiler_registry_cases"] == 292
    assert report["compiler_internal_runners"] == 17
    assert report["semantic_opening_tests"] == 206
    assert report["semantic_current_wrappers"] == 1
    assert report["semantic_registry_cases"] == 234
    assert report["semantic_internal_runners"] == 3
    assert report["semantic_assets"] == 49
    assert report["ir_opening_tests"] == 95
    assert report["ir_registry_cases"] == 11
    assert report["ir_assets"] == 51


def test_semantic_asset_byte_mutation_fails_closed(tmp_path: Path) -> None:
    root = copy_fixture(tmp_path)
    asset = root / "crates/kotodama_lang/src/semantic/case_sources/actor_helpers_reject_non_test_functions_1.ko"
    asset.write_bytes(asset.read_bytes() + b" ")
    with pytest.raises(GUARD.GuardError, match="aggregate changed"):
        GUARD.check(root)


def test_missing_compiler_asset_fails_closed(tmp_path: Path) -> None:
    root = copy_fixture(tmp_path)
    (root / "crates/kotodama_lang/src/compiler/fixtures/v1/c196.ko").unlink()
    with pytest.raises(GUARD.GuardError, match="fixture package changed"):
        GUARD.check(root)


def test_missing_ir_asset_fails_closed(tmp_path: Path) -> None:
    root = copy_fixture(tmp_path)
    (root / "crates/kotodama_lang/src/ir/fixtures/v1/i051.ko").unlink()
    with pytest.raises(GUARD.GuardError, match="IR fixture package changed"):
        GUARD.check(root)


def test_duplicate_semantic_consumer_fails_closed(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> None:
    root = copy_fixture(tmp_path)
    source = root / "crates/kotodama_lang/src/semantic.rs"
    source.write_text(
        source.read_text().rstrip("\n")
        + ' const _DUPLICATE_CASE: &str = include_str!("semantic/case_sources/actor_helpers_reject_non_test_functions_1.ko");\n'
    )
    monkeypatch.setattr(GUARD, "SEMANTIC_CLOSING_SHA256", GUARD.sha256(source.read_bytes()))
    with pytest.raises(GUARD.GuardError, match="exactly one consumer"):
        GUARD.check(root)


def test_compiler_registry_id_mutation_fails_closed(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> None:
    root = copy_fixture(tmp_path)
    source = root / "crates/kotodama_lang/src/compiler.rs"
    text = source.read_text()
    source.write_text(
        text.replace(
            'id: "escrow_builtins_reject_invalid_arguments/open_offer"',
            'id: "escrow_builtins_reject_invalid_arguments/open_offer_changed"',
            1,
        )
    )
    monkeypatch.setattr(GUARD, "COMPILER_CLOSING_SHA256", GUARD.sha256(source.read_bytes()))
    with pytest.raises(GUARD.GuardError, match="case mapping changed"):
        GUARD.check(root)


def test_semantic_registry_owner_mutation_fails_closed(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> None:
    root = copy_fixture(tmp_path)
    source = root / "crates/kotodama_lang/src/semantic.rs"
    text = source.read_text()
    source.write_text(
        text.replace(
            'owner: "retired_numeric_spellings_are_rejected_as_source_unit_identities"',
            'owner: "different_owner"',
            1,
        )
    )
    monkeypatch.setattr(GUARD, "SEMANTIC_CLOSING_SHA256", GUARD.sha256(source.read_bytes()))
    with pytest.raises(GUARD.GuardError, match="case mapping changed"):
        GUARD.check(root)


def test_ir_registry_id_mutation_fails_closed(tmp_path: Path) -> None:
    root = copy_fixture(tmp_path)
    source = root / "crates/kotodama_lang/src/ir.rs"
    text = source.read_text()
    source.write_text(
        text.replace(
            'id: "lower_resolve_account_alias_builtin/alias_lowering"',
            'id: "lower_resolve_account_alias_builtin/changed"',
            1,
        )
    )
    with pytest.raises(GUARD.GuardError, match="case mapping changed"):
        GUARD.check(root)


def test_external_wrapper_attribute_mutation_fails_closed(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> None:
    root = copy_fixture(tmp_path)
    source = root / "crates/kotodama_lang/src/compiler.rs"
    text = source.read_text()
    marker = (
        "    #[test]\n"
        "    fn native_asset_operation_builtins_emit_syscalls_and_exact_access() {"
    )
    assert marker in text
    source.write_text(
        text.replace(
            marker,
            "    #[test] #[ignore]\n"
            "    fn native_asset_operation_builtins_emit_syscalls_and_exact_access() {",
            1,
        )
    )
    monkeypatch.setattr(GUARD, "COMPILER_CLOSING_SHA256", GUARD.sha256(source.read_bytes()))
    with pytest.raises(GUARD.GuardError, match="current wrapper inventory diverges"):
        GUARD.check(root)


def test_internal_case_id_mutation_fails_closed(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    root = copy_fixture(tmp_path)
    source = root / "crates/kotodama_lang/src/compiler.rs"
    source.write_text(
        source.read_text().replace(
            "case emit_addi_zero_uses_addi_copy =>",
            "case emit_addi_zero_uses_addi_copy_changed =>",
            1,
        )
    )
    monkeypatch.setattr(GUARD, "COMPILER_CLOSING_SHA256", GUARD.sha256(source.read_bytes()))
    with pytest.raises(GUARD.GuardError, match="internal case order changed"):
        GUARD.check(root)


def test_internal_runner_mutation_fails_closed(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    root = copy_fixture(tmp_path)
    source = root / "crates/kotodama_lang/src/semantic.rs"
    source.write_text(
        source.read_text().replace(
            "semantic_internal_cases_03", "semantic_internal_cases_changed", 1
        )
    )
    monkeypatch.setattr(GUARD, "SEMANTIC_CLOSING_SHA256", GUARD.sha256(source.read_bytes()))
    with pytest.raises(GUARD.GuardError, match="internal runner inventory changed"):
        GUARD.check(root)
