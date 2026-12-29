#!/usr/bin/env python3
"""Verify the audited current-aware Iroha client test registry."""

from __future__ import annotations

import argparse
import hashlib
import json
import re
import sys
from collections import Counter
from pathlib import Path


SOURCE = Path("crates/iroha/src/client.rs")
INVENTORY = Path("crates/iroha/src/client/logical_case_inventory.v1.tsv")
FULL_INVENTORY = Path("crates/iroha/src/client/logical_case_inventory.v2.tsv")
TEST_COMPANIONS = (
    Path("crates/iroha/src/client/appeal_finance.rs"),
    Path("crates/iroha/src/client/musubi_tests.rs"),
    Path("crates/iroha/src/client/uaid_literal_tests.rs"),
    Path("crates/iroha/src/client/url_join_tests.rs"),
    Path("crates/iroha/src/client/zk_attachment_auth_tests.rs"),
)
TEST_COMPANION_CONTRACTS = {
    TEST_COMPANIONS[0]: (
        189,
        "7d16d027ef38dbd5caecb65e7afeba07e2f70da04e91efad6ff522c213f8d3c3",
    ),
    TEST_COMPANIONS[1]: (
        185,
        "10d617b59b4ebeb731adb52164881aa36ea3367e29a648c05476b05b3af635d8",
    ),
    TEST_COMPANIONS[2]: (
        22,
        "6f76f277d9976c3caf3efbafe324052e9db9b9b7ddffafd8a09c2d41dfc6ae2a",
    ),
    TEST_COMPANIONS[3]: (
        165,
        "3f5d2cf7878769cd1cf7386513e828d0a16a32d952137c63b161be6d54222ab8",
    ),
    TEST_COMPANIONS[4]: (
        60,
        "0aad53071ddfa334bbe0b760dff85c28fa1b25e5d622ebbca7e242dbff627b67",
    ),
}
OPENING_REVISION = "1db922ca891cf0f1ec8c8487b0975bc6a875c141"
OPENING_RUST_LINES = 35_889
OPENING_SOURCE_SHA256 = (
    "2dc094c9ef79ac44466ed659223932b6b21b9f45425040a1228e72eb03b04c5c"
)
CLOSING_RUST_LINES = 28_953
CLOSING_SOURCE_SHA256 = (
    "2e3266b090c34823fb9dd159ae90033dba338789e8a93d090d58a29fc2e3622a"
)
GROSS_DELETED_RUST_LINES = 9_205
REPLACEMENT_RUST_LINES = 2_269
NET_RUST_LINE_REDUCTION = 6_936
LIVE_OPENING_CLOSURE_RUST_LINES = 36_563
CLOSING_CLOSURE_RUST_LINES = 29_574
LIVE_TRANCHE_NET_RUST_LINE_REDUCTION = 6_989

INVENTORY_BYTES = 5_284
INVENTORY_LINES = 36
INVENTORY_SHA256 = (
    "dda6cffa46c55655167a021dcff738d12fc11799ffc75303a7ff6d157fce76df"
)
INVENTORY_HEADER = (
    "client-logical-case-inventory-v1"
    f"\topening_revision={OPENING_REVISION}"
    f"\topening_source_sha256={OPENING_SOURCE_SHA256}"
    "\topening_tests=371\tmapped_cases=34"
)
INVENTORY_COLUMNS = "stable_id\topening_test\tcandidate_target\texposure"

