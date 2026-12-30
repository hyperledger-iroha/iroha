"""Static contracts for deterministic Android binding generation in release CI."""

from __future__ import annotations

from pathlib import Path
import os
import re
import shutil
import subprocess

import pytest


REPO_ROOT = Path(__file__).resolve().parents[2]

FORBIDDEN_PROCESS_CONTROL_PATTERNS = (
    re.compile(
        r"(?m)^[ \t]*(?:command[ \t]+)?"
        r"(?:kill|killall|pkill|renice|timeout)(?:[ \t]|$)"
    ),
    re.compile(r"\b(?:os\.kill|(?:os\.)?killpg)\s*\("),
    re.compile(r"\.\s*(?:terminate|kill)\s*\("),
    re.compile(r"\bstart_new_session\s*="),
    re.compile(r"\b(?:SIG)?(?:STOP|TERM|KILL)\b"),
    re.compile(
        r"\.\s*(?:wait|communicate)\s*\([^)]*\btimeout\s*=",
        re.DOTALL,
    ),
    re.compile(
        r"\bsubprocess\.(?:run|call|check_call|check_output)\s*"
        r"\([^)]*\btimeout\s*=",
        re.DOTALL,
    ),
)


def read(relative: str) -> str:
    """Read one repository contract as UTF-8."""

    return (REPO_ROOT / relative).read_text(encoding="utf-8")


def has_forbidden_process_control(source: str) -> bool:
    """Recognize executable process controls without matching benign prose."""

    return any(pattern.search(source) for pattern in FORBIDDEN_PROCESS_CONTROL_PATTERNS)


def test_android_codegen_gate_uses_two_sealed_isolated_replays() -> None:
    """Binding generation compares two hard-link-free immutable mirrors."""

    gate = read("ci/check_android_codegen.sh")
    assert "deterministic binding generation requires a clean checkout" in gate
    assert "HEAD_COMMIT=" in gate
    assert "GIT_OPTIONAL_LOCKS=0" in gate
    assert "compgen -e" in gate
    assert 'unset "${openapi_git_variable}"' in gate
    for setting in (
        "GIT_NO_LAZY_FETCH=1",
        "GIT_NO_REPLACE_OBJECTS=1",
        "GIT_CONFIG_NOSYSTEM=1",
        "GIT_CONFIG_GLOBAL=/dev/null",
        "GIT_CONFIG_COUNT=2",
        "GIT_CONFIG_KEY_0=core.hooksPath",
        "GIT_CONFIG_VALUE_0=/dev/null",
        "GIT_CONFIG_KEY_1=core.fsmonitor",
        "GIT_CONFIG_VALUE_1=false",
    ):
        assert setting in gate
    assert gate.index("compgen -e") < gate.index("git -C")
    assert gate.count('create_replay_clone "${') == 2
    assert gate.count('run_replay "${') == 2
    assert gate.count("git clone --quiet --local --no-hardlinks --no-checkout") == 1
    assert "worktree" not in gate
    assert "--no-writable-paths" in gate
    assert 'FIRST_TARGET="${RUN_ROOT}/target-first"' in gate
    assert 'SECOND_TARGET="${RUN_ROOT}/target-second"' in gate
    assert 'diff -ru "${FIRST_STAGE}/generated" "${SECOND_STAGE}/generated"' in gate
    assert 'cmp -s "${FIRST_STAGE}/codegen_parity_summary.json"' in gate
    assert '--codegen-root "${codegen_root}"' in gate
    assert '--source-root "${source_root}"' in gate
    assert "two clean Android binding generations produced different bytes" in gate
    assert "two clean Android parity summaries disagreed" in gate


