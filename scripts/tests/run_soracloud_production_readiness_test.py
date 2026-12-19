"""Focused execution tests for the Soracloud production-readiness runner."""

from __future__ import annotations

import os
import subprocess
import sys
from pathlib import Path

import pytest


ROOT = Path(__file__).resolve().parents[2]
RUNNER = ROOT / "scripts/ci/run_soracloud_production_readiness.sh"
GATE = ROOT / "scripts/ci/run_soracloud_test_gate.py"
NETWORK_ARGS = [
    "-p", "integration_tests", "--test", "core_api", "--",
    "iroha_cli::soracloud_status_uses_live_torii_control_plane",
]


def readiness_environment(tmp_path: Path) -> dict[str, str]:
    """Exercise the actual gate runner with local Cargo output and no network."""
    fake_bin = tmp_path / "bin"
    fake_bin.mkdir()
    # Keep login shell setup from replacing the fixture PATH.
    bash = fake_bin / "bash"
    bash.write_text('#!/bin/bash\nexec /bin/bash -c "$2"\n', encoding="utf-8")
    bash.chmod(0o755)
    scan = fake_bin / "rg"
    scan.write_text('#!/bin/bash\nexit "${SCAN_RESULT:-1}"\n', encoding="utf-8")
    scan.chmod(0o755)
    uname = fake_bin / "uname"
    uname.write_text('#!/bin/bash\nprintf "%s\\n" "${FIXTURE_OS:-Linux}"\n', encoding="utf-8")
    uname.chmod(0o755)
    cargo = fake_bin / "cargo"
    cargo.write_text(
        r'''#!/usr/bin/env python3
import json, os, sys
from pathlib import Path

args = sys.argv[1:]
assert "--locked" in args
target = Path(__file__).parent / "custom target"
if args[0] == "build":
    binary = args[args.index("--bin") + 1]
    package = {"sorafs-node": "sorafs_node", "iroha": "iroha_cli", "iroha3d": "irohad"}
    assert args[args.index("-p") + 1] == package[binary]
    assert "--message-format=json-render-diagnostics" in args
    helper = target / binary
    helper.parent.mkdir(exist_ok=True)
    helper.touch(mode=0o700)
    event = {"reason": "compiler-artifact", "target": {"kind": ["bin"], "name": binary},
             "executable": str(helper)}
    if os.environ.get("MISSING_HELPER") != binary:
        print(json.dumps(event))
    print(json.dumps({"reason": "build-finished", "success": True}))
    sys.exit()
assert args[0] == "test"
assert "RUST_TEST_NOCAPTURE" not in os.environ
if "integration_tests" in args:
    assert os.environ["IROHA_TEST_REQUIRE_NETWORK"] == "1"
    assert "--exact" in args and "--ignored" not in args
    assert args[-1].startswith("iroha_cli::soracloud_")
    if "RELEASE_CASE" in os.environ:
        assert os.environ["TEST_NETWORK_BIN_IROHAD"] == "/attested/iroha3d"
        assert os.environ["TEST_NETWORK_BIN_IROHA"] == "/attested/iroha"
        assert not target.exists()
    else:
        assert Path(os.environ["TEST_NETWORK_BIN_IROHAD"]) == target / "iroha3d"
        assert Path(os.environ["TEST_NETWORK_BIN_IROHA"]) == target / "iroha"
if "--ignored" in args and "iroha_cli_lib" in args:
    assert "--exact" in args and args[-1].startswith("soracloud::tests::")
    assert Path(os.environ["IROHA_TEST_REAL_SORAFS_NODE"]) == target / "sorafs-node"
if "--exact" in args and "irohad_lib" in args:
    assert "--lib" in args
    for asset in ("KERNEL", "ROOTFS"):
        path = Path(os.environ[f"IROHA_INROU_PORTABLE_{asset}_IMAGE"])
        assert path.is_absolute() and path.is_file()
    if "--ignored" in args:
        assert args[-1] == "soracloud_runtime::tests::inrou_portable_smoke_boots_debian_guest_and_serves_healthcheck"
        if "EMPTY_BOOT" in os.environ:
            print("test result: ok. 0 passed; 0 failed; 0 ignored;")
            sys.exit()
    else:
        assert len([n for n in args if n.startswith("soracloud_runtime::tests::")]) == 3
if "CARGO_FIXTURE" in os.environ:
    print(os.environ["CARGO_FIXTURE"])
    sys.exit(int(os.environ.get("CARGO_STATUS", "0")))
names = args[args.index("never") + 1:]
names = [name for name in names if not name.startswith("-")]
for _ in range(args.count("-p") if "--lib" in args else args.count("--bin") + args.count("--test")):
    for name in names:
        print(f"test {name} ... ok")
    print(f"test result: ok. {len(names)} passed; 0 failed; 0 ignored; 0 measured; 1 filtered out")
''',
        encoding="utf-8",
    )
    cargo.chmod(0o755)
    return {
        **{k: v for k, v in os.environ.items()
           if not k.startswith(("IROHA_RELEASE_", "IROHA_INROU_PORTABLE_"))},
        "PATH": f"{fake_bin}{os.pathsep}{os.environ['PATH']}",
        "IROHA_TEST_REQUIRE_NETWORK": "0",
        "IROHA_TEST_REAL_SORAFS_NODE": "/unrelated/stale/binary",
        "TEST_NETWORK_BIN_IROHAD": "/unrelated/stale/iroha3d",
        "TEST_NETWORK_BIN_IROHA": "/unrelated/stale/iroha",
        "RUST_TEST_NOCAPTURE": "1",
    }


