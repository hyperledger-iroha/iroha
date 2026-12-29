"""Tests for the IVM Kotodama integration registry and asset guard."""

from __future__ import annotations

import importlib.util
import json
import shutil
from pathlib import Path


ROOT = Path(__file__).resolve().parents[2]
SCRIPT = ROOT / "scripts/check_ivm_kotodama_integration_assets.py"
SPEC = importlib.util.spec_from_file_location("ivm_kotodama_integration_assets", SCRIPT)
assert SPEC is not None and SPEC.loader is not None
GUARD = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(GUARD)
OPENING_SOURCE = GUARD._git_preimage(ROOT)


def _copy_inputs(tmp_path: Path) -> Path:
    (tmp_path / GUARD.SOURCE.parent).mkdir(parents=True)
    shutil.copy2(ROOT / GUARD.SOURCE, tmp_path / GUARD.SOURCE)
    shutil.copytree(ROOT / GUARD.ASSET_ROOT, tmp_path / GUARD.ASSET_ROOT)
    return tmp_path


def _catalog(root: Path) -> tuple[Path, dict[str, object]]:
    path = root / GUARD.CATALOG
    return path, json.loads(path.read_text(encoding="utf-8"))


def _write_catalog(path: Path, catalog: dict[str, object]) -> None:
    path.write_text(json.dumps(catalog), encoding="utf-8")


def test_repository_assets_pass() -> None:
    catalog = GUARD.check(ROOT, opening_source=OPENING_SOURCE)
    assert catalog["opening_test_count"] == 142
    assert catalog["closing_test_count"] == 74
    assert catalog["registry_case_count"] == 88
    assert catalog["asset_count"] == 72
    assert catalog["opening_rust_lines"] == 2_939
    assert catalog["closing_rust_lines"] == 1_922


def test_rejects_opening_preimage_mutation() -> None:
    try:
        GUARD.check(ROOT, opening_source=OPENING_SOURCE + b"\n")
    except ValueError as error:
        assert "opening source preimage SHA-256 drifted" in str(error)
    else:  # pragma: no cover - defensive
        raise AssertionError("opening source mutation passed")


def test_rejects_asset_byte_mutation(tmp_path: Path) -> None:
    root = _copy_inputs(tmp_path)
    _, catalog = _catalog(root)
    asset = root / catalog["assets"][0]["path"]  # type: ignore[index]
    asset.write_bytes(asset.read_bytes() + b"\n")

    try:
        GUARD.check(root, opening_source=OPENING_SOURCE)
    except ValueError as error:
        assert "preimage transform" in str(error)
    else:  # pragma: no cover - defensive
        raise AssertionError("asset mutation passed")


def test_rejects_removed_consumer_even_with_updated_source_hash(tmp_path: Path) -> None:
    root = _copy_inputs(tmp_path)
    catalog_path, catalog = _catalog(root)
    source = root / GUARD.SOURCE
    asset_path = catalog["assets"][0]["path"]  # type: ignore[index]
    include = Path(asset_path).relative_to(GUARD.SOURCE.parent).as_posix()
    source.write_text(
        source.read_text(encoding="utf-8").replace(include, "missing.ko", 1),
        encoding="utf-8",
    )
    catalog["closing_source_sha256"] = GUARD._sha256(source.read_bytes())
    _write_catalog(catalog_path, catalog)

    try:
        GUARD.check(root, opening_source=OPENING_SOURCE)
    except ValueError as error:
        assert "exactly one include_str! consumer" in str(error)
    else:  # pragma: no cover - defensive
        raise AssertionError("removed consumer passed")


def test_rejects_missing_logical_mapping(tmp_path: Path) -> None:
    root = _copy_inputs(tmp_path)
    catalog_path, catalog = _catalog(root)
    source = root / GUARD.SOURCE
    source_text = source.read_text(encoding="utf-8").replace(
        'id: "compile_stub"', 'id: "create_compiler"', 1
    )
    source.write_text(source_text, encoding="utf-8")
    registry_ids = GUARD.REGISTRY_ID_RE.findall(source_text)
    catalog["closing_source_sha256"] = GUARD._sha256(source.read_bytes())
    catalog["ordered_registry_ids_sha256"] = GUARD._sha256(GUARD._canonical(registry_ids))
    _write_catalog(catalog_path, catalog)

    try:
        GUARD.check(root, opening_source=OPENING_SOURCE)
    except ValueError as error:
        assert "no wrapper or registry row" in str(error)
    else:  # pragma: no cover - defensive
        raise AssertionError("missing logical mapping passed")


def test_rejects_catalog_hash_mutation(tmp_path: Path) -> None:
    root = _copy_inputs(tmp_path)
    path, catalog = _catalog(root)
    catalog["assets"][0]["bytes"] += 1  # type: ignore[index,operator]
    _write_catalog(path, catalog)

    try:
        GUARD.check(root, opening_source=OPENING_SOURCE)
    except ValueError as error:
        assert "ordered asset inventory hash drifted" in str(error)
    else:  # pragma: no cover - defensive
        raise AssertionError("catalog mutation passed")


def test_rejects_extra_package_file(tmp_path: Path) -> None:
    root = _copy_inputs(tmp_path)
    (root / GUARD.ASSET_ROOT / "untracked.ko").write_text("x", encoding="utf-8")

    try:
        GUARD.check(root, opening_source=OPENING_SOURCE)
    except ValueError as error:
        assert "package inventory drifted" in str(error)
    else:  # pragma: no cover - defensive
        raise AssertionError("extra package file passed")
