"""Tests for the C# SDK package-consumer smoke guard."""

from __future__ import annotations

import os
import re
import subprocess
import sys
from pathlib import Path
from xml.etree import ElementTree

import pytest

from scripts.tests.native_bash_fixture import bash_executable

BASH = bash_executable()
ROOT = Path(__file__).resolve().parents[2]
SCRIPT = ROOT / "ci" / "check_csharp_sdk_package_consumer.sh"
WORKFLOW = ROOT / ".github" / "workflows" / "pr_csharp.yml"
README = ROOT / "csharp" / "README.md"

WORKFLOW_PATH_TRIGGER = '      - "ci/check_csharp_sdk_package_consumer.sh"'
WORKFLOW_RESTORE = "run: dotnet restore Hyperledger.Iroha.Sdk.sln"
WORKFLOW_BUILD = (
    "run: dotnet build Hyperledger.Iroha.Sdk.sln -c Release --no-restore "
    "-warnaserror"
)
WORKFLOW_TEST = "run: dotnet test --solution Hyperledger.Iroha.Sdk.sln -c Release --no-build"
WORKFLOW_PACK = (
    "run: dotnet pack src/Hyperledger.Iroha.Sdk/Hyperledger.Iroha.Sdk.csproj "
    "-c Release --no-build --output artifacts/packages"
)
WORKFLOW_CONSUMER = "run: ../ci/check_csharp_sdk_package_consumer.sh"


def test_windows_solution_uses_the_verified_stage_after_package_smoke() -> None:
    smoke = WORKFLOW.read_text(encoding="utf-8").split("  native-package-smoke:", 1)[1]
    package, solution = smoke.split("      - name: Test the Windows solution", 1)
    assert "run: python -I scripts/tests/package_csharp_native_artifacts_test.py" in package
    assert "run: ci/check_csharp_sdk_package_consumer.sh" in package
    assert "if: runner.os == 'Windows'" in solution
    assert 'IROHA_REQUIRE_SORAFS_NATIVE_VALIDATION: "1"' in solution
    assert "IrohaNativePackageRoot: ${{ runner.temp }}/csharp-sdk-package/native-package" in solution
    commands = [
        WORKFLOW_RESTORE.removeprefix("run: "),
        WORKFLOW_BUILD.removeprefix("run: "),
        'verify-stage --stage-root "$env:IrohaNativePackageRoot" --source-root "$env:GITHUB_WORKSPACE"',
        "Join-Path $env:IrohaNativePackageRoot 'runtimes/win-x64/native'",
        '$env:PATH = "$native;$env:PATH"',
        WORKFLOW_TEST.removeprefix("run: "),
    ]
    positions = [solution.index(command) for command in commands]
    assert positions == sorted(positions)
    assert solution.count("if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }") == 3
    assert "continue-on-error" not in solution


def _replace_once(text: str, old: str, new: str) -> str:
    assert old in text
    return text.replace(old, new, 1)


def _bash_function_source(name: str) -> str:
    script = SCRIPT.read_text(encoding="utf-8")
    match = re.search(
        rf"(?ms)^{re.escape(name)}\(\) \{{\n.*?^\}}\n",
        script,
    )
    assert match is not None, f"missing Bash function: {name}"
    return match.group(0)


def _validate_pr_csharp_package_consumer_workflow(workflow: str) -> list[str]:
    errors: list[str] = []
    required_markers = (
        (WORKFLOW_PATH_TRIGGER, "workflow path trigger must include consumer guard"),
        (WORKFLOW_RESTORE, "workflow must restore the C# SDK solution"),
        (
            WORKFLOW_BUILD,
            "workflow must build the C# SDK solution with warnings as errors",
        ),
        (WORKFLOW_TEST, "workflow must test the C# SDK solution before packaging"),
        (
            WORKFLOW_PACK,
            "workflow must pack the C# SDK into csharp/artifacts/packages",
        ),
        (
            WORKFLOW_CONSUMER,
            "workflow must run the package-consumer smoke after packing",
        ),
    )
    positions: dict[str, int] = {}
    for marker, error in required_markers:
        position = workflow.find(marker)
        if position < 0:
            errors.append(error)
        positions[marker] = position

    ordered_markers = (
        WORKFLOW_RESTORE,
        WORKFLOW_BUILD,
        WORKFLOW_TEST,
        WORKFLOW_PACK,
        WORKFLOW_CONSUMER,
    )
    if all(positions[marker] >= 0 for marker in ordered_markers):
        ordered_positions = [positions[marker] for marker in ordered_markers]
        if ordered_positions != sorted(ordered_positions):
            errors.append(
                "workflow must run restore, build, test, pack, and consumer smoke in order"
            )
    return errors


