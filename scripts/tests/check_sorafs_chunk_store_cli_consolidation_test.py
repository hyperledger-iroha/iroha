"""Tests for the SoraFS chunk-store CLI consolidation guard."""

from __future__ import annotations

import importlib.util
import shutil
from pathlib import Path


ROOT = Path(__file__).resolve().parents[2]
SCRIPT = ROOT / "scripts/check_sorafs_chunk_store_cli_consolidation.py"
SPEC = importlib.util.spec_from_file_location("sorafs_chunk_store_cli_guard", SCRIPT)
assert SPEC is not None and SPEC.loader is not None
GUARD = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(GUARD)


def _copy_inputs(tmp_path: Path) -> Path:
    catalog = ROOT / GUARD.CATALOG
    (tmp_path / GUARD.CATALOG.parent).mkdir(parents=True)
    shutil.copy2(catalog, tmp_path / GUARD.CATALOG)
    import json

    data = json.loads(catalog.read_text(encoding="utf-8"))
    paths = {record["path"] for record in data["closing_sources"]}
    for relative in paths:
        target = tmp_path / relative
        target.parent.mkdir(parents=True, exist_ok=True)
        shutil.copy2(ROOT / relative, target)
    return tmp_path


def test_repository_inventory_passes() -> None:
    catalog = GUARD.check(ROOT)
    assert catalog["opening_rust_lines"] == 12910
    assert catalog["closing_rust_lines"] == 12287
    assert catalog["net_rust_line_reduction"] == 623
    assert catalog["test_count"] == 44


def test_rejects_shared_module_mutation(tmp_path: Path) -> None:
    root = _copy_inputs(tmp_path)
    module = root / "crates/sorafs_car/src/chunk_store_cli.rs"
    module.write_text(module.read_text(encoding="utf-8") + "\n", encoding="utf-8")
    try:
        GUARD.check(root)
    except ValueError as error:
        assert "source byte length drifted" in str(error)
    else:  # pragma: no cover - defensive
        raise AssertionError("shared module mutation passed")


def test_rejects_lost_test_wrapper(tmp_path: Path) -> None:
    root = _copy_inputs(tmp_path)
    module = root / "crates/sorafs_car/src/chunk_store_cli.rs"
    source = module.read_text(encoding="utf-8")
    source = source.replace("#[test]\n        fn write_text_creates_parent", "fn write_text_creates_parent", 1)
    module.write_text(source, encoding="utf-8")
    try:
        GUARD.check(root)
    except ValueError as error:
        assert "source" in str(error) or "test" in str(error)
    else:  # pragma: no cover - defensive
        raise AssertionError("lost test wrapper passed")


def test_rejects_noncanonical_binary_wrapper(tmp_path: Path) -> None:
    root = _copy_inputs(tmp_path)
    binary = root / "crates/sorafs_car/src/bin/sorafs_chunk_store.rs"
    binary.write_text(binary.read_text(encoding="utf-8") + "// duplicate logic\n", encoding="utf-8")
    try:
        GUARD.check(root)
    except ValueError as error:
        assert "source" in str(error) or "wrapper" in str(error)
    else:  # pragma: no cover - defensive
        raise AssertionError("expanded binary wrapper passed")


def test_rejects_missing_library_declaration(tmp_path: Path) -> None:
    root = _copy_inputs(tmp_path)
    library = root / "crates/sorafs_car/src/lib.rs"
    library.write_text(
        library.read_text(encoding="utf-8").replace("pub mod chunk_store_cli;", ""),
        encoding="utf-8",
    )
    try:
        GUARD.check(root)
    except ValueError as error:
        assert "source" in str(error) or "declaration" in str(error)
    else:  # pragma: no cover - defensive
        raise AssertionError("missing library declaration passed")