FULL_INVENTORY_BYTES = 265_236
FULL_INVENTORY_LINES = 404
FULL_INVENTORY_SHA256 = (
    "b0daa7ba3a5434d04d13cef3939c963ae2c57ffed2dce982f3c8c75e45cad69d"
)
FULL_INVENTORY_HEADER = (
    "client-logical-case-inventory-v2\tschema=2"
    f"\tlogical_order_revision={OPENING_REVISION}"
    "\thead_source_manifest_sha256="
    "92cee5d8e92583ce44e29351ab223cb1e7fa1bbaa90d3887b16d3c3edc20ffd9"
    "\taccepted_opening_client_sha256="
    "0e718051a070b432fad2cc79766d1840d90ef6b9fe0e9cfd3c775bb6dcd8240e"
    "\taccepted_opening_closure_manifest_sha256="
    "a3237612559b2e14a7c653772c08c95e2d9e3fd3538330a8cdf69b7f419416a8"
    "\taccepted_opening_test_name_order_sha256="
    "057f8ab760f6dd39a5dafbe3b81ccaa500082dc1a5fc2498d0bf729660cd53d1"
    "\taccepted_opening_test_inventory_sha256="
    "f71844c6a7cbe5ee7f841a774b759852dfadecdb5e0a64c08c9d264f0e83e70c"
    "\tlogical_cases=402\taccepted_opening_tests=381"
    "\tfinal_candidate_client_sha256="
    "422841b668ff74e097035687452032badcb677e9109409e38db0e77a1e106fa2"
    "\tfinal_candidate_closure_manifest_sha256="
    "7e9c6e869a55f985e374a438dcf70e3d82a0fe1c35d824eb7e33d4925aa41b78"
    "\tfinal_candidate_parity_sha256="
    "43e9f3e08ef3d67d880b033cd87bbeac67dc9955e7be8977af627236567c72ee"
    "\tfinal_candidate_test_name_order_sha256="
    "057f8ab760f6dd39a5dafbe3b81ccaa500082dc1a5fc2498d0bf729660cd53d1"
    "\tfinal_candidate_tests=381"
    "\tprior_v1_sha256=dda6cffa46c55655167a021dcff738d12fc11799ffc75303a7ff6d157fce76df"
)
FULL_INVENTORY_COLUMNS = (
    "stable_id\tlogical_order\topening_full_name\tcandidate_full_name"
    "\tmapping_class\tprior_v1_stable_id\texposure\tlogical_preimage_provenance"
    "\topening_source\topening_line\tattrs_json\tinherited_cfg_json\tignore_json"
    "\tshould_panic_json\topening_body_bytes\topening_body_lines"
    "\topening_body_raw_sha256\topening_body_token_sha256"
    "\topening_body_shape_sha256\toutcome_count\toutcome_callee_counts_json"
    "\toutcome_inventory_sha256\tcandidate_semantic_body_sha256"
)
FULL_LOGICAL_CASES = 402
FULL_CANDIDATE_TESTS = 381

CANDIDATE_TESTS = 350
CANDIDATE_TEST_INVENTORY_SHA256 = (
    "ff5ca24a342938ef9c274b8c03b8553a44634af65e03929e217284dfe960b9b4"
)
CANDIDATE_ASSERTION_INVENTORY_SHA256 = (
    "0ba26a7cc76bddb4a0ddbbc9ea0e4d1e3d0cd22ea8156e120b79861609f0c24a"
)
CANDIDATE_ASSERTIONS = 829
CANDIDATE_EXPECT_OR_UNWRAP = 762
CANDIDATE_TYPED_ASSERTION_ROWS = 432
CANDIDATE_TYPED_RESULT_ROWS = 463
CANDIDATE_TYPED_EXPRESSION_ROWS = 473
EXTERNAL_WRAPPER = (
    "submit_transaction_uses_norito_content_type_header_and_signed_transaction_payload"
)

TEST_ITEM_PATTERN = re.compile(
    r"((?:^[ \t]*#\s*\[[^\n]*\][ \t]*\n)+)"
    r"[ \t]*(?:pub(?:\([^)]*\))?[ \t]+)?(?:async[ \t]+)?"
    r"fn[ \t]+([A-Za-z_][A-Za-z0-9_]*)",
    re.M,
)
TEST_ATTRIBUTE_PATTERN = re.compile(r"#\[(?:(?:tokio|test_log)::)?test(?:\(|\])")
ASSERTION_PATTERN = re.compile(r"\bassert(?:_eq|_ne)?\s*!")
EXPECT_OR_UNWRAP_PATTERN = re.compile(r"\.(?:expect|unwrap)\s*\(")
TYPED_ASSERTION_PATTERN = re.compile(r"\bclient_test_check!\s*\(")
TYPED_RESULT_PATTERN = re.compile(r"\bclient_test_result!\s*\(")
TYPED_EXPRESSION_PATTERN = re.compile(r"\bclient_test_expr!\s*\(")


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


