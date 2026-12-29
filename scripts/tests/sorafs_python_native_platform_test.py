"""Execute portable SDK gate dispatch controls without claiming a native build."""

from __future__ import annotations

import json
import os
from pathlib import Path
import shlex
import subprocess
import sys
from types import SimpleNamespace

import pytest
from packaging.requirements import Requirement
import native_bash_fixture


ROOT = Path(__file__).resolve().parents[2]
RUNNER = ROOT / "ci/check_sorafs_python_native_sdk.sh"
BASH = native_bash_fixture.bash_executable()


def test_fixture_shell_selection_never_falls_back_to_windows_wsl(tmp_path, monkeypatch):
    program_files = tmp_path / "Program Files"
    expected = program_files / "Git/bin/bash.exe"
    with monkeypatch.context() as changes:
        changes.setattr(native_bash_fixture, "os", SimpleNamespace(name="nt", environ={"ProgramFiles": str(program_files)}))
        def no_windows_path_lookup(_name):
            raise AssertionError("Windows fixture must not select a PATH or System32 Bash")
        changes.setattr(native_bash_fixture.shutil, "which", no_windows_path_lookup)
        with pytest.raises(FileNotFoundError, match="native Git Bash"):
            native_bash_fixture.bash_executable()
        expected.parent.mkdir(parents=True)
        expected.write_bytes(b"path-selection fixture only, not an executable")
        assert native_bash_fixture.bash_executable() == str(expected)
    with monkeypatch.context() as changes:
        changes.setattr(native_bash_fixture, "os", SimpleNamespace(name="posix"))
        changes.setattr(native_bash_fixture.shutil, "which", lambda name: "/fixture/bin/bash" if name == "bash" else None)
        assert native_bash_fixture.bash_executable() == "/fixture/bin/bash"
        changes.setattr(native_bash_fixture.shutil, "which", lambda _name: None)
        with pytest.raises(FileNotFoundError, match="Bash fixture host"):
            native_bash_fixture.bash_executable()


def test_actual_fixture_shell_preserves_unicode_paths_and_literal_arguments(tmp_path):
    directory = tmp_path / "shell space-é-東京"
    directory.mkdir()
    path = directory / "quoted ' file.txt"
    path.write_text("original shell path fixture", encoding="utf-8")
    values = ["literal $dollar and 'single' and \"double\"", "back\\slash-é-東京", path.as_posix()]
    command = 'test -f "$3"; printf "%s\\n" "$1" "$2" "$3"; uname -s'
    result = subprocess.run([BASH, "--noprofile", "--norc", "-euc", command,
                             "native-bash-fixture", *values], capture_output=True,
                            encoding="utf-8", timeout=20, check=False)
    assert result.returncode == 0, result.stderr
    lines = result.stdout.splitlines()
    assert lines[:3] == values
    assert len(lines) == 4
    if os.name == "nt":
        assert lines[3].startswith(("MINGW", "MSYS")), lines[3]
    else:
        assert not lines[3].startswith(("MINGW", "MSYS")), lines[3]


def section(start: str, end: str) -> str:
    source = RUNNER.read_text(encoding="utf-8")
    return source[source.index(start):source.index(end, source.index(start))]


def capture_function() -> str:
    return section("capture_python() {", "\nPYTHON_VERSION=")


