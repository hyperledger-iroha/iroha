#!/usr/bin/env python3
"""Verify the audited SoraFS chunk-store CLI consolidation inventory."""

from __future__ import annotations

import argparse
import hashlib
import json
import re
from pathlib import Path
from typing import Any


CATALOG = Path("crates/sorafs_car/src/chunk_store_cli_inventory.v1.json")
SCHEMA = "sorafs-chunk-store-cli-consolidation-v1"
TEST_RE = re.compile(
    r"(?m)^\s*#\[test\]\s*\n\s*fn\s+([A-Za-z_][A-Za-z0-9_]*)\s*\("
)


def _sha256(payload: bytes) -> str:
    return hashlib.sha256(payload).hexdigest()


def _regular(root: Path, value: str) -> Path:
    relative = Path(value)
    path = root / relative
    if relative.is_absolute() or ".." in relative.parts:
        raise ValueError(f"unsafe inventory path: {value}")
    if path.is_symlink() or not path.is_file():
        raise ValueError(f"not a regular file: {value}")
    return path


def _source_record(root: Path, record: object) -> tuple[str, int]:
    if not isinstance(record, dict):
        raise ValueError("source inventory record is not an object")
    value = record.get("path")
    if not isinstance(value, str):
        raise ValueError("source inventory path is invalid")
    payload = _regular(root, value).read_bytes()
    lines = len(payload.splitlines())
    if record.get("bytes") != len(payload):
        raise ValueError(f"source byte length drifted: {value}")
    if record.get("rust_lines") != lines:
        raise ValueError(f"source line count drifted: {value}")
    if record.get("sha256") != _sha256(payload):
        raise ValueError(f"source hash drifted: {value}")
    return value, lines


def check(root: Path) -> dict[str, Any]:
    """Return the verified inventory, or raise ``ValueError`` on drift."""

    root = root.resolve(strict=True)
    try:
        catalog = json.loads(_regular(root, CATALOG.as_posix()).read_text(encoding="utf-8"))
    except (UnicodeDecodeError, json.JSONDecodeError) as error:
        raise ValueError(f"invalid consolidation inventory: {error}") from error
    if not isinstance(catalog, dict) or catalog.get("schema") != SCHEMA:
        raise ValueError(f"inventory schema must be {SCHEMA!r}")

    closing = catalog.get("closing_sources")
    if not isinstance(closing, list) or len(closing) != 5:
        raise ValueError("closing source inventory must contain five records")
    observed: dict[str, int] = {}
    for record in closing:
        path, lines = _source_record(root, record)
        if path in observed:
            raise ValueError(f"duplicate closing source: {path}")
        observed[path] = lines
    if sum(observed.values()) != catalog.get("closing_rust_lines"):
        raise ValueError("closing family Rust-line total drifted")

    opening = catalog.get("opening_sources")
    if not isinstance(opening, list) or len(opening) != 4:
        raise ValueError("opening source inventory must contain four records")
    opening_lines = 0
    for record in opening:
        if not isinstance(record, dict):
            raise ValueError("opening source inventory record is not an object")
        line_count = record.get("rust_lines")
        digest = record.get("sha256")
        byte_count = record.get("bytes")
        if not isinstance(line_count, int) or line_count < 1:
            raise ValueError("opening source line count is invalid")
        if not isinstance(byte_count, int) or byte_count < 1:
            raise ValueError("opening source byte length is invalid")
        if not isinstance(digest, str) or re.fullmatch(r"[0-9a-f]{64}", digest) is None:
            raise ValueError("opening source hash is invalid")
        opening_lines += line_count
    if opening_lines != catalog.get("opening_rust_lines"):
        raise ValueError("opening family Rust-line total drifted")
    reduction = opening_lines - sum(observed.values())
    if reduction <= 0 or reduction != catalog.get("net_rust_line_reduction"):
        raise ValueError("consolidation no longer has its audited strict reduction")

    test_sources = catalog.get("unit_test_sources")
    if not isinstance(test_sources, list) or len(test_sources) != 2:
        raise ValueError("unit-test source inventory drifted")
    names: list[str] = []
    for value in test_sources:
        if not isinstance(value, str) or value not in observed:
            raise ValueError("unit-test source is outside the closing inventory")
        names.extend(TEST_RE.findall(_regular(root, value).read_text(encoding="utf-8")))
    ordered_hash = _sha256(("\n".join(names) + "\n").encode())
    if len(names) != catalog.get("test_count"):
        raise ValueError("test count drifted")
    if ordered_hash != catalog.get("ordered_test_names_sha256"):
        raise ValueError("ordered test inventory hash drifted")

    module_value = catalog.get("shared_module")
    library_value = catalog.get("library")
    if not isinstance(module_value, str) or not isinstance(library_value, str):
        raise ValueError("shared module identity drifted")
    module = _regular(root, module_value).read_text(encoding="utf-8")
    library = _regular(root, library_value).read_text(encoding="utf-8")
    if library.count("pub mod chunk_store_cli;") != 1:
        raise ValueError("shared module must have exactly one library declaration")

    binaries = catalog.get("binaries")
    if not isinstance(binaries, list) or len(binaries) != 2:
        raise ValueError("binary consumer inventory drifted")
    for record in binaries:
        if not isinstance(record, dict):
            raise ValueError("binary consumer record is not an object")
        path_value = record.get("path")
        entrypoint = record.get("entrypoint")
        if not isinstance(path_value, str) or not isinstance(entrypoint, str):
            raise ValueError("binary consumer identity is invalid")
        source = _regular(root, path_value).read_text(encoding="utf-8")
        call = f"sorafs_car::chunk_store_cli::{entrypoint}()"
        if source.count(call) != 1 or len(source.splitlines()) != 8:
            raise ValueError(f"binary is not a single shared-entrypoint wrapper: {path_value}")
        if module.count(f"pub fn {entrypoint}()") != 1:
            raise ValueError(f"shared entrypoint definition drifted: {entrypoint}")
    return catalog


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root", type=Path, default=Path(__file__).resolve().parents[1])
    args = parser.parse_args()
    try:
        catalog = check(args.root)
    except (OSError, UnicodeDecodeError, ValueError) as error:
        print(f"SoraFS chunk-store CLI consolidation guard failed: {error}")
        return 1
    print(
        "SoraFS chunk-store CLI consolidation passed: "
        f"{catalog['opening_rust_lines']} -> {catalog['closing_rust_lines']} Rust lines, "
        f"{catalog['test_count']} tests"
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
