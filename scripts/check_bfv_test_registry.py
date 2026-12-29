#!/usr/bin/env python3
"""Verify the versioned BFV release-audit registry and public test inventory."""

from __future__ import annotations

import argparse
import hashlib
import json
import re
import sys
from pathlib import Path
from typing import NamedTuple


TEST_SOURCE = Path("crates/iroha_crypto/src/fhe_bfv/tests.rs")
CASE_FIXTURE = Path(
    "crates/iroha_crypto/src/fhe_bfv/fixtures/release_audit_cases.v1.tsv"
)
TEST_INVENTORY = Path(
    "crates/iroha_crypto/src/fhe_bfv/fixtures/test_inventory.v1.tsv"
)
LOGICAL_INVENTORY = Path(
    "crates/iroha_crypto/src/fhe_bfv/fixtures/logical_case_inventory.v2.tsv"
)
DIAGNOSTIC_EVIDENCE = (
    (
        Path("crates/iroha_crypto/src/fhe_bfv/testdata/admission_diagnostics_v1.tsv"),
        22_753,
        174,
        "5032124491ec01b56d7f45c45e5fb133c826469ac4e29c0729cc9a24cfef63f4",
    ),
    (
        Path("crates/iroha_crypto/src/fhe_bfv/testdata/evidence_diagnostics_v1.tsv"),
        89_516,
        799,
        "d6017b783aecd768f4a2a989dbd1ac4bd94d28f4b61af5264f1c758cbf297358",
    ),
    (
        Path("crates/iroha_crypto/src/fhe_bfv/testdata/package_diagnostics_v1.tsv"),
        53_647,
        481,
        "75e349022e4a19f4a614c9429b3a336e07918260c5fd5174cf8e99890e76d1c1",
    ),
    (
        Path("crates/iroha_crypto/src/fhe_bfv/testdata/witness_diagnostics_v1.tsv"),
        70_750,
        653,
        "22eb134eb9eaf25d8767636ad60d2bdff5092278348be822b3be2fd320588df2",
    ),
)

CASE_HEADER = "iroha-bfv-release-audit-cases-v1\trows=287\tgroups=24"
CASE_BYTES = 62_618
CASE_SHA256 = "2d35bac83dc4d06515778a2aa589cfea20a49400071a687daf60f6c0a01b0548"
CASE_GROUPS = (
    "full_bootstrap_placeholder_text_guard_rejects_separator_variants",
    "release_audit_reviewer_id_rejects_separator_spelled_short_placeholders",
    "release_audit_reviewer_id_rejects_external_review_marker_token_separators",
    "release_audit_external_review_marker_statements_reject_same_statement_duplicates",
    "release_audit_external_review_marker_statements_reject_nonprintable_text",
    "release_audit_external_review_reviewer_labels_reject_case_drift",
    "release_audit_external_review_reviewer_labels_reject_separator_aliases",
    "release_audit_field_index_rejects_separator_alias_label_drift",
    "release_audit_placeholder_scan_prefilter_preserves_marker_detection",
    "release_audit_placeholder_artifact_digest_predicate_matches_known_shapes",
    "release_audit_external_artifact_digest_cache_preserves_inert_diagnostics",
    "release_audit_external_artifact_pair_rejects_full_bootstrap_placeholder_digests",
    "native_payload_inert_digest_predicate_matches_leading_whitespace_delayed_placeholder",
    "release_audit_commitment_fields_reject_standalone_digest_tokens",
    "release_audit_archive_generated_circuit_body_hex_requires_canonical_label_and_value",
    "release_audit_archive_generated_circuit_body_length_requires_exact_decimal",
    "release_audit_archive_governed_artifact_hex_requires_canonical_label_value_and_uniqueness",
    "full_bootstrap_material_placeholder_digest_predicate_matches_separator_obfuscation",
    "release_audit_generated_circuit_body_digest_matches_canonical_body",
    "release_audit_native_payload_digest_rejects_placeholder_before_mismatch",
    "separator_spelled_digest_sentinels",
    "full_bootstrap_release_audit_artifact_byte_builders_emit_canonical_headered_bytes",
    "full_bootstrap_release_audit_external_digests_reject_non_production_body_sentinels",
    "full_bootstrap_release_audit_artifact_digest_fails_fast_on_oversized_inputs",
)
CASE_OPERATIONS = frozenset(
    """artifact_body_delayed artifact_body_nested artifact_digest_blank
    artifact_digest_delayed artifact_digest_delayed_sentinel artifact_digest_header_only
    artifact_digest_nested artifact_digest_oversized_zero artifact_digest_short
    artifact_digest_unheadered artifact_digest_valid artifact_digest_zero audit_digest_body
    audit_digest_delay audit_digest_delay_binary audit_digest_ws_delay
    audit_digest_ws_delay_binary builder builder_blank builder_both builder_canonical
    builder_delayed builder_nested commitment_archive commitment_report external_digest_blank
    external_digest_body external_digest_delayed_nested_ok external_digest_header
    external_digest_raw external_digest_ws_nested external_digest_zero_lengths external_pair
    field_digest field_hex field_length generated_digest_canonical generated_digest_hash
    generated_digest_sha generated_hex generated_length governed_hex marker material_digest_case
    material_digest_internal material_digest_ok material_digest_separator native_digest_binary
    native_digest_body native_digest_delay_binary native_digest_ws_delay
    native_digest_ws_delay_binary native_digest_zero payload_digest_canonical
    payload_digest_hash payload_digest_sha placeholder_binary placeholder_plain prefilter
    reviewer_id reviewer_inputs_ok reviewer_label reviewer_placeholder_both
    separator_digest_sentinel""".split()
)