@pytest.mark.parametrize("host, scripts, executable", [("posix", "bin", "python"), ("nt", "Scripts", "python.exe")])
def test_selected_interpreter_controls_venv_dispatch(tmp_path: Path, host: str, scripts: str, executable: str):
    # This is a command-dispatch fixture. It supplies no actual Windows interpreter,
    # native ABI, filesystem ACL or SDK qualification evidence.
    session = tmp_path / "session with spaces"
    venv = session / "venv"
    commands = tmp_path / "commands"
    commands.mkdir()
    launcher = commands / "selected-python"
    target = venv / scripts / executable
    target.parent.mkdir(parents=True)
    terminator = "\\r\\n" if host == "nt" else "\\n"
    target.write_text("#!/bin/sh\nprintf '%s" + terminator + "' " + shlex.quote(venv.as_posix()) + "\n", encoding="utf-8", newline="\n")
    target.chmod(0o700)
    launcher.write_text(
        "#!/bin/sh\n"
        'if [ "$1" = -m ] && [ "$2" = venv ]; then exit 0; fi\n'
        "printf '%s" + terminator + "' " + shlex.quote(host) + "\n", encoding="utf-8", newline="\n"
    )
    launcher.chmod(0o700)
    command = capture_function() + section('"${PYTHON_BIN}" -m venv', '"${VENV_PYTHON}" -m pip install')
    command += '\nprintf "%s\\n" "$VENV_PYTHON" "$VIRTUAL_ENV" "$PATH" "$NATIVE_HELPER_SUFFIX"\n'
    env = dict(os.environ, PYTHON_BIN=launcher.as_posix(), SDK_SESSION=session.as_posix())
    result = subprocess.run([BASH, "-eu", "-c", command], env=env, capture_output=True, text=True, timeout=20, check=False)
    assert result.returncode == 0, result.stderr
    output = result.stdout.splitlines()
    assert output[0] == target.as_posix()
    assert output[1] == venv.as_posix()
    assert output[2].startswith(target.parent.as_posix() + ":")
    assert output[3:] == ([".exe"] if host == "nt" else [""])


@pytest.mark.parametrize("runner", ["check_privacy_python_sdk.sh", "check_sorafs_python_native_sdk.sh"])
def test_pytest_runner_rejects_ambient_collection_only(tmp_path: Path, runner: str):
    """A successful collection-only exit must never stand in for running the SDK tests."""
    source = (ROOT / "ci" / runner).read_text(encoding="utf-8")
    if runner == "check_privacy_python_sdk.sh":
        start = source.index("unset ", source.index("\nreject_ambient_native_build_environment\n"))
        end = source.index('"${PYTHON_BIN}" -I -B', start)
    else:
        start = source.index("export PYTHONDONTWRITEBYTECODE=1")
        end = source.index("capture_python() {", start)
    assert end < source.index(" -m pytest ")
    command = source[start:end] + '\n"$VENV_PYTHON" -I -B -m pytest -q -p no:cacheprovider test_owner.py\n'
    (tmp_path / "test_owner.py").write_text(
        "from pathlib import Path\n"
        "import os\n"
        "def test_executed():\n"
        "    assert os.environ.get('PYTEST_DISABLE_PLUGIN_AUTOLOAD') == '1'\n"
        "    assert os.getenv('PYTEST_ADDOPTS') is None\n"
        "    assert os.getenv('PYTEST_PLUGINS') is None\n"
        "    assert os.getenv('PY_IGNORE_IMPORTMISMATCH') is None\n"
        "    assert os.getenv('PYTHONOPTIMIZE') is None\n"
        "    Path('executed').touch()\n",
        encoding="utf-8",
    )
    env = dict(os.environ, VENV_PYTHON=Path(sys.executable).as_posix(),
               PYTEST_ADDOPTS="--collect-only", PYTEST_PLUGINS="", PYTEST_DISABLE_PLUGIN_AUTOLOAD="",
               PY_IGNORE_IMPORTMISMATCH="1", PYTHONOPTIMIZE="1")
    result = subprocess.run([BASH, "-eu", "-c", command], cwd=tmp_path, env=env,
                            text=True, capture_output=True, timeout=30, check=False)
    assert result.returncode == 0, result.stdout + result.stderr
    assert (tmp_path / "executed").is_file(), result.stdout


def test_pythonpath_uses_interpreter_separator_and_canonical_inputs(tmp_path: Path):
    root = tmp_path / "source with spaces"
    (root / "python/norito_py/src").mkdir(parents=True)
    command = capture_function() + section('PYTHONPATH="$', '\nNATIVE_TARGET=')
    command += '\n"${VENV_PYTHON}" -I -c \'import json, os; print(json.dumps(os.environ["PYTHONPATH"]))\'\n'
    result = subprocess.run(
        [BASH, "-eu", "-c", command],
        env=dict(os.environ, VENV_PYTHON=Path(sys.executable).as_posix(), ROOT_DIR=root.as_posix()),
        capture_output=True, text=True, timeout=20, check=False,
    )
    assert result.returncode == 0, result.stderr
    assert json.loads(result.stdout) == os.pathsep.join([str(root / "python/norito_py/src"), str(root / "python")])


