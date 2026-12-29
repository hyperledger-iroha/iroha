"""Unit tests for the source file line-budget guard."""

from __future__ import annotations

import importlib.util
import json
import subprocess
import sys
from pathlib import Path

import pytest


MODULE_PATH = Path(__file__).resolve().parents[1] / "check_source_file_budget.py"
SPEC = importlib.util.spec_from_file_location("check_source_file_budget", MODULE_PATH)
assert SPEC is not None and SPEC.loader is not None
MODULE = importlib.util.module_from_spec(SPEC)
sys.modules[SPEC.name] = MODULE
SPEC.loader.exec_module(MODULE)


def aggregate_budget(
    *,
    baseline: int = 1_000,
    closeout_ceiling: int = 900,
    ratchet_ceiling: int = 950,
    working_target: int = 850,
):
    """Build a compact aggregate Rust budget fixture."""

    return MODULE.AggregateRustBudget(
        baseline=baseline,
        closeout_ceiling=closeout_ceiling,
        ratchet_ceiling=ratchet_ceiling,
        working_target=working_target,
    )


def initialize_git_repository(path: Path) -> None:
    """Create a quiet Git repository for candidate-tree integration tests."""

    subprocess.run(["git", "init", "-q"], cwd=path, check=True)


def write_budget(path: Path, aggregate: dict[str, int]) -> None:
    """Write one schema-v2 source-budget fixture."""

    path.write_text(
        json.dumps(
            {
                "schema_version": 2,
                "limits": {"production": 5_000, "test": 3_000},
                "excluded_prefixes": ["target/", "vendor/"],
                "exceptions": {},
                "aggregate_rust": aggregate,
            }
        ),
        encoding="utf-8",
    )


def budget(**exceptions: int):
    """Build a compact budget fixture."""
    return MODULE.Budget(
        production_limit=5_000,
        test_limit=3_000,
        excluded_prefixes=("vendor/",),
        exceptions=exceptions,
        aggregate_rust=None,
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


def test_evaluate_enforces_ratchet_and_optional_closeout_objective() -> None:
    aggregate = aggregate_budget()
    configured = MODULE.Budget(
        production_limit=5_000,
        test_limit=3_000,
        excluded_prefixes=("vendor/",),
        exceptions={},
        aggregate_rust=aggregate,
    )
    counts = {
        "crates/a/src/lib.rs": 600,
        "crates/b/tests/cases.rs": 301,
        "scripts/helper.py": 10,
    }
    assert MODULE.evaluate(counts, configured) == []
    finding = MODULE.evaluate(
        {
            "crates/a/src/lib.rs": 650,
            "crates/b/tests/cases.rs": 301,
            "scripts/helper.py": 10,
        },
        configured,
    )
    assert [(item.path, item.message) for item in finding] == [
        (
            "<aggregate Rust>",
            "951 lines exceeds the aggregate ratchet 950",
        )
    ]
    assert MODULE.evaluate(
        {"crates/a/src/lib.rs": 599, "crates/b/tests/cases.rs": 301},
        configured,
    ) == []
    objective_finding = MODULE.evaluate(
        counts,
        configured,
        require_objective=True,
    )
    assert [(item.path, item.message) for item in objective_finding] == [
        (
            "<aggregate Rust objective>",
            "901 lines exceeds the closeout ceiling 900",
        )
    ]
    assert MODULE.evaluate(
        {"crates/a/src/lib.rs": 599, "crates/b/tests/cases.rs": 301},
        configured,
        require_objective=True,
    ) == []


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
    payload = MODULE.baseline_payload(
        {
            "crates/core/src/lib.rs": 5_001,
            "crates/core/src/small.rs": 50,
            "crates/core/tests/large.rs": 3_001,
        },
        production_limit=5_000,
        test_limit=3_000,
        excluded_prefixes=("vendor/",),
    )
    assert payload["exceptions"] == {
        "crates/core/src/lib.rs": 5_001,
        "crates/core/tests/large.rs": 3_001,
    }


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
                    "baseline": 10_000,
                    "closeout_ceiling": 9_000,
                    "ratchet_ceiling": 9_500,
                    "working_target": 8_500,
                },
            }
        ),
        encoding="utf-8",
    )
    parsed = MODULE.load_budget(path)
    assert parsed.excluded_prefixes == ("target/", "vendor/")
    assert parsed.exceptions == {"crates/core/src/lib.rs": 6_000}
    assert parsed.aggregate_rust == MODULE.AggregateRustBudget(
        baseline=10_000,
        closeout_ceiling=9_000,
        ratchet_ceiling=9_500,
        working_target=8_500,
    )


