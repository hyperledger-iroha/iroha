"""Tests for the pending authenticated Sumeragi formal preflight."""

from __future__ import annotations

import importlib.util
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys

import pytest


ROOT = Path(__file__).resolve().parents[2]
SCRIPT = ROOT / "scripts" / "run_authenticated_sumeragi_formal.py"
WORKFLOW = ROOT / ".github/workflows/pr.yml"
SPEC = importlib.util.spec_from_file_location(
    "run_authenticated_sumeragi_formal", SCRIPT
)
assert SPEC is not None
assert SPEC.loader is not None
MODULE = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(MODULE)
COMMIT = "1" * 40


def _formal_job(workflow: str) -> str:
    jobs = workflow.split("\njobs:\n", 1)[1]
    return jobs.split("  sumeragi_formal:\n", 1)[1].split(
        "\n  nexus_cross_dataspace_localnet:\n", 1
    )[0]


def _fixture_root(tmp_path: Path) -> Path:
    root = tmp_path / "repo"
    for relative in MODULE.SOURCE_PATHS:
        source = ROOT / relative
        destination = root / relative
        destination.parent.mkdir(parents=True, exist_ok=True)
        shutil.copy2(source, destination)
    qualification = root / MODULE.QUALIFICATION_PATH
    qualification.parent.mkdir(parents=True, exist_ok=True)
    qualification.write_text(
        json.dumps(MODULE.PENDING_QUALIFICATION, indent=2, sort_keys=True) + "\n",
        encoding="utf-8",
    )
    return root


def _fake_tools(tmp_path: Path) -> tuple[Path, Path]:
    fake_bin = tmp_path / "fake-bin"
    fake_bin.mkdir()
    invoked = tmp_path / "invoked"
    for name in (
        "cargo",
        "rustc",
        "java",
        "tlapm",
        "apalache-mc",
        "verus",
        "cargo-verus",
        "curl",
        "git",
    ):
        executable = fake_bin / name
        executable.write_text(
            f"#!/bin/sh\necho {name} >> '{invoked}'\nexit 99\n",
            encoding="utf-8",
        )
        executable.chmod(0o755)
    return fake_bin, invoked


def _run(
    root: Path,
    output: Path,
    *,
    qualification: Path | None = None,
    environment: dict[str, str] | None = None,
) -> subprocess.CompletedProcess[str]:
    return subprocess.run(
        [
            sys.executable,
            str(SCRIPT),
            "--root",
            str(root),
            "--qualification",
            str(qualification or root / MODULE.QUALIFICATION_PATH),
            "--expected-source-commit",
            COMMIT,
            "--json-out",
            str(output),
        ],
        cwd=root,
        env=environment,
        check=False,
        capture_output=True,
        text=True,
    )


def test_checked_qualification_is_exactly_pending() -> None:
    assert json.loads(
        (ROOT / MODULE.QUALIFICATION_PATH).read_text(encoding="utf-8")
    ) == MODULE.PENDING_QUALIFICATION


def test_pr_lane_is_exact_source_pending_only_and_retains_evidence() -> None:
    job = _formal_job(WORKFLOW.read_text(encoding="utf-8"))
    for required in (
        "actions/checkout@11d5960a326750d5838078e36cf38b85af677262",
        "fetch-depth: 1",
        "persist-credentials: false",
        "ref: ${{ github.sha }}",
        "EXPECTED_SHA: ${{ github.sha }}",
        "WORKFLOW_SHA: ${{ github.workflow_sha }}",
        'source_sha="$(git rev-parse "${EXPECTED_SHA}^{commit}")"',
        'test "$(git rev-parse HEAD)" = "$source_sha"',
        'test "$WORKFLOW_SHA" = "$source_sha"',
        'test -z "$(git status --porcelain=v1 --untracked-files=all)"',
        "python3 scripts/run_authenticated_sumeragi_formal.py",
        '--root "$GITHUB_WORKSPACE"',
        "--qualification ci/sumeragi_formal_qualification.json",
        '--expected-source-commit "$GITHUB_SHA"',
        '--json-out "$RUNNER_TEMP/sumeragi-formal-preflight.json"',
        "if: always()",
        "uses: actions/upload-artifact@ea165f8d65b6e75b540449e92b4886f43607fa02",
        "name: sumeragi-v2-formal-preflight-${{ github.run_id }}-${{ github.run_attempt }}",
        "path: ${{ runner.temp }}/sumeragi-formal-preflight.json",
        "if-no-files-found: error",
        "retention-days: 30",
    ):
        assert required in job
    for forbidden in (
        "actions/setup-java",
        "actions/cache",
        "install_sumeragi_v2_tlapm.sh",
        "install_sumeragi_v2_tla2tools.sh",
        "install_apalache.sh",
        "install_sumeragi_v2_verus.sh",
        "check_sumeragi_formal.sh",
        "run_sumeragi_v2_formal_release.sh",
        "cargo ",
        "rustc",
        "tlapm",
        "tla2tools",
        "apalache",
        "verus",
        "curl",
        "continue-on-error",
    ):
        assert forbidden not in job


