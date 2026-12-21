"""Exercise lane provisioning through its shell wrapper without invoking Cargo."""

from __future__ import annotations

import json
import os
from pathlib import Path
import subprocess
import sys

import pytest

try:
    import tomllib
except ModuleNotFoundError:
    import tomli as tomllib


ROOT = Path(__file__).resolve().parents[2]
BOOTSTRAP = ROOT / "scripts/nexus_lane_bootstrap.sh"
CAPABILITY = ROOT / "fixtures/space_directory/capability/retail_dapp_access.manifest.json"
GOVERNANCE = ROOT / "fixtures/nexus/lanes/manifests/governance.manifest.json"
BINDINGS = json.loads(GOVERNANCE.read_text(encoding="utf-8"))["validators"]
PROFILE = ROOT / "crates/iroha_config/profiles/sora-nexus-v1.toml"
PROFILE_HASH = next(
    row["manifest_hash"]
    for row in tomllib.loads(PROFILE.read_text(encoding="utf-8"))["derive"]["dataspace_catalog"]
    if row["id"] == 12
)
DPN_HASH = "b1872b9105f32c896d9b9ca49fa97c9029b090c3905b7a2945260fbc5efc4c87"


def bootstrap(
    tmp_path: Path, *extra: str | Path, encoder: str = "exit 1",
    dataspace_hash: str | None = PROFILE_HASH,
):
    cargo = tmp_path / "cargo"
    cargo.write_text(
        '#!/bin/sh\nset -eu\n'
        'test "$1 $2 $3 $4" = "xtask space-directory encode --json"\n'
        'test "$5" = "$EXPECTED_CAPABILITY"\ntest "$6" = "--out"\n'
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
            "--validator", BINDINGS[0]["validator"], BINDINGS[0]["peer_id"], *extra,
        ],
        cwd=tmp_path,
        env={**os.environ, "PYTHON": sys.executable, "EXPECTED_CAPABILITY": str(CAPABILITY)},
        capture_output=True,
        text=True,
        timeout=10,
    )


def test_lane_only_uses_native_validator_bindings(tmp_path: Path):
    validators = tmp_path / "validators"
    validators.write_text(
        "# account peer\n\n{validator} {peer_id}\n".format(**BINDINGS[1]), encoding="utf-8"
    )
    result = bootstrap(tmp_path, "--validators-file", validators)
    assert result.returncode == 0, result.stderr
    lane = json.loads((tmp_path / "out/payments.manifest.json").read_text(encoding="utf-8"))
    assert lane["validators"] == BINDINGS
    summary = json.loads((tmp_path / "out/payments.summary.json").read_text(encoding="utf-8"))
    assert summary["space_directory_encode"] == {"command": None, "executed": False}
    assert summary["space_directory_manifest_to"] is None
    assert not (tmp_path / "invoked").exists()


def test_derives_unsigned_id_from_full_hash_independently_of_lane_id(tmp_path: Path):
    result = bootstrap(
        tmp_path, "--dataspace-alias", "dpn", "--dataspace-id", "9884542487407331249",
        dataspace_hash="0x" + DPN_HASH.upper(),
    )
    assert result.returncode == 0, result.stderr
    summary = json.loads((tmp_path / "out/payments.summary.json").read_text())
    assert summary["dataspace_id"] == 9884542487407331249
    assert summary["dataspace_manifest_hash"] == DPN_HASH
    nexus = tomllib.loads((tmp_path / "out/payments.catalog.toml").read_text())["nexus"]
    assert nexus["dataspace_catalog"] == [{"alias": "dpn", "manifest_hash": DPN_HASH}]
    assert nexus["lane_catalog"][0]["index"] == 3
    assert nexus["lane_catalog"][0]["dataspace"] == "dpn"


@pytest.mark.parametrize("digest", [None, "00" * 8 + "cd" * 24])
def test_universal_accepts_only_reserved_id(tmp_path: Path, digest):
    result = bootstrap(
        tmp_path, "--dataspace-alias", "universal", "--dataspace-id", "0", dataspace_hash=digest,
    )
    assert result.returncode == 0, result.stderr
    summary = json.loads((tmp_path / "out/payments.summary.json").read_text())
    assert summary["dataspace_id"] == 0
    assert summary["dataspace_manifest_hash"] == digest
    nexus = tomllib.loads((tmp_path / "out/payments.catalog.toml").read_text())["nexus"]
    row = {"alias": "universal", "id": 0}
    if digest is not None:
        row["manifest_hash"] = digest
    assert nexus["dataspace_catalog"] == [row]


