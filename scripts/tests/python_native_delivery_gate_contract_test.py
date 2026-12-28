"""Actual maintained source-pin dispatch controls; no build/native evidence.

The privacy corridor already has an explicitly inert interpreter harness. These
controls exercise that added command only; its sentinel is deliberately not a
production source identity or ABI claim.
"""

from __future__ import annotations

import os
from pathlib import Path
import subprocess

import pytest
from native_bash_fixture import bash_executable


ROOT = Path(__file__).resolve().parents[2]
PRIVACY = ROOT / "ci/check_privacy_python_sdk.sh"
HARNESS = ROOT / "ci/privacy_sdk_cargo_lockfile_test.sh"
BASH = bash_executable()


def dispatch_script() -> str:
    source = HARNESS.read_text()
    start = source.index("  '# BEGIN explicitly inert source-pin dispatch control.'")
    end = source.index("  '# END explicitly inert source-pin dispatch control.'", start)
    lines = source[start:end].splitlines()
    assert all(line.startswith("  '") and line.endswith("' " + chr(92)) for line in lines)
    return "\n".join(line[3:-3] for line in lines) + "\n"


@pytest.fixture
def inert_dispatch(tmp_path):
    helper = tmp_path / "ci/python_native_source_delivery.py"
    helper.parent.mkdir()
    helper.write_bytes((ROOT / "ci/python_native_source_delivery.py").read_bytes())
    venv = tmp_path / "venv"
    interpreter = venv / "bin/python"
    interpreter.parent.mkdir(parents=True)
    interpreter.write_text("#!/bin/bash\nset -euo pipefail\npython_invocation_kind=source-pin\n" + dispatch_script(), newline="\n")
    interpreter.chmod(0o700)
    environment = dict(os.environ, PRIVACY_PYTHON_SDK_ROOT=tmp_path.as_posix())
    return tmp_path, helper, venv, interpreter, environment


def run_dispatch(fixture, args, *, phase=None):
    root, helper, venv, interpreter, environment = fixture
    if phase:
        environment = dict(environment, FAKE_SOURCE_PIN_REFUSE_PHASE=phase)
    return subprocess.run([BASH, interpreter.as_posix(), "-I", "-B", helper.as_posix(), *args],
                          capture_output=True, text=True, timeout=10, env=environment)


def test_inert_pin_and_revalidation_have_exact_command_binding_and_no_provenance_claim(inert_dispatch):
    root = inert_dispatch[0].as_posix()
    result = run_dispatch(inert_dispatch, ["pin", "--root", root])
    assert result.returncode == 0, result.stderr
    assert result.stdout == "unqualified-source-pin-dispatch-control\n"
    assert "head_commit" not in result.stdout and "source_tree_clean" not in result.stdout
    result = run_dispatch(inert_dispatch, ["assert-pin", "--root", root, "--source-pin", result.stdout.rstrip()])
    assert result.returncode == 0, result.stderr
    assert not result.stdout


@pytest.mark.parametrize("mutation", ["root", "flag", "extra", "absent", "mode", "pin-binding"])
def test_inert_dispatch_refuses_unsupported_command_before_any_real_owner_execution(inert_dispatch, mutation):
    root = inert_dispatch[0].as_posix()
    args = ["assert-pin", "--root", root, "--source-pin", "unqualified-source-pin-dispatch-control"]
    if mutation == "root": args[2] += "/different"
    elif mutation == "flag": args[1] = "--other-root"
    elif mutation == "extra": args += ["--extra"]
    elif mutation == "absent": args = args[:-2]
    elif mutation == "mode": args[0] = "promote"
    else: args[-1] = '{"head_commit":"synthetic identity is forbidden"}'
    result = run_dispatch(inert_dispatch, args)
    assert result.returncode == 119
    assert not result.stdout


def test_actual_privacy_before_build_refusal_stops_before_original_maturin_dispatch(inert_dispatch):
    root, helper, venv, interpreter, environment = inert_dispatch
    source = PRIVACY.read_text()
    start = source.index('SOURCE_BEFORE_PIN="$(')
    end = source.index('cd "${ROOT_DIR}/python/iroha_native"', start)
    command = source[start:end] + '\nprintf dispatched > "$ROOT_DIR/builder-marker"\n'
    result = subprocess.run([BASH, "-eu", "-c", command], capture_output=True, text=True, timeout=10,
                            env=dict(environment, ROOT_DIR=root.as_posix(), SCRIPT_DIR=helper.parent.as_posix(),
                                     VENV_DIR=venv.as_posix(), FAKE_SOURCE_PIN_REFUSE_PHASE="pin"))
    assert result.returncode == 119
    assert "inert before-build source-pin refusal" in result.stderr
    assert not (root / "builder-marker").exists()


