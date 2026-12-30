"""Tests for the SoraFS direct-mode smoke wrapper."""

from __future__ import annotations

import json
import os
import subprocess
from pathlib import Path


REPO_ROOT = Path(__file__).resolve().parents[2]
SCRIPT = REPO_ROOT / "scripts" / "sorafs_direct_mode_smoke.sh"
MANIFEST_ID = "a" * 64
PROVIDER_SPEC = (
    "name=provider-a,"
    f"provider-id={'b' * 64},"
    "gateway-key=2152f8d19b791d24453242e15f2eab6cb7cffa7b6a5ed30097960e069881db12,"
    "base-url=https://provider-a.example,"
    "stream-token-file=/run/sorafs/provider-a.token"
)


def write_inputs(tmp_path: Path, policy: dict | None = None) -> tuple[Path, Path]:
    """Create minimal existing plan and policy files for wrapper preflight."""

    plan_path = tmp_path / "plan.json"
    policy_path = tmp_path / "policy.json"
    plan_path.write_text("{}", encoding="utf-8")
    policy_path.write_text(json.dumps(policy or {}), encoding="utf-8")
    return plan_path, policy_path


def run_wrapper(
    tmp_path: Path,
    plan_path: Path,
    policy_path: Path,
    *extra_args: str,
    allow_adoption_skip: bool = True,
    extra_env: dict[str, str | None] | None = None,
) -> subprocess.CompletedProcess[str]:
    """Run the direct-mode smoke wrapper with a CLI that must not be reached."""

    env = os.environ.copy()
    if allow_adoption_skip:
        env["SORAFS_DIRECT_MODE_ALLOW_ADOPTION_SKIP"] = "local-diagnostic"
    else:
        env.pop("SORAFS_DIRECT_MODE_ALLOW_ADOPTION_SKIP", None)
    for key, value in (extra_env or {}).items():
        if value is None:
            env.pop(key, None)
        else:
            env[key] = value

    return subprocess.run(
        [
            "bash",
            str(SCRIPT),
            "--workspace",
            str(tmp_path),
            "--plan",
            str(plan_path),
            "--manifest-id",
            MANIFEST_ID,
            "--policy",
            str(policy_path),
            "--provider",
            PROVIDER_SPEC,
            "--cli",
            "/bin/false",
            *extra_args,
        ],
        cwd=REPO_ROOT,
        env=env,
        text=True,
        capture_output=True,
        check=False,
    )


def test_direct_mode_smoke_rejects_symlinked_payload_output(
    tmp_path: Path,
) -> None:
    plan_path, policy_path = write_inputs(tmp_path)
    target = tmp_path / "payload-target.bin"
    output = tmp_path / "payload.bin"
    target.write_bytes(b"existing")
    output.symlink_to(target)

    result = run_wrapper(
        tmp_path,
        plan_path,
        policy_path,
        "--skip-adoption-check",
        "--output",
        str(output),
        "--summary",
        str(tmp_path / "summary.json"),
    )

    assert result.returncode == 1
    assert "payload output must not be a symlink" in result.stderr
    assert not (tmp_path / "summary.json").exists()


def test_direct_mode_smoke_rejects_symlinked_payload_parent(
    tmp_path: Path,
) -> None:
    plan_path, policy_path = write_inputs(tmp_path)
    real_dir = tmp_path / "real-output"
    linked_dir = tmp_path / "linked-output"
    real_dir.mkdir()
    linked_dir.symlink_to(real_dir, target_is_directory=True)

    result = run_wrapper(
        tmp_path,
        plan_path,
        policy_path,
        "--skip-adoption-check",
        "--output",
        str(linked_dir / "payload.bin"),
        "--summary",
        str(tmp_path / "summary.json"),
    )

    assert result.returncode == 1
    assert "payload output parent must not be a symlink" in result.stderr
    assert not (real_dir / "payload.bin").exists()


def test_direct_mode_smoke_rejects_symlinked_summary_output(
    tmp_path: Path,
) -> None:
    plan_path, policy_path = write_inputs(tmp_path)
    summary_target = tmp_path / "summary-target.json"
    summary = tmp_path / "summary.json"
    summary_target.write_text("{}", encoding="utf-8")
    summary.symlink_to(summary_target)

    result = run_wrapper(
        tmp_path,
        plan_path,
        policy_path,
        "--skip-adoption-check",
        "--output",
        str(tmp_path / "payload.bin"),
        "--summary",
        str(summary),
    )

    assert result.returncode == 1
    assert "summary JSON report must not be a symlink" in result.stderr
    assert not (tmp_path / "payload.bin").exists()


