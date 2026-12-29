#!/usr/bin/env python3
"""Verify the source-bound Torii SoraCloud logical-test registry without Cargo."""

from __future__ import annotations

import argparse
import hashlib
import json
import re
import sys
from pathlib import Path


ROOT = Path(__file__).resolve().parents[1]
BASE = Path("crates/iroha_torii/src")
MAIN = BASE / "soracloud.rs"
SOURCES = {
    MAIN: (14_105, "e800828066417ae9b3dfd0c730e4422a023648d864442b9067a7c9d3f8d820aa"),
    BASE / "soracloud/wallet_quantity_tests.rs": (
        4,
        "44242f1dbfa6799145f0f55ddc0a03c27f187adecae31ac1ed017f39b61db8ca",
    ),
}
ASSET = BASE / "soracloud/logical_case_inventory.v1.tsv"
ASSET_BYTES = 28_984
ASSET_SHA256 = "37f19b31b4d4852b93f79ef9c3954f7b97cadb9da130c80f8c322fa1dd5b4415"
OPENING_LINES = 17_963
GROSS_DELETION = 4_052
REPLACEMENT = 198
NET_REDUCTION = 3_854
LOGICAL_CASES = 92
REGISTRY_CASES = 83
ASYNC_CASES = 7
ASSERTIONS = 254
AGGREGATES = {
    "inventory": "428b62f157d4784f41e9331b7b18671f5cef0fa39a243fb046f5b1b8335c9ac3",
    "names": "f92424de3a2f6629269fb80aa2d7b869bae06297fbe2ca068b904969ee25c90b",
    "attrs": "fa2a2c1081377e00144f3899f7988d944739aad304e3da36c1046b3604a2d275",
    "bodies": "d4c865ff4606d417896636e2a8154d9e051d07f59c49f351e13a08bfeb012c95",
    "assertions": "f418352483d2a0e67634b7dd948b92041e42b713dd9a1e96cba2772b6e27ea3d",
    "external": "26eb678414ed15b691c11afcee19f55ae2b0294fe3bb5c3c2c85ddb52942f3f5",
}
CALL = re.compile(
    r'torii_soracloud_logical_case!\((?P<attrs>.*?)\s+(?P<mode>sync|async)\s+'
    r'(?P<id>torii_soracloud_case_\d{4}),\s+"(?P<name>[^"]+)",\s+'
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
    if not lines or not lines[0].startswith("iroha-torii-soracloud-logical-cases-v1\t"):
        raise ValueError("Torii SoraCloud logical inventory header/version drifted")
    header: dict[str, str] = {}
    for field in lines[0].split("\t")[1:]:
        key, value = field.split("=", 1)
        header[key] = value
    rows = [line.split("\t") for line in lines[1:]]
    if any(len(row) != 10 for row in rows):
        raise ValueError("Torii SoraCloud logical inventory row schema drifted")
    return header, rows


def _selectors(root: Path, internal: set[str]) -> set[str]:
    excluded = {
        (root / ASSET).resolve(),
        (root / "scripts/check_torii_soracloud_logical_registry.py").resolve(),
        (root / "scripts/tests/check_torii_soracloud_logical_registry_test.py").resolve(),
    }
    hits: set[str] = set()
    for name in (".github", "ci", "scripts", "formal", "specs", "status.md", "roadmap.md"):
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
    """Return deterministic Torii SoraCloud registry violations under ``root``."""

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
        "opening_lines": str(OPENING_LINES),
        **{f"{key}_sha256": value for key, value in AGGREGATES.items()},
    }
    if header != expected_header:
        errors.append(f"{ASSET}: header aggregates drifted")
    if len(rows) != LOGICAL_CASES:
        errors.append(f"{ASSET}: expected {LOGICAL_CASES} rows, found {len(rows)}")
    if [row[0] for row in rows] != [str(index) for index in range(1, LOGICAL_CASES + 1)]:
        errors.append(f"{ASSET}: logical ordinals drifted")
    registry = [row for row in rows if row[5].startswith("torii_soracloud_case_")]
    external = [row for row in rows if row[5] == "external"]
    if len(registry) != REGISTRY_CASES or len(external) != LOGICAL_CASES - REGISTRY_CASES:
        errors.append(f"{ASSET}: registry/external partition drifted")
    if [row[5] for row in registry] != [
        f"torii_soracloud_case_{index:04d}" for index in range(1, REGISTRY_CASES + 1)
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
        count = len(re.findall(rf"(?m)^[ \t]*(?:async\s+)?fn\s+{re.escape(row[3])}\s*\(", combined))
        if count != 1:
            errors.append(f"external wrapper {row[3]} must remain literal once")
    internal = {row[3] for row in registry}
    if any(re.search(rf"(?m)^[ \t]*(?:async\s+)?fn\s+{re.escape(name)}\s*\(", combined) for name in internal):
        errors.append("an internal opening name remains a literal function")
    selectors = _selectors(root, internal)
    if selectors:
        errors.append("internal names became operational selectors: " + ", ".join(sorted(selectors)))
    main = texts.get(MAIN, "")
    if main.count('include_str!("soracloud/logical_case_inventory.v1.tsv")') != 1:
        errors.append("logical inventory must have exactly one source consumer")
    if ASSET_SHA256 not in main or main.count("macro_rules! torii_soracloud_logical_case") != 1:
        errors.append(f"{MAIN}: registry binding drifted")
    closing = sum(lines for lines, _sha_value in SOURCES.values())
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
        f"Torii SoraCloud logical registry passed: {LOGICAL_CASES} cases, "
        f"{REGISTRY_CASES} stable IDs, {NET_REDUCTION} Rust lines removed"
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
