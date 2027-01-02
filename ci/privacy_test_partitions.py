#!/usr/bin/env python3
"""Build and verify test partitions without changing the selected Rust execution feature graph."""
from __future__ import annotations

import argparse
import json
import subprocess
import sys
from pathlib import Path

PARTITIONS = 8
# The 6,393-test execution archive exceeded a six-hour worker. Avoid empty
# hash buckets for focused changes by scaling with distinct runnable names.
OTHER_TESTS_PER_PARTITION = 32
PRIVACY = "iroha_core_privacy"
OUTPUT = Path("target/ci/privacy")


def selected_tests(inventory: dict, allowed: set[str], *, partition: bool) -> set[tuple[str, str, str]]:
    """Read runnable tests from a complete or partitioned nextest list."""
    selected = set()
    observed_count = 0
    for binary, suite in inventory["rust-suites"].items():
        package = suite["package-name"]
        if package not in allowed or suite["binary-id"] != binary or suite["status"] != "listed":
            raise ValueError(f"unexpected test suite {binary} from {package}")
        for name, case in suite["testcases"].items():
            observed_count += 1
            filtered = case["filter-match"]
            if case["ignored"] and filtered == {"status": "mismatch", "reason": "ignored"}:
                continue
            if not case["ignored"] and filtered == {"status": "matches"}:
                selected.add((package, binary, name))
                continue
            if partition and not case["ignored"] and filtered == {"status": "mismatch", "reason": "partition"}:
                continue
            raise ValueError(f"unexpected test filter for {binary}::{name}: {filtered}")
    if observed_count != inventory["test-count"]:
        raise ValueError("incomplete test inventory")
    if not selected:
        raise ValueError("inventory selected no runnable tests")
    return selected


def inventory(path: Path, allowed: set[str], *, partition: bool = False) -> set[tuple[str, str, str]]:
    """Read and validate the tests declared in one saved inventory."""
    return selected_tests(json.loads(path.read_text(encoding="utf-8")), allowed, partition=partition)


def test_profile(packages: list[str]) -> list[str]:
    """Use one checked test profile for doctests, native discovery and both archives."""
    profile = ["--config", "profile.test.package.iroha_core_privacy.opt-level=3",
               "--config", "profile.test.package.iroha_execution_stark.opt-level=2"]
    if "iroha_core_zk" in packages:
        # A single affine-opening case exceeded 349 minutes on a six-hour
        # worker. Partitions cannot divide a single test. Keep the same
        # assertions and overflow checks when optimizing its dependencies.
        for package in ("iroha_core_zk", "iroha_zkp_vole", "sha3", "shake", "aes"):
            key = f"profile.test.package.{package}"
            profile.extend([
                "--config", f"{key}.opt-level=3",
                "--config", f"{key}.debug-assertions=true",
                "--config", f"{key}.overflow-checks=true",
            ])
    return profile


def build(packages: list[str]) -> None:
    """Compile the original package set once and archive the selected native binaries by owner."""
    sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "scripts"))
    from rust_ci import commands_for_checks

    command, = commands_for_checks(packages, ["test"])
    if command[:4] != ["cargo", "test", "--locked", "--no-fail-fast"]:
        raise ValueError("unsupported Rust test command")
    # Reuse the router's exact default features, target gates and package arguments.
    arguments = command[4:]
    profile = test_profile(packages)
    OUTPUT.mkdir(parents=True, exist_ok=True)
    subprocess.run([*command[:4], *profile, *arguments, "--doc"], check=True)
    native = ["cargo", "nextest"]
    common = ["--profile", "default", "--locked", *profile, *arguments]
    complete = OUTPUT / "complete.json"
    with complete.open("w", encoding="utf-8") as handle:
        subprocess.run([*native, "list", *common, "--ignore-default-filter", "--message-format", "json"],
                       stdout=handle, check=True)
    tests = inventory(complete, set(packages))
    if not any(package == PRIVACY for package, _, _ in tests):
        raise ValueError("complete inventory has no runnable privacy tests")
    archives = [("tests", f"package({PRIVACY})")]
    if any(package != PRIVACY for package, _, _ in tests):
        archives.append(("other", f"not package({PRIVACY})"))
    for name, selector in archives:
        path = OUTPUT / f"{name}.tar.zst"
        subprocess.run([*native, "archive", *common, "--filterset", selector, "--archive-file", str(path)], check=True)
        print(f"{path}: {path.stat().st_size:,} compressed bytes", flush=True)


def worker_plan(tests: set[tuple[str, str, str]]) -> list[dict[str, int | str]]:
    """Use the same native archive partitions for scheduling and receipt verification."""
    workers = [{"index": i, "partition": f"hash:{i}/{PARTITIONS}"} for i in range(1, PARTITIONS + 1)]
    other = {name for package, _, name in tests if package != PRIVACY}
    if other:
        count = min(PARTITIONS, max(1, len(other) // OTHER_TESTS_PER_PARTITION))
        workers.extend({"index": f"other-{i}", "partition": f"hash:{i}/{count}" if count > 1 else ""}
                       for i in range(1, count + 1))
    return workers


def verify(root: Path, packages: set[str]) -> None:
    """Require disjoint, successful receipts that cover the full resolved Cargo test suite."""
    expected = inventory(root / "complete.json", packages)
    workers = worker_plan(expected)
    receipts = {f"partition-{worker['index']}.json": worker for worker in workers}
    if {path.name for path in root.glob("*.json")} != {"complete.json", *receipts}:
        raise ValueError("missing or unexpected execution test partition")
    seen = set()
    for name, worker in receipts.items():
        allowed = packages - {PRIVACY} if str(worker["index"]).startswith("other-") else {PRIVACY}
        tests = inventory(root / name, allowed, partition=bool(worker["partition"]))
        if seen.intersection(tests):
            raise ValueError(f"duplicate execution tests in {name}")
        seen.update(tests)
    if seen != expected:
        raise ValueError(f"test coverage differs: missing={sorted(expected - seen)}, extra={sorted(seen - expected)}")
    print(f"All {len(seen)} runnable tests covered once")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--verify", type=Path)
    mode.add_argument("--build", action="store_true")
    mode.add_argument("--plan", type=Path)
    parser.add_argument("--packages", default=PRIVACY)
    args = parser.parse_args()
    packages = args.packages.split(",")
    if PRIVACY not in packages or len(packages) != len(set(packages)):
        parser.error("expected a unique execution package selection including iroha_core_privacy")
    if args.build:
        build(packages)
    elif args.verify:
        verify(args.verify, set(packages))
    else:
        expected = inventory(args.plan, set(packages)) if args.plan else set()
        workers = worker_plan(expected)
        if args.plan:
            print(f"has_other={str(len(workers) > PARTITIONS).lower()}")
            print("matrix=" + json.dumps({"include": workers}))
        else:
            print(json.dumps({"include": workers}))
