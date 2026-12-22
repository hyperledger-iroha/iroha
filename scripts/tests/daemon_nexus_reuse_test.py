"""Check the resolved Cargo features shared by the daemon and Nexus test graph."""

from __future__ import annotations

import subprocess
from collections import defaultdict
from pathlib import Path

import pytest

try:
    import tomllib
except ModuleNotFoundError:  # Python 3.9/3.10
    import tomli as tomllib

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


def test_bundle_sha2_shares_digest_io_with_daemon(product_graphs):
    """The bundle uses SHA-2 0.10 alongside a distinct 0.11 dependency."""
    for graph in product_graphs:
        (sha2,) = [flags for version, flags in graph["sha2"] if version.startswith("v0.10.")]
        (digest,) = [flags for version, flags in graph["digest"] if version.startswith("v0.10.")]
        assert "std" not in sha2
        assert "std" in digest


def test_nexus_uses_the_daemon_model_without_adversarial_constructors(product_graphs):
    """Core supplies the signed test chain without rebuilding the model graph."""
    daemon, nexus = product_graphs
    assert daemon["iroha_data_model"] == nexus["iroha_data_model"]
    (_, flags), = nexus["iroha_data_model"]
    assert {"application-model", "http", "transparent_api"} <= flags
    assert "test-fixtures" not in flags


@pytest.mark.parametrize("owner", ["iroha_sccp", "iroha_torii", "iroha_core"])
def test_local_model_probes_have_explicit_dev_edges(owner):
    """Native fixtures and DA counters must also work in isolated owner suites."""
    manifest = ROOT / "crates" / owner / "Cargo.toml"
    with manifest.open("rb") as source:
        model = tomllib.load(source)["dev-dependencies"]["iroha_data_model"]
    assert "test-fixtures" in model["features"]


@pytest.mark.parametrize(
    ("crate", "fixture"),
    [
        ("iroha_sccp", "test-fixtures"),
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
