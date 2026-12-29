#!/usr/bin/env python3
"""Authenticate the Connect bridge logical-case registry without invoking Cargo."""

from __future__ import annotations

import argparse
import csv
import hashlib
import json
import re
from pathlib import Path


ROOT = Path(__file__).resolve().parents[1]
MAIN = Path("crates/connect_norito_bridge/src/lib.rs")
SOURCES = {
    MAIN: (26_631, "c3a46477cd6ce5faa8ef5a2b6b7ea11dc157c22d6c1b7dea2c8ff9c9ed5d8633"),
    Path("crates/connect_norito_bridge/src/validation_fee_policy_proof_bridge_tests.rs"): (
        8,
        "24f3054a7adf93d1eb34f416a0eb0a483ebdc040b2a2859e9c51ea1e001aff5c",
    ),
    Path("crates/connect_norito_bridge/src/connect_approval_ffi_tests.rs"): (
        3,
        "828817c51cce180b332131f5e5616cbfbe0bbb2a2ff1d27cc3b8c60018d63b47",
    ),
    Path("crates/connect_norito_bridge/src/bridge_tail_tests.rs"): (
        143,
        "1fb7721c3fe9df3caea394f06de9c429821fbc2938be6d79635669ade7cd79fc",
    ),
    Path("crates/connect_norito_bridge/src/sorafs_tests.rs"): (
        105,
        "4b47a8dfd266e6892133433f5211dacbf34e2ab2e95aa9750ee2d3a1b041dfc4",
    ),
}
OPENING_LINES = 36_878
GROSS_DELETION = 10_491
REPLACEMENT = 503
NET_REDUCTION = 9_988
ASSET = Path(
    "crates/connect_norito_bridge/src/connect_bridge_logical_case_inventory.v1.tsv"
)
ASSET_BYTES = 76_693
ASSET_SHA256 = "e5429e221cf8fe4acc64d3aa8f885f50fbfa1234897b7ca8132510e2a529f11b"
LOGICAL_CASES = 246
REGISTRY_CASES = 242
EXTERNAL_WRAPPERS = {
    "native_signer_jni_contract_revision_is_the_v5_network_id_hard_cut",
    "privacy_compiled_profile_catalog_ffi_initializes_from_small_stack_in_fresh_process",
    "recursive_spend_v4_production_feature_installs_and_executes_real_release",
    "recursive_spend_v4_prover_and_terminal_verifier_lifetimes_do_not_overlap",
}
AGGREGATES = {
    "inventory": "f78ae4a694bb8c67e9733083974356dadcc499de5d3f0465e739b04057eddd8b",
    "names": "a25809b57268dc43436bc42838d4fd48c90dd001fa3f886c0ae154c88fdcfb8f",
    "attrs": "9d48b26991dbd2493432edb18c7f1dc95115d25de37216bae8cee97207954d96",
    "bodies": "c197b005416454a006d87da698ff831a2f0d75629dd828a1d8e806ff6c630b2c",
    "assertions": "494274bda37bbfa52844b9d8378fb82517460595881dff2a2368d1e3b2bdffa6",
    "external": "756622f5ac1fe620115c5e84fd5518c933f02fc38c8a131682f453ec952459df",
}
FIELDS = [
    "target_id",
    "opening_name",
    "source_path",
    "path_ordinal",
    "mode",
    "disposition",
    "attr_sha256",
    "body_sha256",
    "assertion_sha256",
    "assertion_count",
]
CALL = re.compile(
    r'connect_bridge_logical_case!\((?P<attrs>.*?)\s+sync\s+'
    r'(?P<id>connect_bridge_case_\d{4}),\s+"(?P<name>[^"]+)",\s+'
    r'"(?P<path>[^"]+)",\s+"(?P<attr>[0-9a-f]{64})",\s+'
    r'"(?P<body>[0-9a-f]{64})",\s+"(?P<assertion>[0-9a-f]{64})",\s+'
    r'(?P<count>\d+)\s+=>',
    re.DOTALL,
)
OPERATIONAL_ROOTS = (".github", "ci", "scripts", "formal", "python", "pytests")


def _sha256(payload: bytes) -> str:
    return hashlib.sha256(payload).hexdigest()


def _regular(root: Path, relative: Path) -> tuple[bytes, str]:
    path = root / relative
    if path.is_symlink() or not path.is_file():
        raise ValueError(f"required registry input is not a regular file: {relative}")
    payload = path.read_bytes()
    try:
        text = payload.decode("utf-8")
    except UnicodeDecodeError as error:
        raise ValueError(f"registry input is not UTF-8: {relative}") from error
    return payload, text


