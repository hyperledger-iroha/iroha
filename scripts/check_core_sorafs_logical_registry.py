#!/usr/bin/env python3
"""Verify the source-bound Core SoraFS logical-test registry without Cargo."""

from __future__ import annotations

import argparse
import csv
import hashlib
import json
import re
import sys
from pathlib import Path


ROOT = Path(__file__).resolve().parents[1]
MAIN = Path("crates/iroha_core/src/smartcontracts/isi/sorafs.rs")
SOURCES = {
    MAIN: (9_885, "e78581d7813eba49071418bcc807fcf0fa74761f20b0b9451f07b234fa3a83fd"),
    Path("crates/iroha_core/src/smartcontracts/isi/sorafs/core_ratio_and_repair_tests.rs"): (
        113,
        "7a177f72d919f89694542c874dc0b506286bee0495e4d4b62c720577f8746753",
    ),
    Path("crates/iroha_core/src/smartcontracts/isi/sorafs/musubi_replication_order_tests.rs"): (
        3,
        "346740e6382b7ea5f0f8e31093f61150ba05dd4e06659f5b7a3aaba9c95f48a3",
    ),
    Path("crates/iroha_core/src/smartcontracts/isi/sorafs/storage_class_default_test.rs"): (
        3,
        "f01d9497945bfac0cabe24c328d720f7eb69bdb2ca7fa56434cc5fee335cad38",
    ),
}
ASSET = Path("crates/iroha_core/src/smartcontracts/isi/sorafs/sorafs_logical_case_inventory.v1.tsv")
ASSET_BYTES = 57_904
ASSET_SHA256 = "313d6aaf5beb3f7e74020c0b2b8f1c34d0fec395bdb3fbefaaf64302e518ea63"
OPENING_LINES = 16_903
GROSS_DELETION = 7_664
REPLACEMENT = 756
CANDIDATE_CLOSING_LINES = 9_995
CANDIDATE_NET_REDUCTION = 6_908
RECONCILED_LINE_DELTA = 9
NET_REDUCTION = 6_899
# Immutable reconciliation provenance. The source seal above binds the compact
# assertion stream after the production body was ported from the upstream tip.
OPENING_TREE = "76bdfc35d0ceb3e4552e59f8f5331d1e15f0f991"
CANDIDATE_TREE = "1053cdfe4eaa4f9b5d45acfa8c58ab4546304495"
CANDIDATE_MAIN_BLOB = "e1732d7dc33be3dbfe2e5826ceacfd3bed71e624"
UPSTREAM_TIP = "c2599ce52c4f66162bbebfb99961e04c63b10410"
UPSTREAM_MAIN_BLOB = "6d4d33e2e21f706b70fbbe956ed956324fdf707f"
SEMANTIC_COMMITS = (
    "66282fbaa4b82477c9cb8fc9442403d99c21ef1b",
    "6dada1b544fe121c813cb6b8916be729deae4eaa",
)
LOGICAL_CASES = 184
REGISTRY_CASES = 163
AGGREGATES = {
    "inventory": "e525cef9a2d3e0060accce944e16496a48d4c9942cd79e86425dabb0bb81b00d",
    "names": "de542824c2be3c7ac291b00b9ac681b2e45369efee205e528b50d2861cad3761",
    "attrs": "35304fe711941ce824cfdbb9261ec2e06a8bf2546384f67b95e76cf2c17b4ea8",
    "bodies": "70ad8ad2bd859bd3d6a9b62f7d13da34f48f92213ebd804acffc2ae931dfb93b",
    "assertions": "b51a578ef664a34f5050a878af9871d1f72ffe3507502f2657ea3802691c0b8c",
    "external": "3a3d66f187195200f1b3f636c337345efc0078597996ca41efaba8ba694e9348",
}
FIELDS = (
    "target_id", "opening_name", "source_path", "path_ordinal", "mode",
    "disposition", "attr_sha256", "body_sha256", "assertion_sha256",
    "assertion_count",
)
CALL = re.compile(
    r'core_sorafs_logical_case!\((?P<attrs>.*?)\s+sync\s+'
    r'(?P<id>core_sorafs_case_\d{4}),\s+"(?P<name>[^"]+)",\s+'
    r'"(?P<path>[^"]+)",\s+"(?P<attr>[0-9a-f]{64})",\s+'
    r'"(?P<body>[0-9a-f]{64})",\s+"(?P<assertion>[0-9a-f]{64})",\s+'
    r'(?P<count>\d+)\s+=>', re.DOTALL,
)