@pytest.mark.parametrize(
    ("output", "status", "expected"),
    [
        ("", 0, 1),
        ("test result: ok. 0 passed; 0 failed; 0 ignored;", 0, 1),
        ("test first ... ignored\ntest result: ok. 0 passed; 0 failed; 1 ignored;", 0, 1),
        ("test first ... ok\ntest result: ok. 1 passed; 0 failed;", 0, 1),
        ("test first_second ... ok\ntest result: ok. 2 passed; 0 failed;", 0, 1),
        ("test first_second ... ok\ntest result: ok. 1 passed; 0 failed;", 101, 101),
        ("test first_second ... ok\ntest result: ok. 1 passed; 0 failed;", 0, 0),
        ("test first_second - should panic ... ok\ntest result: ok. 1 passed; 0 failed;", 0, 0),
    ],
)
def test_gate_requires_execution_of_every_filter(
    tmp_path: Path, output: str, status: int, expected: int
) -> None:
    env = readiness_environment(tmp_path)
    env.update(CARGO_FIXTURE=output, CARGO_STATUS=str(status))
    result = subprocess.run(
        [sys.executable, str(GATE), "-p", "iroha_core", "--lib", "--", "first", "second"],
        env=env,
        capture_output=True,
        text=True,
        timeout=10,
    )
    assert result.returncode == expected, result.stderr
    if expected == 1:
        assert "SoraCloud test gate failed" in result.stderr


@pytest.mark.parametrize(
    "second",
    [
        "test result: ok. 0 passed; 0 failed; 1 ignored;",
        "test unrelated ... ok\ntest result: ok. 1 passed; 0 failed;",
    ],
)
def test_gate_requires_each_binary_to_execute_tests(tmp_path: Path, second: str) -> None:
    env = readiness_environment(tmp_path)
    env["CARGO_FIXTURE"] = f"test preseed ... ok\ntest result: ok. 1 passed; 0 failed;\n{second}"
    result = subprocess.run(
        [sys.executable, str(GATE), "-p", "sorafs_node", "--bin", "sorafs-node",
         "--test", "pin_workflows", "--", "preseed"],
        env=env,
        capture_output=True,
        text=True,
        timeout=10,
    )
    assert result.returncode == 1
    assert "SoraCloud test gate failed" in result.stderr


@pytest.mark.parametrize(
    ("program", "args"),
    [("sorafs-node", ["--preseed-interop"]), ("iroha3d", NETWORK_ARGS), ("iroha", NETWORK_ARGS)],
)
def test_gate_refuses_a_missing_build_artifact(tmp_path: Path, program: str, args: list[str]) -> None:
    env = readiness_environment(tmp_path)
    env["MISSING_HELPER"] = program
    result = subprocess.run(
        [sys.executable, str(GATE), *args],
        env=env,
        capture_output=True,
        text=True,
        timeout=10,
    )
    assert result.returncode == 1
    assert f"expected one {program} executable" in result.stderr


def test_network_gate_forbids_sandbox_success(tmp_path: Path) -> None:
    result = subprocess.run(
        [sys.executable, str(GATE), *NETWORK_ARGS],
        env=readiness_environment(tmp_path),
        capture_output=True,
        text=True,
        timeout=10,
    )
    assert result.returncode == 0, result.stderr


