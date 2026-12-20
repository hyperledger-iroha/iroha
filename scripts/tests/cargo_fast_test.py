"""Regression tests for the local Cargo acceleration wrapper."""

from __future__ import annotations

import json
import os
import shutil
import sys
import re
import subprocess
import textwrap
from pathlib import Path

import pytest


REPO_ROOT = Path(__file__).resolve().parents[2]
SCRIPT = REPO_ROOT / "scripts" / "cargo_fast.sh"
CONTROLLED_ENV_VARS = (
    "CI",
    "CARGO_BUILD_JOBS",
    "CARGO_BUILD_RUSTC_WRAPPER",
    "CARGO_FAST_TEST_CONFIG_WRAPPER",
    "CARGO_BUILD_TARGET",
    "CARGO_BUILD_TARGET_DIR",
    "CARGO_BUILD_BUILD_DIR",
    "CARGO_HOME",
    "CARGO_FAST_TEST_METADATA",
    "CARGO_FAST_RESOLUTION_CAPTURE",
    "CARGO_ENCODED_RUSTFLAGS",
    "CARGO_FAST_TARGET_ROOT",
    "CARGO_FAST_TIMINGS",
    "CARGO_FAST_PARALLEL_FRONTEND_THREADS",
    "CARGO_FAST_INNER_RUSTC_WRAPPER",
    "RUSTC_BOOTSTRAP",
    "CARGO_FAST_TEST_WORKSPACE_MANIFEST",
    "CARGO_FAST_TEST_FORBID_LOCATE",
    "CARGO_INCREMENTAL",
    "CARGO_PROFILE_BENCH_BUILD_OVERRIDE_CODEGEN_UNITS",
    "CARGO_PROFILE_BENCH_CODEGEN_UNITS",
    "CARGO_PROFILE_DEV_DEBUG",
    "CARGO_PROFILE_DEV_BUILD_OVERRIDE_CODEGEN_UNITS",
    "CARGO_PROFILE_DEV_CODEGEN_UNITS",
    "CARGO_PROFILE_RELEASE_BUILD_OVERRIDE_CODEGEN_UNITS",
    "CARGO_PROFILE_RELEASE_CODEGEN_UNITS",
    "CARGO_PROFILE_TEST_DEBUG",
    "CARGO_PROFILE_TEST_BUILD_OVERRIDE_CODEGEN_UNITS",
    "CARGO_PROFILE_TEST_CODEGEN_UNITS",
    "CARGO_TARGET_DIR",
    "CARGO_TARGET_AARCH64_UNKNOWN_LINUX_GNU_LINKER",
    "CMAKE_BUILD_PARALLEL_LEVEL",
    "GITHUB_ACTIONS",
    "IROHA_GIT_COMMIT_HASH",
    "IROHA_ZIG_BINARY",
    "CARGO_ZIGBUILD_ZIG_PATH",
    "CARGO_ZIGBUILD_PYTHON_PATH",
    "CARGO_FAST_TEST_ZIGBUILD_ALIAS",
    "CARGO_FAST_TEST_DRIVER",
    "CC_ENABLE_DEBUG_OUTPUT",
    "RUST_TEST_THREADS",
    "RUSTC_WRAPPER",
    "RUSTFLAGS",
    "SCCACHE_DIR",
    "VERGEN_GIT_SHA",
)

