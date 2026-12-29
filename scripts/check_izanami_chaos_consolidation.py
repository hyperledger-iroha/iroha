#!/usr/bin/env python3
"""Verify the current-aware Izanami chaos harness consolidation."""

from __future__ import annotations

import argparse
import hashlib
import re
import subprocess
import sys
from collections import Counter
from pathlib import Path


OPENING_REVISION = "1db922ca891cf0f1ec8c8487b0975bc6a875c141"
SOURCE = Path("crates/izanami/src/chaos.rs")
OPENING_LINES = 13_015
CLOSING_LINES = 12_319
OPENING_SHA256 = "96c09b2f35b8d083f7d8f35ed9f6f3ba77db0fd86feb1fad5611b301f82da290"
CLOSING_SHA256 = "94272cea83dfae66602ab5accd74b08e386426e0afafd52c9e389180b35df402"
GROSS_DELETION = 1_283
REPLACEMENT_RUST_LINES = 587
NET_REDUCTION = 696
TEST_COUNT = 154
TEST_SHA256 = "91573225ac72c5b6bce1b9c0921e0cb3e06c803e1c1905efd4d995def7f7f366"
ASSERTION_COUNT = 467
ASSERTION_SHA256 = "e09ebcb0ebc6709f4002214ca7744ef71f33cee2b7fc3715dd4419949e7bd05d"
OPENING_FUNCTION_COUNT = 419
CLOSING_FUNCTION_COUNT = 429
CLOSING_FUNCTION_SHA256 = "c83ed587376d00c31f3aeacfc443ffa7ca2afc278d00ea92fcbf9e1a12630dba"
PUBLIC_DECLARATION_COUNT = 3
PUBLIC_DECLARATION_SHA256 = "33ef24f04619f59186d3c4889e71e2568f9a7782786e18817dd3622e47e8ce35"

HELPERS = (
    "record_failover_error",
    "stable_chaos_config",
    "shared_host_config",
    "fault_targeting_config",
    "endpoint_health_pool",
    "endpoint_health_pool_with_config",
    "prepared_network_builder",
    "start_network_for_test",
    "build_network_for_test",
)
CURRENT_ONLY_MARKERS = (
    ('["governance", "sorafs_provider_owners"]', 1),
    ('["torii", "api_rate_limit_bypass_cidrs"]', 1),
    ("Client::prepare_transaction_payload(&transaction)", 1),
    ("AssetDefinitionId::derive_from_components(", 1),
    ("make_network_builder_with_sorafs", 3),
    ("peer_count: 4,", 10),
    ("args.peers = 7;", 1),
    ("select_fault_targets(7, 2, &mut rng_a)", 1),
)

TEST_ITEM_PATTERN = re.compile(
    r"((?:^[ \t]*#\s*\[[^\n]*\][ \t]*\n)+)"
    r"[ \t]*(?:pub(?:\([^)]*\))?[ \t]+)?(?:async[ \t]+)?"
    r"fn[ \t]+([A-Za-z_][A-Za-z0-9_]*)",
    re.M,
)
TEST_ATTRIBUTE_PATTERN = re.compile(r"#\[(?:(?:tokio|test_log)::)?test(?:\(|\])")
ASSERTION_PATTERN = re.compile(
    r"\b(assert(?:_eq|_ne)?|debug_assert(?:_eq|_ne)?|matches|panic|unreachable)\s*!"
)
FUNCTION_PATTERN = re.compile(
    r"^[ \t]*(?:pub(?:\([^)]*\))?[ \t]+)?(?:const[ \t]+)?(?:async[ \t]+)?"
    r"fn[ \t]+([A-Za-z_][A-Za-z0-9_]*)",
    re.M,
)
PUBLIC_PATTERN = re.compile(
    r"^[ \t]*pub(?:\([^)]*\))?[ \t]+(?:(?:const|async)[ \t]+)*"
    r"(fn|struct|enum|trait|type|const|static)[ \t]+([A-Za-z_][A-Za-z0-9_]*)",
    re.M,
)


def _sha256(payload: bytes) -> str:
    return hashlib.sha256(payload).hexdigest()


def _read(root: Path, relative: Path, findings: list[str]) -> bytes | None:
    path = root / relative
    if relative.is_absolute() or ".." in relative.parts:
        findings.append(f"unsafe path: {relative}")
        return None
    if path.is_symlink() or not path.is_file():
        findings.append(f"missing or non-regular source: {relative}")
        return None
    try:
        path.resolve(strict=True).relative_to(root)
    except ValueError:
        findings.append(f"source escapes repository root: {relative}")
        return None
    return path.read_bytes()


def _opening(root: Path, findings: list[str]) -> bytes | None:
    try:
        return subprocess.run(
            ["git", "show", f"{OPENING_REVISION}:{SOURCE}"],
            cwd=root,
            check=True,
            capture_output=True,
        ).stdout
    except (OSError, subprocess.CalledProcessError) as error:
        findings.append(f"cannot read opening Izanami source: {error}")
        return None


