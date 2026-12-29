#!/usr/bin/env python3
"""Verify the source-bound irohad main logical-test registry without Cargo."""

from __future__ import annotations

import argparse
import csv
import hashlib
import json
import re
import sys
from pathlib import Path


ROOT = Path(__file__).resolve().parents[1]
MAIN = Path("crates/irohad/src/main.rs")
SOURCES = {
    MAIN: (16_254, "69f7baaf01a587d9a7b2540a43b996f7a0e3917b00aba9060e59768d3a517022"),
    Path("crates/irohad/src/main/runtime_deps.rs"): (
        847,
        "81b3762eb39c3d832ff66d2aebdeb9e87ec617b6d47182a59064c9a2ff15c23b",
    ),
    Path("crates/irohad/src/main_tests/governance_dag_publisher_binding_signer.rs"): (
        32,
        "d1c910d61b0468f21f4d9ba30912f179c81c6672f38d6e8e0262d03cd0118ece",
    ),
    Path("crates/irohad/src/main/governance_dag_launcher_tests.rs"): (
        77,
        "3055cd56a6f6a73aeed1af3f85ad5a085ee60dd89c60aa786cea444eea0aae05",
    ),
    Path("crates/irohad/src/main/runtime_budget_and_config_tests.rs"): (
        3,
        "237a8ebbf778c43bb9e85483ad80b783cc806819a20dc923483894a6899d7a68",
    ),
    Path("crates/irohad/src/main/startup_tail_tests.rs"): (
        26,
        "e95f06c0afe523034c8401413d166010dc1f0bd73a4c14724fff91e66d2c577b",
    ),
}
ASSET = Path("crates/irohad/src/main/irohad_main_logical_case_inventory.v1.tsv")
ASSET_BYTES = 87_658
ASSET_SHA256 = "a0e715f29cd1d056c8a4bc3a024c871a32ab150f7cbb2fb3b02834e89c83845a"
OPENING_LINES = 22_269
GROSS_DELETION = 5_112
REPLACEMENT = 82
NET_REDUCTION = 5_030
LOGICAL_CASES = 230
REGISTRY_CASES = 205
EXTERNAL_WRAPPERS = 25
SYNTAX_WRAPPERS = 0
ASSERTION_COUNT = 731
AGGREGATES = {
    "inventory": "6ae32c003e00038467ac8c77109f6a376154317466cac37fb0ea3c000cd9a7d5",
    "registry": "50d3f94f885276337767c7fa2ab9fb8b9907cafe7acfef6de2e804c3134a54e1",
    "names": "107476fcddefbb033500a1c9b18bc61960da62e0d2b1cf64abfbc421083da9b0",
    "attrs": "8ffa6168fd0b6979c62073e2d41fea0f20fba8facbed88b88690e8e463940d5a",
    "signatures": "aca77c5fe584bcf476cf24cf542a1239c98cf1e3c8c45e9d8c874562ad2649ef",
    "bodies": "0f23c807350107fe0266351a525427e34a1ed0d5510f54f86efd58ce7231d233",
    "assertions": "c52c26fd2ef300cc83d2145038a0375660217568a01267b434f843280be81c86",
    "wrappers": "c6a985f28afea8089084946cf01f0c33c4ff61fc1656b86e6a2588e14255e34a",
}
FIELDS = (
    "target_id", "opening_name", "source_path", "path_ordinal", "mode",
    "disposition", "attr_sha256", "signature_sha256", "body_sha256",
    "assertion_sha256", "assertion_count",
)
CALL = re.compile(
    r'(?P<attrs>(?:#\[[^\n]*?\]\s*)+)(?P<mode>sync|result|async)\s+'
    r'(?P<id>irohad_main_case_\d{4}),\s+"(?P<name>[^"]+)",\s+'
    r'"(?P<source>[^"]+)",\s+"(?P<mode_name>[^"]+)",\s+'
    r'"(?P<attr>[0-9a-f]{64})",\s+"(?P<signature>[0-9a-f]{64})",\s+'
    r'"(?P<body>[0-9a-f]{64})",\s+"(?P<assertion>[0-9a-f]{64})",\s+'
    r'(?P<count>\d+)\s+=>', re.DOTALL,
)
TEST_NAMES = re.compile(
    r'(?ms)^[ \t]*#\[(?:test|tokio::test(?:\([^\]]*\))?)\]'
    r'(?:[ \t]*(?:\n|#\[[^\n]*\](?:[ \t]*//[^\n]*)?\n))*'
    r'[ \t]*(?:async\s+)?fn\s+([A-Za-z_][A-Za-z0-9_]*)\s*\('
)


