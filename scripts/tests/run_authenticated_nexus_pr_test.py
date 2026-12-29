"""Tests for the pending-only authenticated Nexus PR preflight."""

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
SCRIPT = ROOT / "scripts/run_authenticated_nexus_pr.py"
RECORD = ROOT / "ci/nexus_pr_qualification.json"
WORKFLOW = ROOT / ".github/workflows/pr.yml"
SPEC = importlib.util.spec_from_file_location("run_authenticated_nexus_pr", SCRIPT)
assert SPEC is not None and SPEC.loader is not None
MODULE = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(MODULE)
COMMIT = "1" * 40


def _record() -> dict[str, object]:
    return json.loads(RECORD.read_text(encoding="utf-8"))


def _fixture(tmp_path: Path) -> Path:
    root = tmp_path / "repo"
    record = _record()
    paths = {
        path
        for suite in record["suites"].values()
        for path in suite["source_files"]
    }
    for relative in paths:
        destination = root / relative
        destination.parent.mkdir(parents=True, exist_ok=True)
        shutil.copy2(ROOT / relative, destination)
    qualification = root / MODULE.QUALIFICATION_PATH
    qualification.parent.mkdir(parents=True, exist_ok=True)
    shutil.copy2(RECORD, qualification)
    return root


def _run(root: Path, suite: str, output: Path, env: dict[str, str] | None = None):
    return subprocess.run(
        [sys.executable, str(SCRIPT), "--suite", suite, "--root", str(root),
         "--qualification", str(root / MODULE.QUALIFICATION_PATH),
         "--expected-source-commit", COMMIT, "--json-out", str(output)],
        cwd=root,
        env=env,
        check=False,
        capture_output=True,
        text=True,
    )


@pytest.mark.parametrize("suite", MODULE.SUITES)
def test_each_pending_suite_authenticates_sources_and_starts_nothing(
    tmp_path: Path, suite: str
) -> None:
    root = _fixture(tmp_path)
    fake = tmp_path / "fake"
    fake.mkdir()
    invoked = tmp_path / "invoked"
    for name in ("cargo", "rustc", "git", "iroha3d", "iroha", "kagami", "curl"):
        tool = fake / name
        tool.write_text(f"#!/bin/sh\necho {name} >> '{invoked}'\nexit 99\n")
        tool.chmod(0o755)
    env = os.environ.copy()
    env["PATH"] = str(fake)
    output = tmp_path / f"{suite}.json"
    result = _run(root, suite, output, env)
    assert result.returncode == 1
    assert not invoked.exists()
    report = json.loads(output.read_text())
    assert report["suite"] == suite
    assert report["contract"] == MODULE.CONTRACTS[suite]
    assert report["status"] == "blocked"
    assert report["valid"] is False
    assert report["qualification"] == "pending"
    for field in (
        "tools_resolved",
        "cargo_started",
        "test_started",
        "network_started",
        "workload_started",
    ):
        assert report[field] is False
    assert report["source_files"] == _record()["suites"][suite]["source_files"]


def test_qualified_record_is_unsupported_before_any_child(tmp_path: Path) -> None:
    root = _fixture(tmp_path)
    record_path = root / MODULE.QUALIFICATION_PATH
    payload = json.loads(record_path.read_text())
    payload["qualification"] = "qualified"
    record_path.write_text(json.dumps(payload))
    output = tmp_path / "report.json"
    result = _run(root, "cross-lane", output)
    assert result.returncode == 2
    assert "qualified Nexus inputs are unsupported" in result.stderr
    report = json.loads(output.read_text())
    assert report["status"] == "invalid"
    assert report["qualification"] == "invalid"
    assert report["valid"] is False
    assert "qualified Nexus inputs are unsupported" in report["blockers"][0]
    assert not any(
        report[field]
        for field in (
            "tools_resolved",
            "cargo_started",
            "test_started",
            "network_started",
            "workload_started",
        )
    )


@pytest.mark.parametrize("suite", MODULE.SUITES)
def test_source_mutation_fails_authentication(tmp_path: Path, suite: str) -> None:
    root = _fixture(tmp_path)
    relative = next(iter(_record()["suites"][suite]["source_files"]))
    path = root / relative
    path.write_bytes(path.read_bytes() + b"\n")
    output = tmp_path / "report.json"
    result = _run(root, suite, output)
    assert result.returncode == 2
    assert f"{suite} source authentication failed" in result.stderr
    report = json.loads(output.read_text())
    assert report["status"] == "invalid"
    assert report["valid"] is False
    assert f"{suite} source authentication failed" in report["blockers"][0]


def test_suite_contract_and_record_shape_are_closed(tmp_path: Path) -> None:
    root = _fixture(tmp_path)
    path = root / MODULE.QUALIFICATION_PATH
    payload = json.loads(path.read_text())
    payload["suites"]["cross-dataspace"]["contract"]["retries"] = 1
    path.write_text(json.dumps(payload))
    result = _run(root, "cross-dataspace", tmp_path / "report.json")
    assert result.returncode == 2
    assert "suite contract differs" in result.stderr


