#!/usr/bin/env python3
"""Enforce per-file and aggregate line-count ratchets for tracked source."""

from __future__ import annotations

import argparse
import json
import os
import stat
import subprocess
import sys
from dataclasses import dataclass
from pathlib import Path, PurePosixPath
from typing import Any, Iterable


SCHEMA_VERSION = 2
DEFAULT_PRODUCTION_LIMIT = 5_000
DEFAULT_TEST_LIMIT = 3_000
DEFAULT_RUST_HEAD_BASELINE = 4_638_696
DEFAULT_RUST_CURRENT_CEILING = 4_638_696
DEFAULT_RUST_HARD_CEILING = 4_174_826
DEFAULT_RUST_WORKING_TARGET = 4_128_696
FIRST_PARTY_RUST_EXCLUDED_PREFIXES = ("vendor/",)
AGGREGATE_RUST_PATH = "<first-party-rust>"
SOURCE_SUFFIXES = frozenset(
    {
        ".c",
        ".cc",
        ".cpp",
        ".cs",
        ".go",
        ".h",
        ".hpp",
        ".java",
        ".js",
        ".kt",
        ".kts",
        ".m",
        ".mm",
        ".py",
        ".rs",
        ".sh",
        ".swift",
        ".ts",
        ".tsx",
    }
)
DEFAULT_EXCLUDED_PREFIXES = (
    "docs/portal/node_modules/",
    "target/",
    "vendor/",
)


@dataclass(frozen=True)
class AggregateRustBudget:
    """Repository-wide first-party Rust line-count ratchet and goals."""

    head_baseline_lines: int
    current_ceiling_lines: int
    hard_ceiling_lines: int
    working_target_lines: int


@dataclass(frozen=True)
class Budget:
    """Checked-in source budget configuration."""

    production_limit: int
    test_limit: int
    excluded_prefixes: tuple[str, ...]
    exceptions: dict[str, int]
    aggregate_rust: AggregateRustBudget


@dataclass(frozen=True)
class Finding:
    """One source-budget violation."""

    path: str
    message: str


def parse_args() -> argparse.Namespace:
    parser = argparse.ArgumentParser(
        description=(
            "Check tracked source files against production/test line limits. "
            "Files already above a limit and aggregate first-party Rust lines "
            "must match exact no-growth baselines."
        )
    )
    parser.add_argument(
        "--root",
        type=Path,
        default=Path(__file__).resolve().parents[1],
        help="Repository root (default: inferred from this script).",
    )
    parser.add_argument(
        "--baseline",
        type=Path,
        default=Path("ci/source_file_budget.json"),
        help="Budget baseline path, relative to --root by default.",
    )
    parser.add_argument(
        "--write-baseline",
        action="store_true",
        help=(
            "Rewrite the baseline from the current tracked tree. Use this after "
            "reviewing intentional file splits or other line-count reductions; "
            "aggregate growth is never accepted."
        ),
    )
    parser.add_argument(
        "--json-out",
        type=Path,
        help="Write a machine-readable report; use `-` for stdout.",
    )
    return parser.parse_args()


def canonical_prefix(prefix: str) -> str:
    """Validate and normalize a repository-relative exclusion prefix."""
    normalized = prefix.replace("\\", "/").strip("/")
    path = PurePosixPath(normalized)
    if not normalized or path.is_absolute() or ".." in path.parts:
        raise ValueError(f"invalid excluded prefix: {prefix!r}")
    return f"{normalized}/"


def parse_non_negative_int(payload: Any, field: str) -> int:
    """Parse a non-negative integer while rejecting booleans."""
    if isinstance(payload, bool) or not isinstance(payload, int) or payload < 0:
        raise ValueError(f"{field} must be a non-negative integer")
    return payload