def test_backup_selection_leaves_creation_to_native_private_owner(tmp_path: Path):
    command = capture_function() + section('SOURCE_BACKUP_DIRECTORY="$', '\nSOURCE_RECEIPT_SEAL=')
    command += '\nprintf "%s\\n" "$SOURCE_BACKUP_DIRECTORY"\n'
    env = dict(os.environ, VENV_PYTHON=Path(sys.executable).as_posix(), ROOT_DIR=tmp_path.as_posix())
    selected = []
    for _ in range(2):
        result = subprocess.run([BASH, "-eu", "-c", command], env=env, capture_output=True, text=True, timeout=20, check=False)
        assert result.returncode == 0, result.stderr
        candidate = Path(result.stdout.strip())
        assert candidate.parent == tmp_path.resolve()
        assert candidate.name.startswith(".codex-python-native-source.")
        assert not candidate.exists()
        selected.append(candidate)
    assert selected[0] != selected[1]


def test_helper_build_and_promotion_stay_inside_original_source_pin():
    source = RUNNER.read_text(encoding="utf-8")
    pin = source.index("SOURCE_BEFORE_PIN=")
    target = source.index('NATIVE_HELPER_TARGET="${SDK_SESSION}/native-helper-target"')
    build = source.index("cargo build --locked -p iroha_native_source_delivery")
    check = source.index("assert_build_source_unchanged", build)
    controls = source.index('IROHA_NATIVE_SOURCE_DELIVERY_TEST_HELPER="${NATIVE_HELPER}"')
    promotion = source.index('--native-helper "${NATIVE_HELPER}"')
    assert pin < target < build < check < controls < promotion
    build_command = source[build:check]
    assert "--features dev-tools" in build_command
    assert '--target "${NATIVE_HELPER_HOST}"' in build_command
    assert '--target-dir "${NATIVE_HELPER_TARGET}"' in build_command
    assert 'NATIVE_HELPER="$(capture_python "${VENV_PYTHON}"' in source
    assert "SORAFS_NATIVE_HELPER" not in source
    for workflow in ["sorafs-orchestrator-sdk.yml", "pr_privacy_sdk_guard.yml"]:
        paths = (ROOT / ".github/workflows" / workflow).read_text(encoding="utf-8").split("paths:", 1)[1].split("workflow_dispatch:", 1)[0]
        for owner in ["crates/iroha_fs/**", "tools/iroha_native_source_delivery/**", "scripts/tests/sorafs_python_native_platform_test.py"]:
            assert f'- "{owner}"' in paths


def test_capture_removes_native_line_endings_without_masking_failure():
    function = capture_function()
    payload = json.dumps({"pin": "literal\rcarriage"}, separators=(",", ":"))
    success = subprocess.run([BASH, "-euo", "pipefail", "-c", function + '\nvalue=$(capture_python printf \'%s\\r\\n\' "$IROHA_CAPTURE_PAYLOAD"); printf "%s" "$value"'], env=dict(os.environ, IROHA_CAPTURE_PAYLOAD=payload), capture_output=True, text=True, timeout=20, check=False)
    assert success.returncode == 0, success.stderr
    assert success.stdout == payload
    failed = subprocess.run([BASH, "-euo", "pipefail", "-c", function + '\nvalue=$(capture_python sh -c "exit 37"); echo incorrectly-continued'], capture_output=True, text=True, timeout=20, check=False)
    assert failed.returncode == 37
    assert not failed.stdout