def test_csharp_sdk_package_consumer_script_is_listable() -> None:
    """The package-consumer smoke guard must stay syntactically valid."""

    subprocess.run([BASH, "-n", SCRIPT.as_posix()], check=True)
    completed = subprocess.run(
        [BASH, SCRIPT.as_posix(), "--list-negative-controls"],
        check=True,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
    )

    assert completed.stdout.splitlines() == [
        "--negative-control-missing-local-package",
        "--negative-control-project-reference",
        "--negative-control-managed-smoke",
    ]


def test_csharp_sdk_package_consumer_script_pins_real_package_consumption() -> None:
    """The smoke must prove NuGet package consumption rather than project refs."""

    script = SCRIPT.read_text(encoding="utf-8")

    required_markers = (
        "Hyperledger.Iroha.Sdk.${package_version}.nupkg",
        "Hyperledger.Iroha.Sdk.${package_version}.symbols.nupkg",
        "DOTNET_NOLOGO=\"${DOTNET_NOLOGO:-1}\"",
        "DOTNET_SKIP_FIRST_TIME_EXPERIENCE=\"${DOTNET_SKIP_FIRST_TIME_EXPERIENCE:-1}\"",
        "DOTNET_GLOBAL_JSON=\"${CSHARP_SDK_PACKAGE_CONSUMER_GLOBAL_JSON:-${ROOT_DIR}/csharp/global.json}\"",
        "stage_pinned_dotnet_global_json()",
        'run_dotnet "${app_dir}" new console --framework net10.0 --output . --no-restore',
        'run_dotnet "${app_dir}" add package Hyperledger.Iroha.Sdk',
        'run_dotnet "${app_dir}" build "${project_file}"',
        'run_dotnet "${app_dir}" run --project "${project_file}"',
        "NUGET_PACKAGES=\"${NUGET_PACKAGES:-${WORK_DIR}/nuget-packages}\"",
        'write_consumer_nuget_config "${app_dir}/NuGet.Config" "${package_dir}" || return 1',
        '<add key="iroha-local" value={quoteattr(sys.argv[2])} />',
        "<add key=\"nuget.org\" value=\"https://api.nuget.org/v3/index.json\" />",
        "dotnet-add-package.log",
        "package_install_log_matches_local_source()",
        "Installed Hyperledger.Iroha.Sdk ${PACKAGE_VERSION} from ${source}",
        "cygpath -w",
        "package consumer smoke must not use ProjectReference",
        '<PackageReference Include=\\"Hyperledger.Iroha.Sdk\\" Version=\\"${PACKAGE_VERSION}\\"',
        "--configuration Release --no-restore -warnaserror",
        "Hyperledger.Iroha.Crypto",
        "Hyperledger.Iroha.Http",
        "Ed25519Signer.Verify(message, signature, publicKey)",
        "BuildCanonicalQueryString(\"?z=last&a=hello%20world\")",
    )
    for marker in required_markers:
        assert marker in script


@pytest.mark.parametrize(
    ("owner", "source_path"),
    (
        ("SoraFsReferenceValidators", "SoraFs/SoraFsReferenceValidators.cs"),
    ),
)
def test_native_package_consumer_matches_sdk_abi(owner: str, source_path: str) -> None:
    """The packed consumer must accept the ABI required by its actual SDK owner."""

    source = (
        ROOT / "csharp/src/Hyperledger.Iroha.Sdk" / source_path
    ).read_text(encoding="utf-8")
    versions = re.findall(r"public const uint RequiredBridgeAbiVersion = (\d+);", source)
    assert len(versions) == 1
    script = SCRIPT.read_text(encoding="utf-8")
    assert f"{owner}.RequiredBridgeAbiVersion != {versions[0]}u" in script


