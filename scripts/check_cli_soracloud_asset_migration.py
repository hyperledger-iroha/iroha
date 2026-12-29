#!/usr/bin/env python3
"""Verify the audited Iroha CLI SoraCloud template migration."""

from __future__ import annotations

import argparse
import hashlib
import re
import sys
from collections import Counter
from pathlib import Path
from typing import NamedTuple


SOURCE = Path("crates/iroha_cli/src/soracloud.rs")
TEST_COMPANIONS = (
    Path("crates/iroha_cli/src/soracloud/generated_auth_tail_tests.rs"),
    Path("crates/iroha_cli/src/soracloud/network_auth_tests.rs"),
)
ASSET_ROOT = Path("crates/iroha_cli/src/soracloud/templates")
OPENING_REVISION = "1db922ca891cf0f1ec8c8487b0975bc6a875c141"
OPENING_RUST_LINES = 30_481
OPENING_SOURCE_SHA256 = (
    "3286fc3dc78219d01e3594e8cef65f59701d43f20245ef4084dac710ccde46e0"
)
CLOSING_RUST_LINES = 26_421
CLOSING_SOURCE_SHA256 = (
    "fa5c09445cc15133aeae4a2957c3f5d664e789b67d624f790562ac4c71b7280b"
)
GROSS_DELETED_RUST_LINES = 7_831
REPLACEMENT_RUST_LINES = 3_771
NET_RUST_LINE_REDUCTION = 4_060

PRIMARY_TEST_COUNT = 232
TEST_COUNT = 242
TEST_NAMES_SHA256 = "03e96cb99d54c3a98a1a573639d8a0e408dd67fbe8ea93c1b4c6d3ec168b1bc0"
TEST_NAMES_AND_ATTRIBUTES_FAMILY_SHA256 = (
    "1374fff3243379136a7de62b6173575c7403de5a22ec835d1af8223a82c5b5a4"
)
TEST_ASSERTION_COUNTS_FAMILY_SHA256 = (
    "2b9c5f22b76538ef6fb3b7b389ffd5b8958426086dea049d7ff6f6e5f0acfa22"
)
TEST_NAMES_AND_ATTRIBUTES_SHA256 = (
    "2c1bd43c9e6f25a4bf7a023e1600eb8d365a0e46c193ede08cf3db853e946035"
)
TEST_ASSERTION_COUNTS_SHA256 = (
    "bee204d32a112df15f6736a70ed649d642a468b714e1156d8a486bfdae3f3db9"
)
TEST_ASSERTION_MACROS = 1_351
TEST_EXPECT_OR_UNWRAP_CALLS = 855

TEST_ITEM_PATTERN = re.compile(
    r"((?:^[ \t]*#\s*\[[^\n]*\][ \t]*\n)+)"
    r"[ \t]*(?:pub(?:\([^)]*\))?[ \t]+)?(?:async[ \t]+)?"
    r"fn[ \t]+([A-Za-z_][A-Za-z0-9_]*)",
    re.M,
)
TEST_ATTRIBUTE_PATTERN = re.compile(
    r"#\[(?:(?:tokio|test_log)::)?test(?:\(|\])"
)
ASSERTION_PATTERN = re.compile(r"\bassert(?:_eq|_ne)?\s*!")
EXPECT_OR_UNWRAP_PATTERN = re.compile(r"\.(?:expect|unwrap)\s*\(")
INCLUDE_INVOCATION_PATTERN = re.compile(r"\binclude_(?:str|bytes)!\s*\(")
INCLUDE_LITERAL_PATTERN = re.compile(
    r'\binclude_(str|bytes)!\s*\(\s*"([^"\\]+)"\s*\)', re.S
)
TOP_LEVEL_FUNCTION_PATTERN = re.compile(
    r"(?m)(?P<attrs>(?:^#\s*\[[^\n]*\][ \t]*\n)*)"
    r"^(?:pub(?:\([^)]*\))?[ \t]+)?"
    r"(?:(?:async|const|unsafe)[ \t]+)*"
    r"fn[ \t]+(?P<name>[A-Za-z_][A-Za-z0-9_]*)"
)
CFG_ATTRIBUTE_PATTERN = re.compile(r"#\s*\[\s*cfg\s*\(")