def _tests(source: str) -> list[tuple[str, str, tuple[str, ...]]]:
    matches: list[tuple[re.Match[str], str]] = []
    for match in TEST_ITEM_PATTERN.finditer(source):
        attributes = "".join(
            re.sub(r"\s+", "", line) for line in match.group(1).splitlines()
        )
        if TEST_ATTRIBUTE_PATTERN.search(attributes):
            matches.append((match, attributes))
    rows = []
    for index, (match, attributes) in enumerate(matches):
        end = matches[index + 1][0].start() if index + 1 < len(matches) else len(source)
        assertions = tuple(
            item.group(1) for item in ASSERTION_PATTERN.finditer(source[match.end() : end])
        )
        rows.append((match.group(2), attributes, assertions))
    return rows


def _test_hashes(rows: list[tuple[str, str, tuple[str, ...]]]) -> tuple[str, str]:
    names_and_attributes = "".join(
        f"{name}\t{attributes}\n" for name, attributes, _ in rows
    )
    assertions = "".join(
        f"{name}\t{','.join(macros)}\n" for name, _, macros in rows
    )
    return _sha256(names_and_attributes.encode()), _sha256(assertions.encode())


def _public_declarations(source: str) -> list[tuple[str, str]]:
    return PUBLIC_PATTERN.findall(source)


def _row_hash(rows: list[tuple[str, str]]) -> str:
    return _sha256("".join("\t".join(row) + "\n" for row in rows).encode())


def check(root: Path) -> list[str]:
    """Return every Izanami consolidation contract violation."""

    root = root.resolve(strict=True)
    findings: list[str] = []
    if OPENING_LINES - GROSS_DELETION + REPLACEMENT_RUST_LINES != CLOSING_LINES:
        findings.append("opening/gross/replacement/closing accounting drifted")
    if GROSS_DELETION - REPLACEMENT_RUST_LINES != NET_REDUCTION:
        findings.append("gross/replacement/net accounting drifted")
    payload = _read(root, SOURCE, findings)
    opening = _opening(root, findings)
    if payload is None or opening is None:
        return findings
    try:
        source = payload.decode("utf-8")
        opening_source = opening.decode("utf-8")
    except UnicodeDecodeError as error:
        findings.append(f"Izanami source is not UTF-8: {error}")
        return findings

    if len(opening.splitlines()) != OPENING_LINES or _sha256(opening) != OPENING_SHA256:
        findings.append("opening source identity drifted")
    if len(payload.splitlines()) != CLOSING_LINES or _sha256(payload) != CLOSING_SHA256:
        findings.append("closing source identity drifted")

    opening_tests = _tests(opening_source)
    closing_tests = _tests(source)
    test_hash, assertion_hash = _test_hashes(closing_tests)
    if len(closing_tests) != TEST_COUNT or len({row[0] for row in closing_tests}) != TEST_COUNT:
        findings.append("registered test count or uniqueness drifted")
    if test_hash != TEST_SHA256:
        findings.append("ordered test name/attribute inventory drifted")
    if [(name, attrs) for name, attrs, _ in opening_tests] != [
        (name, attrs) for name, attrs, _ in closing_tests
    ]:
        findings.append("opening and closing test name/attribute inventories differ")
    assertion_count = sum(len(macros) for _, _, macros in closing_tests)
    if assertion_count != ASSERTION_COUNT or assertion_hash != ASSERTION_SHA256:
        findings.append("per-test assertion inventory drifted")
    if [(name, macros) for name, _, macros in opening_tests] != [
        (name, macros) for name, _, macros in closing_tests
    ]:
        findings.append("opening and closing per-test assertion inventories differ")

    opening_functions = FUNCTION_PATTERN.findall(opening_source)
    closing_functions = FUNCTION_PATTERN.findall(source)
    if len(opening_functions) != OPENING_FUNCTION_COUNT:
        findings.append("opening function inventory drifted")
    if len(closing_functions) != CLOSING_FUNCTION_COUNT:
        findings.append("closing function count drifted")
    if Counter(opening_functions) - Counter(closing_functions):
        findings.append("an opening function definition was removed")
    if _sha256("".join(name + "\n" for name in closing_functions).encode()) != CLOSING_FUNCTION_SHA256:
        findings.append("closing function inventory drifted")

    opening_public = _public_declarations(opening_source)
    closing_public = _public_declarations(source)
    if opening_public != closing_public:
        findings.append("public declaration inventory drifted")
    if len(closing_public) != PUBLIC_DECLARATION_COUNT or _row_hash(closing_public) != PUBLIC_DECLARATION_SHA256:
        findings.append("closing public declaration contract drifted")

    for helper in HELPERS:
        if len(re.findall(rf"\bfn\s+{re.escape(helper)}\s*\(", source)) != 1:
            findings.append(f"helper must have one definition: {helper}")
        if len(re.findall(rf"\b{re.escape(helper)}\s*\(", source)) <= 1:
            findings.append(f"helper has no consumer: {helper}")
    if source.count("TargetProgressResult::new(") != 4:
        findings.append("TargetProgressResult constructor consumer inventory drifted")
    for marker, expected_count in CURRENT_ONLY_MARKERS:
        if source.count(marker) != expected_count:
            findings.append(f"current-only behavior marker drifted: {marker}")
    return findings


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root", type=Path, default=Path(__file__).resolve().parents[1])
    args = parser.parse_args()
    findings = check(args.root)
    if findings:
        for finding in findings:
            print(f"izanami-chaos-consolidation: {finding}", file=sys.stderr)
        return 1
    print(
        "izanami-chaos-consolidation: ok "
        f"(tests={TEST_COUNT}, assertions={ASSERTION_COUNT}, net_rust_lines=-{NET_REDUCTION})"
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