def _validate_retail_fee_native_probe(program: str) -> list[str]:
    """Check that the installed bridge proves current exports and rejects retirement."""

    errors = []
    required = (
        '"connect_norito_bridge", typeof(SoraFsReferenceValidators).Assembly, null)',
        '"connect_norito_retail_fee_intent_hash_v1"',
        '"connect_norito_retail_fee_assessment_marker_v1"',
        '"connect_norito_retail_fee_assessment_decode_v1"',
        "System.Runtime.InteropServices.NativeLibrary.GetExport(feeBridge, symbol)",
        '"connect_norito_validation_fee_hijiri_quote_request_v1"',
        '"connect_norito_validation_fee_hijiri_quote_response_verify_v1"',
        "if (System.Runtime.InteropServices.NativeLibrary.TryGetExport(feeBridge, retired, out _))",
        'throw new InvalidOperationException("Packed Native artifact retains a retired quote protocol")',
        "finally\n{\n    System.Runtime.InteropServices.NativeLibrary.Free(feeBridge);\n}",
    )
    for marker in required:
        if marker not in program:
            errors.append(marker)
    return errors


def _consumer_program_source() -> str:
    """Read the complete C# heredoc without treating C# braces as Bash endings."""

    script = SCRIPT.read_text(encoding="utf-8")
    programs = re.findall(r'(?ms)^  cat > "\$\{program_path\}" <<EOF\n(.*?)^EOF\n', script)
    assert len(programs) == 1
    return programs[0]


def test_native_package_consumer_probes_current_retail_fee_exports() -> None:
    """Retired quote APIs stay absent while the packed consumer probes actual codecs."""

    program = _consumer_program_source()
    assert _validate_retail_fee_native_probe(program) == []
    native = (ROOT / "crates/connect_norito_bridge/src/lib.rs").read_text(
        encoding="utf-8"
    )
    for name in (
        "connect_norito_retail_fee_intent_hash_v1",
        "connect_norito_retail_fee_assessment_marker_v1",
        "connect_norito_retail_fee_assessment_decode_v1",
    ):
        assert f'pub unsafe extern "C" fn {name}(' in native
    for name in (
        "connect_norito_validation_fee_hijiri_quote_request_v1",
        "connect_norito_validation_fee_hijiri_quote_response_verify_v1",
    ):
        assert not re.search(rf'extern "C" fn {name}\(', native)
    assert not (
        ROOT
        / "csharp/src/Hyperledger.Iroha.Sdk/Torii/ToriiClient.ValidationFeeHijiriQuote.cs"
    ).exists()
    assert "ValidationFeeHijiriQuoteNative" not in program


@pytest.mark.parametrize(
    ("marker", "replacement"),
    (
        ('"connect_norito_retail_fee_intent_hash_v1"', '"invented_intent_export"'),
        ('"connect_norito_retail_fee_assessment_marker_v1"', '"invented_marker_export"'),
        ('"connect_norito_retail_fee_assessment_decode_v1"', '"invented_decode_export"'),
        (
            "System.Runtime.InteropServices.NativeLibrary.GetExport(feeBridge, symbol)",
            "symbol",
        ),
        ('"connect_norito_validation_fee_hijiri_quote_request_v1"', '"invented_request"'),
        ('"connect_norito_validation_fee_hijiri_quote_response_verify_v1"', '"invented_response"'),
        (
            "if (System.Runtime.InteropServices.NativeLibrary.TryGetExport(feeBridge, retired, out _))",
            "if (false)",
        ),
        (
            'throw new InvalidOperationException("Packed Native artifact retains a retired quote protocol")',
            'Console.WriteLine("retired export ignored")',
        ),
        (
            "finally\n{\n    System.Runtime.InteropServices.NativeLibrary.Free(feeBridge);\n}",
            "",
        ),
        (
            '"connect_norito_bridge", typeof(SoraFsReferenceValidators).Assembly, null)',
            '"connect_norito_bridge", null, null)',
        ),
    ),
)
def test_native_package_consumer_rejects_retail_fee_probe_drift(
    marker: str, replacement: str
) -> None:
    """Missing exports, borrowed resolution and ignored retired protocols must fail."""

    program = _consumer_program_source()
    changed = _replace_once(program, marker, replacement)
    assert marker in _validate_retail_fee_native_probe(changed)


