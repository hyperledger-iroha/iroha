#!/usr/bin/env python3
"""Verify the source-bound Core query logical-test registry without Cargo."""

from __future__ import annotations

import argparse
import hashlib
import json
import re
import sys
from pathlib import Path


ROOT = Path(__file__).resolve().parents[1]
BASE = Path("crates/iroha_core/src/smartcontracts/isi")
MAIN = BASE / "query.rs"
SOURCES = {
    MAIN: (4_674, "178b1cde46d8e28435b29f8dc5df0bfe77efa871b89c3d5a7be8dd87b0d8256c"),
    BASE / "query_core_tests.rs": (
        36,
        "0bbdde3c4f7004600cafcee1c4c3c1702f520cb90ed70e55e97d1c9d6420e48f",
    ),
    BASE / "query_find_transaction_test.rs": (
        1,
        "db3a3e772919f414a15888cfc5e272b7b734adcbe9ea8670fc48d9c57c149060",
    ),
}
ASSET = BASE / "query_logical_case_inventory.v1.tsv"
ASSET_BYTES = 31_215
ASSET_SHA256 = "a3f9d6b78fbac123f3a23b45d7081eaec8ecb6d95b1c0dac3237d49a6253ad94"
OPENING_LINES = 11_440
GROSS_DELETION = 6_245
REPLACEMENT = 482
CANDIDATE_CLOSING_LINES = 5_677
CANDIDATE_NET_REDUCTION = 5_763
RECONCILED_LINE_DELTA = -966
NET_REDUCTION = 6_729
# Immutable reconciliation provenance. The source seal above binds the compact
# assertion stream after the production body was ported from the upstream tip.
OPENING_TREE = "76bdfc35d0ceb3e4552e59f8f5331d1e15f0f991"
CANDIDATE_TREE = "1053cdfe4eaa4f9b5d45acfa8c58ab4546304495"
CANDIDATE_MAIN_BLOB = "8160f6d629b642fe10f4471a62f9ebb1946588e4"
UPSTREAM_TIP = "c2599ce52c4f66162bbebfb99961e04c63b10410"
UPSTREAM_MAIN_BLOB = "a171ca7bcb5832ca5a7e713c8e2310f312981893"
SEMANTIC_COMMITS = (
    "66282fbaa4b82477c9cb8fc9442403d99c21ef1b",
    "6dada1b544fe121c813cb6b8916be729deae4eaa",
)
LOGICAL_CASES = 105
REGISTRY_CASES = 97
ASYNC_CASES = 65
ASSERTIONS = 374
AGGREGATES = {
    "inventory": "e42ce20b22d694ab48221b870b7539f02d8b29dbdb34cf13fbd5bf9379f3673b",
    "names": "0492fca834e59e1261b237dca56cf4af7d36dff43d774708dcf1c8f6e5bcd2ec",
    "attrs": "39f32b6d44219bf67628bffa7ecdaef241765441346fc5dcd172813299479a5e",
    "bodies": "6764c253b2d2994d1e9c1f871dd39b3784c29345c06ad3618167ffb583c447bc",
    "assertions": "8669142821e3504c46c2ee405dcdd7326c73aaa671022d1dac0a36f96e8add14",
    "external": "3dcac4ab3d5ef63f2a89a78d9d70ecfdc3c25e6abc18503c18f82dd3783ec7b6",
}
CALL = re.compile(
    r'core_query_logical_case!\((?P<attrs>.*?)\s+(?P<mode>sync|async)\s+'
    r'(?P<id>core_query_case_\d{4}),\s+"(?P<name>[^"]+)",\s+'
    r'"(?P<path>[^"]+)",\s+(?P<ordinal>\d+),\s+'
    r'"(?P<attr>[0-9a-f]{64})",\s+"(?P<body>[0-9a-f]{64})",\s+'
    r'"(?P<assertion>[0-9a-f]{64})",\s+(?P<count>\d+)\s+=>',
    re.DOTALL,
)


