"""Actual maintained source-pin dispatch controls; no build/native evidence.

The privacy corridor already has an explicitly inert interpreter harness. These
controls exercise that added command only; its sentinel is deliberately not a
production source identity or ABI claim.
"""

from __future__ import annotations

import os
from pathlib import Path
import re
import shlex
import subprocess
import tomllib

import pytest
from native_bash_fixture import bash_executable


ROOT = Path(__file__).resolve().parents[2]
PRIVACY = ROOT / "ci/check_privacy_python_sdk.sh"
HARNESS = ROOT / "ci/privacy_sdk_cargo_lockfile_test.sh"
BASH = bash_executable()
WRAPPER = ROOT / "ci/privacy_sdk_cargo_wrapper.sh"


def shell_function(source: str, name: str) -> str:
    start = source.index(f"{name}() {{\n")
    end = source.index("\n}\n", start) + 3
    return source[start:end]


def run_inert_shell(command: str, **environment):
    # Isolated shell predicates only: no Cargo, Python interpreter or native probe
    # is dispatched, and their sentinel identities are not build evidence.
    return subprocess.run([BASH, "-eu", "-c", command], capture_output=True,
                          text=True, timeout=10, env={"PATH": os.defpath, **environment})


@pytest.mark.parametrize("version, admitted", [("1.15.0", True), ("1.14.1", False),
                                               ("1.15.1", False), ("", False)])
def test_current_locked_maturin_version_is_required_by_both_production_gates(version, admitted):
    lock = (ROOT / "python/iroha_python/requirements-ci.lock").read_text()
    assert re.findall(r"^maturin==([^ ]+) ", lock, re.MULTILINE) == ["1.15.0"]
    source = PRIVACY.read_text()
    start = source.index('if [[ "${MATURIN_VERSION}" !=')
    end = source.index("export IROHA_PRIVACY_AUTHENTICATED_MATURIN_VERSION", start)
    result = run_inert_shell(source[start:end] + "printf admitted", MATURIN_VERSION=version)
    assert (result.returncode == 0) is admitted, result.stderr
    assert result.stdout == ("admitted" if admitted else "")

    prefix = "IROHA_PRIVACY_AUTHENTICATED_"
    values = dict(RUST_TOOLCHAIN_SELECTOR="1.99.1-x86_64-unknown-linux-gnu",
                  CARGO_TARGET_DIR="/inert/target", CARGO_TARGET_DIRECTORY_STATE="inert-target",
                  CARGO_HOME="/inert/home", CARGO_HOME_DIRECTORY_STATE="inert-home",
                  PYO3_PYTHON="/inert/python", MATURIN_VERSION=version)
    environment = {prefix + key: value for key, value in values.items()}
    environment[prefix + "PYTHON_BUILD_POLICY"] = "v1|" + "|".join(values.values())
    environment.update(PYO3_PYTHON="/inert/python", IROHA_PYTHON_SKIP_RUNTIME_LINK="1")
    command = shell_function(WRAPPER.read_text(), "assert_authenticated_python_build_policy")
    result = run_inert_shell(command + "\nassert_authenticated_python_build_policy\nprintf admitted", **environment)
    assert (result.returncode == 0) is admitted, result.stderr
    assert result.stdout == ("admitted" if admitted else "")


@pytest.mark.parametrize("host", ["x86_64-unknown-linux-gnu", "aarch64-apple-darwin"])
@pytest.mark.parametrize("mutation", ["exact", "strip-missing", "strip-changed", "extra", "unauthenticated"])
def test_current_maturin_rustc_arguments_and_strip_policy_are_exact(host, mutation):
    project = tomllib.loads((ROOT / "python/iroha_native/pyproject.toml").read_text())
    strip_args = project["tool"]["maturin"]["rustc-args"]
    assert strip_args == ["-C", "strip=none"]
    link = "link-args=-Wl,-install_name,@rpath/iroha_native._crypto.abi3.so"
    rustc_args = list(strip_args)
    if mutation == "strip-missing": rustc_args = []
    elif mutation == "strip-changed": rustc_args[-1] = "strip=symbols"
    elif mutation == "extra": rustc_args += ["-C", "opt-level=0"]
    if host.endswith("darwin"): rustc_args += ["-C", link]
    arguments = ["rustc", "--jobs", "1", "--profile", "release", "--target-dir", "/inert/target",
                 "--message-format", "json-render-diagnostics", "--locked", "--offline",
                 "--manifest-path", "/inert/root/python/iroha_python/iroha_python_rs/Cargo.toml", "--lib"]
    cargo_limit = len(arguments)
    arguments += ["--", *rustc_args]
    setup = ("original_arguments=(" + shlex.join(arguments) + ")\n"
             f"argument_count={len(arguments)}\ncargo_argument_limit={cargo_limit}\n"
             "command_name=rustc\nAUTHENTICATED_COMMAND_NAME=rustc\n")
    environment = dict(IROHA_PRIVACY_AUTHENTICATED_PYTHON_BUILD_POLICY="inert-policy",
                       IROHA_PRIVACY_SDK_ROOT="/inert/root",
                       IROHA_PRIVACY_AUTHENTICATED_CARGO_TARGET_DIR="/inert/target",
                       IROHA_PRIVACY_AUTHENTICATED_RUST_TOOLCHAIN_SELECTOR="1.99.1-" + host,
                       IROHA_PRIVACY_AUTHENTICATED_MATURIN_VERSION="1.15.0",
                       IROHA_PRIVACY_AUTHENTICATED_MATURIN_RUSTC_LINK_ARG=link,
                       IROHA_PRIVACY_AUTHENTICATED_MATURIN_ENCODED_RUSTFLAGS="-C\x1flink-arg=-undefined\x1f-C\x1flink-arg=dynamic_lookup",
                       CARGO_ENCODED_RUSTFLAGS="-C\x1flink-arg=-undefined\x1f-C\x1flink-arg=dynamic_lookup",
                       IROHA_PRIVACY_AUTHENTICATED_PYO3_PYTHON="/inert/python", PYO3_PYTHON="/inert/python")
    if mutation == "unauthenticated": environment.pop("IROHA_PRIVACY_AUTHENTICATED_PYTHON_BUILD_POLICY")
    source = WRAPPER.read_text()
    start = source.index('# Maturin 1.')
    end = source.index("\narguments=()", start)
    # This control isolates argv admission; the separate real harness owns PyO3
    # file custody. Its no-op sentinel makes no claim about an actual config.
    helpers = "assert_authenticated_maturin_pyo3_config() { :; }\n"
    helpers += "reject_cargo_invocation() { printf '%s\\n' \"$*\" >&2; exit 1; }\n"
    helpers += shell_function(source, "assert_authenticated_maturin_darwin_rustc_policy")
    predicates = [source[start:end]]
    if mutation != "unauthenticated":
        predicates.append(shell_function(source, "assert_authenticated_maturin_arguments") +
                          "\nassert_authenticated_maturin_arguments\n")
    for predicate in predicates:
        result = run_inert_shell(setup + helpers + predicate + "\nprintf admitted", **environment)
        assert (result.returncode == 0) is (mutation == "exact"), result.stderr
        assert result.stdout == ("admitted" if mutation == "exact" else "")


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
        "ABI34 record transcript drifted", "ABI34 verification transcript drifted",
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