@pytest.mark.parametrize("line_ending", [r"\n", r"\r\n"])
def test_csharp_sdk_package_consumer_stages_and_uses_pinned_dotnet_sdk(
    tmp_path: Path, line_ending: str,
) -> None:
    """The temporary consumer must select .NET 10 even when .NET 11 is installed."""

    app_dir = tmp_path / "consumer"
    app_dir.mkdir()
    pinned_global_json = tmp_path / "pinned-global.json"
    pinned_global_json.write_text(
        '{"sdk":{"version":"10.0.402","rollForward":"latestFeature"}}\n',
        encoding="utf-8",
    )
    fake_dotnet = tmp_path / "dotnet"
    fake_dotnet.write_text(
        """#!/usr/bin/env bash
set -euo pipefail
case "${1:-}" in
  --version)
    if [[ -f "${PWD}/global.json" ]]; then
      printf '10.0.402<eol>'
      exit "${PROBE_EXIT:-0}"
    else
      printf '11.0.100<eol>'
    fi
    ;;
  --info)
    [[ -f "${PWD}/global.json" ]]
    printf 'fake dotnet info from pinned directory\\n'
    ;;
  *)
    printf 'unexpected fake dotnet arguments: %s\\n' "$*" >&2
    exit 64
    ;;
esac
""".replace("<eol>", line_ending),
        encoding="utf-8", newline="\n",
    )
    fake_dotnet.chmod(0o755)

    bash_source = "\n".join(
        (
            "set -euo pipefail",
            'DOTNET_BIN="$1"',
            'DOTNET_GLOBAL_JSON="$2"',
            'app_dir="$3"',
            _bash_function_source("run_dotnet"),
            _bash_function_source("stage_pinned_dotnet_global_json"),
            _bash_function_source("require_dotnet"),
            'if require_dotnet "${app_dir}"; then',
            "  echo 'error: unpinned .NET 11 unexpectedly accepted' >&2",
            "  exit 1",
            "fi",
            'stage_pinned_dotnet_global_json "${app_dir}"',
            'if PROBE_EXIT=23 require_dotnet "${app_dir}"; then',
            "  echo 'error: failed SDK probe unexpectedly accepted' >&2",
            "  exit 1",
            "fi",
            'require_dotnet "${app_dir}"',
            'if run_dotnet "${app_dir}/missing" --version; then',
            "  echo 'error: dotnet ran after its pinned SDK directory vanished' >&2",
            "  exit 1",
            "fi",
        )
    )
    completed = subprocess.run(
        [
            BASH,
            "-c",
            bash_source,
            "bash",
            fake_dotnet.as_posix(),
            pinned_global_json.as_posix(),
            app_dir.as_posix(),
        ],
        check=True,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
    )

    assert "dotnet version: 11.0.100" in completed.stdout
    assert "got 11.0.100" in completed.stderr
    assert "dotnet version: 10.0.402" in completed.stdout
    assert "fake dotnet info from pinned directory" in completed.stdout
    assert (app_dir / "global.json").read_bytes() == pinned_global_json.read_bytes()


