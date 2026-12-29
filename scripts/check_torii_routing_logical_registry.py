#!/usr/bin/env python3
"""Authenticate the current-aware Torii routing logical-case registry."""

from __future__ import annotations

import argparse
import csv
import hashlib
import re
from pathlib import Path


ROOT = Path(__file__).resolve().parents[1]
MAIN = Path("crates/iroha_torii/src/routing.rs")
ROUTED_READS_WRAPPER = Path("crates/iroha_torii/src/tests/lib_routed_reads.rs")
ROUTED_READS_PARTS = (
    Path("crates/iroha_torii/src/tests/lib_routed_reads/part_1.rs"),
    Path("crates/iroha_torii/src/tests/lib_routed_reads/part_2.rs"),
    Path("crates/iroha_torii/src/tests/lib_routed_reads/fanout_memory_bounds.rs"),
)
SOURCES = {
    MAIN: (57_176, "88ed175c1578f31f3c52da3c011346398d95ae08f0432babb8929b9f299557b1"),
    Path("crates/iroha_torii/src/routing/adapter_filter_tests.rs"): (
        102,
        "953f958b17d542a4c6c71f0c1eb31679584ea73310911d1e763003cb04c25464",
    ),
    Path("crates/iroha_torii/src/routing/status_visibility.rs"): (
        15,
        "29a175997ae74313cce37dd3a2664618c42cf319a24a391e15ddd43f423cf961",
    ),
    Path(
        "crates/iroha_torii/src/routing/"
        "transaction_admission_domain_source_tests.rs"
    ): (16, "64172f4d1e3b987fd34f7c1b40af9d4f3b4414e3961afc32dbb9cb0a88be2047"),
    Path("crates/iroha_torii/src/routing/version_and_status_visibility.rs"): (
        68,
        "94b4c5cd2e050bb0e473e437a6c958564cd395216a15427204857ae5580f8fc4",
    ),
}
OPENING = {
    MAIN: (72_531, "07a5b7d0cb95a1d14124ad9fe0cb051b750bd5932602091c8b3b8e2cfd4bc3d8"),
    Path("crates/iroha_torii/src/routing/adapter_filter_tests.rs"): (
        271,
        "ff479cc1fe57b48f43aeab8ab29717c5d4c6105e08f4310bf9a216df43b3d52d",
    ),
    Path("crates/iroha_torii/src/routing/status_visibility.rs"): (
        16,
        "23c61aba42992f9966a18b0d6ed7ad8c97b343b914cc00af091243e73eb28a91",
    ),
    Path(
        "crates/iroha_torii/src/routing/"
        "transaction_admission_domain_source_tests.rs"
    ): (65, "7d2bc69ac8fc960562b4ec7a484ba04b9a1745793167d83bb33b536fa51f09eb"),
    Path("crates/iroha_torii/src/routing/version_and_status_visibility.rs"): (
        145,
        "25ae5182a2284cb418fb540a92f28047f99125cbf227d81d37f14ad21a03088f",
    ),
}
V1 = Path("crates/iroha_torii/src/routing/logical_case_inventory.tsv")
V2 = Path("crates/iroha_torii/src/routing/logical_case_inventory.v2.tsv")
EXPECTED_V1_BYTES = 106_311
EXPECTED_V1_SHA256 = "a8fcf03fb348b660715deab55d3c9b153093f6fa9abc779227c573175ff445ba"
EXPECTED_V2_BYTES = 162_881
EXPECTED_V2_SHA256 = "6a4df9606cf13709a1d4f3c21bd5166bc307766d0cb40da4c8f8bb6cd8126a9c"
EXPECTED_LOGICAL_CASES = 529
EXPECTED_CURRENT_TARGETS = 499
EXPECTED_STABLE_CASES = 462
EXPECTED_EXTERNAL_WRAPPERS = 37
EXPECTED_GROSS_DELETION = 16_152
EXPECTED_REPLACEMENT = 501
EXPECTED_NET_REDUCTION = 15_651
EXPECTED_COLUMN_HASHES = {
    "current_target": "281397f7b29a21915a74a30d99269c8f26ffb932be320b7f292251513baa0560",
    "classification": "5f8cec9ff9115d2a649a27c2cfc6b298d81c3939e6a6405cf26ce695ad3fc691",
    "candidate_target": "3a678a7562cd857f592a1a5e1b8c36f0071a992326529789e3f87663de2e9363",
    "source_path": "1974ac82a175bd991d38566cc1885dcf7aa30b258bd28e4328ba9c8fe0fe5831",
    "signature_kind": "7d2ceba731ff91393afe8ab4d52e1eb9ca7ba9776bb87212e31ce125f4002071",
    "attribute_sha256": "2b619550cd21505a8930aeca4fdcab001eed75dae87be3dcba2fc97f728b4144",
    "body_token_sha256": "7b7b2a5f39ebb89c3384a4d3acecdba1ac446954dcd5fea7bce22602b6faf414",
    "assertion_token_sha256": "d73cbdbe5c3429dcaf1c77b3c368aacbf81af68de5e29ce545f25d47bd5eba2d",
}
FIELDS = list(EXPECTED_COLUMN_HASHES)
CASE_PATTERN = re.compile(
    r"routing_logical_case_v2!\((?P<signature>plain|async);\s*"
    r"(?P<attrs>.*?)\s+(?P<case_id>routing_case_v2_\d{4}),\s*"
    r'"(?P<opening_name>[A-Za-z0-9_]+)",\s*'
    r'"(?P<attr_sha>[0-9a-f]{64})",\s*'
    r'"(?P<body_sha>[0-9a-f]{64})",\s*'
    r'"(?P<assertion_sha>[0-9a-f]{64})"\s*=>',
    re.DOTALL,
)