def test_windows_pytest_console_dependency_is_pinned_and_hashed():
    requirements = ROOT / "python/iroha_python"
    source = (requirements / "requirements-ci.in").read_text(encoding="utf-8")
    locked = (requirements / "requirements-ci.lock").read_text(encoding="utf-8")
    declaration = next(line for line in source.splitlines() if line.startswith("colorama=="))
    requirement = Requirement(declaration)
    assert str(requirement.specifier) == "==0.4.6"
    assert requirement.marker.evaluate({"sys_platform": "win32"})
    assert not requirement.marker.evaluate({"sys_platform": "linux"})
    assert not requirement.marker.evaluate({"sys_platform": "darwin"})
    block = locked.split(declaration + " \\\n", 1)[1].split("\n    #", 1)[0]
    assert set(line.strip().rstrip(" \\") for line in block.splitlines()) == {
        "--hash=sha256:08695f5cb7ed6e0531a20572697297273c47b8cae5a63ffc6d6ed5c201be6e44",
        "--hash=sha256:4f1d9991f5acc0ca119f9d443620b77f9d6b33703e51011c16baf57afb285fc6",
    }


@pytest.mark.parametrize("fixture", ["success", "bad-pin", "failed-install", "changed-after"])
def test_dependency_verifier_dispatch_and_pin(tmp_path: Path, fixture: str):
    """Exercise both CLI calls with a deterministic dispatch-only observer."""
    command = capture_function() + section('WHEEL_VERIFIER=', '# Build the canonical filesystem owner')
    observer = tmp_path / "python with spaces"
    root = tmp_path / "source tree"
    session = tmp_path / "private session"
    pin = "a" * 64
    observer.write_text(
        '#!/bin/sh\nset -eu\n'
        '[ "$1" = -I ] && [ "$2" = -B ] && [ "$3" = "$ROOT_DIR/ci/verify_privacy_python_wheel.py" ] || exit 61\n'
        '[ "$5" = "$ROOT_DIR" ] && [ "$6" = "$SDK_SESSION/dependencies" ] || exit 62\n'
        'echo "$4" >> "$DISPATCH"\n'
        'if [ "$4" = --install-dependencies ]; then\n'
        '  [ "$#" = 6 ] || exit 63\n'
        '  [ "$FIXTURE" != failed-install ] || exit 64\n'
        '  if [ "$FIXTURE" = bad-pin ]; then printf "bogus\\r\\n"; else printf "%s\\r\\n" "$PIN"; fi\n'
        'else\n'
        '  [ "$4" = --check-dependencies ] && [ "$#" = 7 ] && [ "$7" = "$PIN" ] || exit 65\n'
        '  [ "$FIXTURE" != changed-after ] || exit 66\n'
        'fi\n', encoding="utf-8", newline="\n",
    )
    observer.chmod(0o700)
    log = tmp_path / "calls"
    command = 'assert_build_source_unchanged() { echo source >> "$DISPATCH"; }\n' + command
    command += '\nverify_installed_dependencies\necho complete >> "$DISPATCH"\n'
    result = subprocess.run(
        [BASH, "-euo", "pipefail", "-c", command],
        env=dict(os.environ, ROOT_DIR=root.as_posix(), SDK_SESSION=session.as_posix(),
                 VENV_PYTHON=observer.as_posix(), DISPATCH=log.as_posix(), PIN=pin, FIXTURE=fixture),
        text=True, capture_output=True, check=False, timeout=20,
    )
    assert result.returncode == {"success": 0, "failed-install": 64, "changed-after": 66, "bad-pin": 1}[fixture], result.stderr
    expected = ["source", "--install-dependencies"]
    if fixture in {"success", "changed-after"}:
        expected += ["source", "--check-dependencies"]
    if fixture == "success":
        expected.append("complete")
    assert log.read_text().splitlines() == expected