def load_budget(path: Path) -> Budget:
    """Load and validate a source budget baseline."""
    payload: Any = json.loads(path.read_text(encoding="utf-8"))
    if not isinstance(payload, dict):
        raise ValueError("source budget must be a JSON object")
    if payload.get("schema_version") != SCHEMA_VERSION:
        raise ValueError(
            f"source budget schema_version must be {SCHEMA_VERSION}"
        )

    limits = payload.get("limits")
    if not isinstance(limits, dict):
        raise ValueError("source budget limits must be a JSON object")
    production_limit = parse_non_negative_int(
        limits.get("production"), "limits.production"
    )
    test_limit = parse_non_negative_int(limits.get("test"), "limits.test")
    if production_limit == 0 or test_limit == 0:
        raise ValueError("source budget limits must be greater than zero")

    raw_prefixes = payload.get("excluded_prefixes", [])
    if not isinstance(raw_prefixes, list) or not all(
        isinstance(prefix, str) for prefix in raw_prefixes
    ):
        raise ValueError("excluded_prefixes must be an array of strings")
    excluded_prefixes = tuple(
        sorted({canonical_prefix(prefix) for prefix in raw_prefixes})
    )

    raw_exceptions = payload.get("exceptions")
    if not isinstance(raw_exceptions, dict):
        raise ValueError("source budget exceptions must be a JSON object")
    exceptions: dict[str, int] = {}
    for raw_path, raw_limit in raw_exceptions.items():
        if not isinstance(raw_path, str):
            raise ValueError("source budget exception paths must be strings")
        normalized = normalize_relative_path(raw_path)
        exceptions[normalized] = parse_non_negative_int(
            raw_limit, f"exceptions.{normalized}"
        )

    raw_aggregate = payload.get("aggregate_rust")
    if not isinstance(raw_aggregate, dict):
        raise ValueError("aggregate_rust must be a JSON object")
    aggregate_rust = AggregateRustBudget(
        head_baseline_lines=parse_non_negative_int(
            raw_aggregate.get("head_baseline_lines"),
            "aggregate_rust.head_baseline_lines",
        ),
        current_ceiling_lines=parse_non_negative_int(
            raw_aggregate.get("current_ceiling_lines"),
            "aggregate_rust.current_ceiling_lines",
        ),
        hard_ceiling_lines=parse_non_negative_int(
            raw_aggregate.get("hard_ceiling_lines"),
            "aggregate_rust.hard_ceiling_lines",
        ),
        working_target_lines=parse_non_negative_int(
            raw_aggregate.get("working_target_lines"),
            "aggregate_rust.working_target_lines",
        ),
    )
    if (
        aggregate_rust.head_baseline_lines == 0
        or aggregate_rust.hard_ceiling_lines == 0
        or aggregate_rust.working_target_lines == 0
    ):
        raise ValueError("aggregate Rust baseline and goals must be greater than zero")
    if aggregate_rust.current_ceiling_lines > aggregate_rust.head_baseline_lines:
        raise ValueError(
            "aggregate_rust.current_ceiling_lines must not exceed the HEAD baseline"
        )
    if aggregate_rust.hard_ceiling_lines > aggregate_rust.head_baseline_lines:
        raise ValueError(
            "aggregate_rust.hard_ceiling_lines must not exceed the HEAD baseline"
        )
    if aggregate_rust.working_target_lines > aggregate_rust.hard_ceiling_lines:
        raise ValueError(
            "aggregate_rust.working_target_lines must not exceed the hard ceiling"
        )

    return Budget(
        production_limit=production_limit,
        test_limit=test_limit,
        excluded_prefixes=excluded_prefixes,
        exceptions=exceptions,
        aggregate_rust=aggregate_rust,
    )


def normalize_relative_path(path: str | PurePosixPath) -> str:
    """Return one canonical, repository-relative POSIX path."""
    normalized = str(path).replace("\\", "/")
    pure = PurePosixPath(normalized)
    if not normalized or pure.is_absolute() or ".." in pure.parts:
        raise ValueError(f"invalid repository-relative path: {path!r}")
    return pure.as_posix()