def _source_tests(source: str) -> list[tuple[str, str, int, int]]:
    matches: list[tuple[re.Match[str], str]] = []
    for match in TEST_ITEM_PATTERN.finditer(source):
        attributes = "".join(
            re.sub(r"\s+", "", line) for line in match.group(1).splitlines()
        )
        if TEST_ATTRIBUTE_PATTERN.search(attributes):
            matches.append((match, attributes))
    tests = []
    for index, (match, attributes) in enumerate(matches):
        end = matches[index + 1][0].start() if index + 1 < len(matches) else len(source)
        span = source[match.end() : end]
        tests.append(
            (
                match.group(2),
                attributes,
                len(ASSERTION_PATTERN.findall(span)),
                len(EXPECT_OR_UNWRAP_PATTERN.findall(span)),
            )
        )
    return tests


def check(root: Path) -> list[str]:
    """Return every client-registry contract violation under ``root``."""

    root = root.resolve(strict=True)
    findings: list[str] = []
    if OPENING_RUST_LINES - GROSS_DELETED_RUST_LINES + REPLACEMENT_RUST_LINES != CLOSING_RUST_LINES:
        findings.append("opening/gross-deletion/replacement/closing accounting drifted")
    if GROSS_DELETED_RUST_LINES - REPLACEMENT_RUST_LINES != NET_RUST_LINE_REDUCTION:
        findings.append("gross-deletion/replacement/net accounting drifted")
    if (
        LIVE_OPENING_CLOSURE_RUST_LINES - CLOSING_CLOSURE_RUST_LINES
        != LIVE_TRANCHE_NET_RUST_LINE_REDUCTION
    ):
        findings.append("live closure opening/closing/net accounting drifted")

    source_payload = _read_regular(root, SOURCE, findings)
    inventory_payload = _read_regular(root, INVENTORY, findings)
    full_inventory_payload = _read_regular(root, FULL_INVENTORY, findings)
    companion_payloads = {
        path: _read_regular(root, path, findings) for path in TEST_COMPANIONS
    }
    if (
        source_payload is None
        or inventory_payload is None
        or full_inventory_payload is None
        or any(payload is None for payload in companion_payloads.values())
    ):
        return findings
    try:
        source = source_payload.decode("utf-8")
        inventory = inventory_payload.decode("utf-8")
        full_inventory = full_inventory_payload.decode("utf-8")
    except UnicodeDecodeError as error:
        findings.append(f"client registry input is not UTF-8: {error}")
        return findings

    if len(source_payload.splitlines()) != CLOSING_RUST_LINES:
        findings.append("client.rs closing Rust-line count drifted")
    if _sha256(source_payload) != CLOSING_SOURCE_SHA256:
        findings.append("client.rs closing source SHA-256 drifted")
    if len(inventory_payload) != INVENTORY_BYTES:
        findings.append("client registry byte length drifted")
    if len(inventory_payload.splitlines()) != INVENTORY_LINES:
        findings.append("client registry line count drifted")
    if _sha256(inventory_payload) != INVENTORY_SHA256:
        findings.append("client registry SHA-256 drifted")
    if len(full_inventory_payload) != FULL_INVENTORY_BYTES:
        findings.append("full client registry byte length drifted")
    if len(full_inventory_payload.splitlines()) != FULL_INVENTORY_LINES:
        findings.append("full client registry line count drifted")
    if _sha256(full_inventory_payload) != FULL_INVENTORY_SHA256:
        findings.append("full client registry SHA-256 drifted")

    closure_lines = len(source_payload.splitlines())
    for path, payload in companion_payloads.items():
        assert payload is not None
        expected_lines, expected_sha256 = TEST_COMPANION_CONTRACTS[path]
        actual_lines = len(payload.splitlines())
        closure_lines += actual_lines
        if actual_lines != expected_lines:
            findings.append(f"client test companion line count drifted: {path}")
        if _sha256(payload) != expected_sha256:
            findings.append(f"client test companion SHA-256 drifted: {path}")
    if closure_lines != CLOSING_CLOSURE_RUST_LINES:
        findings.append("client recursive test closure Rust-line count drifted")

    lines = inventory.splitlines()
    if len(lines) < 2 or lines[0] != INVENTORY_HEADER or lines[1] != INVENTORY_COLUMNS:
        findings.append("client registry header or columns drifted")
        return findings
    rows = [line.split("\t") for line in lines[2:]]
    if len(rows) != 34 or any(len(row) != 4 for row in rows):
        findings.append("client registry must contain exactly 34 four-field rows")
        return findings

    expected_ids = [f"client-case-{ordinal:03d}" for ordinal in range(1, 35)]
    if [row[0] for row in rows] != expected_ids:
        findings.append("client registry stable IDs or order drifted")
    opening_names = [row[1] for row in rows]
    if len(set(opening_names)) != 34:
        findings.append("client registry opening names must be unique")
    exposures = Counter(row[3] for row in rows)
    if exposures != Counter({"internal": 33, "external-wrapper": 1}):
        findings.append("client registry exposure classes drifted")
    external_rows = [row for row in rows if row[3] == "external-wrapper"]
    if len(external_rows) != 1 or external_rows[0][1:] != [
        EXTERNAL_WRAPPER,
        EXTERNAL_WRAPPER,
        "external-wrapper",
    ]:
        findings.append("the externally selected transaction wrapper must remain exact")

    tests = _source_tests(source)
    test_names = [row[0] for row in tests]
    test_inventory = "".join(f"{name}\t{attributes}\n" for name, attributes, _, _ in tests)
    assertion_inventory = "".join(
        f"{name}\t{assertions}\t{wrappers}\n"
        for name, _, assertions, wrappers in tests
    )
    if len(tests) != CANDIDATE_TESTS or len(set(test_names)) != CANDIDATE_TESTS:
        findings.append("client.rs must contain exactly 350 unique registered tests")
    if _sha256(test_inventory.encode()) != CANDIDATE_TEST_INVENTORY_SHA256:
        findings.append("client.rs ordered test-name/attribute inventory drifted")
    if _sha256(assertion_inventory.encode()) != CANDIDATE_ASSERTION_INVENTORY_SHA256:
        findings.append("client.rs per-test assertion inventory drifted")
    if sum(row[2] for row in tests) != CANDIDATE_ASSERTIONS:
        findings.append("client.rs assertion-macro total drifted")
    if sum(row[3] for row in tests) != CANDIDATE_EXPECT_OR_UNWRAP:
        findings.append("client.rs expect/unwrap total drifted")
    if len(TYPED_ASSERTION_PATTERN.findall(source)) != CANDIDATE_TYPED_ASSERTION_ROWS:
        findings.append("client.rs typed assertion-row total drifted")
    if len(TYPED_RESULT_PATTERN.findall(source)) != CANDIDATE_TYPED_RESULT_ROWS:
        findings.append("client.rs typed result-row total drifted")
    if len(TYPED_EXPRESSION_PATTERN.findall(source)) != CANDIDATE_TYPED_EXPRESSION_ROWS:
        findings.append("client.rs typed expression-row total drifted")

    candidate_targets = {row[2] for row in rows}
    missing_targets = sorted(candidate_targets.difference(test_names))
    if missing_targets:
        findings.append(f"candidate registry targets are not tests: {missing_targets}")
    internal_names = {row[1] for row in rows if row[3] == "internal"}
    retained_internal = sorted(internal_names.intersection(test_names))
    if retained_internal:
        findings.append(f"internal opening wrappers were retained: {retained_internal}")
    if test_names.count(EXTERNAL_WRAPPER) != 1:
        findings.append("external transaction wrapper must occur exactly once")

    full_lines = full_inventory.splitlines()
    if (
        len(full_lines) < 2
        or full_lines[0] != FULL_INVENTORY_HEADER
        or full_lines[1] != FULL_INVENTORY_COLUMNS
    ):
        findings.append("full client registry header or columns drifted")
        return findings
    full_rows = [line.split("\t") for line in full_lines[2:]]
    if len(full_rows) != FULL_LOGICAL_CASES or any(len(row) != 23 for row in full_rows):
        findings.append("full client registry must contain exactly 402 twenty-three-field rows")
        return findings
    expected_full_ids = [
        f"client-logical-{ordinal:04d}" for ordinal in range(1, FULL_LOGICAL_CASES + 1)
    ]
    if [row[0] for row in full_rows] != expected_full_ids:
        findings.append("full client registry stable IDs or order drifted")
    if [row[1] for row in full_rows] != [
        str(ordinal) for ordinal in range(1, FULL_LOGICAL_CASES + 1)
    ]:
        findings.append("full client registry logical order drifted")
    if len({row[2] for row in full_rows}) != FULL_LOGICAL_CASES:
        findings.append("full client registry opening logical names must be unique")
    candidate_full_names = {row[3] for row in full_rows}
    if len(candidate_full_names) != FULL_CANDIDATE_TESTS:
        findings.append("full client registry candidate target inventory drifted")
    full_exposures = Counter(row[6] for row in full_rows)
    if full_exposures != Counter(
        {
            "internal": 385,
            "release-selector": 14,
            "source-contract": 2,
            "accepted-wrapper": 1,
        }
    ):
        findings.append("full client registry exposure classes drifted")
    if Counter(row[4] for row in full_rows) != Counter(
        {"identity": 368, "v1-consolidated-internal": 33, "v1-retained-external": 1}
    ):
        findings.append("full client registry mapping classes drifted")
    if Counter(row[7] for row in full_rows) != Counter(
        {"accepted-opening": 369, "head-retired-wrapper": 33}
    ):
        findings.append("full client registry logical preimage provenance drifted")
    for ordinal, row in enumerate(full_rows, start=1):
        for column in (10, 11, 12, 13):
            try:
                value = json.loads(row[column])
            except json.JSONDecodeError:
                findings.append(
                    f"full client registry row {ordinal} has invalid JSON attributes"
                )
                break
            if not isinstance(value, list):
                findings.append(
                    f"full client registry row {ordinal} attributes must be lists"
                )
                break
        try:
            callee_counts = json.loads(row[20])
        except json.JSONDecodeError:
            findings.append(
                f"full client registry row {ordinal} has invalid outcome counts JSON"
            )
        else:
            if not isinstance(callee_counts, dict) or any(
                not isinstance(key, str)
                or not isinstance(value, int)
                or value < 0
                for key, value in callee_counts.items()
            ):
                findings.append(
                    f"full client registry row {ordinal} has invalid outcome counts"
                )
            elif row[19].isdigit() and sum(callee_counts.values()) != int(row[19]):
                findings.append(
                    f"full client registry row {ordinal} outcome count does not match"
                )
        if any(not row[column].isdigit() for column in (1, 9, 14, 15, 19)):
            findings.append(
                f"full client registry row {ordinal} has invalid numeric field"
            )
        if any(
            len(row[column]) != 64
            or any(character not in "0123456789abcdef" for character in row[column])
            for column in (16, 17, 18, 21, 22)
        ):
            findings.append(f"full client registry row {ordinal} has invalid SHA-256")
    externally_bound = {
        row[3]
        for row in full_rows
        if row[6] in {"release-selector", "source-contract", "accepted-wrapper"}
    }
    closure_text = source + "".join(
        payload.decode("utf-8")
        for payload in companion_payloads.values()
        if payload is not None
    )
    missing_external_wrappers = sorted(
        full_name
        for full_name in externally_bound
        if not re.search(
            rf"\bfn\s+{re.escape(full_name.rsplit('::', 1)[-1])}\s*\(", closure_text
        )
    )
    if missing_external_wrappers:
        findings.append(
            "externally bound full-registry wrappers are missing: "
            f"{missing_external_wrappers}"
        )
    return findings


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root", type=Path, default=Path(__file__).resolve().parents[1])
    args = parser.parse_args()
    findings = check(args.root)
    if findings:
        for finding in findings:
            print(f"client-test-registry: {finding}", file=sys.stderr)
        return 1
    print(
        "client-test-registry: ok "
        f"(logical_cases={FULL_LOGICAL_CASES}, candidate_tests={FULL_CANDIDATE_TESTS}, "
        f"live_tranche_net_rust_lines=-{LIVE_TRANCHE_NET_RUST_LINE_REDUCTION})"
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