class Asset(NamedTuple):
    """One package-local template in source-consumption order."""

    path: Path
    bytes: int
    sha256: str


ASSETS = (
    Asset(
        Path("crates/iroha_cli/src/soracloud/templates/site_package_json.json"),
        380,
        "f71daa2838ddd31afd558114648a02ef46dba24b5ce8bea3775d6e5ee4b39c24",
    ),
    Asset(
        Path("crates/iroha_cli/src/soracloud/templates/webapp_root_package_json.json"),
        302,
        "20a9dba27bc5545eab1b889a697ec754cef0c93b66323da7d11d29e6fbdea2b7",
    ),
    Asset(
        Path(
            "crates/iroha_cli/src/soracloud/templates/webapp_frontend_package_json.json"
        ),
        384,
        "11e38e5a49812fa17343977537072b8314fe867a5b1bc028a2d58aef3b870663",
    ),
    Asset(
        Path("crates/iroha_cli/src/soracloud/templates/pii_app_root_package_json.json"),
        303,
        "5e83aef7ed3b90cd9ff9a1dc3779fd3fbc88f4688d89726e5fcb4fb4bd57c087",
    ),
    Asset(
        Path(
            "crates/iroha_cli/src/soracloud/templates/pii_app_frontend_package_json.json"
        ),
        388,
        "b68a807f8183150356a1f262a9a3c7f6b662f6f016829a2ef4da8aed01233932",
    ),
    Asset(
        Path(
            "crates/iroha_cli/src/soracloud/templates/hayahi_app_root_package_json.json"
        ),
        189,
        "11b1a4377ace23ed83a77b7a115b90f19e4aa5fe226b8a010864cdfe8bede9e8",
    ),
    Asset(
        Path("crates/iroha_cli/src/soracloud/templates/site_app_vue.vue"),
        418,
        "a472e9612813ffa98096273e3c296eee71e0cad2465c82c0ba00635744f05e12",
    ),
    Asset(
        Path(
            "crates/iroha_cli/src/soracloud/templates/single_api_api_dev_server_mjs.mjs"
        ),
        1_007,
        "ec2063f689e199c6eed76f14651e8742e7cba14b90bd186415751564e470a19e",
    ),
    Asset(
        Path("crates/iroha_cli/src/soracloud/templates/http_service_build_sh.sh"),
        456,
        "909608651d2cd550178958484950b175fa575339ccc96d942238fdcb32c59db6",
    ),
    Asset(
        Path(
            "crates/iroha_cli/src/soracloud/templates/http_service_build_and_sync_sh.sh"
        ),
        437,
        "926e42407c5b6f4f5de268e3053ec7903cf011f1adaa11fb64d1e49171176877",
    ),
    Asset(
        Path(
            "crates/iroha_cli/src/soracloud/templates/http_service_server_mjs.mjs"
        ),
        2_598,
        "269151057c7f5b1aed419b7af021123453c69c16a1cb7c24bd42e2f21fc844ba",
    ),
    Asset(
        Path(
            "crates/iroha_cli/src/soracloud/templates/split_app_live_server_mjs.mjs"
        ),
        8_307,
        "ee6c989dbf502f4e0eecdb986b4f7c3fe5412b34698b03cf64869cbf0ad8d81e",
    ),
    Asset(
        Path("crates/iroha_cli/src/soracloud/templates/http_service_readme.md"),
        6_858,
        "09c594db4ebd1ce1e747d76ce671716f00e13b1e93fc8c6032bf95baf4f96ab8",
    ),
    Asset(
        Path(
            "crates/iroha_cli/src/soracloud/templates/split_app_frontend_package_json.json"
        ),
        431,
        "79583a7ce0c316005f42dbee7f8d12e2a39288f72c385048aafcda30a8cf8ac6",
    ),
    Asset(
        Path(
            "crates/iroha_cli/src/soracloud/templates/split_app_frontend_app_vue.vue"
        ),
        5_745,
        "638b47ed612e9ea160e853961c9b75c0217cb388b1c63854a3a0023084835447",
    ),
    Asset(
        Path(
            "crates/iroha_cli/src/soracloud/templates/split_app_vault_dev_server_mjs.mjs"
        ),
        5_490,
        "b17d8c13fbb7a35bc91f6d7e4db2125addb8ed0f1b1f3eee361f653f35972127",
    ),
    Asset(
        Path(
            "crates/iroha_cli/src/soracloud/templates/split_app_vault_contract_ko.ko"
        ),
        1_977,
        "23942ae8db76a30027dd57eec312aac3d170dba9dfc003f96714ad267933c363",
    ),
    Asset(
        Path("crates/iroha_cli/src/soracloud/templates/split_app_live_readme.md"),
        1_869,
        "43cda6d7cae6397ba63b0d7e0d20546badfa3e6a4799d9b7228354c39e098f94",
    ),
    Asset(
        Path("crates/iroha_cli/src/soracloud/templates/split_app_vault_readme.md"),
        878,
        "54ccc5f27bddb0960e54adde562d2e45c7381cb8186c20495f78492710cfa3c1",
    ),
    Asset(
        Path("crates/iroha_cli/src/soracloud/templates/single_api_app_readme.md"),
        4_523,
        "b409b7d7073c5ec0d2ed908e6887e0b40c3eff45d31b6c1e5cf6d978e65bd4bc",
    ),
    Asset(
        Path("crates/iroha_cli/src/soracloud/templates/webapp_readme.md"),
        1_906,
        "e293dea1ca5ca2ec99498fa6e88181be7ee576ad3c3dd521a9ffc3975873c480",
    ),
    Asset(
        Path("crates/iroha_cli/src/soracloud/templates/split_app_readme.md"),
        6_936,
        "91848599abd1e9a3bd124e5a68c37918fda0ba66a8a6e55611e21d3eb11048cd",
    ),
    Asset(
        Path(
            "crates/iroha_cli/src/soracloud/templates/split_app_existing_repo_readme.md"
        ),
        1_408,
        "d9d63cd3b7872788062bc59a19f76e2ba2ef78d56d63eec02dde4e9f40e47362",
    ),
    Asset(
        Path("crates/iroha_cli/src/soracloud/templates/site_readme.md"),
        1_023,
        "2a7a03858a2460684ec5bf4a3fce6467120d8bf425e42a86ed6ffbbac31136c9",
    ),
    Asset(
        Path("crates/iroha_cli/src/soracloud/templates/single_api_api_readme.md"),
        1_054,
        "3c30bdce7b6e05567ba4bdd74182f9932ec0aa97768b0c3f6b5987a70f7f89f5",
    ),
    Asset(
        Path("crates/iroha_cli/src/soracloud/templates/pii_app_readme.md"),
        2_309,
        "82f6b1ae9fe97fe3a34e40289e8e603e7ac58fb6a66bb2062720685b7cdc3fd7",
    ),
    Asset(
        Path("crates/iroha_cli/src/soracloud/templates/hayahi_app_readme.md"),
        2_290,
        "da786d80aeb67c2418f6b1cde6080a1042e934b9e339ade22fcec3b629371fd1",
    ),
)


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


