#!/usr/bin/env python3
"""Validate audited IVM test-source consolidations."""

from __future__ import annotations

import argparse
import csv
import hashlib
import re
from pathlib import Path

BASE_REVISION = "1db922ca891cf0f1ec8c8487b0975bc6a875c141"
AXT_OPENING_SHA256 = "fd7f6dc151516891b74530c67fa6a101a76d82e512ac1ab450aaff483d39bf31"
AXT_CLOSING_SHA256 = "a03091aba5f22df5ddeadab0535540074ec5fd0039baddc6d022f8e264f9741d"
AXT_INVENTORY_SHA256 = "a180245befbb1e7813a34f6116025199dc77e8cbad2a19ebb7bc6f18a7df69b1"
SM_OPENING_SHA256 = "a3e691006c4d6e0d073ab5213e8a7e3632e32f04304e73bb173cd68947b6314d"
SM_CLOSING_SHA256 = "35afbfab5b57f608466a7b227f38da4d4f0cc75194239f9dad1ee083d3a54b4d"
SM_INVENTORY_SHA256 = "7b16c649ed821b5a473ed173e22256f028b110b1b8023123b1bab1f4155a9601"
LIST_OPENING_SHA256 = "a3cf4b0b3a776a493ff8a92df7082555b361a4aba376a82a8f6a8c243ebdbc69"
LIST_CLOSING_SHA256 = "7d3bf319b404b1d7b90597fee69679cb621702796d0fd7855687113240df8ae2"
LIST_INVENTORY_SHA256 = "0e4731ae225468a6fcadb323637c358f5969c0252eb696ffb0c1f213406c37b9"
LIST_ASSET_CATALOG_SHA256 = "97c4e795c7ccd6ed6ff43fa8c3f04b87c24522fc2d2f9627f6dde46f199ae77b"
LIST_ASSET_AGGREGATE_SHA256 = "98e79a19231c6d3a624abc866f93aaef59353b3b1604d40deed48cbeb757837f"
RUNTIME_OPENING_SHA256 = "6a1becbaca8f370114de108365992680161963f0ba3e294084bf0c1313f5f174"
RUNTIME_CLOSING_SHA256 = "33ffa21e17864f9679410c839d2b2752af99265e4d0478d94bffd84433aebe1e"
RUNTIME_INVENTORY_SHA256 = "dec6fa4ae881bfcb3a8eb164d617b79c4ab557a6d3643022f3bb325cd7a0fa07"
RUNTIME_TEST_NAMES_SHA256 = "ef5d667772943c4d0e627536505c7567846f881eab3190a81404b20a591b9c42"
RUNTIME_ASSET_AGGREGATE_SHA256 = "8fc759e8ff9d1860ce75d04a437addb44c18e801ef50ab3b781bf938e3aa1d69"
STATE_ASSET_INVENTORY_SHA256 = "ec7cf092bc02b41800c2a687183194f1d04b01a17a6e1233dabfb94a264ba267"
STATE_ASSET_AGGREGATE_SHA256 = "8dcc470100f0abdf0b78a2f182dfc8c9754e916a3dd431ce811ead01a62fa4aa"
STATE_SOURCE_PINS = {
    "crates/ivm/tests/kotodama_state_scalar.rs": (
        "d0cfa3b7fb9acbfc05a9df0351d846792a3ad421d92d807cf7d5827f2eb9a463",
        "e34570a6596eb1da252aeb137291988617cb68b0e4433e8763801470dec07fec",
        149,
        81,
        3,
        "8eee9f145439662e7c36ca10f3f32b71513fb7d5a9ae5255e992e17aa2a62ce9",
    ),
    "crates/ivm/tests/kotodama_state_aggregate_literal_runtime.rs": (
        "ad09a41aa6a9430d676e7f378972498de079193f40d7771975b10b6a8da4c826",
        "cd565829e179cc920176f1626370a8577631328d2264bc365889f24db90e90e9",
        148,
        38,
        2,
        "e32f65ecc036b69fc874ffa7d96ceaebea96d4737d37293398b88a9ee7f9ba24",
    ),
}


class GuardError(RuntimeError):
    """Raised when a pinned IVM test consolidation changes."""


