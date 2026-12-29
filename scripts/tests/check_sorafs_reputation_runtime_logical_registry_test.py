"""Mutation tests for the SoraFS reputation-runtime logical-registry guard."""

from __future__ import annotations

import importlib.util
from pathlib import Path
import shutil

import pytest


ROOT = Path(__file__).resolve().parents[2]
SCRIPT = ROOT / "scripts/check_sorafs_reputation_runtime_logical_registry.py"
SPEC = importlib.util.spec_from_file_location("sorafs_reputation_runtime_registry", SCRIPT)
assert SPEC is not None and SPEC.loader is not None
GUARD = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(GUARD)


def _fixture(tmp_path: Path) -> Path:
    for relative in (*GUARD.SOURCES, GUARD.ASSET, *GUARD.SELECTOR_INPUTS):
        target = tmp_path / relative
        target.parent.mkdir(parents=True, exist_ok=True)
        shutil.copy2(ROOT / relative, target)
    return tmp_path


def _errors(root: Path) -> list[str]:
    errors = GUARD.check(root)
    assert errors, "mutation unexpectedly passed the reputation-runtime registry guard"
    return errors


def _replace_once(path: Path, before: str, after: str) -> None:
    source = path.read_text()
    assert source.count(before) >= 1, before
    path.write_text(source.replace(before, after, 1))


def test_live_registry_passes() -> None:
    assert GUARD.check(ROOT) == []


@pytest.mark.parametrize("relative", tuple(GUARD.SOURCES))
def test_rejects_each_source_byte_mutation(tmp_path: Path, relative: Path) -> None:
    root = _fixture(tmp_path)
    path = root / relative
    payload = path.read_bytes()
    replacement = b"!" if payload[:1] != b"!" else b"?"
    path.write_bytes(replacement + payload[1:])
    errors = _errors(root)
    assert any(f"{relative}: SHA-256 mismatch" in error for error in errors)


def test_rejects_main_line_growth(tmp_path: Path) -> None:
    root = _fixture(tmp_path)
    path = root / GUARD.MAIN
    path.write_bytes(path.read_bytes() + b"\n")
    errors = _errors(root)
    assert any(f"{GUARD.MAIN}: line count drifted" in error for error in errors)


def test_rejects_stable_id_inventory_mutation(tmp_path: Path) -> None:
    root = _fixture(tmp_path)
    path = root / GUARD.ASSET
    _replace_once(path, "reputation_runtime_case_0001", "reputation_runtime_case_9999")
    errors = _errors(root)
    assert any("stable internal IDs drifted" in error for error in errors)
    assert any("aggregate hashes drifted" in error for error in errors)


def test_rejects_attribute_inventory_mutation(tmp_path: Path) -> None:
    root = _fixture(tmp_path)
    path = root / GUARD.ASSET
    _replace_once(path, '[""#[test]""]', '[""#[ignore]""]')
    errors = _errors(root)
    assert any("exact test attributes drifted" in error for error in errors)


def test_rejects_signature_inventory_mutation(tmp_path: Path) -> None:
    root = _fixture(tmp_path)
    path = root / GUARD.ASSET
    _replace_once(path, "fn strict_construction_rejects_query_handle_substitution()", "fn forged_signature()")
    errors = _errors(root)
    assert any("exact signature evidence drifted" in error for error in errors)


def test_rejects_body_digest_inventory_mutation(tmp_path: Path) -> None:
    root = _fixture(tmp_path)
    path = root / GUARD.ASSET
    _, rows = GUARD._asset(path.read_text())
    digest = rows[0]["body_token_sha256"]
    _replace_once(path, digest, ("0" if digest[0] != "0" else "1") + digest[1:])
    errors = _errors(root)
    assert any("semantic body inventory evidence drifted" in error for error in errors)
    assert any("typed internal source bodies" in error for error in errors)


def test_rejects_assertion_digest_inventory_mutation(tmp_path: Path) -> None:
    root = _fixture(tmp_path)
    path = root / GUARD.ASSET
    _, rows = GUARD._asset(path.read_text())
    digest = rows[0]["assertion_sha256"]
    _replace_once(path, digest, ("0" if digest[0] != "0" else "1") + digest[1:])
    errors = _errors(root)
    assert any("aggregate hashes drifted" in error for error in errors)
    assert any("typed internal source bodies" in error for error in errors)


