"""Verify the coverage build partition independently of hosted runner capacity."""

from io import StringIO
import json
from pathlib import Path
import sys
from unittest.mock import patch

import pytest

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "ci"))
from coverage_report import write_lcov
import coverage_shard as shard


def graph():
    units = [
        {"mode": "test", "pkg_id": package, "target": {"kind": ["test"], "name": name}}
        for package, name in [("b", "common"), ("b", "beta"), ("a", "common"), ("a", "alpha")]
    ]
    units.append({"mode": "doctest", "target": {"kind": ["lib"]}})
    units.append({"mode": "test", "target": {"kind": ["lib"], "name": "unit"}})
    units.append({"mode": "test", "target": {"kind": ["test"], "name": "disabled"}})
    return {"version": 1, "roots": list(range(len(units) - 1)), "units": units}


def test_selectors_cover_all_enabled_roots_once():
    g = graph()
    assert shard.selectors(g, 0, 3) == ["--lib", "--bins"]
    assert shard.selectors(g, 1, 3) == ["--test", "alpha", "--test", "beta"]
    g["roots"].reverse()
    assert shard.selectors(g, 2, 3) == ["--test", "common"]


def test_only_opted_in_examples_become_test_harnesses():
    g = graph()
    for mode, name in [("build", "ordinary"), ("test", "opted_in")]:
        g["roots"].append(len(g["units"]))
        g["units"].append({"mode": mode, "target": {"kind": ["example"], "name": name}})
    assert shard.selectors(g, 0, 3) == ["--lib", "--bins", "--example", "opted_in"]


@pytest.mark.parametrize("index,count", [(-1, 2), (2, 2), (0, 1), (3, 5)])
def test_invalid_or_empty_shards_fail(index, count):
    with pytest.raises(ValueError):
        shard.selectors(graph(), index, count)


def test_unknown_graph_or_test_kind_fails():
    g = graph()
    with pytest.raises(ValueError, match="graph"):
        shard.selectors({**g, "version": 2}, 1, 2)
    g["units"][0]["target"]["kind"] = ["unknown"]
    with pytest.raises(ValueError, match="unexpected"):
        shard.selectors(g, 1, 2)


def test_main_filters_the_build_and_propagates_failure(monkeypatch):
    monkeypatch.setattr(sys, "argv", ["coverage_shard.py", "2", "3"])
    with patch.object(shard.subprocess, "check_output", return_value=json.dumps(graph())) as plan:
        with patch.object(shard.subprocess, "run", side_effect=RuntimeError("link")) as run:
            with pytest.raises(RuntimeError, match="link"):
                shard.main()
    plan.assert_called_once_with(
        ["cargo", "test", "--locked", "--no-run", "-Zunstable-options", "--unit-graph"]
    )
    run.assert_called_once_with(
        ["mold", "--run", "cargo", "llvm-cov", "nextest", "--locked", "--branch", "--no-report",
         "--test", "common"],
        check=True,
    )


def test_branch_coverage_uses_matching_llvm_tools_and_exports_every_shard():
    """The March nightly crashed during LCOV export of branch-only function records."""
    workflow = (Path(__file__).resolve().parents[2] / ".github/workflows/pr.yml").read_text()
    coverage = workflow.split("\n  coverage:\n", 1)[1].split("\n  test:\n", 1)[0]
    # This nightly includes LLVM's empty-region guard (llvm/llvm-project#189270).
    assert "RUSTUP_TOOLCHAIN: nightly-2026-10-23" in coverage
    install = 'rustup toolchain install "$RUSTUP_TOOLCHAIN" --profile minimal'
    assert f"{install} --component llvm-tools-preview" in coverage
    assert "cargo llvm-cov --doc --locked --branch --no-report" in coverage
    assert "set -o pipefail" in coverage
    assert "python3-ijson" in coverage
    assert 'LLVM_COV_FLAGS=-skip-functions cargo llvm-cov report "${args[@]}" --lcov' in coverage
    assert 'cargo llvm-cov report "${args[@]}" --json |' in coverage
    assert '/usr/bin/python3 ci/coverage_report.py "$trace" > "coverage-$SHARD.info"' in coverage
    assert 'test -s "coverage-$SHARD.info"' in coverage


@pytest.mark.parametrize("branches", [[], [[5]]])
def test_lcov_preserves_native_records_for_functions_without_regions(branches):
    source = "SF:src/lib.rs\n"
    counts = (
        "FNF:2\nFNH:1\nDA:4,2\nDA:9,0\n"
        "BRDA:5,0,0,1\nBRDA:5,0,1,1\nBRF:2\nBRH:2\nLF:2\nLH:1\nend_of_record\n"
    )
    functions = iter(
        [
            {"filenames": ["ignored.rs"], "regions": [[1]], "name": "ignored", "count": 4},
            {"filenames": ["src/lib.rs"], "regions": [[4]], "name": "lookup", "count": 2},
            {"filenames": ["src/lib.rs"], "regions": [], "branches": branches, "count": 0},
            {"filenames": ["src/lib.rs"], "regions": [[9]], "name": "unused", "count": 0},
        ]
    )
    out = StringIO()
    write_lcov(StringIO(source + counts), functions, out)
    assert out.getvalue() == (
        source + "FN:4,lookup\nFN:9,unused\nFNDA:2,lookup\nFNDA:0,unused\n" + counts
    )


@pytest.mark.parametrize("trace", ["", "SF:src/lib.rs\nFNF:1\n", "SF:src/lib.rs\nFN:4,f\n"])
def test_inconsistent_lcov_inputs_are_rejected(trace):
    with pytest.raises(ValueError):
        write_lcov(StringIO(trace), iter(()), StringIO())


def test_partial_function_export_fails_before_aggregation():
    functions = [
        {"filenames": ["lib.rs"], "regions": [[1]], "name": "only", "count": 1},
        {"filenames": ["lib.rs"], "regions": [], "branches": [], "name": "empty", "count": 0},
    ]
    with pytest.raises(ValueError, match="missing function data"):
        write_lcov(StringIO("SF:lib.rs\nFNF:2\n"), functions, StringIO())
