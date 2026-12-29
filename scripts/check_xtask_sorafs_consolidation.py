#!/usr/bin/env python3
"""Verify the current-aware SoraFS xtask consolidation and fixture.

The accepted 88-test consolidation remains independently authenticated while
the current postimage binds the redirect hardening and its added regression
test.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import re
import sys
from collections import Counter
from pathlib import Path


SOURCE = Path("xtask/src/sorafs.rs")
ASSET = Path("xtask/src/fixtures/v1/taikai-01.json")
LEDGER = Path("ci/source_reduction_tranches.json")
LEDGER_ID = "xtask-sorafs-current-aware-consolidation-v1"
OPENING_REVISION = "1db922ca891cf0f1ec8c8487b0975bc6a875c141"
OPENING_RUST_LINES = 10_896
OPENING_SOURCE_SHA256 = (
    "87ac1f7d44816633bfea338de2680eb424b302a1b82a793deecafc0e24149f75"
)
ACCEPTED_CANDIDATE_CLOSING_RUST_LINES = 9_157
ACCEPTED_CANDIDATE_CLOSING_BYTES = 332_880
ACCEPTED_CANDIDATE_CLOSING_SOURCE_SHA256 = (
    "11d2f04023ac188c033ad09cf0ae153abd38a6415ef70e4e61e08b79bff9323b"
)
GROSS_DELETED_RUST_LINES = 2_549
ACCEPTED_CANDIDATE_REPLACEMENT_RUST_LINES = 810
ACCEPTED_CANDIDATE_NET_RUST_LINE_REDUCTION = 1_739
POSTIMAGE_ADDED_RUST_LINES = 27
POSTIMAGE_ADDED_BYTES = 1_620
REPLACEMENT_RUST_LINES = 837
CLOSING_RUST_LINES = 9_184
CLOSING_BYTES = 334_500
CLOSING_SOURCE_SHA256 = (
    "f9cea7fb787b918bcd901bdb018019d97aa9ee8e8f6af95038c8ec9b11503230"
)
NET_RUST_LINE_REDUCTION = 1_712

ASSET_BYTES = 473
ASSET_LINES = 20
ASSET_SHA256 = "4ee8a78c499dc236117c98f338092f83b1641d068739b082476fb8c8e548df7c"
ASSET_INCLUDE = 'include_str!("fixtures/v1/taikai-01.json")'

ACCEPTED_CANDIDATE_TEST_COUNT = 88
ACCEPTED_CANDIDATE_TEST_INVENTORY_SHA256 = (
    "d1ec026100f364f13c37ad1d7014df7e002d89320b33de01a531a6d9662a9140"
)
ACCEPTED_CANDIDATE_ASSERTION_INVENTORY_SHA256 = (
    "b485aaa8c391a388d566fe61d56454156a8356f06daaf02d2c7375d4b6c3bdfa"
)
TEST_COUNT = 89
TEST_INVENTORY_SHA256 = (
    "710ba451478d8506f59ce3f15e506225233db21d0d1ef1d3f4fab30657f1c5ee"
)
ASSERTION_INVENTORY_SHA256 = (
    "9af5448483dbeeaa58ca5f3731e6d16b3322e8aa5c2130f915252bc1c245d85e"
)
ASSERTION_MACROS = 157
EXPECT_OR_UNWRAP_CALLS = 160
FUNCTION_COUNT = 275
UNIQUE_FUNCTION_COUNT = 272
FUNCTION_NAME_MULTISET_SHA256 = (
    "24cf06ac54968b1754675e4a0fbe1ba007255d27f5465456b248dff7f7e71e95"
)
ACCEPTED_CANDIDATE_FUNCTION_COUNT = 274
ACCEPTED_CANDIDATE_UNIQUE_FUNCTION_COUNT = 271
ACCEPTED_CANDIDATE_FUNCTION_NAME_MULTISET_SHA256 = (
    "3010ad3e09eb4921a70bde20e9b0fde10e9516e8743610956fabba2c5a255953"
)
EXPECTED_DUPLICATE_FUNCTIONS = Counter(
    {"describe": 2, "from": 2, "mark_summary_direct_only": 2}
)
POSTIMAGE_TEST_NAME = "gateway_probe_rejects_cross_origin_head_and_get_redirects"
POSTIMAGE_TEST_ROW = (POSTIMAGE_TEST_NAME, "#[test]", 2, 9)
ACCEPTED_REDIRECT_BUILDER = "let mut builder = Client::builder();"
CURRENT_REDIRECT_BUILDER = (
    "let mut builder = Client::builder().redirect(reqwest::redirect::Policy::none());"
)
LEDGER_ACCEPTED_CANDIDATE = {
    "assertion_inventory_sha256": ACCEPTED_CANDIDATE_ASSERTION_INVENTORY_SHA256,
    "closing_rust_lines": ACCEPTED_CANDIDATE_CLOSING_RUST_LINES,
    "closing_source_sha256": ACCEPTED_CANDIDATE_CLOSING_SOURCE_SHA256,
    "logical_test_count": ACCEPTED_CANDIDATE_TEST_COUNT,
    "net_reduction": ACCEPTED_CANDIDATE_NET_RUST_LINE_REDUCTION,
    "replacement_rust_lines": ACCEPTED_CANDIDATE_REPLACEMENT_RUST_LINES,
    "test_inventory_sha256": ACCEPTED_CANDIDATE_TEST_INVENTORY_SHA256,
}
LEDGER_POSTIMAGE = {
    "added_rust_lines": POSTIMAGE_ADDED_RUST_LINES,
    "redirect_policy": "reqwest::redirect::Policy::none()",
    "test": {
        "assertion_macros": POSTIMAGE_TEST_ROW[2],
        "attributes": POSTIMAGE_TEST_ROW[1],
        "expect_or_unwrap_calls": POSTIMAGE_TEST_ROW[3],
        "name": POSTIMAGE_TEST_NAME,
    },
}

TEST_ITEM_PATTERN = re.compile(
    r"((?:^[ \t]*#\s*\[[^\n]*\][ \t]*\n)+)"
    r"[ \t]*(?:pub(?:\([^)]*\))?[ \t]+)?(?:async[ \t]+)?"
    r"fn[ \t]+([A-Za-z_][A-Za-z0-9_]*)",
    re.M,
)
TEST_ATTRIBUTE_PATTERN = re.compile(r"#\[(?:(?:tokio|test_log)::)?test(?:\(|\])")
ASSERTION_PATTERN = re.compile(r"\bassert(?:_eq|_ne)?\s*!")
EXPECT_OR_UNWRAP_PATTERN = re.compile(r"\.(?:expect|unwrap)\s*\(")
FUNCTION_PATTERN = re.compile(r"\bfn\s+([A-Za-z_][A-Za-z0-9_]*)")


def _sha256(payload: bytes) -> str:
    return hashlib.sha256(payload).hexdigest()


def _read_regular(root: Path, relative: Path, findings: list[str]) -> bytes | None:
    path = root / relative
    if relative.is_absolute() or ".." in relative.parts:
        findings.append(f"unsafe repository-relative path: {relative}")
        return None
    if path.is_symlink() or not path.is_file():
        findings.append(f"missing or non-regular file: {relative}")
        return None
    try:
        path.resolve(strict=True).relative_to(root)
    except ValueError:
        findings.append(f"file escapes repository root: {relative}")
        return None
    return path.read_bytes()


def _tests(source: str) -> list[tuple[str, str, int, int]]:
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
        span = source[match.end() : end]
        rows.append(
            (
                match.group(2),
                attributes,
                len(ASSERTION_PATTERN.findall(span)),
                len(EXPECT_OR_UNWRAP_PATTERN.findall(span)),
            )
        )
    return rows


def check(root: Path) -> list[str]:
    """Return every SoraFS xtask consolidation contract violation."""

    root = root.resolve(strict=True)
    findings: list[str] = []
    if (
        OPENING_RUST_LINES
        - GROSS_DELETED_RUST_LINES
        + ACCEPTED_CANDIDATE_REPLACEMENT_RUST_LINES
        != ACCEPTED_CANDIDATE_CLOSING_RUST_LINES
    ):
        findings.append("accepted candidate line accounting drifted")
    if (
        GROSS_DELETED_RUST_LINES - ACCEPTED_CANDIDATE_REPLACEMENT_RUST_LINES
        != ACCEPTED_CANDIDATE_NET_RUST_LINE_REDUCTION
    ):
        findings.append("accepted candidate net accounting drifted")
    if (
        ACCEPTED_CANDIDATE_CLOSING_RUST_LINES + POSTIMAGE_ADDED_RUST_LINES
        != CLOSING_RUST_LINES
    ):
        findings.append("candidate/postimage closing-line accounting drifted")
    if OPENING_RUST_LINES - GROSS_DELETED_RUST_LINES + REPLACEMENT_RUST_LINES != CLOSING_RUST_LINES:
        findings.append("current gross-deletion/replacement/closing accounting drifted")
    if GROSS_DELETED_RUST_LINES - REPLACEMENT_RUST_LINES != NET_RUST_LINE_REDUCTION:
        findings.append("current gross-deletion/replacement/net accounting drifted")

    source_payload = _read_regular(root, SOURCE, findings)
    asset_payload = _read_regular(root, ASSET, findings)
    ledger_payload = _read_regular(root, LEDGER, findings)
    if source_payload is None or asset_payload is None or ledger_payload is None:
        return findings
    try:
        source = source_payload.decode("utf-8")
        asset_payload.decode("utf-8")
        ledger = json.loads(ledger_payload)
    except UnicodeDecodeError as error:
        findings.append(f"SoraFS xtask source or fixture is not UTF-8: {error}")
        return findings
    except json.JSONDecodeError as error:
        findings.append(f"source-reduction ledger is not valid JSON: {error}")
        return findings

    if len(source_payload.splitlines()) != CLOSING_RUST_LINES:
        findings.append("SoraFS xtask closing Rust-line count drifted")
    if len(source_payload) != CLOSING_BYTES:
        findings.append("SoraFS xtask closing byte count drifted")
    if _sha256(source_payload) != CLOSING_SOURCE_SHA256:
        findings.append("SoraFS xtask closing source SHA-256 drifted")
    if CLOSING_BYTES - ACCEPTED_CANDIDATE_CLOSING_BYTES != POSTIMAGE_ADDED_BYTES:
        findings.append("candidate/postimage source-byte accounting drifted")
    if len(asset_payload) != ASSET_BYTES or len(asset_payload.splitlines()) != ASSET_LINES:
        findings.append("Taikai fixture byte or line count drifted")
    if _sha256(asset_payload) != ASSET_SHA256:
        findings.append("Taikai fixture SHA-256 drifted")
    if source.count(ASSET_INCLUDE) != 1:
        findings.append("Taikai fixture must have exactly one literal include_str! consumer")
    if source.count(CURRENT_REDIRECT_BUILDER) != 1 or ACCEPTED_REDIRECT_BUILDER in source:
        findings.append("gateway probe redirect-policy postimage drifted")

    tests = _tests(source)
    names = [row[0] for row in tests]
    inventory = "".join(f"{name}\t{attributes}\n" for name, attributes, _, _ in tests)
    assertion_inventory = "".join(
        f"{name}\t{assertions}\t{wrappers}\n"
        for name, _, assertions, wrappers in tests
    )
    if len(tests) != TEST_COUNT or len(set(names)) != TEST_COUNT:
        findings.append(
            f"SoraFS xtask must retain exactly {TEST_COUNT} unique registered tests"
        )
    if _sha256(inventory.encode()) != TEST_INVENTORY_SHA256:
        findings.append("SoraFS xtask ordered test-name/attribute inventory drifted")
    if _sha256(assertion_inventory.encode()) != ASSERTION_INVENTORY_SHA256:
        findings.append("SoraFS xtask per-test assertion inventory drifted")
    if sum(row[2] for row in tests) != ASSERTION_MACROS:
        findings.append("SoraFS xtask assertion-macro total drifted")
    if sum(row[3] for row in tests) != EXPECT_OR_UNWRAP_CALLS:
        findings.append("SoraFS xtask expect/unwrap total drifted")

    postimage_rows = [row for row in tests if row[0] == POSTIMAGE_TEST_NAME]
    if postimage_rows != [POSTIMAGE_TEST_ROW]:
        findings.append("gateway redirect postimage test evidence drifted")
    accepted_tests = [row for row in tests if row[0] != POSTIMAGE_TEST_NAME]
    accepted_inventory = "".join(
        f"{name}\t{attributes}\n"
        for name, attributes, _, _ in accepted_tests
    )
    accepted_assertions = "".join(
        f"{name}\t{assertions}\t{wrappers}\n"
        for name, _, assertions, wrappers in accepted_tests
    )
    if (
        len(accepted_tests) != ACCEPTED_CANDIDATE_TEST_COUNT
        or _sha256(accepted_inventory.encode())
        != ACCEPTED_CANDIDATE_TEST_INVENTORY_SHA256
    ):
        findings.append("accepted 88-test name/attribute inventory drifted")
    if (
        _sha256(accepted_assertions.encode())
        != ACCEPTED_CANDIDATE_ASSERTION_INVENTORY_SHA256
    ):
        findings.append("accepted 88-test assertion inventory drifted")

    functions = FUNCTION_PATTERN.findall(source)
    function_counts = Counter(functions)
    duplicates = Counter({name: count for name, count in function_counts.items() if count > 1})
    function_inventory = "".join(f"{name}\n" for name in sorted(functions))
    if len(functions) != FUNCTION_COUNT or len(function_counts) != UNIQUE_FUNCTION_COUNT:
        findings.append("SoraFS xtask function-definition inventory drifted")
    if _sha256(function_inventory.encode()) != FUNCTION_NAME_MULTISET_SHA256:
        findings.append("SoraFS xtask function-name multiset SHA-256 drifted")
    if duplicates != EXPECTED_DUPLICATE_FUNCTIONS:
        findings.append(f"SoraFS xtask duplicate function names drifted: {duplicates}")
    accepted_functions = list(functions)
    try:
        accepted_functions.remove(POSTIMAGE_TEST_NAME)
    except ValueError:
        findings.append("postimage test function is missing from the function inventory")
    accepted_function_counts = Counter(accepted_functions)
    accepted_function_inventory = "".join(
        f"{name}\n" for name in sorted(accepted_functions)
    )
    if (
        len(accepted_functions) != ACCEPTED_CANDIDATE_FUNCTION_COUNT
        or len(accepted_function_counts) != ACCEPTED_CANDIDATE_UNIQUE_FUNCTION_COUNT
        or _sha256(accepted_function_inventory.encode())
        != ACCEPTED_CANDIDATE_FUNCTION_NAME_MULTISET_SHA256
    ):
        findings.append("accepted candidate function-definition inventory drifted")

    tranches = ledger.get("tranches") if isinstance(ledger, dict) else None
    entries = (
        [
            item
            for item in tranches
            if isinstance(item, dict) and item.get("id") == LEDGER_ID
        ]
        if isinstance(tranches, list)
        else []
    )
    if len(entries) != 1:
        findings.append(
            f"source-reduction ledger must contain exactly one {LEDGER_ID} entry"
        )
    else:
        entry = entries[0]
        expected_scalars = {
            "assertion_inventory_sha256": ASSERTION_INVENTORY_SHA256,
            "closing_rust_lines": CLOSING_RUST_LINES,
            "closing_source_sha256": CLOSING_SOURCE_SHA256,
            "gross_deletion": GROSS_DELETED_RUST_LINES,
            "logical_test_count": TEST_COUNT,
            "net_reduction": NET_RUST_LINE_REDUCTION,
            "opening_revision": OPENING_REVISION,
            "opening_rust_lines": OPENING_RUST_LINES,
            "opening_source_sha256": OPENING_SOURCE_SHA256,
            "replacement_rust_lines": REPLACEMENT_RUST_LINES,
            "test_inventory_sha256": TEST_INVENTORY_SHA256,
        }
        if any(entry.get(key) != value for key, value in expected_scalars.items()):
            findings.append("source-reduction ledger current postimage metrics drifted")
        if entry.get("accepted_candidate") != LEDGER_ACCEPTED_CANDIDATE:
            findings.append("source-reduction ledger accepted-candidate evidence drifted")
        if entry.get("postimage") != LEDGER_POSTIMAGE:
            findings.append("source-reduction ledger postimage provenance drifted")
    return findings


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root", type=Path, default=Path(__file__).resolve().parents[1])
    args = parser.parse_args()
    findings = check(args.root)
    if findings:
        for finding in findings:
            print(f"xtask-sorafs-consolidation: {finding}", file=sys.stderr)
        return 1
    print(
        "xtask-sorafs-consolidation: ok "
        f"(tests={TEST_COUNT}, asset_bytes={ASSET_BYTES}, net_rust_lines=-{NET_RUST_LINE_REDUCTION})"
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
