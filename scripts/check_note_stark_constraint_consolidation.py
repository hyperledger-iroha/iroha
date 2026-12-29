#!/usr/bin/env python3
"""Verify the current-derived proof-managed-note STARK constraint consolidation."""

from __future__ import annotations

import argparse
import hashlib
import re
import subprocess
import sys
from pathlib import Path


OPENING_REVISION = "1db922ca891cf0f1ec8c8487b0975bc6a875c141"
SHARED = Path(
    "crates/iroha_core/src/privacy_engines/proof_managed_note_stark.rs"
)
PROFILES = (
    (
        Path("crates/iroha_core/src/privacy_engines/ivm_private_note/stark.rs"),
        "PRIVATE_NOTE_",
        "private_note_profile_constraint_residues_inner_v1",
        "SCRATCH_VM_DIFFERENCE_BITS_OFFSET",
        2_532,
        1_513,
        "b81b40dc0770e998574e04e46688b9f752807351665089c12f42d6410d7b891d",
        "f657b16b91780e23ed74e4770c56b9a955e2e524046e67fabb3805108fe69c7c",
        7,
    ),
    (
        Path("crates/iroha_core/src/privacy_engines/pq_masp/stark.rs"),
        "PQ_MASP_",
        "pq_masp_profile_constraint_residues_inner_v1",
        "SCRATCH_DISTINCT_RIGHT_BITS_OFFSET",
        2_434,
        1_417,
        "fa7ee15cbcd1d8a6c2e97020b90ffd5e95014f22722bc4d96da29ce69703cb1e",
        "df34647aee68f872b7767dd518a48ffadb964c80d1ecf02dd05589e9a9de2707",
        10,
    ),
)
SHARED_OPENING_LINES = 3_216
SHARED_CLOSING_LINES = 4_282
SHARED_OPENING_SHA256 = (
    "cabfbd316c8d8b2bb831c3e35d9f0079934c5a55408215112aa62a7b59a1259b"
)
SHARED_CLOSING_SHA256 = (
    "acfa7d186dfef0f50345f5f00ba99c07a33fc76730d95a778a36c4675386c8e2"
)
OPENING_RUST_LINES = 8_182
CLOSING_RUST_LINES = 7_212
GROSS_DELETION = 2_060
REPLACEMENT_RUST_LINES = 1_090
NET_REDUCTION = 970

