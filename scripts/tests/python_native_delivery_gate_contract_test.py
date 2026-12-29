"""Exercise the privacy gate's distribution inventory and source-pin dispatch.

These controls use distribution metadata and an inert interpreter harness.
They do not qualify a native build.
"""

from __future__ import annotations

import os
from pathlib import Path
import subprocess
import sys

import pytest
from native_bash_fixture import bash_executable


ROOT = Path(__file__).resolve().parents[2]
PRIVACY = ROOT / "ci/check_privacy_python_sdk.sh"
HARNESS = ROOT / "ci/privacy_sdk_cargo_lockfile_test.sh"
BASH = bash_executable()


def check_distributions(tmp_path, lock, names, *, include_sdk=False):
    """Run the production shell function without installing or importing a wheel."""
    site = tmp_path / "venv/site-packages"
    site.mkdir(parents=True)
    for name in names:
        metadata = site / f"{name}-1.dist-info/METADATA"
        metadata.parent.mkdir()
        metadata.write_text(f"Name: {name}\nVersion: 1\n")
    source = PRIVACY.read_text()
    start = source.index("assert_expected_venv_distributions() {")
    end = source.index("\nPY\n}", start) + len("\nPY\n}")
    command = source[start:end] + f"\nassert_expected_venv_distributions {int(include_sdk)}\n"
    # Git for Windows must receive the Python heredoc and its backslashes
    # as file contents, without an extra Windows command-line quoting pass.
    script = tmp_path / "check-distributions.sh"
    script.write_text(command, encoding="utf-8", newline="\n")
    return subprocess.run(
        [BASH, "-eu", script.as_posix()], capture_output=True, text=True, timeout=15,
        env=dict(os.environ, PYTHON_BIN=Path(sys.executable).as_posix(),
                 VENV_DIR=site.parent.as_posix(), REQUIREMENTS_LOCKFILE=lock.as_posix(),
                 BOOTSTRAP_VENV_DISTRIBUTIONS='["pip"]'),
    )


@pytest.mark.parametrize("include_sdk", [False, True])
def test_privacy_distribution_inventory_matches_the_platform_lock(tmp_path, include_sdk):
    lock = ROOT / "python/iroha_python/requirements-ci.lock"
    names = {line.split("==", 1)[0] for line in lock.read_text().splitlines()
             if line and line[0].isalnum()}
    if sys.platform != "win32":
        names.remove("colorama")
    if include_sdk:
        names.update(("iroha_native", "iroha_python", "iroha_norito", "iroha_torii_client"))
    result = check_distributions(tmp_path, lock, names | {"pip"}, include_sdk=include_sdk)
    assert result.returncode == 0, result.stderr


@pytest.mark.parametrize("missing", ["iroha-norito", "iroha-torii-client"])
def test_privacy_distribution_inventory_rejects_missing_sdk_dependencies(tmp_path, missing):
    lock = tmp_path / "requirements.lock"
    lock.write_text("wheel==1\n")
    names = {"pip", "wheel", "iroha-native", "iroha-python", "iroha-norito", "iroha-torii-client"}
    result = check_distributions(tmp_path, lock, names - {missing}, include_sdk=True)
    assert result.returncode != 0
    assert f"missing=['{missing}']" in result.stderr


def test_privacy_distribution_inventory_keeps_continued_hashes_out_of_argv(tmp_path, monkeypatch):
    """Exercise pip-compile continuations without a multiline Windows command argument."""
    lock = tmp_path / "hashed requirements.lock"
    lock.write_text(
        'wheel==1 \\\n'
        f'    --hash=sha256:{"a" * 64} \\\n'
        f'    --hash=sha256:{"b" * 64}\n'
        'colorama==0.4.6 ; sys_platform == "win32" \\\n'
        f'    --hash=sha256:{"c" * 64}\n',
        encoding="utf-8",
        newline="\r\n",
    )
    run = subprocess.run

    def run_single_line_arguments(args, **kwargs):
        assert all("\n" not in arg and "\r" not in arg for arg in args)
        return run(args, **kwargs)

    monkeypatch.setattr(subprocess, "run", run_single_line_arguments)
    names = ["pip", "wheel"]
    if sys.platform == "win32":
        names.append("colorama")
    result = check_distributions(tmp_path, lock, names)
    assert result.returncode == 0, result.stderr


def test_privacy_distribution_inventory_rejects_wrong_platform_set(tmp_path):
    lock = tmp_path / "requirements.lock"
    lock.write_text('wheel==1\ncolorama==0.4.6 ; sys_platform == "win32"\n')
    names = ["pip", "wheel"]
    if sys.platform != "win32":
        names.append("colorama")
    result = check_distributions(tmp_path, lock, names)
    assert result.returncode != 0
    field = "missing" if sys.platform == "win32" else "extra"
    assert f"{field}=['colorama']" in result.stderr


@pytest.mark.parametrize("marker", ['python_version >= "3.12"', 'sys_platform == "win32" or extra == "x"'])
def test_privacy_distribution_inventory_rejects_unsupported_markers(tmp_path, marker):
    lock = tmp_path / "requirements.lock"
    lock.write_text(f"wheel==1\ncolorama==0.4.6 ; {marker}\n")
    result = check_distributions(tmp_path, lock, ["pip", "wheel", "colorama"])
    assert result.returncode != 0
    assert "unsupported requirement or environment marker" in result.stderr


@pytest.mark.parametrize("mutation", [
    None, "verify_installed_wheel", "preflight_private_wheel", "SOURCE_BEFORE_PIN", "extra",
])
def test_privacy_isolated_wheel_and_source_pin_calls(tmp_path, mutation):
    source = PRIVACY.read_text()
    extra = '"${VENV_DIR}/bin/python" -I -B \\\n  unexpected.py\n'
    if mutation:
        if mutation != "extra":
            marker = mutation + ('="$(' if mutation == "SOURCE_BEFORE_PIN" else "() {")
            position = source.index(marker)
            source = source[:position] + source[position:].replace(' -I -B', ' -B', 1)
        # Keep the aggregate count unchanged when removing a required flag.
        source += extra
    guard = tmp_path / "guard.sh"
    guard.write_text(source)
    harness = HARNESS.read_text()
    start = harness.index('"${TEST_PYTHON}" -I - "${PYTHON_GUARD_PATH}"')
    end = harness.index("\nPY\n", start) + len("\nPY\n")
    script = tmp_path / "check.sh"
    script.write_text("set -euo pipefail\n" + harness[start:end], newline="\n")
    result = subprocess.run(
        [BASH, str(script)],
        env=dict(os.environ, PYTHON_GUARD_PATH=guard.as_posix(), TEST_PYTHON=sys.executable),
        capture_output=True, text=True, check=False,
    )
    if mutation is None:
        assert result.returncode == 0, result.stderr
    else:
        assert result.returncode != 0
        assert "privacy Python" in result.stderr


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
    build = runner.index("-m maturin build")
    for owner in owners[1:]:
        assert runner.index(owner) < build
    control = runner[runner.index("# These are file/admission controls only;"):runner.index('NATIVE_WHEELS=')]
    assert "if [[" not in control and "FAKE_SOURCE" not in control
    assert 'assert_build_source_unchanged' in control
