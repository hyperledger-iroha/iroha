"""Keep the native developer bundle gate distinct from cross-builds and local profiling."""

from pathlib import Path
import ctypes
import json
import os
import platform
import re
import shutil
import subprocess
import textwrap
from types import SimpleNamespace

import pytest


WORKFLOW = Path(__file__).resolve().parents[2] / ".github/workflows/devex_native.yml"


def _workflow() -> str:
    return WORKFLOW.read_text(encoding="utf-8")


def _preflight(workflow=WORKFLOW) -> str:
    source = workflow.read_text(encoding="utf-8").split("          python - <<'PY'\n", 1)[1]
    return textwrap.dedent(source.split("          PY\n", 1)[0])


def test_all_five_native_targets_run_real_owners_and_installed_release_smoke():
    workflow = _workflow()
    assert set(re.findall(r"^            target: (.+)$", workflow, re.MULTILINE)) == {
        "x86_64-unknown-linux-gnu", "aarch64-unknown-linux-gnu",
        "x86_64-apple-darwin", "aarch64-apple-darwin", "x86_64-pc-windows-msvc",
    }
    assert "workflow_dispatch:" in workflow
    assert "cancel-in-progress: false" in workflow
    assert "persist-credentials: false" in workflow
    assert 'test "$WORKFLOW_SHA" = "$source_sha"' in workflow
    commands = " ".join(workflow.split())
    assert "cargo test --locked --release -p iroha_fs -p iroha_managed_ipc -p iroha_wallet -p iroha_deploy -p iroha_contract_deploy --lib -- --test-threads=1" in commands
    assert "cargo test --locked --release -p musubi --lib -- --test-threads=1" in commands
    assert "cargo test --locked --release -p mochi-core -p mochi-ui --features mochi-ui/gui --lib --bins" in commands
    assert "cargo run --locked --release -p xtask --features dev-tools --bin xtask -- mochi-bundle --profile release" in commands
    assert "--matrix target/devex-native/matrix.json --smoke" in commands
    assert "cargo test --locked --release -p mochi-integration -- --test-threads=1" in commands
    assert "python scripts/devex_native.py standalone" in commands
    assert "python scripts/devex_native.py install" in commands
    assert commands.count("publication_smoke::tests::installed_package_publication_with_storage ") == 2
    exact = [line for line in workflow.splitlines() if "--exact --ignored " in line]
    assert len(exact) == 13
    assert all("python scripts/devex_native.py test cargo test --locked --release" in line for line in exact)
    assert 'changes="$(git status --porcelain=v1 --untracked-files=all)"' in workflow
    assert "installed_private_root_lifecycle_and_listener_isolation -- --exact --ignored --test-threads=1" in commands
    assert "managed::runtime::handoff_tests::installed_interrupted_first_dispatch_reopens_the_same_four_validators -- --exact --ignored --test-threads=1 --nocapture" in commands
    assert "installed_parent_attachment_private_contracts_and_payload_isolation -- --exact --ignored --test-threads=1" in commands
    assert "import sys; assert sys.version_info >= (3, 10)" in commands
    assert "openssl version" not in commands
    assert "import ssl" not in commands
    assert "--profile local-release" not in workflow
    assert not re.search(r"continue-on-error|allow_failure|cargo.*--target", workflow)
    assert all(len(pin) == 40 for pin in re.findall(r"uses: [^@\n]+@([^\s]+)", workflow))


def test_standalone_private_attachment_uses_its_own_packaged_runtime():
    workflow = _workflow()
    start = workflow.index("      - name: Exercise standalone Kagami installed flows")
    end = workflow.index("      - name: Build complete release bundle and exercise all deployment inputs")
    step = workflow[start:end]
    runtime = "${{ github.workspace }}/target/devex-kagami-native/kagami-${{ matrix.bundle_host }}-release/bin"
    # Both controllers must override the job's preselected Mochi runtime.
    assert f"IROHA_DEVEX_BUNDLE_BIN: {runtime}" in step
    assert f"IROHA_TEST_RUNTIME_DIRECTORY: {runtime}" in step
    assert "cargo test --locked --release -p iroha_deploy --lib managed::tests::attachment_installed::installed_parent_attachment_private_contracts_and_payload_isolation -- --exact --ignored --test-threads=1 --nocapture" in " ".join(step.split())


