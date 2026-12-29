"""Mutation tests for the Torii SoraFS API logical-registry guard."""

from __future__ import annotations

import hashlib
import importlib.util
import shutil
from pathlib import Path


ROOT = Path(__file__).resolve().parents[2]
SCRIPT = ROOT / "scripts/check_torii_sorafs_api_logical_registry.py"
SPEC = importlib.util.spec_from_file_location("torii_sorafs_api_registry", SCRIPT)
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


def test_rejects_source_attribute_mutation(tmp_path: Path) -> None:
    root = _fixture(tmp_path)
    path = root / GUARD.MAIN
    path.write_text(
        path.read_text().replace(
            "sorafs_api_logical_case!(#[tokio::test] async sorafs_api_case_0277",
            "sorafs_api_logical_case!(#[tokio::test(flavor = \"current_thread\")] "
            "async sorafs_api_case_0277",
            1,
        )
    )
    errors = GUARD.check(root)
    assert any("SHA-256 mismatch" in error for error in errors)
    assert any("attrs, bodies, or assertions drifted" in error for error in errors)


def test_rejects_source_body_mutation(tmp_path: Path) -> None:
    root = _fixture(tmp_path)
    path = root / GUARD.MAIN
    path.write_text(
        path.read_text().replace(
            'HeaderValue::from_static("operator-auth-test")',
            'HeaderValue::from_static("operator-auth-mutated")',
            1,
        )
    )
    errors = GUARD.check(root)
    assert any("SHA-256 mismatch" in error for error in errors)
    assert any("attrs, bodies, or assertions drifted" in error for error in errors)


def test_rejects_reconciled_postimage_import_mutation(
    tmp_path: Path, monkeypatch,
) -> None:
    root = _fixture(tmp_path)
    relative = next(iter(GUARD.REVIEWED_SOURCE_POSTIMAGES))
    path = root / relative
    path.write_text(
        path.read_text().replace(
            "StreamTokenConcurrencyPermit, StreamTokenQuotaError",
            "StreamTokenConcurrencyPermit, StreamTokenQuotaOther",
            1,
        )
    )
    payload = path.read_bytes()
    monkeypatch.setitem(
        GUARD.SOURCES,
        relative,
        {
            **GUARD.SOURCES[relative],
            "lines": len(payload.splitlines()),
            "sha": hashlib.sha256(payload).hexdigest(),
        },
    )
    errors = GUARD.check(root)
    assert any("reviewed postimage import inventory drifted" in error for error in errors)


def test_rejects_reconciled_postimage_body_mutation(
    tmp_path: Path, monkeypatch,
) -> None:
    root = _fixture(tmp_path)
    relative = next(iter(GUARD.REVIEWED_SOURCE_POSTIMAGES))
    path = root / relative
    path.write_text(path.read_text().replace("fn requested_bytes", "fn requested_bytez", 1))
    payload = path.read_bytes()
    monkeypatch.setitem(
        GUARD.SOURCES,
        relative,
        {
            **GUARD.SOURCES[relative],
            "lines": len(payload.splitlines()),
            "sha": hashlib.sha256(payload).hexdigest(),
        },
    )
    errors = GUARD.check(root)
    assert any("reviewed postimage body drifted" in error for error in errors)


def test_rejects_ordered_assertion_mutation(tmp_path: Path) -> None:
    root = _fixture(tmp_path)
    path = root / GUARD.MAIN
    path.write_text(
        path.read_text().replace(
            'Some("2"), "rejected unauthenticated calls must not consume operator quota"',
            'Some("1"), "rejected unauthenticated calls must not consume operator quota"',
            1,
        )
    )
    errors = GUARD.check(root)
    assert any("SHA-256 mismatch" in error for error in errors)
    assert any("attrs, bodies, or assertions drifted" in error for error in errors)


def test_rejects_source_metadata_mutation(tmp_path: Path) -> None:
    root = _fixture(tmp_path)
    path = root / GUARD.MAIN
    path.write_text(
        path.read_text().replace(
            '"9c53cc680644416877f1626532f94cc4d2ba1060ce871da6d35fa9dc3690a6b0"',
            '"040689df2c67fe6daee7f35323e83bbdae622cd666f7f81b43db36825936f2bed"',
            1,
        )
    )
    errors = GUARD.check(root)
    assert any("SHA-256 mismatch" in error for error in errors)
    assert any("malformed Torii SoraFS API" in error for error in errors)
    assert any("typed source invocations do not match" in error for error in errors)