def test_rejects_typed_source_id_mutation(tmp_path: Path) -> None:
    root = _fixture(tmp_path)
    path = root / GUARD.MAIN
    _replace_once(path, "reputation_runtime_case_0001", "reputation_runtime_case_9999")
    errors = _errors(root)
    assert any("typed internal source bodies" in error for error in errors)


def test_rejects_typed_source_body_mutation(tmp_path: Path) -> None:
    root = _fixture(tmp_path)
    path = root / GUARD.MAIN
    _replace_once(path, "drift_after_anchor : false", "drift_after_anchor : true")
    errors = _errors(root)
    assert any("typed internal source bodies" in error for error in errors)


def test_rejects_external_literal_wrapper_mutation(tmp_path: Path) -> None:
    root = _fixture(tmp_path)
    path = root / GUARD.PUBLICATION
    _replace_once(
        path,
        "fn publication_construction_rejects_same_key_different_peer_qualification()",
        "fn replaced_external_wrapper()",
    )
    errors = _errors(root)
    assert any("is not an exact literal function" in error for error in errors)


def test_rejects_inventory_consumer_mutation(tmp_path: Path) -> None:
    root = _fixture(tmp_path)
    path = root / GUARD.MAIN
    _replace_once(path, GUARD.INVENTORY_INCLUDE, 'include_str!("runtime/forged.tsv")')
    errors = _errors(root)
    assert any("exactly one source consumer" in error for error in errors)


def test_rejects_source_binding_digest_mutation(tmp_path: Path) -> None:
    root = _fixture(tmp_path)
    path = root / GUARD.MAIN
    digest = GUARD.AGGREGATES["inventory"]
    _replace_once(path, digest, ("0" if digest[0] != "0" else "1") + digest[1:])
    errors = _errors(root)
    assert any("source binding for digest" in error for error in errors)


def test_rejects_added_recursive_include(tmp_path: Path) -> None:
    root = _fixture(tmp_path)
    path = root / GUARD.MAIN
    path.write_text(path.read_text() + '\ninclude!("unexpected_runtime_tests.rs");\n')
    errors = _errors(root)
    assert any("direct Rust include closure drifted" in error for error in errors)


def test_rejects_added_recursive_module(tmp_path: Path) -> None:
    root = _fixture(tmp_path)
    path = root / GUARD.MAIN
    path.write_text(path.read_text() + "\nmod unexpected_runtime_tests;\n")
    errors = _errors(root)
    assert any("direct Rust module closure drifted" in error for error in errors)


def test_rejects_internal_name_becoming_selector(tmp_path: Path) -> None:
    root = _fixture(tmp_path)
    _, rows = GUARD._asset((root / GUARD.ASSET).read_text())
    name = next(row["opening_name"] for row in rows if row["disposition"] == "registry")
    selector = root / "scripts/new_reputation_runtime_selector.sh"
    selector.parent.mkdir(parents=True, exist_ok=True)
    selector.write_text(f"cargo test -p sorafs_node {name}\n")
    errors = _errors(root)
    assert any("operational/source selectors drifted" in error for error in errors)


def test_rejects_duplicate_external_selector(tmp_path: Path) -> None:
    root = _fixture(tmp_path)
    name = next(iter(GUARD.EXTERNAL_WRAPPERS))
    selector = root / "scripts/duplicate_reputation_runtime_selector.sh"
    selector.parent.mkdir(parents=True, exist_ok=True)
    selector.write_text(f"cargo test -p sorafs_node {name}\n")
    errors = _errors(root)
    assert any("operational/source selectors drifted" in error for error in errors)


def test_rejects_missing_external_selector(tmp_path: Path) -> None:
    root = _fixture(tmp_path)
    name = next(iter(GUARD.EXTERNAL_WRAPPERS))
    path = root / next(iter(GUARD.SELECTOR_INPUTS))
    _replace_once(path, name, "removed_external_selector")
    errors = _errors(root)
    assert any("operational/source selectors drifted" in error for error in errors)


def test_rejects_exact_accounting_mutation(monkeypatch: pytest.MonkeyPatch) -> None:
    monkeypatch.setattr(GUARD, "GROSS_DELETED_LINES", GUARD.GROSS_DELETED_LINES + 1)
    errors = _errors(ROOT)
    assert any("line accounting drifted" in error for error in errors)


def test_rejects_residual_evidence_mutation(monkeypatch: pytest.MonkeyPatch) -> None:
    monkeypatch.setattr(GUARD, "RESIDUAL_TOKEN_SHA256", "0" * 64)
    errors = _errors(ROOT)
    assert any("production/non-case residual token digest drifted" in error for error in errors)
