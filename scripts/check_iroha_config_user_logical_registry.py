#!/usr/bin/env python3
"""Verify the source-bound ``iroha_config`` user-test registry without Cargo."""

from __future__ import annotations

import argparse
import hashlib
import json
import re
import sys
from pathlib import Path


ROOT = Path(__file__).resolve().parents[1]
BASE = Path("crates/iroha_config/src/parameters")
MAIN = BASE / "user.rs"
SOURCES = {
    MAIN: (31_027, "5fbbd3c8e036c9ef13bbae3497d71a238a0d78dafaceab0f971b41b526f81b9f"),
    BASE / "user/governance_dag_head_mode_tests.rs": (
        3,
        "fbb8cafcd2056255952e399ae1ccba5ccef81956967ce1811368c15aad7c72e2",
    ),
    BASE / "user/kura.rs": (
        133,
        "1aa30ffff8b8d5209680f4255f4a8fe75fa1f2918d1cd7baf4603a32e6ceb814",
    ),
    BASE / "user/kura_and_snapshot_tests.rs": (
        210,
        "6cd2514a0c31e8fbc0cfa05460220d5275ee3e83b411fd433c10901116b25855",
    ),
    BASE / "user/runtime_tail_tests.rs": (
        164,
        "8580d166f93891c4763e1140d3828567831324b6318fef4eae4eb9980fe5597e",
    ),
    BASE / "user/settlement_offline_tests.rs": (
        21,
        "f0333fe374bed87dffc916b28c8c58bc32060802f5dbcf0f02f58be105f2797c",
    ),
    BASE / "user/settlement_router_tests.rs": (
        5,
        "9e30a2c76b558b244fabdf11121e7c9f6738876e464bafedc348068183ca1484",
    ),
    BASE / "user/sorafs_pop_credential_service_tests.rs": (
        60,
        "ff79845eeb9a6549120d073e253d23c3b382d3ebdf5d53595c892f809527ad36",
    ),
    BASE / "user/sorafs_provider_ingest_runtime_config_tests.rs": (
        119,
        "b6dcdd4fabdc63c32ce70e8df341594a71a4bf52757713ab81e30fc8fa48375b",
    ),
    BASE / "user/sorafs_reputation_runtime_config_tests.rs": (
        73,
        "3541631db2b1b9302fa8ed18b1bb00fc2055b3b9e66f93fcc69db2d08b3e37d4",
    ),
    BASE / "user/stream_token_admission.rs": (
        89,
        "0847c0a92d6318a18069cb68b6829f3416f856d757afd6a5df4d1674b4484e44",
    ),
}
ASSET = BASE / "user/logical_case_inventory.v1.tsv"
ASSET_BYTES = 105_955
ASSET_SHA256 = "cc8a365b8b24d15891ce7812589546741fe4a64f6a535933b306f6f763392a7d"
FIXTURE_BASE = Path("crates/iroha_config/tests/fixtures/user_parameters")
FIXTURE_INVENTORY = FIXTURE_BASE / "fixture_inventory.v1.tsv"
FIXTURE_INVENTORY_BYTES = 4_246
FIXTURE_INVENTORY_SHA256 = (
    "e87e27bdfd7646cec6f1170d1beabebe6814056cfc4feb14fe5c570aeb2cd794"
)
OPENING_LINES = 38_908
GROSS_DELETION = 7_399
REPLACEMENT = 395
NET_REDUCTION = 7_004
LOGICAL_CASES = 352
REGISTRY_CASES = 333
ASSERTIONS = 1_017
AGGREGATES = {
    "inventory": "8a951ba421d838d2fa76f34d16eef753e9b4031f11ac491cc6c9145dab8622e8",
    "names": "0b3f9b193e3cca07f49816d9c42403528cc1b7194c3684f9da83bff6bf2809f3",
    "attrs": "0bb2265541dd0bd8ef9dae2f9ca50bf1673ef65b91ac000335190ccc70558784",
    "bodies": "4385add279d04d53238e984e8438d666d219bba05f8ad875d189298e3d5f28fd",
    "assertions": "7e8378175fc7636a2d72ae0ded50e81eb5b9be73beb779ae85933578d84c2143",
    "external": "21c2356dece58f5bb6de6b4a16607aae1cacfc6c1ebf516caca062719291ac4d",
}
CALL = re.compile(
    r'config_user_logical_case!\((?P<attrs>.*?)\s+(?P<mode>sync|async)\s+'
    r'(?P<id>config_user_case_\d{4}),\s+"(?P<name>[^"]+)",\s+'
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
    if not lines or not lines[0].startswith("iroha-config-user-logical-cases-v1\t"):
        raise ValueError("iroha_config user logical inventory header/version drifted")
    header: dict[str, str] = {}
    for field in lines[0].split("\t")[1:]:
        key, value = field.split("=", 1)
        header[key] = value
    rows = [line.split("\t") for line in lines[1:]]
    if any(len(row) != 10 for row in rows):
        raise ValueError("iroha_config user logical inventory row schema drifted")
    return header, rows


def _operational_selectors(root: Path, internal: set[str]) -> set[str]:
    excluded = {
        (root / ASSET).resolve(),
        (root / "scripts/check_iroha_config_user_logical_registry.py").resolve(),
        (root / "scripts/tests/check_iroha_config_user_logical_registry_test.py").resolve(),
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


def _check_fixtures(root: Path, combined: str, names: set[str]) -> list[str]:
    errors: list[str] = []
    try:
        payload, text = _read(root, FIXTURE_INVENTORY)
    except (ValueError, UnicodeDecodeError) as error:
        return [str(error)]
    if len(payload) != FIXTURE_INVENTORY_BYTES or _sha(payload) != FIXTURE_INVENTORY_SHA256:
        errors.append(f"{FIXTURE_INVENTORY}: byte identity drifted")
    rows = [
        line.split("\t")
        for line in text.splitlines()
        if line and not line.startswith("#") and line.split("\t", 1)[0].isdigit()
    ]
    if len(rows) != 21 or any(len(row) != 6 for row in rows):
        errors.append(f"{FIXTURE_INVENTORY}: expected 21 six-column fixture rows")
        return errors
    if [row[0] for row in rows] != [str(index) for index in range(1, 22)]:
        errors.append(f"{FIXTURE_INVENTORY}: fixture order drifted")
    expected_files = {row[1] for row in rows}
    actual_files = {
        path.name
        for path in (root / FIXTURE_BASE).glob("*.conf")
        if path.is_file() and not path.is_symlink()
    }
    if actual_files != expected_files:
        errors.append(f"{FIXTURE_BASE}: fixture file inventory drifted")
    for _order, filename, size, expected_sha, consumer_count, consumer_test in rows:
        try:
            fixture, _text = _read(root, FIXTURE_BASE / filename)
        except (ValueError, UnicodeDecodeError) as error:
            errors.append(str(error))
            continue
        if len(fixture) != int(size) or _sha(fixture) != expected_sha:
            errors.append(f"{FIXTURE_BASE / filename}: byte identity drifted")
        if combined.count(filename) != int(consumer_count):
            errors.append(f"{filename}: source consumer count drifted")
        if consumer_test not in names:
            errors.append(f"{filename}: logical consumer test is missing")
    return errors


def check(root: Path) -> list[str]:
    """Return deterministic user-registry violations under ``root``."""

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
    registry = [row for row in rows if row[5].startswith("config_user_case_")]
    external = [row for row in rows if row[5] == "external"]
    if len(registry) != REGISTRY_CASES or len(external) != LOGICAL_CASES - REGISTRY_CASES:
        errors.append(f"{ASSET}: registry/external partition drifted")
    if [row[5] for row in registry] != [
        f"config_user_case_{index:04d}" for index in range(1, REGISTRY_CASES + 1)
    ]:
        errors.append(f"{ASSET}: stable IDs are not sequential")
    if any(row[4] != "sync" for row in rows):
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
    selectors = _operational_selectors(root, internal)
    if selectors:
        errors.append("internal names became operational selectors: " + ", ".join(sorted(selectors)))
    main = texts.get(MAIN, "")
    if main.count('include_str!("user/logical_case_inventory.v1.tsv")') != 1:
        errors.append("logical inventory must have exactly one source consumer")
    if ASSET_SHA256 not in main or main.count("macro_rules! config_user_logical_case") != 1:
        errors.append(f"{MAIN}: registry binding drifted")
    names = {row[3] for row in rows}
    errors.extend(_check_fixtures(root, combined, names))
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
        f"iroha_config user logical registry passed: {LOGICAL_CASES} cases, "
        f"{REGISTRY_CASES} stable IDs, {NET_REDUCTION} Rust lines removed"
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
