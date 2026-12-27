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


def committee():
    genesis = json.loads((ROOT / "defaults/kagami/iroha3-dev/genesis.template.json").read_text())
    rows = [
        {key: registration[key] for key in ("validator", "peer_id")}
        for tx in genesis["transactions"]
        for instruction in tx["instructions"]
        if (registration := instruction.get("RegisterPublicLaneValidator"))
    ]
    assert len(rows) == 4
    return rows


@pytest.fixture
def bindings():
    return committee()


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


CAPABILITY = ROOT / "fixtures/space_directory/capability/retail_dapp_access.manifest.json"
GOVERNANCE = ROOT / "fixtures/nexus/lanes/manifests/governance.manifest.json"
BINDINGS = committee()
PROFILE = ROOT / "crates/iroha_config/profiles/sora-nexus-v1.toml"
PROFILE_HASH = next(
    row["manifest_hash"]
    for row in tomllib.loads(PROFILE.read_text(encoding="utf-8"))["derive"]["dataspace_catalog"]
    if row["id"] == 12
)
NON_UNIVERSAL_HASH = "1111111111111185454545454545454545454545454545454545454545454545"


def bootstrap_payments(
    tmp_path: Path, *extra: str | Path, encoder: str = "exit 1",
    dataspace_hash: str | None = PROFILE_HASH,
):
    cargo = tmp_path / "cargo"
    cargo.write_text(
        '#!/bin/sh\nset -eu\n'
        'test "$1 $2 $3 $4" = "xtask space-directory encode --json"\n'
        'cmp "$5" "$EXPECTED_CAPABILITY"\ntest "$6" = "--out"\n'
        'touch invoked\n' + encoder + "\n",
        encoding="utf-8",
    )
    cargo.chmod(0o700)
    return subprocess.run(
        [
            "bash", BOOTSTRAP, "--cargo-bin", cargo, "--output-dir", "out",
            "--lane-alias", "payments", "--lane-id", "3",
            "--dataspace-alias", "payments",
            *(["--dataspace-hash", dataspace_hash] if dataspace_hash is not None else []),
            "--governance-module", "parliament", "--settlement-handle", "xor_global",
            *(arg for row in BINDINGS for arg in ("--validator", json.dumps(row))), *extra,
        ],
        cwd=tmp_path,
        env={**os.environ, "PYTHON": sys.executable, "EXPECTED_CAPABILITY": str(CAPABILITY)},
        capture_output=True,
        text=True,
        timeout=10,
    )


def test_lane_only_uses_native_validator_bindings(tmp_path: Path):
    result = bootstrap_payments(tmp_path)
    assert result.returncode == 0, result.stderr
    lane = json.loads((tmp_path / "out/payments.manifest.json").read_text(encoding="utf-8"))
    assert lane["validators"] == BINDINGS
    summary = json.loads((tmp_path / "out/payments.summary.json").read_text(encoding="utf-8"))
    assert "space_directory_encode" not in summary
    assert "space_directory_manifest_to" not in summary
    assert not (tmp_path / "invoked").exists()


def test_derives_unsigned_id_from_full_hash_independently_of_lane_id(tmp_path: Path):
    result = bootstrap_payments(
        tmp_path, "--dataspace-alias", "lab", "--dataspace-id", "9588463846646944017",
        dataspace_hash="0x" + NON_UNIVERSAL_HASH.upper(),
    )
    assert result.returncode == 0, result.stderr
    summary = json.loads((tmp_path / "out/payments.summary.json").read_text())
    assert summary["dataspace_id"] == 9588463846646944017
    assert summary["dataspace_manifest_hash"] == NON_UNIVERSAL_HASH
    nexus = tomllib.loads((tmp_path / "out/payments.catalog.toml").read_text())["nexus"]
    assert nexus["dataspace_catalog"] == [{"alias": "lab", "manifest_hash": NON_UNIVERSAL_HASH, "fault_tolerance": 1}]
    assert nexus["lane_catalog"][0]["index"] == 3
    assert nexus["lane_catalog"][0]["dataspace"] == "lab"


@pytest.mark.parametrize("digest", [None, "00" * 8 + "cd" * 24])
def test_universal_accepts_only_reserved_id(tmp_path: Path, digest):
    result = bootstrap_payments(
        tmp_path, "--dataspace-alias", "universal", "--dataspace-id", "0", dataspace_hash=digest,
    )
    assert result.returncode == 0, result.stderr
    summary = json.loads((tmp_path / "out/payments.summary.json").read_text())
    assert summary["dataspace_id"] == 0
    assert summary["dataspace_manifest_hash"] == digest
    nexus = tomllib.loads((tmp_path / "out/payments.catalog.toml").read_text())["nexus"]
    row = {"alias": "universal", "id": 0, "fault_tolerance": 1}
    if digest is not None:
        row["manifest_hash"] = digest
    assert nexus["dataspace_catalog"] == [row]


@pytest.mark.parametrize(("digest", "args"), [
    (None, ()),
    (None, ("--dataspace-id", "12")),
    (None, ("--dataspace-alias", "universal", "--dataspace-id", "1")),
    (NON_UNIVERSAL_HASH, ("--dataspace-alias", "universal")),
    (NON_UNIVERSAL_HASH, ("--dataspace-id", "12")),
    (NON_UNIVERSAL_HASH, ("--encode-space-directory", CAPABILITY)),
    ("00" * 8 + "ab" * 24, ()),
    ("aa" * 31 + "  ", ()),
    ("ab" * 20 + "  " + "fe" * 11, ()),
    ("gg" * 32, ()),
])
def test_data_space_conflicts_fail_before_encoding_or_writes(tmp_path: Path, digest, args):
    result = bootstrap_payments(tmp_path, *args, dataspace_hash=digest)
    assert result.returncode != 0
    assert not (tmp_path / "out").exists()
    assert not (tmp_path / "invoked").exists()