def _sha256(payload: bytes) -> str:
    return hashlib.sha256(payload).hexdigest()


def _read_regular(root: Path, relative: Path) -> tuple[bytes, str]:
    path = root / relative
    if path.is_symlink() or not path.is_file():
        raise ValueError(f"required registry input is not a regular file: {relative}")
    payload = path.read_bytes()
    try:
        text = payload.decode("utf-8")
    except UnicodeDecodeError as error:
        raise ValueError(f"registry input is not UTF-8: {relative}") from error
    return payload, text


def _column_hash(rows: list[dict[str, str]], field: str) -> str:
    payload = "".join(f"{row[field]}\n" for row in rows).encode()
    return _sha256(payload)


def _scan_new_selectors(root: Path, internal_names: set[str]) -> set[str]:
    """Find newly operationalized opening names outside the governed family."""

    if not (root / "status.md").is_file():
        return set()
    roots = [root / name for name in (".github", "scripts", "formal", "specs")]
    roots.extend(root / name for name in ("status.md", "roadmap.md"))
    excluded = {
        (root / V1).resolve(),
        (root / V2).resolve(),
        (root / "scripts/check_torii_routing_logical_registry.py").resolve(),
        (root / "scripts/tests/check_torii_routing_logical_registry_test.py").resolve(),
    }
    hits: set[str] = set()
    for scan_root in roots:
        candidates = [scan_root] if scan_root.is_file() else scan_root.rglob("*")
        for path in candidates:
            if not path.is_file() or path.resolve() in excluded:
                continue
            if any(part in {"target", "vendor", ".git", "node_modules"} for part in path.parts):
                continue
            try:
                text = path.read_text()
            except (OSError, UnicodeDecodeError):
                continue
            identifiers = set(re.findall(r"\b[A-Za-z_][A-Za-z0-9_]*\b", text))
            hits.update(identifiers & internal_names)
    return hits


