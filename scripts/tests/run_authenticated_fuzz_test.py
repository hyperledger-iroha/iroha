"""Tests for the pending authenticated nightly fuzz preflight."""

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
SCRIPT = ROOT / "scripts" / "run_authenticated_fuzz.py"
WORKFLOW = ROOT / ".github/workflows/workspace_release.yml"
SPEC = importlib.util.spec_from_file_location("run_authenticated_fuzz", SCRIPT)
assert SPEC is not None
assert SPEC.loader is not None
MODULE = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(MODULE)
COMMIT = "1" * 40
FALSE_FLAGS = (
    "artifact_lookup_started",
    "cargo_fuzz_started",
    "cargo_started",
    "network_started",
    "rustc_started",
    "rustup_started",
    "source_snapshot_created",
    "target_created",
    "tools_resolved",
    "transcript_created",
    "workload_started",
)


def _adversarial_job(workflow: str) -> str:
    jobs = workflow.split("\njobs:\n", 1)[1]
    return jobs.split("  adversarial:\n", 1)[1].split("\n  format:\n", 1)[0]


def _mutate_adversarial(workflow: str, old: str, new: str) -> str:
    job = _adversarial_job(workflow)
    assert job.count(old) == 1
    return workflow.replace(job, job.replace(old, new, 1), 1)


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
        "rustup",
        "cargo-fuzz",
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


def _workflow_errors(workflow: str) -> list[str]:
    errors: list[str] = []
    job = _adversarial_job(workflow)
    exact_command = (
        "          python3 scripts/run_authenticated_fuzz.py \\\n"
        "            --root \"$GITHUB_WORKSPACE\" \\\n"
        "            --qualification ci/authenticated_fuzz_inputs.json \\\n"
        "            --expected-source-commit \"${{ github.sha }}\" \\\n"
        "            --json-out \"$RUNNER_TEMP/authenticated-fuzz-preflight.json\"\n"
    )
    required = (
        "actions/checkout@11d5960a326750d5838078e36cf38b85af677262",
        "fetch-depth: 1",
        "persist-credentials: false",
        "ref: ${{ github.sha }}",
        "- name: Verify exact workflow source",
        "EXPECTED_SHA: ${{ github.sha }}",
        "WORKFLOW_SHA: ${{ github.workflow_sha }}",
        'source_sha="$(git rev-parse "${EXPECTED_SHA}^{commit}")"',
        'test "$(git rev-parse HEAD)" = "$source_sha"',
        'test "$WORKFLOW_SHA" = "$source_sha"',
        'test -z "$(git status --porcelain=v1 --untracked-files=all)"',
        "- name: Verify immutable security-corpus integrity fingerprints",
        "run: python3 scripts/replay_security_corpora.py",
        "- name: Verify integrity and fuzz inventory contracts without executing Cargo",
        "pytests.scripts.corpora_integrity_replay_test",
        "pytests.scripts.fuzz_smoke_inventory_test",
        "- name: Validate pending authenticated nightly fuzz inputs",
        exact_command,
        "- name: Upload authenticated nightly fuzz preflight evidence",
        "if: always()",
        "uses: actions/upload-artifact@ea165f8d65b6e75b540449e92b4886f43607fa02",
        "name: workspace-release-fuzz-preflight-${{ github.run_id }}-${{ github.run_attempt }}",
        "path: ${{ runner.temp }}/authenticated-fuzz-preflight.json",
        "if-no-files-found: error",
        "retention-days: 30",
    )
    for fragment in required:
        if job.count(fragment) != 1:
            errors.append(f"adversarial job must contain exactly one {fragment!r}")
    checkout = job.find("actions/checkout@")
    source_check = job.find("- name: Verify exact workflow source")
    corpus_check = job.find(
        "- name: Verify immutable security-corpus integrity fingerprints"
    )
    inventory_check = job.find(
        "- name: Verify integrity and fuzz inventory contracts without executing Cargo"
    )
    preflight = job.find("- name: Validate pending authenticated nightly fuzz inputs")
    upload = job.find("- name: Upload authenticated nightly fuzz preflight evidence")
    if not (
        0
        <= checkout
        < source_check
        < corpus_check
        < inventory_check
        < preflight
        < upload
    ):
        errors.append(
            "fuzz source and execution-free integrity checks must precede the pending preflight"
        )
    if job.count("\n      - ") != 6:
        errors.append(
            "pending fuzz job must contain only checkout, source/integrity checks, preflight, and upload"
        )
    for forbidden in (
        "actions/download-artifact",
        "actions/setup-",
        "cargo install",
        "cargo +",
        "cargo-fuzz --version",
        "github.token",
        "IROHA_CI_ARTIFACT_TOKEN",
        "scripts/fuzz_smoke.sh",
        "continue-on-error",
        "|| true",
    ):
        if forbidden in job:
            errors.append(f"pending fuzz job must not contain {forbidden!r}")
    return errors


