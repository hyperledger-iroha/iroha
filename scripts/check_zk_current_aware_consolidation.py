#!/usr/bin/env python3
"""Verify the current-aware core ZK consolidation and its fixed preimages."""

from __future__ import annotations

import argparse
import csv
import hashlib
import re
import subprocess
import sys
from collections import Counter
from pathlib import Path


OPENING_REVISION = "1db922ca891cf0f1ec8c8487b0975bc6a875c141"
DONOR_BASE_REVISION = "d130c985b46ff8beb99c20b25b36bbdeb506e4c9"
SOURCE = Path("crates/iroha_core/src/zk.rs")
INVENTORY = Path("ci/zk_current_aware_consolidation.v1.tsv")

OPENING_LINES = 16_107
OPENING_SHA256 = "687c8d7a780becc9ff9e0eb2ec80562b5ff343c5f429e3542a260c6d2b201b23"
DONOR_BASE_LINES = 15_994
DONOR_BASE_SHA256 = "9e0c7f7c6da1bee37f3eb4a5a3a126a08ec490cd434f82239beb28148d710cfb"
CLOSING_LINES = 14_710
CLOSING_SHA256 = "880a75a686c1386dcf9079121d384bbc2e51199505cd3fdf8752d4d9a32d0e2a"
GROSS_DELETION = 2_793
REPLACEMENT_RUST_LINES = 1_396
NET_REDUCTION = 1_397

INVENTORY_LINES = 82
INVENTORY_BYTES = 26_433
INVENTORY_SHA256 = "dd3313ec3009d34e2018ae7f1bbd24540d2c4af603552b7d2f662eb0c14c1f31"
INVENTORY_DATA_SHA256 = "89b748f8a14b12c65fb85d78a956e48e9d40f61792cf19352aeb375ea526833f"
CHANGED_FUNCTION_COUNT = 80
CHANGED_TEST_COUNT = 51

TEST_COUNT = 115
TEST_SHA256 = "97dc16761810e865873e223385f248fee1e5a12ac078a56ce351dca351b79639"
OPENING_FUNCTION_COUNT = 431
CLOSING_FUNCTION_COUNT = 461
CLOSING_FUNCTION_SHA256 = "a973179eb8446e0c879426c12346a47b20edecfa6275062b12bedfde1ca4d1b3"
PUBLIC_DECLARATION_COUNT = 170
PUBLIC_DECLARATION_SHA256 = "0487ec02429fde5c3ba16e60578f9be212eae7aa59a46c49a95a15c69ef67097"

INVENTORY_COLUMNS = (
    "sequence",
    "kind",
    "scope",
    "function",
    "opening_body_start",
    "opening_body_end",
    "base_body_start",
    "base_body_end",
    "closing_body_start",
    "closing_body_end",
    "opening_body_sha256",
    "closing_body_sha256",
    "signature_sha256",
    "opening_body_lines",
    "closing_body_lines",
)

HELPERS = (
    "assign_known_pasta_advice",
    "assign_indexed_pasta_advice",
    "assign_anon_transfer_inputs",
    "assign_additive_path_witnesses",
    "allocate_anon_transfer_columns",
    "configure_anon_transfer_commit_merkle_gate",
    "constrain_pasta_cells_equal",
    "resolve_cached_key",
    "pow5",
    "path_hash",
    "commitment_hash",
    "stark_verifies",
    "consensus_stark_vk_payload",
    "consensus_stark_vk_box",
    "stark_hash_for_backend",
    "stark_circuit_aliases",
    "assert_generic_stark_prover_rejects_aliases",
    "assert_generic_stark_verifier_rejects_aliases",
    "assert_guardrail_rejects",
    "guardrail_proof",
    "stark_guardrail_wrapper",
    "stark_guardrail_envelope",
    "configure_public_binding",
    "mutate_preverify_stark_wrapper",
    "assert_rejected_without_poison",
    "assert_circuit_mismatch_without_poison",
    "assert_reserved_stark_aliases_without_poison",
    "assert_unsupported_without_poison",
    "pv_bound",
    "pv_standard",
)