TEST_HEADER = "iroha-bfv-test-inventory-v1\ttests=245\tfeature_gated=6\tignored=0"
TEST_BYTES = 18_772
TEST_SHA256 = "669d288658312ae5e384e41ac07878b9e919c3b959093b0cfbca302b061696c3"
TEST_NAMES_SHA256 = "d750fee9be5c76eeeb5b6508c2e83e96a65e1f98da0b04ee9c078c9f48d6f024"
LOGICAL_HEADER = (
    "iroha-bfv-logical-case-inventory-v2\tcases=245\t"
    "opening_source_sha256=ec7c155d20f60b0a246d9c3e17ea79e14bd46aae7290787256aad96cbad905d8\t"
    "inventory_sha256=3b2e59543f21c9735a9957399ac0bc9b4c03baad6be2a0424edc0ea550493242\t"
    "names_sha256=2fb7548ec748656089af101057fecba8f880509c41d76614c66bfca05c02be85\t"
    "attrs_sha256=4228d315cb564e1bf9890658b25bbcf8c5c9a76c52840a3625a2492328b22b15\t"
    "bodies_sha256=fbccdd0e129e89fe226bd02fc7c06ef568b38740a237507d291a1e055ec8dfac\t"
    "assertions_sha256=24fe9c458e3b3bfdbe0095f6c511a59ff3180da59d48b9896b4f22285d3b0944"
)
LOGICAL_BYTES = 66_739
LOGICAL_SHA256 = "47ed15ac0bb0dcf8065ee8d0855dcb9b7e7e91243cb52c61f600516ebbd791f0"
LOGICAL_SOURCE_BYTES = 851_990
LOGICAL_SOURCE_LINES = 5_192
LOGICAL_SOURCE_SHA256 = "565d68f663b51d60cb67353237bfcd870d49eac0c7fc5df396d6d23cdaf74cb0"
LOGICAL_OPENING_LINES = 22_369
LOGICAL_NET_REDUCTION = 17_177
TEST_ITEM_PATTERN = re.compile(
    r"(?ms)^((?:\s*#\[[^\]]*\]\s*)+)\s*fn\s+([A-Za-z_][A-Za-z0-9_]*)\s*\("
)
LOGICAL_CASE_PREFIX = re.compile(
    r"(?m)^[ \t]*bfv_logical_case!\("
    r"(?P<attrs>(?:#\[[^\]]*\]\s*)+)sync\s+"
    r"(?P<name>[A-Za-z_][A-Za-z0-9_]*)\s*,\s*"
    r'"(?P<opening_name>[A-Za-z_][A-Za-z0-9_]*)"\s*,\s*'
    r"(?P<ordinal>[0-9]+)\s*,\s*"
    r'"(?P<attr_sha>[0-9a-f]{64})"\s*,\s*'
    r'"(?P<body_sha>[0-9a-f]{64})"\s*,\s*'
    r'"(?P<assertion_sha>[0-9a-f]{64})"\s*,\s*'
    r"(?P<assertion_count>[0-9]+)\s*=>\s*(?P<body>\{)"
)
ASSERTION_PATTERN = re.compile(
    r"\b(?:assert|assert_eq|assert_ne|debug_assert|debug_assert_eq|debug_assert_ne)"
    r"\s*!\s*([({\[])"
)
RAW_STRING_PATTERN = re.compile(r'(?:br|r)(\#*)"')