def _source_tests(source: str) -> list[tuple[str, str, int, int]]:
    matches = []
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


def _check_accounting(findings: list[str]) -> None:
    if OPENING_RUST_LINES - GROSS_DELETED_RUST_LINES + REPLACEMENT_RUST_LINES != CLOSING_RUST_LINES:
        findings.append("opening/gross-deletion/replacement/closing accounting drifted")
    if GROSS_DELETED_RUST_LINES - REPLACEMENT_RUST_LINES != NET_RUST_LINE_REDUCTION:
        findings.append("gross-deletion/replacement/net accounting drifted")
    if OPENING_RUST_LINES - CLOSING_RUST_LINES != NET_RUST_LINE_REDUCTION:
        findings.append("opening/closing/net accounting drifted")


def check(root: Path) -> list[str]:
    """Return every SoraCloud migration contract violation under ``root``."""

    root = root.resolve(strict=True)
    findings: list[str] = []
    _check_accounting(findings)
    payload = _read_regular(root, SOURCE, findings)
    if payload is None:
        return findings
    try:
        source = payload.decode("utf-8")
    except UnicodeDecodeError as error:
        findings.append(f"SoraCloud source is not UTF-8: {error}")
        return findings
    companion_payloads: list[tuple[Path, bytes]] = []
    for companion in TEST_COMPANIONS:
        companion_payload = _read_regular(root, companion, findings)
        if companion_payload is not None:
            companion_payloads.append((companion, companion_payload))
    family_rust_lines = len(payload.splitlines()) + sum(
        len(companion_payload.splitlines())
        for _, companion_payload in companion_payloads
    )
    if family_rust_lines != CLOSING_RUST_LINES:
        findings.append("SoraCloud closing Rust-line count drifted")
    if _sha256(payload) != CLOSING_SOURCE_SHA256:
        findings.append("SoraCloud closing source SHA-256 drifted")

    tests = _source_tests(source)
    names = [row[0] for row in tests]
    inventory = "".join(f"{name}\t{attributes}\n" for name, attributes, _, _ in tests)
    if len(tests) != PRIMARY_TEST_COUNT or len(set(names)) != PRIMARY_TEST_COUNT:
        findings.append("SoraCloud primary test inventory must contain exactly 232 unique names")
    if _sha256(inventory.encode()) != TEST_NAMES_AND_ATTRIBUTES_SHA256:
        findings.append("ordered SoraCloud test names/attributes SHA-256 drifted")
    assertion_inventory = "".join(
        f"{name}\t{assertions}\t{wrappers}\n"
        for name, _, assertions, wrappers in tests
    )
    if _sha256(assertion_inventory.encode()) != TEST_ASSERTION_COUNTS_SHA256:
        findings.append("per-test assertion/expect-wrapper inventory drifted")
    if sum(row[2] for row in tests) != TEST_ASSERTION_MACROS:
        findings.append("SoraCloud test assertion-macro total drifted")
    if sum(row[3] for row in tests) != TEST_EXPECT_OR_UNWRAP_CALLS:
        findings.append("SoraCloud test expect/unwrap-call total drifted")

    family_tests = [(SOURCE, *row) for row in tests]
    for companion, companion_payload in companion_payloads:
        try:
            companion_source = companion_payload.decode("utf-8")
        except UnicodeDecodeError as error:
            findings.append(f"SoraCloud test companion is not UTF-8 ({companion}): {error}")
            continue
        family_tests.extend((companion, *row) for row in _source_tests(companion_source))
    family_names = sorted({row[1] for row in family_tests})
    if len(family_tests) != TEST_COUNT or len(family_names) != TEST_COUNT:
        findings.append("SoraCloud family test inventory must contain exactly 237 unique names")
    names_preimage = "".join(f"{name}\n" for name in family_names)
    if _sha256(names_preimage.encode()) != TEST_NAMES_SHA256:
        findings.append("SoraCloud sorted family test-name SHA-256 drifted")
    family_attribute_inventory = "".join(
        f"{path}\t{name}\t{attributes}\n"
        for path, name, attributes, _, _ in family_tests
    )
    if (
        _sha256(family_attribute_inventory.encode())
        != TEST_NAMES_AND_ATTRIBUTES_FAMILY_SHA256
    ):
        findings.append("ordered SoraCloud family test names/attributes SHA-256 drifted")
    family_assertion_inventory = "".join(
        f"{path}\t{name}\t{assertions}\t{wrappers}\n"
        for path, name, _, assertions, wrappers in family_tests
    )
    if (
        _sha256(family_assertion_inventory.encode())
        != TEST_ASSERTION_COUNTS_FAMILY_SHA256
    ):
        findings.append("per-test SoraCloud family assertion/expect inventory drifted")

    non_cfg_names = [
        match.group("name")
        for match in TOP_LEVEL_FUNCTION_PATTERN.finditer(source)
        if CFG_ATTRIBUTE_PATTERN.search(match.group("attrs")) is None
    ]
    duplicate_functions = sorted(
        name for name, count in Counter(non_cfg_names).items() if count > 1
    )
    if duplicate_functions:
        findings.append(
            "duplicate non-cfg top-level function definitions: "
            + ", ".join(duplicate_functions)
        )

    invocation_count = len(INCLUDE_INVOCATION_PATTERN.findall(source))
    includes = INCLUDE_LITERAL_PATTERN.findall(source)
    if len(includes) != invocation_count:
        findings.append("every include_str!/include_bytes! must use one literal path")
    asset_by_include = {
        asset.path.relative_to(SOURCE.parent).as_posix(): asset for asset in ASSETS
    }
    consumed_assets: list[Asset] = []
    consumer_counts: Counter[str] = Counter()
    for kind, value in includes:
        relative = Path(value)
        if relative.is_absolute() or ".." in relative.parts:
            findings.append(f"unsafe include_{kind}! target: {value}")
            continue
        _read_regular(root, SOURCE.parent / relative, findings)
        if value in asset_by_include:
            consumer_counts[value] += 1
            consumed_assets.append(asset_by_include[value])
            if kind != "str":
                findings.append(f"text template must use include_str!: {value}")
    if tuple(consumed_assets) != ASSETS:
        findings.append("migrated template source-consumption order drifted")

    expected_asset_paths = {asset.path for asset in ASSETS}
    if len(expected_asset_paths) != len(ASSETS):
        findings.append("migrated template path inventory contains duplicates")
    for asset in ASSETS:
        value = asset.path.relative_to(SOURCE.parent).as_posix()
        if consumer_counts[value] != 1:
            findings.append(
                f"migrated template must have exactly one source consumer: {asset.path}"
            )
        asset_payload = _read_regular(root, asset.path, findings)
        if asset_payload is None:
            continue
        if len(asset_payload) != asset.bytes:
            findings.append(f"migrated template byte length drifted: {asset.path}")
        if _sha256(asset_payload) != asset.sha256:
            findings.append(f"migrated template SHA-256 drifted: {asset.path}")

    package = root / ASSET_ROOT
    if package.is_symlink() or not package.is_dir():
        findings.append(f"missing package-local template directory: {ASSET_ROOT}")
    else:
        observed_asset_paths = {
            path.relative_to(root)
            for path in package.iterdir()
            if (path.is_file() or path.is_symlink())
            and path.name not in {"asset_manifest.json", "check_asset_manifest.py"}
        }
        if observed_asset_paths != expected_asset_paths:
            missing = sorted(str(path) for path in expected_asset_paths - observed_asset_paths)
            extra = sorted(str(path) for path in observed_asset_paths - expected_asset_paths)
            findings.append(
                f"package-local migrated template inventory drifted: missing={missing}, extra={extra}"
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
    findings = check(parse_args(argv).root)
    if findings:
        for finding in findings:
            print(f"error: {finding}", file=sys.stderr)
        return 1
    print(
        "CLI SoraCloud asset migration OK: "
        f"{OPENING_RUST_LINES} -> {CLOSING_RUST_LINES} Rust lines "
        f"({NET_RUST_LINE_REDUCTION} net reduction), "
        f"{len(ASSETS)} templates, {TEST_COUNT} named tests"
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
