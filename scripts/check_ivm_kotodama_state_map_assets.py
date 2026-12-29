#!/usr/bin/env python3
"""Verify the versioned IVM durable state-map Kotodama source assets."""

from __future__ import annotations

import argparse
import hashlib
import json
import re
import subprocess
from pathlib import Path
from typing import Any


SCHEMA = "ivm-kotodama-state-name-map-assets-v1"
CATALOG = Path(
    "crates/ivm/tests/fixtures/kotodama_state_name_map_v1/catalog_v1.json"
)
ASSET_ROOT = CATALOG.parent
SOURCE_COMMIT = "1db922ca891cf0f1ec8c8487b0975bc6a875c141"
CATALOG_SHA256 = "3c0d5f6aa1e70d54c6fec6d6c74a9e156950a4c97fd215cecab465565ac60097"
TEST_RE = re.compile(
    r"(?m)^\s*#\[test\]\s*\n\s*fn\s+([A-Za-z_][A-Za-z0-9_]*)\s*\("
)
SHA256_RE = re.compile(r"[0-9a-f]{64}")


def _sha256(payload: bytes) -> str:
    return hashlib.sha256(payload).hexdigest()


def _canonical(value: Any) -> bytes:
    return json.dumps(value, sort_keys=True, separators=(",", ":")).encode()


def _regular(root: Path, relative: Path) -> Path:
    path = root / relative
    if path.is_symlink() or not path.is_file():
        raise ValueError(f"not a regular file: {relative.as_posix()}")
    if path.resolve().parent != (root / relative.parent).resolve():
        raise ValueError(f"asset path escapes its declared parent: {relative}")
    return path


def _git_preimage(root: Path, source: str) -> bytes:
    process = subprocess.run(
        ["git", "show", f"{SOURCE_COMMIT}:{source}"],
        cwd=root,
        check=False,
        capture_output=True,
    )
    if process.returncode:
        raise ValueError(f"cannot read pinned source preimage: {process.stderr.decode()}")
    return process.stdout


