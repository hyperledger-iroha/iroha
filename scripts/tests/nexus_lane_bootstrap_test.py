"""Check the offline entry point against the public development committee."""

import json
import os
from pathlib import Path
import subprocess
import sys
import tomllib

import pytest

ROOT = Path(__file__).resolve().parents[2]
BOOTSTRAP = ROOT / "scripts/nexus_lane_bootstrap.sh"
HASH = "2a" + "00" * 31


@pytest.fixture
def bindings():
    genesis = json.loads((ROOT / "defaults/kagami/iroha3-dev/genesis.template.json").read_text())
    rows = [
        {key: registration[key] for key in ("validator", "peer_id")}
        for tx in genesis["transactions"]
        for instruction in tx["instructions"]
        if (registration := instruction.get("RegisterPublicLaneValidator"))
    ]
    assert len(rows) == 4
    return rows


def bootstrap(directory, *args):
    return subprocess.run(
        ["bash", str(BOOTSTRAP), "--lane-alias", "Pay-X", "--lane-id", "3",
         "--dataspace-alias", "payments", "--dataspace-hash", HASH,
         "--governance-module", "parliament", "--settlement-handle", "xor_global",
         "--output-dir", str(directory), *args],
        cwd=directory.parent, env=dict(os.environ, PYTHON=sys.executable),
        text=True, capture_output=True, timeout=30, check=False,
    )


def test_one_offline_plan_for_registry_and_node(tmp_path, bindings):
    directory = tmp_path / "offline"
    roster = tmp_path / "members.jsonl"
    roster.write_text("# Approved committee\n\n" + "\n".join(map(json.dumps, bindings[1:])))
    description = 'A "quoted" description\n[another_table]'
    args = ["--validator", json.dumps(bindings[0]), "--validators-file", str(roster),
            "--dataspace-id", "42", "--description", description, "--metadata", "ops.team=one",
            "--route-instruction", "transfer", "--telemetry-contact", "team@example.org",
            "--allow-runtime-upgrades", "--runtime-upgrade-metadata-key", "release"]
    preview = bootstrap(directory, *args, "--dry-run")
    assert preview.returncode == 0, preview.stderr
    assert not directory.exists()
    saved = bootstrap(directory, *args)
    assert saved.returncode == 0, saved.stderr
    assert len(list(directory.iterdir())) == 3
    manifest = json.loads((directory / "Pay-X.manifest.json").read_text())
    assert manifest["validators"] == bindings
    assert manifest["lane"] == "Pay-X"
    assert manifest["quorum"] == 3
    assert manifest["hooks"]["runtime_upgrade"]["metadata_key"] == "release"
    summary = json.loads(next(directory.glob("*.summary.json")).read_text())
    assert summary == json.loads(preview.stdout.split("\n# Catalog snippet")[0])
    assert "space_directory_encode" not in summary
    assert "space_directory_manifest_to" not in summary
    assert summary["merge_segment"] == "lane_003_pay_x_merge"
    snippet = tomllib.loads(next(directory.glob("*.catalog.toml")).read_text())
    assert set(snippet) == {"nexus"}
    nexus = snippet["nexus"]
    lane, = nexus["lane_catalog"]
    assert lane["description"] == description
    assert lane["metadata"] == {"ops.team": "one", "contact": "team@example.org"}
    assert lane["dataspace"] == "payments"
    assert nexus["dataspace_catalog"][0]["fault_tolerance"] == 1
    assert nexus["routing_policy"]["rules"][0]["matcher"]["instruction"] == "transfer"
    assert bootstrap(directory, *args).returncode != 0
    assert bootstrap(directory, *args, "--force").returncode == 0


@pytest.mark.parametrize("extra", [
    ["--quorum", "0"], ["--quorum", "2"], ["--dataspace-id", "7"],
    ["--metadata", "name=one", "--metadata", "name=two"],
    ["--runtime-upgrade-metadata-key", "release"], ["--allow-runtime-upgrades"],
    ["--validator", "just-an-account"], ["--validator", '"just-an-account"'],
    ["--validator", '{"peer_id":"first","peer_id":"second"}'],
    ["--encode-space-directory"],
])
def test_bad_plans_leave_no_partial_output(tmp_path, bindings, extra):
    directory = tmp_path / "output"
    args = [arg for row in bindings for arg in ("--validator", json.dumps(row))]
    result = bootstrap(directory, *args, *extra)
    assert result.returncode != 0
    assert "Traceback" not in result.stderr
    assert not directory.exists()


@pytest.mark.parametrize("other_link", [False, True])
def test_force_does_not_destroy_validator_input(tmp_path, bindings, other_link):
    roster = tmp_path / "committee.jsonl"
    data = "\n".join(map(json.dumps, bindings))
    roster.write_text(data)
    destination = roster
    if other_link:
        destination = tmp_path / "renamed.jsonl"
        destination.hardlink_to(roster)
    result = bootstrap(tmp_path, "--validators-file", str(roster), "--summary-out", destination.name, "--force")
    assert result.returncode != 0
    assert "validator input file" in result.stderr
    assert roster.read_text() == data
    assert set(tmp_path.iterdir()) == {roster, destination}
    assert destination.samefile(roster)