def test_real_desktop_walkthrough_uses_extracted_native_runtime_and_retains_only_public_screens():
    workflow = _workflow()
    extracted = workflow.index("      - name: Extract the Mochi deliverable into a fresh installed directory")
    walkthrough = workflow.index("      - name: Exercise real Mochi desktop actions against the extracted runtime")
    private = workflow.index("      - name: Exercise native private validators, persistence and listener isolation")
    assert extracted < walkthrough < private
    step = workflow[walkthrough:private]
    assert 'export MOCHI_PREVIEW_RUNTIME="$IROHA_DEVEX_BUNDLE_BIN"' in step
    assert "unset MOCHI_PREVIEW_STARTUP_TIMEOUT_SECS" in step
    assert "MOCHI_PREVIEW_STARTUP_TIMEOUT_SECS=" not in workflow
    assert "MOCHI_PREVIEW_OUT: ${{ github.workspace }}/target/devex-native/mochi-preview" in step
    assert "cargo test --locked --release -p mochi-ui --features gui --bin mochi gui::preview_tests::live_walkthrough_with_a_real_generation -- --exact --ignored --test-threads=1 --nocapture" in " ".join(step.split())
    for case in ("live_mint_walkthrough", "design_previews"):
        assert f"gui::preview_tests::{case}_with_a_real_generation -- --exact --ignored" in step
    assert "set -euo pipefail" in step
    upload = workflow.split("      - name: Retain public bundle inventory and host report", 1)[1]
    assert "target/devex-native/mochi-preview/live/*.ppm" in upload
    assert "target/devex-native/mochi-preview/mint/*.ppm" in upload
    assert "target/devex-native/mochi-preview/*.ppm" in upload
    assert "MOCHI_LIVE_DIAGNOSTICS" not in upload
    assert "RUNNER_TEMP" not in upload