class TestItem(NamedTuple):
    """One stable Rust test name and its execution contract."""

    name: str
    gate: str
    ignored: bool


class LogicalCase(NamedTuple):
    """One source-bound logical BFV case emitted through the registry macro."""

    ordinal: int
    test: TestItem
    attr_sha: str
    body_sha: str
    assertion_sha: str
    assertion_count: int


def _sha256(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def _quoted_end(source: str, offset: int) -> int | None:
    raw = RAW_STRING_PATTERN.match(source, offset)
    if raw:
        delimiter = '"' + raw.group(1)
        end = source.find(delimiter, raw.end())
        if end < 0:
            raise ValueError("unterminated raw string")
        return end + len(delimiter)
    prefix = 2 if source.startswith(("b\"", "c\""), offset) else 1
    if not (source[offset] == '"' or prefix == 2):
        return None
    cursor = offset + prefix
    while cursor < len(source):
        if source[cursor] == "\\":
            cursor += 2
        elif source[cursor] == '"':
            return cursor + 1
        else:
            cursor += 1
    raise ValueError("unterminated string")


def _char_end(source: str, offset: int) -> int | None:
    quote = offset + 1 if source.startswith("b'", offset) else offset
    if quote >= len(source) or source[quote] != "'":
        return None
    cursor = quote + 1
    while cursor < len(source) and source[cursor] != "\n" and cursor - quote <= 16:
        if source[cursor] == "\\":
            cursor += 2
        elif source[cursor] == "'":
            return cursor + 1
        else:
            cursor += 1
    return None


def _matching_delimiter(source: str, offset: int) -> int:
    opening = source[offset]
    closing = {"{": "}", "(": ")", "[": "]"}[opening]
    depth = 1
    cursor = offset + 1
    while cursor < len(source):
        if source.startswith("//", cursor):
            end = source.find("\n", cursor + 2)
            cursor = len(source) if end < 0 else end + 1
            continue
        if source.startswith("/*", cursor):
            comments = 1
            cursor += 2
            while comments:
                if source.startswith("/*", cursor):
                    comments += 1
                    cursor += 2
                elif source.startswith("*/", cursor):
                    comments -= 1
                    cursor += 2
                else:
                    cursor += 1
            continue
        end = _quoted_end(source, cursor) or _char_end(source, cursor)
        if end is not None:
            cursor = end
            continue
        if source[cursor] == opening:
            depth += 1
        elif source[cursor] == closing:
            depth -= 1
            if depth == 0:
                return cursor
        cursor += 1
    raise ValueError(f"unmatched delimiter at byte {offset}")


def _compact_rust(source: str) -> str:
    output: list[str] = []
    space = False
    cursor = 0
    while cursor < len(source):
        if source[cursor].isspace():
            space = True
            cursor += 1
            continue
        if source.startswith("//", cursor):
            end = source.find("\n", cursor + 2)
            cursor = len(source) if end < 0 else end + 1
            space = True
            continue
        if source.startswith("/*", cursor):
            comments = 1
            cursor += 2
            while comments:
                if source.startswith("/*", cursor):
                    comments += 1
                    cursor += 2
                elif source.startswith("*/", cursor):
                    comments -= 1
                    cursor += 2
                else:
                    cursor += 1
            space = True
            continue
        end = _quoted_end(source, cursor) or _char_end(source, cursor)
        if end is not None:
            if space and output:
                output.append(" ")
            output.append(source[cursor:end])
            space = False
            cursor = end
            continue
        if space and output:
            output.append(" ")
        output.append(source[cursor])
        space = False
        cursor += 1
    return "".join(output).strip()


def _assertions(body: str) -> list[str]:
    rows: list[str] = []
    cursor = 0
    while found := ASSERTION_PATTERN.search(body, cursor):
        opening = found.start(1)
        end = _matching_delimiter(body, opening)
        rows.append(_compact_rust(body[found.start() : end + 1]))
        cursor = end + 1
    return rows


def _test_item(name: str, attrs_source: str, findings: list[str]) -> TestItem:
    attrs = [
        " ".join(value.split())
        for value in re.findall(r"#\[([^\]]*)\]", attrs_source, re.S)
    ]
    gates = [value for value in attrs if value.startswith("cfg(")]
    if not gates:
        gate = "-"
    elif gates == ['cfg(feature = "bfv-accel")']:
        gate = "bfv-accel"
    else:
        gate = "<unsupported>"
        findings.append(f"unsupported test gate for {name}: {gates}")
    return TestItem(
        name=name,
        gate=gate,
        ignored=any(value.startswith("ignore") for value in attrs),
    )


def _parse_source_tests(source: str, findings: list[str]) -> list[TestItem]:
    logical_cases = _parse_logical_cases(source, findings)
    if logical_cases:
        return [case.test for case in logical_cases]
    tests: list[TestItem] = []
    for match in TEST_ITEM_PATTERN.finditer(source):
        attrs = [
            " ".join(value.split())
            for value in re.findall(r"#\[([^\]]*)\]", match.group(1), re.S)
        ]
        if "test" not in attrs:
            continue
        tests.append(_test_item(match.group(2), match.group(1), findings))
    return tests


def _parse_logical_cases(source: str, findings: list[str]) -> list[LogicalCase]:
    cases: list[LogicalCase] = []
    for match in LOGICAL_CASE_PREFIX.finditer(source):
        name = match.group("name")
        opening_name = match.group("opening_name")
        attrs_source = match.group("attrs")
        if opening_name != name:
            findings.append(f"logical-case opening name differs from emitted name: {name}")
        if not re.search(r"#\[test\]", attrs_source):
            findings.append(f"logical-case is missing #[test]: {name}")
        body_start = match.start("body")
        try:
            body_end = _matching_delimiter(source, body_start)
        except ValueError as error:
            findings.append(f"cannot parse logical-case body for {name}: {error}")
            continue
        tail = source[body_end + 1 :]
        if not re.match(r"\s*\);", tail):
            findings.append(f"logical-case invocation is not closed after body: {name}")
        body = source[body_start : body_end + 1]
        assertions = _assertions(body)
        observed_attr_sha = _sha256(_compact_rust(attrs_source).encode("utf-8"))
        observed_body_sha = _sha256(_compact_rust(body).encode("utf-8"))
        observed_assertion_sha = _sha256(
            json.dumps(assertions, separators=(",", ":")).encode("utf-8")
        )
        expected_attr_sha = match.group("attr_sha")
        expected_body_sha = match.group("body_sha")
        expected_assertion_sha = match.group("assertion_sha")
        expected_assertion_count = int(match.group("assertion_count"))
        if observed_attr_sha != expected_attr_sha:
            findings.append(f"logical-case attribute digest drift: {name}")
        if observed_body_sha != expected_body_sha:
            findings.append(f"logical-case body digest drift: {name}")
        if observed_assertion_sha != expected_assertion_sha:
            findings.append(f"logical-case assertion digest drift: {name}")
        if len(assertions) != expected_assertion_count:
            findings.append(f"logical-case assertion count drift: {name}")
        cases.append(
            LogicalCase(
                ordinal=int(match.group("ordinal")),
                test=_test_item(name, attrs_source, findings),
                attr_sha=expected_attr_sha,
                body_sha=expected_body_sha,
                assertion_sha=expected_assertion_sha,
                assertion_count=expected_assertion_count,
            )
        )
    return cases


def _parse_logical_inventory(data: bytes, findings: list[str]) -> list[LogicalCase]:
    try:
        lines = data.decode("utf-8").splitlines()
    except UnicodeDecodeError as error:
        findings.append(f"logical-case inventory is not UTF-8: {error}")
        return []
    if not lines or lines[0] != LOGICAL_HEADER:
        findings.append("logical-case inventory header/version/hash drift")
        return []
    cases: list[LogicalCase] = []
    for expected_ordinal, line in enumerate(lines[1:], 1):
        fields = line.split("\t")
        if len(fields) != 7:
            findings.append(
                f"logical-case inventory row {expected_ordinal} must have seven fields"
            )
            continue
        ordinal, name, mode, attr_sha, body_sha, assertion_sha, assertion_count = fields
        if ordinal != str(expected_ordinal):
            findings.append(f"logical-case inventory ordinal drift at row {expected_ordinal}")
        if mode != "sync":
            findings.append(f"logical-case mode drift at row {expected_ordinal}: {mode}")
        if not all(re.fullmatch(r"[0-9a-f]{64}", value) for value in (attr_sha, body_sha, assertion_sha)):
            findings.append(f"logical-case digest encoding drift at row {expected_ordinal}")
        try:
            count = int(assertion_count)
        except ValueError:
            findings.append(f"logical-case assertion count is not decimal at row {expected_ordinal}")
            count = -1
        cases.append(
            LogicalCase(
                ordinal=expected_ordinal,
                test=TestItem(name=name, gate="-", ignored=False),
                attr_sha=attr_sha,
                body_sha=body_sha,
                assertion_sha=assertion_sha,
                assertion_count=count,
            )
        )
    return cases


def _parse_inventory(data: bytes, findings: list[str]) -> list[TestItem]:
    try:
        lines = data.decode("utf-8").splitlines()
    except UnicodeDecodeError as error:
        findings.append(f"test inventory is not UTF-8: {error}")
        return []
    if not lines or lines[0] != TEST_HEADER:
        findings.append("test inventory header/version/count drift")
        return []
    tests: list[TestItem] = []
    for expected_ordinal, line in enumerate(lines[1:], 1):
        fields = line.split("\t")
        if len(fields) != 4:
            findings.append(f"test inventory row {expected_ordinal} must have four fields")
            continue
        ordinal, name, gate, ignored = fields
        if ordinal != str(expected_ordinal):
            findings.append(f"test inventory ordinal drift at row {expected_ordinal}")
        if gate not in {"-", "bfv-accel"}:
            findings.append(f"unsupported inventory gate at row {expected_ordinal}: {gate}")
        if ignored not in {"true", "false"}:
            findings.append(f"invalid ignored flag at row {expected_ordinal}: {ignored}")
        tests.append(TestItem(name=name, gate=gate, ignored=ignored == "true"))
    return tests


def check(root: Path) -> list[str]:
    """Return all BFV registry/inventory contract violations under ``root``."""

    findings: list[str] = []
    source_path = root / TEST_SOURCE
    case_path = root / CASE_FIXTURE
    inventory_path = root / TEST_INVENTORY
    logical_path = root / LOGICAL_INVENTORY
    required_paths = (source_path, case_path, inventory_path, logical_path) + tuple(
        root / evidence[0] for evidence in DIAGNOSTIC_EVIDENCE
    )
    for path in required_paths:
        if not path.is_file():
            findings.append(f"missing required BFV registry file: {path.relative_to(root)}")
    if findings:
        return findings

    source = source_path.read_text(encoding="utf-8")
    case_data = case_path.read_bytes()
    inventory_data = inventory_path.read_bytes()
    logical_data = logical_path.read_bytes()

    if len(source.encode("utf-8")) != LOGICAL_SOURCE_BYTES:
        findings.append(
            f"BFV logical-registry source bytes changed: "
            f"{len(source.encode('utf-8'))} != {LOGICAL_SOURCE_BYTES}"
        )
    if source.count("\n") != LOGICAL_SOURCE_LINES:
        findings.append(
            f"BFV logical-registry source line count changed: "
            f"{source.count(chr(10))} != {LOGICAL_SOURCE_LINES}"
        )
    if _sha256(source.encode("utf-8")) != LOGICAL_SOURCE_SHA256:
        findings.append("BFV logical-registry source SHA-256 changed")
    if LOGICAL_OPENING_LINES - LOGICAL_SOURCE_LINES != LOGICAL_NET_REDUCTION:
        findings.append("BFV logical-registry reduction accounting is inconsistent")
    if len(logical_data) != LOGICAL_BYTES:
        findings.append(
            f"logical-case inventory bytes changed: {len(logical_data)} != {LOGICAL_BYTES}"
        )
    if _sha256(logical_data) != LOGICAL_SHA256:
        findings.append("logical-case inventory SHA-256 changed")
    logical_inventory = _parse_logical_inventory(logical_data, findings)
    source_logical_cases = _parse_logical_cases(source, findings)
    if len(source_logical_cases) != 245:
        findings.append(
            f"Rust BFV logical-case count must remain 245: {len(source_logical_cases)}"
        )
    logical_signature = lambda case: (
        case.ordinal,
        case.test.name,
        case.attr_sha,
        case.body_sha,
        case.assertion_sha,
        case.assertion_count,
    )
    if [logical_signature(case) for case in source_logical_cases] != [
        logical_signature(case) for case in logical_inventory
    ]:
        findings.append("Rust logical cases differ from the pinned v2 inventory")
    if sum(case.assertion_count for case in source_logical_cases) != 684:
        findings.append("Rust BFV logical assertion count must remain 684")
    logical_include = 'include_str!("fixtures/logical_case_inventory.v2.tsv")'
    if source.count(logical_include) != 1:
        findings.append("logical-case inventory must have exactly one Rust include_str! consumer")

    if len(case_data) != CASE_BYTES:
        findings.append(f"release-audit case bytes changed: {len(case_data)} != {CASE_BYTES}")
    if _sha256(case_data) != CASE_SHA256:
        findings.append("release-audit case SHA-256 changed")
    try:
        case_lines = case_data.decode("utf-8").splitlines()
    except UnicodeDecodeError as error:
        findings.append(f"release-audit cases are not UTF-8: {error}")
        case_lines = []
    if not case_lines or case_lines[0] != CASE_HEADER:
        findings.append("release-audit case header/version/count drift")
    observed_groups: list[str] = []
    observed_operations: set[str] = set()
    for expected_ordinal, line in enumerate(case_lines[1:], 1):
        fields = line.split("\t")
        if len(fields) != 8:
            findings.append(f"release-audit case row {expected_ordinal} must have eight fields")
            continue
        ordinal, group, operation, _kind, _expected, payload, auxiliary, _number = fields
        if ordinal != str(expected_ordinal):
            findings.append(f"release-audit stable ID drift at row {expected_ordinal}")
        if not observed_groups or observed_groups[-1] != group:
            observed_groups.append(group)
        observed_operations.add(operation)
        for label, encoded in (("payload", payload), ("auxiliary", auxiliary)):
            if encoded == "-":
                continue
            if not re.fullmatch(r"(?:[0-9a-f]{2})*", encoded):
                findings.append(
                    f"release-audit {label} is not canonical lowercase hex at row {expected_ordinal}"
                )
    if len(case_lines[1:]) != 287:
        findings.append(f"release-audit row count changed: {len(case_lines[1:])} != 287")
    if tuple(observed_groups) != CASE_GROUPS:
        findings.append("release-audit group order/inventory drift")
    if observed_operations != CASE_OPERATIONS:
        findings.append("release-audit operation inventory drift")

    include_literal = 'include_str!("fixtures/release_audit_cases.v1.tsv")'
    if source.count(include_literal) != 1:
        findings.append("release-audit asset must have exactly one Rust include_str! consumer")
    operation_parser = re.search(
        r"impl ReleaseAuditOperation \{(?P<body>.*?)\n\}\n\nstruct ReleaseAuditCase",
        source,
        re.S,
    )
    if operation_parser is None:
        findings.append("missing typed release-audit operation parser")
    else:
        parsed_operations = re.findall(
            r'"([a-z0-9_]+)"\s*=>\s*Self::[A-Za-z0-9_]+',
            operation_parser.group("body"),
        )
        if (
            len(parsed_operations) != len(CASE_OPERATIONS)
            or set(parsed_operations) != CASE_OPERATIONS
        ):
            findings.append("typed release-audit operation parser inventory drift")
    wrapper_groups = re.findall(r'run_release_audit_fixture\(\s*"([^"]+)"', source)
    expected_wrapper_groups = tuple(
        group for group in CASE_GROUPS if group != "separator_spelled_digest_sentinels"
    )
    if tuple(wrapper_groups) != expected_wrapper_groups:
        findings.append("release-audit registry wrapper order/inventory drift")
    direct_groups = re.findall(r'release_audit_fixture_cases\(\s*"([^"]+)"', source)
    if direct_groups != ["separator_spelled_digest_sentinels"] * 2:
        findings.append("separator-digest registry must have exactly two direct consumers")

    if len(inventory_data) != TEST_BYTES:
        findings.append(f"test inventory bytes changed: {len(inventory_data)} != {TEST_BYTES}")
    if _sha256(inventory_data) != TEST_SHA256:
        findings.append("test inventory SHA-256 changed")
    inventory = _parse_inventory(inventory_data, findings)
    source_tests = _parse_source_tests(source, findings)
    if source_tests != inventory:
        findings.append("Rust test names/order/gates/ignore flags differ from the pinned inventory")
    names_digest = _sha256(
        "".join(f"{item.name}\n" for item in source_tests).encode("utf-8")
    )
    if names_digest != TEST_NAMES_SHA256:
        findings.append("Rust BFV ordered test-name SHA-256 changed")
    if len(source_tests) != 245 or len({item.name for item in source_tests}) != 245:
        findings.append("Rust BFV test-name inventory must contain exactly 245 unique names")
    if sum(item.gate != "-" for item in source_tests) != 6:
        findings.append("Rust BFV feature-gated test count must remain six")
    if sum(item.ignored for item in source_tests) != 0:
        findings.append("Rust BFV ignored-test count must remain zero")

    for relative, expected_bytes, expected_rows, expected_hash in DIAGNOSTIC_EVIDENCE:
        evidence_data = (root / relative).read_bytes()
        if len(evidence_data) != expected_bytes:
            findings.append(f"diagnostic evidence byte length changed: {relative}")
        if _sha256(evidence_data) != expected_hash:
            findings.append(f"diagnostic evidence SHA-256 changed: {relative}")
        try:
            evidence_lines = evidence_data.decode("utf-8").splitlines()
        except UnicodeDecodeError as error:
            findings.append(f"diagnostic evidence is not UTF-8 ({relative}): {error}")
            continue
        if not evidence_lines or evidence_lines[0] != "iroha-bfv-diagnostics-v1":
            findings.append(f"diagnostic evidence header drift: {relative}")
            continue
        if len(evidence_lines) - 1 != expected_rows:
            findings.append(f"diagnostic evidence row count changed: {relative}")
        for expected_ordinal, row in enumerate(evidence_lines[1:]):
            fields = row.split("\t")
            if len(fields) != 5:
                findings.append(
                    f"diagnostic evidence row {expected_ordinal} must have five fields: {relative}"
                )
                continue
            ordinal, expected_mode, _expected, context_mode, _context = fields
            if ordinal != str(expected_ordinal):
                findings.append(
                    f"diagnostic evidence ordinal drift at {expected_ordinal}: {relative}"
                )
            if expected_mode not in {"S", "D", "N"} or context_mode not in {"S", "D"}:
                findings.append(
                    f"diagnostic evidence mode drift at {expected_ordinal}: {relative}"
                )
        if source.count(relative.name) != 0:
            findings.append(
                f"diagnostic evidence consumer count changed from zero: {relative}"
            )
    return findings


def parse_args(argv: list[str] | None = None) -> argparse.Namespace:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--root",
        type=Path,
        default=Path(__file__).resolve().parents[1],
        help="repository root (defaults to the script's parent repository)",
    )
    return parser.parse_args(argv)


def main(argv: list[str] | None = None) -> int:
    args = parse_args(argv)
    findings = check(args.root.resolve())
    if findings:
        for finding in findings:
            print(f"error: {finding}", file=sys.stderr)
        return 1
    print(
        "BFV registry OK: 287 cases/24 groups/25 logical consumers; "
        "245 source-bound logical tests (6 feature-gated, 0 ignored); "
        "22,369 -> 5,192 Rust lines (17,177 net reduction)"
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
