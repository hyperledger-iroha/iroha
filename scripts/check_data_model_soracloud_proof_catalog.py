#!/usr/bin/env python3
"""Authenticate the SoraCloud proof-schema expectation catalog migration."""

from __future__ import annotations

import argparse
import hashlib
import json
import re
from pathlib import Path
from typing import Any


SOURCE = Path("crates/iroha_data_model/src/soracloud/tests/proof_schemas.rs")
ASSET = Path(
    "crates/iroha_data_model/src/soracloud/tests/fixtures/"
    "proof_schema_expectations.v1.json"
)
OPENING_RUST_LINES = 2_133
OPENING_SOURCE_SHA256 = (
    "768a0247271c628d1cb0c4b3aa296dd8186efce1336008f2a67d11f1d90399a3"
)
CLOSING_RUST_LINES = 1_262
CLOSING_SOURCE_SHA256 = (
    "92ee5d9b9cabc95455820111eacdcb57884cb821bc03c41b9f0dea83b58b2a77"
)
ASSET_BYTES = 62_239
ASSET_SHA256 = "76dd851aa7033657862beebc79fcef8e6486206390eb6958320ab25181b1bab7"
OPENING_INVENTORY_SHA256 = (
    "8956acfa5fd8d7cf28f8f47a57fabe2829f4eaba9b9851582daba1b690700235"
)
CLOSING_INVENTORY_SHA256 = (
    "8956acfa5fd8d7cf28f8f47a57fabe2829f4eaba9b9851582daba1b690700235"
)
BINDING_INVENTORY_SHA256 = (
    "6852dc6cbf8c330f27c69d2c84d9a8c94452609487e5d26f865740228d300549"
)
CATALOG_CASES = (
    "input_admission",
    "public_key_statement",
    "public_key_input",
    "bootstrap_key",
    "full_bootstrap_execution",
)
MIGRATION_SOURCES = (
    (
        Path("crates/iroha_data_model/src/soracloud/tests/manifest_validation.rs"),
        2_492,
        "bb65735dbc9c34f436993679596f1af752ff547944c456a6f6c36a9bf3d522b9",
        2_022,
        "b8d250a32f381e3fd5308418b1ff561659fa439a6fde765703dcc0721c5eddff",
        97,
        "ae76469327276c869aece7a03eb990c1d819e7c20b528fd4f17821af7ee6c7e3",
    ),
    (
        Path("crates/iroha_data_model/src/soracloud/tests/decryption_and_records.rs"),
        1_256,
        "1ac93f1f0abd682b1cf33cdd184ce7951c1c81e7e75416d3ec2c18c12e1ad2f5",
        1_190,
        "4ca83aac393d407d6de22615dd213fd6c87ed13f3136b302cf44b78e78683f1d",
        56,
        "2a66d9c1a49d14d421cf5e094b8487d24bcdd39ab1075b21d7493c66bfb3f9b6",
    ),
    (
        Path("crates/iroha_data_model/src/soracloud/tests/provenance.rs"),
        2_123,
        "f3064feb672ff91dd21881939d15fa784d5b160b031619d1d58b241d2617c487",
        2_127,
        "8bc32a421c6b1e3cd8e7ba154cf9f7b247a443bf512bd5fa5ea9f60cea9c530a",
        48,
        "3db78a46721fecfac9007e8137fa4fa6df3ffa6ef82dc2b3440eff5b1deb7b0a",
    ),
)
FIXTURE_ROOT = Path("crates/iroha_data_model/src/soracloud/tests/fixtures/v1")
FIXTURES = (
    (
        "soracloud-01.json",
        286,
        "f6064e286e65bb489af76d946efc35997b06251f3efb70a979c2d767cd8fed72",
        295,
        "320e3f55053c81687593d17c03e87484315388b27f6ccbf0b787931e4418d73e",
    ),
    (
        "soracloud-02.json",
        1_155,
        "088afefa8e3c9acbc6284e5c03d8104790499d8d15a4359f60924c3ec268debb",
        1_164,
        "0c5fdc1760596b4ccf9fd84aa89d495009ede08d082c8f049083c9b8d7f0de0f",
    ),
    (
        "soracloud-03.json",
        617,
        "584d429f03da53d3a8b7089c8da45384426085cbf253bc95f730476b69467999",
        626,
        "a1ad4b84998bc8420e8a0bcf0c23a3825b5a47ec1a837e442055638c25ad50b9",
    ),
    (
        "soracloud-04.json",
        1_260,
        "3f1b4fb541aada9f6d0f3d584186d84edd6958c6126d85e8194c8565ebd2a5eb",
        1_269,
        "868f845a210e781502d48d69cd8c07aa56ce093aae54ebdfe9532e3d8444638c",
    ),
    (
        "soracloud-05.json",
        2_171,
        "8ea02bdf926241869e07fb3a46783bdd2e3061be03bca81a048acbc68e45513f",
        2_180,
        "7e3f91cb4c6bd6e21b25cf8df6068d800e3bdf96ec8510effd97fc7bfec0870f",
    ),
)
OPENING_TESTS = (
    "soracloud_fhe_public_input_schema_hashes_are_stable",
    "soracloud_fhe_input_admission_schema_advertises_backend",
    "soracloud_fhe_public_key_schema_advertises_statement_material",
    "soracloud_fhe_public_key_schema_advertises_proof_input_material",
    "soracloud_fhe_bootstrap_key_schema_advertises_refresh_summary",
    "soracloud_fhe_full_bootstrap_execution_schema_advertises_witness_digest",
    "soracloud_fhe_proof_validate_rejects_zero_prehash_statement_hashes",
    "soracloud_fhe_proof_validate_rejects_textual_placeholder_native_envelope_only",
    "soracloud_fhe_native_envelope_placeholder_scan_is_text_only",
    "fhe_input_admission_proof_validate_requires_vk_commitment_and_matching_envelope_hash",
    "fhe_input_admission_proof_validate_requires_public_key_and_ciphertext_digests",
    "fhe_input_admission_proof_validate_rejects_over_capacity_bounds",
    "fhe_input_admission_proof_validate_preflights_attachment_metadata_before_bounds",
    "fhe_input_admission_proof_validate_rejects_open_verify_envelope_drift",
)
EXPECTED_TRACES = (
    (38, 0, 0, 61),
    (28, 0, 0, 43),
    (13, 0, 0, 29),
    (40, 0, 0, 42),
    (350, 2, 2, 6),
)
FUNCTION_RE = re.compile(
    r"(?:pub(?:\([^)]*\))?\s+)?(?:async\s+)?fn\s+"
    r"([A-Za-z_][A-Za-z0-9_]*)\s*\("
)