@pytest.mark.parametrize(
    "host,machine,ram_gib,disk_gib,passes",
    [
        ("x86_64-unknown-linux-gnu", "x86_64", 32, 100, True),
        ("aarch64-unknown-linux-gnu", "x86_64", 32, 100, False),
        ("x86_64-unknown-linux-gnu", "aarch64", 32, 100, False),
        ("x86_64-unknown-linux-gnu", "x86_64", 7, 100, False),
        ("x86_64-unknown-linux-gnu", "x86_64", 32, 14, False),
    ],
)
def test_preflight_refuses_cross_host_and_insufficient_resources_before_runtime_setup(
    monkeypatch, tmp_path, host, machine, ram_gib, disk_gib, passes
):
    monkeypatch.chdir(tmp_path)
    monkeypatch.setenv("EXPECTED_TARGET", "x86_64-unknown-linux-gnu")
    monkeypatch.setenv("BUNDLE_HOST", "linux-x86_64")
    monkeypatch.setenv("SOURCE_SHA", "1" * 40)
    environment = tmp_path / "runner-environment"
    monkeypatch.setenv("GITHUB_ENV", str(environment))
    monkeypatch.setattr(platform, "system", lambda: "Linux")
    monkeypatch.setattr(platform, "machine", lambda: machine)
    monkeypatch.setattr(subprocess, "check_output", lambda *a, **k: f"rustc 1.93.1\nhost: {host}\n")
    # Windows CPython has no sysconf. This fixture models the Linux preflight.
    monkeypatch.setattr(os, "sysconf", lambda name: 4096 if name == "SC_PAGE_SIZE" else ram_gib * 1024**3 // 4096, raising=False)
    disk = type("Disk", (), {"free": disk_gib * 1024**3})()
    monkeypatch.setattr(shutil, "disk_usage", lambda _: disk)
    script = compile(_preflight(), str(WORKFLOW), "exec")
    if passes:
        exec(script, {})
        assert "IROHA_TEST_RUNTIME_DIRECTORY=" in environment.read_text(encoding="utf-8")
        assert "IROHA_DEVEX_BUNDLE_BIN=" in environment.read_text(encoding="utf-8")
    else:
        with pytest.raises(SystemExit):
            exec(script, {})
        assert not environment.exists()
    report = json.loads((tmp_path / "target/devex-native/host.json").read_text(encoding="utf-8"))
    assert report["source_sha"] == "1" * 40
    assert report["host"] == host
    assert report["profile"] == "release"
    assert report["reference_latency_qualified"] is False


@pytest.mark.parametrize("workflow", [WORKFLOW, WORKFLOW.with_name("devex_renewal.yml")])
def test_windows_checkout_and_msvc_precede_the_native_bundle_build(workflow):
    source = workflow.read_text(encoding="utf-8")
    checkout = source.split("\njobs:", 1)[0]
    checks = 1 if workflow == WORKFLOW else 3
    assert source.count('changes="$(git status --porcelain)"\n          test -z "$changes"') == checks
    assert 'GIT_CONFIG_COUNT: "3"' in checkout
    for index, name in enumerate(("core.symlinks", "core.longpaths"), start=1):
        assert f"GIT_CONFIG_KEY_{index}: {name}" in checkout
        assert f'GIT_CONFIG_VALUE_{index}: "true"' in checkout
    assert "1.99.1-x86_64-pc-windows-msvc" in source
    assert source.index("toolchain: ${{ env.RUSTUP_TOOLCHAIN }}") < source.index(
        "python scripts/windows_native_consumers.py --check-host"
    ) < source.index("cargo run --locked --release")


@pytest.mark.parametrize("workflow", [WORKFLOW, WORKFLOW.with_name("devex_renewal.yml")])
@pytest.mark.parametrize("ram_gib,disk_gib", [(13, 50), (12, 50), (13, 49), (None, 50)])
def test_windows_resource_floor_and_runtime_selection(monkeypatch, tmp_path, workflow, ram_gib, disk_gib):
    monkeypatch.chdir(tmp_path)
    target = "x86_64-pc-windows-msvc"
    environment = tmp_path / "runner-environment"
    monkeypatch.setenv("EXPECTED_TARGET", target)
    monkeypatch.setenv("BUNDLE_HOST", "windows-x86_64")
    monkeypatch.setenv("SOURCE_SHA", "1" * 40)
    monkeypatch.setenv("GITHUB_ENV", str(environment))
    monkeypatch.setattr(platform, "system", lambda: "Windows")
    monkeypatch.setattr(platform, "machine", lambda: "AMD64")
    monkeypatch.setattr(subprocess, "check_output", lambda *args, **kwargs: f"host: {target}\n")
    monkeypatch.setattr(shutil, "disk_usage", lambda _: SimpleNamespace(free=disk_gib * 1024**3))

    def installed_memory(pointer):
        if ram_gib is None:
            return 0
        ctypes.cast(pointer, ctypes.POINTER(ctypes.c_ulonglong))[0] = ram_gib * 1024**2
        return 1

    def native_machine(_, process, native):
        ctypes.cast(native, ctypes.POINTER(ctypes.c_ushort))[0] = 0x8664
        return 1

    kernel = SimpleNamespace(GetPhysicallyInstalledSystemMemory=installed_memory, IsWow64Process2=native_machine)
    monkeypatch.setattr(ctypes, "windll", SimpleNamespace(kernel32=kernel), raising=False)
    script = compile(_preflight(workflow), str(workflow), "exec")
    if ram_gib is None or ram_gib < 13 or disk_gib < 50:
        with pytest.raises(SystemExit, match="measure installed Windows memory|13 GiB"):
            exec(script, {})
        assert not environment.exists()
    else:
        exec(script, {})
        if workflow == WORKFLOW:
            runtime = tmp_path / "target/devex-native/mochi-windows-x86_64-release/bin"
            assert environment.read_text(encoding="utf-8").splitlines() == [
                f"IROHA_DEVEX_BUNDLE_BIN={runtime}", f"IROHA_TEST_RUNTIME_DIRECTORY={runtime}",
            ]
        else:
            assert environment.read_text(encoding="utf-8").splitlines() == ["BUNDLE_HOST=windows-x86_64"]


@pytest.mark.parametrize("arch,machine", [("aarch64", "arm64"), ("x86_64", "x86_64")])
def test_macos_native_preflight_selects_the_only_packaged_app_runtime(
    monkeypatch, tmp_path, arch, machine
):
    monkeypatch.chdir(tmp_path)
    target = arch + "-apple-darwin"
    monkeypatch.setenv("EXPECTED_TARGET", target)
    monkeypatch.setenv("BUNDLE_HOST", "macos-" + arch)
    monkeypatch.setenv("SOURCE_SHA", "1" * 40)
    environment = tmp_path / "runner-environment"
    monkeypatch.setenv("GITHUB_ENV", str(environment))
    monkeypatch.setattr(platform, "system", lambda: "Darwin")
    monkeypatch.setattr(platform, "machine", lambda: machine)
    def check_output(args, **kwargs):
        if args[0] == "sysctl":
            return str(32 * 1024**3) if args[-1] == "hw.memsize" else "0"
        return f"rustc 1.93.1\nhost: {target}\n"

    monkeypatch.setattr(subprocess, "check_output", check_output)
    monkeypatch.setattr(shutil, "disk_usage", lambda _: type("Disk", (), {"free": 100 * 1024**3})())
    exec(compile(_preflight(), str(WORKFLOW), "exec"), {})
    expected = (tmp_path / "target/devex-native" / ("mochi-macos-" + arch + "-release")
                / "Mochi.app/Contents/MacOS")
    assert environment.read_text(encoding="utf-8").splitlines() == [
        "IROHA_DEVEX_BUNDLE_BIN=" + str(expected),
        "IROHA_TEST_RUNTIME_DIRECTORY=" + str(expected),
    ]


@pytest.mark.parametrize("system", ["Darwin", "Windows"])
def test_translated_x86_runners_do_not_qualify(monkeypatch, tmp_path, system):
    monkeypatch.chdir(tmp_path)
    target = "x86_64-apple-darwin" if system == "Darwin" else "x86_64-pc-windows-msvc"
    monkeypatch.setenv("EXPECTED_TARGET", target)
    monkeypatch.setenv("BUNDLE_HOST", "macos-x86_64" if system == "Darwin" else "windows-x86_64")
    monkeypatch.setattr(platform, "system", lambda: system)
    monkeypatch.setattr(platform, "machine", lambda: "x86_64")
    monkeypatch.setattr(subprocess, "check_output", lambda args, **kwargs:
        "1" if args[0] == "sysctl" else f"host: {target}\n")

    def translated(_, process, native):
        ctypes.cast(process, ctypes.POINTER(ctypes.c_ushort))[0] = 0x8664
        ctypes.cast(native, ctypes.POINTER(ctypes.c_ushort))[0] = 0xAA64
        return 1

    kernel = SimpleNamespace(IsWow64Process2=translated)
    monkeypatch.setattr(ctypes, "windll", SimpleNamespace(kernel32=kernel), raising=False)
    with pytest.raises(SystemExit, match="cannot qualify"):
        exec(compile(_preflight(), str(WORKFLOW), "exec"), {})