def _sha(payload: bytes) -> str:
    return hashlib.sha256(payload).hexdigest()


def _json_sha(value: object) -> str:
    return _sha(json.dumps(value, separators=(",", ":")).encode())


def _read(root: Path, relative: Path) -> tuple[bytes, str]:
    path = root / relative
    if path.is_symlink() or not path.is_file():
        raise ValueError(f"missing or non-regular input: {relative}")
    payload = path.read_bytes()
    return payload, payload.decode()


def _asset_rows(text: str) -> tuple[dict[str, str], list[dict[str, str]]]:
    headers: dict[str, str] = {}
    table: list[str] = []
    for line in text.splitlines():
        if line.startswith("# ") and "=" in line:
            key, value = line[2:].split("=", 1)
            headers[key] = value
        elif not line.startswith("#"):
            table.append(line)
    reader = csv.DictReader(table, delimiter="\t")
    if tuple(reader.fieldnames or ()) != FIELDS:
        raise ValueError(f"unexpected inventory schema: {reader.fieldnames!r}")
    return headers, list(reader)


def _new_operational_selectors(root: Path, internal: set[str]) -> set[str]:
    excluded = {
        (root / ASSET).resolve(),
        (root / "scripts/check_irohad_main_logical_registry.py").resolve(),
        (root / "scripts/tests/check_irohad_main_logical_registry_test.py").resolve(),
        (root / "specs/agents/env_var_inventory.json").resolve(),
        (root / "specs/agents/env_var_inventory.md").resolve(),
    }
    hits: set[str] = set()
    for name in (".github", "ci", "scripts", "pytests", "formal", "specs"):
        base = root / name
        if not base.exists():
            continue
        for path in base.rglob("*"):
            if not path.is_file() or path.resolve() in excluded:
                continue
            if any(part in {"target", "vendor", ".git", "node_modules", "__pycache__"} for part in path.parts):
                continue
            try:
                words = set(re.findall(r"\b[A-Za-z_][A-Za-z0-9_]*\b", path.read_text()))
            except (OSError, UnicodeDecodeError):
                continue
            hits.update(words & internal)
    return hits