def test_android_codegen_gate_obeys_shared_cargo_policy() -> None:
    """Every reachable Android generator Cargo call uses the shared policy."""

    gate = read("ci/check_android_codegen.sh")
    proxy = read("scripts/sumeragi_release_cargo_proxy.sh")
    makefile = read("Makefile")
    replay = read("scripts/android_codegen_replay_sorafs_fixture.py")

    assert 'source "${PROCESS_POLICY}"' in gate
    assert "run_cargo run" in gate
    assert "--locked" in gate
    assert "--offline" in gate
    assert "make android-codegen-verify" not in gate
    assert "CARGO_TARGET_DIR:-target" not in gate
    assert 'require_external_cargo_target_dir "${REPO_ROOT}"' in proxy
    assert 'run_cargo "$@"' in proxy
    assert "cargo run --locked -p norito_codegen_exporter" not in makefile
    assert "sumeragi_release_cargo_proxy.sh run --locked --offline" in makefile
    assert "-p norito_codegen_exporter --bin norito_codegen_exporter --features dev-tools" in makefile
    assert '"--locked",\n        "--offline",' in replay
    assert "CARGO_BIN" not in replay
    assert "require_policy_cargo_proxy" in replay

    for relative in (
        "ci/check_android_codegen.sh",
        "scripts/sumeragi_release_cargo_proxy.sh",
        "scripts/android_codegen_replay_sorafs_fixture.py",
        "scripts/android_codegen_docs.py",
        "scripts/check_android_codegen_parity.py",
        "scripts/seal_workspace_source.py",
        "tools/openapi/scripts/provision-openapi-cargo-lock.mjs",
    ):
        assert not has_forbidden_process_control(read(relative)), relative


@pytest.mark.parametrize("status", [0, 37])
def test_android_replay_selects_exporter_and_preserves_cargo_failure(
    tmp_path: Path, status: int,
) -> None:
    """Execute the actual replay prefix without building or fabricating artifacts."""
    gate = read("ci/check_android_codegen.sh")
    start = gate.index("run_replay() {\n")
    replay = gate[start:gate.index("\n}\n", start) + 3]
    source, target, stage = (tmp_path / name for name in ("source root", "target", "stage"))
    for directory in (source, target, stage):
        directory.mkdir()
    arguments = tmp_path / "arguments"
    context = tmp_path / "context"
    boundaries = tmp_path / "boundaries"
    script = r'''
set -euo pipefail
require_external_cargo_target_dir() { test "$1" = "$SOURCE_ROOT"; }
release_gate_boundary() { printf '%s\n' "$1" >> "$BOUNDARY_LOG"; }
run_cargo() {
  printf '%s\0' "$@" > "$ARGUMENT_LOG"
  printf '%s\n' "$PWD" "$CARGO_TARGET_DIR" "$TMPDIR" > "$CONTEXT_LOG"
  printf 'exporter stdout\n'
  printf 'exporter stderr\n' >&2
  return "$GENERATOR_STATUS"
}
# Stop at the first output-validation boundary: this is command routing, not
# a substitute publisher or a claim that generated artifacts were validated.
validate_regular_tree() { exit 0; }
'''
    result = subprocess.run(
        ["bash", "-c", script + replay + '\nrun_replay "$SOURCE_ROOT" "$TARGET_ROOT" "$STAGE_ROOT"\n'],
        env={**os.environ, "SOURCE_ROOT": str(source), "TARGET_ROOT": str(target),
             "STAGE_ROOT": str(stage), "ARGUMENT_LOG": str(arguments),
             "CONTEXT_LOG": str(context), "BOUNDARY_LOG": str(boundaries),
             "GENERATOR_STATUS": str(status)},
        capture_output=True, text=True, check=False,
    )
    assert result.returncode == status, result.stderr
    assert result.stdout == "exporter stdout\n"
    assert result.stderr == "exporter stderr\n"
    assert arguments.read_bytes().split(b"\0") == [
        b"run", b"--locked", b"--offline", b"-p", b"norito_codegen_exporter",
        b"--bin", b"norito_codegen_exporter", b"--features", b"dev-tools",
        b"--", b"--out", os.fsencode(stage / "codegen"), b"",
    ]
    assert context.read_text().splitlines() == [str(source), str(target), str(stage / "tmp")]
    expected = ["android-codegen:before-export"]
    if status == 0:
        expected.append("android-codegen:after-export")
    assert boundaries.read_text().splitlines() == expected