def test_actual_privacy_input_revalidation_returns_failure_for_original_source_refusal(inert_dispatch):
    root, helper, venv, interpreter, environment = inert_dispatch
    source = PRIVACY.read_text()
    start = source.index('  if [[ -n "${SOURCE_BEFORE_PIN}" ]]; then')
    end = source.index("  fi", start) + len("  fi")
    command = "status=0\n" + source[start:end] + "\nexit \"$status\"\n"
    result = subprocess.run([BASH, "-eu", "-c", command], capture_output=True, text=True, timeout=10,
                            env=dict(environment, ROOT_DIR=root.as_posix(), SCRIPT_DIR=helper.parent.as_posix(),
                                     VENV_DIR=venv.as_posix(), SOURCE_BEFORE_PIN="unqualified-source-pin-dispatch-control",
                                     FAKE_SOURCE_PIN_REFUSE_PHASE="assert-pin"))
    assert result.returncode == 1
    assert "inert original-source-pin revalidation refusal" in result.stderr


def test_production_pin_is_unconditional_and_original_privacy_transcript_assertions_are_retained():
    source = PRIVACY.read_text()
    start = source.index('SOURCE_BEFORE_PIN="$(')
    end = source.index('cd "${ROOT_DIR}/python/iroha_native"', start)
    capture = source[start:end]
    assert "TEST_MODE" not in capture and "FAKE_SOURCE" not in capture
    assert '"${SCRIPT_DIR}/python_native_source_delivery.py" pin --root "${ROOT_DIR}"' in capture
    assert source.count('SOURCE_BEFORE_PIN="$(') == 1
    harness = HARNESS.read_text()
    assert '"${PROVISION_HELPER_ROOT}/python_native_source_delivery.py"' in harness
    for assertion in (
        "Python SDK gate call inventory/order drifted", "Maturin Python transcript drifted",
        "pure SDK offline wheel build transcript drifted", "pure SDK preflight transcript drifted",
        "private wheel installation transcript drifted", "installed wheel verification transcript drifted",
        "native ABI record transcript drifted", "native ABI verification transcript drifted",
        "installed-package pytest transcript drifted",
    ):
        assert assertion in harness
    assert "source-pin dispatch did not bracket compilation and final cleanup" in harness
    assert "source-pin revalidation omitted original phase" in harness


def test_new_delivery_owners_trigger_both_real_gates_and_controls_precede_native_build():
    owners = ("ci/python_native_source_delivery.py", "scripts/tests/python_native_source_delivery_test.py",
              "scripts/tests/python_source_owner_admission_test.py", "scripts/tests/python_native_delivery_gate_contract_test.py")
    for name in ("sorafs-orchestrator-sdk.yml", "pr_privacy_sdk_guard.yml"):
        workflow = (ROOT / ".github/workflows" / name).read_text()
        paths = workflow.split("paths:", 1)[1].split("workflow_dispatch:", 1)[0]
        for owner in owners:
            assert f'- "{owner}"' in paths
    runner = (ROOT / "ci/check_sorafs_python_native_sdk.sh").read_text()
    build = runner.index('"${MATURIN_BIN}" build')
    for owner in owners[1:]:
        assert runner.index(owner) < build
    control = runner[runner.index("# These are file/admission controls only;"):runner.index('NATIVE_WHEELS=')]
    assert "if [[" not in control and "FAKE_SOURCE" not in control
    assert 'assert_build_source_unchanged' in control


@pytest.mark.parametrize("gate", ("check_privacy_python_sdk.sh", "check_sorafs_python_native_sdk.sh"))
@pytest.mark.parametrize("binary", ("current", "missing", "stale", "probe_error", "build_error"))
def test_maturin_dispatch_requires_the_pinned_venv_binary(tmp_path, gate, binary):
    """The Maturin module launcher can select a different Python installation."""
    venv = tmp_path / "local venv"
    scripts = venv / "bin"
    scripts.mkdir(parents=True)
    # An inert command records dispatch only. It cannot produce a wheel.
    if binary != "missing":
        version = "1.14.0" if binary == "stale" else "1.15.0"
        status = 1 if binary == "probe_error" else 0
        build_status = 31 if binary == "build_error" else 0
        tool = scripts / "maturin"
        tool.write_text(
            "#!/usr/bin/env bash\nset -eu\n"
            f'if [[ "$1" == --version ]]; then echo "maturin {version}"; exit {status}; fi\n'
            'printf "%s\\n" "$0" "${IROHA_PYTHON_SKIP_RUNTIME_LINK:-unset}" "$@" > "$ROOT_DIR/invoked"\n'
            f'exit {build_status}\n',
            newline="\n",
        )
        tool.chmod(0o700)
    source = (ROOT / "ci" / gate).read_text()
    assert "-m maturin build" not in source
    start = source.index("MATURIN_BIN=")
    guard = source[start:source.index("\nfi\n", start) + 4]
    if gate == "check_privacy_python_sdk.sh":
        guard += next(line for line in source.splitlines()
                      if line.startswith("export IROHA_PYTHON_SKIP_RUNTIME_LINK=")) + "\n"
        start = source.index('"${MATURIN_BIN}" build')
        build = source[start:source.index("\nif ! printf", start)]
    else:
        start = source.index("\nfi\n", start) + 4
        build = source[start:source.index("\nassert_build_source_unchanged", start)]
    result = subprocess.run(
        [BASH, "-euo", "pipefail", "-c",
         'unset IROHA_PYTHON_SKIP_RUNTIME_LINK\ncapture_python() { "$@" | tr -d "\\r"; }\n' + guard + build],
        env=dict(os.environ, ROOT_DIR=tmp_path.as_posix(), VENV_DIR=venv.as_posix(),
                 VENV_SCRIPTS=scripts.as_posix(), NATIVE_HELPER_SUFFIX="", MATURIN_VERSION="1.15.0",
                 PRIVATE_CARGO_TARGET_DIR="target", PRIVATE_WHEEL_DIR="wheels", NATIVE_WHEELS="wheels"),
        capture_output=True, text=True, timeout=10,
    )
    marker = tmp_path / "invoked"
    if binary in ("current", "build_error"):
        assert result.returncode == build_status, result.stderr
        args = ["build", "--release", "--locked"]
        if gate == "check_privacy_python_sdk.sh":
            args.extend(["--offline", "--jobs", "1", "--target-dir", "target"])
        assert marker.read_text().splitlines() == [
            (scripts / "maturin").as_posix(), "1", *args, "--out", "wheels",
        ]
    else:
        assert result.returncode != 0
        assert "pinned Maturin executable" in result.stderr
        assert not marker.exists()