def tracked_paths(root: Path) -> list[str]:
    """Return tracked and unignored untracked candidate paths in stable order."""
    output = subprocess.check_output(
        ["git", "ls-files", "--cached", "--others", "--exclude-standard", "-z"],
        cwd=root,
    )
    decoded = os.fsdecode(output)
    paths = (
        normalize_relative_path(path)
        for path in decoded.split("\0")
        if path
    )
    # A refactor may add or remove files before its commit exists. The budget
    # governs the complete candidate tree on disk; stale baseline entries still
    # make a later validation fail closed.
    return sorted(path for path in paths if os.path.lexists(root / path))


def is_source_path(path: str) -> bool:
    """Return whether a tracked path is governed as source code."""
    return PurePosixPath(path).suffix.lower() in SOURCE_SUFFIXES


def is_test_path(path: str) -> bool:
    """Classify source paths that are tests, fixtures, examples, or benchmarks."""
    pure = PurePosixPath(path)
    parts = set(pure.parts)
    name = pure.name.lower()
    return (
        bool(parts & {"benches", "examples", "fixtures", "test", "tests"})
        or name.startswith("test_")
        or "_test." in name
        or ".test." in name
        or name.endswith("tests.rs")
    )


def is_excluded(path: str, prefixes: tuple[str, ...]) -> bool:
    """Return whether a repository-relative path is under an excluded prefix."""
    return any(path.startswith(prefix) for prefix in prefixes)


def source_line_count(root: Path, relative: str) -> int:
    """Read one regular UTF-8 source file and count logical lines."""
    path = root / relative
    metadata = path.lstat()
    if not stat.S_ISREG(metadata.st_mode):
        raise ValueError(f"{relative} is not a regular file")
    text = path.read_text(encoding="utf-8")
    return len(text.splitlines())


def collect_counts(
    root: Path,
    paths: Iterable[str],
    excluded_prefixes: tuple[str, ...],
) -> dict[str, int]:
    """Count governed tracked sources, failing closed on unreadable inputs."""
    counts: dict[str, int] = {}
    for path in paths:
        if not is_source_path(path) or is_excluded(path, excluded_prefixes):
            continue
        counts[path] = source_line_count(root, path)
    return counts


def collect_first_party_rust_counts(
    root: Path,
    paths: Iterable[str],
) -> dict[str, int]:
    """Count tracked Rust sources while excluding vendored code unconditionally."""

    return collect_counts(
        root,
        (path for path in paths if PurePosixPath(path).suffix.lower() == ".rs"),
        FIRST_PARTY_RUST_EXCLUDED_PREFIXES,
    )


def limit_for(path: str, budget: Budget) -> int:
    """Return the default limit for one source path."""
    return budget.test_limit if is_test_path(path) else budget.production_limit


def evaluate(counts: dict[str, int], budget: Budget) -> list[Finding]:
    """Compare observed line counts with exact ratcheting exceptions."""
    findings: list[Finding] = []
    for path, lines in sorted(counts.items()):
        default_limit = limit_for(path, budget)
        baseline = budget.exceptions.get(path)
        if baseline is None:
            if lines > default_limit:
                findings.append(
                    Finding(
                        path,
                        f"{lines} lines exceeds the {default_limit}-line "
                        f"{'test' if is_test_path(path) else 'production'} limit",
                    )
                )
            continue
        if baseline <= default_limit:
            findings.append(
                Finding(
                    path,
                    f"stale exception {baseline} is not above the {default_limit}-line limit",
                )
            )
        elif lines > baseline:
            findings.append(
                Finding(path, f"grew from baseline {baseline} to {lines} lines")
            )
        elif lines < baseline:
            findings.append(
                Finding(
                    path,
                    f"shrunk from baseline {baseline} to {lines} lines; "
                    "refresh the baseline to ratchet it down",
                )
            )

    for path in sorted(set(budget.exceptions) - set(counts)):
        findings.append(Finding(path, "stale exception for a missing or excluded source"))
    return findings