def _hash_json(value: object) -> str:
    return _sha256(json.dumps(value, separators=(",", ":")).encode())


def _load_asset(text: str) -> tuple[dict[str, str], list[dict[str, str]]]:
    comments: dict[str, str] = {}
    table: list[str] = []
    for line in text.splitlines():
        if line.startswith("# ") and "=" in line:
            key, value = line[2:].split("=", 1)
            comments[key] = value
        elif not line.startswith("#"):
            table.append(line)
    reader = csv.DictReader(table, delimiter="\t")
    if reader.fieldnames != FIELDS:
        raise ValueError(f"{ASSET}: unexpected schema {reader.fieldnames!r}")
    return comments, list(reader)


def _scan_new_selectors(root: Path, internal_names: set[str]) -> set[str]:
    excluded = {
        (root / ASSET).resolve(),
        (root / "scripts/check_connect_bridge_logical_registry.py").resolve(),
        (root / "scripts/tests/check_connect_bridge_logical_registry_test.py").resolve(),
    }
    hits: set[str] = set()
    for name in OPERATIONAL_ROOTS:
        scan_root = root / name
        if not scan_root.exists():
            continue
        candidates = [scan_root] if scan_root.is_file() else scan_root.rglob("*")
        for path in candidates:
            if not path.is_file() or path.resolve() in excluded:
                continue
            if any(part in {"target", "vendor", ".git", "node_modules"} for part in path.parts):
                continue
            try:
                identifiers = set(re.findall(r"\b[A-Za-z_][A-Za-z0-9_]*\b", path.read_text()))
            except (OSError, UnicodeDecodeError):
                continue
            hits.update(identifiers & internal_names)
    return hits


