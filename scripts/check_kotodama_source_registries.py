#!/usr/bin/env python3
"""Validate Kotodama compiler, semantic, and IR registries and source assets."""

from __future__ import annotations

import argparse
import csv
import hashlib
import re
from collections import defaultdict
from dataclasses import dataclass
from pathlib import Path
from typing import Iterable

BASE_REVISION = "1db922ca891cf0f1ec8c8487b0975bc6a875c141"
COMPILER_OPENING_SHA256 = "df6c8144a82b4e8d1cececf7561ca3dd188f162e5b2dd6c0a8ba0d4102c55365"
SEMANTIC_OPENING_SHA256 = "cf69c6f8f0e9c96a71cdd1ac310ca01ebbfd113dd55dc745287d674aa460eb16"
IR_OPENING_SHA256 = "d06f57f74a70b8c8679f4c5baa735cfe65d57f7ac4d055ada7c6929e11efd4a8"
COMPILER_CLOSING_SHA256 = "9abd164d3edd7170e99e80271a04fa26c47077612a4fc699f022e5fe539870d5"
SEMANTIC_CLOSING_SHA256 = "742e71d3934fd54b852132fa4e61b46b3049de080846eb634b1cca947b05a14a"
COMPILER_INVENTORY_SHA256 = "870abc4f92d54620fe7fb4656a916082f830227ad9fdfbfbe0497b47ba08e8d9"
SEMANTIC_INVENTORY_SHA256 = "674bbf4ec807840ebf3b17f1b8c5934a2a71f6aa4685b1cae784afe1239d0bae"
COMPILER_INTERNAL_CASES_SHA256 = "dad2afbb6e63ad0790983d83e8c51dbdac9bf43932323cc5c01f361d6dd0f451"
SEMANTIC_INTERNAL_CASES_SHA256 = "c83af16395fd52bceaf2f261b87818a59b5a68182894256f479462776b45e6f7"
IR_INVENTORY_SHA256 = "ef5b1f6d7e3f94bb72c285c53b7799c8baa82ccf5e98e7acb33716beabdc9ea3"
SEMANTIC_CATALOG_SHA256 = "1d22931f37b6532a3ca75e23fff07c87ee64dc3efcdb91341111524ca18f1839"
COMPILER_ASSET_SHA256 = "67696695d5325f3c8e0299d7165062c90bd38724731a31337f180c6d2937472f"
SEMANTIC_ASSET_SHA256 = "ac9e61e7f0b4c4b93bf79fd927f95945fc7ff6bb866e2e2cc0b2fdfeed596eaf"
IR_ASSET_SHA256 = "a612346799153e5cfcfe76890ac7e61234bfd7423f640be5379aa13ba439d244"
COMPILER_REGISTRY_WRAPPERS = {
    "alias_transfer_hint_case_registry",
    "semantic_rejection_case_registry",
    "internal_source_name_case_registry",
}
SEMANTIC_REGISTRY_WRAPPERS = {"semantic_rejection_case_registry"}
IR_REGISTRY_WRAPPERS = {"alias_lowering_case_registry"}
EXTERNAL_COMPILER_WRAPPERS = {
    "native_asset_operation_builtins_emit_syscalls_and_exact_access",
    "transfer_batch_builtin_lowers_entries_between_boundaries",
    "fastpq_batch_apply_builtin_emits_batch_apply_syscall_and_exact_access",
    "manifest_trigger_decl_preserves_namespaced_callback",
    "vendor_bridge_and_subscription_builtins_emit_syscalls",
    "loop_phi_lowering_is_deterministic",
    "manifest_state_descriptors_use_canonical_type_names",
    "test_mode_helpers_emit_private_scallx_syscalls",
    "native_escrow_builtins_emit_escrow_syscalls",
}
COMPILER_INTERNAL_RUNNERS = tuple(
    f"compiler_internal_cases_{index:02d}" for index in range(1, 18)
)
SEMANTIC_INTERNAL_RUNNERS = tuple(
    f"semantic_internal_cases_{index:02d}" for index in range(1, 4)
)


class GuardError(RuntimeError):
    """Raised when a pinned source-registry contract is violated."""


