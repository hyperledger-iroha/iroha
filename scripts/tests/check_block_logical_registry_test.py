"""Mutation tests for the ``iroha_core::block`` logical-registry guard."""

from __future__ import annotations

import importlib.util
from pathlib import Path
import shutil

import pytest


ROOT = Path(__file__).resolve().parents[2]
SCRIPT = ROOT / "scripts/check_block_logical_registry.py"
SPEC = importlib.util.spec_from_file_location("block_logical_registry", SCRIPT)
assert SPEC is not None and SPEC.loader is not None
GUARD = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(GUARD)


def _fixture(tmp_path: Path) -> Path:
    for relative in (*GUARD.SOURCES, GUARD.ASSET, Path(GUARD.SELECTOR_FILE)):
        target = tmp_path / relative
        target.parent.mkdir(parents=True, exist_ok=True)
        shutil.copy2(ROOT / relative, target)
    return tmp_path


def _errors(root: Path) -> list[str]:
    errors = GUARD.check(root)
    assert errors, "mutation unexpectedly passed the block logical-registry guard"
    return errors


def test_live_block_registry_passes() -> None:
    assert GUARD.check(ROOT) == []


@pytest.mark.parametrize("relative", tuple(GUARD.SOURCES))
def test_rejects_each_source_byte_mutation(tmp_path: Path, relative: Path) -> None:
    root = _fixture(tmp_path)
    path = root / relative
    payload = path.read_bytes()
    path.write_bytes(payload[:-1] + b" " + payload[-1:])
    errors = _errors(root)
    assert any(f"{relative}: byte count drifted" in error for error in errors)
    assert any(f"{relative}: SHA-256 mismatch" in error for error in errors)


def test_rejects_closure_line_growth(tmp_path: Path) -> None:
    root = _fixture(tmp_path)
    path = root / GUARD.MAIN
    path.write_bytes(path.read_bytes() + b"\n")
    errors = _errors(root)
    assert any("line count drifted" in error for error in errors)


def test_rejects_compact_wrapper_row_mutation(tmp_path: Path) -> None:
    root = _fixture(tmp_path)
    path = root / GUARD.MAIN
    text = path.read_text()
    path.write_text(text.replace("block_test_expr!(value =>", "block_test_expr!(other =>", 1))
    errors = _errors(root)
    assert any("compact-wrapper rows drifted" in error for error in errors)


def test_rejects_removed_recursive_edge(tmp_path: Path) -> None:
    root = _fixture(tmp_path)
    path = root / GUARD.MAIN
    edge = 'include!("block/scheduler_variant_tests.rs")'
    path.write_text(path.read_text().replace(edge, "/* removed recursive edge */", 1))
    errors = _errors(root)
    assert any("recursive closure edges drifted" in error for error in errors)


def test_rejects_added_recursive_edge(tmp_path: Path) -> None:
    root = _fixture(tmp_path)
    path = root / GUARD.MAIN
    path.write_text(path.read_text() + '\ninclude!("block/unexpected_tests.rs");\n')
    errors = _errors(root)
    assert any("recursive closure edges drifted" in error for error in errors)


@pytest.mark.parametrize("copies", (0, 2))
def test_rejects_inventory_consumer_cardinality(tmp_path: Path, copies: int) -> None:
    root = _fixture(tmp_path)
    path = root / GUARD.MAIN
    marker = GUARD.INVENTORY_INCLUDE
    replacement = "removed_inventory_consumer" if copies == 0 else f"({marker}, {marker}).0"
    path.write_text(path.read_text().replace(marker, replacement, 1))
    errors = _errors(root)
    assert any("inventory include consumer must occur exactly once" in error for error in errors)


def test_rejects_inventory_attribute_mutation(tmp_path: Path) -> None:
    root = _fixture(tmp_path)
    path = root / GUARD.ASSET
    path.write_text(path.read_text().replace('["#[test]"]', "[]", 1))
    errors = _errors(root)
    assert any(f"{GUARD.ASSET}: SHA-256 mismatch" in error for error in errors)
    assert any("attribute inventory drifted" in error for error in errors)
    assert any("row aggregates drifted" in error for error in errors)