@pytest.mark.parametrize(
    ("windows_paths", "conversion_status", "failed_phase"),
    [(False, 0, ""), (True, 0, ""), (True, 37, ""),
     (True, 0, "build"), (True, 0, "run")],
)
def test_consumer_uses_native_xml_source_and_keeps_failure_boundaries(
    tmp_path: Path, windows_paths: bool, conversion_status: int, failed_phase: str,
) -> None:
    """Run the actual shell route; replace only native tools with transcript controls."""
    packages = tmp_path / "packages & 'quoted'"
    packages.mkdir()
    for suffix in ("nupkg", "symbols.nupkg"):
        (packages / f"Hyperledger.Iroha.Sdk.1.2.3.{suffix}").write_bytes(b"inert package")
    pin = tmp_path / "global.json"
    pin.write_bytes((ROOT / "csharp/global.json").read_bytes())
    source = 'D:/a/_temp/packages & <quoted> "double" \'single\'' if windows_paths else str(packages)
    env = dict(os.environ, PYTHON_BIN=sys.executable, EXPECTED_SOURCE=source,
               TRACE=str(tmp_path / "calls"), WORK_PARENT=str(tmp_path),
               DOTNET_GLOBAL_JSON=str(pin), PACKAGE_VERSION="1.2.3",
               RUNTIME_IDENTIFIER="win-x64" if windows_paths else "osx-arm64",
               CONVERSION_STATUS=str(conversion_status), FAILED_PHASE=failed_phase)
    functions = ("require_local_package", "require_runtime_identifier",
                 "stage_pinned_dotnet_global_json", "write_consumer_nuget_config",
                 "package_install_log_matches_local_source", "validate_consumer_project",
                 "run_consumer_smoke")
    program = "set -euo pipefail\n" + "\n".join(_bash_function_source(name) for name in functions)
    script = SCRIPT.read_text(encoding="utf-8")
    program += script[script.index("write_consumer_program() {\n"):
                      script.index("validate_consumer_project() {\n")]
    if windows_paths:
        program += r'''
cygpath() {
  [[ "$1" == "-m" || "$1" == "-w" ]]
  [[ "$2" == "${ADMITTED_SOURCE}" ]]
  [[ "${CONVERSION_STATUS}" == 0 ]] || return "${CONVERSION_STATUS}"
  printf '%s\n' "${EXPECTED_SOURCE}"
}
'''
    else:
        # Windows CI has cygpath installed; this control must still exercise
        # the unmodified Unix-path branch without changing the host filesystem.
        program += r'''
command() {
  if [[ "$#" == 2 && "$1" == "-v" && "$2" == "cygpath" ]]; then return 1; fi
  builtin command "$@"
}
'''
    program += r'''
verify_native_package() { printf 'verify-native\n' >> "${TRACE}"; }
require_dotnet() { printf 'sdk\n' >> "${TRACE}"; }
run_dotnet() {
  local app_dir="$1"
  shift
  printf '%s\n' "$1" >> "${TRACE}"
  case "$1" in
    new) printf '<Project></Project>\n' > "${app_dir}/consumer.csproj" ;;
    add)
      "${PYTHON_BIN}" -I - "${app_dir}/NuGet.Config" <<'PY' || return 1
import os
import sys
from xml.etree import ElementTree
root = ElementTree.parse(sys.argv[1]).getroot()
assert root.find('./packageSources/add[@key="iroha-local"]').attrib['value'] == os.environ['EXPECTED_SOURCE']
PY
      printf '<Project><PackageReference Include="Hyperledger.Iroha.Sdk" Version="%s" /></Project>\n' \
        "${PACKAGE_VERSION}" > "${app_dir}/consumer.csproj"
      printf 'Installed Hyperledger.Iroha.Sdk %s from %s\n' "${PACKAGE_VERSION}" "${EXPECTED_SOURCE}"
      ;;
    build|run) [[ "$1" != "${FAILED_PHASE}" ]] || return 53 ;;
    *) return 64 ;;
  esac
}
ADMITTED_SOURCE="$(cd "$1" && pwd)"
printf '%s' "${ADMITTED_SOURCE}" > "${TRACE}.source"
'''
    if not windows_paths:
        program += 'EXPECTED_SOURCE="${ADMITTED_SOURCE}"\n'
    program += r'''
run_consumer_smoke "$1" "a=hello+world&z=last" 0
'''
    # Git Bash can truncate the command line inside the consumer C# heredoc.
    fixture = tmp_path / "consumer.sh"
    fixture.write_text(program, encoding="utf-8", newline="\n")
    result = subprocess.run([BASH, fixture.as_posix(), packages.as_posix()],
                            env=env, text=True, capture_output=True, timeout=30)
    expected_calls = ["verify-native", "sdk", "new"]
    if not conversion_status:
        expected_calls += ["add", "build"]
        if failed_phase != "build":
            expected_calls += ["run"]
    assert (tmp_path / "calls").read_text().splitlines() == expected_calls
    assert result.returncode == (1 if conversion_status or failed_phase else 0), result.stderr
    app_dirs = list(tmp_path.glob("iroha-csharp-sdk-package-consumer.*/consumer"))
    assert len(app_dirs) == 1
    assert (app_dirs[0] / "global.json").read_bytes() == pin.read_bytes()
    config = app_dirs[0] / "NuGet.Config"
    if conversion_status:
        assert not config.exists()
    else:
        if not windows_paths:
            source = (tmp_path / "calls.source").read_text()
        sources = list(ElementTree.parse(config).getroot().find("packageSources"))
        assert [(entry.tag, entry.attrib) for entry in sources] == [
            ("clear", {}),
            ("add", {"key": "iroha-local", "value": source}),
            ("add", {"key": "nuget.org", "value": "https://api.nuget.org/v3/index.json"}),
        ]
        assert (app_dirs[0] / "Program.cs").is_file()
    assert ("C# SDK package consumer package:" in result.stdout) == (not conversion_status and not failed_phase)


