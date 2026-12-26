"""Tests for scripts/run_localnet_throughput.sh with a stand-in for Cargo."""

import os
import stat
import subprocess
from pathlib import Path

import pytest

SCRIPT = Path(__file__).resolve().parents[1] / "run_localnet_throughput.sh"
METRICS = "localnet throughput metrics: peers=7, submitted_tps=900.00, committed_tps=812.50"

# Records every call. `build` writes the daemon of the selected profile unless told not to;
# `test` prints what FAKE_TEST_OUTPUT holds and exits with FAKE_TEST_EXIT.
CARGO = """#!/bin/bash
echo "$*|daemon=${TEST_NETWORK_BIN_IROHAD:-}|network=${IROHA_TEST_REQUIRE_NETWORK:-}" >> "$FAKE_CALLS"
profile=debug
for arg in "$@"; do [[ "$arg" == --release ]] && profile=release; done
if [[ "$1" == build ]]; then
  [[ "${FAKE_BUILD:-write}" == fail ]] && exit 101
  [[ "${FAKE_BUILD:-write}" == none ]] && exit 0
  output="$CARGO_TARGET_DIR/${CARGO_BUILD_TARGET:+$CARGO_BUILD_TARGET/}$profile"
  mkdir -p "$output"
  echo built > "$output/iroha3d"
  exit 0
fi
[[ -n "${FAKE_TEST_OUTPUT:-}" ]] && echo "$FAKE_TEST_OUTPUT" >&2
exit "${FAKE_TEST_EXIT:-0}"
"""


@pytest.fixture
def run(tmp_path):
    binaries = tmp_path / "bin"
    binaries.mkdir()
    cargo = binaries / "cargo"
    cargo.write_text(CARGO, encoding="utf-8")
    cargo.chmod(cargo.stat().st_mode | stat.S_IXUSR)
    target = tmp_path / "target"

    def invoke(*args, **env):
        calls = tmp_path / "calls"
        calls.unlink(missing_ok=True)
        ambient = {name: value for name, value in os.environ.items()
                   if not name.startswith(("IROHA_", "TEST_NETWORK_", "CARGO"))}
        result = subprocess.run(
            ["bash", str(SCRIPT), "--target-dir", str(target),
             "--artifact-dir", str(tmp_path / "artifacts"), *args],
            env={**ambient, "PATH": f"{binaries}{os.pathsep}{os.environ['PATH']}",
                 "FAKE_CALLS": str(calls), "FAKE_TEST_OUTPUT": METRICS, **env},
            capture_output=True, text=True, check=False)
        return result, calls.read_text(encoding="utf-8").splitlines() if calls.exists() else []

    invoke.target = target
    return invoke


@pytest.mark.parametrize("args, profile", [((), "debug"), (("--release",), "release")])
def test_measures_the_daemon_built_in_the_selected_profile(run, args, profile):
    for other in ("debug", "release"):
        (run.target / other).mkdir(parents=True)
        (run.target / other / "iroha3d").write_text("stale", encoding="utf-8")
    result, calls = run(*args)

    assert result.returncode == 0, result.stderr
    build, test = calls
    daemon = run.target / profile / "iroha3d"
    assert build.startswith("build --locked -p irohad --bin iroha3d")
    assert ("--release" in build) == ("--release" in test) == (profile == "release")
    assert test.endswith(f"|daemon={daemon}|network=1")
    assert daemon.read_text(encoding="utf-8") == "built\n"
    assert "Measured: peers=7, submitted_tps=900.00, committed_tps=812.50" in result.stdout
    assert f"Daemon: {daemon} ({profile} profile, built from the current sources)" in result.stdout
    assert "nothing compares the measured rate with 10,000 transactions per second" in result.stdout


def test_measures_the_daemon_of_an_explicit_build_target(run):
    (run.target / "debug").mkdir(parents=True)
    (run.target / "debug/iroha3d").write_text("stale", encoding="utf-8")
    result, calls = run(CARGO_BUILD_TARGET="aarch64-apple-darwin")

    assert result.returncode == 0, result.stderr
    daemon = run.target / "aarch64-apple-darwin/debug/iroha3d"
    assert daemon.read_text(encoding="utf-8") == "built\n"
    assert calls[-1].endswith(f"|daemon={daemon}|network=1")


@pytest.mark.parametrize("build", ["fail", "none"])
def test_fails_without_a_daemon_of_the_selected_profile(run, build):
    (run.target / "debug").mkdir(parents=True)
    (run.target / "debug" / "iroha3d").write_text("stale", encoding="utf-8")
    result, calls = run("--release", FAKE_BUILD=build)

    assert result.returncode != 0
    assert len(calls) == 1 and calls[0].startswith("build ")
    assert "Measured:" not in result.stdout


def test_caller_daemon_is_reported_as_unchecked(run, tmp_path):
    daemon = tmp_path / "chosen"
    daemon.write_text("mine", encoding="utf-8")
    result, calls = run("--release", TEST_NETWORK_BIN_IROHAD=str(daemon))

    assert result.returncode == 0, result.stderr
    assert len(calls) == 1 and calls[0].endswith(f"|daemon={daemon}|network=1")
    assert "chosen by the caller; its profile and sources were not checked" in result.stdout

    result, calls = run(TEST_NETWORK_BIN_IROHAD=str(tmp_path / "absent"))
    assert result.returncode == 1 and calls == []
    assert "No daemon to measure" in result.stderr


def test_extra_environment_cannot_change_the_daemon_or_waive_the_network(run):
    result, calls = run("--env", "IROHA_TEST_REQUIRE_NETWORK=0", "--env", "TEST_NETWORK_BIN_IROHAD=/other")

    assert result.returncode == 0, result.stderr
    assert calls[1].endswith(f"|daemon={run.target / 'debug' / 'iroha3d'}|network=1")


def test_a_run_that_measured_nothing_fails(run):
    result, _ = run(FAKE_TEST_OUTPUT="test result: ok. 0 passed; 0 failed")

    assert result.returncode == 1
    assert "Nothing was measured" in result.stderr


def test_a_failed_test_keeps_its_exit_code_and_shows_the_measurement(run):
    result, _ = run(FAKE_TEST_EXIT="101")

    assert result.returncode == 101
    assert "Measured: peers=7" in result.stdout
    assert "Test exit code: 101" in result.stdout


def test_measured_line_is_the_one_the_test_prints():
    source = SCRIPT.parents[1] / "integration_tests/tests/sumeragi_localnet_smoke.rs"
    assert '"localnet throughput metrics: peers={}' in source.read_text(encoding="utf-8")


@pytest.mark.parametrize("option", ["--no-skip-build", "--slo-backpressure-rate"])
def test_options_without_an_effect_are_refused(run, option):
    result, calls = run(option, "1")

    assert result.returncode == 2 and calls == []
