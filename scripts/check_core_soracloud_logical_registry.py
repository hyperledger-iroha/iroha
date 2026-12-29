#!/usr/bin/env python3
"""Verify the in-place Core SoraCloud logical-case registry."""

from __future__ import annotations

import argparse
import csv
import hashlib
import re
from pathlib import Path


ROOT = Path(__file__).resolve().parents[1]
MAIN = Path("crates/iroha_core/src/smartcontracts/isi/soracloud.rs")
TAIL = Path(
    "crates/iroha_core/src/smartcontracts/isi/"
    "soracloud_uploaded_model_finalize_tail_tests.rs"
)
ASSET = Path(
    "crates/iroha_core/src/smartcontracts/isi/"
    "soracloud_logical_case_inventory.v1.tsv"
)
OPENING = {
    MAIN: (44_094, "3ff262fa8cfeb35b2da7a3eb61a984b24b66de5c496571e558b7e62d904c2a6e"),
    TAIL: (141, "ee2cd331009c4e0f32580a415f81f821210517f159fc53beefd51fd8e15d78f5"),
}
CLOSING = {
    MAIN: (36_123, "b0f80ea90ee4f45a9051a56485559663adf10b50a24d974d58cddd4b74c256bc"),
    TAIL: (5, "0e569e7354632dba319b74d3efb9b17fc304e777d01a6d7a90c612c2253052d3"),
}
EXPECTED_ASSET_BYTES = 77_328
EXPECTED_ASSET_SHA256 = "496e530fa1cf66a8378797fb5ec6c18d031f91a33d4ea7f6f754f8db6dbb2cd0"
EXPECTED_LOGICAL_TESTS = 261
EXPECTED_EXTERNAL_WRAPPERS = 125
EXPECTED_STABLE_CASES = 136
EXPECTED_GROSS_DELETION = 14_561
EXPECTED_REPLACEMENT = 6_454
EXPECTED_NET_REDUCTION = 8_107
EXPECTED_AGGREGATES = {
    "SORACLOUD_LOGICAL_CASE_INVENTORY_SHA256":
        "5dd80d89cbe66d98b898f3a5e433ce3e6af1012dd0b5d3a16c6b4def72196c8b",
    "SORACLOUD_LOGICAL_CASE_NAME_INVENTORY_SHA256":
        "42899f15d4cd3d749f022ddd88829c7a8f7da50599d746177e8040db1126e3df",
    "SORACLOUD_LOGICAL_CASE_ATTR_INVENTORY_SHA256":
        "2f93b45d604b1dac5b5b54ba66e63daf8b746844ad2332d53db2ee729b31c478",
    "SORACLOUD_LOGICAL_CASE_BODY_INVENTORY_SHA256":
        "4ac03f0b118d6871b1e519f50748c20a62cadd64b89d582a501e10ac1c53e581",
    "SORACLOUD_LOGICAL_CASE_ASSERTION_INVENTORY_SHA256":
        "03e44d49849ac5732506cc4cde58bee3d8add8128ca577486e1b6cb953eadcfc",
    "SORACLOUD_LOGICAL_CASE_ASSET_SHA256": EXPECTED_ASSET_SHA256,
}
CASE_PATTERN = re.compile(
    r"soracloud_logical_case!\((?P<signature>plain|result);\s*"
    r"(?P<attrs>.*?)\s+(?P<case_id>soracloud_case_\d{4}),\s*"
    r'"(?P<opening_name>[A-Za-z0-9_]+)",\s*'
    r'"(?P<attr_sha>[0-9a-f]{64})",\s*'
    r'"(?P<body_sha>[0-9a-f]{64})",\s*'
    r'"(?P<assertion_sha>[0-9a-f]{64})"\s*=>',
    re.DOTALL,
)


def _sha256(payload: bytes) -> str:
    return hashlib.sha256(payload).hexdigest()


def _source(root: Path, relative: Path) -> tuple[bytes, str]:
    path = root / relative
    if path.is_symlink() or not path.is_file():
        raise ValueError(f"required registry input is not a regular file: {relative}")
    payload = path.read_bytes()
    try:
        text = payload.decode("utf-8")
    except UnicodeDecodeError as error:
        raise ValueError(f"registry input is not UTF-8: {relative}") from error
    return payload, text