def test_load_budget_requires_the_aggregate_rust_contract(tmp_path: Path) -> None:
    path = tmp_path / "budget.json"
    path.write_text(
        json.dumps(
            {
                "schema_version": 2,
                "limits": {"production": 5_000, "test": 3_000},
                "excluded_prefixes": [],
                "exceptions": {},
            }
        ),
        encoding="utf-8",
    )
    with pytest.raises(ValueError, match="aggregate_rust.*mandatory"):
        MODULE.load_budget(path)


def test_baseline_payload_preserves_aggregate_targets() -> None:
    aggregate = MODULE.AggregateRustBudget(
        baseline=10_000,
        closeout_ceiling=9_000,
        ratchet_ceiling=9_500,
        working_target=8_500,
    )
    payload = MODULE.baseline_payload(
        {"crates/core/src/lib.rs": 5_001},
        production_limit=5_000,
        test_limit=3_000,
        excluded_prefixes=("vendor/",),
        aggregate_rust=aggregate,
    )
    assert payload["aggregate_rust"] == {
        "baseline": 10_000,
        "closeout_ceiling": 9_000,
        "ratchet_ceiling": 9_000,
        "working_target": 8_500,
    }


def test_baseline_payload_only_moves_the_aggregate_ratchet_downward() -> None:
    aggregate = aggregate_budget()

    payload = MODULE.baseline_payload(
        {"crates/core/src/lib.rs": 925},
        production_limit=5_000,
        test_limit=3_000,
        excluded_prefixes=("vendor/",),
        aggregate_rust=aggregate,
    )
    assert payload["aggregate_rust"]["ratchet_ceiling"] == 925

    closed_out = MODULE.baseline_payload(
        {"crates/core/src/lib.rs": 875},
        production_limit=5_000,
        test_limit=3_000,
        excluded_prefixes=("vendor/",),
        aggregate_rust=aggregate,
    )
    assert closed_out["aggregate_rust"]["ratchet_ceiling"] == 900

    with pytest.raises(ValueError, match="refusing to raise aggregate Rust ratchet"):
        MODULE.baseline_payload(
            {"crates/core/src/lib.rs": 951},
            production_limit=5_000,
            test_limit=3_000,
            excluded_prefixes=("vendor/",),
            aggregate_rust=aggregate,
        )


@pytest.mark.parametrize(
    ("aggregate", "message"),
    [
        (
            {
                "baseline": 10_000,
                "closeout_ceiling": 9_001,
                "ratchet_ceiling": 9_500,
                "working_target": 8_500,
            },
            "at least a 10% reduction",
        ),
        (
            {
                "baseline": 10_000,
                "closeout_ceiling": 9_000,
                "ratchet_ceiling": 8_999,
                "working_target": 8_500,
            },
            "ratchet_ceiling must not be below",
        ),
    ],
)
def test_load_budget_rejects_invalid_aggregate_contract(
    tmp_path: Path, aggregate: dict[str, int], message: str
) -> None:
    path = tmp_path / "budget.json"
    path.write_text(
        json.dumps(
            {
                "schema_version": 2,
                "limits": {"production": 5_000, "test": 3_000},
                "excluded_prefixes": [],
                "exceptions": {},
                "aggregate_rust": aggregate,
            }
        ),
        encoding="utf-8",
    )
    with pytest.raises(ValueError, match=message):
        MODULE.load_budget(path)


def test_schema_v2_rejects_the_retired_ceiling_alias(tmp_path: Path) -> None:
    path = tmp_path / "budget.json"
    write_budget(
        path,
        {
            "baseline": 1_000,
            "ceiling": 900,
            "ratchet_ceiling": 950,
            "working_target": 850,
        },
    )

    with pytest.raises(ValueError, match="fields must be exactly"):
        MODULE.load_budget(path)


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


