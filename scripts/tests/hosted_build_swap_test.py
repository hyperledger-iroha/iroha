"""Exercise bounded hosted swap provisioning without privileged host mutations."""

from __future__ import annotations

import importlib.util
from pathlib import Path
import stat
import subprocess
from types import SimpleNamespace

import pytest

ROOT = Path(__file__).resolve().parents[2]
SPEC = importlib.util.spec_from_file_location("hosted_build_swap", ROOT / "ci/provision_hosted_build_swap.py")
assert SPEC and SPEC.loader
swap = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(swap)


def test_formal_lean_provisions_both_core_builds_before_cache_restore():
    """The MIR and conformance jobs each need capacity on their own hosted VM."""
    workflow = (ROOT / ".github/workflows/formal_lean.yml").read_text(encoding="utf-8")
    settings, jobs = workflow.split("\njobs:\n")
    assert '"ci/provision_hosted_build_swap.py"' in settings
    assert 'CARGO_BUILD_JOBS: "2"' in settings
    lean, conformance = jobs.split("\n  conformance:\n")
    for job, step in ((lean, "&reserve_core_capacity"), (conformance, "*reserve_core_capacity")):
        assert job.index("actions/checkout@") < job.index(step) < job.index("Swatinem/rust-cache@")
    reserve = lean.split("&reserve_core_capacity", 1)[1].split("\n      - ", 1)[0]
    assert "RUNNER_ENVIRONMENT: ${{ runner.environment }}" in reserve
    cleanup = reserve.index("sudo rm -rf --")
    assert reserve.index('test "$RUNNER_ENVIRONMENT" = github-hosted') < cleanup
    assert reserve.index('test "$RUNNER_OS" = Linux') < cleanup
    assert cleanup < reserve.index("python3 -I -S ci/provision_hosted_build_swap.py")


@pytest.fixture
def hosted(monkeypatch, tmp_path):
    monkeypatch.setattr(swap.sys, "platform", "linux")
    for key, value in {"GITHUB_ACTIONS": "true", "RUNNER_ENVIRONMENT": "github-hosted",
                       "RUNNER_OS": "Linux", "RUNNER_TEMP": str(tmp_path)}.items():
        monkeypatch.setenv(key, value)
    monkeypatch.setattr(swap.shutil, "disk_usage", lambda path: SimpleNamespace(
        free=swap.SWAP_BYTES + swap.BUILD_HEADROOM_BYTES))
    calls = []

    def run(arguments, *, check, stdout=None):
        assert check is True
        calls.append(arguments)
        if arguments[0] == "dd":
            assert stdout is not None
            # A sparse fixture verifies extent accounting; no host swap is enabled.
            stdout.truncate(swap.SWAP_BYTES)
        else:
            assert stdout is None
        return subprocess.CompletedProcess(arguments, 0)

    monkeypatch.setattr(swap.subprocess, "run", run)
    return tmp_path, calls, run


def test_adds_one_bounded_file_and_preserves_existing_swap(hosted):
    root, calls, _ = hosted
    existing = root / "existing-swap"
    existing.write_bytes(b"existing")
    path = swap.provision()
    assert swap.SWAP_BYTES == 16 * 1024**3
    assert swap.BUILD_HEADROOM_BYTES == 24 * 1024**3
    assert path == root / "iroha-ci-build-swap/swapfile"
    assert stat.S_IMODE(path.stat().st_mode) == 0o600
    assert stat.S_IMODE(path.parent.stat().st_mode) == 0o700
    assert path.stat().st_size == swap.SWAP_BYTES
    assert existing.read_bytes() == b"existing"
    assert calls == [
        ["dd", "if=/dev/zero", "bs=1M", "count=16384", "conv=fsync", "status=none"],
        ["sudo", "-n", "chown", "0:0", "--", str(path)],
        ["sudo", "-n", "mkswap", "--", str(path)],
        ["sudo", "-n", "swapon", "--", str(path)],
        ["swapon", "--show", "--bytes"],
    ]
    with pytest.raises(FileExistsError):
        swap.provision()
    assert len(calls) == 5


@pytest.mark.parametrize("key,value", [("GITHUB_ACTIONS", "false"),
    ("RUNNER_ENVIRONMENT", "self-hosted"), ("RUNNER_OS", "Windows")])
def test_refuses_other_runner_environments(hosted, monkeypatch, key, value):
    root, calls, _ = hosted
    monkeypatch.setenv(key, value)
    with pytest.raises(RuntimeError, match="GitHub-hosted Linux"):
        swap.provision()
    assert not calls and not list(root.iterdir())