def test_rejects_stale_0277_assertion_count(tmp_path: Path) -> None:
    root = _fixture(tmp_path)
    path = root / GUARD.ASSET
    lines = path.read_text().splitlines()
    row_index = next(
        index
        for index, line in enumerate(lines)
        if line.startswith("sorafs_api_case_0277\t")
    )
    assert lines[row_index].endswith("\t3")
    lines[row_index] = lines[row_index][:-2] + "\t8"
    path.write_text("\n".join(lines) + "\n")
    errors = GUARD.check(root)
    assert any("row aggregates drifted" in error for error in errors)
    assert any("ordered assertion count drifted" in error for error in errors)
    assert any("typed source invocations do not match" in error for error in errors)


def test_rejects_inventory_row_mutation(tmp_path: Path) -> None:
    root = _fixture(tmp_path)
    path = root / GUARD.ASSET
    path.write_text(
        path.read_text().replace(
            "storage_token_requires_an_authenticated_operator_identity",
            "storage_token_accepts_an_unauthenticated_operator_identity",
            1,
        )
    )
    errors = GUARD.check(root)
    assert any("byte identity" in error for error in errors)
    assert any("row aggregates drifted" in error for error in errors)
    assert any("typed source invocations do not match" in error for error in errors)


def test_rejects_missing_stable_id(tmp_path: Path) -> None:
    root = _fixture(tmp_path)
    path = root / GUARD.ASSET
    lines = path.read_text().splitlines()
    path.write_text(
        "\n".join(line for line in lines if not line.startswith("sorafs_api_case_0278\t"))
        + "\n"
    )
    errors = GUARD.check(root)
    assert any("expected 308 cases" in error for error in errors)
    assert any("stable IDs are not sequential" in error for error in errors)
    assert any("typed source invocations do not match" in error for error in errors)


def test_rejects_missing_inventory_consumer(tmp_path: Path) -> None:
    root = _fixture(tmp_path)
    path = root / GUARD.MAIN
    path.write_text(
        path.read_text().replace(
            'include_str!("api/sorafs_api_logical_case_inventory.v1.tsv")',
            '"removed SoraFS API logical inventory"',
            1,
        )
    )
    errors = GUARD.check(root)
    assert any("SHA-256 mismatch" in error for error in errors)
    assert any("exactly one include_str" in error for error in errors)


def test_rejects_single_mode_aggregate_binding(tmp_path: Path) -> None:
    root = _fixture(tmp_path)
    path = root / GUARD.MAIN
    digest = GUARD.AGGREGATES["inventory"]
    path.write_text(path.read_text().replace(f'"{digest}"', f'"{"0" * 64}"', 1))
    errors = GUARD.check(root)
    assert any("inventory aggregate source binding drifted" in error for error in errors)


def test_rejects_new_operational_selector(tmp_path: Path) -> None:
    root = _fixture(tmp_path)
    opening_name = next(
        line.split("\t")[1]
        for line in (root / GUARD.ASSET).read_text().splitlines()
        if line.startswith("sorafs_api_case_0277\t")
    )
    selector = root / "scripts/new_torii_sorafs_api_selector.sh"
    selector.parent.mkdir(parents=True, exist_ok=True)
    selector.write_text(f"cargo test -p iroha_torii --lib {opening_name}\n")
    errors = GUARD.check(root)
    assert any("became operational selectors" in error for error in errors)


def test_generated_environment_inventory_is_not_an_operational_selector(
    tmp_path: Path,
) -> None:
    root = _fixture(tmp_path)
    opening_name = next(
        line.split("\t")[1]
        for line in (root / GUARD.ASSET).read_text().splitlines()
        if line.startswith("sorafs_api_case_0277\t")
    )
    inventory = root / "specs/agents/env_var_inventory.json"
    inventory.parent.mkdir(parents=True, exist_ok=True)
    inventory.write_text(f'{{"context":"{opening_name}"}}\n')
    assert not any("became operational selectors" in error for error in GUARD.check(root))
