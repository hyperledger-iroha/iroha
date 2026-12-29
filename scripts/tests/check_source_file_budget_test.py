"""Unit tests for the source file line-budget guard."""

from __future__ import annotations

import importlib.util
import json
import sys
from pathlib import Path

import pytest


MODULE_PATH = Path(__file__).resolve().parents[1] / "check_source_file_budget.py"
ROOT = MODULE_PATH.parents[1]
SPEC = importlib.util.spec_from_file_location("check_source_file_budget", MODULE_PATH)
assert SPEC is not None and SPEC.loader is not None
MODULE = importlib.util.module_from_spec(SPEC)
sys.modules[SPEC.name] = MODULE
SPEC.loader.exec_module(MODULE)


def test_checked_in_aggregate_rust_goals_match_the_approved_baseline() -> None:
    aggregate = MODULE.load_budget(
        ROOT / "ci" / "source_file_budget.json"
    ).aggregate_rust

    assert aggregate.head_baseline_lines == 4_638_696
    assert aggregate.hard_ceiling_lines == 4_174_826
    assert aggregate.working_target_lines == 4_128_696


def budget(**exceptions: int):
    """Build a compact budget fixture."""
    return MODULE.Budget(
        production_limit=5_000,
        test_limit=3_000,
        excluded_prefixes=("vendor/",),
        exceptions=exceptions,
        aggregate_rust=MODULE.AggregateRustBudget(
            head_baseline_lines=10_000,
            current_ceiling_lines=10_000,
            hard_ceiling_lines=9_000,
            working_target_lines=8_500,
        ),
    )


@pytest.mark.parametrize(
    ("path", "expected"),
    [
        ("crates/core/src/lib.rs", False),
        ("crates/core/tests/network.rs", True),
        ("scripts/tests/check_guard_test.py", True),
        ("javascript/client.test.js", True),
        ("crates/core/examples/query.rs", True),
    ],
)
def test_test_path_classification(path: str, expected: bool) -> None:
    assert MODULE.is_test_path(path) is expected


def test_evaluate_enforces_new_file_limits() -> None:
    findings = MODULE.evaluate(
        {
            "crates/core/src/small.rs": 5_000,
            "crates/core/src/large.rs": 5_001,
            "crates/core/tests/large.rs": 3_001,
        },
        budget(),
    )
    assert [(finding.path, finding.message) for finding in findings] == [
        (
            "crates/core/src/large.rs",
            "5001 lines exceeds the 5000-line production limit",
        ),
        (
            "crates/core/tests/large.rs",
            "3001 lines exceeds the 3000-line test limit",
        ),
    ]


def test_evaluate_requires_exact_ratcheting_baselines() -> None:
    source = "crates/core/src/state.rs"
    baseline = budget(**{source: 12_000})

    assert MODULE.evaluate({source: 12_000}, baseline) == []
    assert "grew from baseline 12000 to 12001" in MODULE.evaluate(
        {source: 12_001}, baseline
    )[0].message
    assert "refresh the baseline to ratchet it down" in MODULE.evaluate(
        {source: 11_999}, baseline
    )[0].message


def test_evaluate_rejects_stale_and_missing_exceptions() -> None:
    findings = MODULE.evaluate(
        {"crates/core/src/stale.rs": 100},
        budget(
            **{
                "crates/core/src/stale.rs": 4_000,
                "crates/core/src/missing.rs": 7_000,
            }
        ),
    )
    assert [finding.path for finding in findings] == [
        "crates/core/src/stale.rs",
        "crates/core/src/missing.rs",
    ]


def test_baseline_payload_only_records_oversized_sources() -> None:
    aggregate = MODULE.AggregateRustBudget(
        head_baseline_lines=10_000,
        current_ceiling_lines=10_000,
        hard_ceiling_lines=9_000,
        working_target_lines=8_500,
    )
    payload = MODULE.baseline_payload(
        {
            "crates/core/src/lib.rs": 5_001,
            "crates/core/src/small.rs": 50,
            "crates/core/tests/large.rs": 3_001,
        },
        production_limit=5_000,
        test_limit=3_000,
        excluded_prefixes=("vendor/",),
        aggregate_rust=aggregate,
        first_party_rust_lines=9_500,
    )
    assert payload["exceptions"] == {
        "crates/core/src/lib.rs": 5_001,
        "crates/core/tests/large.rs": 3_001,
    }
    assert payload["aggregate_rust"]["current_ceiling_lines"] == 9_500