@pytest.fixture(autouse=True)
def hermetic_wrapper_checkout(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> None:
    checkout = tmp_path / "checkout"
    scripts = checkout / "scripts"
    scripts.mkdir(parents=True)
    for name in (
        "cargo_fast.sh",
        "check_cargo_target_owner.py",
        "cargo_zigbuild_linux.sh",
        "zig_linux_gnu.py",
        "rustc_incremental.sh",
        "rustc_parallel_frontend.sh",
    ):
        shutil.copy2(REPO_ROOT / "scripts" / name, scripts / name)
    (checkout / "Cargo.toml").write_text("[workspace]\nmembers = []\n", encoding="utf-8")
    monkeypatch.setattr(sys.modules[__name__], "REPO_ROOT", checkout)
    monkeypatch.setattr(sys.modules[__name__], "SCRIPT", scripts / "cargo_fast.sh")


INHERITED_SINGLE_WORKER_FINGERPRINT = {
    "CARGO_BUILD_JOBS": "1",
    "CARGO_INCREMENTAL": "0",
    "CARGO_PROFILE_DEV_CODEGEN_UNITS": "1",
    "CARGO_PROFILE_DEV_BUILD_OVERRIDE_CODEGEN_UNITS": "1",
    "CARGO_PROFILE_TEST_CODEGEN_UNITS": "1",
    "CARGO_PROFILE_TEST_BUILD_OVERRIDE_CODEGEN_UNITS": "1",
    "CARGO_PROFILE_RELEASE_CODEGEN_UNITS": "1",
    "CARGO_PROFILE_RELEASE_BUILD_OVERRIDE_CODEGEN_UNITS": "1",
    "CARGO_PROFILE_BENCH_CODEGEN_UNITS": "1",
    "CARGO_PROFILE_BENCH_BUILD_OVERRIDE_CODEGEN_UNITS": "1",
    "CMAKE_BUILD_PARALLEL_LEVEL": "1",
}


def _write_executable(path: Path, source: str) -> None:
    path.write_text(textwrap.dedent(source).lstrip(), encoding="utf-8")
    path.chmod(0o755)


def _run_wrapper(
    tmp_path: Path,
    *arguments: str,
    extra_env: dict[str, str] | None = None,
    binaries: dict[str, str] | None = None,
    script_name: str | None = None,
) -> tuple[subprocess.CompletedProcess[str], dict[str, str], list[str]]:
    fake_bin = tmp_path / "bin"
    fake_bin.mkdir(exist_ok=True)
    capture = tmp_path / "cargo-capture.txt"
    _write_executable(
        fake_bin / "cargo",
        r"""
        #!/usr/bin/env python3
        import json, os, pathlib, subprocess, sys
        args = sys.argv[1:]
        if "locate-project" in args:
            if os.environ.get("CARGO_FAST_TEST_FORBID_LOCATE"):
                raise SystemExit("redundant workspace lookup")
            manifest = args[args.index("--manifest-path") + 1]
            print(os.environ.get("CARGO_FAST_TEST_WORKSPACE_MANIFEST", manifest))
        elif "metadata" in args:
            if os.environ.get("CARGO_FAST_RESOLUTION_CAPTURE"):
                pathlib.Path(os.environ["CARGO_FAST_RESOLUTION_CAPTURE"]).write_text(json.dumps(args))
            manifest = args[args.index("--manifest-path") + 1]
            root = pathlib.Path(os.environ.get("CARGO_FAST_TEST_WORKSPACE_MANIFEST", manifest)).parent
            target = os.environ.get("CARGO_TARGET_DIR", os.environ.get("CARGO_BUILD_TARGET_DIR", str(root / "target")))
            build = os.environ.get("CARGO_BUILD_BUILD_DIR")
            for index, argument in enumerate(args):
                if argument != "--config":
                    continue
                value = args[index + 1]
                if value.startswith("build.target-dir="):
                    target = json.loads(value.split("=", 1)[1])
                elif value.startswith("build.build-dir="):
                    build = json.loads(value.split("=", 1)[1])
            target = str(pathlib.Path(target).absolute())
            build = str(pathlib.Path(build).absolute()) if build else target
            print(os.environ.get("CARGO_FAST_TEST_METADATA", json.dumps({"version": 1, "workspace_root": str(root), "target_directory": target, "build_directory": build})))
        else:
            if args[0] == "zigbuild" and os.environ.get("CARGO_FAST_TEST_ZIGBUILD_ALIAS"):
                raise SystemExit("unexpected Cargo alias expansion")
            if os.environ.get("CARGO_FAST_TEST_CONFIG_WRAPPER"):
                # The fixture has one JSON-quoted TOML string. Model Cargo's
                # documented empty-environment override, then dispatch it.
                config = pathlib.Path(os.environ["HOME"]) / ".cargo/config.toml"
                configured = json.loads(config.read_text().split("=", 1)[1].strip())
                wrapper = os.environ.get("RUSTC_WRAPPER", os.environ.get("CARGO_BUILD_RUSTC_WRAPPER", configured))
                if wrapper:
                    result = subprocess.run([wrapper, "rustc", "--version"], check=False)
                    if result.returncode:
                        sys.exit(result.returncode)
            with open(os.environ["CARGO_FAST_CAPTURE"], "w") as stream:
                for name, value in os.environ.items():
                    print(name + "=" + value, file=stream)
                print("__CARGO_FAST_ARGS__", file=stream)
                print("\n".join(args), file=stream)
            sys.exit(int(os.environ.get("CARGO_FAST_TEST_COMMAND_EXIT", "0")))
        """,
    )
    for name, source in (binaries or {}).items():
        _write_executable(fake_bin / name, source)

    environment = os.environ.copy()
    for name in CONTROLLED_ENV_VARS:
        environment.pop(name, None)
    environment.update(
        {
            "CARGO_FAST_CAPTURE": str(capture),
            "HOME": str(tmp_path / "home"),
            "PATH": os.pathsep.join((str(fake_bin), "/usr/bin", "/bin")),
        }
    )
    if extra_env:
        environment.update(extra_env)

    result = subprocess.run(
        ["/bin/bash", str(SCRIPT if script_name is None else SCRIPT.with_name(script_name)), *arguments],
        cwd=REPO_ROOT,
        env=environment,
        check=False,
        capture_output=True,
        text=True,
    )

    if not capture.exists():
        return result, {}, []
    lines = capture.read_text(encoding="utf-8").splitlines()
    marker = lines.index("__CARGO_FAST_ARGS__")
    cargo_environment = dict(
        line.split("=", 1) for line in lines[:marker] if "=" in line
    )
    return result, cargo_environment, lines[marker + 1 :]


def test_default_preserves_cargo_arguments_and_profile_defaults(tmp_path: Path) -> None:
    result, environment, cargo_arguments = _run_wrapper(
        tmp_path,
        "--no-sccache",
        "--",
        "check",
        "-p",
        "iroha core",
        "--all-targets",
    )

    assert result.returncode == 0, result.stderr
    assert cargo_arguments == ["check", "-p", "iroha core", "--all-targets"]
    assert "CARGO_TARGET_DIR" not in environment
    assert "CARGO_BUILD_JOBS" not in environment
    assert "CARGO_INCREMENTAL" not in environment
    assert "VERGEN_GIT_SHA" not in environment
    assert "IROHA_GIT_COMMIT_HASH" not in environment
    assert "RUSTFLAGS" not in environment
    assert "CARGO_TARGET_DIR=workspace-default" in result.stdout
    assert "CARGO_BUILD_JOBS=cargo-default" in result.stdout
    assert "linker=system-default" in result.stdout


def test_node_set_checks_node_leaves_in_one_invocation(tmp_path: Path) -> None:
    result, _environment, cargo_arguments = _run_wrapper(
        tmp_path, "--no-sccache", "--node-set"
    )

    assert result.returncode == 0, result.stderr
    assert cargo_arguments == [
        "check",
        "-p",
        "irohad_lib",
        "-p",
        "iroha_cli_lib",
        "-p",
        "irohad",
        "-p",
        "iroha_cli",
        "-p",
        "iroha_torii",
        "-p",
        "iroha_kagami",
        "--lib",
        "--bins",
    ]


def test_node_set_appends_forwarded_cargo_arguments(tmp_path: Path) -> None:
    result, _environment, cargo_arguments = _run_wrapper(
        tmp_path, "--no-sccache", "--node-set", "--", "--message-format", "short"
    )

    assert result.returncode == 0, result.stderr
    assert cargo_arguments[:15] == [
        "check",
        "-p",
        "irohad_lib",
        "-p",
        "iroha_cli_lib",
        "-p",
        "irohad",
        "-p",
        "iroha_cli",
        "-p",
        "iroha_torii",
        "-p",
        "iroha_kagami",
        "--lib",
        "--bins",
    ]
    assert cargo_arguments[15:] == ["--message-format", "short"]


def test_cargo_replaces_wrapper_process_and_preserves_its_exit(tmp_path: Path) -> None:
    fake_bin = tmp_path / "bin"
    fake_bin.mkdir()
    pid_file = tmp_path / "cargo.pid"
    metadata = json.dumps({"version": 1, "workspace_root": str(REPO_ROOT),
                           "target_directory": str(REPO_ROOT / "target"),
                           "build_directory": str(REPO_ROOT / "target")})
    _write_executable(fake_bin / "cargo", f"""#!/bin/sh
if [ "$1" = metadata ]; then printf '%s\\n' '{metadata}'; exit 0; fi
if [ "$1" = locate-project ]; then printf '%s\\n' '{REPO_ROOT / "Cargo.toml"}'; exit 0; fi
printf '%s\\n' "$$" > "$PID_FILE"
exit 37
""")
    environment = os.environ.copy()
    for name in CONTROLLED_ENV_VARS:
        environment.pop(name, None)
    environment.update({"PATH": f"{fake_bin}:/usr/bin:/bin", "PID_FILE": str(pid_file)})
    process = subprocess.Popen(
        ["/bin/bash", str(SCRIPT), "--no-sccache", "--", "check"],
        cwd=REPO_ROOT, env=environment, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True,
    )
    _, stderr = process.communicate(timeout=30)
    assert process.returncode == 37, stderr
    assert int(pid_file.read_text(encoding="utf-8").strip()) == process.pid


def test_default_clears_exact_local_inherited_single_worker_fingerprint(
    tmp_path: Path,
) -> None:
    result, environment, _ = _run_wrapper(
        tmp_path,
        "--no-sccache",
        "--",
        "check",
        extra_env={**INHERITED_SINGLE_WORKER_FINGERPRINT, "RUST_TEST_THREADS": "1"},
    )

    assert result.returncode == 0, result.stderr
    for name in INHERITED_SINGLE_WORKER_FINGERPRINT:
        assert name not in environment
    assert environment["RUST_TEST_THREADS"] == "1"
    assert "cleared inherited local single-worker build limits" in result.stdout
    assert "CARGO_BUILD_JOBS=cargo-default" in result.stdout


def test_preserve_build_limits_keeps_exact_inherited_fingerprint(
    tmp_path: Path,
) -> None:
    result, environment, _ = _run_wrapper(
        tmp_path,
        "--no-sccache",
        "--preserve-build-limits",
        "--",
        "check",
        extra_env=INHERITED_SINGLE_WORKER_FINGERPRINT,
    )

    assert result.returncode == 0, result.stderr
    for name, value in INHERITED_SINGLE_WORKER_FINGERPRINT.items():
        assert environment[name] == value
    assert "cleared inherited local single-worker build limits" not in result.stdout
    assert "CARGO_BUILD_JOBS=1" in result.stdout


def test_partial_inherited_build_limits_are_preserved(tmp_path: Path) -> None:
    partial_fingerprint = dict(INHERITED_SINGLE_WORKER_FINGERPRINT)
    partial_fingerprint.pop("CARGO_PROFILE_BENCH_BUILD_OVERRIDE_CODEGEN_UNITS")
    result, environment, _ = _run_wrapper(
        tmp_path,
        "--no-sccache",
        "--",
        "check",
        extra_env=partial_fingerprint,
    )

    assert result.returncode == 0, result.stderr
    for name, value in partial_fingerprint.items():
        assert environment[name] == value
    assert "cleared inherited local single-worker build limits" not in result.stdout


def test_ci_keeps_exact_inherited_build_limits(tmp_path: Path) -> None:
    result, environment, _ = _run_wrapper(
        tmp_path,
        "--no-sccache",
        "--",
        "check",
        extra_env={**INHERITED_SINGLE_WORKER_FINGERPRINT, "CI": "true"},
    )

    assert result.returncode == 0, result.stderr
    for name, value in INHERITED_SINGLE_WORKER_FINGERPRINT.items():
        assert environment[name] == value
    assert environment["CI"] == "true"
    assert "cleared inherited local single-worker build limits" not in result.stdout


def test_explicit_wrapper_limits_replace_the_cleared_inherited_values(
    tmp_path: Path,
) -> None:
    result, environment, _ = _run_wrapper(
        tmp_path,
        "--no-sccache",
        "--jobs",
        "7",
        "--incremental",
        "--",
        "check",
        extra_env=INHERITED_SINGLE_WORKER_FINGERPRINT,
    )

    assert result.returncode == 0, result.stderr
    assert environment["CARGO_BUILD_JOBS"] == "7"
    assert environment["CARGO_INCREMENTAL"] == "1"
    for name in INHERITED_SINGLE_WORKER_FINGERPRINT:
        if name not in {"CARGO_BUILD_JOBS", "CARGO_INCREMENTAL"}:
            assert name not in environment
    assert "cleared inherited local single-worker build limits" in result.stdout


@pytest.mark.parametrize(
    ("flag", "expected"),
    (("--incremental", "1"), ("--no-incremental", "0")),
)
def test_incremental_mode_is_explicit(
    tmp_path: Path, flag: str, expected: str
) -> None:
    result, environment, _ = _run_wrapper(
        tmp_path, "--no-sccache", flag, "--", "test", "-p", "iroha_core"
    )

    assert result.returncode == 0, result.stderr
    assert environment["CARGO_INCREMENTAL"] == expected
    assert f"CARGO_INCREMENTAL={expected}" in result.stdout


def test_incremental_modes_are_mutually_exclusive(tmp_path: Path) -> None:
    result, _, _ = _run_wrapper(
        tmp_path,
        "--incremental",
        "--no-incremental",
        "--",
        "test",
    )

    assert result.returncode != 0
    assert "cannot be used together" in result.stderr


def test_target_slot_is_stable_and_repository_local(tmp_path: Path) -> None:
    result, environment, _ = _run_wrapper(
        tmp_path,
        "--no-sccache",
        "--target-slot",
        "core-tests_1",
        "--",
        "test",
    )

    assert result.returncode == 0, result.stderr
    assert environment["CARGO_TARGET_DIR"] == str(
        REPO_ROOT / "target" / "cargo-fast" / "core-tests_1"
    )


@pytest.mark.parametrize("slot", ("", ".", "..", "../escape", "a/b", "two words"))
def test_target_slot_rejects_unsafe_names(tmp_path: Path, slot: str) -> None:
    result, _, _ = _run_wrapper(
        tmp_path, "--target-slot", slot, "--", "check"
    )

    assert result.returncode != 0
    assert "--target-slot must contain only" in result.stderr


def test_target_slot_and_target_dir_are_mutually_exclusive(tmp_path: Path) -> None:
    result, _, _ = _run_wrapper(
        tmp_path,
        "--target-slot",
        "core",
        "--target-dir",
        str(tmp_path / "target"),
        "--",
        "check",
    )

    assert result.returncode != 0
    assert "cannot be used together" in result.stderr


def test_target_slot_root_can_be_persisted_outside_the_checkout(tmp_path: Path) -> None:
    target_root = tmp_path / "persistent-targets"
    result, environment, _ = _run_wrapper(
        tmp_path,
        "--no-sccache",
        "--target-slot",
        "routine",
        "--",
        "check",
        extra_env={"CARGO_FAST_TARGET_ROOT": str(target_root)},
    )

    assert result.returncode == 0, result.stderr
    assert environment["CARGO_TARGET_DIR"] == str(target_root / "routine")


@pytest.mark.parametrize("selector", (
    ("--manifest-path", "{}"), ("--manifest-path={}",),
    ("-m", "{}"), ("-m={}",), ("-m{}",),
    ("-vvm", "{}"), ("-qrm={}",), ("-vrm{}",),
))
def test_foreign_manifest_cannot_reuse_wrapper_target(tmp_path: Path, selector: tuple[str, ...]) -> None:
    frozen = tmp_path / "frozen"
    frozen.mkdir()
    manifest = frozen / "Cargo.toml"
    manifest.write_text("[workspace]\nmembers = []\n", encoding="utf-8")
    flags = [arg.format(manifest) for arg in selector]
    result, captured, _ = _run_wrapper(
        tmp_path, "--no-sccache", "--print-env", "--", "check", *flags,
        "--target-dir", "target",
    )
    assert result.returncode != 0
    assert "belongs to another source tree" in result.stderr
    assert not captured


def test_short_manifest_preserves_prefix_values_and_forwarded_arguments(tmp_path: Path) -> None:
    capture = tmp_path / "resolution.json"
    manifest = REPO_ROOT / "member=one" / "Cargo.toml"
    manifest.parent.mkdir()
    manifest.write_text("[workspace]\n", encoding="utf-8")
    arguments = ["+1.99.1", "--config", "net.offline=true", "test",
                 "-pmodel", "-Fmemory", "-qm" + str(manifest), "--", "-m", "ignored"]
    result, _, forwarded = _run_wrapper(
        tmp_path, "--no-sccache", "--", *arguments,
        extra_env={"CARGO_FAST_RESOLUTION_CAPTURE": str(capture)},
    )
    assert result.returncode == 0, result.stderr
    assert forwarded == arguments
    query = json.loads(capture.read_text(encoding="utf-8"))
    assert query[:3] == arguments[:3]
    assert query[-2:] == ["--manifest-path", str(manifest)]


@pytest.mark.parametrize("selectors", (
    ("-m",), ("-vm=",), ("-qrm", "--offline"),
    ("--manifest-path=Cargo.toml", "-m", "other/Cargo.toml"),
    ("-vmother/Cargo.toml", "--manifest-path", "Cargo.toml"),
    ("-mCargo.toml", "-m=Cargo.toml"),
))
def test_invalid_manifest_selector_stops_before_metadata(tmp_path: Path, selectors: tuple[str, ...]) -> None:
    capture = tmp_path / "resolution.json"
    result, captured, _ = _run_wrapper(
        tmp_path, "--no-sccache", "--", "check", *selectors,
        extra_env={"CARGO_FAST_RESOLUTION_CAPTURE": str(capture)},
    )
    assert result.returncode != 0
    assert "manifest" in result.stderr
    assert not captured and not capture.exists()


@pytest.mark.parametrize("flags", (("-C", "elsewhere"), ("-Celsewhere",)))
def test_cargo_directory_override_requires_selected_wrapper(tmp_path: Path, flags: tuple[str, ...]) -> None:
    result, captured, _ = _run_wrapper(tmp_path, "--no-sccache", "--", *flags, "check")
    assert result.returncode != 0
    assert "does not accept Cargo -C" in result.stderr
    assert not captured


@pytest.mark.parametrize("selection", ("environment", "wrapper", "cargo", "cargo-equals"))
def test_rejects_target_in_another_source_tree_before_cargo(
    tmp_path: Path, selection: str
) -> None:
    foreign = tmp_path / "other-checkout"
    foreign.mkdir()
    (foreign / "Cargo.toml").write_text("[workspace]\nmembers = []\n", encoding="utf-8")
    target = str(foreign / "target")
    arguments = ["--no-sccache"]
    environment = {}
    if selection == "environment":
        environment["CARGO_TARGET_DIR"] = target
    elif selection == "wrapper":
        arguments.extend(("--target-dir", target))
    arguments.extend(("--", "check"))
    if selection == "cargo":
        arguments.extend(("--target-dir", target))
    elif selection == "cargo-equals":
        arguments.append(f"--target-dir={target}")
    result, captured, _ = _run_wrapper(tmp_path, *arguments, extra_env=environment)
    assert result.returncode != 0
    assert "belongs to another source tree" in result.stderr
    assert not captured
    assert not Path(target).exists()  # This check never creates or cleans targets.


def test_forwarded_target_overrides_inherited_target_for_owner_check(tmp_path: Path) -> None:
    foreign = tmp_path / "other-checkout"
    foreign.mkdir()
    (foreign / "Cargo.toml").write_text("[workspace]\n", encoding="utf-8")
    result, _, arguments = _run_wrapper(
        tmp_path, "--no-sccache", "--", "check", "--target-dir", "target",
        extra_env={"CARGO_TARGET_DIR": str(foreign / "target")},
    )
    assert result.returncode == 0, result.stderr
    assert arguments == ["check", "--target-dir", "target"]


def test_program_target_argument_is_not_a_cargo_override(tmp_path: Path) -> None:
    foreign = tmp_path / "other-checkout"
    foreign.mkdir()
    (foreign / "Cargo.toml").write_text("[workspace]\n", encoding="utf-8")
    result, _, arguments = _run_wrapper(
        tmp_path, "--no-sccache", "--", "test", "--", "--target-dir", str(foreign),
    )
    assert result.returncode == 0, result.stderr
    assert arguments == ["test", "--", "--target-dir", str(foreign)]


def test_frozen_source_rejects_ancestor_target_and_symlink(tmp_path: Path) -> None:
    ancestor = tmp_path / "checkout"
    frozen = ancestor / "snapshots" / "frozen"
    frozen.mkdir(parents=True)
    (ancestor / "Cargo.toml").write_text("[workspace]\n", encoding="utf-8")
    (frozen / "Cargo.toml").write_text("[workspace]\n", encoding="utf-8")
    target = ancestor / "target"
    target.mkdir()
    alias = frozen / "target-alias"
    alias.symlink_to(target, target_is_directory=True)
    sentinel = target / "retained-artifact"
    sentinel.write_bytes(b"unchanged warm artifact")
    for selected in (target, alias):
        result = subprocess.run(
            ["/usr/bin/env", "python3", str(REPO_ROOT / "scripts/check_cargo_target_owner.py"),
             "--source-root", str(frozen), "--target-dir", str(selected)],
            check=False, capture_output=True, text=True,
        )
        assert result.returncode != 0
        assert "belongs to another source tree" in result.stderr
        assert sentinel.read_bytes() == b"unchanged warm artifact"


def test_workspace_target_reuses_resolved_owner_after_checking_lane(tmp_path: Path) -> None:
    target = REPO_ROOT / "target" / "cargo-fast" / "same-owner"
    result, _, arguments = _run_wrapper(
        tmp_path, "--no-sccache", "--target-dir", str(target), "--", "check", "--lib",
        extra_env={"CARGO_FAST_TEST_FORBID_LOCATE": "1"},
    )
    assert result.returncode == 0, result.stderr
    assert arguments == ["check", "--lib"]


def test_nested_workspace_is_distinct_but_member_target_has_same_owner(tmp_path: Path) -> None:
    source = tmp_path / "source"
    member = source / "member"
    nested = source / "snapshots" / "frozen"
    member.mkdir(parents=True)
    nested.mkdir(parents=True)
    (source / "Cargo.toml").write_text('[workspace]\nmembers = ["member"]\n', encoding="utf-8")
    (member / "Cargo.toml").write_text(
        '[package]\nname = "owner-test-member"\nversion = "0.1.0"\n[lib]\npath = "lib.rs"\n',
        encoding="utf-8",
    )
    (member / "lib.rs").write_text("", encoding="utf-8")
    (nested / "Cargo.toml").write_text("[workspace]\nmembers = []\n", encoding="utf-8")
    for target, expected in ((nested / "target", 1), (member / "target", 0), (source / "-cache", 0)):
        result = subprocess.run(
            ["/usr/bin/env", "python3", str(REPO_ROOT / "scripts/check_cargo_target_owner.py"),
             "--source-root", str(source), f"--target-dir={target}"],
            check=False, capture_output=True, text=True,
        )
        assert result.returncode == expected, result.stderr
        assert not target.exists()


def test_symlinked_manifest_preserves_cargos_distinct_source_directory(tmp_path: Path) -> None:
    original = tmp_path / "original"
    alias = tmp_path / "alias"
    original.mkdir()
    alias.mkdir()
    (original / "Cargo.toml").write_text(
        '[package]\nname = "manifest-link-owner"\nversion = "0.1.0"\n[lib]\npath = "lib.rs"\n',
        encoding="utf-8",
    )
    (original / "lib.rs").write_text("pub const VALUE: u8 = 1;\n", encoding="utf-8")
    (alias / "lib.rs").write_text("pub const VALUE: u8 = 2;\n", encoding="utf-8")
    (alias / "Cargo.toml").symlink_to(original / "Cargo.toml")
    result = subprocess.run(
        ["/usr/bin/env", "python3", str(REPO_ROOT / "scripts/check_cargo_target_owner.py"),
         "--source-root", str(original), "--manifest-path", str(alias / "Cargo.toml"),
         "--target-dir", str(original / "target")],
        check=False, capture_output=True, text=True,
    )
    assert result.returncode != 0
    assert "belongs to another source tree" in result.stderr
    assert str(alias) in result.stderr
    assert not (original / "target").exists()


def test_jobs_override_is_forwarded_to_cargo(tmp_path: Path) -> None:
    result, environment, _ = _run_wrapper(
        tmp_path, "--no-sccache", "--jobs", "6", "--", "build"
    )

    assert result.returncode == 0, result.stderr
    assert environment["CARGO_BUILD_JOBS"] == "6"
    assert "CARGO_BUILD_JOBS=6" in result.stdout
    assert "serializes compilation" not in result.stderr


def test_single_job_override_warns_about_serial_compilation(tmp_path: Path) -> None:
    result, environment, _ = _run_wrapper(
        tmp_path, "--no-sccache", "--jobs", "1", "--", "build"
    )

    assert result.returncode == 0, result.stderr
    assert environment["CARGO_BUILD_JOBS"] == "1"
    assert "one Cargo job serializes compilation" in result.stderr


@pytest.mark.parametrize(
    "cargo_jobs",
    (("-j1",), ("-j", "1"), ("--jobs=1",), ("--jobs", "1")),
)
def test_forwarded_single_job_argument_warns_about_serial_compilation(
    tmp_path: Path, cargo_jobs: tuple[str, ...]
) -> None:
    result, _, _ = _run_wrapper(
        tmp_path, "--no-sccache", "--", "build", *cargo_jobs
    )

    assert result.returncode == 0, result.stderr
    assert "one Cargo job serializes compilation" in result.stderr


def test_test_harness_job_argument_does_not_trigger_cargo_warning(
    tmp_path: Path,
) -> None:
    result, _, _ = _run_wrapper(
        tmp_path, "--no-sccache", "--", "test", "--", "--jobs=1"
    )

    assert result.returncode == 0, result.stderr
    assert "serializes compilation" not in result.stderr


@pytest.mark.parametrize("jobs", ("", "0", "000", "-1", "1.5", "many"))
def test_jobs_override_requires_a_positive_integer(tmp_path: Path, jobs: str) -> None:
    result, _, _ = _run_wrapper(tmp_path, "--jobs", jobs, "--", "build")

    assert result.returncode != 0
    assert "--jobs must be a positive integer" in result.stderr


def test_explicit_jobs_override_replaces_inherited_limit(tmp_path: Path) -> None:
    result, environment, _ = _run_wrapper(
        tmp_path,
        "--no-sccache",
        "--jobs",
        "8",
        "--",
        "check",
        extra_env={"CARGO_BUILD_JOBS": "1"},
    )

    assert result.returncode == 0, result.stderr
    assert environment["CARGO_BUILD_JOBS"] == "8"
    assert "serializes compilation" not in result.stderr


def test_explicit_development_metadata_has_no_release_marker(tmp_path: Path) -> None:
    result, environment, _ = _run_wrapper(
        tmp_path,
        "--no-sccache",
        "--stable-local-metadata",
        "--",
        "build",
    )

    assert result.returncode == 0, result.stderr
    assert environment["VERGEN_GIT_SHA"] == "local-fast-build"
    assert "IROHA_GIT_COMMIT_HASH" not in environment


@pytest.mark.parametrize("exit_code", [0, 17])
def test_cargo_timing_keeps_actual_result_and_arguments(tmp_path: Path, exit_code: int) -> None:
    # A compiler SDK's Python launcher can add native search paths, as on macOS.
    # The fake Cargo itself is a Python script, so model the extra launcher only
    # when invoked as an inline timer.
    launcher = f"""#!/bin/sh
if [ "$1" = -c ]; then export CPATH=/timer/include SDKROOT=/timer/sdk; fi
exec "{sys.executable}" "$@"
"""
    result, environment, arguments = _run_wrapper(
        tmp_path, "--no-sccache", "--stable-local-metadata", "--", "check", "--lib",
        extra_env={"CARGO_FAST_TIMINGS": "1", "CARGO_FAST_TEST_COMMAND_EXIT": str(exit_code),
                   "CPATH": "/caller/include", "SDKROOT": "/caller/sdk"},
        binaries={"python3": launcher},
    )
    assert result.returncode == exit_code, result.stderr
    records = [json.loads(line.removeprefix("[cargo-fast-timings] "))
               for line in result.stderr.splitlines() if line.startswith("[cargo-fast-timings] ")]
    assert len(records) == 1 and records[0]["cargo_seconds"] >= 0
    assert arguments == ["check", "--lib"]
    assert environment["VERGEN_GIT_SHA"] == "local-fast-build"
    assert environment["CPATH"] == "/caller/include"
    assert environment["SDKROOT"] == "/caller/sdk"


def test_timed_build_uses_path_executable_even_with_a_shell_function(tmp_path: Path) -> None:
    startup = tmp_path / "startup.sh"
    startup.write_text("cargo() { return 72; }\n", encoding="utf-8")
    result, _, arguments = _run_wrapper(
        tmp_path, "--no-sccache", "--", "check", "--lib",
        extra_env={"CARGO_FAST_TIMINGS": "1", "BASH_ENV": str(startup)},
    )
    assert result.returncode == 0, result.stderr
    assert arguments == ["check", "--lib"]


@pytest.mark.parametrize("sealed", ["a" * 40, "", "local-fast-build"])
def test_local_metadata_rejects_a_sealed_marker_before_cargo(
    tmp_path: Path, sealed: str
) -> None:
    result, environment, cargo_arguments = _run_wrapper(
        tmp_path, "--no-sccache", "--stable-local-metadata", "--", "build",
        extra_env={"IROHA_GIT_COMMIT_HASH": sealed},
    )
    assert result.returncode != 0
    assert "conflicts with IROHA_GIT_COMMIT_HASH" in result.stderr
    assert environment == {}
    assert cargo_arguments == []


def test_exact_build_preserves_both_source_markers(tmp_path: Path) -> None:
    commit = "a" * 40
    result, environment, _ = _run_wrapper(
        tmp_path, "--no-sccache", "--", "build",
        extra_env={"IROHA_GIT_COMMIT_HASH": commit, "VERGEN_GIT_SHA": commit},
    )
    assert result.returncode == 0, result.stderr
    assert environment["IROHA_GIT_COMMIT_HASH"] == commit
    assert environment["VERGEN_GIT_SHA"] == commit


def test_default_linker_does_not_probe_installed_alternatives(tmp_path: Path) -> None:
    probe_log = tmp_path / "linker-probe.log"
    result, environment, _ = _run_wrapper(
        tmp_path,
        "--no-sccache",
        "--",
        "build",
        extra_env={"LINKER_PROBE_LOG": str(probe_log)},
        binaries={
            "cc": "#!/bin/sh\nprintf 'probed\\n' > \"$LINKER_PROBE_LOG\"\n",
            "ld64.lld": "#!/bin/sh\nexit 0\n",
            "lld": "#!/bin/sh\nexit 0\n",
            "uname": "#!/bin/sh\nprintf 'Darwin\\n'\n",
        },
    )

    assert result.returncode == 0, result.stderr
    assert not probe_log.exists()
    assert "RUSTFLAGS" not in environment
    assert "linker=system-default" in result.stdout


def test_auto_linker_remains_an_explicit_opt_in(tmp_path: Path) -> None:
    result, environment, _ = _run_wrapper(
        tmp_path,
        "--no-sccache",
        "--linker",
        "auto",
        "--",
        "build",
        binaries={
            "cc": "#!/bin/sh\nexit 0\n",
            "mold": "#!/bin/sh\nexit 0\n",
            "uname": "#!/bin/sh\nprintf 'Linux\\n'\n",
        },
    )

    assert result.returncode == 0, result.stderr
    expected_linker = tmp_path / "bin" / "mold"
    assert environment["RUSTFLAGS"] == (
        f"-Clinker={tmp_path / 'bin' / 'cc'} -Clink-arg=-fuse-ld={expected_linker}"
    )
    assert f"linker={expected_linker}" in result.stdout


def test_sccache_uses_its_default_without_restarting_the_daemon(tmp_path: Path) -> None:
    sccache_log = tmp_path / "sccache.log"
    result, environment, _ = _run_wrapper(
        tmp_path,
        "--",
        "check",
        extra_env={"SCCACHE_LOG": str(sccache_log)},
        binaries={
            "sccache": """
                #!/bin/sh
                printf '%s\n' "$*" >> "$SCCACHE_LOG"
                exit 0
            """,
        },
    )

    assert result.returncode == 0, result.stderr
    assert environment["RUSTC_WRAPPER"] == str(tmp_path / "bin" / "sccache")
    assert environment["CARGO_INCREMENTAL"] == "0"
    assert "CARGO_INCREMENTAL=0 (sccache selected)" in result.stdout
    assert "SCCACHE_DIR" not in environment
    assert not sccache_log.exists()
    assert "--stop-server" not in SCRIPT.read_text(encoding="utf-8")


@pytest.mark.parametrize("no_incremental", (False, True))
def test_sccache_handles_implicit_dev_incremental(
    tmp_path: Path, no_incremental: bool
) -> None:
    # The real checkout enables incremental compilation in its dev profile.
    # Simulate the compiler probe refusing sccache unless Cargo receives the
    # nonincremental override before invoking its configured rustc wrapper.
    (REPO_ROOT / "Cargo.toml").write_text(
        "[workspace]\nmembers = []\n[profile.dev]\nincremental = true\n",
        encoding="utf-8",
    )
    config = tmp_path / "home/.cargo/config.toml"
    config.parent.mkdir(parents=True)
    config.write_text(
        "[build]\nrustc-wrapper = " + json.dumps(str(tmp_path / "bin/sccache")) + "\n"
    )
    result, environment, arguments = _run_wrapper(
        tmp_path,
        *(("--no-incremental",) if no_incremental else ()),
        "--",
        "check",
        extra_env={"CARGO_FAST_TEST_CONFIG_WRAPPER": "1"},
        binaries={
            "sccache": """
                #!/bin/sh
                [ "${CARGO_INCREMENTAL:-}" = 0 ] || {
                    echo 'sccache: incremental compilation is prohibited' >&2
                    exit 86
                }
            """,
        },
    )

    assert result.returncode == 0, result.stderr
    assert environment["CARGO_INCREMENTAL"] == "0"
    assert arguments == ["check"]


def test_explicit_sccache_directory_is_forwarded(tmp_path: Path) -> None:
    cache_dir = tmp_path / "sccache"
    result, environment, _ = _run_wrapper(
        tmp_path,
        "--sccache-dir",
        str(cache_dir),
        "--",
        "check",
        binaries={"sccache": "#!/bin/sh\nexit 0\n"},
    )

    assert result.returncode == 0, result.stderr
    assert environment["SCCACHE_DIR"] == str(cache_dir)
    assert cache_dir.is_dir()


def test_wrapper_stays_compatible_with_stock_macos_bash() -> None:
    result = subprocess.run(
        ["/bin/bash", "-n", str(SCRIPT)],
        check=False,
        capture_output=True,
        text=True,
    )
    assert result.returncode == 0, result.stderr

    source = SCRIPT.read_text(encoding="utf-8")
    for pattern in (
        re.compile(r"\bdeclare\s+-A\b"),
        re.compile(r"\blocal\s+-n\b"),
        re.compile(r"\b(?:mapfile|readarray)\b"),
        re.compile(r"\$\{[^}\n]+(?:,,|\^\^)[^}\n]*\}"),
    ):
        assert pattern.search(source) is None, pattern.pattern


@pytest.mark.parametrize("inherited", [False, True])
def test_incremental_never_dispatches_sccache(tmp_path: Path, inherited: bool) -> None:
    extra = {"RUSTC_WRAPPER": "/fixed/sccache", "CARGO_INCREMENTAL": "1"} if inherited else {}
    result, environment, arguments = _run_wrapper(
        tmp_path, *(() if inherited else ("--incremental",)), "--", "check", "-p", "iroha_core",
        extra_env=extra, binaries={"sccache": "#!/bin/sh\nexit 99\n"},
    )
    assert result.returncode == 0, result.stderr
    assert environment["CARGO_INCREMENTAL"] == "1"
    assert environment["RUSTC_WRAPPER"] == str(SCRIPT.with_name("rustc_incremental.sh"))
    assert environment["CARGO_BUILD_RUSTC_WRAPPER"] == ""
    assert arguments == ["check", "-p", "iroha_core"]


@pytest.mark.parametrize("variable", ("RUSTC_WRAPPER", "CARGO_BUILD_RUSTC_WRAPPER"))
def test_incremental_retains_unrelated_compiler_wrapper(tmp_path: Path, variable: str) -> None:
    result, environment, _ = _run_wrapper(
        tmp_path, "--incremental", "--", "check", extra_env={variable: "/fixed/instrument-rustc"},
    )
    assert result.returncode == 0, result.stderr
    assert environment["RUSTC_WRAPPER"] == "/fixed/instrument-rustc"


@pytest.mark.parametrize("selection", ("file", "inherited", "config-env", "explicit-empty"))
def test_incremental_suppresses_configured_sccache_fallback(tmp_path: Path, selection: str) -> None:
    config = tmp_path / "home/.cargo/config.toml"
    config.parent.mkdir(parents=True)
    cache = tmp_path / "bin/sccache"
    config.write_text("[build]\nrustc-wrapper = " + json.dumps(str(cache)) + "\n")
    extra = {"CARGO_FAST_TEST_CONFIG_WRAPPER": "1"}
    if selection == "inherited":
        extra.update({"CARGO_INCREMENTAL": "1", "RUSTC_WRAPPER": str(cache)})
    elif selection == "config-env":
        extra["CARGO_BUILD_RUSTC_WRAPPER"] = str(cache)
    elif selection == "explicit-empty":
        extra.update({"RUSTC_WRAPPER": "", "CARGO_BUILD_RUSTC_WRAPPER": str(cache)})
    before = config.read_bytes()
    result, environment, arguments = _run_wrapper(
        tmp_path, *(("--incremental",) if selection != "inherited" else ()), "--", "check",
        extra_env=extra, binaries={"sccache": "#!/bin/sh\nexit 99\n", "rustc": "#!/bin/sh\nexit 0\n"},
    )
    assert result.returncode == 0, result.stderr
    assert environment["RUSTC_WRAPPER"] == str(SCRIPT.with_name("rustc_incremental.sh"))
    assert environment["CARGO_BUILD_RUSTC_WRAPPER"] == ""
    assert arguments == ["check"]
    assert config.read_bytes() == before


def test_incremental_forwards_the_complete_workspace_compiler_command(tmp_path: Path) -> None:
    workspace = tmp_path / "workspace wrapper"
    _write_executable(workspace, '#!/bin/sh\nprintf "%s\\n" "$@"\nexit 29\n')
    args = ["compiler with spaces", "--crate-name", "probe", "", "--cfg=flag"]
    result = subprocess.run([SCRIPT.with_name("rustc_incremental.sh"), workspace, *args],
                            capture_output=True, text=True)
    assert result.returncode == 29
    assert result.stdout.splitlines() == args


@pytest.mark.skipif(not shutil.which("cargo") or not shutil.which("rustup"),
                    reason="real Cargo and Rustup required")
def test_incremental_reuses_real_cargo_discovery_without_configured_sccache(tmp_path: Path) -> None:
    shutil.copy2(Path(__file__).resolve().parents[2] / "rust-toolchain.toml", REPO_ROOT)
    (REPO_ROOT / "Cargo.toml").write_text(
        '[workspace]\n[package]\nname="warm_check"\nversion="0.1.0"\nedition="2024"\n'
        '[lib]\npath="lib.rs"\n'
    )
    (REPO_ROOT / "lib.rs").write_text("//! Offline incremental build fixture.\n")
    compiler = tmp_path / "compiler"
    _write_executable(compiler, '#!/bin/sh\nprintf . >> "$0.calls"\nexec rustc "$@"\n')
    cache = tmp_path / "sccache"
    _write_executable(cache, '#!/bin/sh\ntouch "$0.called"\nexit 84\n')
    env = {key: value for key, value in os.environ.items() if key not in CONTROLLED_ENV_VARS}
    for key in ("RUSTC_WORKSPACE_WRAPPER", "CARGO_BUILD_RUSTC_WORKSPACE_WRAPPER"):
        env.pop(key, None)
    env.update(CARGO_HOME=str(tmp_path / "cargo-home"), CARGO_CACHE_RUSTC_INFO="1",
               CARGO_NET_OFFLINE="true", RUSTC=str(compiler))
    subprocess.run(["cargo", "generate-lockfile", "--offline"], cwd=REPO_ROOT, env=env, check=True)
    config = REPO_ROOT / ".cargo/config.toml"
    config.parent.mkdir()
    config.write_text(f"[build]\nrustc-wrapper = {json.dumps(str(cache))}\n")
    command = [SCRIPT, "--stable-local-metadata", "--incremental", "--",
               "check", "--lib", "--locked", "--offline", "--message-format=json"]
    calls = tmp_path / "compiler.calls"
    for warm in (False, True):
        before = calls.read_bytes() if calls.exists() else b""
        result = subprocess.run(command, cwd=REPO_ROOT, env=env, check=True, capture_output=True, text=True)
        messages = (json.loads(line) for line in result.stdout.splitlines() if line.startswith("{"))
        artifact, = [msg for msg in messages if msg["reason"] == "compiler-artifact"]
        assert artifact["fresh"] is warm
        assert not (tmp_path / "sccache.called").exists()
        # Fresh artifacts alone do not rule out repeated rustc discovery.
        assert (calls.read_bytes() == before) is warm

    if sys.platform == "darwin":
        # Cargo strips debug info from the optimized build script. A shell
        # wrapper that lost the toolchain's library path breaks rust-objcopy
        # but still returns a successful build.
        (REPO_ROOT / "build.rs").write_text("fn main() {}\n")
        del env["RUSTC"]
        build = [SCRIPT, "--stable-local-metadata", "--incremental", "--",
                 "build", "--lib", "--locked", "--offline", "--release"]
        result = subprocess.run(build, cwd=REPO_ROOT, env=env, check=True, capture_output=True, text=True)
        assert "rust-objcopy" not in result.stderr
        # A configured workspace wrapper precedes the compiler in Cargo's
        # argument list. Use a native interpreter to avoid a second /bin/sh.
        workspace = tmp_path / "workspace-wrapper"
        _write_executable(workspace, f"#!{sys.executable}\nimport os, sys\nos.execv(sys.argv[1], sys.argv[1:])\n")
        env["RUSTC_WORKSPACE_WRAPPER"] = str(workspace)
        result = subprocess.run(build, cwd=REPO_ROOT, env=env, check=True, capture_output=True, text=True)
        assert "Compiling warm_check" in result.stderr
        assert "rust-objcopy" not in result.stderr
        assert not (tmp_path / "sccache.called").exists()


@pytest.mark.parametrize("variable", ("RUSTC_WRAPPER", "CARGO_BUILD_RUSTC_WRAPPER"))
def test_incremental_dispatches_explicit_instrumentation_over_file_cache(tmp_path: Path, variable: str) -> None:
    config = tmp_path / "home/.cargo/config.toml"
    config.parent.mkdir(parents=True)
    config.write_text("[build]\nrustc-wrapper = " + json.dumps(str(tmp_path / "bin/sccache")) + "\n")
    log = tmp_path / "instrumentation.log"
    extra = {"CARGO_FAST_TEST_CONFIG_WRAPPER": "1", variable: str(tmp_path / "bin/instrument-rustc"),
             "INSTRUMENTATION_LOG": str(log)}
    if variable == "RUSTC_WRAPPER":
        extra["CARGO_BUILD_RUSTC_WRAPPER"] = str(tmp_path / "bin/sccache")
    result, environment, _ = _run_wrapper(
        tmp_path, "--incremental", "--", "check", extra_env=extra,
        binaries={"sccache": "#!/bin/sh\nexit 99\n",
                  "instrument-rustc": '#!/bin/sh\nprintf "%s\\n" "$*" > "$INSTRUMENTATION_LOG"\n'},
    )
    assert result.returncode == 0, result.stderr
    assert environment["RUSTC_WRAPPER"] == str(tmp_path / "bin/instrument-rustc")
    assert log.read_text() == "rustc --version\n"


def test_nonincremental_keeps_explicit_file_wrapper_selection(tmp_path: Path) -> None:
    config = tmp_path / "home/.cargo/config.toml"
    config.parent.mkdir(parents=True)
    config.write_text("[build]\nrustc-wrapper = " + json.dumps(str(tmp_path / "bin/sccache")) + "\n")
    result, _, _ = _run_wrapper(
        tmp_path, "--no-sccache", "--", "check",
        extra_env={"CARGO_FAST_TEST_CONFIG_WRAPPER": "1"},
        binaries={"sccache": "#!/bin/sh\nexit 99\n"},
    )
    assert result.returncode == 99


def _lane_role(target: Path, role: str = "release", repo: Path | None = None) -> Path:
    marker = target / ".taira-build-lane/role.json"
    marker.parent.mkdir(parents=True)
    marker.write_text(json.dumps({"schema": "taira.cargo-lane.v1", "repo_root": str(repo or REPO_ROOT), "role": role}))
    marker.chmod(0o600)
    return marker


@pytest.mark.parametrize("selection", ("default", "environment", "build-environment", "wrapper", "cargo", "cargo-equals", "config", "config-equals"))
def test_authenticated_release_lane_rejected_before_build(tmp_path: Path, selection: str) -> None:
    target = REPO_ROOT / "target" if selection == "default" else tmp_path / "release-target"
    marker = _lane_role(target)
    before = marker.read_bytes()
    args = ["--no-sccache"]
    environment = {}
    if selection == "environment":
        environment["CARGO_TARGET_DIR"] = str(target)
    elif selection == "build-environment":
        environment["CARGO_BUILD_TARGET_DIR"] = str(target)
    elif selection == "wrapper":
        args += ["--target-dir", str(target)]
    args += ["--", "check"]
    if selection == "cargo":
        args += ["--target-dir", str(target)]
    elif selection == "cargo-equals":
        args += ["--target-dir=" + str(target)]
    elif selection == "config":
        args += ["--config", "build.target-dir=" + json.dumps(str(target))]
    elif selection == "config-equals":
        args += ["--config=build.target-dir=" + json.dumps(str(target))]
    result, captured, _ = _run_wrapper(tmp_path, *args, extra_env=environment)
    assert result.returncode != 0
    assert "authenticated release lane" in result.stderr
    assert "--target-slot <stable-name>" in result.stderr
    assert not captured
    assert marker.read_bytes() == before
    assert not (target / "debug").exists()


def test_named_child_development_lane_does_not_use_release_parent(tmp_path: Path) -> None:
    _lane_role(REPO_ROOT / "target")
    result, environment, _ = _run_wrapper(tmp_path, "--no-sccache", "--target-slot", "fee-check", "--", "check")
    assert result.returncode == 0, result.stderr
    assert environment["CARGO_TARGET_DIR"] == str(REPO_ROOT / "target/cargo-fast/fee-check")
    assert not (REPO_ROOT / "target/cargo-fast").exists()


@pytest.mark.parametrize("role", ("unassigned", "development"))
def test_external_stable_development_lane_preserves_jobserver(tmp_path: Path, role: str) -> None:
    target = tmp_path / "stable-target"
    if role == "development":
        _lane_role(target, role)
    result, environment, _ = _run_wrapper(tmp_path, "--no-sccache", "--target-dir", str(target), "--", "check")
    assert result.returncode == 0, result.stderr
    assert "CARGO_BUILD_JOBS" not in environment
    assert environment["CARGO_TARGET_DIR"] == str(target)


def test_cargo_resolves_config_file_and_independent_build_directory(tmp_path: Path) -> None:
    protected = tmp_path / "release"
    _lane_role(protected)
    config = tmp_path / "extra-config.toml"
    config.write_text("# Fake Cargo owns resolution; the guard does not parse this file.\n")
    metadata = {"version": 1, "workspace_root": str(REPO_ROOT), "target_directory": str(tmp_path / "ordinary"), "build_directory": str(protected)}
    result, captured, _ = _run_wrapper(tmp_path, "--no-sccache", "--", "check", "--config", str(config), extra_env={"CARGO_FAST_TEST_METADATA": json.dumps(metadata)})
    assert result.returncode != 0
    assert "authenticated release lane" in result.stderr
    assert not captured


def test_cli_target_wins_over_config_and_ambient_release_target(tmp_path: Path) -> None:
    release = tmp_path / "release"
    _lane_role(release)
    ordinary = tmp_path / "ordinary"
    result, _, args = _run_wrapper(tmp_path, "--no-sccache", "--", "check", "--target-dir", str(ordinary), "--config", "build.target-dir=" + json.dumps(str(release)), extra_env={"CARGO_TARGET_DIR": str(release)})
    assert result.returncode == 0, result.stderr
    assert args[-1] == "build.target-dir=" + json.dumps(str(release))
    assert not ordinary.exists()


@pytest.mark.parametrize("damage", ("malformed", "symlink", "wrong-mode", "foreign-development"))
def test_invalid_or_foreign_lane_role_fails_closed(tmp_path: Path, damage: str) -> None:
    target = tmp_path / "release"
    marker = _lane_role(target)
    if damage == "malformed":
        marker.write_text("not-json")
    elif damage == "symlink":
        stored = marker.with_name("saved.json")
        marker.rename(stored)
        marker.symlink_to(stored)
    elif damage == "wrong-mode":
        marker.chmod(0o644)
    else:
        marker.write_text(json.dumps({"schema": "taira.cargo-lane.v1", "repo_root": str(tmp_path / "another-repo"), "role": "development"}))
    result, captured, _ = _run_wrapper(tmp_path, "--no-sccache", "--target-dir", str(target), "--", "check")
    assert result.returncode != 0 and "--target-slot <stable-name>" in result.stderr
    assert not captured


def test_missing_metadata_build_directory_does_not_guess(tmp_path: Path) -> None:
    result, captured, _ = _run_wrapper(tmp_path, "--no-sccache", "--", "check", extra_env={"CARGO_FAST_TEST_METADATA": json.dumps({"version": 1, "workspace_root": str(REPO_ROOT), "target_directory": str(REPO_ROOT / "target")})})
    assert result.returncode != 0 and "cannot resolve build_directory" in result.stderr
    assert not captured


def test_unexpanded_alias_is_rejected_before_build(tmp_path: Path) -> None:
    result, captured, _ = _run_wrapper(tmp_path, "--no-sccache", "--", "hidden-target-alias")
    assert result.returncode != 0 and "hidden in a Cargo alias" in result.stderr
    assert not captured


def test_program_config_argument_cannot_select_release_lane(tmp_path: Path) -> None:
    release = tmp_path / "release"
    _lane_role(release)
    result, _, args = _run_wrapper(tmp_path, "--no-sccache", "--", "test", "--", "--config", "build.target-dir=" + json.dumps(str(release)))
    assert result.returncode == 0, result.stderr
    assert args[1:3] == ["--", "--config"]


def test_metadata_preserves_toolchain_config_order_and_cli_priority(tmp_path: Path) -> None:
    capture = tmp_path / "resolution.json"
    target = tmp_path / "explicit-target"
    first = "build.target-dir=" + json.dumps(str(tmp_path / "first"))
    second = "build.target-dir=" + json.dumps(str(tmp_path / "second"))
    result, _, _ = _run_wrapper(tmp_path, "--no-sccache", "--", "+1.93.1", "--config", first, "check", "--config=" + second, "--target-dir", str(target), extra_env={"CARGO_FAST_RESOLUTION_CAPTURE": str(capture)})
    assert result.returncode == 0, result.stderr
    query = json.loads(capture.read_text())
    assert query[:7] == ["+1.93.1", "--config", first, "--config", second, "--config", "build.target-dir=" + json.dumps(str(target))]
    assert query[7:12] == ["metadata", "--locked", "--offline", "--no-deps", "--format-version=1"]
    assert not target.exists()


ZIG_DRIVER_STUB = """#!/usr/bin/env python3
import os, sys
assert sys.argv[1] == "build", "only explicit native build semantics are supported"
os.environ["CARGO_FAST_TEST_DRIVER"] = "cargo-zigbuild"
os.execvp("cargo", ["cargo", *sys.argv[1:]])
"""


def _gnu_build(tmp_path: Path, *build_args: str, wrapper_args: tuple[str, ...] = (),
               extra_env: dict[str, str] | None = None):
    return _run_wrapper(
        tmp_path, "--no-sccache", *wrapper_args, "--", "zigbuild",
        "--target", "aarch64-unknown-linux-gnu", *build_args,
        extra_env=extra_env,
        binaries={"zig": "#!/bin/sh\nexit 93\n", "cargo-zigbuild": ZIG_DRIVER_STUB},
        script_name="cargo_zigbuild_linux.sh",
    )


def test_gnu_documented_build_checks_routine_owner_and_dispatches_exact_driver(tmp_path: Path) -> None:
    target = tmp_path / "routine"
    _lane_role(target, "development")
    result, environment, arguments = _gnu_build(
        tmp_path, "--locked", "--offline", "--profile", "dev", "-p", "iroha core",
        wrapper_args=("--target-dir", str(target), "--jobs", "6", "--incremental", "--stable-local-metadata", "--zero-debug"),
    )
    assert result.returncode == 0, result.stderr
    assert arguments == ["build", "--target", "aarch64-unknown-linux-gnu", "--locked", "--offline", "--profile", "dev", "-p", "iroha core"]
    assert environment["CARGO_FAST_TEST_DRIVER"] == "cargo-zigbuild"
    assert environment["CARGO_TARGET_DIR"] == str(target)
    assert environment["CARGO_BUILD_JOBS"] == "6"
    assert environment["CARGO_INCREMENTAL"] == "1"
    assert environment["RUSTC_WRAPPER"] == str(SCRIPT.with_name("rustc_incremental.sh"))
    assert environment["CARGO_BUILD_RUSTC_WRAPPER"] == ""
    assert environment["CARGO_PROFILE_DEV_DEBUG"] == environment["CARGO_PROFILE_TEST_DEBUG"] == "0"
    assert environment["VERGEN_GIT_SHA"] == "local-fast-build"
    assert environment["IROHA_ZIG_BINARY"] == str(tmp_path / "bin/zig")
    assert environment["CARGO_ZIGBUILD_ZIG_PATH"] == str(REPO_ROOT / "scripts/zig_linux_gnu.py")
    assert environment["CARGO_ZIGBUILD_PYTHON_PATH"] == "/usr/bin/false"
    assert environment["CC_ENABLE_DEBUG_OUTPUT"] == "1"
    assert "running: cargo-zigbuild build" in result.stdout
    assert r"iroha\ core" in result.stdout
    assert not (target / "debug").exists()


def test_gnu_print_env_needs_only_native_metadata_not_optional_compilers(tmp_path: Path) -> None:
    capture = tmp_path / "metadata.json"
    result, environment, arguments = _run_wrapper(
        tmp_path, "--no-sccache", "--print-env", "--", "zigbuild",
        "--target=aarch64-unknown-linux-gnu.2.17",
        extra_env={"CARGO_FAST_RESOLUTION_CAPTURE": str(capture)},
        script_name="cargo_zigbuild_linux.sh",
    )
    assert result.returncode == 0, result.stderr
    assert "metadata" in json.loads(capture.read_text())
    assert not environment and not arguments
    assert not (tmp_path / "bin/zig").exists()
    assert not (tmp_path / "bin/cargo-zigbuild").exists()


def test_gnu_direct_driver_does_not_expand_masking_cargo_alias(tmp_path: Path) -> None:
    foreign = tmp_path / "foreign"
    alias = 'alias.zigbuild="build --target-dir ' + str(foreign) + '"'
    result, environment, arguments = _gnu_build(
        tmp_path, "--config", alias, extra_env={"CARGO_FAST_TEST_ZIGBUILD_ALIAS": "1"},
    )
    assert result.returncode == 0, result.stderr
    assert environment["CARGO_FAST_TEST_DRIVER"] == "cargo-zigbuild"
    assert arguments == ["build", "--target", "aarch64-unknown-linux-gnu", "--config", alias]
    assert not foreign.exists()


@pytest.mark.parametrize("selection", ("environment", "wrapper", "cargo", "cargo-equals", "config", "build-config"))
def test_gnu_build_preserves_release_target_and_build_directory_rejection(tmp_path: Path, selection: str) -> None:
    target = tmp_path / "release"
    marker = _lane_role(target)
    before = marker.read_bytes()
    args, wrapper, environment = [], (), {}
    if selection == "environment":
        environment["CARGO_TARGET_DIR"] = str(target)
    elif selection == "wrapper":
        wrapper = ("--target-dir", str(target))
    elif selection == "cargo":
        args = ["--target-dir", str(target)]
    elif selection == "cargo-equals":
        args = ["--target-dir=" + str(target)]
    elif selection == "config":
        args = ["--config", "build.target-dir=" + json.dumps(str(target))]
    else:
        args = ["--config", "build.build-dir=" + json.dumps(str(target))]
    result, captured, _ = _gnu_build(tmp_path, *args, wrapper_args=wrapper, extra_env=environment)
    assert result.returncode != 0 and "authenticated release lane" in result.stderr
    assert not captured and marker.read_bytes() == before
    assert not (target / "debug").exists()


@pytest.mark.parametrize("selection", ("foreign-target", "foreign-manifest", "foreign-role"))
def test_gnu_build_preserves_foreign_source_ownership(tmp_path: Path, selection: str) -> None:
    foreign = tmp_path / "foreign"
    foreign.mkdir()
    manifest = foreign / "Cargo.toml"
    manifest.write_text("[workspace]\nmembers = []\n")
    if selection == "foreign-target":
        args = ["--target-dir", str(foreign / "target")]
    elif selection == "foreign-manifest":
        args = ["--manifest-path", str(manifest), "--target-dir", str(REPO_ROOT / "target")]
    else:
        target = tmp_path / "owned-elsewhere"
        _lane_role(target, "development", foreign)
        args = ["--target-dir", str(target)]
    result, captured, _ = _gnu_build(tmp_path, *args)
    assert result.returncode != 0
    assert "another source tree" in result.stderr or "another repository" in result.stderr
    assert not captured


@pytest.mark.parametrize("command", ("check", "test", "zigbuild", "hidden-target-alias", "+nightly", "--config"))
def test_closed_zig_driver_rejects_nonbuild_commands_and_prefixes(tmp_path: Path, command: str) -> None:
    result, captured, _ = _run_wrapper(
        tmp_path, "--no-sccache", "--cargo-zigbuild", "--", command,
        binaries={"cargo-zigbuild": ZIG_DRIVER_STUB},
    )
    assert result.returncode != 0 and "requires an explicit build command" in result.stderr
    assert not captured


@pytest.mark.parametrize("arguments", (
    ("--", "build", "--target", "aarch64-unknown-linux-gnu"),
    ("--", "hidden-target-alias", "zigbuild", "--target", "aarch64-unknown-linux-gnu"),
    ("--", "zigbuild", "-p", "aarch64-unknown-linux-gnu"),
    ("--", "zigbuild", "--target", "x86_64-apple-darwin"),
    ("--", "zigbuild", "--target", "aarch64-unknown-linux-gnu", "--target", "x86_64-apple-darwin"),
))
def test_gnu_wrapper_accepts_only_its_explicit_command_and_target(tmp_path: Path, arguments: tuple[str, ...]) -> None:
    result, captured, _ = _run_wrapper(
        tmp_path, "--no-sccache", *arguments,
        script_name="cargo_zigbuild_linux.sh",
    )
    assert result.returncode != 0
    assert not captured


def test_parallel_frontend_selects_the_crate_wrapper(tmp_path: Path) -> None:
    result, environment, arguments = _run_wrapper(
        tmp_path, "--no-sccache", "--parallel-frontend", "8", "--", "check", "-p", "iroha_core",
    )
    assert result.returncode == 0, result.stderr
    assert environment["RUSTC_WRAPPER"] == str(SCRIPT.with_name("rustc_parallel_frontend.sh"))
    assert environment["CARGO_FAST_PARALLEL_FRONTEND_THREADS"] == "8"
    assert environment["CARGO_FAST_INNER_RUSTC_WRAPPER"] == ""
    # The unstable-feature switch is scoped to selected rustc processes only.
    assert "RUSTC_BOOTSTRAP" not in environment
    assert arguments == ["check", "-p", "iroha_core"]
    assert "parallel-frontend=8 threads" in result.stdout


@pytest.mark.parametrize("variable", ("RUSTC_WRAPPER", "CARGO_BUILD_RUSTC_WRAPPER"))
def test_parallel_frontend_chains_an_existing_wrapper(tmp_path: Path, variable: str) -> None:
    result, environment, _ = _run_wrapper(
        tmp_path, "--no-sccache", "--parallel-frontend", "4", "--", "check",
        extra_env={variable: "/fixed/instrument-rustc"},
    )
    assert result.returncode == 0, result.stderr
    assert environment["RUSTC_WRAPPER"] == str(SCRIPT.with_name("rustc_parallel_frontend.sh"))
    assert environment["CARGO_FAST_INNER_RUSTC_WRAPPER"] == "/fixed/instrument-rustc"


@pytest.mark.parametrize("profile", (
    ("--release",),
    ("-r",),
    ("--profile", "release"),
    ("--profile", "deploy"),
    ("--profile=apple-release",),
))
def test_parallel_frontend_refuses_release_profiles(tmp_path: Path, profile: tuple[str, ...]) -> None:
    result, captured, _ = _run_wrapper(
        tmp_path, "--no-sccache", "--parallel-frontend", "8", "--", "build", *profile, "-p", "irohad",
    )
    assert result.returncode != 0
    assert "--parallel-frontend is for local builds" in result.stderr
    assert not captured


def test_parallel_frontend_allows_local_profiles_and_harness_arguments(tmp_path: Path) -> None:
    result, environment, arguments = _run_wrapper(
        tmp_path, "--no-sccache", "--parallel-frontend", "8",
        "--", "test", "--profile", "local-release", "-p", "norito", "--", "--release",
    )
    assert result.returncode == 0, result.stderr
    assert environment["CARGO_FAST_PARALLEL_FRONTEND_THREADS"] == "8"
    assert arguments == ["test", "--profile", "local-release", "-p", "norito", "--", "--release"]


@pytest.mark.parametrize("threads", ("1", "0", "x8", "8x", ""))
def test_parallel_frontend_requires_a_thread_count(tmp_path: Path, threads: str) -> None:
    result, captured, _ = _run_wrapper(
        tmp_path, "--no-sccache", "--parallel-frontend", threads, "--", "check",
    )
    assert result.returncode != 0
    assert "thread count of at least 2" in result.stderr
    assert not captured


def _run_frontend_wrapper(tmp_path: Path, *rustc_args: str, extra_env: dict[str, str] | None = None) -> str:
    fake_rustc = tmp_path / "fake-rustc"
    _write_executable(
        fake_rustc,
        """
        #!/bin/sh
        printf 'bootstrap=%s\\n' "${RUSTC_BOOTSTRAP:-unset}"
        printf 'arg=%s\\n' "$@"
        """,
    )
    environment = {name: value for name, value in os.environ.items() if name not in CONTROLLED_ENV_VARS}
    environment["CARGO_FAST_PARALLEL_FRONTEND_THREADS"] = "6"
    environment.update(extra_env or {})
    result = subprocess.run(
        ["/bin/bash", str(SCRIPT.with_name("rustc_parallel_frontend.sh")), str(fake_rustc), *rustc_args],
        cwd=REPO_ROOT,
        env=environment,
        check=True,
        capture_output=True,
        text=True,
    )
    return result.stdout


@pytest.mark.parametrize("root", ("crates/iroha_core/src/lib.rs", "{repo}/crates/norito/src/lib.rs"))
def test_frontend_wrapper_parallelizes_repository_crates(tmp_path: Path, root: str) -> None:
    output = _run_frontend_wrapper(
        tmp_path, "--crate-name", "demo", "--edition=2024", root.format(repo=REPO_ROOT), "--emit=metadata",
    )
    assert "bootstrap=1" in output.splitlines()
    assert output.splitlines()[-1] == "arg=-Zthreads=6"


@pytest.mark.parametrize("arguments", (
    ("--crate-name", "syn", "/registry/src/syn-2/src/lib.rs"),
    ("--crate-name", "concread", "vendor/concread/src/lib.rs"),
    ("-", "--crate-name", "___", "--print=cfg"),
    ("-vV",),
))
def test_frontend_wrapper_leaves_other_invocations_unchanged(tmp_path: Path, arguments: tuple[str, ...]) -> None:
    output = _run_frontend_wrapper(tmp_path, *arguments)
    lines = output.splitlines()
    assert lines[0] == "bootstrap=unset"
    assert lines[1:] == ["arg=" + argument for argument in arguments]


def test_frontend_wrapper_chains_the_inner_wrapper(tmp_path: Path) -> None:
    inner = tmp_path / "inner-wrapper"
    _write_executable(inner, "#!/bin/sh\necho inner\nexec \"$@\"\n")
    output = _run_frontend_wrapper(
        tmp_path, "--crate-name", "demo", "crates/demo/src/lib.rs",
        extra_env={"CARGO_FAST_INNER_RUSTC_WRAPPER": str(inner)},
    )
    lines = output.splitlines()
    assert lines[0] == "inner"
    assert lines[1] == "bootstrap=1"
    assert lines[-1] == "arg=-Zthreads=6"


def test_frontend_wrapper_stays_compatible_with_stock_macos_bash() -> None:
    wrapper = SCRIPT.with_name("rustc_parallel_frontend.sh")
    result = subprocess.run(["/bin/bash", "-n", str(wrapper)], check=False, capture_output=True, text=True)
    assert result.returncode == 0, result.stderr
    source = wrapper.read_text(encoding="utf-8")
    for pattern in (
        re.compile(r"\bdeclare\s+-A\b"),
        re.compile(r"\blocal\s+-n\b"),
        re.compile(r"\b(?:mapfile|readarray)\b"),
    ):
        assert pattern.search(source) is None, pattern.pattern