def _sha(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def _json_sha(value: object) -> str:
    return _sha(json.dumps(value, separators=(",", ":")).encode())


def _read(root: Path, relative: Path) -> tuple[bytes, str]:
    path = root / relative
    if path.is_symlink() or not path.is_file():
        raise ValueError(f"missing or non-regular input: {relative}")
    payload = path.read_bytes()
    return payload, payload.decode("utf-8")


def _asset(text: str) -> tuple[dict[str, str], list[list[str]]]:
    lines = text.splitlines()
    if not lines or not lines[0].startswith("iroha-core-query-logical-cases-v1\t"):
        raise ValueError("query logical inventory header/version drifted")
    header: dict[str, str] = {}
    for field in lines[0].split("\t")[1:]:
        key, value = field.split("=", 1)
        header[key] = value
    rows = [line.split("\t") for line in lines[1:]]
    if any(len(row) != 10 for row in rows):
        raise ValueError("query logical inventory row schema drifted")
    return header, rows


def _new_selectors(root: Path, internal: set[str]) -> set[str]:
    excluded = {
        (root / ASSET).resolve(),
        (root / "scripts/check_core_query_logical_registry.py").resolve(),
        (root / "scripts/tests/check_core_query_logical_registry_test.py").resolve(),
    }
    hits: set[str] = set()
    roots = [".github", "ci", "scripts", "formal", "specs", "status.md", "roadmap.md"]
    for name in roots:
        base = root / name
        paths = [base] if base.is_file() else base.rglob("*") if base.exists() else []
        for path in paths:
            if not path.is_file() or path.resolve() in excluded:
                continue
            if any(part in {"target", ".git", "node_modules"} for part in path.parts):
                continue
            try:
                words = set(re.findall(r"\b[A-Za-z_][A-Za-z0-9_]*\b", path.read_text()))
            except (OSError, UnicodeDecodeError):
                continue
            hits.update(words & internal)
    return hits


def check(root: Path) -> list[str]:
    """Return deterministic Core query registry violations under ``root``."""

    root = root.resolve()
    errors: list[str] = []
    texts: dict[Path, str] = {}
    for relative, (expected_lines, expected_sha) in SOURCES.items():
        try:
            payload, text = _read(root, relative)
        except (ValueError, UnicodeDecodeError) as error:
            errors.append(str(error))
            continue
        texts[relative] = text
        if len(text.splitlines()) != expected_lines:
            errors.append(f"{relative}: line count drifted")
        if _sha(payload) != expected_sha:
            errors.append(f"{relative}: SHA-256 mismatch")
    try:
        asset_payload, asset_text = _read(root, ASSET)
        header, rows = _asset(asset_text)
    except (ValueError, UnicodeDecodeError) as error:
        errors.append(str(error))
        return errors
    if len(asset_payload) != ASSET_BYTES or _sha(asset_payload) != ASSET_SHA256:
        errors.append(f"{ASSET}: byte identity drifted")
    expected_header = {
        "cases": str(LOGICAL_CASES),
        "internal": str(REGISTRY_CASES),
        "external": str(LOGICAL_CASES - REGISTRY_CASES),
        **{f"{key}_sha256": value for key, value in AGGREGATES.items()},
    }
    if header != expected_header:
        errors.append(f"{ASSET}: header aggregates drifted")
    if len(rows) != LOGICAL_CASES:
        errors.append(f"{ASSET}: expected {LOGICAL_CASES} rows, found {len(rows)}")
    if [row[0] for row in rows] != [str(index) for index in range(1, LOGICAL_CASES + 1)]:
        errors.append(f"{ASSET}: logical ordinals drifted")
    registry = [row for row in rows if row[5].startswith("core_query_case_")]
    external = [row for row in rows if row[5] == "external"]
    if len(registry) != REGISTRY_CASES or len(external) != LOGICAL_CASES - REGISTRY_CASES:
        errors.append(f"{ASSET}: registry/external partition drifted")
    if [row[5] for row in registry] != [
        f"core_query_case_{index:04d}" for index in range(1, REGISTRY_CASES + 1)
    ]:
        errors.append(f"{ASSET}: stable IDs are not sequential")
    if sum(row[4] == "async" for row in rows) != ASYNC_CASES:
        errors.append(f"{ASSET}: async/sync signature inventory drifted")
    if sum(int(row[9]) for row in rows) != ASSERTIONS:
        errors.append(f"{ASSET}: assertion count drifted")
    cases = [
        [int(row[0]), row[1], int(row[2]), row[3], row[4], row[5], row[6], row[7], row[8], int(row[9])]
        for row in rows
    ]
    derived = {
        "inventory": _json_sha(cases),
        "names": _json_sha([row[3] for row in cases]),
        "attrs": _json_sha([row[6] for row in cases]),
        "bodies": _json_sha([row[7] for row in cases]),
        "assertions": _json_sha([[row[8], row[9]] for row in cases]),
        "external": _json_sha(sorted(row[3] for row in cases if row[5] == "external")),
    }
    if derived != AGGREGATES:
        errors.append(f"{ASSET}: row aggregates drifted")
    combined = "\n".join(texts.get(path, "") for path in SOURCES)
    observed = {
        match["id"]: (
            match["name"], match["path"], int(match["ordinal"]), match["mode"],
            match["attr"], match["body"], match["assertion"], int(match["count"]),
        )
        for match in CALL.finditer(combined)
    }
    expected = {
        row[5]: (row[3], row[1], int(row[0]), row[4], row[6], row[7], row[8], int(row[9]))
        for row in registry
    }
    if observed != expected:
        errors.append("typed source invocations do not match the inventory")
    for row in external:
        if len(re.findall(rf"(?m)^[ \t]*(?:async\s+)?fn\s+{re.escape(row[3])}\s*\(", combined)) != 1:
            errors.append(f"external wrapper {row[3]} must remain literal once")
    internal = {row[3] for row in registry}
    if any(re.search(rf"(?m)^[ \t]*(?:async\s+)?fn\s+{re.escape(name)}\s*\(", combined) for name in internal):
        errors.append("an internal opening name remains a literal function")
    selectors = _new_selectors(root, internal)
    if selectors:
        errors.append("internal names became operational selectors: " + ", ".join(sorted(selectors)))
    main = texts.get(MAIN, "")
    if main.count('include_str!("query_logical_case_inventory.v1.tsv")') != 1:
        errors.append("inventory must have exactly one source consumer")
    if ASSET_SHA256 not in main or main.count("macro_rules! core_query_logical_case") != 1:
        errors.append(f"{MAIN}: registry binding drifted")
    closing = sum(lines for lines, _sha_value in SOURCES.values())
    if (
        OPENING_LINES - CANDIDATE_CLOSING_LINES != CANDIDATE_NET_REDUCTION
        or GROSS_DELETION - REPLACEMENT != CANDIDATE_NET_REDUCTION
        or closing - CANDIDATE_CLOSING_LINES != RECONCILED_LINE_DELTA
        or OPENING_LINES - closing != NET_REDUCTION
    ):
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
        f"Core query logical registry passed: {LOGICAL_CASES} cases, "
        f"{REGISTRY_CASES} stable IDs, {NET_REDUCTION} Rust lines removed"
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