def test_direct_mode_smoke_rejects_ungated_adoption_skip(
    tmp_path: Path,
) -> None:
    plan_path, policy_path = write_inputs(tmp_path)

    result = run_wrapper(
        tmp_path,
        plan_path,
        policy_path,
        "--skip-adoption-check",
        "--output",
        str(tmp_path / "payload.bin"),
        "--summary",
        str(tmp_path / "summary.json"),
        allow_adoption_skip=False,
    )

    assert result.returncode == 1
    assert (
        "--skip-adoption-check requires "
        "SORAFS_DIRECT_MODE_ALLOW_ADOPTION_SKIP=local-diagnostic"
    ) in result.stderr
    assert not (tmp_path / "payload.bin").exists()
    assert not (tmp_path / "summary.json").exists()


def test_direct_mode_smoke_rejects_missing_gateway_key(
    tmp_path: Path,
) -> None:
    plan_path, policy_path = write_inputs(tmp_path)
    missing_key = (
        "name=provider-a,"
        f"provider-id={'b' * 64},"
        "base-url=https://provider-a.example,"
        "stream-token-file=/run/sorafs/provider-a.token"
    )

    result = run_wrapper(
        tmp_path,
        plan_path,
        policy_path,
        "--provider",
        missing_key,
        "--skip-adoption-check",
    )

    assert result.returncode == 1
    assert "requires gateway-key=<32-byte Ed25519 public key hex>" in result.stderr


def test_direct_mode_smoke_rejects_literal_stream_token_without_echoing_it(
    tmp_path: Path,
) -> None:
    plan_path, policy_path = write_inputs(tmp_path)
    literal = PROVIDER_SPEC.replace(
        "stream-token-file=/run/sorafs/provider-a.token",
        "stream-token=bGl0ZXJhbA==",
    )

    result = run_wrapper(
        tmp_path,
        plan_path,
        policy_path,
        "--provider",
        literal,
        "--skip-adoption-check",
    )

    assert result.returncode == 1
    assert "unknown --provider key 'stream-token'" in result.stderr
    assert "bGl0ZXJhbA==" not in result.stdout + result.stderr

    pasted = run_wrapper(
        tmp_path,
        plan_path,
        policy_path,
        "--provider",
        literal.replace("stream-token=bGl0ZXJhbA==", "bGl0ZXJhbA=="),
        "--skip-adoption-check",
    )

    assert pasted.returncode == 1
    assert "unknown --provider key '<not shown>'" in pasted.stderr
    assert "bGl0ZXJhbA" not in pasted.stdout + pasted.stderr


def test_direct_mode_smoke_rejects_relative_stream_token_file(
    tmp_path: Path,
) -> None:
    plan_path, policy_path = write_inputs(tmp_path)
    relative = PROVIDER_SPEC.replace(
        "stream-token-file=/run/sorafs/provider-a.token",
        "stream-token-file=provider-a.token",
    )

    result = run_wrapper(
        tmp_path,
        plan_path,
        policy_path,
        "--provider",
        relative,
        "--skip-adoption-check",
    )

    assert result.returncode == 1
    assert "requires stream-token-file=<absolute path" in result.stderr


def test_direct_mode_smoke_forwards_the_token_file_path_unchanged(
    tmp_path: Path,
) -> None:
    plan_path, policy_path = write_inputs(tmp_path)
    cli = tmp_path / "sorafs_cli"
    cli.write_text(
        '#!/bin/sh\nprintf "%s\\n" "$@" > "$(dirname "$0")/cli-args"\n',
        encoding="utf-8",
    )
    cli.chmod(0o700)

    result = run_wrapper(
        tmp_path,
        plan_path,
        policy_path,
        "--skip-adoption-check",
        "--output",
        str(tmp_path / "payload.bin"),
        "--summary",
        str(tmp_path / "summary.json"),
        "--cli",
        str(cli),
    )

    assert result.returncode == 0, result.stdout + result.stderr
    assert f" provider:  {PROVIDER_SPEC}" in result.stdout
    arguments = (tmp_path / "cli-args").read_text(encoding="utf-8").splitlines()
    assert f"--provider={PROVIDER_SPEC}" in arguments


def test_direct_mode_smoke_rejects_snake_case_provider_keys(
    tmp_path: Path,
) -> None:
    plan_path, policy_path = write_inputs(tmp_path)
    aliased = PROVIDER_SPEC.replace("provider-id=", "provider_id=")

    result = run_wrapper(
        tmp_path,
        plan_path,
        policy_path,
        "--provider",
        aliased,
        "--skip-adoption-check",
    )

    assert result.returncode == 1
    assert "unknown --provider key 'provider_id'" in result.stderr
    assert not (tmp_path / "payload.bin").exists()