def _sha(payload: bytes) -> str:
    return hashlib.sha256(payload).hexdigest()


def _json_sha(value: object) -> str:
    return _sha(json.dumps(value, separators=(",", ":")).encode())


def _read(root: Path, relative: Path) -> tuple[bytes, str]:
    path = root / relative
    if path.is_symlink() or not path.is_file():
        raise ValueError(f"missing or non-regular input: {relative}")
    payload = path.read_bytes()
    return payload, payload.decode()


def _asset_rows(text: str) -> tuple[dict[str, str], list[dict[str, str]]]:
    headers: dict[str, str] = {}
    table: list[str] = []
    for line in text.splitlines():
        if line.startswith("# ") and "=" in line:
            key, value = line[2:].split("=", 1)
            headers[key] = value
        elif not line.startswith("#"):
            table.append(line)
    reader = csv.DictReader(table, delimiter="\t")
    if tuple(reader.fieldnames or ()) != FIELDS:
        raise ValueError(f"unexpected inventory schema: {reader.fieldnames!r}")
    return headers, list(reader)


def _new_operational_selectors(root: Path, internal: set[str]) -> set[str]:
    excluded = {
        (root / ASSET).resolve(),
        (root / "scripts/check_core_sorafs_logical_registry.py").resolve(),
        (root / "scripts/tests/check_core_sorafs_logical_registry_test.py").resolve(),
    }
    hits: set[str] = set()
    for name in (".github", "ci", "scripts", "formal", "specs"):
        base = root / name
        if not base.exists():
            continue
        for path in base.rglob("*"):
            if not path.is_file() or path.resolve() in excluded:
                continue
            if any(part in {"target", "vendor", ".git", "node_modules"} for part in path.parts):
                continue
            try:
                words = set(re.findall(r"\b[A-Za-z_][A-Za-z0-9_]*\b", path.read_text()))
            except (OSError, UnicodeDecodeError):
                continue
            hits.update(words & internal)
    return hits


