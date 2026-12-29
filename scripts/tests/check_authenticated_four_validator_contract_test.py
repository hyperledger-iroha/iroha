"""Adversarial tests for the execution-free four-validator release contract."""

from __future__ import annotations

import ast
import importlib.util
import json
import os
import shutil
import subprocess
import sys
from pathlib import Path

import pytest


ROOT = Path(__file__).resolve().parents[2]
SCRIPT = ROOT / "scripts" / "check_authenticated_four_validator_contract.py"
SPEC = importlib.util.spec_from_file_location("four_validator_contract", SCRIPT)
assert SPEC is not None and SPEC.loader is not None
MODULE = importlib.util.module_from_spec(SPEC)
sys.modules[SPEC.name] = MODULE
SPEC.loader.exec_module(MODULE)


def _sources() -> dict[str, str]:
    return {
        relative: (ROOT / relative).read_text(encoding="utf-8")
        for relative in MODULE.SOURCE_PATHS
    }


def _fixture_root(tmp_path: Path, sources: dict[str, str] | None = None) -> Path:
    root = tmp_path / "source"
    root.mkdir()
    (root / "Cargo.toml").write_text("[workspace]\nmembers = []\n", encoding="utf-8")
    for relative, text in (sources or _sources()).items():
        destination = root / relative
        destination.parent.mkdir(parents=True, exist_ok=True)
        destination.write_text(text, encoding="utf-8")
    qualification = root / "ci" / "authenticated_cargo_lock.json"
    qualification.parent.mkdir(parents=True, exist_ok=True)
    shutil.copyfile(ROOT / "ci" / "authenticated_cargo_lock.json", qualification)
    return root


def test_live_sources_satisfy_exact_static_contract() -> None:
    _, digests = MODULE.inspect_sources(ROOT)
    assert set(digests) == set(MODULE.SOURCE_PATHS)
    assert all(len(digest) == 64 for digest in digests.values())


@pytest.mark.parametrize(
    ("relative", "old", "new"),
    (
        (
            "scripts/run_nexus_cross_dataspace_atomic_swap.sh",
            'ENV_VARS+=("IROHA_TEST_REQUIRE_NETWORK=1")',
            'ENV_VARS+=("IROHA_TEST_REQUIRE_NETWORK=0")',
        ),
        (
            "scripts/run_nexus_cross_dataspace_atomic_swap.sh",
            "    skipped_runs 0 \\\n",
            "    skipped_runs 1 \\\n",
        ),
        (
            "scripts/run_nexus_cross_dataspace_atomic_swap.sh",
            MODULE.TESTS[0][1],
            f"{MODULE.TESTS[0][1]}_renamed",
        ),
        (
            "integration_tests/tests/nexus/autoscale_localnet.rs",
            "const TOTAL_PEERS: usize = 4;",
            "const TOTAL_PEERS: usize = 3;",
        ),
        (
            "integration_tests/tests/nexus/autoscale_localnet.rs",
            ".with_npos_consensus()",
            ".without_npos_consensus()",
        ),
        (
            "integration_tests/tests/nexus/autoscale_localnet.rs",
            f"#[test]\nfn {MODULE.TESTS[0][1].rsplit('::', 1)[-1]}()\n",
            f"#[test]\n#[ignore]\nfn {MODULE.TESTS[0][1].rsplit('::', 1)[-1]}()\n",
        ),
        (
            "integration_tests/tests/native_amx_routing.rs",
            "const PEERS: usize = 4;",
            "const PEERS: usize = 3;",
        ),
        (
            "integration_tests/tests/native_amx_routing.rs",
            ".set_da_proof_policies(Some(da_proof_policy_bundle()))",
            ".set_da_proof_policies(None)",
        ),
        (
            "integration_tests/tests/native_amx_routing.rs",
            '#[tokio::test(flavor = "multi_thread", worker_threads = 4)]\n'
            f"async fn {MODULE.TESTS[3][1]}()\n",
            '#[tokio::test(flavor = "multi_thread", worker_threads = 4)]\n'
            "#[ignore]\n"
            f"async fn {MODULE.TESTS[3][1]}()\n",
        ),
        (
            "scripts/run_authenticated_cargo.py",
            'raise ValueError("workspace Cargo.lock must be absent")',
            'print("workspace lock accepted")',
        ),
        (
            "scripts/authenticated_four_validator_suite.py",
            'SUITE_NAME = "four-validator-release-v1"',
            'SUITE_NAME = "operator-selected-suite"',
        ),
        (
            "scripts/authenticated_four_validator_suite.py",
            '("cargo", "build", "--locked", "--release", "-p", "irohad", "--bin", "iroha3d")',
            '("cargo", "build", "--release", "-p", "irohad", "--bin", "iroha3d")',
        ),
        (
            "scripts/authenticated_four_validator_suite.py",
            '"IROHA_TEST_REQUIRE_NETWORK": "1"',
            '"IROHA_TEST_REQUIRE_NETWORK": "0"',
        ),
        (
            "scripts/authenticated_four_validator_suite.py",
            '"IROHA_NATIVE_AMX_SOAK_ITERATIONS": "10"',
            '"IROHA_NATIVE_AMX_SOAK_ITERATIONS": "1"',
        ),
        (
            "scripts/authenticated_four_validator_suite.py",
            MODULE.TESTS[3][1],
            f"{MODULE.TESTS[3][1]}_renamed",
        ),
        (
            "scripts/run_ci_cargo.sh",
            'exec python3 scripts/run_authenticated_cargo.py "${runner_arguments[@]}" -- "$@"',
            'exec bash scripts/run_nexus_cross_dataspace_atomic_swap.sh "$@"',
        ),
    ),
)
def test_static_contract_rejects_topology_and_corridor_mutations(
    relative: str, old: str, new: str
) -> None:
    sources = _sources()
    assert sources[relative].count(old) >= 1
    sources[relative] = sources[relative].replace(old, new, 1)
    assert MODULE.validate_source_texts(sources)