def test_android_codegen_gate_owns_authenticated_release_channels() -> None:
    """Standalone runs create both channels; inherited runs require both."""

    gate = read("ci/check_android_codegen.sh")
    assert (
        'if [[ -z "${IROHA_RELEASE_ARTIFACT_ROOT:-}" \\\n'
        '  && -z "${IROHA_RELEASE_CANCEL_REQUEST_PATH:-}" ]]; then'
    ) in gate
    assert (
        'elif [[ -z "${IROHA_RELEASE_ARTIFACT_ROOT:-}" \\\n'
        '  || -z "${IROHA_RELEASE_CANCEL_REQUEST_PATH:-}" ]]; then'
    ) in gate
    assert (
        "IROHA_RELEASE_ARTIFACT_ROOT and "
        "IROHA_RELEASE_CANCEL_REQUEST_PATH must be supplied together"
    ) in gate
    assert 'require_external_release_artifact_root "${ROOT_DIR}"' in gate
    assert '"release cancellation marker parent"' in gate
    assert gate.count("require_disjoint_release_roots") == 2
    assert gate.rindex('require_disjoint_release_roots "${ROOT_DIR}"') < gate.index(
        'release_gate_boundary "android-codegen:channels-ready"'
    )
    assert 'release_gate_boundary "android-codegen:channels-ready"' in gate
    assert "[android-codegen] authenticated artifact root" in gate
    assert "[android-codegen] cooperative cancellation marker" in gate
    assert (
        'EVIDENCE_DIR="$(mktemp -d '
        '"${IROHA_RELEASE_ARTIFACT_ROOT}/android-codegen.XXXXXX")"'
    ) in gate
    assert 'require_release_artifact_directory "${EVIDENCE_DIR}"' in gate
    assert 'LOG_PATH="${EVIDENCE_DIR}/android-codegen.log"' in gate

    before = gate.index(
        'release_gate_boundary "android-codegen:before-completion-publication"'
    )
    receipt = gate.index('"${EVIDENCE_DIR}/COMPLETED.json"')
    after = gate.index(
        'release_gate_boundary "android-codegen:after-completion-publication"'
    )
    assert before < receipt < after


def test_android_process_control_scan_catches_reachable_mutations() -> None:
    """Whitespace and API spelling changes cannot bypass the focused scan."""

    mutations = (
        'kill "$child_pid"',
        'pkill -TERM cargo',
        'renice 10 "$child_pid"',
        'timeout 60 command cargo',
        "os.kill(child_pid, 9)",
        "os.killpg(group_id, 9)",
        "killpg(group_id, 9)",
        "child.terminate()",
        "child.kill()",
        "subprocess.Popen(command, start_new_session=True)",
        "child.wait(timeout = 60)",
        "child.communicate(\n    timeout=60)",
        "subprocess.run(command,\n    timeout=60)",
        "signal.SIGSTOP",
        "signal.SIGTERM",
        "signal.SIGKILL",
    )
    for mutation in mutations:
        assert has_forbidden_process_control(f"safe_prefix\n{mutation}\n"), mutation

    assert not has_forbidden_process_control(
        "# Cancellation is cooperative and checked only between commands.\n"
    )


def test_android_codegen_gate_fails_on_missing_or_extra_outputs() -> None:
    """Every tracked output and the mandatory parity/hash artifacts fail closed."""

    gate = read("ci/check_android_codegen.sh")
    assert "status --porcelain=v1 --untracked-files=all" in gate
    assert "immutable replay source identity changed" in gate
    assert '"${generated_root}/codegen_hash_tree.json"' in gate
    assert '"${generated_root}/codegen_manifest_metadata.json"' in gate
    assert '"${summary_path}"' in gate
    assert 'if [[ ! -f "${required}" || -L "${required}" ]]' in gate
    assert 'if [[ -f "${HASH_TREE_SOURCE}" ]]' not in gate
    assert 'diff -ru "${ROOT_DIR}/${DOCS_REL}" "${FIRST_STAGE}/generated"' in gate
    assert 'cmp -s "${ROOT_DIR}/${SUMMARY_REL}"' in gate


