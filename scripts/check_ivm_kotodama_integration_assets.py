#!/usr/bin/env python3
"""Verify the audited IVM Kotodama integration registries and source assets."""

from __future__ import annotations

import argparse
import hashlib
import json
import re
import subprocess
import textwrap
from pathlib import Path
from typing import Any


SCHEMA = "ivm-kotodama-integration-assets-v1"
SOURCE = Path("crates/ivm/tests/kotodama.rs")
CATALOG = Path("crates/ivm/tests/fixtures/kotodama_integration_v1/catalog_v1.json")
ASSET_ROOT = CATALOG.parent
SOURCE_COMMIT = "1db922ca891cf0f1ec8c8487b0975bc6a875c141"
TEST_RE = re.compile(
    r"(?m)(?P<attrs>(?:^[ \t]*#\[[^\n]+\][ \t]*\n)+)"
    r"^[ \t]*fn[ \t]+(?P<name>[A-Za-z_][A-Za-z0-9_]*)[ \t]*\("
)
RAW_STRING_RE = re.compile(r'r(#{0,10})"(.*?)"\1', re.DOTALL)
REGISTRY_ID_RE = re.compile(r'\bid:\s*"([^"]+)"')
SHA256_RE = re.compile(r"[0-9a-f]{64}")


def _sha256(payload: bytes) -> str:
    return hashlib.sha256(payload).hexdigest()


def _canonical(value: Any) -> bytes:
    return json.dumps(value, sort_keys=True, separators=(",", ":")).encode()


def _regular(root: Path, relative: Path) -> Path:
    path = root / relative
    if path.is_symlink() or not path.is_file():
        raise ValueError(f"not a regular file: {relative.as_posix()}")
    try:
        path.resolve(strict=True).relative_to(root)
    except ValueError as error:
        raise ValueError(f"path escapes repository root: {relative}") from error
    return path


def _tests(source: str) -> list[dict[str, object]]:
    inventory: list[dict[str, object]] = []
    for match in TEST_RE.finditer(source):
        attributes = [line.strip() for line in match.group("attrs").splitlines()]
        if "#[test]" not in attributes:
            continue
        inventory.append(
            {
                "name": match.group("name"),
                "attrs": [attribute for attribute in attributes if attribute != "#[test]"],
            }
        )
    return inventory


def _test_blocks(source: str) -> dict[str, str]:
    matches = [
        match
        for match in TEST_RE.finditer(source)
        if "#[test]" in [line.strip() for line in match.group("attrs").splitlines()]
    ]
    return {
        match.group("name"): source[match.start() : matches[index + 1].start()]
        if index + 1 < len(matches)
        else source[match.start() :]
        for index, match in enumerate(matches)
    }


def _git_preimage(root: Path) -> bytes:
    command = ["git", "show", f"{SOURCE_COMMIT}:{SOURCE.as_posix()}"]
    process = subprocess.run(command, cwd=root, check=False, capture_output=True)
    if process.returncode != 0:
        detail = process.stderr.decode(errors="replace").strip()
        raise ValueError(f"cannot read pinned source preimage: {detail}")
    return process.stdout


def _asset_payload(raw_literal: str) -> bytes:
    """Reproduce the reviewed extraction with one terminal newline."""

    payload = textwrap.dedent(raw_literal).lstrip().rstrip(" \t\r\n")
    return (payload + "\n").encode()