def test_direct_mode_smoke_rejects_plaintext_gateway_url(
    tmp_path: Path,
) -> None:
    plan_path, policy_path = write_inputs(tmp_path)
    plaintext = PROVIDER_SPEC.replace(
        "base-url=https://provider-a.example",
        "base-url=http://127.0.0.1:8080",
    )

    result = run_wrapper(
        tmp_path,
        plan_path,
        policy_path,
        "--provider",
        plaintext,
        "--skip-adoption-check",
    )

    assert result.returncode == 1
    assert "base-url must use https://" in result.stderr


def test_direct_mode_smoke_rejects_gateway_subpath(
    tmp_path: Path,
) -> None:
    plan_path, policy_path = write_inputs(tmp_path)
    subpath = PROVIDER_SPEC.replace(
        "base-url=https://provider-a.example",
        "base-url=https://provider-a.example/direct/",
    )

    result = run_wrapper(
        tmp_path,
        plan_path,
        policy_path,
        "--provider",
        subpath,
        "--skip-adoption-check",
    )

    assert result.returncode == 1
    assert "base-url must use the root path" in result.stderr


def test_direct_mode_smoke_rejects_relaxing_adoption_flags_without_override_id(
    tmp_path: Path,
) -> None:
    plan_path, policy_path = write_inputs(tmp_path)

    result = run_wrapper(
        tmp_path,
        plan_path,
        policy_path,
        "--output",
        str(tmp_path / "payload.bin"),
        "--summary",
        str(tmp_path / "summary.json"),
        extra_env={
            "XTASK_SORAFS_ADOPTION_FLAGS": "--allow-single-source --require-direct-only",
            "SORAFS_ADOPTION_OVERRIDE_ID": None,
        },
    )

    assert result.returncode == 1
    assert (
        "relaxing XTASK_SORAFS_ADOPTION_FLAGS require "
        "SORAFS_ADOPTION_OVERRIDE_ID"
    ) in result.stderr
    assert not (tmp_path / "payload.bin").exists()
    assert not (tmp_path / "summary.json").exists()


def test_direct_mode_smoke_rejects_malformed_adoption_override_id(
    tmp_path: Path,
) -> None:
    plan_path, policy_path = write_inputs(tmp_path)

    result = run_wrapper(
        tmp_path,
        plan_path,
        policy_path,
        "--output",
        str(tmp_path / "payload.bin"),
        "--summary",
        str(tmp_path / "summary.json"),
        extra_env={
            "XTASK_SORAFS_ADOPTION_FLAGS": "--allow-zero-weight",
            "SORAFS_ADOPTION_OVERRIDE_ID": "bad id",
        },
    )

    assert result.returncode == 1
    assert (
        "SORAFS_ADOPTION_OVERRIDE_ID must be 3-128 characters"
        in result.stderr
    )
    assert not (tmp_path / "payload.bin").exists()
    assert not (tmp_path / "summary.json").exists()


def test_direct_mode_smoke_rejects_symlinked_adoption_report(
    tmp_path: Path,
) -> None:
    plan_path, policy_path = write_inputs(tmp_path)
    report_target = tmp_path / "adoption-target.json"
    report = tmp_path / "adoption.json"
    report_target.write_text("{}", encoding="utf-8")
    report.symlink_to(report_target)

    result = run_wrapper(
        tmp_path,
        plan_path,
        policy_path,
        "--output",
        str(tmp_path / "payload.bin"),
        "--summary",
        str(tmp_path / "summary.json"),
        "--adoption-report",
        str(report),
    )

    assert result.returncode == 1
    assert "adoption report must not be a symlink" in result.stderr
    assert not (tmp_path / "payload.bin").exists()


def test_direct_mode_smoke_rejects_policy_scoreboard_symlink(
    tmp_path: Path,
) -> None:
    scoreboard_target = tmp_path / "scoreboard-target.json"
    scoreboard = tmp_path / "scoreboard.json"
    scoreboard_target.write_text("{}", encoding="utf-8")
    scoreboard.symlink_to(scoreboard_target)
    plan_path, policy_path = write_inputs(
        tmp_path,
        {"scoreboard": {"persist_path": str(scoreboard)}},
    )

    result = run_wrapper(
        tmp_path,
        plan_path,
        policy_path,
        "--skip-adoption-check",
        "--output",
        str(tmp_path / "payload.bin"),
        "--summary",
        str(tmp_path / "summary.json"),
    )

    assert result.returncode == 1
    assert "scoreboard output must not be a symlink" in result.stderr
    assert not (tmp_path / "payload.bin").exists()