TEST_PATTERN = re.compile(
    r"((?:^[ \t]*#\s*\[[^\n]*\][ \t]*\n)+)"
    r"[ \t]*(?:pub(?:\([^)]*\))?[ \t]+)?(?:async[ \t]+)?"
    r"fn[ \t]+([A-Za-z_][A-Za-z0-9_]*)",
    re.M,
)
TEST_ATTRIBUTE_PATTERN = re.compile(r"#\[(?:(?:tokio|test_log)::)?test(?:\(|\])")
PUBLIC_PATTERN = re.compile(
    r"^[ \t]*(?:pub(?:\([^)]*\))?[ \t]+)(?:async[ \t]+)?"
    r"(?:fn|struct|enum|trait|type|const|static)[ \t]+([A-Za-z_][A-Za-z0-9_]*)",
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


def _opening(root: Path, relative: Path, findings: list[str]) -> str | None:
    try:
        return subprocess.run(
            ["git", "show", f"{OPENING_REVISION}:{relative}"],
            cwd=root,
            check=True,
            capture_output=True,
            text=True,
        ).stdout
    except (OSError, subprocess.CalledProcessError) as error:
        findings.append(f"cannot read opening source {relative}: {error}")
        return None


def _tests(source: str) -> list[tuple[str, str]]:
    rows = []
    for match in TEST_PATTERN.finditer(source):
        attrs = "".join(re.sub(r"\s+", "", line) for line in match.group(1).splitlines())
        if TEST_ATTRIBUTE_PATTERN.search(attrs):
            rows.append((match.group(2), attrs))
    return rows


def _macro_body(source: str) -> str | None:
    marker = "macro_rules! define_note_profile_constraint_residues_v1"
    start = source.find(marker)
    if start < 0:
        return None
    body_start = source.find("    ) => {\n", start)
    end_marker = "\n    };\n}\n\npub(crate) use define_note_profile_constraint_residues_v1;"
    body_end = source.find(end_marker, body_start)
    if body_start < 0 or body_end < 0:
        return None
    body = source[body_start + len("    ) => {\n") : body_end]
    return "\n".join(
        line[8:] if line.startswith("        ") else line for line in body.splitlines()
    )


def _opening_constraint_body(source: str) -> str | None:
    start = source.find("fn boolean(value: F) -> F {")
    end = source.find(
        "/// Statement-and-consensus-binding adapter used by both prover and verifier.",
        start,
    )
    if start < 0 or end < 0:
        return None
    return source[start:end].rstrip()


def _rustfmt(source: str, findings: list[str], owner: Path) -> bytes | None:
    """Return edition-2024 rustfmt output for one complete function sequence."""

    try:
        result = subprocess.run(
            ["rustfmt", "--edition", "2024", "--emit", "stdout"],
            input=source,
            check=True,
            capture_output=True,
            text=True,
        )
    except (OSError, subprocess.CalledProcessError) as error:
        findings.append(f"cannot rustfmt expanded constraint body ({owner}): {error}")
        return None
    return result.stdout.encode()


def check(root: Path) -> list[str]:
    """Return every consolidation contract violation under root."""

    root = root.resolve(strict=True)
    findings: list[str] = []
    if OPENING_RUST_LINES - GROSS_DELETION + REPLACEMENT_RUST_LINES != CLOSING_RUST_LINES:
        findings.append("opening/gross/replacement/closing accounting drifted")
    if GROSS_DELETION - REPLACEMENT_RUST_LINES != NET_REDUCTION:
        findings.append("gross/replacement/net accounting drifted")

    shared_payload = _read(root, SHARED, findings)
    shared_opening = _opening(root, SHARED, findings)
    if shared_payload is None or shared_opening is None:
        return findings
    if len(shared_payload.splitlines()) != SHARED_CLOSING_LINES:
        findings.append("shared closing line count drifted")
    if _sha256(shared_payload) != SHARED_CLOSING_SHA256:
        findings.append("shared closing SHA-256 drifted")
    if len(shared_opening.splitlines()) != SHARED_OPENING_LINES:
        findings.append("shared opening line count drifted")
    if _sha256(shared_opening.encode()) != SHARED_OPENING_SHA256:
        findings.append("shared opening SHA-256 drifted")
    shared_source = shared_payload.decode()
    body = _macro_body(shared_source)
    if body is None:
        findings.append("shared constraint macro body is missing")
        return findings
    if _tests(shared_opening) != _tests(shared_source):
        findings.append("shared ordered test name/attribute inventory drifted")
    if PUBLIC_PATTERN.findall(shared_opening) != PUBLIC_PATTERN.findall(shared_source):
        findings.append("shared public declaration inventory drifted")

    opening_total = SHARED_OPENING_LINES
    closing_total = SHARED_CLOSING_LINES
    for (
        relative,
        prefix,
        constraint_fn,
        distinct_offset,
        opening_lines,
        closing_lines,
        opening_hash,
        closing_hash,
        test_count,
    ) in PROFILES:
        payload = _read(root, relative, findings)
        opening = _opening(root, relative, findings)
        if payload is None or opening is None:
            continue
        source = payload.decode()
        if len(payload.splitlines()) != closing_lines or _sha256(payload) != closing_hash:
            findings.append(f"closing identity drifted: {relative}")
        if len(opening.splitlines()) != opening_lines or _sha256(opening.encode()) != opening_hash:
            findings.append(f"opening identity drifted: {relative}")
        if len(_tests(opening)) != test_count or _tests(opening) != _tests(source):
            findings.append(f"ordered test name/attribute inventory drifted: {relative}")
        if PUBLIC_PATTERN.findall(opening) != PUBLIC_PATTERN.findall(source):
            findings.append(f"public declaration inventory drifted: {relative}")
        expected = _opening_constraint_body(opening)
        if expected is None:
            findings.append(f"opening constraint body is missing: {relative}")
        else:
            expanded = body
            for old, new in (
                ("$constraint_fn", constraint_fn),
                ("$base_width", prefix + "BASE_WIDTH_V1"),
                ("$copy_width", prefix + "COPY_WIDTH_V1"),
                ("$profile_aux_width", prefix + "PROFILE_AUX_WIDTH_V1"),
                ("$profile_fixed_width", prefix + "PROFILE_FIXED_WIDTH_V1"),
                ("$sha_bits_per_group", prefix + "SHA_BITS_PER_GROUP_V1"),
                ("$sha_bit_columns", prefix + "SHA_BIT_COLUMNS_V1"),
                ("$sha_schedule_words", prefix + "SHA_SCHEDULE_WORDS_V1"),
                ("$sha_state_words", prefix + "SHA_STATE_WORDS_V1"),
                ("$distinct_right_bits_offset", distinct_offset),
            ):
                expanded = expanded.replace(old, new)
            expected_formatted = _rustfmt(expected, findings, relative)
            expanded_formatted = _rustfmt(expanded, findings, relative)
            if expected_formatted != expanded_formatted:
                findings.append(f"expanded current constraint body drifted: {relative}")
        if source.count("define_note_profile_constraint_residues_v1!(") != 1:
            findings.append(f"profile must consume the macro exactly once: {relative}")
        opening_total += opening_lines
        closing_total += closing_lines
    if opening_total != OPENING_RUST_LINES or closing_total != CLOSING_RUST_LINES:
        findings.append("aggregate Rust-line accounting drifted")
    return findings


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root", type=Path, default=Path(__file__).resolve().parents[1])
    args = parser.parse_args()
    findings = check(args.root)
    if findings:
        for finding in findings:
            print(f"note-stark-constraints: {finding}", file=sys.stderr)
        return 1
    print(
        "note-stark-constraints: ok "
        f"(profiles={len(PROFILES)}, tests=30, net_rust_lines=-{NET_REDUCTION})"
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
