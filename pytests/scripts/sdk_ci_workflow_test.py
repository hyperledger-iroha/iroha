"""Check SDK workflow triggers and exercise localnet teardown without building a node.

To reproduce with the CI binaries, run `./scripts/test_env.py setup` before the
suite and `./scripts/test_env.py cleanup` afterwards. See the Python SDK README
for the environment and the exact suite command.
"""

import os
import subprocess
from pathlib import Path
from textwrap import dedent

import pytest

ROOT = Path(__file__).resolve().parents[2]
WORKFLOWS = ROOT / ".github" / "workflows"


def test_main_push_runs_the_native_javascript_suite_only():
    workflow = (WORKFLOWS / "kotodama_perf.yml").read_text(encoding="utf-8")
    assert "  push:\n    branches: [main]\n  pull_request:\n    paths:" in workflow
    assert "  workflow_dispatch:" in workflow
    assert "github.event.pull_request.number || github.run_id" in workflow
    sdk = workflow.split("  sdk-and-codec-guards:\n")[1].split(
        "  javascript-provenance-platforms:\n"
    )[0]
    assert "    if:" not in sdk
    assert "cargo fetch --locked" in sdk
    assert "npm test --prefix javascript/iroha_js" in sdk
    for job in ("javascript-provenance-platforms", "representative-regression"):
        assert f"  {job}:\n    if: github.event_name != 'push'" in workflow


def test_installed_kotodama_uses_the_release_producer_and_the_same_lock():
    workflow = (WORKFLOWS / "kotodama_perf.yml").read_text(encoding="utf-8")
    job = workflow.split("  javascript-installed-kotodama:\n", 1)[1].split("\n\n", 1)[0]
    assert "continue-on-error" not in job
    assert "    if:" not in job
    for setting in (
        "cargo fetch --locked",
        "export IROHA_JS_NATIVE_BUILD_PROFILE=release",
        'export IROHA_JS_CARGO_LOCKFILE_PATH="$GITHUB_WORKSPACE/Cargo.lock"',
    ):
        assert setting in job
    build = "npm run build:native --prefix javascript/iroha_js"
    probe = "npm run test:pack-install --prefix javascript/iroha_js -- --native-kotodama"
    assert job.index(build) < job.index(probe)


@pytest.mark.parametrize("missing", ["cargo", "rustc", "rustdoc"])
def test_installed_kotodama_stops_when_tool_lookup_fails(missing):
    workflow = (WORKFLOWS / "kotodama_perf.yml").read_text(encoding="utf-8")
    job = workflow.split("  javascript-installed-kotodama:\n", 1)[1].split("\n\n", 1)[0]
    script = dedent(job.split("        run: |\n", 1)[1])
    stubs = """
        npm() { if [ "$1" = run ]; then exit 90; fi; }
        cargo() { :; }
        rustup() { if [ "$4" = "$missing" ]; then return 42; fi; echo "/bin/$4"; }
    """
    result = subprocess.run(
        ["bash", "-c", dedent(stubs) + script],
        env={"GITHUB_WORKSPACE": str(ROOT), "missing": missing},
        check=False,
    )
    assert result.returncode == 42


def test_python_ci_installs_the_same_owners_for_isolated_requests_workers():
    """A child using python -I cannot see pytest's path changes or PYTHONPATH."""
    workflow = (WORKFLOWS / "python-checks.yml").read_text(encoding="utf-8")
    commands = [
        'python -m venv "$RUNNER_TEMP/python-sdk"',
        'echo "$RUNNER_TEMP/python-sdk/bin" >> "$GITHUB_PATH"',
        '"$RUNNER_TEMP/python-sdk/bin/python" -m pip install --require-hashes',
        'install -m 755 "$CARGO_TARGET_DIR/debug/libiroha_python_rs.so"',
        "python -I -m pip install --no-index --no-deps --no-build-isolation",
        "python/norito_py python/iroha_torii_client python/iroha_python",
        'cp -R python/iroha_native/src/iroha_native "$site_dir/"',
        "python -I -c 'import norito.header, iroha_python.sorafs, iroha_torii_client'",
        "bash python/iroha_python/scripts/run_checks.sh",
    ]
    positions = [workflow.index(command) for command in commands]
    assert positions == sorted(positions)


@pytest.mark.parametrize("failure", ["", "setup", "sdk", "transport"])
def test_python_ci_runs_both_suites_and_cleans_up_on_failure(tmp_path, failure):
    workflow = (WORKFLOWS / "python-checks.yml").read_text(encoding="utf-8")
    assert workflow.count("uses: actions/checkout@") == 1
    assert "ref:" not in workflow
    assert (
        "cargo build --locked -p irohad --bin iroha3d "
        "-p iroha_cli --bin iroha -p iroha_kagami --bin kagami"
    ) in workflow
    assert "cargo build --locked -p iroha_python_rs --lib" in workflow
    assert "python/iroha_native/src/iroha_native/_crypto.abi3.so" in workflow
    assert "IROHA_TORII_URL: http://127.0.0.1:8080" in workflow

    # Execute the workflow shell and the actual SDK runner, substituting only
    # the interpreter so failures at any boundary are cheap to reproduce.
    step = workflow.rsplit("        run: |\n", 1)[1]
    network = tmp_path / "python-sdk-network"
    commands = {
        "setup": f"scripts/test_env.py setup --out-dir {network}",
        "sdk": "-m pytest python/iroha_python/tests -q",
        "transport": "-m pytest python/iroha_torii_client/tests -q",
    }
    interpreter = tmp_path / "python"
    interpreter.write_text(
        '#!/bin/sh\necho "$*" >> "$RUNNER_TEMP/calls"\n'
        'if [ "$*" = "$FAIL_ARGS" ]; then exit 23; fi\n',
        encoding="utf-8",
    )
    interpreter.chmod(0o755)
    result = subprocess.run(
        ["bash", "-c", dedent(step)],
        cwd=ROOT,
        env={
            "PATH": f"{tmp_path}{os.pathsep}{os.environ['PATH']}",
            "RUNNER_TEMP": str(tmp_path),
            "FAIL_ARGS": commands.get(failure, ""),
            "PYTHON_BIN": "python",
            "SKIP_LINT": "1",
            "SKIP_FIXTURES": "1",
        },
        check=False,
    )
    assert result.returncode == (23 if failure else 0)
    calls = (tmp_path / "calls").read_text(encoding="utf-8").splitlines()
    assert calls[0] == commands["setup"]
    assert calls[-1] == f"scripts/test_env.py cleanup --out-dir {network}"
    assert (commands["sdk"] in calls) == (failure != "setup")
    assert (commands["transport"] in calls) == (failure not in {"setup", "sdk"})