@pytest.mark.parametrize(("digest", "args"), [
    (None, ()),
    (None, ("--dataspace-id", "12")),
    (None, ("--dataspace-alias", "universal", "--dataspace-id", "1")),
    (DPN_HASH, ("--dataspace-alias", "universal")),
    (DPN_HASH, ("--dataspace-id", "12")),
    (DPN_HASH, ("--encode-space-directory", CAPABILITY)),
    ("00" * 8 + "ab" * 24, ()),
    ("aa" * 31 + "  ", ()),
    ("ab" * 20 + "  " + "fe" * 11, ()),
    ("gg" * 32, ()),
])
def test_data_space_conflicts_fail_before_encoding_or_writes(tmp_path: Path, digest, args):
    result = bootstrap(tmp_path, *args, dataspace_hash=digest)
    assert result.returncode != 0
    assert not (tmp_path / "out").exists()
    assert not (tmp_path / "invoked").exists()


def test_catalog_quotes_strings_and_preserves_matcher_fields(tmp_path: Path):
    text = 'A "quoted" \\path\n[unexpected]\nflag = true\t\x7f 💴'
    key = 'ops."primary"'
    account = BINDINGS[0]["validator"]
    result = bootstrap(
        tmp_path, "--description", text, "--dataspace-description", text,
        "--metadata", f"{key}={text}", "--route-instruction", text, "--route-account", account,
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
        for key, value in (("instruction", text), ("account", account))
    ]


def test_dry_run_previews_separate_capability_without_writes(tmp_path: Path):
    result = bootstrap(tmp_path, "--encode-space-directory", CAPABILITY, "--dry-run")
    assert result.returncode == 0, result.stderr
    summary, _ = json.JSONDecoder().raw_decode(result.stdout)
    action = summary["space_directory_encode"]
    assert action["command"][4:6] == ["--json", str(CAPABILITY)]
    assert action["executed"] is False
    assert not (tmp_path / "out").exists()
    assert not (tmp_path / "invoked").exists()


def test_encodes_capability_then_reports_success(tmp_path: Path):
    result = bootstrap(
        tmp_path, "--encode-space-directory", CAPABILITY,
        "--space-directory-out", "payments.capability.to", encoder='echo payload > "$7"',
    )
    assert result.returncode == 0, result.stderr
    encoded = tmp_path / "out/payments.capability.to"
    assert encoded.read_bytes() == b"payload\n"
    summary = json.loads((tmp_path / "out/payments.summary.json").read_text(encoding="utf-8"))
    assert summary["space_directory_encode"]["command"][-1] == str(encoded.resolve())
    assert summary["space_directory_encode"]["executed"] is True


@pytest.mark.parametrize("encoder", ['echo partial > "$7"\nexit 1', 'touch "$7"', "exit 0"])
def test_encoder_failure_does_not_publish_or_replace(tmp_path: Path, encoder: str):
    existing = tmp_path / "out/payments.manifest.to"
    existing.parent.mkdir()
    existing.write_bytes(b"retained")
    args = ("--encode-space-directory", CAPABILITY)
    assert bootstrap(tmp_path, *args, encoder=encoder).returncode != 0
    assert not (tmp_path / "invoked").exists()
    assert bootstrap(tmp_path, *args, "--force", encoder=encoder).returncode != 0
    assert (tmp_path / "invoked").exists()
    assert list(existing.parent.iterdir()) == [existing]
    assert existing.read_bytes() == b"retained"


@pytest.mark.parametrize("args", [
    ("--encode-space-directory",),
    ("--encode-space-directory", GOVERNANCE),
    ("--encode-space-directory", CAPABILITY, "--dataspace-id", "11"),
    ("--encode-space-directory", CAPABILITY, "--space-directory-out", "payments.manifest.json"),
    ("--space-directory-out", "missing.to"),
    ("--validator", BINDINGS[0]["validator"], BINDINGS[1]["peer_id"]),
    ("--validator", BINDINGS[1]["validator"], BINDINGS[0]["peer_id"]),
    ("--validator", BINDINGS[1]["validator"]),
    ("--quorum", "0"),
    ("--route-instruction", " "),
    ("--route-account", ""),
    ("--dataspace-alias", " "),
])
def test_rejects_invalid_inputs_before_writing(tmp_path: Path, args):
    assert bootstrap(tmp_path, *args).returncode != 0
    assert not (tmp_path / "out").exists()


def test_force_cannot_overwrite_capability_input(tmp_path: Path):
    source = tmp_path / "source.json"
    source.write_bytes(CAPABILITY.read_bytes())
    result = bootstrap(tmp_path, "--encode-space-directory", source, "--manifest-out", source, "--force")
    assert result.returncode != 0
    assert not (tmp_path / "out").exists()
    assert source.read_bytes() == CAPABILITY.read_bytes()