def test_checked_qualification_is_exactly_pending() -> None:
    assert MODULE._json_equal(
        json.loads(
            (ROOT / MODULE.QUALIFICATION_PATH).read_text(encoding="utf-8")
        ),
        MODULE.PENDING_QUALIFICATION,
    )


def test_pending_schema_reserves_every_future_authenticated_input() -> None:
    qualification = MODULE.PENDING_QUALIFICATION
    assert qualification["qualification"] == "pending"
    assert qualification["input_bundle"]["artifact_id"] is None
    assert qualification["cargo_cache"]["normalized_tree"] == {
        "bytes": None,
        "files": None,
        "records": None,
        "sha256": None,
    }
    for family in ("norito", "ivm"):
        lock = qualification["fuzz_workspaces"][family]["lock"]
        assert lock["bytes"] is None
        assert lock["sha256"] is None
        assert lock["relative_path"] == f"locks/{family}/Cargo.lock"
    nightly = qualification["nightly_toolchain"]
    assert nightly["name"] == "nightly-2025-05-08"
    assert nightly["tree"]["sha256"] is None
    assert nightly["cargo"]["sha256"] is None
    assert nightly["rustc"]["sha256"] is None
    assert qualification["rustup"]["sha256"] is None
    assert qualification["cargo_fuzz"]["version"] == "0.13.2"
    assert qualification["cargo_fuzz"]["sha256"] is None
    execution = qualification["execution_contract"]
    assert execution["cargo"] == {
        "install_allowed": False,
        "lock_policy": "materialize-both-authenticated-v4-locks-and-check-unchanged",
        "net_offline": True,
    }
    assert execution["network_allowed_after_qualification"] is False
    assert execution["source"]["exact_commit_required"] is True
    assert execution["source"]["private_snapshot_required"] is True
    assert execution["targets"] == {
        "ivm": list(MODULE.IVM_TARGETS),
        "norito": list(MODULE.NORITO_TARGETS),
    }
    assert set(execution["checkpoints"]) == {
        "extracted_input",
        "source_snapshot",
        "target_lease",
        "tool_payload",
        "transcript",
    }


def test_pending_preflight_emits_blocker_before_tools_or_artifact_lookup(
    tmp_path: Path,
) -> None:
    root = _fixture_root(tmp_path)
    fake_bin, invoked = _fake_tools(tmp_path)
    environment = os.environ.copy()
    environment["PATH"] = str(fake_bin)
    environment["IROHA_CI_ARTIFACT_TOKEN"] = "must-not-appear"
    report_path = tmp_path / "fuzz-preflight.json"

    result = _run(root, report_path, environment=environment)

    assert result.returncode == 1
    assert "authenticated nightly fuzz gate blocked" in result.stderr
    assert "must-not-appear" not in result.stdout + result.stderr
    assert not invoked.exists()
    report_text = report_path.read_text(encoding="utf-8")
    assert "must-not-appear" not in report_text
    report = json.loads(report_text)
    assert report["status"] == "blocked"
    assert report["qualification"] == "pending"
    assert report["expected_source_commit"] == COMMIT
    assert report["blockers"] == [MODULE.QUALIFICATION_BLOCKER]
    assert all(report[field] is False for field in FALSE_FLAGS)
    assert set(report["source_sha256"]) == set(MODULE.SOURCE_PATHS)
    assert report["source_contract"]["targets"] == {
        "ivm": list(MODULE.IVM_TARGETS),
        "norito": list(MODULE.NORITO_TARGETS),
    }


def test_pending_record_is_checked_before_source_inventory(tmp_path: Path) -> None:
    root = _fixture_root(tmp_path)
    qualification = root / MODULE.QUALIFICATION_PATH
    payload = json.loads(qualification.read_text(encoding="utf-8"))
    payload["unexpected"] = True
    qualification.write_text(json.dumps(payload), encoding="utf-8")
    (root / MODULE.SOURCE_PATHS[-1]).unlink()

    result = _run(root, tmp_path / "report.json")

    assert result.returncode == 2
    assert "must match the exact pending record" in result.stderr
    assert "No such file" not in result.stderr


@pytest.mark.parametrize(
    ("path", "replacement"),
    (
        (("schema_version",), True),
        (("execution_contract", "cargo", "install_allowed"), 0),
        (("execution_contract", "cargo", "net_offline"), 1),
        (("execution_contract", "source", "exact_commit_required"), 1),
    ),
)
def test_pending_record_rejects_bool_integer_type_aliases(
    tmp_path: Path, path: tuple[str, ...], replacement: object
) -> None:
    root = _fixture_root(tmp_path)
    qualification = root / MODULE.QUALIFICATION_PATH
    payload = json.loads(qualification.read_text(encoding="utf-8"))
    target = payload
    for key in path[:-1]:
        target = target[key]
    target[path[-1]] = replacement
    qualification.write_text(json.dumps(payload), encoding="utf-8")

    result = _run(root, tmp_path / "report.json")

    assert result.returncode == 2
    assert "must match the exact pending record" in result.stderr


