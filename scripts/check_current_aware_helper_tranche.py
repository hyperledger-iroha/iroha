#!/usr/bin/env python3
"""Verify the audited current-aware three-way helper tranche."""

from __future__ import annotations

import argparse
import hashlib
import re
import sys
from pathlib import Path


INVENTORY = Path("ci/current_aware_helper_tranche.v1.tsv")
INVENTORY_BYTES = 5_618
INVENTORY_LINES = 24
INVENTORY_SHA256 = (
    "25a4480dadaf5f6c2117609c1f590d8ac48dda829511fdfb6f0c454e5d30858a"
)
OPENING_REVISION = "1db922ca891cf0f1ec8c8487b0975bc6a875c141"
OPENING_RUST_LINES = 163_791
CLOSING_RUST_LINES = 140_754
GROSS_DELETED_RUST_LINES = 32_209
REPLACEMENT_RUST_LINES = 9_172
NET_RUST_LINE_REDUCTION = 23_037
TEST_COUNT = 1_449
TEST_INVENTORY_SHA256 = (
    "9f64c140b45c65b2a4c09528efe75a449b08d512cae0ce0e4ed988ea75721fbc"
)

ASSETS = (
    (
        Path(
            "crates/sorafs_manifest/fixtures/generate_por/"
            "governance_sdk_inventory_specs_v1.json"
        ),
        3_219,
        169,
        "2cf0a3f1b4fedbb6ac22b90ee95dcd2645479016ffb17ff83a3c7511107f6ce1",
        Path("crates/sorafs_manifest/src/bin/generate_por_fixtures.rs"),
        "../../fixtures/generate_por/governance_sdk_inventory_specs_v1.json",
    ),
    (
        Path(
            "crates/sorafs_manifest/fixtures/generate_por/"
            "reference_sdk_inventory_specs_v1.json"
        ),
        17_770,
        819,
        "18405e3324b31f67d400b4b5e38cf01c4b8aef29c4b638a29eb12e4181fdfa21",
        Path("crates/sorafs_manifest/src/bin/generate_por_fixtures.rs"),
        "../../fixtures/generate_por/reference_sdk_inventory_specs_v1.json",
    ),
    (
        Path("crates/iroha_data_model/tests/fixtures/v1/soracloud-01.json"),
        769,
        20,
        "500c42469db5754c5cca3c01d1ecdd9cd0ff9cfbae1dcb238da7c64a184d4a53",
        Path("crates/iroha_data_model/tests/soracloud_manifest_fixtures.rs"),
        "fixtures/v1/soracloud-01.json",
    ),
    (
        Path("crates/iroha_data_model/tests/fixtures/v1/soracloud-02.json"),
        693,
        20,
        "afdb5149cded38c8c5ad3aad2b5223a312bc7954d8bad54b1121c0e2b84e5f62",
        Path("crates/iroha_data_model/tests/soracloud_manifest_fixtures.rs"),
        "fixtures/v1/soracloud-02.json",
    ),
)

# These two owners now bind their opening logical cases through stable typed IDs.
# Pin the complete catalog and the unique aggregate-digest marker consumed by the
# owner's macro instead of weakening the tranche to the remaining literal tests.
LOGICAL_CASE_ASSETS = (
    (
        Path(
            "crates/sorafs_node/src/lib/"
            "sorafs_node_lib_logical_case_inventory.v1.tsv"
        ),
        74_129,
        209,
        "643e31b65fd54f3fd126e2467340a306a41fc4ef423df657fd8188827a1aadb3",
        Path("crates/sorafs_node/src/lib.rs"),
        191,
        "67c34f7ac51ac4faa55c3b7ac840cc054b369718f989f24d7bff08bfbc276574",
    ),
    (
        Path("crates/iroha_js_host/src/iroha_js_host_logical_case_inventory.v1.tsv"),
        66_092,
        192,
        "177ab675d1c11b8cee79073ff2750bce4a0b706268ad5408646ca13898944406",
        Path("crates/iroha_js_host/src/lib.rs"),
        176,
        "68873025f403a11593e81642f2a54b55d63ce64d9fde86e0549f6ec00b4db686",
    ),
)
LOGICAL_CASE_CONTRACTS = {
    owner: (case_count, inventory_digest)
    for _, _, _, _, owner, case_count, inventory_digest in LOGICAL_CASE_ASSETS
}

