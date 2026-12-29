#!/usr/bin/env python3
"""Verify the current-aware Sumeragi v2 core test-helper consolidation."""

from __future__ import annotations

import argparse
import hashlib
import re
import subprocess
import sys
from pathlib import Path


OPENING_REVISION = "1db922ca891cf0f1ec8c8487b0975bc6a875c141"
SOURCE = Path("crates/iroha_core/src/sumeragi/v2_core/tests.rs")
CURRENT_ONLY_COMPANION = Path(
    "crates/iroha_core/src/sumeragi/v2_core/tests/"
    "committee_fallback_and_retransmit.rs"
)
OPENING_LINES = 7_896
CLOSING_LINES = 6_659
GROSS_DELETION = 2_368
REPLACEMENT_LINES = 1_131
NET_REDUCTION = 1_237
OPENING_SHA256 = (
    "aa835d4861bea9d522a3b757adbeb25d805a36a6aab096a11fbd2e7b15768a53"
)
CLOSING_SHA256 = (
    "796e99c9372b38887f92e0ff5818d050a35775fdb2643c667697251291ad7020"
)
TEST_COUNT = 92
TEST_INVENTORY_SHA256 = (
    "a1d59304d62ccfc9ad7322d15e4e57651fbf97795ec4e5e08d88fbcaaf494128"
)
OPENING_FUNCTION_COUNT = 110
CLOSING_FUNCTION_COUNT = 139
CLOSING_FUNCTION_INVENTORY_SHA256 = (
    "f7b92f6c0bbc32e3eda90085ca5ea34deb1390459a108406e9158286e73b1487"
)
COMPANION_LINES = 599
COMPANION_SHA256 = (
    "4247c8e6377473b1e5e899eabf2f449a6358fd4fb898b132f2ab722169dee383"
)
HELPERS = (
    "advance_current_body_to_validation",
    "assert_decision_retransmit",
    "assert_ignored_event_preserves_reducer",
    "assert_locked_reference",
    "assert_resume_signs_vote",
    "assert_superseded_commit_retransmit",
    "assert_timeout_certificate_preserves_lock",
    "complete_commit_quorum",
    "decision_certificate",
    "persist_local_timeout",
    "persist_quorum_certificate",
    "persist_timeout_certificate",
    "persisted_entry",
    "recover_reducer",
    "replay_durable_state",
    "retained_high_successor_fixture",
    "signed_timeout_vote",
    "signed_vote",
    "step_body_available",
    "step_proposal",
    "step_quorum_certificate",
    "step_retransmit",
    "step_signature",
    "step_timeout_certificate",
    "step_timeout_vote",
    "step_validation",
    "step_validation_at",
    "step_vote",
    "wal",
)
CURRENT_ONLY_MARKERS = (
    ("NetworkId::repeat(0x51)", 4),
    ('include!("tests/committee_fallback_and_retransmit.rs");', 1),
    ("HeightContextError::VotingPowerNotOne", 1),
    ("fn quorum_forming_local_timeout_broadcasts_only_durable_certificate()", 1),
    ("equal-vote quorum must form a grouped timeout certificate", 1),
)
TEST_ITEM_PATTERN = re.compile(
    r"((?:^[ \t]*#\s*\[[^\n]*\][ \t]*\n)+)"
    r"[ \t]*(?:pub(?:\([^)]*\))?[ \t]+)?(?:async[ \t]+)?"
    r"fn[ \t]+([A-Za-z_][A-Za-z0-9_]*)",
    re.M,
)
TEST_ATTRIBUTE_PATTERN = re.compile(r"#\[(?:(?:tokio|test_log)::)?test(?:\(|\])")
FUNCTION_PATTERN = re.compile(
    r"^[ \t]*(?:pub(?:\([^)]*\))?[ \t]+)?(?:async[ \t]+)?"
    r"fn[ \t]+([A-Za-z_][A-Za-z0-9_]*)",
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
        findings.append(f"cannot read opening source: {error}")
        return None


def _tests(source: str) -> tuple[int, str]:
    rows = []
    for match in TEST_ITEM_PATTERN.finditer(source):
        attributes = "".join(
            re.sub(r"\s+", "", line) for line in match.group(1).splitlines()
        )
        if TEST_ATTRIBUTE_PATTERN.search(attributes):
            rows.append((match.group(2), attributes))
    payload = "".join(f"{name}\t{attributes}\n" for name, attributes in rows)
    return len(rows), _sha256(payload.encode())


def _functions(source: str) -> list[str]:
    return FUNCTION_PATTERN.findall(source)


def check(root: Path) -> list[str]:
    """Return every Sumeragi v2 core test-consolidation contract violation."""

    root = root.resolve(strict=True)
    findings: list[str] = []
    if OPENING_LINES - GROSS_DELETION + REPLACEMENT_LINES != CLOSING_LINES:
        findings.append("opening/gross/replacement/closing accounting drifted")
    if GROSS_DELETION - REPLACEMENT_LINES != NET_REDUCTION:
        findings.append("gross/replacement/net accounting drifted")
    payload = _read(root, SOURCE, findings)
    opening = _opening(root, findings)
    companion = _read(root, CURRENT_ONLY_COMPANION, findings)
    if payload is None or opening is None or companion is None:
        return findings
    source = payload.decode()
    opening_source = opening.decode()
    if len(payload.splitlines()) != CLOSING_LINES or _sha256(payload) != CLOSING_SHA256:
        findings.append("closing source identity drifted")
    if len(opening.splitlines()) != OPENING_LINES or _sha256(opening) != OPENING_SHA256:
        findings.append("opening source identity drifted")
    if len(companion.splitlines()) != COMPANION_LINES or _sha256(companion) != COMPANION_SHA256:
        findings.append("current-only committee companion identity drifted")
    if _tests(source) != (TEST_COUNT, TEST_INVENTORY_SHA256):
        findings.append("closing ordered test name/attribute inventory drifted")
    if _tests(opening_source) != _tests(source):
        findings.append("opening and closing test inventories differ")
    opening_functions = _functions(opening_source)
    closing_functions = _functions(source)
    if len(opening_functions) != OPENING_FUNCTION_COUNT:
        findings.append("opening function count drifted")
    if len(closing_functions) != CLOSING_FUNCTION_COUNT:
        findings.append("closing function count drifted")
    if any(name not in closing_functions for name in opening_functions):
        findings.append("an opening function definition was removed")
    function_payload = "".join(f"{name}\n" for name in closing_functions)
    if _sha256(function_payload.encode()) != CLOSING_FUNCTION_INVENTORY_SHA256:
        findings.append("closing function inventory drifted")
    for helper in HELPERS:
        if len(re.findall(rf"\bfn\s+{re.escape(helper)}\s*\(", source)) != 1:
            findings.append(f"helper must have one definition: {helper}")
        if len(re.findall(rf"\b{re.escape(helper)}\s*\(", source)) <= 1:
            findings.append(f"helper has no consumer: {helper}")
    for marker, expected_count in CURRENT_ONLY_MARKERS:
        if source.count(marker) != expected_count:
            findings.append(f"current-only marker drifted: {marker}")
    return findings


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root", type=Path, default=Path(__file__).resolve().parents[1])
    args = parser.parse_args()
    findings = check(args.root)
    if findings:
        for finding in findings:
            print(f"sumeragi-v2-core-tests: {finding}", file=sys.stderr)
        return 1
    print(
        "sumeragi-v2-core-tests: ok "
        f"(tests={TEST_COUNT}, helpers={len(HELPERS)}, net_rust_lines=-{NET_REDUCTION})"
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