def evaluate_aggregate_rust(
    lines: int,
    aggregate: AggregateRustBudget,
) -> list[Finding]:
    """Require the repository-wide Rust total to match its ratcheting ceiling."""

    if lines > aggregate.current_ceiling_lines:
        return [
            Finding(
                AGGREGATE_RUST_PATH,
                f"grew from aggregate ceiling {aggregate.current_ceiling_lines} "
                f"to {lines} lines",
            )
        ]
    if lines < aggregate.current_ceiling_lines:
        return [
            Finding(
                AGGREGATE_RUST_PATH,
                f"shrunk from aggregate ceiling {aggregate.current_ceiling_lines} "
                f"to {lines} lines; refresh the baseline to ratchet it down",
            )
        ]
    return []


def aggregate_rust_report(
    *,
    files: int,
    lines: int,
    aggregate: AggregateRustBudget,
) -> dict[str, int]:
    """Return stable aggregate counters and progress toward both reduction goals."""

    reduction = aggregate.head_baseline_lines - lines
    hard_required = aggregate.head_baseline_lines - aggregate.hard_ceiling_lines
    target_required = aggregate.head_baseline_lines - aggregate.working_target_lines
    return {
        "files": files,
        "lines": lines,
        "head_baseline_lines": aggregate.head_baseline_lines,
        "current_ceiling_lines": aggregate.current_ceiling_lines,
        "reduction_from_head_baseline_lines": reduction,
        "hard_ceiling_lines": aggregate.hard_ceiling_lines,
        "hard_ceiling_progress_lines": min(max(reduction, 0), hard_required),
        "hard_ceiling_remaining_lines": max(
            lines - aggregate.hard_ceiling_lines,
            0,
        ),
        "working_target_lines": aggregate.working_target_lines,
        "working_target_progress_lines": min(max(reduction, 0), target_required),
        "working_target_remaining_lines": max(
            lines - aggregate.working_target_lines,
            0,
        ),
    }


def baseline_payload(
    counts: dict[str, int],
    *,
    production_limit: int,
    test_limit: int,
    excluded_prefixes: tuple[str, ...],
    aggregate_rust: AggregateRustBudget,
    first_party_rust_lines: int,
) -> dict[str, Any]:
    """Build a deterministic exact baseline for currently oversized sources."""
    provisional = Budget(
        production_limit=production_limit,
        test_limit=test_limit,
        excluded_prefixes=excluded_prefixes,
        exceptions={},
        aggregate_rust=aggregate_rust,
    )
    exceptions = {
        path: lines
        for path, lines in sorted(counts.items())
        if lines > limit_for(path, provisional)
    }
    if first_party_rust_lines > aggregate_rust.current_ceiling_lines:
        raise ValueError(
            "refusing to raise aggregate Rust ceiling from "
            f"{aggregate_rust.current_ceiling_lines} to {first_party_rust_lines} lines"
        )
    return {
        "schema_version": SCHEMA_VERSION,
        "limits": {
            "production": production_limit,
            "test": test_limit,
        },
        "aggregate_rust": {
            "head_baseline_lines": aggregate_rust.head_baseline_lines,
            "current_ceiling_lines": first_party_rust_lines,
            "hard_ceiling_lines": aggregate_rust.hard_ceiling_lines,
            "working_target_lines": aggregate_rust.working_target_lines,
        },
        "excluded_prefixes": list(excluded_prefixes),
        "exceptions": exceptions,
    }


def write_json(payload: dict[str, Any], target: Path) -> None:
    """Write stable JSON to a path or stdout."""
    rendered = json.dumps(payload, indent=2, sort_keys=True) + "\n"
    if target == Path("-"):
        sys.stdout.write(rendered)
        return
    target.parent.mkdir(parents=True, exist_ok=True)
    target.write_text(rendered, encoding="utf-8")