@dataclass(frozen=True)
class InventoryRow:
    order: int
    name: str
    attributes: str
    disposition: str
    case_ids: tuple[str, ...]


@dataclass(frozen=True)
class AssetRow:
    order: int
    asset: str
    preimage_bytes: int
    preimage_sha256: str
    asset_bytes: int
    asset_sha256: str
    consumer_count: int


def sha256(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def require(condition: bool, message: str) -> None:
    if not condition:
        raise GuardError(message)


def read_inventory(path: Path, expected_sha: str) -> list[InventoryRow]:
    data = path.read_bytes()
    require(sha256(data) == expected_sha, f"{path}: inventory SHA-256 changed")
    rows: list[InventoryRow] = []
    with path.open(newline="", encoding="utf-8") as source:
        for raw in csv.DictReader(source, delimiter="\t"):
            rows.append(
                InventoryRow(
                    order=int(raw["order"]),
                    name=raw["name"],
                    attributes=raw["attributes"],
                    disposition=raw["disposition"],
                    case_ids=tuple(filter(None, raw["case_ids"].split(","))),
                )
            )
    require(
        [row.order for row in rows] == list(range(1, len(rows) + 1)),
        f"{path}: inventory order is not contiguous",
    )
    names = [row.name for row in rows]
    require(len(names) == len(set(names)), f"{path}: duplicate opening test name")
    return rows


def test_functions(source: str) -> dict[str, str]:
    tests: dict[str, str] = {}
    attributes: list[str] = []
    for line in source.splitlines():
        if line.startswith("    #["):
            attributes.append(line.strip())
            continue
        match = re.match(r"^    fn ([A-Za-z0-9_]+)\(", line)
        if match and "#[test]" in attributes:
            name = match.group(1)
            require(name not in tests, f"duplicate current test wrapper: {name}")
            tests[name] = "|".join(attributes)
        attributes = []
    return tests


def registry_section(source: str, start: str, end: str) -> str:
    require(start in source and end in source, f"missing registry anchors: {start}, {end}")
    return source[source.index(start) : source.index(end)]


def internal_registry_cases(
    source: str,
    expected_runners: tuple[str, ...],
    expected_cases_sha256: str,
    label: str,
) -> list[str]:
    runners = re.findall(r"internal_test_registry!\(([A-Za-z0-9_]+) \{", source)
    require(tuple(runners) == expected_runners, f"{label} internal runner inventory changed")
    ids = re.findall(r"^\s+case ([A-Za-z0-9_]+) => \{$", source, re.MULTILINE)
    require(len(ids) == len(set(ids)), f"{label} internal case IDs are not unique")
    ordered_ids = ("\n".join(ids) + "\n").encode()
    require(sha256(ordered_ids) == expected_cases_sha256, f"{label} internal case order changed")
    return ids


def compiler_registry_cases(source: str) -> dict[str, tuple[str, ...]]:
    semantic = registry_section(
        source, "const SEMANTIC_REJECTION_CASES", "fn semantic_rejection_case_registry"
    )
    internal = registry_section(
        source, "const INTERNAL_SOURCE_NAME_CASES", "fn internal_source_name_case_registry"
    )
    aliases = registry_section(
        source, "const ALIAS_TRANSFER_HINT_CASES", "fn alias_transfer_hint_case_registry"
    )
    ids = (
        re.findall(r'id: "([^"]+)"', semantic)
        + re.findall(r'id: "([^"]+)"', internal)
        + re.findall(r'^\s*\("([^"]+)"', aliases, re.MULTILINE)
        + internal_registry_cases(
            source,
            COMPILER_INTERNAL_RUNNERS,
            COMPILER_INTERNAL_CASES_SHA256,
            "compiler",
        )
    )
    require(len(ids) == len(set(ids)), "compiler registry case IDs are not unique")
    owners: dict[str, list[str]] = defaultdict(list)
    for case_id in ids:
        owners[case_id.split("/", 1)[0]].append(case_id)
    return {owner: tuple(case_ids) for owner, case_ids in owners.items()}


def semantic_registry_cases(source: str) -> dict[str, tuple[str, ...]]:
    section = registry_section(
        source, "const SEMANTIC_REJECTION_CASES", "fn semantic_rejection_case_registry"
    )
    ids = re.findall(r'id: "([^"]+)"', section)
    owners = re.findall(r'owner: "([^"]+)"', section)
    require(len(ids) == len(owners), "semantic registry IDs/owners are misaligned")
    require(len(ids) == len(set(ids)), "semantic registry case IDs are not unique")
    grouped: dict[str, list[str]] = defaultdict(list)
    for case_id, owner in zip(ids, owners):
        grouped[owner].append(case_id)
    for case_id in internal_registry_cases(
        source,
        SEMANTIC_INTERNAL_RUNNERS,
        SEMANTIC_INTERNAL_CASES_SHA256,
        "semantic",
    ):
        grouped[case_id].append(case_id)
    return {owner: tuple(case_ids) for owner, case_ids in grouped.items()}


def ir_registry_cases(source: str) -> dict[str, tuple[str, ...]]:
    section = registry_section(
        source, "const ALIAS_LOWERING_CASES", "fn alias_lowering_case_registry"
    )
    ids = re.findall(r'id: "([^"]+)"', section)
    require(len(ids) == len(set(ids)), "IR registry case IDs are not unique")
    grouped: dict[str, list[str]] = defaultdict(list)
    for case_id in ids:
        grouped[case_id.split("/", 1)[0]].append(case_id)
    return {owner: tuple(case_ids) for owner, case_ids in grouped.items()}


def validate_inventory(
    source: str,
    rows: list[InventoryRow],
    registry: dict[str, tuple[str, ...]],
    registry_wrappers: set[str],
    label: str,
) -> None:
    current = test_functions(source)
    wrappers = {row.name for row in rows if row.disposition == "wrapper"}
    registered = {row.name for row in rows if row.disposition == "registry"}
    require(
        len(wrappers) + len(registered) == len(rows),
        f"{label}: unknown inventory disposition",
    )
    require(
        set(current) == wrappers | registry_wrappers,
        f"{label}: current wrapper inventory diverges",
    )
    for row in rows:
        if row.disposition == "wrapper":
            require(not row.case_ids, f"{label}: wrapper {row.name} unexpectedly has case IDs")
            require(
                current[row.name] == row.attributes,
                f"{label}: attributes changed for wrapper {row.name}",
            )
        else:
            require(
                row.attributes == "#[test]",
                f"{label}: attributed/feature-gated test {row.name} cannot be folded",
            )
            require(row.name not in current, f"{label}: registry owner {row.name} still wrapped")
            require(
                registry.get(row.name) == row.case_ids,
                f"{label}: case mapping changed for {row.name}",
            )
    require(set(registry) == registered, f"{label}: unaccounted registry owner")
    for wrapper in registry_wrappers:
        require(
            current.get(wrapper) == "#[test]",
            f"{label}: registry wrapper {wrapper} is absent or re-attributed",
        )


def aggregate_assets(paths: Iterable[Path]) -> str:
    digest = hashlib.sha256()
    for path in paths:
        digest.update(path.name.encode("utf-8"))
        digest.update(b"\0")
        digest.update(path.read_bytes())
    return digest.hexdigest()


def validate_compiler_assets(root: Path, source: str) -> None:
    directory = root / "crates/kotodama_lang/src/compiler/fixtures/v1"
    paths = sorted(directory.glob("c[0-9][0-9][0-9].ko"))
    expected_names = [f"c{index:03d}.ko" for index in range(1, 197)]
    require([path.name for path in paths] == expected_names, "compiler fixture package changed")
    require(sum(path.stat().st_size for path in paths) == 38_823, "compiler fixture bytes changed")
    require(aggregate_assets(paths) == COMPILER_ASSET_SHA256, "compiler fixture hash changed")
    for name in expected_names:
        consumer = f'"compiler/fixtures/v1/{name}"'
        require(source.count(consumer) == 1, f"compiler fixture {name} needs exactly one consumer")


def read_asset_catalog(path: Path) -> list[AssetRow]:
    require(sha256(path.read_bytes()) == SEMANTIC_CATALOG_SHA256, "semantic catalog hash changed")
    rows: list[AssetRow] = []
    with path.open(newline="", encoding="utf-8") as source:
        for raw in csv.DictReader(source, delimiter="\t"):
            rows.append(
                AssetRow(
                    order=int(raw["order"]),
                    asset=raw["asset"],
                    preimage_bytes=int(raw["preimage_bytes"]),
                    preimage_sha256=raw["preimage_sha256"],
                    asset_bytes=int(raw["asset_bytes"]),
                    asset_sha256=raw["asset_sha256"],
                    consumer_count=int(raw["consumer_count"]),
                )
            )
    require([row.order for row in rows] == list(range(1, 50)), "semantic asset order changed")
    require(len({row.asset for row in rows}) == 49, "semantic asset names are not unique")
    return rows


def validate_semantic_assets(root: Path, source: str) -> None:
    directory = root / "crates/kotodama_lang/src/semantic/case_sources"
    rows = read_asset_catalog(directory / "catalog.v1.tsv")
    paths = sorted(directory.glob("*.ko"))
    require([path.name for path in paths] == [row.asset for row in rows], "semantic asset package changed")
    require(sum(row.preimage_bytes for row in rows) == 16_956, "semantic donor preimage bytes changed")
    require(sum(row.asset_bytes for row in rows) == 15_994, "semantic asset byte total changed")
    require(aggregate_assets(paths) == SEMANTIC_ASSET_SHA256, "semantic asset aggregate changed")
    for row, path in zip(rows, paths):
        data = path.read_bytes()
        require(len(data) == row.asset_bytes, f"{row.asset}: byte length changed")
        require(sha256(data) == row.asset_sha256, f"{row.asset}: SHA-256 changed")
        require(row.consumer_count == 1, f"{row.asset}: catalog consumer count changed")
        require(source.count(f'"semantic/case_sources/{row.asset}"') == 1, f"{row.asset}: needs exactly one consumer")
        require(data.endswith(b"\n"), f"{row.asset}: canonical LF is missing")
        require(data.strip() == data[:-1], f"{row.asset}: outer whitespace is not canonical")
        require(
            all(line.strip() for line in data.splitlines()),
            f"{row.asset}: blank-only line violates canonical donor normalization",
        )
        require(
            re.fullmatch(r"[0-9a-f]{64}", row.preimage_sha256) is not None,
            f"{row.asset}: invalid pinned preimage hash",
        )
    require("semantic/test_sources/" not in source, "stale ignored semantic fixture path remains")


def validate_ir_assets(root: Path, source: str) -> None:
    directory = root / "crates/kotodama_lang/src/ir/fixtures/v1"
    paths = sorted(directory.glob("i[0-9][0-9][0-9].ko"))
    expected_names = [f"i{index:03d}.ko" for index in range(1, 52)]
    require([path.name for path in paths] == expected_names, "IR fixture package changed")
    require(sum(path.stat().st_size for path in paths) == 21_912, "IR fixture bytes changed")
    require(aggregate_assets(paths) == IR_ASSET_SHA256, "IR fixture hash changed")
    for name in expected_names:
        consumer = f'"ir/fixtures/v1/{name}"'
        require(source.count(consumer) == 1, f"IR fixture {name} needs exactly one consumer")


def validate_provenance_readmes(root: Path) -> None:
    pins = [
        (
            "crates/kotodama_lang/src/compiler/fixtures/v1/README.md",
            (
                COMPILER_OPENING_SHA256,
                COMPILER_CLOSING_SHA256,
                COMPILER_INVENTORY_SHA256,
                COMPILER_INTERNAL_CASES_SHA256,
            ),
        ),
        (
            "crates/kotodama_lang/src/semantic/case_sources/README.md",
            (
                SEMANTIC_OPENING_SHA256,
                SEMANTIC_CLOSING_SHA256,
                SEMANTIC_INVENTORY_SHA256,
                SEMANTIC_INTERNAL_CASES_SHA256,
            ),
        ),
        ("crates/kotodama_lang/src/ir/fixtures/v1/README.md", (IR_OPENING_SHA256,)),
    ]
    for relative, expected_pins in pins:
        readme = (root / relative).read_text(encoding="utf-8")
        for pin in expected_pins:
            require(pin in readme, f"{relative}: provenance pin changed")
        require(BASE_REVISION in readme, f"{relative}: opening revision pin changed")


def check(repo_root: Path) -> dict[str, int]:
    compiler_path = repo_root / "crates/kotodama_lang/src/compiler.rs"
    semantic_path = repo_root / "crates/kotodama_lang/src/semantic.rs"
    ir_path = repo_root / "crates/kotodama_lang/src/ir.rs"
    compiler_bytes = compiler_path.read_bytes()
    semantic_bytes = semantic_path.read_bytes()
    require(sha256(compiler_bytes) == COMPILER_CLOSING_SHA256, "compiler closing source changed")
    require(sha256(semantic_bytes) == SEMANTIC_CLOSING_SHA256, "semantic closing source changed")
    compiler_source = compiler_bytes.decode("utf-8")
    semantic_source = semantic_bytes.decode("utf-8")
    require(len(compiler_source.splitlines()) == 21_051, "compiler closing line count changed")
    require(len(semantic_source.splitlines()) == 19_025, "semantic closing line count changed")
    ir_source = ir_path.read_text(encoding="utf-8")

    compiler_rows = read_inventory(
        repo_root / "crates/kotodama_lang/src/compiler/fixtures/v1/inventory.v1.tsv",
        COMPILER_INVENTORY_SHA256,
    )
    semantic_rows = read_inventory(
        repo_root / "crates/kotodama_lang/src/semantic/case_sources/inventory.v1.tsv",
        SEMANTIC_INVENTORY_SHA256,
    )
    ir_rows = read_inventory(
        repo_root / "crates/kotodama_lang/src/ir/fixtures/v1/inventory.v1.tsv",
        IR_INVENTORY_SHA256,
    )
    compiler_cases = compiler_registry_cases(compiler_source)
    semantic_cases = semantic_registry_cases(semantic_source)
    ir_cases = ir_registry_cases(ir_source)
    validate_inventory(
        compiler_source,
        compiler_rows,
        compiler_cases,
        COMPILER_REGISTRY_WRAPPERS,
        "compiler",
    )
    validate_inventory(
        semantic_source,
        semantic_rows,
        semantic_cases,
        SEMANTIC_REGISTRY_WRAPPERS,
        "semantic",
    )
    validate_inventory(ir_source, ir_rows, ir_cases, IR_REGISTRY_WRAPPERS, "IR")
    compiler_wrappers = test_functions(compiler_source)
    require(
        EXTERNAL_COMPILER_WRAPPERS <= set(compiler_wrappers),
        "an externally invoked compiler test wrapper was removed",
    )
    validate_compiler_assets(repo_root, compiler_source)
    validate_semantic_assets(repo_root, semantic_source)
    validate_ir_assets(repo_root, ir_source)
    validate_provenance_readmes(repo_root)
    return {
        "compiler_opening_tests": len(compiler_rows),
        "compiler_current_wrappers": len(compiler_wrappers),
        "compiler_registry_cases": sum(map(len, compiler_cases.values())),
        "compiler_internal_runners": len(COMPILER_INTERNAL_RUNNERS),
        "semantic_opening_tests": len(semantic_rows),
        "semantic_current_wrappers": len(test_functions(semantic_source)),
        "semantic_registry_cases": sum(map(len, semantic_cases.values())),
        "semantic_internal_runners": len(SEMANTIC_INTERNAL_RUNNERS),
        "semantic_assets": 49,
        "ir_opening_tests": len(ir_rows),
        "ir_current_wrappers": len(test_functions(ir_source)),
        "ir_registry_cases": sum(map(len, ir_cases.values())),
        "ir_assets": 51,
    }


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument(
        "--repo-root",
        type=Path,
        default=Path(__file__).resolve().parents[1],
    )
    args = parser.parse_args()
    report = check(args.repo_root.resolve())
    print("Kotodama source registries OK:", " ".join(f"{key}={value}" for key, value in report.items()))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