def check(root: Path) -> list[str]:
    """Return deterministic violations for the package-local bridge registry."""

    root = root.resolve()
    errors: list[str] = []
    texts: dict[Path, str] = {}
    for relative, (expected_lines, expected_sha) in SOURCES.items():
        try:
            payload, text = _regular(root, relative)
        except ValueError as error:
            errors.append(str(error))
            continue
        texts[relative] = text
        actual_lines = len(text.splitlines())
        if actual_lines != expected_lines:
            errors.append(f"{relative}: expected {expected_lines} lines, found {actual_lines}")
        actual_sha = _sha256(payload)
        if actual_sha != expected_sha:
            errors.append(
                f"{relative}: SHA-256 mismatch: expected {expected_sha}, found {actual_sha}"
            )
    try:
        asset_payload, asset_text = _regular(root, ASSET)
    except ValueError as error:
        errors.append(str(error))
        return errors
    if len(asset_payload) != ASSET_BYTES:
        errors.append(f"{ASSET}: expected {ASSET_BYTES} bytes, found {len(asset_payload)}")
    actual_asset_sha = _sha256(asset_payload)
    if actual_asset_sha != ASSET_SHA256:
        errors.append(
            f"{ASSET}: SHA-256 mismatch: expected {ASSET_SHA256}, found {actual_asset_sha}"
        )
    try:
        comments, rows = _load_asset(asset_text)
    except ValueError as error:
        errors.append(str(error))
        return errors
    if len(rows) != LOGICAL_CASES:
        errors.append(f"{ASSET}: expected {LOGICAL_CASES} rows, found {len(rows)}")
    for key, expected in AGGREGATES.items():
        if comments.get(f"{key}_sha256") != expected:
            errors.append(f"{ASSET}: {key} aggregate header is not authenticated")
    if comments.get("opening_family_rust_lines") != str(OPENING_LINES):
        errors.append(f"{ASSET}: opening line provenance is not authenticated")

    registry = [row for row in rows if row["disposition"] == "registry"]
    external = [row for row in rows if row["disposition"] == "external_wrapper"]
    unknown = [row for row in rows if row["disposition"] not in {"registry", "external_wrapper"}]
    if unknown:
        errors.append(f"{ASSET}: unsupported dispositions are present")
    if len(registry) != REGISTRY_CASES:
        errors.append(f"{ASSET}: expected {REGISTRY_CASES} registry rows, found {len(registry)}")
    if len(external) != len(EXTERNAL_WRAPPERS):
        errors.append(
            f"{ASSET}: expected {len(EXTERNAL_WRAPPERS)} external rows, found {len(external)}"
        )
    expected_ids = [f"connect_bridge_case_{index:04d}" for index in range(1, REGISTRY_CASES + 1)]
    if [row["target_id"] for row in registry] != expected_ids:
        errors.append(f"{ASSET}: stable IDs must be sequential in opening order")
    if {row["opening_name"] for row in external} != EXTERNAL_WRAPPERS:
        errors.append(f"{ASSET}: external wrapper inventory changed")
    if any(row["target_id"] != row["opening_name"] for row in external):
        errors.append(f"{ASSET}: external wrapper targets must retain their opening names")
    if any(row["mode"] != "sync" for row in rows):
        errors.append(f"{ASSET}: bridge inventory must remain entirely synchronous")
    allowed_paths = {str(path.name) for path in SOURCES}
    if any(row["source_path"] not in allowed_paths for row in rows):
        errors.append(f"{ASSET}: a row escapes the governed source closure")
    keys = [(row["source_path"], row["path_ordinal"]) for row in rows]
    if len(keys) != len(set(keys)):
        errors.append(f"{ASSET}: source ordinal keys must be unique")

    cases = [
        [
            row["target_id"],
            row["opening_name"],
            row["source_path"],
            int(row["path_ordinal"]),
            row["mode"],
            row["attr_sha256"],
            row["body_sha256"],
            row["assertion_sha256"],
            int(row["assertion_count"]),
        ]
        for row in registry
    ]
    derived = {
        "inventory": _hash_json(cases),
        "names": _hash_json([row[1] for row in cases]),
        "attrs": _hash_json([row[5] for row in cases]),
        "bodies": _hash_json([row[6] for row in cases]),
        "assertions": _hash_json([[row[7], row[8]] for row in cases]),
        "external": _hash_json(sorted(EXTERNAL_WRAPPERS)),
    }
    if derived != AGGREGATES:
        errors.append(f"{ASSET}: aggregate hashes do not match the row inventory")

    combined = "\n".join(texts.get(path, "") for path in SOURCES)
    matches = list(CALL.finditer(combined))
    if len(matches) != REGISTRY_CASES:
        errors.append(f"expected {REGISTRY_CASES} typed invocations, found {len(matches)}")
    observed = {
        match["id"]: (
            match["name"],
            match["path"],
            match["attr"],
            match["body"],
            match["assertion"],
            int(match["count"]),
        )
        for match in matches
    }
    expected = {
        row["target_id"]: (
            row["opening_name"],
            row["source_path"],
            row["attr_sha256"],
            row["body_sha256"],
            row["assertion_sha256"],
            int(row["assertion_count"]),
        )
        for row in registry
    }
    if observed != expected:
        errors.append("typed source invocations do not match the package inventory")
    for name in EXTERNAL_WRAPPERS:
        count = len(
            re.findall(
                rf"(?m)^[ \t]*(?:(?:pub(?:\([^)]*\))?|async|const|unsafe)\s+)*"
                rf"fn\s+{re.escape(name)}\s*\(",
                combined,
            )
        )
        if count != 1:
            errors.append(f"external wrapper {name} must have one literal definition, found {count}")
    internal_names = {row["opening_name"] for row in registry}
    for name in internal_names:
        if re.search(
            rf"(?m)^[ \t]*(?:(?:pub(?:\([^)]*\))?|async|const|unsafe)\s+)*"
            rf"fn\s+{re.escape(name)}\s*\(",
            combined,
        ):
            errors.append(f"internal opening name {name} must map only to its stable ID")
    selector_hits = _scan_new_selectors(root, internal_names)
    if selector_hits:
        errors.append(
            "internalized bridge names became operational selectors: "
            + ", ".join(sorted(selector_hits))
        )
    main = texts.get(MAIN, "")
    if main.count('include_str!("connect_bridge_logical_case_inventory.v1.tsv")') != 1:
        errors.append("logical inventory must have exactly one include_str! consumer")
    if ASSET_SHA256 not in main:
        errors.append(f"{MAIN}: missing exact logical-inventory SHA-256")
    if main.count("macro_rules! connect_bridge_logical_case") != 1:
        errors.append(f"{MAIN}: expected exactly one typed registry macro")
    closing_lines = sum(lines for lines, _ in SOURCES.values())
    if OPENING_LINES - closing_lines != NET_REDUCTION:
        errors.append("opening/closing line accounting is inconsistent")
    if GROSS_DELETION - REPLACEMENT != NET_REDUCTION:
        errors.append("gross/replacement/net accounting is inconsistent")
    return errors


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root", type=Path, default=ROOT)
    args = parser.parse_args()
    errors = check(args.root)
    if errors:
        print("Connect bridge logical-registry violations:")
        for error in errors:
            print(f"  - {error}")
        return 1
    print(
        "Connect bridge logical registry passed: "
        f"{LOGICAL_CASES} cases, {REGISTRY_CASES} stable IDs, "
        f"{len(EXTERNAL_WRAPPERS)} external wrappers, {NET_REDUCTION} Rust lines removed"
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
