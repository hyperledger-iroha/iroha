"""Check the resolved Cargo features shared by the daemon and Nexus test graph."""

from __future__ import annotations

import subprocess
from collections import defaultdict
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[2]


@pytest.fixture(scope="module")
def product_graphs():
    """Resolve the two roots independently, without unifying their features."""
    result = []
    for package, edges in (("irohad", "normal,build"), ("integration_tests", "normal,build,dev")):
        tree = subprocess.run(
            [
                "cargo", "tree", "--offline", "--locked", "-p", package,
                "--target", "aarch64-apple-darwin", "--edges", edges,
                "--prefix", "none", "--format", "{p}|{f}",
            ],
            cwd=ROOT, capture_output=True, text=True, check=True,
        ).stdout
        graph = defaultdict(set)
        for line in tree.splitlines():
            package_id, features = line.removesuffix(" (*)").rsplit("|", 1)
            name, version, *_ = package_id.split()
            graph[name].add((version, frozenset(filter(None, features.split(",")))))
        result.append(dict(graph))
    return result


@pytest.mark.parametrize(
    ("crate", "required"),
    [
        ("libc", {"extra_traits"}),
        ("keccak", {"parallel"}),
        ("sha2", {"alloc"}),
        ("irohad_lib", {"default", "daemon"}),
    ],
)
def test_daemon_and_nexus_share_dependency_features(product_graphs, crate, required):
    """Feature differences here invalidate otherwise reusable compiler units."""
    daemon, nexus = product_graphs
    assert daemon[crate] == nexus[crate]
    assert any(required <= features for _, features in daemon[crate])


@pytest.mark.parametrize(
    ("crate", "fixture"),
    [
        ("iroha_data_model", "test-fixtures"),
        ("iroha_core", "iroha-core-tests"),
        ("iroha_torii", "ws_integration_tests"),
    ],
)
def test_nexus_extensions_remain_test_only(product_graphs, crate, fixture):
    """Reuse must preserve daemon capabilities and isolate the test APIs."""
    daemon, nexus = product_graphs
    (daemon_version, normal), = daemon[crate]
    (test_version, extended), = nexus[crate]
    assert test_version == daemon_version
    if crate == "iroha_core":
        assert {"node", "simd"} <= normal
    assert fixture not in normal
    assert extended == normal | {fixture}