def test_cli_publishes_blocker_and_never_resolves_cargo_or_network(tmp_path: Path) -> None:
    root = _fixture_root(tmp_path)
    fake_bin = tmp_path / "fake-bin"
    fake_bin.mkdir()
    invoked = tmp_path / "invoked"
    for name in ("cargo", "rustc", "iroha3d"):
        executable = fake_bin / name
        executable.write_text(f"#!/bin/sh\necho {name} >> '{invoked}'\nexit 99\n")
        executable.chmod(0o755)
    report_path = tmp_path / "four-validator.json"
    environment = os.environ.copy()
    environment["PATH"] = str(fake_bin)
    result = subprocess.run(
        [
            sys.executable,
            str(SCRIPT),
            "--root",
            str(root),
            "--json-out",
            str(report_path),
        ],
        cwd=tmp_path,
        env=environment,
        check=False,
        capture_output=True,
        text=True,
    )
    assert result.returncode == 1
    assert "release gate blocked" in result.stderr
    assert not invoked.exists()
    report = json.loads(report_path.read_text(encoding="utf-8"))
    assert report["schema_version"] == 2
    assert report["status"] == "blocked"
    assert report["suite"] == "four-validator-release-v1"
    assert report["cargo_started"] is False
    assert report["network_started"] is False
    assert report["workspace_cargo_lock_present"] is False
    assert report["requirements"] == {
        "cargo_lock": "authenticated-external-only",
        "da_rbc": "required",
        "expected_runs": 4,
        "failed_runs": 0,
        "network_required": True,
        "passed_runs": 4,
        "skipped_runs": 0,
        "test_threads": 1,
        "validators": 4,
    }
    assert [(item["target"], item["test"]) for item in report["tests"]] == list(
        MODULE.TESTS
    )