def check(root: Path) -> list[str]:
    """Return deterministic irohad main registry violations."""

    root = root.resolve()
    errors: list[str] = []
    texts: dict[Path, str] = {}
    for relative, (lines, expected_sha) in SOURCES.items():
        try:
            payload, source = _read(root, relative)
        except (ValueError, UnicodeDecodeError) as error:
            errors.append(str(error)); continue
        texts[relative] = source
        if len(source.splitlines()) != lines:
            errors.append(f"{relative}: line count drifted")
        if _sha(payload) != expected_sha:
            errors.append(f"{relative}: SHA-256 mismatch")

    try:
        asset_payload, asset_text = _read(root, ASSET)
        headers, rows = _asset_rows(asset_text)
    except (ValueError, UnicodeDecodeError) as error:
        errors.append(str(error)); return errors
    if len(asset_payload) != ASSET_BYTES or _sha(asset_payload) != ASSET_SHA256:
        errors.append(f"{ASSET}: byte identity drifted")
    expected_headers = {
        "opening_family_rust_lines": str(OPENING_LINES),
        "opening_logical_cases": str(LOGICAL_CASES),
        "registry_cases": str(REGISTRY_CASES),
        "external_wrappers": str(EXTERNAL_WRAPPERS),
        "syntax_wrappers": str(SYNTAX_WRAPPERS),
        "gross_deletion": str(GROSS_DELETION),
        "replacement": str(REPLACEMENT),
        "net_reduction": str(NET_REDUCTION),
        **{f"{key}_sha256": value for key, value in AGGREGATES.items()},
    }
    for key, expected in expected_headers.items():
        if headers.get(key) != expected:
            errors.append(f"{ASSET}: {key} header drifted")
    if len(rows) != LOGICAL_CASES:
        errors.append(f"{ASSET}: expected {LOGICAL_CASES} cases, found {len(rows)}")
    registry = [row for row in rows if row["disposition"] == "registry"]
    external = [row for row in rows if row["disposition"] == "external_wrapper"]
    syntax = [row for row in rows if row["disposition"] == "syntax_wrapper"]
    if (len(registry), len(external), len(syntax)) != (REGISTRY_CASES, EXTERNAL_WRAPPERS, SYNTAX_WRAPPERS):
        errors.append(f"{ASSET}: registry/wrapper partition drifted")
    if [row["target_id"] for row in registry] != [
        f"irohad_main_case_{index:04d}" for index in range(1, REGISTRY_CASES + 1)
    ]:
        errors.append(f"{ASSET}: stable IDs are not sequential")
    if sum(int(row["assertion_count"]) for row in rows) != ASSERTION_COUNT:
        errors.append(f"{ASSET}: exact assertion count drifted")
    if any(row["mode"] not in {"sync", "result", "async"} for row in rows):
        errors.append(f"{ASSET}: signature mode drifted")
    allowed = {path.name for path in SOURCES}
    if any(row["source_path"] not in allowed for row in rows):
        errors.append(f"{ASSET}: a row escapes the governed closure")

    all_cases = [[
        row["target_id"], row["opening_name"], row["source_path"],
        int(row["path_ordinal"]), row["mode"], row["disposition"],
        row["attr_sha256"], row["signature_sha256"], row["body_sha256"],
        row["assertion_sha256"], int(row["assertion_count"]),
    ] for row in rows]
    derived = {
        "inventory": _json_sha(all_cases),
        "registry": _json_sha([case for case in all_cases if case[5] == "registry"]),
        "names": _json_sha([row["opening_name"] for row in rows]),
        "attrs": _json_sha([row["attr_sha256"] for row in rows]),
        "signatures": _json_sha([row["signature_sha256"] for row in rows]),
        "bodies": _json_sha([row["body_sha256"] for row in rows]),
        "assertions": _json_sha([[row["assertion_sha256"], int(row["assertion_count"])] for row in rows]),
        "wrappers": _json_sha([case for case in all_cases if case[5] != "registry"]),
    }
    if derived != AGGREGATES:
        errors.append(f"{ASSET}: row aggregates drifted")

    combined = "\n".join(texts.get(path, "") for path in SOURCES)
    observed = {match["id"]: (
        match["name"], match["source"], match["mode"], match["mode_name"],
        match["attr"], match["signature"], match["body"], match["assertion"],
        int(match["count"]),
    ) for match in CALL.finditer(combined)}
    expected = {row["target_id"]: (
        row["opening_name"], row["source_path"], row["mode"], row["mode"],
        row["attr_sha256"], row["signature_sha256"], row["body_sha256"],
        row["assertion_sha256"], int(row["assertion_count"]),
    ) for row in registry}
    if observed != expected:
        errors.append("typed source invocations do not match the inventory")
    literal_names = set(TEST_NAMES.findall(combined))
    expected_wrappers = {row["opening_name"] for row in (*external, *syntax)}
    if literal_names != expected_wrappers:
        errors.append("literal wrapper set drifted")
    internal = {row["opening_name"] for row in registry}
    if literal_names & internal:
        errors.append("an internal opening name remains a literal test")
    selectors = _new_operational_selectors(root, internal)
    if selectors:
        errors.append("internal names became operational selectors: " + ", ".join(sorted(selectors)))

    main = texts.get(MAIN, "")
    if main.count('include_str!("main/irohad_main_logical_case_inventory.v1.tsv")') != 3:
        errors.append("inventory must have exactly three typed source consumers")
    if ASSET_SHA256 not in main:
        errors.append(f"{MAIN}: inventory byte binding drifted")
    if main.count("macro_rules! irohad_main_logical_case") != 2:
        errors.append(f"{MAIN}: registry macro binding drifted")
    closing = sum(value[0] for value in SOURCES.values())
    if OPENING_LINES - closing != NET_REDUCTION or GROSS_DELETION - REPLACEMENT != NET_REDUCTION:
        errors.append("line accounting drifted")
    return errors


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root", type=Path, default=ROOT)
    errors = check(parser.parse_args().root)
    if errors:
        for error in errors:
            print(f"error: {error}", file=sys.stderr)
        return 1
    print(
        f"irohad main logical registry passed: {LOGICAL_CASES} cases, "
        f"{REGISTRY_CASES} stable IDs, {NET_REDUCTION} Rust lines removed"
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