def test_unknown_or_mixed_suite_is_rejected(tmp_path: Path) -> None:
    root = _fixture(tmp_path)
    result = _run(root, "cross-dataspace,cross-lane", tmp_path / "report.json")
    assert result.returncode == 2
    assert "invalid choice" in result.stderr


def _job(workflow: str, name: str, next_name: str | None) -> str:
    value = workflow.split(f"  {name}:\n", 1)[1]
    return value if next_name is None else value.split(f"\n  {next_name}:\n", 1)[0]


@pytest.mark.parametrize(
    ("job_name", "next_name", "suite", "report"),
    (
        ("nexus_cross_dataspace_localnet", "nexus_cross_lane_proofs", "cross-dataspace", "nexus-cross-dataspace-preflight.json"),
        ("nexus_cross_lane_proofs", None, "cross-lane", "nexus-cross-lane-preflight.json"),
    ),
)
def test_pr_jobs_are_exact_source_pending_only(
    job_name: str, next_name: str | None, suite: str, report: str
) -> None:
    job = _job(WORKFLOW.read_text(), job_name, next_name)
    for marker in (
        "actions/checkout@11d5960a326750d5838078e36cf38b85af677262",
        "fetch-depth: 1", "persist-credentials: false", "ref: ${{ github.sha }}",
        "WORKFLOW_SHA: ${{ github.workflow_sha }}",
        'test -z "$(git status --porcelain=v1 --untracked-files=all)"',
        "python3 scripts/run_authenticated_nexus_pr.py", f"--suite {suite}",
        "--qualification ci/nexus_pr_qualification.json",
        '--expected-source-commit "$GITHUB_SHA"', f'--json-out "$RUNNER_TEMP/{report}"',
        "if: always()", f"path: ${{{{ runner.temp }}}}/{report}",
        "if-no-files-found: error", "retention-days: 30",
    ):
        assert marker in job
    for forbidden in (
        "check_nexus_cross_dataspace_localnet.sh", "check_nexus_cross_lane_proofs.sh",
        "run_nexus_cross_dataspace_atomic_swap.sh", "run_ci_cargo.sh", "cargo ",
        "continue-on-error",
    ):
        assert forbidden not in job


def test_output_is_external_and_no_clobber(tmp_path: Path) -> None:
    root = _fixture(tmp_path)
    assert _run(root, "cross-lane", root / "report.json").returncode == 2
    output = tmp_path / "existing.json"
    output.write_text("keep")
    assert _run(root, "cross-lane", output).returncode == 2
    assert output.read_text() == "keep"


def test_link_replacement_is_invalid_and_retains_evidence(tmp_path: Path) -> None:
    root = _fixture(tmp_path)
    relative = next(iter(_record()["suites"]["cross-lane"]["source_files"]))
    source = root / relative
    replacement = tmp_path / "replacement"
    replacement.write_bytes(source.read_bytes())
    source.unlink()
    source.symlink_to(replacement)
    output = tmp_path / "replacement-report.json"
    result = _run(root, "cross-lane", output)
    assert result.returncode == 2
    report = json.loads(output.read_text())
    assert report["status"] == "invalid"
    assert report["valid"] is False
    assert report["tools_resolved"] is False
    assert report["workload_started"] is False


def test_source_inventory_paths_must_be_normalized(tmp_path: Path) -> None:
    root = _fixture(tmp_path)
    path = root / MODULE.QUALIFICATION_PATH
    payload = json.loads(path.read_text())
    sources = payload["suites"]["cross-lane"]["source_files"]
    relative, identity = sources.popitem()
    sources[relative.replace("/", "//", 1)] = identity
    path.write_text(json.dumps(payload))
    output = tmp_path / "path-report.json"
    result = _run(root, "cross-lane", output)
    assert result.returncode == 2
    assert "source path is unsafe" in result.stderr
    assert json.loads(output.read_text())["valid"] is False


def test_cross_lane_contract_uses_live_two_test_filter() -> None:
    filters = MODULE.CONTRACTS["cross-lane"]["filters"]
    assert "get_sumeragi_status_rejects_" in filters
    assert "get_sumeragi_status_wire_rejects_" not in filters


def test_evidence_publication_rejects_replaced_temporary(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    root = _fixture(tmp_path)
    output = tmp_path / "evidence.json"
    real_link = MODULE.os.link

    def replace_then_link(
        source: os.PathLike[str],
        destination: os.PathLike[str],
        *,
        follow_symlinks: bool,
    ) -> None:
        source_path = Path(source)
        source_path.unlink()
        source_path.write_text("replacement\n")
        real_link(
            source_path,
            destination,
            follow_symlinks=follow_symlinks,
        )

    monkeypatch.setattr(MODULE.os, "link", replace_then_link)
    with pytest.raises(ValueError, match="linked a replacement"):
        MODULE._write_report(output, root, {"valid": False})
    assert not output.exists()