def check(root: Path, *, opening_source: bytes | None = None) -> dict[str, Any]:
    """Return the checked catalog or raise ``ValueError`` on drift."""

    root = root.resolve(strict=True)
    catalog_path = _regular(root, CATALOG)
    catalog_bytes = catalog_path.read_bytes()
    if _sha256(catalog_bytes) != CATALOG_SHA256:
        raise ValueError("asset catalog SHA-256 drifted")
    try:
        catalog = json.loads(catalog_bytes)
    except (UnicodeDecodeError, json.JSONDecodeError) as error:
        raise ValueError(f"invalid asset catalog: {error}") from error
    if not isinstance(catalog, dict) or catalog.get("schema") != SCHEMA:
        raise ValueError(f"asset catalog schema must be {SCHEMA!r}")

    source_relative = catalog.get("source")
    if source_relative != "crates/ivm/tests/kotodama_state_name_map_runtime.rs":
        raise ValueError("asset catalog source path drifted")
    source = _regular(root, Path(source_relative)).read_bytes()
    source_text = source.decode("utf-8")
    names = TEST_RE.findall(source_text)
    ordered_names_sha256 = _sha256(("\n".join(names) + "\n").encode())
    if catalog.get("test_count") != len(names):
        raise ValueError("test inventory count drifted")
    if catalog.get("ordered_test_names_sha256") != ordered_names_sha256:
        raise ValueError("ordered test inventory hash drifted")
    if catalog.get("source_sha256") != _sha256(source):
        raise ValueError("Rust consumer source hash drifted")
    if catalog.get("closing_rust_lines") != len(source_text.splitlines()):
        raise ValueError("Rust consumer line count drifted")
    opening = catalog.get("opening_rust_lines")
    closing = catalog.get("closing_rust_lines")
    if not isinstance(opening, int) or not isinstance(closing, int) or closing >= opening:
        raise ValueError("asset migration must retain a strict Rust-line reduction")
    if SHA256_RE.fullmatch(str(catalog.get("opening_source_sha256", ""))) is None:
        raise ValueError("opening source preimage SHA-256 is invalid")
    opening_source_bytes = (
        opening_source if opening_source is not None else _git_preimage(root, source_relative)
    )
    if _sha256(opening_source_bytes) != catalog["opening_source_sha256"]:
        raise ValueError("opening source preimage SHA-256 drifted")
    if len(opening_source_bytes.decode("utf-8").splitlines()) != opening:
        raise ValueError("opening source line count drifted")

    assets = catalog.get("assets")
    if not isinstance(assets, list) or catalog.get("asset_count") != len(assets):
        raise ValueError("asset catalog count drifted")
    if catalog.get("assets_sha256") != _sha256(_canonical(assets)):
        raise ValueError("ordered asset inventory hash drifted")

    expected_files = {CATALOG, ASSET_ROOT / "README.md"}
    seen_paths: set[Path] = set()
    ordinals: dict[str, int] = {}
    name_positions = {name: index for index, name in enumerate(names)}
    last_position = -1
    for index, record in enumerate(assets):
        if not isinstance(record, dict):
            raise ValueError(f"asset record {index} is not an object")
        path_value = record.get("path")
        test_id = record.get("test_id")
        ordinal = record.get("ordinal")
        if not isinstance(path_value, str) or not isinstance(test_id, str):
            raise ValueError(f"asset record {index} has invalid identity fields")
        relative = Path(path_value)
        if relative.parent != ASSET_ROOT or relative.suffix != ".ko":
            raise ValueError(f"asset record {index} is outside the versioned package root")
        if relative in seen_paths:
            raise ValueError(f"duplicate asset path: {path_value}")
        seen_paths.add(relative)
        expected_files.add(relative)
        if test_id not in name_positions:
            raise ValueError(f"asset owner is not an externally named test: {test_id}")
        position = name_positions[test_id]
        if position < last_position:
            raise ValueError("asset owner ordering drifted")
        last_position = position
        expected_ordinal = ordinals.get(test_id, 0) + 1
        if ordinal != expected_ordinal:
            raise ValueError(f"asset ordinal drifted for {test_id}")
        ordinals[test_id] = expected_ordinal

        payload = _regular(root, relative).read_bytes()
        if record.get("bytes") != len(payload):
            raise ValueError(f"asset byte length drifted: {path_value}")
        if record.get("sha256") != _sha256(payload):
            raise ValueError(f"asset SHA-256 drifted: {path_value}")
        include_path = relative.relative_to(Path(source_relative).parent).as_posix()
        if source_text.count(f'"{include_path}"') != 1:
            raise ValueError(f"asset must have exactly one include_str! consumer: {path_value}")

    observed_files = {
        path.relative_to(root)
        for path in (root / ASSET_ROOT).iterdir()
        if path.is_file() or path.is_symlink()
    }
    if observed_files != expected_files:
        missing = sorted(str(path) for path in expected_files - observed_files)
        extra = sorted(str(path) for path in observed_files - expected_files)
        raise ValueError(f"asset package inventory drifted: missing={missing}, extra={extra}")
    readme = (root / ASSET_ROOT / "README.md").read_text(encoding="utf-8")
    for pin in [
        SOURCE_COMMIT,
        CATALOG_SHA256,
        catalog["opening_source_sha256"],
        catalog["source_sha256"],
        catalog["ordered_test_names_sha256"],
        catalog["assets_sha256"],
    ]:
        if pin not in readme:
            raise ValueError(f"README provenance pin missing: {pin}")
    return catalog


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--root",
        type=Path,
        default=Path(__file__).resolve().parents[1],
        help="repository root (default: inferred)",
    )
    args = parser.parse_args()
    try:
        catalog = check(args.root)
    except (OSError, UnicodeDecodeError, ValueError) as error:
        print(f"IVM Kotodama state-map asset guard failed: {error}")
        return 1
    print(
        "IVM Kotodama state-map assets passed: "
        f"{catalog['test_count']} tests, {catalog['asset_count']} exact sources, "
        f"{catalog['opening_rust_lines']} -> {catalog['closing_rust_lines']} Rust lines"
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
