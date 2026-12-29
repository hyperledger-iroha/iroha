"""Tests for the IVM Kotodama durable state-map asset guard."""

from __future__ import annotations

import importlib.util
import json
import shutil
from pathlib import Path


ROOT = Path(__file__).resolve().parents[2]
SCRIPT = ROOT / "scripts/check_ivm_kotodama_state_map_assets.py"
SPEC = importlib.util.spec_from_file_location("ivm_state_map_assets", SCRIPT)
assert SPEC is not None and SPEC.loader is not None
GUARD = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(GUARD)
OPENING_SOURCE = GUARD._git_preimage(
    ROOT, "crates/ivm/tests/kotodama_state_name_map_runtime.rs"
)


def _copy_inputs(tmp_path: Path) -> Path:
    source = Path("crates/ivm/tests/kotodama_state_name_map_runtime.rs")
    package = Path("crates/ivm/tests/fixtures/kotodama_state_name_map_v1")
    (tmp_path / source.parent).mkdir(parents=True)
    shutil.copy2(ROOT / source, tmp_path / source)
    shutil.copytree(ROOT / package, tmp_path / package)
    return tmp_path


def _catalog(root: Path) -> tuple[Path, dict[str, object]]:
    path = root / GUARD.CATALOG
    return path, json.loads(path.read_text(encoding="utf-8"))


def test_repository_assets_pass() -> None:
    catalog = GUARD.check(ROOT, opening_source=OPENING_SOURCE)
    assert catalog["test_count"] == 25
    assert catalog["asset_count"] == 29
    assert catalog["opening_rust_lines"] == 833
    assert catalog["closing_rust_lines"] == 340


def test_rejects_asset_byte_mutation(tmp_path: Path) -> None:
    root = _copy_inputs(tmp_path)
    _, catalog = _catalog(root)
    asset = root / catalog["assets"][0]["path"]  # type: ignore[index]
    asset.write_bytes(asset.read_bytes() + b"\n")

    try:
        GUARD.check(root, opening_source=OPENING_SOURCE)
    except ValueError as error:
        assert "byte length drifted" in str(error)
    else:  # pragma: no cover - defensive
        raise AssertionError("asset mutation passed")


def test_rejects_removed_consumer(tmp_path: Path) -> None:
    root = _copy_inputs(tmp_path)
    _, catalog = _catalog(root)
    source = root / catalog["source"]  # type: ignore[operator]
    first = catalog["assets"][0]["path"]  # type: ignore[index]
    include = Path(first).relative_to(Path(catalog["source"]).parent).as_posix()  # type: ignore[arg-type]
    source.write_text(
        source.read_text(encoding="utf-8").replace(include, "missing.ko", 1),
        encoding="utf-8",
    )

    try:
        GUARD.check(root, opening_source=OPENING_SOURCE)
    except ValueError as error:
        assert "source hash drifted" in str(error)
    else:  # pragma: no cover - defensive
        raise AssertionError("consumer mutation passed")


def test_rejects_catalog_hash_mutation(tmp_path: Path) -> None:
    root = _copy_inputs(tmp_path)
    path, catalog = _catalog(root)
    catalog["assets"][0]["bytes"] += 1  # type: ignore[index,operator]
    path.write_text(json.dumps(catalog), encoding="utf-8")

    try:
        GUARD.check(root, opening_source=OPENING_SOURCE)
    except ValueError as error:
        assert "asset catalog SHA-256 drifted" in str(error)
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