def test_pending_preflight_emits_blocker_without_resolving_or_starting_tools(
    tmp_path: Path,
) -> None:
    root = _fixture_root(tmp_path)
    fake_bin, invoked = _fake_tools(tmp_path)
    environment = os.environ.copy()
    environment["PATH"] = str(fake_bin)
    report_path = tmp_path / "formal-preflight.json"

    result = _run(root, report_path, environment=environment)

    assert result.returncode == 1
    assert "authenticated Sumeragi formal gate blocked" in result.stderr
    assert not invoked.exists()
    report = json.loads(report_path.read_text(encoding="utf-8"))
    assert report["status"] == "blocked"
    assert report["qualification"] == "pending"
    assert report["expected_source_commit"] == COMMIT
    assert report["blockers"] == [MODULE.QUALIFICATION_BLOCKER]
    assert report["tools_resolved"] is False
    assert report["java_started"] is False
    assert report["cargo_started"] is False
    assert report["formal_started"] is False
    assert report["network_started"] is False
    assert report["rustc_started"] is False
    assert report["workload_started"] is False
    assert report["formal_workspace"] == MODULE.PENDING_QUALIFICATION[
        "formal_workspace"
    ]
    assert report["required_formal_tool_contract"] == MODULE.TOOL_PINS
    assert set(report["source_sha256"]) == set(MODULE.SOURCE_PATHS)


def test_qualified_record_is_explicitly_unsupported_and_starts_nothing(
    tmp_path: Path,
) -> None:
    root = _fixture_root(tmp_path)
    fake_bin, invoked = _fake_tools(tmp_path)
    environment = os.environ.copy()
    environment["PATH"] = str(fake_bin)
    qualification = root / MODULE.QUALIFICATION_PATH
    payload = json.loads(qualification.read_text(encoding="utf-8"))
    payload["qualification"] = "qualified"
    payload["required_source_commit"] = COMMIT
    payload["reviewed_by"] = "fixture"
    payload["input_bundle"] = {
        "artifact_id": "123",
        "bytes": 1,
        "sha256": "a" * 64,
    }
    qualification.write_text(json.dumps(payload), encoding="utf-8")
    report_path = tmp_path / "formal-preflight.json"

    result = _run(root, report_path, environment=environment)

    assert result.returncode == 2
    assert "qualified formal inputs are unsupported" in result.stderr
    assert not invoked.exists()
    report = json.loads(report_path.read_text(encoding="utf-8"))
    assert report["status"] == "invalid"
    assert report["qualification"] == "invalid"
    assert report["blockers"] == [
        "qualified formal inputs are unsupported until the authenticated "
        "exact-source formal executor is reviewed"
    ]
    for flag in (
        "tools_resolved",
        "java_started",
        "cargo_started",
        "formal_started",
        "network_started",
        "rustc_started",
        "workload_started",
    ):
        assert report[flag] is False