def test_android_codegen_archive_has_canonical_reproducible_metadata() -> None:
    """The staged archive must not inherit timestamps, owners, modes, or links."""

    gate = read("ci/check_android_codegen.sh")
    for marker in (
        'gzip.GzipFile(filename="", mode="wb", fileobj=raw, mtime=0)',
        "format=tarfile.PAX_FORMAT",
        "info.uid = 0",
        "info.gid = 0",
        'info.uname = ""',
        'info.gname = ""',
        "info.mtime = 0",
        "Android generated-doc archive must not contain symlinks",
    ):
        assert marker in gate
    assert gate.count('build_deterministic_archive "${') == 2
    assert 'cmp -s "${FIRST_ARCHIVE}" "${SECOND_ARCHIVE}"' in gate
    assert "two clean Android documentation archives produced different bytes" in gate
    assert "tar -czf" not in gate
    assert "rm -rf" not in gate
    assert "worktree remove" not in gate
    assert 'EVIDENCE_DIR="$(mktemp -d "${IROHA_RELEASE_ARTIFACT_ROOT}/' in gate


def test_openapi_workflow_executes_binding_replay_after_openapi_replay() -> None:
    """The canonical release-input workflow must actually execute both gates."""

    workflow = read(".github/workflows/openapi.yml")
    openapi = workflow.index("run: bash ci/check_openapi_spec.sh")
    bindings = workflow.index("run: bash ci/check_android_codegen.sh")
    assert openapi < bindings
    assert "timeout-minutes:" not in workflow
    assert "cancel-in-progress: false" in workflow
    assert "cancel-in-progress: true" not in workflow


def test_canonical_job_provisions_the_replay_toolchain_before_offline_steps() -> None:
    """The dependency's own rust-toolchain.toml must not select the compiler."""

    workflow = read(".github/workflows/openapi.yml").split("  canonical-spec:", 1)[1]
    setup = workflow.index("Prepare the pinned offline replay tools")
    assert workflow.index("provision-openapi-cargo-lock.mjs pin") < setup
    assert setup < workflow.index("run: bash ci/check_openapi_spec.sh")
    assert setup < workflow.index("run: bash ci/check_android_codegen.sh")
    prepare = workflow[setup:].split("\n      - ", 1)[0]
    assert "rust-toolchain.toml" in prepare
    assert 'RUSTUP_AUTO_INSTALL: "0"' in workflow
    for tool in ("cargo", "rustc", "rustdoc"):
        assert f'$(rustup which --toolchain "$channel" {tool})' in prepare
    for name in ("IROHA_RELEASE_CARGO_BIN", "RUSTC", "RUSTDOC", "RUSTUP_TOOLCHAIN"):
        assert f'"{name}=' in prepare
    assert '"$GITHUB_ENV"' in prepare
    assert '"$cargo_bin" fetch --locked' in prepare


@pytest.mark.parametrize(
    ("gate", "variable", "stem"),
    [
        ("ci/check_android_codegen.sh", "RUN_ROOT", "iroha-android-codegen"),
        ("ci/check_openapi_spec.sh", "OPENAPI_RUN_ROOT", "iroha-openapi-check"),
    ],
)
def test_linux_replays_use_the_authenticated_system_temp_base(
    gate: str, variable: str, stem: str
) -> None:
    """Exercise just the directory selection without cloning sources or starting Cargo."""

    workflow = read(".github/workflows/openapi.yml").split("  canonical-spec:", 1)[1]
    assert "IROHA_RELEASE_TEMP_BASE: /tmp" in workflow
    source = read(gate)
    start = source.index('if [[ "${IROHA_RELEASE_TEMP_BASE:-}" == /tmp ]]')
    stop = source.index(f'chmod 700 "${{{variable}}}"', start)
    selection = source[start:stop]
    assert 'require_disjoint_release_roots' in source
    assert 'require_external_release_artifact_root' in source
    probe = (
        'mktemp() { printf "%s" "$2"; }\n'
        + selection
        + f'printf "%s" "${{{variable}}}"'
    )
    for base in ("/tmp", "/private/tmp"):
        result = subprocess.run(
            ["bash", "-euc", probe],
            env={**os.environ, "IROHA_RELEASE_TEMP_BASE": base},
            check=True,
            text=True,
            capture_output=True,
        )
        assert result.stdout == f"{base}/{stem}.XXXXXX"


