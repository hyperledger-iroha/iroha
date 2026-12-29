"""Mutation tests for the Kura logical-registry guard."""

from __future__ import annotations

import csv
import importlib.util
import shutil
from pathlib import Path


ROOT = Path(__file__).resolve().parents[2]
SCRIPT = ROOT / "scripts/check_kura_logical_registry.py"
SPEC = importlib.util.spec_from_file_location("kura_logical_registry", SCRIPT)
assert SPEC is not None and SPEC.loader is not None
GUARD = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(GUARD)


def _fixture(tmp_path: Path) -> Path:
    for relative in (*GUARD.source_paths(ROOT), GUARD.ASSET):
        target = tmp_path / relative
        target.parent.mkdir(parents=True, exist_ok=True)
        shutil.copy2(ROOT / relative, target)
    return tmp_path


def _rows(root: Path) -> list[dict[str, str]]:
    table = [
        line
        for line in (root / GUARD.ASSET).read_text().splitlines()
        if not line.startswith("#")
    ]
    return list(csv.DictReader(table, delimiter="\t"))


def _typed_source(root: Path) -> Path:
    for relative in GUARD.source_paths(root):
        if "kura_case_" in (root / relative).read_text():
            return root / relative
    raise AssertionError("fixture has no internal Kura case")


def test_live_registry_passes() -> None:
    assert GUARD.check(ROOT) == []


def test_rejects_typed_source_identifier_mutation(tmp_path: Path) -> None:
    root = _fixture(tmp_path)
    path = _typed_source(root)
    path.write_text(path.read_text().replace("kura_case_", "kura_case_9", 1))
    errors = GUARD.check(root)
    assert any("closing Kura source manifest" in error for error in errors)
    assert any("typed source invocations" in error for error in errors)


def test_rejects_inventory_stable_id_mutation(tmp_path: Path) -> None:
    root = _fixture(tmp_path)
    row = next(row for row in _rows(root) if row["disposition"] == "registry")
    path = root / GUARD.ASSET
    path.write_text(path.read_text().replace(row["target_id"], "kura_case_9999", 1))
    errors = GUARD.check(root)
    assert any("SHA-256 mismatch" in error for error in errors)
    assert any("stable target assignment" in error for error in errors)


def test_rejects_typed_body_replay_mutation(tmp_path: Path) -> None:
    root = _fixture(tmp_path)
    path = _typed_source(root)
    path.write_text(path.read_text().replace("=> {", "=> { let _guard_mutant = ();", 1))
    errors = GUARD.check(root)
    assert any("typed attrs/signature/body/assertion replay" in error for error in errors)


def test_rejects_result_macro_shape_mutation(tmp_path: Path) -> None:
    root = _fixture(tmp_path)
    path = root / GUARD.MAIN
    path.write_text(
        path.read_text().replace(
            "fn $id() -> eyre::Result<()> {",
            "fn $id() -> eyre::Result<()> where Self: Sized {",
            1,
        )
    )
    errors = GUARD.check(root)
    assert any("mode/result/batch macro expansion shape" in error for error in errors)


def test_rejects_new_whole_repository_selector(tmp_path: Path) -> None:
    root = _fixture(tmp_path)
    internal = next(row["opening_name"] for row in _rows(root) if row["disposition"] == "registry")
    selector = root / "scripts/new_kura_selector.sh"
    selector.parent.mkdir(parents=True, exist_ok=True)
    selector.write_text(f"cargo test -p iroha_core {internal}\n")
    errors = GUARD.check(root)
    assert any("whole-repository selectors" in error for error in errors)


def test_rejects_uninventoried_kura_rust_source(tmp_path: Path) -> None:
    root = _fixture(tmp_path)
    path = root / GUARD.KURA_DIR / "uninventoried.rs"
    path.write_text("// ungoverned Kura source\n")
    errors = GUARD.check(root)
    assert any("Rust source closure inventory" in error for error in errors)


def test_rejects_literal_source_wrapper_mutation(tmp_path: Path) -> None:
    root = _fixture(tmp_path)
    wrapper = next(row for row in _rows(root) if row["disposition"] == "source_wrapper")
    relative = next(path for path in GUARD.source_paths(root) if path.name == wrapper["source_path"])
    path = root / relative
    path.write_text(
        path.read_text().replace(
            f"fn {wrapper['opening_name']}(", f"fn removed_{wrapper['opening_name']}(", 1
        )
    )
    errors = GUARD.check(root)
    assert any("literal source wrappers" in error for error in errors)


def test_rejects_reconciled_wrapper_postimage_mutation(tmp_path: Path) -> None:
    root = _fixture(tmp_path)
    path = root / GUARD.MAIN
    path.write_text(
        path.read_text().replace("opened WAL root", "mutated WAL-root expectation", 1)
    )
    errors = GUARD.check(root)
    assert any("accepted/postimage evidence" in error for error in errors)


def test_rejects_added_postimage_case_mutation(tmp_path: Path) -> None:
    root = _fixture(tmp_path)
    name, evidence = next(iter(GUARD.POSTIMAGE_ADDITIONS.items()))
    path = root / evidence["source"]
    path.write_text(path.read_text().replace(f"fn {name}(", f"fn removed_{name}(", 1))
    errors = GUARD.check(root)
    assert any("accepted/postimage evidence" in error for error in errors)
    assert any("source-wrapper identities" in error for error in errors)


def test_rejects_missing_inventory_consumer(tmp_path: Path) -> None:
    root = _fixture(tmp_path)
    path = root / GUARD.MAIN
    path.write_text(
        path.read_text().replace(
            'include_str!("kura/kura_logical_case_inventory.v1.tsv")', '"removed"', 1
        )
    )
    errors = GUARD.check(root)
    assert any("three mode consumers" in error for error in errors)