def main() -> int:
    args = parse_args()
    root = args.root.resolve()
    baseline_path = (
        args.baseline
        if args.baseline.is_absolute()
        else root / args.baseline
    )

    try:
        if args.write_baseline:
            production_limit = DEFAULT_PRODUCTION_LIMIT
            test_limit = DEFAULT_TEST_LIMIT
            excluded_prefixes = DEFAULT_EXCLUDED_PREFIXES
            aggregate_rust = AggregateRustBudget(
                head_baseline_lines=DEFAULT_RUST_HEAD_BASELINE,
                current_ceiling_lines=DEFAULT_RUST_CURRENT_CEILING,
                hard_ceiling_lines=DEFAULT_RUST_HARD_CEILING,
                working_target_lines=DEFAULT_RUST_WORKING_TARGET,
            )
            if baseline_path.exists():
                current = load_budget(baseline_path)
                production_limit = current.production_limit
                test_limit = current.test_limit
                excluded_prefixes = current.excluded_prefixes
                aggregate_rust = current.aggregate_rust
            paths = tracked_paths(root)
            counts = collect_counts(
                root,
                paths,
                excluded_prefixes,
            )
            rust_counts = collect_first_party_rust_counts(root, paths)
            write_json(
                baseline_payload(
                    counts,
                    production_limit=production_limit,
                    test_limit=test_limit,
                    excluded_prefixes=excluded_prefixes,
                    aggregate_rust=aggregate_rust,
                    first_party_rust_lines=sum(rust_counts.values()),
                ),
                baseline_path,
            )
            print(
                f"updated {baseline_path.relative_to(root)} with "
                f"{sum(lines > (test_limit if is_test_path(path) else production_limit) for path, lines in counts.items())} exceptions "
                f"and aggregate Rust ceiling {sum(rust_counts.values())}"
            )
            return 0

        budget = load_budget(baseline_path)
        paths = tracked_paths(root)
        counts = collect_counts(
            root,
            paths,
            budget.excluded_prefixes,
        )
        rust_counts = collect_first_party_rust_counts(root, paths)
        rust_lines = sum(rust_counts.values())
        findings = [
            *evaluate(counts, budget),
            *evaluate_aggregate_rust(rust_lines, budget.aggregate_rust),
        ]
    except (OSError, ValueError, json.JSONDecodeError, subprocess.CalledProcessError) as err:
        print(f"ERROR: source file budget check failed: {err}", file=sys.stderr)
        return 2

    report = {
        "schema_version": SCHEMA_VERSION,
        "checked_files": len(counts),
        "exception_files": len(budget.exceptions),
        "production_limit": budget.production_limit,
        "test_limit": budget.test_limit,
        "aggregate_rust": aggregate_rust_report(
            files=len(rust_counts),
            lines=rust_lines,
            aggregate=budget.aggregate_rust,
        ),
        "findings": [
            {"path": finding.path, "message": finding.message}
            for finding in findings
        ],
    }
    human_stream = (
        sys.stderr if args.json_out is not None and args.json_out == Path("-") else sys.stdout
    )
    print(
        f"source_file_budget: checked={len(counts)} "
        f"exceptions={len(budget.exceptions)} findings={len(findings)} "
        f"rust_lines={rust_lines} "
        f"hard_remaining={max(rust_lines - budget.aggregate_rust.hard_ceiling_lines, 0)} "
        f"target_remaining={max(rust_lines - budget.aggregate_rust.working_target_lines, 0)}",
        file=human_stream,
    )
    for finding in findings:
        print(f"ERROR: {finding.path}: {finding.message}", file=human_stream)

    if args.json_out is not None:
        try:
            target = (
                args.json_out
                if args.json_out == Path("-") or args.json_out.is_absolute()
                else root / args.json_out
            )
            write_json(report, target)
        except OSError as err:
            print(f"ERROR: failed to write source budget report: {err}", file=sys.stderr)
            return 2
    return 1 if findings else 0


if __name__ == "__main__":
    raise SystemExit(main())