def test_android_codegen_owner_doc_describes_authenticated_completion() -> None:
    owner_doc = read("specs/sdk/android/manifest_codegen_parity.md")

    assert "all-or-none" in owner_doc
    assert "authenticated artifact/cancellation channel pair" in owner_doc
    assert "both" in owner_doc
    assert "final `COMPLETED.json` receipt" in owner_doc
    assert "never interrupt an in-flight child" in owner_doc


def test_android_parity_summary_is_tracked_and_matches_the_release_tree(
    tmp_path: Path,
) -> None:
    """An ignored local file cannot satisfy the release summary comparison."""

    relative = "artifacts/android/codegen_parity_summary.json"
    gate = read("ci/check_android_codegen.sh")
    environment = {key: value for key, value in os.environ.items() if not key.startswith("GIT_")}
    environment.update(GIT_CONFIG_GLOBAL=os.devnull, GIT_CONFIG_NOSYSTEM="1")

    def git(*args: str, check: bool = True) -> subprocess.CompletedProcess[str]:
        return subprocess.run(
            ["git", *args], cwd=tmp_path, env=environment, capture_output=True,
            text=True, check=check,
        )

    git("init", "-q")
    (tmp_path / ".gitignore").write_text(read(".gitignore"), encoding="utf-8")
    git("add", ".gitignore")
    summary = tmp_path / relative
    summary.parent.mkdir(parents=True)
    summary.write_bytes(b'{"status":"ok"}')
    assert git("check-ignore", "--no-index", relative, check=False).returncode == 1
    assert git(
        "check-ignore", "--no-index", "artifacts/android/local.log", check=False
    ).returncode == 0
    missing = git("write-tree").stdout.strip()
    git("add", relative)
    tree = git("write-tree").stdout.strip()
    assert missing != tree
    start = gate.index("verify_summary_input() {")
    end = gate.index("\n}", start) + 2
    function = gate[start:end]
    assert gate.count('\nverify_summary_input\n') == 1
    assert gate.index('\nverify_summary_input\n') < gate.index(
        'cmp -s "${ROOT_DIR}/${SUMMARY_REL}"'
    )

    def accepted(selected: str) -> bool:
        result = subprocess.run(
            ["/bin/bash", "-c", "set -euo pipefail\n" + function + "\nverify_summary_input"],
            cwd=tmp_path, capture_output=True, check=False,
            env=dict(environment, ROOT_DIR=str(tmp_path), HEAD_TREE=selected, SUMMARY_REL=relative),
        )
        return result.returncode == 0

    assert accepted(tree)
    assert not accepted(missing)
    summary.write_bytes(b'{"status":"no"}')
    assert not accepted(tree)
    summary.write_bytes(b'{"status":"ok"}')
    summary.chmod(0o755)
    git("update-index", "--chmod=+x", relative)
    assert not accepted(git("write-tree").stdout.strip())
    summary.rename(tmp_path / "actual.json")
    summary.symlink_to(tmp_path / "actual.json")
    assert not accepted(tree)
    summary.unlink()
    assert not accepted(tree)


def test_android_checked_in_hash_tree_matches_generated_docs(tmp_path: Path) -> None:
    """Repeat the gate's hash projection over the tracked files without invoking Cargo."""
    docs = REPO_ROOT / "specs/sdk/android/generated"
    stage = tmp_path / "generated"
    shutil.copytree(docs, stage, symlinks=True)
    output = stage / "codegen_hash_tree.json"
    output.unlink()
    gate = read("ci/check_android_codegen.sh")
    start = gate.index("write_hash_tree() {")
    end = gate.index("run_replay() {", start)
    command = gate[start:end] + '\nwrite_hash_tree "$1" "$2"'
    subprocess.run(["bash", "-eu", "-c", command, "hash-tree", stage, output], check=True)
    assert output.read_bytes() == (docs / output.name).read_bytes()