@pytest.mark.parametrize("include_sdk", (False, True))
@pytest.mark.parametrize("mutation", (
    "exact", "missing-active", "inactive-extra", "duplicate", "wrong-version",
    "extra", "invalid-marker", "missing-sdk",
))
def test_distribution_inventory_evaluates_the_full_lock(tmp_path, include_sdk, mutation):
    """Exercise the real inventory checker against inert installed metadata."""
    import re
    import sys

    # Exercise both SDK ownership phases. Before installation an SDK wheel
    # is unexpected, and afterwards both owners must be present.
    source = PRIVACY.read_text()
    check = source.split("assert_expected_venv_distributions() {", 1)[1]
    body = check.split("<<'PY'\n", 1)[1].split("\nPY\n", 1)[0]
    lock = (ROOT / "python/iroha_python/requirements-ci.lock").read_text()
    assert 'colorama==0.4.6 ; sys_platform == "win32"' in lock
    active = 'sys_platform != "never" and python_version >= "3.0"'
    inactive = 'sys_platform == "never"'
    pins = [("active-package", active), ("inactive-package", inactive)]
    if mutation == "invalid-marker":
        pins.append(("bad-marker", 'invalid_platform == "unknown"'))
    for name, marker in pins:
        lock += f'\n{name}==1.0 ; {marker} --hash=sha256:{"0" * 64}\n'
    lockfile = tmp_path / "requirements.lock"
    lockfile.write_text(lock)
    expected = dict(re.findall(r"(?m)^([A-Za-z0-9_.-]+)==([0-9.]+)", lock))
    expected.pop("inactive-package")
    if sys.platform != "win32":
        expected.pop("colorama")
    if include_sdk:
        expected.update({"iroha-native": "0.0.1", "iroha-python": "0.0.1"})
    if mutation == "missing-active":
        expected.pop("active-package")
    if mutation == "inactive-extra":
        expected["inactive-package"] = "1.0"
    if mutation == "duplicate":
        expected["Active_Package"] = "1.0"
    if mutation == "wrong-version":
        expected["active-package"] = "1.1"
    if mutation == "extra":
        expected["rogue"] = "1"
    if mutation == "missing-sdk":
        if include_sdk:
            expected.pop("iroha-native")
        else:
            expected["iroha-native"] = "0.0.1"
    for index, (name, version) in enumerate(expected.items()):
        package = tmp_path / "site-packages" / f"row{index}-1.dist-info"
        package.mkdir(parents=True)
        (package / "METADATA").write_text(
            f"Metadata-Version: 2.1\nName: {name}\nVersion: {version}\n\n"
        )
    result = subprocess.run(
        [sys.executable, "-I", "-B", "-", str(tmp_path), str(lockfile), "[]", str(int(include_sdk))],
        input=body, text=True, capture_output=True, timeout=30,
    )
    if mutation == "exact":
        assert result.returncode == 0, result.stderr
    else:
        assert result.returncode != 0, mutation
        assert {
            "missing-active": "missing=['active-package']",
            "inactive-extra": "extra=['inactive-package']",
            "duplicate": "duplicate distributions",
            "wrong-version": "version mismatch",
            "extra": "extra=['rogue']",
            "invalid-marker": "invalid locked requirement",
            "missing-sdk": ("missing" if include_sdk else "extra") + "=['iroha-native']",
        }[mutation] in result.stderr, result.stderr