def test_catalog_quotes_strings_and_preserves_matcher_fields(tmp_path: Path):
    text = 'A "quoted" \\path\n[unexpected]\nflag = true\t\x7f 💴'
    key = 'ops."primary"'
    account = BINDINGS[0]["validator"]
    instruction = 'Transfer "quoted"'
    result = bootstrap_payments(
        tmp_path, "--description", text, "--dataspace-description", text,
        "--metadata", f"{key}={text}", "--route-instruction", instruction, "--route-account", account,
    )
    assert result.returncode == 0, result.stderr
    parsed = tomllib.loads((tmp_path / "out/payments.catalog.toml").read_text(encoding="utf-8"))
    assert set(parsed) == {"nexus"}
    nexus = parsed["nexus"]
    assert nexus["lane_catalog"][0]["description"] == text
    assert nexus["lane_catalog"][0]["metadata"] == {key: text}
    assert nexus["dataspace_catalog"][0]["description"] == text
    assert nexus["routing_policy"]["rules"] == [
        {
            "lane": 3, "dataspace": "payments",
            "matcher": {key: value, "description": f"Route {key} {value} to lane payments"},
        }
        for key, value in (("instruction", instruction), ("account", account))
    ]


def test_dry_run_previews_separate_capability_without_writes(tmp_path: Path):
    result = bootstrap_payments(tmp_path, "--encode-space-directory", CAPABILITY, "--dry-run")
    assert result.returncode == 0, result.stderr
    summary, _ = json.JSONDecoder().raw_decode(result.stdout)
    action = summary["space_directory_encode"]
    assert action["command"][4:6] == ["--json", str(CAPABILITY)]
    assert action["executed"] is False
    assert not (tmp_path / "out").exists()
    assert not (tmp_path / "invoked").exists()


def test_encodes_capability_then_reports_success(tmp_path: Path):
    result = bootstrap_payments(
        tmp_path, "--encode-space-directory", CAPABILITY,
        "--space-directory-out", "payments.capability.to", encoder='echo payload > "$7"',
    )
    assert result.returncode == 0, result.stderr
    encoded = tmp_path / "out/payments.capability.to"
    assert encoded.read_bytes() == b"payload\n"
    summary = json.loads((tmp_path / "out/payments.summary.json").read_text(encoding="utf-8"))
    assert summary["space_directory_encode"]["command"][-1] == str(encoded.resolve())
    assert summary["space_directory_encode"]["executed"] is True


def test_encoder_uses_the_validated_bytes_if_input_changes(tmp_path: Path):
    source = tmp_path / "source.json"
    source.write_bytes(CAPABILITY.read_bytes())
    result = bootstrap_payments(
        tmp_path, "--encode-space-directory", source,
        encoder='echo \'{"dataspace":11}\' > source.json\ncat "$5" > "$7"',
    )
    assert result.returncode == 0, result.stderr
    assert json.loads(source.read_bytes()) == {"dataspace": 11}
    assert (tmp_path / "out/payments.manifest.to").read_bytes() == CAPABILITY.read_bytes()


@pytest.mark.parametrize("encoder", ['echo partial > "$7"\nexit 1', 'touch "$7"', "exit 0"])
def test_encoder_failure_does_not_publish_or_replace(tmp_path: Path, encoder: str):
    existing = tmp_path / "out/payments.manifest.to"
    existing.parent.mkdir()
    existing.write_bytes(b"retained")
    args = ("--encode-space-directory", CAPABILITY)
    assert bootstrap_payments(tmp_path, *args, encoder=encoder).returncode != 0
    assert not (tmp_path / "invoked").exists()
    assert bootstrap_payments(tmp_path, *args, "--force", encoder=encoder).returncode != 0
    assert (tmp_path / "invoked").exists()
    assert list(existing.parent.iterdir()) == [existing]
    assert existing.read_bytes() == b"retained"


@pytest.mark.parametrize("args", [
    ("--encode-space-directory",),
    ("--encode-space-directory", GOVERNANCE),
    ("--encode-space-directory", CAPABILITY, "--dataspace-id", "11"),
    ("--encode-space-directory", CAPABILITY, "--space-directory-out", "payments.manifest.json"),
    ("--space-directory-out", "missing.to"),
    ("--validator", json.dumps(dict(BINDINGS[0], peer_id=BINDINGS[1]["peer_id"]))),
    ("--validator", json.dumps(dict(BINDINGS[1], peer_id=BINDINGS[0]["peer_id"]))),
    ("--validator", BINDINGS[1]["validator"]),
    ("--quorum", "0"),
    ("--route-instruction", " "),
    ("--route-instruction", "a\n[unexpected]"),
    ("--encode-space-directory", CAPABILITY, "--space-directory-out", "../escape"),
    ("--route-account", ""),
    ("--dataspace-alias", " "),
])
def test_rejects_invalid_inputs_before_writing(tmp_path: Path, args):
    assert bootstrap_payments(tmp_path, *args).returncode != 0
    assert not (tmp_path / "out").exists()


def test_force_cannot_overwrite_capability_input(tmp_path: Path):
    source = tmp_path / "out/source.json"
    source.parent.mkdir()
    source.write_bytes(CAPABILITY.read_bytes())
    result = bootstrap_payments(tmp_path, "--encode-space-directory", source, "--space-directory-out", source.name, "--force")
    assert result.returncode != 0
    assert list(source.parent.iterdir()) == [source]
    assert "capability input file" in result.stderr
    assert source.read_bytes() == CAPABILITY.read_bytes()