def test_qualified_record_is_unsupported_and_starts_nothing(tmp_path: Path) -> None:
    root = _fixture_root(tmp_path)
    fake_bin, invoked = _fake_tools(tmp_path)
    environment = os.environ.copy()
    environment["PATH"] = str(fake_bin)
    qualification = root / MODULE.QUALIFICATION_PATH
    payload = json.loads(qualification.read_text(encoding="utf-8"))
    payload["qualification"] = "qualified"
    payload["required_source_commit"] = COMMIT
    payload["reviewed_by"] = "fixture"
    qualification.write_text(json.dumps(payload), encoding="utf-8")
    report_path = tmp_path / "report.json"

    result = _run(root, report_path, environment=environment)

    assert result.returncode == 2
    assert "qualified nightly fuzz inputs are unsupported" in result.stderr
    assert not invoked.exists()
    report = json.loads(report_path.read_text(encoding="utf-8"))
    assert report["status"] == "invalid"
    assert all(report[field] is False for field in FALSE_FLAGS)


@pytest.mark.parametrize(
    ("relative", "old", "new", "message"),
    (
        (
            "scripts/fuzz_smoke.sh",
            'PINNED_NIGHTLY="nightly-2025-05-08"',
            'PINNED_NIGHTLY="nightly"',
            "fuzz smoke contract must contain exactly one",
        ),
        (
            "scripts/fuzz_smoke.sh",
            'PINNED_CARGO_FUZZ_VERSION="0.13.2"',
            'PINNED_CARGO_FUZZ_VERSION="0.13.3"',
            "fuzz smoke contract must contain exactly one",
        ),
        (
            "crates/norito/fuzz/Cargo.toml",
            'name = "json_parse_string"',
            'name = "unreviewed_target"',
            "norito fuzz manifest differs",
        ),
        (
            "crates/ivm/fuzz/Cargo.toml",
            'libfuzzer-sys = { version = "0.4.10"',
            'libfuzzer-sys = { version = "0.4.11"',
            "ivm fuzz manifest differs",
        ),
    ),
)
def test_contract_rejects_pin_manifest_or_inventory_drift(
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


def test_release_job_is_pending_first_and_retains_evidence() -> None:
    workflow = WORKFLOW.read_text(encoding="utf-8")
    assert _workflow_errors(workflow) == []
    assert workflow.count("scripts/tests/run_authenticated_fuzz_test.py") == 1


@pytest.mark.parametrize(
    ("old", "new"),
    (
        (
            '            --json-out "$RUNNER_TEMP/authenticated-fuzz-preflight.json"\n',
            '            --json-out "$RUNNER_TEMP/authenticated-fuzz-preflight.json" || true\n',
        ),
        (
            '          test "$(git rev-parse HEAD)" = "$source_sha"\n',
            '          test "$(git rev-parse HEAD)" = "${EXPECTED_SHA}" || true\n',
        ),
        (
            '          test "$WORKFLOW_SHA" = "$source_sha"\n',
            '          test -n "$WORKFLOW_SHA"\n',
        ),
        (
            '          test -z "$(git status --porcelain=v1 --untracked-files=all)"\n',
            '          true # clean-tree check removed\n',
        ),
        (
            "      - name: Upload authenticated nightly fuzz preflight evidence\n"
            "        if: always()\n",
            "      - name: Upload authenticated nightly fuzz preflight evidence\n"
            "        if: success()\n",
        ),
        (
            "          path: ${{ runner.temp }}/authenticated-fuzz-preflight.json\n"
            "          if-no-files-found: error\n",
            "          path: ${{ runner.temp }}/authenticated-fuzz-preflight.json\n"
            "          if-no-files-found: ignore\n",
        ),
        (
            "      - name: Validate pending authenticated nightly fuzz inputs\n",
            "      - run: cargo install cargo-fuzz\n"
            "      - name: Validate pending authenticated nightly fuzz inputs\n",
        ),
        (
            "      - name: Validate pending authenticated nightly fuzz inputs\n",
            "      - uses: actions/download-artifact@deadbeef\n"
            "      - name: Validate pending authenticated nightly fuzz inputs\n",
        ),
    ),
)
def test_workflow_mutations_cannot_bypass_pending_first_contract(
    old: str, new: str
) -> None:
    workflow = WORKFLOW.read_text(encoding="utf-8")
    mutated = _mutate_adversarial(workflow, old, new)
    assert _workflow_errors(mutated)


def test_preflight_has_no_artifact_or_execution_implementation() -> None:
    source = SCRIPT.read_text(encoding="utf-8")
    for forbidden in (
        "import subprocess",
        "import urllib",
        "import requests",
        "download-artifact",
        "IROHA_CI_ARTIFACT_TOKEN",
        "os.environ",
    ):
        assert forbidden not in source