def test_qualified_preflight_reports_suite_readiness_without_starting_child(
    tmp_path: Path,
) -> None:
    root = _fixture_root(tmp_path)
    qualification = root / "ci" / "authenticated_cargo_lock.json"
    payload = {
        "cargo_cache": {
            "bundle": {"bytes": 456, "sha256": "c" * 64},
            "tree": {
                "bytes": 7,
                "files": 1,
                "records": 3,
                "sha256": "d" * 64,
            },
        },
        "cargo_lock": {"bytes": 123, "sha256": "a" * 64},
        "manifest_tree_sha256": "b" * 64,
        "qualification": "qualified",
        "required_rust_release": "1.93.1",
        "review": {"artifact_id": "123", "reviewed_by": "fixture-reviewer"},
        "schema_version": 1,
    }
    qualification.write_text(json.dumps(payload), encoding="utf-8")
    report_path = tmp_path / "ready.json"
    assert MODULE.run(["--root", str(root), "--json-out", str(report_path)]) == 0
    report = json.loads(report_path.read_text(encoding="utf-8"))
    assert report["status"] == "ready"
    assert report["blockers"] == []
    assert report["qualification"] == "qualified"
    assert report["cargo_started"] is False
    assert report["network_started"] is False


def test_preflight_rejects_a_qualified_label_without_reviewed_fields(
    tmp_path: Path,
) -> None:
    root = _fixture_root(tmp_path)
    qualification = root / "ci" / "authenticated_cargo_lock.json"
    payload = json.loads(qualification.read_text(encoding="utf-8"))
    payload["qualification"] = "qualified"
    qualification.write_text(json.dumps(payload), encoding="utf-8")
    report_path = tmp_path / "invalid.json"
    assert MODULE.run(["--root", str(root), "--json-out", str(report_path)]) == 1
    report = json.loads(report_path.read_text(encoding="utf-8"))
    assert report["qualification"] == "invalid"
    assert report["status"] == "blocked"


def test_workspace_lock_fails_before_report_publication(tmp_path: Path) -> None:
    root = _fixture_root(tmp_path)
    (root / "Cargo.lock").write_text("workspace lock is forbidden\n", encoding="utf-8")
    report_path = tmp_path / "report.json"
    assert MODULE.run(["--root", str(root), "--json-out", str(report_path)]) == 2
    assert not report_path.exists()


def test_report_must_be_external_to_source(tmp_path: Path) -> None:
    root = _fixture_root(tmp_path)
    report_path = root / "target" / "four-validator.json"
    report_path.parent.mkdir()
    assert MODULE.run(["--root", str(root), "--json-out", str(report_path)]) == 2
    assert not report_path.exists()


def test_report_must_not_replace_existing_evidence(tmp_path: Path) -> None:
    root = _fixture_root(tmp_path)
    report_path = tmp_path / "report.json"
    report_path.write_text("operator evidence\n", encoding="utf-8")
    assert MODULE.run(["--root", str(root), "--json-out", str(report_path)]) == 2
    assert report_path.read_text(encoding="utf-8") == "operator evidence\n"


def test_preflight_has_no_process_execution_primitive() -> None:
    source = SCRIPT.read_text(encoding="utf-8")
    tree = ast.parse(source)
    imported = {
        alias.name
        for node in ast.walk(tree)
        if isinstance(node, ast.Import)
        for alias in node.names
    }
    imported.update(
        node.module or ""
        for node in ast.walk(tree)
        if isinstance(node, ast.ImportFrom)
    )
    assert "subprocess" not in imported
    forbidden_os_calls = {
        "execl",
        "execle",
        "execlp",
        "execlpe",
        "execv",
        "execve",
        "execvp",
        "execvpe",
        "posix_spawn",
        "posix_spawnp",
        "spawnl",
        "spawnle",
        "spawnlp",
        "spawnlpe",
        "spawnv",
        "spawnve",
        "spawnvp",
        "spawnvpe",
        "system",
    }
    observed = {
        node.func.attr
        for node in ast.walk(tree)
        if isinstance(node, ast.Call)
        and isinstance(node.func, ast.Attribute)
        and isinstance(node.func.value, ast.Name)
        and node.func.value.id == "os"
    }
    assert observed.isdisjoint(forbidden_os_calls)