def check(root: Path, *, opening_source: bytes | None = None) -> dict[str, Any]:
    """Return the checked catalog or raise ``ValueError`` on any drift."""

    root = root.resolve(strict=True)
    catalog_path = _regular(root, CATALOG)
    try:
        catalog = json.loads(catalog_path.read_text(encoding="utf-8"))
    except (UnicodeDecodeError, json.JSONDecodeError) as error:
        raise ValueError(f"invalid asset catalog: {error}") from error
    if not isinstance(catalog, dict) or catalog.get("schema") != SCHEMA:
        raise ValueError(f"asset catalog schema must be {SCHEMA!r}")
    if catalog.get("source") != SOURCE.as_posix():
        raise ValueError("Rust consumer path drifted")
    if catalog.get("source_commit") != SOURCE_COMMIT:
        raise ValueError("source preimage commit drifted")

    opening = opening_source if opening_source is not None else _git_preimage(root)
    if catalog.get("opening_source_sha256") != _sha256(opening):
        raise ValueError("opening source preimage SHA-256 drifted")
    opening_text = opening.decode("utf-8")
    opening_tests = _tests(opening_text)
    if catalog.get("opening_rust_lines") != len(opening_text.splitlines()):
        raise ValueError("opening Rust line count drifted")
    if catalog.get("opening_test_count") != len(opening_tests):
        raise ValueError("opening test count drifted")
    if catalog.get("ordered_opening_tests_sha256") != _sha256(_canonical(opening_tests)):
        raise ValueError("opening test inventory hash drifted")
    opening_names = [str(record["name"]) for record in opening_tests]
    if len(opening_names) != len(set(opening_names)):
        raise ValueError("opening test names are not unique")

    source = _regular(root, SOURCE).read_bytes()
    source_text = source.decode("utf-8")
    current_tests = _tests(source_text)
    current_names = [str(record["name"]) for record in current_tests]
    if catalog.get("closing_source_sha256") != _sha256(source):
        raise ValueError("Rust consumer source hash drifted")
    if catalog.get("closing_rust_lines") != len(source_text.splitlines()):
        raise ValueError("closing Rust line count drifted")
    if catalog.get("closing_test_count") != len(current_tests):
        raise ValueError("closing test count drifted")
    if catalog.get("ordered_closing_tests_sha256") != _sha256(_canonical(current_tests)):
        raise ValueError("closing test inventory hash drifted")
    if len(current_names) != len(set(current_names)):
        raise ValueError("closing test names are not unique")
    opening_lines = catalog.get("opening_rust_lines")
    closing_lines = catalog.get("closing_rust_lines")
    if not isinstance(opening_lines, int) or not isinstance(closing_lines, int):
        raise ValueError("Rust line counts must be integers")
    if opening_lines - closing_lines != catalog.get("net_rust_line_reduction"):
        raise ValueError("Rust line reduction accounting drifted")
    if closing_lines >= opening_lines:
        raise ValueError("migration must retain a strict Rust-line reduction")

    registry_ids = REGISTRY_ID_RE.findall(source_text)
    if len(registry_ids) != len(set(registry_ids)):
        raise ValueError("registry case IDs are not unique")
    if catalog.get("registry_case_count") != len(registry_ids):
        raise ValueError("registry case count drifted")
    if catalog.get("ordered_registry_ids_sha256") != _sha256(_canonical(registry_ids)):
        raise ValueError("registry case inventory hash drifted")

    opening_by_name = {str(record["name"]): record for record in opening_tests}
    current_by_name = {str(record["name"]): record for record in current_tests}
    retained = [name for name in opening_names if name in current_by_name]
    new_wrappers = [name for name in current_names if name not in opening_by_name]
    if catalog.get("retained_wrapper_count") != len(retained):
        raise ValueError("retained wrapper count drifted")
    if catalog.get("registry_wrappers") != new_wrappers:
        raise ValueError("registry wrapper inventory drifted")
    for name in retained:
        if current_by_name[name]["attrs"] != opening_by_name[name]["attrs"]:
            raise ValueError(f"retained test attributes drifted: {name}")

    external_wrappers = catalog.get("external_wrappers")
    if not isinstance(external_wrappers, list) or not external_wrappers:
        raise ValueError("external wrapper inventory is missing")
    for name in external_wrappers:
        if not isinstance(name, str) or name not in retained:
            raise ValueError(f"external test wrapper was not retained: {name}")

    mapping: list[dict[str, object]] = []
    for name in opening_names:
        if name in current_by_name:
            mapping.append({"opening_name": name, "kind": "wrapper", "targets": [name]})
            continue
        attributes = opening_by_name[name]["attrs"]
        if attributes:
            raise ValueError(f"attributed test cannot be folded into a plain registry row: {name}")
        targets = [case_id for case_id in registry_ids if case_id == name or case_id.startswith(f"{name}/")]
        if not targets:
            raise ValueError(f"opening logical test has no wrapper or registry row: {name}")
        mapping.append({"opening_name": name, "kind": "registry", "targets": targets})
    for case_id in registry_ids:
        owner = case_id.split("/", 1)[0]
        if owner not in opening_by_name:
            raise ValueError(f"registry case does not map to an opening test: {case_id}")
    if catalog.get("mapped_opening_test_count") != len(mapping):
        raise ValueError("mapped opening test count drifted")
    if catalog.get("logical_mapping_sha256") != _sha256(_canonical(mapping)):
        raise ValueError("logical test mapping hash drifted")

    assets = catalog.get("assets")
    if not isinstance(assets, list) or catalog.get("asset_count") != len(assets):
        raise ValueError("asset catalog count drifted")
    if catalog.get("assets_sha256") != _sha256(_canonical(assets)):
        raise ValueError("ordered asset inventory hash drifted")
    expected_files = {CATALOG, ASSET_ROOT / "README.md"}
    seen_paths: set[Path] = set()
    opening_positions = {name: index for index, name in enumerate(opening_names)}
    opening_blocks = _test_blocks(opening_text)
    last_owner_position = -1
    source_literal_bytes = 0
    asset_bytes = 0
    for index, record in enumerate(assets, 1):
        if not isinstance(record, dict) or record.get("ordinal") != index:
            raise ValueError(f"asset ordinal drifted at record {index}")
        path_value = record.get("path")
        owner = record.get("test_id")
        literal_index = record.get("preimage_literal_index")
        if not isinstance(path_value, str) or not isinstance(owner, str):
            raise ValueError(f"asset record {index} has invalid identity fields")
        relative = Path(path_value)
        if relative.parent != ASSET_ROOT or relative.suffix != ".ko":
            raise ValueError(f"asset record {index} is outside the versioned package root")
        if relative in seen_paths:
            raise ValueError(f"duplicate asset path: {path_value}")
        seen_paths.add(relative)
        expected_files.add(relative)
        if owner not in opening_positions:
            raise ValueError(f"asset owner is not an opening test: {owner}")
        owner_position = opening_positions[owner]
        if owner_position < last_owner_position:
            raise ValueError("asset owner ordering drifted")
        last_owner_position = owner_position
        if not isinstance(literal_index, int) or literal_index < 1:
            raise ValueError(f"invalid preimage literal index: {path_value}")

        literals = RAW_STRING_RE.findall(opening_blocks[owner])
        if literal_index > len(literals):
            raise ValueError(f"preimage literal index is out of range: {path_value}")
        raw_literal = literals[literal_index - 1][1]
        raw_payload = raw_literal.encode()
        if record.get("preimage_literal_bytes") != len(raw_payload):
            raise ValueError(f"preimage literal byte length drifted: {path_value}")
        if record.get("preimage_literal_sha256") != _sha256(raw_payload):
            raise ValueError(f"preimage literal SHA-256 drifted: {path_value}")
        source_literal_bytes += len(raw_payload)

        payload = _regular(root, relative).read_bytes()
        if payload != _asset_payload(raw_literal):
            raise ValueError(f"asset no longer matches its audited preimage transform: {path_value}")
        if record.get("bytes") != len(payload):
            raise ValueError(f"asset byte length drifted: {path_value}")
        if record.get("sha256") != _sha256(payload):
            raise ValueError(f"asset SHA-256 drifted: {path_value}")
        asset_bytes += len(payload)

        include_path = relative.relative_to(SOURCE.parent).as_posix()
        consumer = re.compile(
            r'include_str!\(\s*"' + re.escape(include_path) + r'"\s*\)'
        )
        consumer_count = len(consumer.findall(source_text))
        if record.get("consumer_count") != 1 or consumer_count != 1:
            raise ValueError(f"asset must have exactly one include_str! consumer: {path_value}")

    if catalog.get("preimage_literal_bytes") != source_literal_bytes:
        raise ValueError("aggregate preimage literal byte count drifted")
    if catalog.get("asset_bytes") != asset_bytes:
        raise ValueError("aggregate asset byte count drifted")
    observed_files = {
        path.relative_to(root)
        for path in (root / ASSET_ROOT).iterdir()
        if path.is_file() or path.is_symlink()
    }
    if observed_files != expected_files:
        missing = sorted(str(path) for path in expected_files - observed_files)
        extra = sorted(str(path) for path in observed_files - expected_files)
        raise ValueError(f"asset package inventory drifted: missing={missing}, extra={extra}")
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
        print(f"IVM Kotodama integration asset guard failed: {error}")
        return 1
    print(
        "IVM Kotodama integration assets passed: "
        f"{catalog['opening_test_count']} logical tests mapped, "
        f"{catalog['asset_count']} exact sources, "
        f"{catalog['opening_rust_lines']} -> {catalog['closing_rust_lines']} Rust lines"
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