@pytest.mark.parametrize("anchor", ["SOURCE_MANIFEST", "PREBUILT_MANIFEST", "CARGO_LOCK"])
def test_network_gate_leaves_release_admission_to_the_network_resolver(
    tmp_path: Path, anchor: str
) -> None:
    env = readiness_environment(tmp_path)
    env[f"IROHA_RELEASE_{anchor}_SHA256"] = "a" * 64
    env.update(
        RELEASE_CASE="1",
        TEST_NETWORK_BIN_IROHAD="/attested/iroha3d",
        TEST_NETWORK_BIN_IROHA="/attested/iroha",
        CARGO_FIXTURE="release admission rejected the partial contract",
        CARGO_STATUS="101",
    )
    result = subprocess.run(
        [sys.executable, str(GATE), *NETWORK_ARGS],
        env=env, capture_output=True, text=True, timeout=10,
    )
    assert result.returncode == 101, result.stderr
    assert "release admission rejected" in result.stdout


def test_network_gate_rejects_a_different_test_with_a_similar_name(tmp_path: Path) -> None:
    env = readiness_environment(tmp_path)
    env["CARGO_FIXTURE"] = f"test {NETWORK_ARGS[-1]}_other ... ok\ntest result: ok. 1 passed; 0 failed;"
    result = subprocess.run(
        [sys.executable, str(GATE), *NETWORK_ARGS],
        env=env, capture_output=True, text=True, timeout=10,
    )
    assert result.returncode == 1
    assert "no passing test matched" in result.stderr


def test_portable_smoke_requires_both_assets_and_a_live_boot(tmp_path: Path) -> None:
    env = readiness_environment(tmp_path)
    env.update(IROHA_INROU_PORTABLE_KERNEL_IMAGE="kernel", IROHA_INROU_PORTABLE_ROOTFS_IMAGE="root")
    (tmp_path / "kernel").touch()
    command = [sys.executable, str(GATE), "--portable-smoke"]
    missing = subprocess.run(
        command, cwd=tmp_path, env=env, capture_output=True, text=True, timeout=10,
    )
    assert missing.returncode == 1
    assert "IROHA_INROU_PORTABLE_ROOTFS_IMAGE" in missing.stderr
    (tmp_path / "root").touch()
    env["EMPTY_BOOT"] = "1"
    empty = subprocess.run(
        command, cwd=tmp_path, env=env, capture_output=True, text=True, timeout=10,
    )
    assert empty.returncode == 1
    assert "3 passed" in empty.stdout and "0 passed" in empty.stdout
    assert "expected passing tests" in empty.stderr


def test_config_fixture_gate_uses_the_consolidated_integration_target() -> None:
    source = RUNNER.read_text(encoding="utf-8")

    assert "--test iroha_config_integration -- fixtures::" in source
    assert "--test fixtures" not in source


def test_retired_allow_open_blockers_flag_is_rejected() -> None:
    result = subprocess.run(
        ["/bin/bash", str(RUNNER), "--allow-open-blockers"],
        cwd=ROOT,
        check=False,
        capture_output=True,
        text=True,
        timeout=10,
    )

    assert result.returncode == 2
    assert "ERROR: unknown option: --allow-open-blockers" in result.stderr
    assert "--allow-open-blockers" not in result.stderr.removeprefix(
        "ERROR: unknown option: --allow-open-blockers\n"
    )
    assert "ALLOW_OPEN_BLOCKERS" not in RUNNER.read_text(encoding="utf-8")


def test_focused_success_reports_only_the_local_profile(tmp_path: Path) -> None:
    out_dir = tmp_path / "report"
    (out_dir / "logs").mkdir(parents=True)
    retained = out_dir / "logs" / "operator.log"
    retained.write_text("retain", encoding="utf-8")
    env = readiness_environment(tmp_path)
    result = subprocess.run(
        [
            "/bin/bash",
            str(RUNNER),
            "--profile",
            "focused",
            "--out",
            "report",
            "--isolate-cargo-target",
            "--step-timeout-seconds",
            "0",
        ],
        cwd=tmp_path,
        env=env,
        check=False,
        capture_output=True,
        text=True,
        timeout=20,
    )

    assert result.returncode == 0, result.stderr
    assert retained.read_text(encoding="utf-8") == "retain"
    assert (out_dir / "cargo-target").is_dir()
    rows = (out_dir / "soracloud_production_readiness.tsv").read_text().splitlines()
    assert len(rows) > 10
    assert all(Path(row.split("\t")[-1]).is_file() for row in rows[1:])
    report = (out_dir / "soracloud_production_readiness.md").read_text(
        encoding="utf-8"
    )
    assert (
        "## Summary\n\n"
        "Local Soracloud/Inrou readiness profile `focused` passed.\n\n"
        "Native Linux/KVM four-peer qualification and public Taira cutover are "
        "separate evidence gates; this local runner does not execute or satisfy them."
    ) in report
    assert "All required Soracloud production readiness gates passed" not in report
    for gate in (
        "service grants, quota and restoration",
        "ordered writes and exact revision ingress",
        "CLI and SoraFS preseed interoperability",
        "rolling publication and readiness",
        "worker custody, lease disks and terminal usage",
    ):
        assert gate in report