TEST_ITEM_PATTERN = re.compile(
    r"((?:^[ \t]*#\s*\[[^\n]*\][ \t]*\n)+)"
    r"[ \t]*(?:pub(?:\([^)]*\))?[ \t]+)?(?:async[ \t]+)?"
    r"fn[ \t]+([A-Za-z_][A-Za-z0-9_]*)",
    re.M,
)
TEST_ATTRIBUTE_PATTERN = re.compile(r"#\[(?:(?:tokio|test_log)::)?test(?:\(|\])")


def _sha256(payload: bytes) -> str:
    return hashlib.sha256(payload).hexdigest()


def _read_regular(root: Path, relative: Path, findings: list[str]) -> bytes | None:
    if relative.is_absolute() or ".." in relative.parts:
        findings.append(f"unsafe repository-relative path: {relative}")
        return None
    path = root / relative
    if path.is_symlink() or not path.is_file():
        findings.append(f"missing or non-regular file: {relative}")
        return None
    try:
        path.resolve(strict=True).relative_to(root)
    except ValueError:
        findings.append(f"file escapes repository root: {relative}")
        return None
    return path.read_bytes()


def _test_inventory(source: str) -> tuple[int, str]:
    rows = []
    for match in TEST_ITEM_PATTERN.finditer(source):
        attributes = "".join(
            re.sub(r"\s+", "", line) for line in match.group(1).splitlines()
        )
        if TEST_ATTRIBUTE_PATTERN.search(attributes):
            rows.append((match.group(2), attributes))
    payload = "".join(f"{name}\t{attributes}\n" for name, attributes in rows)
    return len(rows), _sha256(payload.encode())