def test_aggregate_rust_growth_fails_and_reductions_ratchet() -> None:
    aggregate = MODULE.AggregateRustBudget(
        head_baseline_lines=1_000,
        current_ceiling_lines=900,
        hard_ceiling_lines=800,
        working_target_lines=750,
    )

    growth = MODULE.evaluate_aggregate_rust(901, aggregate)
    reduction = MODULE.evaluate_aggregate_rust(850, aggregate)
    assert "grew from aggregate ceiling 900 to 901" in growth[0].message
    assert "refresh the baseline to ratchet it down" in reduction[0].message

    report = MODULE.aggregate_rust_report(
        files=3,
        lines=850,
        aggregate=aggregate,
    )
    assert report["reduction_from_head_baseline_lines"] == 150
    assert report["hard_ceiling_progress_lines"] == 150
    assert report["hard_ceiling_remaining_lines"] == 50
    assert report["working_target_progress_lines"] == 150
    assert report["working_target_remaining_lines"] == 100

    payload = MODULE.baseline_payload(
        {"crates/core/src/lib.rs": 850},
        production_limit=5_000,
        test_limit=3_000,
        excluded_prefixes=("vendor/",),
        aggregate_rust=aggregate,
        first_party_rust_lines=850,
    )
    assert payload["aggregate_rust"]["current_ceiling_lines"] == 850

    at_hard = MODULE.baseline_payload(
        {"crates/core/src/lib.rs": 800},
        production_limit=5_000,
        test_limit=3_000,
        excluded_prefixes=("vendor/",),
        aggregate_rust=aggregate,
        first_party_rust_lines=800,
    )["aggregate_rust"]
    completed = MODULE.AggregateRustBudget(**at_hard)
    assert completed.current_ceiling_lines == completed.hard_ceiling_lines
    assert "grew from aggregate ceiling 800 to 801" in MODULE.evaluate_aggregate_rust(
        801,
        completed,
    )[0].message

    with pytest.raises(ValueError, match="refusing to raise aggregate Rust ceiling"):
        MODULE.baseline_payload(
            {"crates/core/src/lib.rs": 901},
            production_limit=5_000,
            test_limit=3_000,
            excluded_prefixes=("vendor/",),
            aggregate_rust=aggregate,
            first_party_rust_lines=901,
        )


def test_first_party_rust_counts_excludes_vendor(tmp_path: Path) -> None:
    first_party = tmp_path / "crates" / "core" / "src" / "lib.rs"
    vendored = tmp_path / "vendor" / "dependency" / "src" / "lib.rs"
    script = tmp_path / "scripts" / "check.py"
    for path, contents in (
        (first_party, "one\ntwo\n"),
        (vendored, "one\ntwo\nthree\n"),
        (script, "one\n"),
    ):
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(contents, encoding="utf-8")

    assert MODULE.collect_first_party_rust_counts(
        tmp_path,
        (
            "crates/core/src/lib.rs",
            "vendor/dependency/src/lib.rs",
            "scripts/check.py",
        ),
    ) == {"crates/core/src/lib.rs": 2}


def test_load_budget_validates_and_normalizes(tmp_path: Path) -> None:
    path = tmp_path / "budget.json"
    path.write_text(
        json.dumps(
            {
                "schema_version": 2,
                "limits": {"production": 5_000, "test": 3_000},
                "excluded_prefixes": ["vendor", "target/"],
                "exceptions": {"crates/core/src/lib.rs": 6_000},
                "aggregate_rust": {
                    "head_baseline_lines": 6_000,
                    "current_ceiling_lines": 6_000,
                    "hard_ceiling_lines": 5_500,
                    "working_target_lines": 5_000,
                },
            }
        ),
        encoding="utf-8",
    )
    parsed = MODULE.load_budget(path)
    assert parsed.excluded_prefixes == ("target/", "vendor/")
    assert parsed.exceptions == {"crates/core/src/lib.rs": 6_000}
    assert parsed.aggregate_rust.current_ceiling_lines == 6_000


def test_source_line_count_uses_logical_lines_and_rejects_symlinks(
    tmp_path: Path,
) -> None:
    source = tmp_path / "source.rs"
    source.write_text("one\ntwo\n", encoding="utf-8")
    assert MODULE.source_line_count(tmp_path, "source.rs") == 2

    link = tmp_path / "link.rs"
    link.symlink_to(source)
    with pytest.raises(ValueError, match="not a regular file"):
        MODULE.source_line_count(tmp_path, "link.rs")


def test_tracked_paths_uses_the_complete_candidate_tree(
    tmp_path: Path,
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    (tmp_path / "present.rs").write_text("//! Present.\n", encoding="utf-8")
    commands: list[list[str]] = []

    def check_output(command, **_kwargs):
        commands.append(command)
        return b"missing.rs\0present.rs\0untracked.rs\0"

    (tmp_path / "untracked.rs").write_text("//! New.\n", encoding="utf-8")
    monkeypatch.setattr(MODULE.subprocess, "check_output", check_output)

    assert MODULE.tracked_paths(tmp_path) == ["present.rs", "untracked.rs"]
    assert commands == [
        ["git", "ls-files", "--cached", "--others", "--exclude-standard", "-z"]
    ]