def sha256(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def require(condition: bool, message: str) -> None:
    if not condition:
        raise GuardError(message)


def test_functions(source: str) -> list[tuple[str, str]]:
    tests: list[tuple[str, str]] = []
    attributes: list[str] = []
    for line in source.splitlines():
        if line.startswith("#["):
            attributes.append(line.strip())
            continue
        match = re.match(r"^fn ([A-Za-z0-9_]+)\(", line)
        if match and "#[test]" in attributes:
            tests.append((match.group(1), "|".join(attributes)))
        attributes = []
    return tests


def validate_family(
    repo_root: Path,
    *,
    label: str,
    source_relative: str,
    inventory_relative: str,
    readme_relative: str,
    opening_sha: str,
    closing_sha: str,
    inventory_sha: str,
    opening_lines: int,
    closing_lines: int,
    test_count: int,
    helpers: list[str],
) -> dict[str, int]:
    source_path = repo_root / source_relative
    inventory_path = repo_root / inventory_relative
    readme_path = repo_root / readme_relative
    source_bytes = source_path.read_bytes()
    require(sha256(source_bytes) == closing_sha, f"{label} closing source changed")
    require(sha256(inventory_path.read_bytes()) == inventory_sha, f"{label} inventory changed")

    with inventory_path.open(newline="", encoding="utf-8") as source:
        rows = list(csv.DictReader(source, delimiter="\t"))
    require(
        [int(row["order"]) for row in rows] == list(range(1, test_count + 1)),
        f"{label} order changed",
    )
    expected = [(row["name"], row["attributes"]) for row in rows]
    current = test_functions(source_bytes.decode("utf-8"))
    require(current == expected, f"{label} test names, attributes, or order changed")

    source_text = source_bytes.decode("utf-8")
    require(len(source_text.splitlines()) == closing_lines, f"{label} closing line count changed")
    for helper in helpers:
        require(source_text.count(f"fn {helper}(") == 1, f"{label} helper {helper} changed")

    readme = readme_path.read_text(encoding="utf-8")
    for pin in [BASE_REVISION, opening_sha, closing_sha]:
        require(pin in readme, f"{label} provenance pin changed")
    return {"opening_lines": opening_lines, "closing_lines": closing_lines, "tests": len(current)}


def validate_list_assets(repo_root: Path, source_text: str) -> int:
    catalog_path = repo_root / "crates/ivm/tests/fixtures/kotodama_lists_assets.v1.tsv"
    asset_root = repo_root / "crates/ivm/tests/fixtures/kotodama_lists"
    catalog_bytes = catalog_path.read_bytes()
    require(
        sha256(catalog_bytes) == LIST_ASSET_CATALOG_SHA256,
        "Kotodama List asset catalog changed",
    )
    with catalog_path.open(newline="", encoding="utf-8") as source:
        rows = list(csv.DictReader(source, delimiter="\t"))
    require(len(rows) == 7, "Kotodama List asset count changed")
    require(
        [int(row["order"]) for row in rows] == list(range(1, len(rows) + 1)),
        "Kotodama List asset order changed",
    )
    names = [row["asset"] for row in rows]
    require(names == sorted(names), "Kotodama List asset ordering changed")
    require(
        sorted(path.name for path in asset_root.glob("*.ko")) == names,
        "Kotodama List packaged asset set changed",
    )

    aggregate = hashlib.sha256()
    total_bytes = 0
    for row in rows:
        name = row["asset"]
        data = (asset_root / name).read_bytes()
        require(
            data.endswith(b"\n") and not data.endswith(b"\n\n"),
            f"Kotodama List asset {name} must have one transport newline",
        )
        preimage = data[:-1]
        require(len(preimage) == int(row["preimage_bytes"]), f"{name} preimage length changed")
        require(sha256(preimage) == row["preimage_sha256"], f"{name} preimage changed")
        require(len(data) == int(row["asset_bytes"]), f"{name} asset length changed")
        require(sha256(data) == row["asset_sha256"], f"{name} asset changed")
        require(int(row["consumer_count"]) == 1, f"{name} catalog consumer count changed")
        require(
            source_text.count(f'"fixtures/kotodama_lists/{name}"') == 1,
            f"{name} must have exactly one source consumer",
        )
        aggregate.update(name.encode("utf-8"))
        aggregate.update(b"\0")
        aggregate.update(data)
        total_bytes += len(data)
    require(total_bytes == 4_302, "Kotodama List aggregate asset length changed")
    require(
        aggregate.hexdigest() == LIST_ASSET_AGGREGATE_SHA256,
        "Kotodama List aggregate asset hash changed",
    )
    included = re.findall(
        r'include_str!\(\s*"fixtures/kotodama_lists/([^"\n]+)"\s*\)', source_text
    )
    require(sorted(included) == names, "Kotodama List include inventory changed")
    return total_bytes


def validate_runtime_assets(repo_root: Path) -> dict[str, int]:
    source_path = repo_root / "crates/ivm/tests/kotodama_v1_runtime_acceptance.rs"
    asset_root = repo_root / "crates/ivm/tests/fixtures/kotodama_v1_runtime"
    inventory_path = asset_root / "inventory.v1.tsv"
    readme_path = asset_root / "README.md"
    source_bytes = source_path.read_bytes()
    source_text = source_bytes.decode("utf-8")
    require(sha256(source_bytes) == RUNTIME_CLOSING_SHA256, "V1 runtime closing source changed")
    require(len(source_text.splitlines()) == 399, "V1 runtime closing line count changed")
    require(
        sha256(inventory_path.read_bytes()) == RUNTIME_INVENTORY_SHA256,
        "V1 runtime inventory changed",
    )
    with inventory_path.open(newline="", encoding="utf-8") as source:
        rows = list(csv.DictReader(source, delimiter="\t"))
    require(len(rows) == 15, "V1 runtime asset count changed")
    require(
        [int(row["order"]) for row in rows] == list(range(len(rows))),
        "V1 runtime asset order changed",
    )
    require(len({row["stable_id"] for row in rows}) == len(rows), "V1 runtime case IDs changed")

    expected_tests = list(dict.fromkeys(row["test_name"] for row in rows))
    current_tests = [name for name, attributes in test_functions(source_text) if attributes == "#[test]"]
    require(current_tests == expected_tests, "V1 runtime test names, attributes, or order changed")
    require(
        sha256("\n".join(current_tests).encode("utf-8")) == RUNTIME_TEST_NAMES_SHA256,
        "V1 runtime test-name hash changed",
    )

    asset_names = [row["asset"] for row in rows]
    require(
        sorted(path.name for path in asset_root.glob("*.ko")) == sorted(asset_names),
        "V1 runtime packaged asset set changed",
    )
    aggregate = hashlib.sha256()
    total_bytes = 0
    for row in sorted(rows, key=lambda item: item["asset"]):
        name = row["asset"]
        data = (asset_root / name).read_bytes()
        require(len(data) == int(row["byte_length"]), f"{name} byte length changed")
        require(sha256(data) == row["sha256"], f"{name} preimage changed")
        require(int(row["consumer_count"]) == 1, f"{name} catalog consumer count changed")
        require(
            source_text.count(f'"fixtures/kotodama_v1_runtime/{name}"') == 1,
            f"{name} must have exactly one source consumer",
        )
        aggregate.update(name.encode("utf-8"))
        aggregate.update(b"\0")
        aggregate.update(len(data).to_bytes(8, "big"))
        aggregate.update(hashlib.sha256(data).digest())
        total_bytes += len(data)
    require(total_bytes == 9_055, "V1 runtime aggregate asset length changed")
    require(
        aggregate.hexdigest() == RUNTIME_ASSET_AGGREGATE_SHA256,
        "V1 runtime aggregate asset hash changed",
    )
    included = re.findall(
        r'include_str!\(\s*"fixtures/kotodama_v1_runtime/([^"\n]+)"\s*\)', source_text
    )
    require(included == asset_names, "V1 runtime include order changed")

    readme = readme_path.read_text(encoding="utf-8")
    for pin in [
        BASE_REVISION,
        RUNTIME_OPENING_SHA256,
        RUNTIME_CLOSING_SHA256,
        RUNTIME_INVENTORY_SHA256,
        RUNTIME_TEST_NAMES_SHA256,
        RUNTIME_ASSET_AGGREGATE_SHA256,
    ]:
        require(pin in readme, "V1 runtime provenance pin changed")
    return {"opening_lines": 713, "closing_lines": 399, "tests": 14, "asset_bytes": total_bytes}


def validate_state_assets(repo_root: Path) -> dict[str, int]:
    asset_root = repo_root / "crates/ivm/tests/fixtures/kotodama_state_assets"
    inventory_path = asset_root / "inventory.v1.tsv"
    require(
        sha256(inventory_path.read_bytes()) == STATE_ASSET_INVENTORY_SHA256,
        "Kotodama state asset inventory changed",
    )
    with inventory_path.open(newline="", encoding="utf-8") as source:
        rows = list(csv.DictReader(source, delimiter="\t"))
    require(len(rows) == 6, "Kotodama state asset count changed")
    require(
        [int(row["order"]) for row in rows] == list(range(len(rows))),
        "Kotodama state asset order changed",
    )
    require(len({row["stable_id"] for row in rows}) == len(rows), "Kotodama state IDs changed")

    source_texts: dict[str, str] = {}
    opening_lines = closing_lines = tests = 0
    for relative, (opening_sha, closing_sha, opened, closed, count, test_hash) in STATE_SOURCE_PINS.items():
        data = (repo_root / relative).read_bytes()
        text = data.decode("utf-8")
        require(sha256(data) == closing_sha, f"{relative} closing source changed")
        require(len(text.splitlines()) == closed, f"{relative} closing line count changed")
        current_tests = [name for name, attributes in test_functions(text) if attributes == "#[test]"]
        require(len(current_tests) == count, f"{relative} test count changed")
        require(sha256("\n".join(current_tests).encode("utf-8")) == test_hash, f"{relative} test inventory changed")
        source_texts[relative] = text
        opening_lines += opened
        closing_lines += closed
        tests += count

    names = [row["asset"] for row in rows]
    require(
        sorted(path.name for path in asset_root.glob("*.ko")) == sorted(names),
        "Kotodama state packaged asset set changed",
    )
    aggregate = hashlib.sha256()
    total_bytes = 0
    all_source = "\n".join(source_texts.values())
    for row in sorted(rows, key=lambda item: item["asset"]):
        name = row["asset"]
        data = (asset_root / name).read_bytes()
        require(data.endswith(b"\n"), f"{name} transport newline missing")
        preimage = data[:-1]
        require(len(preimage) == int(row["preimage_bytes"]), f"{name} preimage length changed")
        require(sha256(preimage) == row["preimage_sha256"], f"{name} preimage changed")
        require(len(data) == int(row["asset_bytes"]), f"{name} asset length changed")
        require(sha256(data) == row["asset_sha256"], f"{name} asset changed")
        require(int(row["consumer_count"]) == 1, f"{name} catalog consumer count changed")
        require(all_source.count(f'"fixtures/kotodama_state_assets/{name}"') == 1, f"{name} consumer count changed")
        aggregate.update(name.encode("utf-8"))
        aggregate.update(b"\0")
        aggregate.update(len(data).to_bytes(8, "big"))
        aggregate.update(hashlib.sha256(data).digest())
        total_bytes += len(data)
    require(total_bytes == 6_559, "Kotodama state aggregate asset length changed")
    require(aggregate.hexdigest() == STATE_ASSET_AGGREGATE_SHA256, "Kotodama state aggregate hash changed")
    require(all_source.count("common::exact_fixture(include_str!(") == 6, "Kotodama state exact consumers changed")

    readme = (asset_root / "README.md").read_text(encoding="utf-8")
    for pin in [BASE_REVISION, STATE_ASSET_INVENTORY_SHA256, STATE_ASSET_AGGREGATE_SHA256]:
        require(pin in readme, "Kotodama state asset provenance pin changed")
    for opening_sha, closing_sha, *_ in STATE_SOURCE_PINS.values():
        require(opening_sha in readme and closing_sha in readme, "Kotodama state source pin changed")
    return {"opening_lines": opening_lines, "closing_lines": closing_lines, "tests": tests, "asset_bytes": total_bytes}


def check(repo_root: Path) -> dict[str, int]:
    axt = validate_family(
        repo_root,
        label="AXT host-flow",
        source_relative="crates/ivm/tests/axt_host_flow.rs",
        inventory_relative="crates/ivm/tests/fixtures/axt_host_flow_inventory.v1.tsv",
        readme_relative="crates/ivm/tests/fixtures/axt_host_flow_inventory.v1.md",
        opening_sha=AXT_OPENING_SHA256,
        closing_sha=AXT_CLOSING_SHA256,
        inventory_sha=AXT_INVENTORY_SHA256,
        opening_lines=2_634,
        closing_lines=1_781,
        test_count=38,
        helpers=[
            "single_descriptor",
            "path_manifest",
            "default_host_flow",
            "default_host_flow_with_host",
            "two_dataspace_default_host_flow",
            "wsv_host_flow",
            "transfer_handle",
            "transfer_intent",
            "standard_transfer_intent",
            "dataspace_policy",
            "host_for_wsv",
        ],
    )
    sm = validate_family(
        repo_root,
        label="SM syscalls",
        source_relative="crates/ivm/tests/sm_syscalls.rs",
        inventory_relative="crates/ivm/tests/fixtures/sm_syscalls_inventory.v1.tsv",
        readme_relative="crates/ivm/tests/fixtures/sm_syscalls_inventory.v1.md",
        opening_sha=SM_OPENING_SHA256,
        closing_sha=SM_CLOSING_SHA256,
        inventory_sha=SM_INVENTORY_SHA256,
        opening_lines=1_455,
        closing_lines=1_043,
        test_count=33,
        helpers=["load_syscall_program", "run_default_sm2", "run_sm4", "output_blob"],
    )
    lists = validate_family(
        repo_root,
        label="Kotodama Lists",
        source_relative="crates/ivm/tests/kotodama_lists.rs",
        inventory_relative="crates/ivm/tests/fixtures/kotodama_lists_inventory.v1.tsv",
        readme_relative="crates/ivm/tests/fixtures/kotodama_lists_inventory.v1.md",
        opening_sha=LIST_OPENING_SHA256,
        closing_sha=LIST_CLOSING_SHA256,
        inventory_sha=LIST_INVENTORY_SHA256,
        opening_lines=849,
        closing_lines=749,
        test_count=16,
        helpers=["exact_fixture"],
    )
    lists_source = (repo_root / "crates/ivm/tests/kotodama_lists.rs").read_text(encoding="utf-8")
    lists_asset_bytes = validate_list_assets(repo_root, lists_source)
    lists_readme = (
        repo_root / "crates/ivm/tests/fixtures/kotodama_lists_inventory.v1.md"
    ).read_text(encoding="utf-8")
    for pin in [LIST_INVENTORY_SHA256, LIST_ASSET_CATALOG_SHA256, LIST_ASSET_AGGREGATE_SHA256]:
        require(pin in lists_readme, "Kotodama List asset provenance pin changed")
    runtime = validate_runtime_assets(repo_root)
    state_assets = validate_state_assets(repo_root)
    return {
        "axt_opening_lines": axt["opening_lines"],
        "axt_closing_lines": axt["closing_lines"],
        "axt_tests": axt["tests"],
        "sm_opening_lines": sm["opening_lines"],
        "sm_closing_lines": sm["closing_lines"],
        "sm_tests": sm["tests"],
        "lists_opening_lines": lists["opening_lines"],
        "lists_closing_lines": lists["closing_lines"],
        "lists_tests": lists["tests"],
        "lists_asset_bytes": lists_asset_bytes,
        "runtime_opening_lines": runtime["opening_lines"],
        "runtime_closing_lines": runtime["closing_lines"],
        "runtime_tests": runtime["tests"],
        "runtime_asset_bytes": runtime["asset_bytes"],
        "state_asset_opening_lines": state_assets["opening_lines"],
        "state_asset_closing_lines": state_assets["closing_lines"],
        "state_asset_tests": state_assets["tests"],
        "state_asset_bytes": state_assets["asset_bytes"],
    }


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--repo-root", type=Path, default=Path(__file__).resolve().parents[1])
    args = parser.parse_args()
    report = check(args.repo_root.resolve())
    print("IVM test consolidations OK:", " ".join(f"{key}={value}" for key, value in report.items()))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