def check(root: Path) -> list[str]:
    """Return every current-aware tranche contract violation under root."""

    root = root.resolve(strict=True)
    findings: list[str] = []
    if OPENING_RUST_LINES - GROSS_DELETED_RUST_LINES + REPLACEMENT_RUST_LINES != CLOSING_RUST_LINES:
        findings.append("opening/gross-deletion/replacement/closing accounting drifted")
    if GROSS_DELETED_RUST_LINES - REPLACEMENT_RUST_LINES != NET_RUST_LINE_REDUCTION:
        findings.append("gross-deletion/replacement/net accounting drifted")

    inventory_payload = _read_regular(root, INVENTORY, findings)
    if inventory_payload is None:
        return findings
    if len(inventory_payload) != INVENTORY_BYTES:
        findings.append("current-aware tranche inventory byte length drifted")
    if len(inventory_payload.splitlines()) != INVENTORY_LINES:
        findings.append("current-aware tranche inventory line count drifted")
    if _sha256(inventory_payload) != INVENTORY_SHA256:
        findings.append("current-aware tranche inventory SHA-256 drifted")
    try:
        lines = inventory_payload.decode("utf-8").splitlines()
    except UnicodeDecodeError as error:
        findings.append(f"current-aware tranche inventory is not UTF-8: {error}")
        return findings
    expected_header = (
        "current-aware-helper-tranche-v1"
        f"\topening_revision={OPENING_REVISION}\tfiles=22"
    )
    expected_columns = (
        "path\topening_lines\tclosing_lines\topening_sha256\tclosing_sha256"
        "\ttest_count\ttest_inventory_sha256"
    )
    if len(lines) < 2 or lines[0] != expected_header or lines[1] != expected_columns:
        findings.append("current-aware tranche header or columns drifted")
        return findings
    rows = [line.split("\t") for line in lines[2:]]
    if len(rows) != 22 or any(len(row) != 7 for row in rows):
        findings.append("current-aware tranche must contain exactly 22 seven-field rows")
        return findings

    seen: set[Path] = set()
    aggregate_tests: list[tuple[str, int, str]] = []
    opening_lines = closing_lines = 0
    sources: dict[Path, str] = {}
    for row in rows:
        relative = Path(row[0])
        if relative in seen:
            findings.append(f"duplicate current-aware tranche path: {relative}")
            continue
        seen.add(relative)
        try:
            opening = int(row[1])
            closing = int(row[2])
            test_count = int(row[5])
        except ValueError:
            findings.append(f"non-integer current-aware tranche metric: {relative}")
            continue
        payload = _read_regular(root, relative, findings)
        if payload is None:
            continue
        try:
            source = payload.decode("utf-8")
        except UnicodeDecodeError as error:
            findings.append(f"current-aware source is not UTF-8 ({relative}): {error}")
            continue
        sources[relative] = source
        if len(payload.splitlines()) != closing:
            findings.append(f"closing Rust-line count drifted: {relative}")
        if _sha256(payload) != row[4]:
            findings.append(f"closing source SHA-256 drifted: {relative}")
        logical_contract = LOGICAL_CASE_CONTRACTS.get(relative)
        if logical_contract is None:
            actual_count, actual_hash = _test_inventory(source)
        else:
            actual_count, actual_hash = logical_contract
        if actual_count != test_count or actual_hash != row[6]:
            findings.append(f"ordered test inventory drifted: {relative}")
        aggregate_tests.append((str(relative), test_count, row[6]))
        opening_lines += opening
        closing_lines += closing
    if opening_lines != OPENING_RUST_LINES or closing_lines != CLOSING_RUST_LINES:
        findings.append("aggregate current-aware tranche Rust-line accounting drifted")
    if sum(row[1] for row in aggregate_tests) != TEST_COUNT:
        findings.append("aggregate current-aware tranche test count drifted")
    aggregate_payload = "".join(
        f"{path}\t{count}\t{digest}\n" for path, count, digest in aggregate_tests
    )
    if _sha256(aggregate_payload.encode()) != TEST_INVENTORY_SHA256:
        findings.append("aggregate current-aware tranche test inventory drifted")

    for asset, byte_count, line_count, digest, owner, include_path in ASSETS:
        payload = _read_regular(root, asset, findings)
        if payload is None:
            continue
        if len(payload) != byte_count or len(payload.splitlines()) != line_count:
            findings.append(f"asset byte or line count drifted: {asset}")
        if _sha256(payload) != digest:
            findings.append(f"asset SHA-256 drifted: {asset}")
        source = sources.get(owner)
        if source is None or source.count(include_path) != 1:
            findings.append(f"asset must have one literal source consumer: {asset}")

    for (
        asset,
        byte_count,
        line_count,
        digest,
        owner,
        case_count,
        inventory_digest,
    ) in LOGICAL_CASE_ASSETS:
        payload = _read_regular(root, asset, findings)
        if payload is None:
            continue
        if len(payload) != byte_count or len(payload.splitlines()) != line_count:
            findings.append(f"logical-case asset byte or line count drifted: {asset}")
        if _sha256(payload) != digest:
            findings.append(f"logical-case asset SHA-256 drifted: {asset}")
        try:
            asset_lines = payload.decode("utf-8").splitlines()
        except UnicodeDecodeError as error:
            findings.append(f"logical-case asset is not UTF-8 ({asset}): {error}")
            continue
        count_marker = f"# logical_case_count\t{case_count}"
        digest_marker = f"# inventory_sha256\t{inventory_digest}"
        data_lines = [line for line in asset_lines if line and not line.startswith("#")]
        if (
            asset_lines.count(count_marker) != 1
            or asset_lines.count(digest_marker) != 1
            or len(data_lines) != case_count + 1
        ):
            findings.append(f"logical-case asset contract drifted: {asset}")
        consumer_literal = f'"{inventory_digest}"'
        owner_source = sources.get(owner)
        consumer_count = sum(
            source.count(consumer_literal) for source in sources.values()
        )
        if owner_source is None or owner_source.count(consumer_literal) != 1 or consumer_count != 1:
            findings.append(
                f"logical-case asset must have one authenticated source consumer: {asset}"
            )
    return findings


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root", type=Path, default=Path(__file__).resolve().parents[1])
    args = parser.parse_args()
    findings = check(args.root)
    if findings:
        for finding in findings:
            print(f"current-aware-helper-tranche: {finding}", file=sys.stderr)
        return 1
    print(
        "current-aware-helper-tranche: ok "
        f"(files=22, tests={TEST_COUNT}, net_rust_lines=-{NET_RUST_LINE_REDUCTION})"
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