@pytest.mark.parametrize(
    ("relative", "old", "new", "message"),
    (
        (
            "scripts/formal/run_sumeragi_v2_harness.sh",
            'rust-version = "1.92"',
            'rust-version = "stable"',
            "formal harness must contain exactly one",
        ),
        (
            "scripts/formal/install_sumeragi_v2_tlapm.sh",
            "a686da5dc31892edcd02f25bb14061427e29e16317002d43c5b5be970d1d5daf",
            "0" * 64,
            "must contain exactly one",
        ),
        (
            "scripts/formal/install_apalache.sh",
            "0.52.2",
            "0.52.3",
            "must contain exactly one",
        ),
        (
            "ci/check_sumeragi_formal.sh",
            "scripts/formal/run_sumeragi_v2_tlc.sh ci",
            "scripts/formal/run_sumeragi_v2_tlc.sh dev",
            "must contain exactly one",
        ),
    ),
)
def test_contract_rejects_workspace_gate_or_tool_pin_drift(
    tmp_path: Path,
    relative: str,
    old: str,
    new: str,
    message: str,
) -> None:
    root = _fixture_root(tmp_path)
    path = root / relative
    source = path.read_text(encoding="utf-8")
    assert source.count(old) >= 1
    path.write_text(source.replace(old, new, 1), encoding="utf-8")

    result = _run(root, tmp_path / "report.json")

    assert result.returncode == 2
    assert message in result.stderr


def test_contract_rejects_harness_lock_drift(tmp_path: Path) -> None:
    root = _fixture_root(tmp_path)
    lock = root / "scripts/formal/sumeragi_v2_harness.lock"
    lock.write_bytes(lock.read_bytes() + b"\n")

    result = _run(root, tmp_path / "report.json")

    assert result.returncode == 2
    assert "formal harness lock differs" in result.stderr
    report = json.loads((tmp_path / "report.json").read_text(encoding="utf-8"))
    assert report["status"] == "invalid"
    assert report["blockers"] == [
        "formal harness lock differs from its reviewed source contract"
    ]
    assert all(
        report[field] is False
        for field in (
            "tools_resolved",
            "java_started",
            "cargo_started",
            "formal_started",
            "network_started",
            "rustc_started",
            "workload_started",
        )
    )


def test_contract_rejects_noncanonical_pending_record(tmp_path: Path) -> None:
    root = _fixture_root(tmp_path)
    qualification = root / MODULE.QUALIFICATION_PATH
    payload = json.loads(qualification.read_text(encoding="utf-8"))
    payload["unexpected"] = True
    qualification.write_text(json.dumps(payload), encoding="utf-8")

    result = _run(root, tmp_path / "report.json")

    assert result.returncode == 2
    assert "must match the exact pending record" in result.stderr


def test_contract_rejects_duplicate_json_fields(tmp_path: Path) -> None:
    root = _fixture_root(tmp_path)
    qualification = root / MODULE.QUALIFICATION_PATH
    qualification.write_text(
        '{"qualification":"pending","qualification":"pending"}',
        encoding="utf-8",
    )

    result = _run(root, tmp_path / "report.json")

    assert result.returncode == 2
    assert "duplicate JSON field" in result.stderr


def test_report_must_be_external_exclusive_and_not_a_symlink(tmp_path: Path) -> None:
    root = _fixture_root(tmp_path)
    inside = _run(root, root / "report.json")
    assert inside.returncode == 2
    assert "external to the source workspace" in inside.stderr

    collision = tmp_path / "collision.json"
    collision.write_text("incumbent", encoding="utf-8")
    existing = _run(root, collision)
    assert existing.returncode == 2
    assert "must not replace an existing path" in existing.stderr
    assert collision.read_text(encoding="utf-8") == "incumbent"

    target = tmp_path / "target.json"
    target.write_text("target", encoding="utf-8")
    link = tmp_path / "link.json"
    link.symlink_to(target)
    symlink = _run(root, link)
    assert symlink.returncode == 2
    assert "must not replace an existing path" in symlink.stderr
    assert target.read_text(encoding="utf-8") == "target"


def test_expected_commit_must_be_exact_lowercase_sha(tmp_path: Path) -> None:
    root = _fixture_root(tmp_path)
    result = subprocess.run(
        [
            sys.executable,
            str(SCRIPT),
            "--root",
            str(root),
            "--expected-source-commit",
            "main",
        ],
        cwd=root,
        check=False,
        capture_output=True,
        text=True,
    )
    assert result.returncode == 2
    assert "lowercase 40-character commit" in result.stderr