def test_rejects_inventory_body_parity_mutation(tmp_path: Path) -> None:
    root = _fixture(tmp_path)
    path = root / GUARD.ASSET
    lines = path.read_text().splitlines()
    fields = lines[2].split("\t")
    fields[24] = ("0" if fields[24][0] != "0" else "1") + fields[24][1:]
    lines[2] = "\t".join(fields)
    path.write_text("\n".join(lines) + "\n")
    errors = _errors(root)
    assert any("semantic body parity drifted" in error for error in errors)
    assert any("row aggregates drifted" in error for error in errors)


def test_rejects_test_signature_mutation(tmp_path: Path) -> None:
    root = _fixture(tmp_path)
    path = root / GUARD.MAIN
    name = "configured_block_limit_is_enforced_before_expensive_validation"
    path.write_text(path.read_text().replace(f"fn {name}()", f"pub fn {name}()", 1))
    errors = _errors(root)
    assert any("signature classes drifted" in error for error in errors)
    assert any("signature aggregate drifted" in error for error in errors)


def test_rejects_candidate_test_rename(tmp_path: Path) -> None:
    root = _fixture(tmp_path)
    path = root / GUARD.MAIN
    name = "configured_block_limit_is_enforced_before_expensive_validation"
    path.write_text(path.read_text().replace(f"fn {name}()", f"fn renamed_{name}()", 1))
    errors = _errors(root)
    assert any("candidate test" in error and "expected 1" in error for error in errors)


def test_rejects_external_wrapper_rename(tmp_path: Path) -> None:
    root = _fixture(tmp_path)
    path = root / GUARD.MAIN
    name = sorted(GUARD.EXTERNAL_WRAPPERS)[0]
    path.write_text(path.read_text().replace(f"fn {name}(", f"fn renamed_{name}(", 1))
    errors = _errors(root)
    assert any(f"external wrapper {name!r}" in error for error in errors)


def test_rejects_reconciled_function_postimage_mutation(tmp_path: Path) -> None:
    root = _fixture(tmp_path)
    path = root / GUARD.MAIN
    path.write_text(
        path.read_text().replace(
            "commit should fail with insufficient signatures",
            "mutated postimage expectation",
            1,
        )
    )
    errors = _errors(root)
    assert any(
        "postimage function 'rejected_block_emits_rejection_event' changed" in error
        for error in errors
    )


def test_rejects_added_postimage_case_mutation(tmp_path: Path) -> None:
    root = _fixture(tmp_path)
    path = root / GUARD.POSTIMAGE_SOURCE
    path.write_text(
        path.read_text().replace(
            "the same display label must not authorize another genesis lineage",
            "mutated network-lineage expectation",
            1,
        )
    )
    errors = _errors(root)
    assert any("postimage case" in error and "function body changed" in error for error in errors)


def test_rejects_production_prefix_mutation(tmp_path: Path) -> None:
    root = _fixture(tmp_path)
    path = root / GUARD.MAIN
    path.write_text(path.read_text().replace("if actual == expected {", "if actual != expected {", 1))
    errors = _errors(root)
    assert any("production prefix bytes drifted" in error for error in errors)


def test_rejects_new_operational_selector(tmp_path: Path) -> None:
    root = _fixture(tmp_path)
    name = sorted(GUARD.EXTERNAL_WRAPPERS)[0]
    selector = root / "scripts/new_block_selector.sh"
    selector.write_text(f"cargo test -p iroha_core {name}\n")
    errors = _errors(root)
    assert any("operational selectors drifted" in error for error in errors)


def test_rejects_internal_name_becoming_a_selector(tmp_path: Path) -> None:
    root = _fixture(tmp_path)
    _, rows = GUARD._load_inventory((root / GUARD.ASSET).read_text())
    internal = next(
        row["candidate_full_name"].rsplit("::", 1)[-1]
        for row in rows if row["exposure"] == "internal"
    )
    selector = root / "scripts/new_internal_block_selector.sh"
    selector.write_text(f"cargo test -p iroha_core {internal}\n")
    errors = _errors(root)
    assert any("operational selectors drifted" in error for error in errors)