def _sha256(payload: bytes) -> str:
    return hashlib.sha256(payload).hexdigest()


def _regular(root: Path, relative: Path) -> Path:
    path = root / relative
    if path.is_symlink() or not path.is_file():
        raise ValueError(f"not a regular file: {relative.as_posix()}")
    return path


def _test_inventory(source: str) -> list[tuple[str, tuple[str, ...]]]:
    lines = source.splitlines()
    records: list[tuple[str, tuple[str, ...]]] = []
    attributes: list[str] = []
    index = 0
    while index < len(lines):
        stripped = lines[index].strip()
        if stripped.startswith("#["):
            block = [stripped]
            depth = stripped.count("[") - stripped.count("]")
            index += 1
            while depth > 0 and index < len(lines):
                part = lines[index].strip()
                block.append(part)
                depth += part.count("[") - part.count("]")
                index += 1
            attributes.append(re.sub(r"\s+", "", "".join(block)))
            continue
        match = FUNCTION_RE.match(stripped)
        if match is not None:
            if "#[test]" in attributes or any(
                item.startswith("#[tokio::test") for item in attributes
            ):
                records.append((match.group(1), tuple(attributes)))
            attributes = []
        elif stripped and not stripped.startswith("//"):
            attributes = []
        index += 1
    return records


def _inventory_hash(records: list[tuple[str, tuple[str, ...]]]) -> str:
    payload = "".join(
        f"{name}\t{'|'.join(attributes)}\n" for name, attributes in records
    ).encode()
    return _sha256(payload)


def _json_operation_count(catalog: dict[str, Any], operations: list[Any]) -> int:
    count = 0
    for operation in operations:
        if not isinstance(operation, dict):
            raise ValueError("catalog JSON operation must be an object")
        if operation.get("op") == "group":
            group = operation.get("group")
            nested = catalog["json_groups"].get(group)
            if not isinstance(nested, list):
                raise ValueError(f"unknown JSON operation group: {group!r}")
            count += _json_operation_count(catalog, nested)
        else:
            count += 1
    return count