def test_tracked_paths_uses_the_complete_nonignored_candidate_tree(
    tmp_path: Path,
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    (tmp_path / "present.rs").write_text("//! Present.\n", encoding="utf-8")
    observed: dict[str, object] = {}

    def check_output(arguments: list[str], *, cwd: Path) -> bytes:
        observed["arguments"] = arguments
        observed["cwd"] = cwd
        return b"missing.rs\0present.rs\0"

    monkeypatch.setattr(MODULE.subprocess, "check_output", check_output)

    assert MODULE.tracked_paths(tmp_path) == ["present.rs"]
    assert observed == {
        "arguments": [
            "git",
            "ls-files",
            "-z",
            "--cached",
            "--others",
            "--exclude-standard",
        ],
        "cwd": tmp_path,
    }


def test_candidate_tree_counts_tracked_and_nonignored_untracked_rust(
    tmp_path: Path,
) -> None:
    initialize_git_repository(tmp_path)
    (tmp_path / ".gitignore").write_text("ignored.rs\ntarget/\n", encoding="utf-8")
    (tmp_path / "tracked.rs").write_text("one\ntwo\n", encoding="utf-8")
    (tmp_path / "untracked.rs").write_text("one\ntwo\nthree\n", encoding="utf-8")
    (tmp_path / "ignored.rs").write_text("ignored\n" * 100, encoding="utf-8")
    target = tmp_path / "target"
    target.mkdir()
    (target / "hidden.rs").write_text("hidden\n" * 100, encoding="utf-8")
    subprocess.run(
        ["git", "add", ".gitignore", "tracked.rs"],
        cwd=tmp_path,
        check=True,
    )

    paths = MODULE.tracked_paths(tmp_path)
    assert "tracked.rs" in paths
    assert "untracked.rs" in paths
    assert "ignored.rs" not in paths
    assert "target/hidden.rs" not in paths
    counts = MODULE.collect_counts(tmp_path, paths, ("target/", "vendor/"))
    assert MODULE.rust_line_count(counts) == 5


def test_require_objective_controls_exit_and_top_level_report(tmp_path: Path) -> None:
    initialize_git_repository(tmp_path)
    source = tmp_path / "candidate.rs"
    source.write_text("line\n" * 91, encoding="utf-8")
    subprocess.run(["git", "add", "candidate.rs"], cwd=tmp_path, check=True)
    budget_path = tmp_path / "budget.json"
    write_budget(
        budget_path,
        {
            "baseline": 100,
            "closeout_ceiling": 90,
            "ratchet_ceiling": 95,
            "working_target": 85,
        },
    )

    transitional_report = tmp_path / "transitional.json"
    assert MODULE.main(
        [
            "--root",
            str(tmp_path),
            "--baseline",
            str(budget_path),
            "--json-out",
            str(transitional_report),
        ]
    ) == 0
    transitional = json.loads(transitional_report.read_text(encoding="utf-8"))
    assert transitional["schema_version"] == 2
    assert transitional["rust_lines"] == 91
    assert transitional["objective_met"] is False
    assert transitional["findings"] == []

    closeout_report = tmp_path / "closeout.json"
    assert MODULE.main(
        [
            "--root",
            str(tmp_path),
            "--baseline",
            str(budget_path),
            "--require-objective",
            "--json-out",
            str(closeout_report),
        ]
    ) == 1
    closeout = json.loads(closeout_report.read_text(encoding="utf-8"))
    assert closeout["objective_met"] is False
    assert closeout["findings"] == [
        {
            "message": "91 lines exceeds the closeout ceiling 90",
            "path": "<aggregate Rust objective>",
        }
    ]

    source.write_text("line\n" * 90, encoding="utf-8")
    exact_report = tmp_path / "exact.json"
    assert MODULE.main(
        [
            "--root",
            str(tmp_path),
            "--baseline",
            str(budget_path),
            "--require-objective",
            "--json-out",
            str(exact_report),
        ]
    ) == 0
    exact = json.loads(exact_report.read_text(encoding="utf-8"))
    assert exact["rust_lines"] == 90
    assert exact["objective_met"] is True
    assert exact["findings"] == []


def test_write_baseline_refuses_growth_and_incompatible_objective_mode(
    tmp_path: Path,
) -> None:
    initialize_git_repository(tmp_path)
    source = tmp_path / "candidate.rs"
    source.write_text("line\n" * 93, encoding="utf-8")
    subprocess.run(["git", "add", "candidate.rs"], cwd=tmp_path, check=True)
    budget_path = tmp_path / "budget.json"
    write_budget(
        budget_path,
        {
            "baseline": 100,
            "closeout_ceiling": 90,
            "ratchet_ceiling": 95,
            "working_target": 85,
        },
    )

    common = ["--root", str(tmp_path), "--baseline", str(budget_path)]
    assert MODULE.main([*common, "--write-baseline"]) == 0
    refreshed = json.loads(budget_path.read_text(encoding="utf-8"))
    assert refreshed["aggregate_rust"] == {
        "baseline": 100,
        "closeout_ceiling": 90,
        "ratchet_ceiling": 93,
        "working_target": 85,
    }

    source.write_text("line\n" * 94, encoding="utf-8")
    assert MODULE.main([*common, "--write-baseline"]) == 2
    assert MODULE.main(
        [*common, "--write-baseline", "--require-objective"]
    ) == 2