def check(root: Path) -> list[str]:
    """Return deterministic registry violations for ``root``."""

    root = root.resolve()
    errors: list[str] = []
    sources: dict[Path, str] = {}
    for relative, (expected_lines, expected_sha) in CLOSING.items():
        try:
            payload, text = _source(root, relative)
        except ValueError as error:
            errors.append(str(error))
            continue
        sources[relative] = text
        observed_lines = len(text.splitlines())
        observed_sha = _sha256(payload)
        if observed_lines != expected_lines:
            errors.append(
                f"{relative}: expected {expected_lines} lines, found {observed_lines}"
            )
        if observed_sha != expected_sha:
            errors.append(
                f"{relative}: SHA-256 mismatch: expected {expected_sha}, "
                f"found {observed_sha}"
            )

    try:
        asset_payload, asset_text = _source(root, ASSET)
    except ValueError as error:
        errors.append(str(error))
        return errors
    if len(asset_payload) != EXPECTED_ASSET_BYTES:
        errors.append(
            f"{ASSET}: expected {EXPECTED_ASSET_BYTES} bytes, "
            f"found {len(asset_payload)}"
        )
    asset_sha = _sha256(asset_payload)
    if asset_sha != EXPECTED_ASSET_SHA256:
        errors.append(
            f"{ASSET}: SHA-256 mismatch: expected {EXPECTED_ASSET_SHA256}, "
            f"found {asset_sha}"
        )

    reader = csv.DictReader(asset_text.splitlines(), delimiter="\t")
    expected_fields = [
        "case_id",
        "classification",
        "opening_name",
        "signature_kind",
        "attribute_sha256",
        "body_token_sha256",
        "assertion_token_sha256",
    ]
    if reader.fieldnames != expected_fields:
        errors.append(f"{ASSET}: unexpected schema {reader.fieldnames!r}")
        return errors
    rows = list(reader)
    if len(rows) != EXPECTED_LOGICAL_TESTS:
        errors.append(
            f"{ASSET}: expected {EXPECTED_LOGICAL_TESTS} cases, found {len(rows)}"
        )
    internal = [row for row in rows if row["classification"] == "internal"]
    external = [row for row in rows if row["classification"] == "external"]
    if len(internal) != EXPECTED_STABLE_CASES:
        errors.append(
            f"{ASSET}: expected {EXPECTED_STABLE_CASES} internal cases, "
            f"found {len(internal)}"
        )
    if len(external) != EXPECTED_EXTERNAL_WRAPPERS:
        errors.append(
            f"{ASSET}: expected {EXPECTED_EXTERNAL_WRAPPERS} external wrappers, "
            f"found {len(external)}"
        )
    names = [row["opening_name"] for row in rows]
    if len(set(names)) != len(names):
        errors.append(f"{ASSET}: opening test names must be unique")
    expected_ids = [f"soracloud_case_{index:04d}" for index in range(1, 137)]
    if [row["case_id"] for row in internal] != expected_ids:
        errors.append(f"{ASSET}: stable case IDs must be sequential and ordered")
    if any(row["case_id"] != "external" for row in external):
        errors.append(f"{ASSET}: external wrappers must use the external sentinel")

    combined = "\n".join(sources.values())
    matches = list(CASE_PATTERN.finditer(combined))
    if len(matches) != EXPECTED_STABLE_CASES:
        errors.append(
            f"expected {EXPECTED_STABLE_CASES} typed case invocations, "
            f"found {len(matches)}"
        )
    observed = [
        (
            match["case_id"],
            match["opening_name"],
            match["signature"],
            match["attr_sha"],
            match["body_sha"],
            match["assertion_sha"],
        )
        for match in matches
    ]
    expected = [
        (
            row["case_id"],
            row["opening_name"],
            row["signature_kind"],
            row["attribute_sha256"],
            row["body_token_sha256"],
            row["assertion_token_sha256"],
        )
        for row in internal
    ]
    if observed != expected:
        errors.append("typed source invocations do not match the ordered inventory asset")

    for row in external:
        count = len(
            re.findall(
                rf"\bfn\s+{re.escape(row['opening_name'])}\s*\(", combined
            )
        )
        if count != 1:
            errors.append(
                f"external wrapper {row['opening_name']} must have one literal "
                f"function definition, found {count}"
            )
    for row in internal:
        if re.search(rf"\bfn\s+{re.escape(row['opening_name'])}\s*\(", combined):
            errors.append(
                f"internal opening name {row['opening_name']} must map only to its stable ID"
            )

    main = sources.get(MAIN, "")
    for constant, value in EXPECTED_AGGREGATES.items():
        pattern = re.compile(
            rf"const\s+{re.escape(constant)}:\s*&str\s*=\s*\"{value}\";"
        )
        if not pattern.search(main):
            errors.append(f"{MAIN}: missing exact aggregate constant {constant}")
    consumer = 'include_str!("soracloud_logical_case_inventory.v1.tsv")'
    if combined.count(consumer) != 1:
        errors.append(
            f"logical-case inventory must have exactly one include_str! consumer"
        )
    if "macro_rules! soracloud_logical_case" not in main:
        errors.append(f"{MAIN}: typed logical-case macro is missing")

    opening_lines = sum(lines for lines, _ in OPENING.values())
    closing_lines = sum(lines for lines, _ in CLOSING.values())
    if opening_lines - closing_lines != EXPECTED_NET_REDUCTION:
        errors.append("checked opening/closing line accounting is inconsistent")
    if EXPECTED_GROSS_DELETION - EXPECTED_REPLACEMENT != EXPECTED_NET_REDUCTION:
        errors.append("checked gross/replacement/net accounting is inconsistent")
    return errors


def main() -> int:
    parser = argparse.ArgumentParser(
        description="Verify the Core SoraCloud logical-case registry"
    )
    parser.add_argument("--root", type=Path, default=ROOT)
    args = parser.parse_args()
    errors = check(args.root)
    if errors:
        print("Core SoraCloud logical-case registry violations:")
        for error in errors:
            print(f"  - {error}")
        return 1
    print(
        "Core SoraCloud logical-case registry passed: "
        f"{EXPECTED_LOGICAL_TESTS} cases, {EXPECTED_STABLE_CASES} stable IDs, "
        f"{EXPECTED_EXTERNAL_WRAPPERS} external wrappers, "
        f"{EXPECTED_NET_REDUCTION} Rust lines removed"
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