def test_refuses_non_linux_host(hosted, monkeypatch):
    root, calls, _ = hosted
    monkeypatch.setattr(swap.sys, "platform", "darwin")
    with pytest.raises(RuntimeError, match="GitHub-hosted Linux"):
        swap.provision()
    assert not calls and not list(root.iterdir())


@pytest.mark.parametrize("value", ["", "relative", "/definitely-missing-iroha-swap-parent"])
def test_refuses_invalid_temporary_directory(hosted, monkeypatch, value):
    _, calls, _ = hosted
    monkeypatch.setenv("RUNNER_TEMP", value)
    with pytest.raises(RuntimeError, match="temporary directory"):
        swap.provision()
    assert not calls


def test_refuses_insufficient_disk_before_allocation(hosted, monkeypatch):
    root, calls, _ = hosted
    monkeypatch.setattr(swap.shutil, "disk_usage", lambda path: SimpleNamespace(
        free=swap.SWAP_BYTES + swap.BUILD_HEADROOM_BYTES - 1))
    with pytest.raises(RuntimeError, match="build headroom"):
        swap.provision()
    assert not calls and not list(root.iterdir())


def test_rechecks_headroom_before_formatting_and_activation(hosted, monkeypatch):
    _, calls, _ = hosted
    free = iter([swap.SWAP_BYTES + swap.BUILD_HEADROOM_BYTES,
                 swap.BUILD_HEADROOM_BYTES - 1])
    monkeypatch.setattr(swap.shutil, "disk_usage", lambda path: SimpleNamespace(free=next(free)))
    with pytest.raises(RuntimeError, match="left insufficient build headroom"):
        swap.provision()
    assert len(calls) == 1 and calls[0][0] == "dd"


@pytest.mark.parametrize("entry", ["file", "directory", "symlink"])
def test_refuses_existing_output_without_touching_it(hosted, entry):
    root, calls, _ = hosted
    output = root / "iroha-ci-build-swap"
    sentinel = root / "sentinel"
    sentinel.write_bytes(b"retained")
    if entry == "file":
        output.write_bytes(b"retained")
    elif entry == "directory":
        output.mkdir()
    else:
        output.symlink_to(sentinel)
    with pytest.raises(FileExistsError):
        swap.provision()
    assert not calls and sentinel.read_bytes() == b"retained"


@pytest.mark.parametrize("failed", ["dd", "chown", "mkswap", "swapon"])
def test_provisioning_failure_stops_before_later_effects(hosted, monkeypatch, failed):
    _, calls, run = hosted

    def fail(arguments, **kwargs):
        if arguments[0] == failed or (arguments[0] == "sudo" and arguments[2] == failed):
            raise subprocess.CalledProcessError(23, arguments)
        return run(arguments, **kwargs)

    monkeypatch.setattr(swap.subprocess, "run", fail)
    with pytest.raises(subprocess.CalledProcessError) as error:
        swap.provision()
    assert error.value.returncode == 23
    assert len(calls) == ["dd", "chown", "mkswap", "swapon"].index(failed)


def test_short_write_never_formats_or_activates(hosted, monkeypatch):
    _, calls, _ = hosted

    def short(arguments, *, stdout, check):
        calls.append(arguments)
        stdout.truncate(swap.SWAP_BYTES - 1)

    monkeypatch.setattr(swap.subprocess, "run", short)
    with pytest.raises(RuntimeError, match="unexpected extent"):
        swap.provision()
    assert len(calls) == 1 and calls[0][0] == "dd"


def test_core_test_step_forwards_script_and_exit_status(tmp_path, monkeypatch):
    """Every Cargo command in a multi-command Actions step must succeed."""
    import os

    docker = tmp_path / "docker"
    docker.write_text(
        "#!/bin/sh\n"
        'test "$1 $2 $3" = "exec --interactive iroha-core-tests" || exit 101\n'
        'shift 3\nexec "$@"\n'
    )
    docker.chmod(0o700)
    monkeypatch.setenv("PATH", str(tmp_path) + os.pathsep + os.environ["PATH"])
    script = tmp_path / "step with spaces.sh"
    script.write_text("echo first\nfalse | true\necho last\n")
    result = subprocess.run(
        ["bash", str(ROOT / "ci/run_core_test_step.sh"), str(script)],
        capture_output=True, text=True,
    )
    assert result.returncode == 1
    assert result.stdout == "first\n"