@pytest.mark.parametrize("scan_result", ["0", "2", "127"])
def test_runtime_scan_rejects_matches_and_scan_errors(tmp_path: Path, scan_result: str) -> None:
    env = readiness_environment(tmp_path)
    env["SCAN_RESULT"] = scan_result
    result = subprocess.run(
        ["/bin/bash", str(RUNNER), "--out", "report", "--step-timeout-seconds", "0"],
        cwd=tmp_path, env=env, capture_output=True, text=True, timeout=30,
    )
    assert result.returncode == 1
    rows = (tmp_path / "report/soracloud_production_readiness.tsv").read_text()
    assert "runtime implementation hard cut\tfail(" in rows


def test_blocked_gate_always_exits_nonzero(tmp_path: Path) -> None:
    out_dir = tmp_path / "report"
    env = readiness_environment(tmp_path)
    result = subprocess.run(
        [
            "/bin/bash",
            str(RUNNER),
            "--profile",
            "full",
            "--out",
            str(out_dir),
            "--step-timeout-seconds",
            "0",
            "--skip-portable",
            "--skip-integration",
        ],
        cwd=ROOT,
        env=env,
        check=False,
        capture_output=True,
        text=True,
        timeout=20,
    )

    assert result.returncode == 1
    report = (out_dir / "soracloud_production_readiness.md").read_text(
        encoding="utf-8"
    )
    assert "production readiness is blocked by missing required gates" in report
    assert "### Open Blockers" in report
    assert "Allow open blockers" not in report


def test_full_runner_keeps_boot_and_live_network_results_separate(tmp_path: Path) -> None:
    env = readiness_environment(tmp_path)
    env.update(
        IROHA_INROU_PORTABLE_KERNEL_IMAGE="guest's kernel",
        IROHA_INROU_PORTABLE_ROOTFS_IMAGE="guest root",
        EMPTY_BOOT="1",
    )
    (tmp_path / "guest's kernel").touch()
    (tmp_path / "guest root").touch()
    (tmp_path / "observations.json").write_text("{}", encoding="utf-8")
    result = subprocess.run(
        [
            "/bin/bash", str(RUNNER), "--profile", "full", "--out", "report",
            "--no-prepare-portable-assets", "--observability-evidence", "observations.json",
            "--step-timeout-seconds", "0",
        ],
        cwd=tmp_path, env=env, capture_output=True, text=True, timeout=30,
    )
    assert result.returncode == 1
    rows = (tmp_path / "report/soracloud_production_readiness.tsv").read_text().splitlines()
    assert sum(row.startswith("multi-peer ") and "\tpass\t" in row for row in rows) == 4
    assert any(row.startswith("Linux worker launch and network isolation\tpass") for row in rows)
    logs = {row.split("\t")[0]: Path(row.split("\t")[-1]) for row in rows[1:]}
    boot = logs["portable inrou smoke"].read_text()
    assert "Disk checks passed" in boot and "expected passing tests" in boot
    evidence = logs["production observability evidence"].read_text()
    assert "evidence is incomplete" in evidence
    assert "failed to load" not in evidence


def test_full_runner_blocks_unsupported_host_before_guest_preparation(tmp_path: Path) -> None:
    env = readiness_environment(tmp_path)
    env["FIXTURE_OS"] = "Darwin"
    result = subprocess.run(
        [
            "/bin/bash", str(RUNNER), "--profile", "full", "--out", "report",
            "--no-prepare-portable-assets", "--skip-integration", "--step-timeout-seconds", "0",
        ],
        cwd=tmp_path, env=env, capture_output=True, text=True, timeout=30,
    )
    assert result.returncode == 1
    rows = (tmp_path / "report/soracloud_production_readiness.tsv").read_text()
    assert "Linux worker launch and network isolation\tskipped" in rows
    assert "portable inrou smoke\tblocked" in rows
    report = (tmp_path / "report/soracloud_production_readiness.md").read_text()
    assert "guest boot requires a Linux/KVM supervisor" in report