def test_pr_csharp_workflow_runs_package_consumer_guard() -> None:
    """The C# PR workflow must validate the packed SDK as a real consumer."""

    workflow = WORKFLOW.read_text(encoding="utf-8")

    assert _validate_pr_csharp_package_consumer_workflow(workflow) == []


def test_csharp_readme_documents_package_consumer_release_gate() -> None:
    """Release docs must tell operators to validate the packed NuGet package."""

    readme = README.read_text(encoding="utf-8")

    assert "dotnet build Hyperledger.Iroha.Sdk.sln -c Release --no-restore -warnaserror" in readme
    assert (
        "dotnet pack src/Hyperledger.Iroha.Sdk/Hyperledger.Iroha.Sdk.csproj "
        "-c Release --no-build --output artifacts/packages"
    ) in readme
    assert "ci/check_csharp_sdk_package_consumer.sh" in readme
    assert "PackageReference" in readme
    assert "ProjectReference" in readme


@pytest.mark.parametrize(
    ("mutated_workflow", "expected_error"),
    (
        (
            lambda workflow: _replace_once(workflow, WORKFLOW_PATH_TRIGGER, ""),
            "workflow path trigger must include consumer guard",
        ),
        (
            lambda workflow: _replace_once(
                workflow,
                WORKFLOW_BUILD,
                "run: dotnet build Hyperledger.Iroha.Sdk.sln -c Release --no-restore",
            ),
            "workflow must build the C# SDK solution with warnings as errors",
        ),
        (
            lambda workflow: _replace_once(
                workflow,
                WORKFLOW_PACK,
                "run: dotnet pack src/Hyperledger.Iroha.Sdk/Hyperledger.Iroha.Sdk.csproj "
                "-c Release --no-build",
            ),
            "workflow must pack the C# SDK into csharp/artifacts/packages",
        ),
        (
            lambda workflow: _replace_once(workflow, WORKFLOW_CONSUMER, ""),
            "workflow must run the package-consumer smoke after packing",
        ),
        (
            lambda workflow: _replace_once(
                workflow,
                f"{WORKFLOW_PACK}\n\n      - name: Package consumer smoke\n        {WORKFLOW_CONSUMER}",
                f"{WORKFLOW_CONSUMER}\n\n      - name: Pack\n        {WORKFLOW_PACK}",
            ),
            "workflow must run restore, build, test, pack, and consumer smoke in order",
        ),
    ),
)
def test_pr_csharp_workflow_rejects_package_consumer_drift(
    mutated_workflow,
    expected_error: str,
) -> None:
    """Adversarial workflow mutations must fail the package-consumer contract."""

    workflow = WORKFLOW.read_text(encoding="utf-8")

    assert expected_error in _validate_pr_csharp_package_consumer_workflow(
        mutated_workflow(workflow)
    )


def test_csharp_sdk_package_consumer_rejects_missing_local_package(
    tmp_path: Path,
) -> None:
    """The cheap negative control must fail before falling back to caches."""

    env = os.environ.copy()
    env["CSHARP_SDK_PACKAGE_CONSUMER_WORK_PARENT"] = str(tmp_path)
    completed = subprocess.run(
        [BASH, SCRIPT.as_posix(), "--negative-control-missing-local-package"],
        check=False,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
        env=env,
    )

    assert completed.returncode == 0
    assert "local SDK package not found or empty" in completed.stdout
    assert "missing local package rejected as expected" in completed.stdout
    assert "dotnet --info" not in completed.stdout
    assert "dotnet --info" not in completed.stderr


def test_csharp_sdk_package_consumer_rejects_unknown_modes() -> None:
    """Unknown arguments must not silently run the default consumer smoke."""

    completed = subprocess.run(
        [BASH, SCRIPT.as_posix(), "--negative-control-unknown"],
        check=False,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
    )

    assert completed.returncode == 2
    assert "Usage: ci/check_csharp_sdk_package_consumer.sh" in completed.stderr