def check(root: Path) -> list[str]:
    """Return deterministic registry violations."""

    root = root.resolve()
    errors: list[str] = []
    texts: dict[Path, str] = {}
    for relative, (lines, expected_sha) in SOURCES.items():
        try:
            payload, text = _read(root, relative)
        except (ValueError, UnicodeDecodeError) as error:
            errors.append(str(error)); continue
        texts[relative] = text
        if len(text.splitlines()) != lines:
            errors.append(f"{relative}: line count drifted")
        if _sha(payload) != expected_sha:
            errors.append(f"{relative}: SHA-256 mismatch")
    try:
        payload, asset_text = _read(root, ASSET)
        headers, rows = _asset_rows(asset_text)
    except (ValueError, UnicodeDecodeError) as error:
        errors.append(str(error)); return errors
    if len(payload) != ASSET_BYTES or _sha(payload) != ASSET_SHA256:
        errors.append(f"{ASSET}: byte identity drifted")
    if len(rows) != LOGICAL_CASES:
        errors.append(f"{ASSET}: expected {LOGICAL_CASES} cases, found {len(rows)}")
    if headers.get("opening_family_rust_lines") != str(OPENING_LINES):
        errors.append(f"{ASSET}: opening provenance drifted")
    for key, value in AGGREGATES.items():
        if headers.get(f"{key}_sha256") != value:
            errors.append(f"{ASSET}: {key} header drifted")
    registry = [row for row in rows if row["disposition"] == "registry"]
    external = [row for row in rows if row["disposition"] == "external_wrapper"]
    if len(registry) != REGISTRY_CASES or len(external) != LOGICAL_CASES - REGISTRY_CASES:
        errors.append(f"{ASSET}: registry/external partition drifted")
    if [row["target_id"] for row in registry] != [
        f"core_sorafs_case_{index:04d}" for index in range(1, REGISTRY_CASES + 1)
    ]:
        errors.append(f"{ASSET}: stable IDs are not sequential")
    if any(row["mode"] != "sync" for row in rows):
        errors.append(f"{ASSET}: signature mode drifted")
    allowed = {path.name for path in SOURCES}
    if any(row["source_path"] not in allowed for row in rows):
        errors.append(f"{ASSET}: a row escapes the governed closure")
    cases = [[
        row["target_id"], row["opening_name"], row["source_path"],
        int(row["path_ordinal"]), row["mode"], row["attr_sha256"],
        row["body_sha256"], row["assertion_sha256"], int(row["assertion_count"]),
    ] for row in registry]
    derived = {
        "inventory": _json_sha(cases), "names": _json_sha([row[1] for row in cases]),
        "attrs": _json_sha([row[5] for row in cases]),
        "bodies": _json_sha([row[6] for row in cases]),
        "assertions": _json_sha([[row[7], row[8]] for row in cases]),
        "external": _json_sha(sorted(row["opening_name"] for row in external)),
    }
    if derived != AGGREGATES:
        errors.append(f"{ASSET}: row aggregates drifted")
    combined = "\n".join(texts.get(path, "") for path in SOURCES)
    observed = {match["id"]: (
        match["name"], match["path"], match["attr"], match["body"],
        match["assertion"], int(match["count"]),
    ) for match in CALL.finditer(combined)}
    expected = {row["target_id"]: (
        row["opening_name"], row["source_path"], row["attr_sha256"],
        row["body_sha256"], row["assertion_sha256"], int(row["assertion_count"]),
    ) for row in registry}
    if observed != expected:
        errors.append("typed source invocations do not match the inventory")
    for row in external:
        count = len(re.findall(rf"(?m)^[ \t]*fn\s+{re.escape(row['opening_name'])}\s*\(", combined))
        if count != 1:
            errors.append(f"external wrapper {row['opening_name']} must remain literal once")
    internal = {row["opening_name"] for row in registry}
    if any(re.search(rf"(?m)^[ \t]*fn\s+{re.escape(name)}\s*\(", combined) for name in internal):
        errors.append("an internal opening name remains a literal function")
    selectors = _new_operational_selectors(root, internal)
    if selectors:
        errors.append("internal names became operational selectors: " + ", ".join(sorted(selectors)))
    main = texts.get(MAIN, "")
    if main.count('include_str!("sorafs/sorafs_logical_case_inventory.v1.tsv")') != 1:
        errors.append("inventory must have exactly one source consumer")
    if ASSET_SHA256 not in main or main.count("macro_rules! core_sorafs_logical_case") != 1:
        errors.append(f"{MAIN}: registry binding drifted")
    closing = sum(value[0] for value in SOURCES.values())
    if (
        OPENING_LINES - CANDIDATE_CLOSING_LINES != CANDIDATE_NET_REDUCTION
        or GROSS_DELETION - REPLACEMENT != CANDIDATE_NET_REDUCTION
        or closing - CANDIDATE_CLOSING_LINES != RECONCILED_LINE_DELTA
        or OPENING_LINES - closing != NET_REDUCTION
    ):
        errors.append("line accounting drifted")
    return errors


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root", type=Path, default=ROOT)
    errors = check(parser.parse_args().root)
    if errors:
        for error in errors:
            print(f"error: {error}", file=sys.stderr)
        return 1
    print(
        f"Core SoraFS logical registry passed: {LOGICAL_CASES} cases, "
        f"{REGISTRY_CASES} stable IDs, {NET_REDUCTION} Rust lines removed"
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
