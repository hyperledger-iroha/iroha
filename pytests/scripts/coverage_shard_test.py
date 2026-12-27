"""Verify the coverage build partition independently of hosted runner capacity."""

import json
from pathlib import Path
import sys
from unittest.mock import patch

import pytest

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "ci"))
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
