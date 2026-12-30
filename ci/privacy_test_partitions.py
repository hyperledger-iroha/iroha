#!/usr/bin/env python3
"""Build and verify test partitions without changing the selected Rust execution feature graph."""
from __future__ import annotations

import argparse
import json
import subprocess
import sys
from pathlib import Path

PARTITIONS = 8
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


def build(packages: list[str]) -> None:
    """Compile the original package set once and archive the selected native binaries by owner."""
    sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "scripts"))
    from rust_ci import commands_for_checks

    command, = commands_for_checks(packages, ["test"])
    if command[:4] != ["cargo", "test", "--locked", "--no-fail-fast"]:
        raise ValueError("unsupported Rust test command")
    # Reuse the router's exact default features, target gates and package arguments.
    arguments = command[4:]
    profile = ["--config", "profile.test.package.iroha_core_privacy.opt-level=3",
               "--config", "profile.test.package.iroha_execution_stark.opt-level=2"]
    if "iroha_core_zk" in packages:
        # A single unoptimized RAM-LFE test ran for over 20,760 s. More
        # partitions cannot split it. Optimize its owners only for this test
        # build, retaining the same checked arithmetic and assertions.
        for owner in ("iroha_core_zk", "iroha_fhe", "iroha_zkp_vole"):
            prefix = f"profile.test.package.{owner}"
            profile.extend([
                "--config", f"{prefix}.opt-level=3",
                "--config", f"{prefix}.debug-assertions=true",
                "--config", f"{prefix}.overflow-checks=true",
            ])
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


def workers_for(tests: set[tuple[str, str, str]]) -> list[dict]:
    """Spread auxiliary runnable cases round-robin across the one prebuilt archive."""
    workers = [{"index": i, "partition": f"hash:{i}/{PARTITIONS}"} for i in range(1, PARTITIONS + 1)]
    # nextest slice partitions the matching tests across binaries. Even a one-test
    # auxiliary selection gets a nonempty worker, so --no-tests=fail stays strict.
    count = min(PARTITIONS, sum(package != PRIVACY for package, _, _ in tests))
    workers.extend({"index": f"other-{i}", "partition": f"slice:{i}/{count}"} for i in range(1, count + 1))
    return workers


def suite_cases(report: dict, packages: set[str]) -> dict:
    """Keep every binary and test identity, including ignored and empty harnesses."""
    return {
        (suite["package-name"], binary): {name: case["ignored"] for name, case in suite["testcases"].items()}
        for binary, suite in report["rust-suites"].items() if suite["package-name"] in packages
    }


def verify(root: Path, packages: set[str]) -> None:
    """Require disjoint, successful receipts that cover the full resolved Cargo test suite."""
    complete = json.loads((root / "complete.json").read_text(encoding="utf-8"))
    expected = selected_tests(complete, packages, partition=False)
    workers = workers_for(expected)
    expected_files = {"complete.json", *(f"partition-{row['index']}.json" for row in workers)}
    if {path.name for path in root.glob("*.json")} != expected_files:
        raise ValueError("missing or unexpected test partition receipt")
    seen = set()
    for row in workers:
        index = row["index"]
        allowed = packages - {PRIVACY} if isinstance(index, str) else {PRIVACY}
        name = f"partition-{index}.json"
        report = json.loads((root / name).read_text(encoding="utf-8"))
        tests = selected_tests(report, allowed, partition=True)
        if suite_cases(report, allowed) != suite_cases(complete, allowed):
            raise ValueError(f"test declarations differ in {name}")
        if seen.intersection(tests):
            raise ValueError(f"duplicate tests in {name}")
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
        workers = workers_for(expected)
        if args.plan:
            print(f"has_other={str(len(workers) > PARTITIONS).lower()}")
            print("matrix=" + json.dumps({"include": workers}))
        else:
            print(json.dumps({"include": workers}))