def _trace(catalog: dict[str, Any], case: dict[str, Any]) -> tuple[int, int, int, int]:
    trace = [0, 0, 0, 0]
    steps = case.get("steps")
    if not isinstance(steps, list):
        raise ValueError("catalog case steps must be an array")
    for step in steps:
        if not isinstance(step, dict):
            raise ValueError("catalog step must be an object")
        operation = step.get("op")
        if operation == "contains":
            trace[0] += len(step.get("values", []))
        elif operation == "term_group":
            trace[0] += len(catalog["term_groups"].get(step.get("group"), []))
        elif operation == "not_contains":
            trace[1] += 1
        elif operation == "count":
            trace[2] += 1
        elif operation == "json":
            trace[3] += _json_operation_count(catalog, step.get("operations", []))
        else:
            raise ValueError(f"unknown catalog step operation: {operation!r}")
    return tuple(trace)  # type: ignore[return-value]


def check(root: Path) -> dict[str, Any]:
    """Return migration accounting, or raise ``ValueError`` on any drift."""

    root = root.resolve(strict=True)
    source_bytes = _regular(root, SOURCE).read_bytes()
    source = source_bytes.decode("utf-8")
    if len(source.splitlines()) != CLOSING_RUST_LINES:
        raise ValueError("closing Rust line count drifted")
    if _sha256(source_bytes) != CLOSING_SOURCE_SHA256:
        raise ValueError("Rust consumer source hash drifted")

    migrated_test_count = 0
    for (
        relative,
        _opening_lines,
        _opening_hash,
        closing_lines,
        closing_hash,
        test_count,
        inventory_hash,
    ) in MIGRATION_SOURCES:
        payload = _regular(root, relative).read_bytes()
        text = payload.decode("utf-8")
        if len(text.splitlines()) != closing_lines:
            raise ValueError(f"closing Rust line count drifted: {relative}")
        if _sha256(payload) != closing_hash:
            raise ValueError(f"Rust source hash drifted: {relative}")
        inventory = _test_inventory(text)
        if len(inventory) != test_count or _inventory_hash(inventory) != inventory_hash:
            raise ValueError(f"test name/attribute inventory drifted: {relative}")
        migrated_test_count += test_count

    asset_bytes = _regular(root, ASSET).read_bytes()
    if len(asset_bytes) != ASSET_BYTES:
        raise ValueError("catalog byte length drifted")
    if _sha256(asset_bytes) != ASSET_SHA256:
        raise ValueError("catalog SHA-256 drifted")
    try:
        catalog = json.loads(asset_bytes)
    except (UnicodeDecodeError, json.JSONDecodeError) as error:
        raise ValueError(f"catalog is not valid JSON: {error}") from error
    if not isinstance(catalog, dict):
        raise ValueError("catalog root must be an object")
    if catalog.get("format") != "iroha.soracloud.proof-schema-expectations":
        raise ValueError("catalog format drifted")
    if catalog.get("version") != 1:
        raise ValueError("catalog version drifted")
    if tuple(catalog.get("term_groups", {})) != ("full_bootstrap_shared",):
        raise ValueError("catalog term-group inventory drifted")
    if len(catalog["term_groups"]["full_bootstrap_shared"]) != 219:
        raise ValueError("shared full-bootstrap term inventory drifted")
    if tuple(catalog.get("json_groups", {})) != ("public_key_input_material",):
        raise ValueError("catalog JSON-group inventory drifted")
    if len(catalog["json_groups"]["public_key_input_material"]) != 29:
        raise ValueError("public-key JSON operation inventory drifted")

    cases = catalog.get("cases")
    if not isinstance(cases, list):
        raise ValueError("catalog cases must be an array")
    case_ids = tuple(case.get("id") for case in cases if isinstance(case, dict))
    if case_ids != CATALOG_CASES:
        raise ValueError("ordered logical case inventory drifted")
    observed_traces = tuple(_trace(catalog, case) for case in cases)
    if observed_traces != EXPECTED_TRACES:
        raise ValueError("catalog assertion trace drifted")
    bindings = "".join(
        f"{case['id']}\t{binding['name']}\t{binding['symbol']}\t{binding['error']}\n"
        for case in cases
        for binding in case.get("bindings", [])
    ).encode()
    if _sha256(bindings) != BINDING_INVENTORY_SHA256:
        raise ValueError("ordered schema binding inventory drifted")

    include_literal = 'include_bytes!("fixtures/proof_schema_expectations.v1.json")'
    consumers = 0
    for rust_source in (root / "crates/iroha_data_model/src").rglob("*.rs"):
        consumers += rust_source.read_text(encoding="utf-8").count(include_literal)
    if consumers != 1:
        raise ValueError("proof catalog must have exactly one Rust consumer")

    expected_fixture_paths = {FIXTURE_ROOT / name for name, *_ in FIXTURES}
    observed_fixture_paths = {
        path.relative_to(root)
        for path in (root / FIXTURE_ROOT).iterdir()
        if path.is_file() or path.is_symlink()
    }
    if observed_fixture_paths != expected_fixture_paths:
        raise ValueError("versioned manifest fixture package inventory drifted")
    fixture_consumers = 0
    for name, byte_length, sha256, preimage_bytes, preimage_sha256 in FIXTURES:
        relative = FIXTURE_ROOT / name
        payload = _regular(root, relative).read_bytes()
        if len(payload) != byte_length:
            raise ValueError(f"fixture byte length drifted: {name}")
        if _sha256(payload) != sha256:
            raise ValueError(f"fixture SHA-256 drifted: {name}")
        reconstructed = payload + b"        }"
        if len(reconstructed) != preimage_bytes:
            raise ValueError(f"fixture source-preimage byte length drifted: {name}")
        if _sha256(reconstructed) != preimage_sha256:
            raise ValueError(f"fixture source-preimage SHA-256 drifted: {name}")
        literal = f'include_str!("fixtures/v1/{name}")'
        count = sum(
            rust_source.read_text(encoding="utf-8").count(literal)
            for rust_source in (root / "crates/iroha_data_model/src").rglob("*.rs")
        )
        if count != 1:
            raise ValueError(f"fixture must have exactly one Rust consumer: {name}")
        fixture_consumers += count

    inventory = _test_inventory(source)
    expected_names = list(OPENING_TESTS)
    if [name for name, _ in inventory] != expected_names:
        raise ValueError("externally named test inventory drifted")
    if _inventory_hash(inventory) != CLOSING_INVENTORY_SHA256:
        raise ValueError("test name/attribute inventory hash drifted")
    if _inventory_hash(inventory) != OPENING_INVENTORY_SHA256:
        raise ValueError("opening test name/attribute parity drifted")

    opening_rust_lines = OPENING_RUST_LINES + sum(
        record[1] for record in MIGRATION_SOURCES
    )
    closing_rust_lines = CLOSING_RUST_LINES + sum(
        record[3] for record in MIGRATION_SOURCES
    )
    return {
        "opening_rust_lines": opening_rust_lines,
        "opening_source_sha256": OPENING_SOURCE_SHA256,
        "closing_rust_lines": closing_rust_lines,
        "closing_source_sha256": CLOSING_SOURCE_SHA256,
        "gross_deletion": 2_102,
        "replacement": 698,
        "net_reduction": opening_rust_lines - closing_rust_lines,
        "catalog_bytes": ASSET_BYTES,
        "catalog_sha256": ASSET_SHA256,
        "case_count": len(cases),
        "test_count": len(inventory) + migrated_test_count,
        "consumer_count": consumers + fixture_consumers,
        "fixture_count": len(FIXTURES),
    }


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--root",
        type=Path,
        default=Path(__file__).resolve().parents[1],
        help="repository root (default: inferred)",
    )
    args = parser.parse_args()
    try:
        report = check(args.root)
    except (OSError, UnicodeDecodeError, ValueError) as error:
        print(f"SoraCloud proof catalog guard failed: {error}")
        return 1
    print(
        "SoraCloud proof catalog passed: "
        f"{report['case_count']} logical cases, {report['test_count']} named tests, "
        f"{report['opening_rust_lines']} -> {report['closing_rust_lines']} Rust lines "
        f"(net -{report['net_reduction']})"
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