def check(root: Path) -> list[str]:
    """Return deterministic violations for the checked routing registry."""

    root = root.resolve()
    errors: list[str] = []
    source_texts: dict[Path, str] = {}
    for relative, (expected_lines, expected_sha) in SOURCES.items():
        try:
            payload, text = _read_regular(root, relative)
        except ValueError as error:
            errors.append(str(error))
            continue
        source_texts[relative] = text
        lines = len(text.splitlines())
        if lines != expected_lines:
            errors.append(f"{relative}: expected {expected_lines} lines, found {lines}")
        actual_sha = _sha256(payload)
        if actual_sha != expected_sha:
            errors.append(
                f"{relative}: SHA-256 mismatch: expected {expected_sha}, found {actual_sha}"
            )

    try:
        _, routed_reads_wrapper = _read_regular(root, ROUTED_READS_WRAPPER)
    except ValueError as error:
        errors.append(str(error))
    else:
        routed_read_markers = [
            f'include!("lib_routed_reads/{part.name}");' for part in ROUTED_READS_PARTS
        ]
        if any(routed_reads_wrapper.count(marker) != 1 for marker in routed_read_markers):
            errors.append("routed-read split files must each have one include! consumer")
        elif [routed_reads_wrapper.index(marker) for marker in routed_read_markers] != sorted(
            routed_reads_wrapper.index(marker) for marker in routed_read_markers
        ):
            errors.append("routed-read split include order drifted")
    for relative in ROUTED_READS_PARTS:
        try:
            _read_regular(root, relative)
        except ValueError as error:
            errors.append(str(error))

    assets: dict[Path, tuple[int, str]] = {
        V1: (EXPECTED_V1_BYTES, EXPECTED_V1_SHA256),
        V2: (EXPECTED_V2_BYTES, EXPECTED_V2_SHA256),
    }
    asset_text: dict[Path, str] = {}
    for relative, (expected_bytes, expected_sha) in assets.items():
        try:
            payload, text = _read_regular(root, relative)
        except ValueError as error:
            errors.append(str(error))
            continue
        asset_text[relative] = text
        if len(payload) != expected_bytes:
            errors.append(f"{relative}: expected {expected_bytes} bytes, found {len(payload)}")
        actual_sha = _sha256(payload)
        if actual_sha != expected_sha:
            errors.append(
                f"{relative}: SHA-256 mismatch: expected {expected_sha}, found {actual_sha}"
            )
    if V1 not in asset_text or V2 not in asset_text:
        return errors

    v1_rows = list(csv.DictReader(asset_text[V1].splitlines(), delimiter="\t"))
    if len(v1_rows) != EXPECTED_LOGICAL_CASES:
        errors.append(f"{V1}: expected {EXPECTED_LOGICAL_CASES} logical cases, found {len(v1_rows)}")
    reader = csv.DictReader(asset_text[V2].splitlines(), delimiter="\t")
    if reader.fieldnames != FIELDS:
        errors.append(f"{V2}: unexpected schema {reader.fieldnames!r}")
        return errors
    rows = list(reader)
    if len(rows) != EXPECTED_CURRENT_TARGETS:
        errors.append(f"{V2}: expected {EXPECTED_CURRENT_TARGETS} targets, found {len(rows)}")
    for field, expected_hash in EXPECTED_COLUMN_HASHES.items():
        actual_hash = _column_hash(rows, field)
        if actual_hash != expected_hash:
            errors.append(
                f"{V2}: {field} inventory mismatch: expected {expected_hash}, found {actual_hash}"
            )

    internal = [row for row in rows if row["classification"] == "internal"]
    external = [row for row in rows if row["classification"] == "external"]
    if len(internal) != EXPECTED_STABLE_CASES:
        errors.append(f"{V2}: expected {EXPECTED_STABLE_CASES} internal cases, found {len(internal)}")
    if len(external) != EXPECTED_EXTERNAL_WRAPPERS:
        errors.append(
            f"{V2}: expected {EXPECTED_EXTERNAL_WRAPPERS} external wrappers, found {len(external)}"
        )
    expected_ids = [f"routing_case_v2_{index:04d}" for index in range(1, 463)]
    if [row["candidate_target"] for row in internal] != expected_ids:
        errors.append(f"{V2}: stable case IDs must be sequential and ordered")
    if any(row["candidate_target"] != row["current_target"] for row in external):
        errors.append(f"{V2}: external wrapper names must remain exact")
    if any(row["signature_kind"] not in {"plain", "async"} for row in rows):
        errors.append(f"{V2}: unsupported signature kind")
    if any(Path(row["source_path"]) not in SOURCES for row in rows):
        errors.append(f"{V2}: source path escapes the governed family")

    combined = "\n".join(source_texts.values())
    matches = list(CASE_PATTERN.finditer(combined))
    if len(matches) != EXPECTED_STABLE_CASES:
        errors.append(
            f"expected {EXPECTED_STABLE_CASES} typed case invocations, found {len(matches)}"
        )
    observed = {
        match["case_id"]: (
            match["opening_name"],
            match["signature"],
            match["attr_sha"],
            match["body_sha"],
            match["assertion_sha"],
        )
        for match in matches
    }
    expected = {
        row["candidate_target"]: (
            row["current_target"],
            row["signature_kind"],
            row["attribute_sha256"],
            row["body_token_sha256"],
            row["assertion_token_sha256"],
        )
        for row in internal
    }
    if observed != expected:
        errors.append("typed source invocations do not match the v2 inventory")

    for row in external:
        count = len(re.findall(rf"\bfn\s+{re.escape(row['current_target'])}\s*\(", combined))
        if count != 1:
            errors.append(
                f"external wrapper {row['current_target']} must have one literal definition, found {count}"
            )
    internal_names = {row["current_target"] for row in internal}
    for name in internal_names:
        if re.search(rf"\bfn\s+{re.escape(name)}\s*\(", combined):
            errors.append(f"internal opening name {name} must map only to its stable ID")
    selector_hits = _scan_new_selectors(root, internal_names)
    if selector_hits:
        errors.append(
            "internalized routing names became operational selectors: "
            + ", ".join(sorted(selector_hits))
        )

    if combined.count('include_str!("routing/logical_case_inventory.v2.tsv")') != 1:
        errors.append("v2 inventory must have exactly one include_str! consumer")
    if EXPECTED_V2_SHA256 not in source_texts.get(MAIN, ""):
        errors.append(f"{MAIN}: missing exact v2 inventory SHA-256")
    if "macro_rules! routing_logical_case_v2" not in source_texts.get(MAIN, ""):
        errors.append(f"{MAIN}: typed registry macro is missing")

    opening_lines = sum(value[0] for value in OPENING.values())
    closing_lines = sum(value[0] for value in SOURCES.values())
    if opening_lines - closing_lines != EXPECTED_NET_REDUCTION:
        errors.append("opening/closing line accounting is inconsistent")
    if EXPECTED_GROSS_DELETION - EXPECTED_REPLACEMENT != EXPECTED_NET_REDUCTION:
        errors.append("gross/replacement/net accounting is inconsistent")
    return errors


def main() -> int:
    parser = argparse.ArgumentParser(
        description="Verify the Torii routing logical-case registry"
    )
    parser.add_argument("--root", type=Path, default=ROOT)
    args = parser.parse_args()
    errors = check(args.root)
    if errors:
        print("Torii routing logical-case registry violations:")
        for error in errors:
            print(f"  - {error}")
        return 1
    print(
        "Torii routing logical-case registry passed: "
        f"{EXPECTED_LOGICAL_CASES} logical cases, {EXPECTED_STABLE_CASES} stable IDs, "
        f"{EXPECTED_EXTERNAL_WRAPPERS} external wrappers, "
        f"{EXPECTED_NET_REDUCTION} Rust lines removed"
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