CURRENT_ONLY_MARKERS = (
    ("record_preparation_rejects_oversized_off_ledger_declaration", 1),
    ("halo2_preparation_rejects_oversized_container_before_backend_decode", 1),
    ("halo2_preparation_rejects_oversized_declared_tlv_from_tiny_container", 1),
    ("stark_preparation_rejects_oversized_declared_string_from_tiny_container", 1),
    ("validate_and_prepare_verifying_key_material_v1", 7),
    ("declared verifying-key length exceeds the {max_payload_bytes}-byte backend limit", 1),
)

TEST_ITEM_PATTERN = re.compile(
    r"((?:^[ \t]*#\s*\[[^\n]*\][ \t]*\n)+)"
    r"[ \t]*(?:pub(?:\([^)]*\))?[ \t]+)?(?:async[ \t]+)?"
    r"fn[ \t]+([A-Za-z_][A-Za-z0-9_]*)",
    re.M,
)
TEST_ATTRIBUTE_PATTERN = re.compile(r"#\[(?:(?:tokio|test_log)::)?test(?:\(|\])")
FUNCTION_PATTERN = re.compile(
    r"^[ \t]*(?:pub(?:\([^)]*\))?[ \t]+)?(?:const[ \t]+)?(?:async[ \t]+)?"
    r"fn[ \t]+([A-Za-z_][A-Za-z0-9_]*)",
    re.M,
)
PUBLIC_PATTERN = re.compile(
    r"^[ \t]*pub(?:\([^)]*\))?[ \t]+(?:(?:const|async)[ \t]+)*"
    r"(fn|struct|enum|trait|type|const|static|mod)[ \t]+([A-Za-z_][A-Za-z0-9_]*)",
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
        findings.append(f"missing or non-regular input: {relative}")
        return None
    try:
        path.resolve(strict=True).relative_to(root)
    except ValueError:
        findings.append(f"input escapes repository root: {relative}")
        return None
    return path.read_bytes()


def _revision(root: Path, revision: str, findings: list[str]) -> bytes | None:
    try:
        return subprocess.run(
            ["git", "show", f"{revision}:{SOURCE}"],
            cwd=root,
            check=True,
            capture_output=True,
        ).stdout
    except (OSError, subprocess.CalledProcessError) as error:
        findings.append(f"cannot read {revision}:{SOURCE}: {error}")
        return None


def _tests(source: str) -> list[tuple[str, str]]:
    rows = []
    for match in TEST_ITEM_PATTERN.finditer(source):
        attributes = "".join(
            re.sub(r"\s+", "", line) for line in match.group(1).splitlines()
        )
        if TEST_ATTRIBUTE_PATTERN.search(attributes):
            rows.append((match.group(2), attributes))
    return rows


def _row_hash(rows: list[tuple[str, ...]]) -> str:
    return _sha256("".join("\t".join(row) + "\n" for row in rows).encode())


def _parse_inventory(payload: bytes, findings: list[str]) -> list[dict[str, str]]:
    try:
        lines = payload.decode("utf-8").splitlines()
    except UnicodeDecodeError as error:
        findings.append(f"inventory is not UTF-8: {error}")
        return []
    expected_comment = (
        f"# schema=1 opening_revision={OPENING_REVISION} "
        f"donor_base={DONOR_BASE_REVISION}"
    )
    if not lines or lines[0] != expected_comment:
        findings.append("inventory provenance header drifted")
        return []
    reader = csv.DictReader(lines[1:], delimiter="\t")
    if tuple(reader.fieldnames or ()) != INVENTORY_COLUMNS:
        findings.append("inventory column schema drifted")
        return []
    rows = list(reader)
    data = "".join("\t".join(row[column] for column in INVENTORY_COLUMNS) + "\n" for row in rows)
    if _sha256(data.encode()) != INVENTORY_DATA_SHA256:
        findings.append("inventory row/order digest drifted")
    return rows


def _verify_body_inventory(
    rows: list[dict[str, str]],
    opening: bytes,
    base: bytes,
    closing: bytes,
    closing_tests: set[str],
    findings: list[str],
) -> None:
    if len(rows) != CHANGED_FUNCTION_COUNT:
        findings.append("changed-function inventory count drifted")
    if sum(row.get("kind") == "test" for row in rows) != CHANGED_TEST_COUNT:
        findings.append("changed logical-test inventory count drifted")
    for expected_sequence, row in enumerate(rows, 1):
        label = f"{row.get('scope', '?')}::{row.get('function', '?')}"
        try:
            if int(row["sequence"]) != expected_sequence:
                findings.append(f"changed-function sequence drifted: {label}")
            offsets = {
                key: int(row[key])
                for key in (
                    "opening_body_start",
                    "opening_body_end",
                    "base_body_start",
                    "base_body_end",
                    "closing_body_start",
                    "closing_body_end",
                    "opening_body_lines",
                    "closing_body_lines",
                )
            }
        except (KeyError, TypeError, ValueError):
            findings.append(f"invalid changed-function offsets: {label}")
            continue
        spans = (
            ("opening", opening, offsets["opening_body_start"], offsets["opening_body_end"]),
            ("base", base, offsets["base_body_start"], offsets["base_body_end"]),
            ("closing", closing, offsets["closing_body_start"], offsets["closing_body_end"]),
        )
        sliced: dict[str, bytes] = {}
        invalid = False
        for owner, source, start, end in spans:
            if start < 0 or end <= start or end > len(source):
                findings.append(f"invalid {owner} body span: {label}")
                invalid = True
                break
            sliced[owner] = source[start:end]
            name = row.get("function", "").encode()
            signature_window = source[max(0, start - 4_096) : start]
            if not re.search(rb"\bfn\s+" + re.escape(name) + rb"\s*(?:<|\()", signature_window):
                findings.append(f"body span is not preceded by its function: {label}/{owner}")
        if invalid:
            continue
        if sliced["opening"] != sliced["base"]:
            findings.append(f"selected opening body did not equal donor base: {label}")
        if _sha256(sliced["opening"]) != row.get("opening_body_sha256"):
            findings.append(f"opening body digest drifted: {label}")
        if _sha256(sliced["closing"]) != row.get("closing_body_sha256"):
            findings.append(f"closing body digest drifted: {label}")
        if len(sliced["opening"].splitlines()) != offsets["opening_body_lines"]:
            findings.append(f"opening body line count drifted: {label}")
        if len(sliced["closing"].splitlines()) != offsets["closing_body_lines"]:
            findings.append(f"closing body line count drifted: {label}")
        for digest_key in ("signature_sha256", "opening_body_sha256", "closing_body_sha256"):
            if not re.fullmatch(r"[0-9a-f]{64}", row.get(digest_key, "")):
                findings.append(f"invalid {digest_key}: {label}")
        if row.get("kind") not in {"production", "test"}:
            findings.append(f"invalid changed-function kind: {label}")
        if row.get("kind") == "test" and row.get("function") not in closing_tests:
            findings.append(f"changed logical test lost its stable wrapper: {label}")


def check(root: Path) -> list[str]:
    """Return every ZK consolidation contract violation under ``root``."""

    root = root.resolve(strict=True)
    findings: list[str] = []
    if OPENING_LINES - GROSS_DELETION + REPLACEMENT_RUST_LINES != CLOSING_LINES:
        findings.append("opening/gross/replacement/closing accounting drifted")
    if GROSS_DELETION - REPLACEMENT_RUST_LINES != NET_REDUCTION:
        findings.append("gross/replacement/net accounting drifted")

    closing = _read(root, SOURCE, findings)
    inventory = _read(root, INVENTORY, findings)
    opening = _revision(root, OPENING_REVISION, findings)
    base = _revision(root, DONOR_BASE_REVISION, findings)
    if closing is None or inventory is None or opening is None or base is None:
        return findings

    identities = (
        ("opening", opening, OPENING_LINES, OPENING_SHA256),
        ("donor base", base, DONOR_BASE_LINES, DONOR_BASE_SHA256),
        ("closing", closing, CLOSING_LINES, CLOSING_SHA256),
        ("inventory", inventory, INVENTORY_LINES, INVENTORY_SHA256),
    )
    for label, payload, lines, digest in identities:
        if len(payload.splitlines()) != lines or _sha256(payload) != digest:
            findings.append(f"{label} identity drifted")
    if len(inventory) != INVENTORY_BYTES:
        findings.append("inventory byte length drifted")

    try:
        opening_source = opening.decode("utf-8")
        closing_source = closing.decode("utf-8")
    except UnicodeDecodeError as error:
        findings.append(f"ZK source is not UTF-8: {error}")
        return findings

    opening_tests = _tests(opening_source)
    closing_tests = _tests(closing_source)
    if opening_tests != closing_tests:
        findings.append("opening and closing ordered test name/attribute inventories differ")
    if (
        len(closing_tests) != TEST_COUNT
        or len({name for name, _ in closing_tests}) != TEST_COUNT
        or _row_hash(closing_tests) != TEST_SHA256
    ):
        findings.append("closing ordered test name/attribute inventory drifted")

    opening_functions = FUNCTION_PATTERN.findall(opening_source)
    closing_functions = FUNCTION_PATTERN.findall(closing_source)
    if len(opening_functions) != OPENING_FUNCTION_COUNT:
        findings.append("opening function inventory drifted")
    if Counter(opening_functions) - Counter(closing_functions):
        findings.append("an opening function definition was removed")
    if (
        len(closing_functions) != CLOSING_FUNCTION_COUNT
        or _sha256("".join(name + "\n" for name in closing_functions).encode())
        != CLOSING_FUNCTION_SHA256
    ):
        findings.append("closing function inventory drifted")

    opening_public = PUBLIC_PATTERN.findall(opening_source)
    closing_public = PUBLIC_PATTERN.findall(closing_source)
    if opening_public != closing_public:
        findings.append("public declaration inventory drifted")
    if (
        len(closing_public) != PUBLIC_DECLARATION_COUNT
        or _row_hash(closing_public) != PUBLIC_DECLARATION_SHA256
    ):
        findings.append("closing public declaration contract drifted")

    rows = _parse_inventory(inventory, findings)
    _verify_body_inventory(
        rows,
        opening,
        base,
        closing,
        {name for name, _ in closing_tests},
        findings,
    )

    for helper in HELPERS:
        definition = re.compile(rf"\bfn\s+{re.escape(helper)}\s*(?:<|\()")
        opening_definitions = len(definition.findall(opening_source))
        closing_definitions = len(definition.findall(closing_source))
        if closing_definitions != opening_definitions + 1:
            findings.append(f"helper definition delta drifted: {helper}")
        if len(re.findall(rf"\b{re.escape(helper)}\b", closing_source)) <= closing_definitions:
            findings.append(f"helper has no consumer: {helper}")
    if closing_source.count("macro_rules! synthesize_anon_transfer") != 1:
        findings.append("anonymous-transfer synthesis macro definition drifted")
    if closing_source.count("synthesize_anon_transfer!") != 1:
        findings.append("anonymous-transfer synthesis macro consumer inventory drifted")
    for marker, expected_count in CURRENT_ONLY_MARKERS:
        if closing_source.count(marker) != expected_count:
            findings.append(f"current-only behavior marker drifted: {marker}")
    return findings


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root", type=Path, default=Path(__file__).resolve().parents[1])
    args = parser.parse_args()
    findings = check(args.root)
    if findings:
        for finding in findings:
            print(f"zk-current-aware-consolidation: {finding}", file=sys.stderr)
        return 1
    print(
        "zk-current-aware-consolidation: ok "
        f"(functions={CHANGED_FUNCTION_COUNT}, logical_tests={TEST_COUNT}, "
        f"net_rust_lines=-{NET_REDUCTION})"
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