def test_dependencies_checked_across_both_test_modes_and_before_retention():
    source = RUNNER.read_text(encoding="utf-8")
    assert '-m pip install --no-deps' not in source
    assert source.count("--install-dependencies") == 1
    installed = source.index('JUNIT_REPORT="')
    natural = source.index('SOURCE_JUNIT_REPORT="')
    evidence = source.index("VERIFY_EVIDENCE_ARGS=()")
    assert 'verify_installed_dependencies\n' in source[source.index('NATIVE_EXTENSION='):installed]
    assert 'verify_installed_dependencies\n' in source[installed:natural]
    assert 'verify_installed_dependencies\n' in source[natural:evidence]
    assert 'verify_installed_wheels >/dev/null' in source[natural:evidence]
    assert 'verify_installed_dependencies\n' in source[evidence:]
    assert 'env -u PYTHONPATH' in source[installed:natural]
    assert '--import-mode=prepend --confcutdir=../iroha_torii_client/tests' in source[installed:natural]


def test_standalone_pipeline_unittest_finds_helpers_in_isolated_mode():
    """The standalone entry point cannot assume pytest added its helper directory."""
    env = dict(os.environ)
    env.pop("IROHA_PYTHON_TEST_INSTALLED_PACKAGE", None)
    script = ROOT / "python/iroha_torii_client/tests/mock_pipeline_test.py"
    result = subprocess.run(
        [sys.executable, "-I", "-B", script, "-v", "MockRequestTests"],
        env=env, text=True, capture_output=True, timeout=30, check=False,
    )
    assert result.returncode == 0, result.stderr
    assert "test_malformed_json_keeps_route_specific_errors" in result.stderr
    assert "test_sumeragi_config_only_replaces_status_with_an_object" in result.stderr


@pytest.mark.parametrize("mode", ["source", "installed", "shadow", "trailing", "qualified", "invalid"])
@pytest.mark.parametrize("entry", ["pytest", "standalone"])
def test_torii_helpers_keep_source_packages_out_of_installed_mode(tmp_path: Path, mode: str, entry: str):
    """A real private interpreter can distinguish the fixture wheel tree from the checkout."""
    conftest = ROOT / "python/iroha_torii_client/tests/conftest.py"
    private = tmp_path / "private"
    subprocess.run([sys.executable, "-I", "-B", "-m", "venv", "--without-pip", private], check=True)
    python = private / ("Scripts/python.exe" if os.name == "nt" else "bin/python")
    code = """
import runpy, sys, sysconfig
from pathlib import Path
conftest = Path(sys.argv[1])
mode, entry = sys.argv[2:]
owner = Path(sysconfig.get_path('purelib')) / 'iroha_torii_client'
owner.mkdir()
(owner / '__init__.py').write_text('origin = "private"')
source = conftest.parents[2]
if mode == "shadow":
    sys.path.insert(0, str(source))
elif mode == "trailing":
    sys.path.append(str(source))
elif mode == "qualified":
    sys.modules["python.iroha_torii_client"] = object()
try:
    if entry == "standalone":
        sys.path.insert(0, str(conftest.parent))
        from client_test_support import torii_package_root
        selected = torii_package_root()
    else:
        runpy.run_path(str(conftest))
except RuntimeError as e:
    if mode in ("shadow", "trailing", "qualified"):
        assert "installed" in str(e)
    elif mode == "invalid":
        assert "IROHA_PYTHON_TEST_INSTALLED_PACKAGE" in str(e)
    else:
        raise
else:
    assert mode in ("source", "installed"), mode
    assert str(conftest.parent) in sys.path
    if entry == "standalone":
        assert selected == (conftest.parents[1] if mode == "source" else owner)
        assert str(source) not in sys.path
    else:
        assert (str(source) in sys.path) == (mode == "source")
    if mode == "installed":
        import iroha_torii_client
        assert iroha_torii_client.origin == "private"
"""
    env = dict(os.environ)
    if mode == "source":
        env.pop("IROHA_PYTHON_TEST_INSTALLED_PACKAGE", None)
    else:
        env["IROHA_PYTHON_TEST_INSTALLED_PACKAGE"] = "invalid" if mode == "invalid" else "1"
    result = subprocess.run([python, "-I", "-B", "-c", code, conftest, mode, entry],
                            env=env, text=True, capture_output=True, check=False, timeout=20)
    assert result.returncode == 0, result.stderr
