"""Unit tests for the reproducible Cargo build profiler."""

from __future__ import annotations

import copy
import importlib.util
import json
import os
import subprocess
import sys
from pathlib import Path

import pytest


SCRIPT = Path(__file__).resolve().parents[1] / "profile_cargo_build.py"
SPEC = importlib.util.spec_from_file_location("profile_cargo_build_test_subject", SCRIPT)
assert SPEC is not None and SPEC.loader is not None
MODULE = importlib.util.module_from_spec(SPEC)
sys.modules[SPEC.name] = MODULE
_PREVIOUS_DONT_WRITE_BYTECODE = sys.dont_write_bytecode
try:
    sys.dont_write_bytecode = True
    SPEC.loader.exec_module(MODULE)
finally:
    sys.dont_write_bytecode = _PREVIOUS_DONT_WRITE_BYTECODE


def _fake_profile_fixture(
    tmp_path: Path,
    monkeypatch: pytest.MonkeyPatch,
    *,
    mutate_source_snapshot: bool = False,
) -> dict[str, Path]:
    """Create a Git/Cargo/rustc-free profiler fixture using executable fakes."""

    root = tmp_path / "repo"
    root.mkdir()
    (root / "Cargo.toml").write_text("[workspace]\n", encoding="utf-8")
    (root / "Cargo.lock").write_text("version = 4\n", encoding="utf-8")
    (root / "source.rs").write_text("fn caller() {}\n", encoding="utf-8")

    cargo_home = tmp_path / "caller-cargo-home"
    (cargo_home / "registry").mkdir(parents=True)
    (cargo_home / "registry" / "seed").write_text("cache seed\n", encoding="utf-8")
    cargo_home.chmod(0o700)
    rustup_home = tmp_path / "caller-rustup-home"
    toolchain_bin = rustup_home / "toolchains" / "test" / "bin"
    toolchain_bin.mkdir(parents=True)
    rustup_home.chmod(0o700)

    cargo = toolchain_bin / "cargo"
    rustc = toolchain_bin / "rustc"

    fake_bin = tmp_path / "fake-bin"
    fake_bin.mkdir()
    (fake_bin / "cargo").symlink_to(cargo)
    (fake_bin / "rustc").symlink_to(rustc)
    git = fake_bin / "git"
    git.write_text(
        "#!/bin/sh\n"
        "case \" $* \" in\n"
        "  *\" --stage \"*) exit 0 ;;\n"
        "  *\" --show-toplevel \"*)\n"
        "    previous=\n"
        "    for argument in \"$@\"; do\n"
        "      if [ \"$previous\" = -C ]; then\n"
        "        printf '%s\\n' \"$argument\"; exit 0\n"
        "      fi\n"
        "      previous=$argument\n"
        "    done\n"
        "    ;;\n"
        "esac\n"
        "for argument in \"$@\"; do\n"
        "  if [ \"$argument\" = ls-files ]; then\n"
        "    printf 'Cargo.lock\\0Cargo.toml\\0source.rs\\0'\n"
        "    exit 0\n"
        "  fi\n"
        "  if [ \"$argument\" = rev-parse ]; then\n"
        "    printf 'fake-revision\\n'\n"
        "    exit 0\n"
        "  fi\n"
        "done\n"
        "exit 2\n",
        encoding="utf-8",
    )
    git.chmod(0o700)
    monkeypatch.setenv("PATH", f"{fake_bin}:/usr/bin:/bin")
    fixture = {
        "root": root,
        "cargo_home": cargo_home,
        "rustup_home": rustup_home,
        "target": tmp_path / "target",
        "report": tmp_path / "reports" / "report.json",
    }
    _enable_fake_compilation(fixture, "source" if mutate_source_snapshot else "none")
    return fixture


def _run_profile(
    fixture: dict[str, Path], *cargo_args: str, reuse_target: bool = False
) -> int:
    args = [
        "--root", str(fixture["root"]),
        "--target-dir", str(fixture["target"]),
        "--out", str(fixture["report"]),
        "--cargo-home", str(fixture["cargo_home"]),
        "--rustup-home", str(fixture["rustup_home"]),
    ]
    if reuse_target:
        args.append("--reuse-target")
    return MODULE.main([*args, "--", "build", *cargo_args])


def test_normalized_cargo_args_adds_reproducible_defaults() -> None:
    """The profiler pins the lock, message stream, timings, and job count."""
    assert MODULE.normalized_cargo_args(["build", "--workspace"], 1) == [
        "build",
        "--locked",
        "--offline",
        "--workspace",
        "--message-format",
        "json-render-diagnostics",
        "--timings",
        "--jobs",
        "1",
    ]


def test_normalized_cargo_args_preserves_explicit_controls() -> None:
    """Caller-supplied Cargo controls are not duplicated or replaced."""
    assert MODULE.normalized_cargo_args(
        [
            "--",
            "check",
            "--locked",
            "--message-format=json",
            "--timings=html",
            "-j2",
            "-p",
            "iroha_core",
        ],
        1,
    ) == [
        "check",
        "--locked",
        "--offline",
        "--message-format=json",
        "--timings=html",
        "-j2",
        "-p",
        "iroha_core",
    ]


def test_normalized_cargo_args_precedes_test_harness_separator() -> None:
    """Profiler controls never leak into arguments consumed by a test binary."""
    assert MODULE.normalized_cargo_args(
        ["test", "-p", "iroha_core", "--", "--nocapture"],
        1,
    ) == [
        "test",
        "--no-run",
        "--locked",
        "--offline",
        "-p",
        "iroha_core",
        "--message-format",
        "json-render-diagnostics",
        "--timings",
        "--jobs",
        "1",
        "--",
        "--nocapture",
    ]


def test_normalized_cargo_args_ignores_test_harness_locked_flag() -> None:
    """A test-binary flag cannot masquerade as Cargo's lockfile control."""
    assert MODULE.normalized_cargo_args(
        ["test", "-p", "iroha_core", "--", "--locked"],
        2,
    ) == [
        "test",
        "--no-run",
        "--locked",
        "--offline",
        "-p",
        "iroha_core",
        "--message-format",
        "json-render-diagnostics",
        "--timings",
        "--jobs",
        "2",
        "--",
        "--locked",
    ]


def test_validate_paths_requires_external_outputs(tmp_path: Path) -> None:
    """Build products and reports cannot perturb the measured source tree."""
    root = tmp_path / "repo"
    root.mkdir()
    (root / "Cargo.toml").write_text("[workspace]\n", encoding="utf-8")
    external = tmp_path / "external"
    MODULE.validate_paths(root, external / "target", external / "report.json", False)
    with pytest.raises(ValueError, match="target-dir must be outside"):
        MODULE.validate_paths(
            root,
            root / "target-profile",
            external / "report.json",
            False,
        )
    with pytest.raises(ValueError, match="out must be outside"):
        MODULE.validate_paths(
            root,
            external / "target",
            root / "profile.json",
            False,
        )


def test_validate_paths_requires_explicit_warm_mode(tmp_path: Path) -> None:
    """An accidental warm cache cannot masquerade as a cold profile."""
    root = tmp_path / "repo"
    root.mkdir()
    (root / "Cargo.toml").write_text("[workspace]\n", encoding="utf-8")
    target = tmp_path / "target"
    target.mkdir()
    (target / "cached").write_text("present", encoding="utf-8")
    with pytest.raises(ValueError, match="non-empty"):
        MODULE.validate_paths(root, target, tmp_path / "report.json", False)
    MODULE.validate_paths(root, target, tmp_path / "report.json", True)


def test_validate_paths_refuses_existing_or_target_nested_outputs(
    tmp_path: Path,
) -> None:
    root = tmp_path / "repo"
    root.mkdir()
    (root / "Cargo.toml").write_text("[workspace]\n", encoding="utf-8")
    target = tmp_path / "target"
    target.mkdir()
    report = tmp_path / "report.json"
    report.write_text("retained\n", encoding="utf-8")
    with pytest.raises(ValueError, match="already exists"):
        MODULE.validate_paths(root, target, report, True)
    assert report.read_text(encoding="utf-8") == "retained\n"

    report.unlink()
    stderr_log = report.with_suffix(report.suffix + ".stderr.log")
    stderr_log.write_text("retained log\n", encoding="utf-8")
    with pytest.raises(ValueError, match="already exists"):
        MODULE.validate_paths(root, target, report, True)
    assert stderr_log.read_text(encoding="utf-8") == "retained log\n"

    stderr_log.unlink()
    with pytest.raises(ValueError, match="outside --target-dir"):
        MODULE.validate_paths(root, target, target / "report.json", True)


def test_validate_private_roots_requires_canonical_external_disjoint_directories(
    tmp_path: Path,
) -> None:
    root = tmp_path / "repo"
    target = tmp_path / "target"
    cargo_home = tmp_path / "cargo-home"
    rustup_home = tmp_path / "rustup-home"
    for directory in (root, target, cargo_home, rustup_home):
        directory.mkdir()
    cargo_home.chmod(0o700)
    rustup_home.chmod(0o700)
    out = tmp_path / "reports" / "report.json"
    assert MODULE.validate_private_roots(
        root, target, out, cargo_home, rustup_home
    ) == (cargo_home, rustup_home)
    nested_home = root / "cargo-home"
    nested_home.mkdir()
    nested_home.chmod(0o700)
    with pytest.raises(ValueError, match="external and disjoint"):
        MODULE.validate_private_roots(
            root, target, out, nested_home, rustup_home
        )


def test_report_bundle_reservation_never_replaces_existing_transcript(
    tmp_path: Path,
) -> None:
    out = tmp_path / "report.json"
    out.parent.mkdir(exist_ok=True)
    stderr_log = out.with_suffix(out.suffix + ".stderr.log")
    stderr_log.write_text("retained\n", encoding="utf-8")

    with pytest.raises(FileExistsError):
        MODULE.reserve_report_paths(out)

    assert stderr_log.read_text(encoding="utf-8") == "retained\n"
    assert not out.exists()
    assert not out.with_suffix(out.suffix + ".jsonl").exists()

    stderr_log.unlink()
    descriptors = MODULE.reserve_report_paths(out)
    identities = MODULE.reserved_report_identities(descriptors)
    for descriptor in descriptors:
        MODULE.os.close(descriptor)
    MODULE.remove_reserved_report_paths(out, identities)
    assert all(not path.exists() for path in MODULE.report_paths(out))

    state = MODULE.create_private_state(tmp_path / "private.state")
    (state.home / "owned").write_text("owned\n", encoding="utf-8")
    MODULE.remove_private_state(state)
    assert not state.root.exists()
    assert not any(
        path.name.startswith(".iroha-profile-cleanup-")
        for path in tmp_path.iterdir()
    )


@pytest.mark.parametrize(
    "cargo_args",
    (
        ["build", "--artifact-dir", "/tmp/escape"],
        ["build", "--lockfile-path=/tmp/escape.lock"],
        ["build", "--target-dir", "/tmp/escape"],
        ["build", "--target-dir=/tmp/escape"],
        ["build", "--build-dir", "/tmp/escape"],
        ["build", "--build-dir=/tmp/escape"],
        ["build", "--config", "build.target-dir='/tmp/escape'"],
        ["build", "--config=build.target-dir='/tmp/escape'"],
    ),
)
def test_validate_cargo_controls_rejects_write_redirection(
    tmp_path: Path, cargo_args: list[str]
) -> None:
    with pytest.raises(ValueError, match="controlled by the profiler"):
        MODULE.validate_cargo_controls(
            MODULE.normalized_cargo_args(cargo_args, 1), tmp_path
        )


@pytest.mark.parametrize("selector", [
    ["-m", "nested/Cargo.toml"], ["-m=nested/Cargo.toml"],
    ["-mnested/Cargo.toml"], ["-qrm", "nested/Cargo.toml"],
    ["-vvmnested/Cargo.toml"],
])
def test_short_manifest_is_confined_and_mapped(tmp_path: Path, selector: list[str]) -> None:
    root = tmp_path.resolve() / "repo"
    nested = root / "nested"
    nested.mkdir(parents=True)
    (nested / "Cargo.toml").touch()
    snapshot = tmp_path / "snapshot"
    args = MODULE.normalized_cargo_args(
        ["test", *selector, "-pmodel", "-Fmemory", "--", "-mignored"], 1
    )
    MODULE.validate_cargo_controls(args, root)
    actual = MODULE.cargo_execution_args(args, root, snapshot)
    assert str(snapshot / "nested/Cargo.toml") in actual
    assert actual[actual.index("--"):] == ["--", "-mignored"]
    assert "-pmodel" in actual and "-Fmemory" in actual
    if selector[0].startswith(("-qr", "-vv")):
        assert selector[0][:3] in actual
    (tmp_path / "Cargo.toml").touch()
    escaping = [item.replace("nested/", "../") for item in selector]
    with pytest.raises(ValueError, match="inside the repository"):
        MODULE.validate_cargo_controls(MODULE.normalized_cargo_args(["build", *escaping], 1), root)


@pytest.mark.parametrize("selector", [
    ["-qm", "member/Cargo.toml"], ["--manifest-path=member/Cargo.toml"],
])
def test_isolated_manifest_keeps_its_source_directory(tmp_path: Path, selector: list[str]) -> None:
    root = tmp_path.resolve() / "repo"
    member = root / "member"
    template = root / "template"
    member.mkdir(parents=True)
    template.mkdir()
    (template / "Cargo.toml").touch()
    (member / "Cargo.toml").symlink_to("../template/Cargo.toml")
    snapshot = tmp_path / "snapshot"
    args = MODULE.normalized_cargo_args(["check", *selector], 1)
    MODULE.validate_cargo_controls(args, root)
    execution = MODULE.cargo_execution_args(args, root, snapshot)
    assert str(snapshot / "member/Cargo.toml") in [
        arg.removeprefix("--manifest-path=") for arg in execution
    ]
    duplicate = MODULE.normalized_cargo_args(["check", *selector, "-mtemplate/Cargo.toml"], 1)
    with pytest.raises(ValueError, match="multiple.*manifest"):
        MODULE.validate_cargo_controls(duplicate, root)


@pytest.mark.parametrize("outside", ["directory", "destination"])
def test_isolated_manifest_confines_both_ends_of_symlink(tmp_path: Path, outside: str) -> None:
    root = tmp_path.resolve() / "repo"
    root.mkdir()
    member, template = root / "Cargo.toml", root.parent / "Cargo.toml"
    if outside == "directory":
        member, template = template, member
    template.touch()
    member.symlink_to(template)
    args = MODULE.normalized_cargo_args(["build", "-m", str(member)], 1)
    with pytest.raises(ValueError, match="inside the repository"):
        MODULE.validate_cargo_controls(args, root)


def test_validate_cargo_controls_confines_manifest_path(tmp_path: Path) -> None:
    root = tmp_path / "repo"
    root.mkdir()
    manifest = root / "member" / "Cargo.toml"
    manifest.parent.mkdir()
    manifest.write_text("[package]\nname='member'\n", encoding="utf-8")
    MODULE.validate_cargo_controls(
        MODULE.normalized_cargo_args(
            ["build", "--manifest-path", "member/Cargo.toml"], 1
        ),
        root,
    )
    with pytest.raises(ValueError, match="inside the repository"):
        MODULE.validate_cargo_controls(
            MODULE.normalized_cargo_args(
                ["build", "--manifest-path", str(tmp_path / "Cargo.toml")], 1
            ),
            root,
        )


def test_cargo_execution_args_maps_relative_manifest_into_snapshot(
    tmp_path: Path,
) -> None:
    root = tmp_path / "repo"
    manifest = root / "member" / "Cargo.toml"
    manifest.parent.mkdir(parents=True)
    manifest.write_text("[package]\nname='member'\n", encoding="utf-8")
    snapshot = tmp_path / "report.state" / "source"
    (snapshot / "member").mkdir(parents=True)
    (snapshot / "member" / "Cargo.toml").write_bytes(manifest.read_bytes())
    cargo_args = MODULE.normalized_cargo_args(
        ["build", "--manifest-path", "member/Cargo.toml"], 1
    )

    MODULE.validate_cargo_controls(cargo_args, root)
    execution = MODULE.cargo_execution_args(cargo_args, root, snapshot)

    value = execution[execution.index("--manifest-path") + 1]
    assert value == str(snapshot / "member" / "Cargo.toml")
    assert Path(value).is_relative_to(snapshot)
    assert not Path(value).is_relative_to(root)


@pytest.mark.parametrize(
    "target",
    (
        "../caller-target.json",
        "nested/spec.json",
        r"nested\spec.json",
        ".",
        "..",
    ),
)
def test_validate_cargo_controls_rejects_path_like_targets(
    tmp_path: Path, target: str
) -> None:
    with pytest.raises(ValueError, match="target triple"):
        MODULE.validate_cargo_controls(
            MODULE.normalized_cargo_args(["build", "--target", target], 1),
            tmp_path,
        )


@pytest.mark.parametrize("subcommand", ["clean", "install", "run", "vendor"])
def test_normalized_cargo_args_rejects_non_compile_subcommands(
    subcommand: str,
) -> None:
    with pytest.raises(ValueError, match="build, check, or test"):
        MODULE.normalized_cargo_args([subcommand], 1)


@pytest.mark.parametrize("option", ["--locked", "--offline"])
def test_validate_cargo_controls_requires_exact_single_policy_flag(
    tmp_path: Path, option: str
) -> None:
    args = MODULE.normalized_cargo_args(["build"], 1)
    args.insert(1, option)
    with pytest.raises(ValueError, match="exactly one"):
        MODULE.validate_cargo_controls(args, tmp_path)


def test_minimal_environment_is_closed_and_cargo_pinned(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    root = tmp_path / "repo"
    root.mkdir()
    target = tmp_path / "target"
    cargo_home = tmp_path / "cargo-home"
    rustup_home = tmp_path / "rustup-home"
    state = tmp_path / "state"
    rustc = tmp_path / "rustc"
    for directory in (target, cargo_home, rustup_home, state / "home", state / "tmp"):
        directory.mkdir(parents=True)
    cargo_home.chmod(0o700)
    rustup_home.chmod(0o700)
    rustc.write_text("tool\n", encoding="utf-8")
    monkeypatch.setenv("UNREVIEWED_PROFILE_INPUT", "must-not-leak")
    monkeypatch.setenv("CARGO_TARGET_DIR", str(root / "escape"))
    monkeypatch.setenv("RUSTFLAGS", "must-not-leak")

    environment = MODULE.minimal_environment(
        root, root, target, 3, cargo_home, rustup_home, state, rustc, "a" * 40
    )

    assert "UNREVIEWED_PROFILE_INPUT" not in environment
    assert "RUSTFLAGS" not in environment
    assert environment["CARGO_NET_OFFLINE"] == "true"
    assert environment["CARGO_TARGET_DIR"] == str(target)
    assert environment["CARGO_BUILD_JOBS"] == "3"
    assert environment["CARGO_HOME"] == str(cargo_home)
    assert environment["RUSTUP_HOME"] == str(rustup_home)
    assert environment["HOME"] == str(state / "home")
    assert environment["TMPDIR"] == str(state / "tmp")
    assert environment["RUSTC"] == str(rustc)
    assert environment["IROHA_GIT_COMMIT_HASH"] == "a" * 40
    assert environment["VERGEN_GIT_SHA"] == "a" * 40
    assert environment["GIT_OPTIONAL_LOCKS"] == "0"
    assert environment["GIT_CONFIG_NOSYSTEM"] == "1"
    assert environment["GIT_CONFIG_GLOBAL"] == MODULE.os.devnull
    assert environment["GIT_CONFIG_COUNT"] == "5"
    assert environment["GIT_CONFIG_KEY_0"] == "core.fsmonitor"
    assert environment["GIT_CONFIG_VALUE_0"] == "false"
    assert environment["GIT_CONFIG_KEY_4"] == "core.pager"
    assert environment["GIT_CONFIG_VALUE_4"] == ""
    assert environment["GIT_PAGER"] == ""
    assert environment["GIT_TERMINAL_PROMPT"] == "0"


def test_bounded_relative_path_checks_depth_and_encoded_bytes(monkeypatch: pytest.MonkeyPatch) -> None:
    monkeypatch.setattr(MODULE, "_MAX_TREE_DEPTH", 2)
    monkeypatch.setattr(MODULE, "_MAX_TREE_PATH_BYTES", 6)
    assert MODULE._bounded_relative_path("a/éé") == Path("a/éé")
    for invalid in ("", "/a", "../a", "a/../b", "a/b/c", "a/ééx"):
        with pytest.raises(ValueError, match="unsafe or over-limit"):
            MODULE._bounded_relative_path(invalid)


@pytest.mark.parametrize("create", [False, True])
def test_relative_parent_uses_the_validated_path(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch, create: bool,
) -> None:
    parent = tmp_path / "first" / "second"
    if not create:
        parent.mkdir(parents=True)
    resolve = MODULE._ensure_relative_parent_fd if create else MODULE._open_relative_parent_fd
    parsed = []

    def parse(relative: str) -> Path:
        parsed.append(relative)
        return Path(relative)

    monkeypatch.setattr(MODULE, "Path", parse)
    root_fd = os.open(tmp_path, os.O_RDONLY)
    try:
        fd, name = resolve(root_fd, "first/second/source.rs")
        try:
            assert name == "source.rs"
            assert os.path.samestat(os.fstat(fd), parent.stat())
            assert parsed == ["first/second/source.rs"]
        finally:
            os.close(fd)
    finally:
        os.close(root_fd)


@pytest.mark.parametrize("relative", ["./docs", "docs/", "a//b", "a/./b"])
def test_git_snapshots_reject_noncanonical_bounded_paths(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch, relative: str,
) -> None:
    oid = "1" * 40
    raw = f"160000 {oid} 0\t{relative}\0".encode()
    monkeypatch.setattr(MODULE.subprocess, "check_output", lambda *args, **kwargs: raw)
    with pytest.raises(ValueError, match="invalid or duplicate Git index entry"):
        MODULE.git_index_entries(tmp_path, {}, "/git", tmp_path)
    with pytest.raises(ValueError, match="invalid local gitlink object identity"):
        MODULE.source_fingerprint(tmp_path, [relative], gitlinks={relative: oid})


@pytest.mark.parametrize("size", [40, 64])
def test_git_object_ids_are_lowercase_nonzero_hex_only(size: int) -> None:
    assert MODULE._valid_git_oid("0" * (size - 1) + "f")
    assert MODULE._valid_git_oid("a" * size)
    for value in ("0" * size, "a" * (size - 1), "a" * (size + 1)):
        assert not MODULE._valid_git_oid(value)
    for invalid in ("A", "g", " ", "\n", "０"):
        assert not MODULE._valid_git_oid("0" * (size - 1) + invalid)
    assert not MODULE._valid_git_oid(b"a" * size)


@pytest.mark.parametrize("require_directory", [True, False])
def test_child_directory_checks_type_once_and_preserves_witness(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch, require_directory: bool,
) -> None:
    directory = tmp_path / "child"
    directory.mkdir()
    (tmp_path / "file").write_bytes(b"payload")
    (tmp_path / "link").symlink_to(directory, target_is_directory=True)
    if not require_directory:
        monkeypatch.setattr(MODULE, "_DIRECTORY_FLAGS", MODULE._DIRECTORY_FLAGS & ~os.O_DIRECTORY)

    observed = directory.stat()
    fstat = os.fstat
    calls = []

    def record(fd: int) -> os.stat_result:
        calls.append(fd)
        return fstat(fd)

    root_fd = os.open(tmp_path, os.O_RDONLY)
    try:
        monkeypatch.setattr(MODULE.os, "fstat", record)
        fd = MODULE._open_child_directory_at(root_fd, "child", display=directory)
        try:
            assert os.path.samestat(fstat(fd), observed)
            assert calls == ([] if require_directory else [fd])
        finally:
            os.close(fd)
        for name in ("file", "link"):
            with pytest.raises((OSError, ValueError)):
                MODULE._open_child_directory_at(root_fd, name, display=name)
        directory.rename(tmp_path / "original")
        directory.mkdir()
        with pytest.raises(ValueError, match="changed while opened"):
            MODULE._open_child_directory_at(root_fd, "child", observed, display=directory)
    finally:
        os.close(root_fd)


def test_source_fingerprint_is_order_independent_and_content_bound(
    tmp_path: Path,
) -> None:
    """The source identity binds path, mode, and content in sorted path order."""
    (tmp_path / "a.rs").write_text("fn a() {}\n", encoding="utf-8")
    (tmp_path / "b.rs").write_text("fn b() {}\n", encoding="utf-8")
    first = MODULE.source_fingerprint(tmp_path, ["a.rs", "b.rs"])
    assert first == MODULE.source_fingerprint(tmp_path, ["b.rs", "a.rs"])
    assert first.files == 2
    assert first.deleted == 0
    (tmp_path / "b.rs").write_text("fn changed() {}\n", encoding="utf-8")
    assert MODULE.source_fingerprint(tmp_path, ["a.rs", "b.rs"]).sha256 != first.sha256


def test_source_fingerprint_binds_tracked_deletions(tmp_path: Path) -> None:
    """A dirty tracked deletion is an input state, not a profiling race."""
    (tmp_path / "present.rs").write_text("fn present() {}\n", encoding="utf-8")
    with_deleted = MODULE.source_fingerprint(
        tmp_path,
        ["deleted.rs", "present.rs"],
    )
    without_deleted = MODULE.source_fingerprint(tmp_path, ["present.rs"])
    assert with_deleted.files == 1
    assert with_deleted.deleted == 1
    assert with_deleted.sha256 != without_deleted.sha256


def test_source_snapshot_is_inode_independent_and_preserves_dirty_deletion(
    tmp_path: Path,
) -> None:
    root = tmp_path / "repo"
    root.mkdir()
    dirty = root / "dirty.rs"
    dirty.write_text("dirty bytes\n", encoding="utf-8")
    snapshot = tmp_path / "snapshot"

    fingerprint = MODULE.capture_source_snapshot(
        root, ["deleted.rs", "dirty.rs"], snapshot
    )

    assert fingerprint.deleted == 1
    assert (snapshot / "dirty.rs").read_bytes() == dirty.read_bytes()
    assert (snapshot / "dirty.rs").stat().st_ino != dirty.stat().st_ino
    assert not (snapshot / "deleted.rs").exists()


def test_bounded_tree_copy_rejects_absolute_symlink(tmp_path: Path) -> None:
    source = tmp_path / "source"
    source.mkdir()
    outside = tmp_path / "outside"
    outside.write_text("outside\n", encoding="utf-8")
    (source / "escape").symlink_to(outside)

    with pytest.raises(ValueError, match="absolute target"):
        MODULE.copy_bounded_tree(source, tmp_path / "copy")


@pytest.mark.parametrize("target", ["missing", "absent/nested/artifact"])
def test_source_snapshot_preserves_missing_internal_artifact(
    tmp_path: Path, target: str
) -> None:
    """Unavailable optional artifacts remain absent and bound by the source seal."""
    root = tmp_path / "repo"
    (root / "sdk").mkdir(parents=True)
    link = root / "sdk" / "bridge"
    link.symlink_to(target)
    snapshot = tmp_path / "snapshot"

    fingerprint = MODULE.capture_source_snapshot(root, ["sdk/bridge"], snapshot)

    copied = snapshot / "sdk" / "bridge"
    assert copied.is_symlink()
    assert str(copied.readlink()) == target
    assert not copied.exists()
    assert fingerprint == MODULE.source_fingerprint(snapshot, ["sdk/bridge"])
    link.unlink()
    link.symlink_to("different")
    assert fingerprint != MODULE.source_fingerprint(root, ["sdk/bridge"])


def test_cache_snapshot_rejects_missing_artifact(tmp_path: Path) -> None:
    """Writable tool and dependency caches require complete link targets."""
    source = tmp_path / "cache"
    source.mkdir()
    (source / "proxy").symlink_to("missing")

    with pytest.raises(ValueError, match="target is unavailable"):
        MODULE.copy_bounded_tree(source, tmp_path / "copy")


@pytest.mark.parametrize("target", ["/missing/artifact", "../../missing"])
def test_source_snapshot_rejects_missing_external_artifact(
    tmp_path: Path, target: str
) -> None:
    """An unavailable target never permits an absolute or escaping source link."""
    root = tmp_path / "repo"
    (root / "sdk").mkdir(parents=True)
    (root / "sdk" / "bridge").symlink_to(target)
    snapshot = tmp_path / "snapshot"

    with pytest.raises(ValueError, match="absolute target|escapes its input root"):
        MODULE.capture_source_snapshot(root, ["sdk/bridge"], snapshot)

    assert not snapshot.exists()


@pytest.mark.parametrize("missing", [False, True])
def test_symlink_parent_traversal_resolves_links_before_dotdot(
    tmp_path: Path, missing: bool
) -> None:
    """Lexical normalization must not hide an escape through an earlier link."""
    root = tmp_path / "repo"
    (root / "nested").mkdir(parents=True)
    (root / "nested" / "up").symlink_to("..")
    (root / "payload").write_text("inside\n", encoding="utf-8")
    payload = "missing" if missing else "payload"
    (root / "escape").symlink_to(f"nested/up/../{payload}")

    with pytest.raises(ValueError, match="escapes its input root"):
        MODULE.capture_source_snapshot(root, ["escape", "nested/up"], tmp_path / "copy")


def test_source_snapshot_preserves_internal_link_chain(tmp_path: Path) -> None:
    """Resolution follows nested relative targets from their containing directory."""
    root = tmp_path / "repo"
    (root / "nested" / "deeper").mkdir(parents=True)
    (root / "nested" / "deeper" / "up").symlink_to("..")
    (root / "nested" / "payload").write_text("payload\n", encoding="utf-8")
    (root / "bridge").symlink_to("nested/deeper/up/payload")
    paths = ["bridge", "nested/deeper/up", "nested/payload"]
    snapshot = tmp_path / "snapshot"

    fingerprint = MODULE.capture_source_snapshot(root, paths, snapshot)

    assert (snapshot / "bridge").read_text(encoding="utf-8") == "payload\n"
    assert fingerprint == MODULE.source_fingerprint(snapshot, paths)


def test_bounded_tree_copy_rejects_relative_symlink_chain_escape(
    tmp_path: Path,
) -> None:
    source = tmp_path / "source"
    source.mkdir()
    outside = tmp_path / "outside"
    outside.mkdir()
    (outside / "payload").write_text("outside\n", encoding="utf-8")
    (source / "bridge").symlink_to("../outside", target_is_directory=True)
    (source / "escape").symlink_to("bridge/payload")

    with pytest.raises(ValueError, match="escapes its input root"):
        MODULE.copy_bounded_tree(source, tmp_path / "copy", roots=("escape",))


def test_bounded_tree_copy_never_writes_through_replaced_ancestor(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    source = tmp_path / "source"
    (source / "nested").mkdir(parents=True)
    (source / "nested" / "payload").write_text("trusted\n", encoding="utf-8")
    destination = tmp_path / "copy"
    moved_destination = tmp_path / "moved-destination-child"
    outside = tmp_path / "outside"
    outside.mkdir()
    real_open = MODULE.os.open
    swapped = False

    def racing_open(path: object, flags: int, *args: object, **kwargs: object) -> int:
        nonlocal swapped
        if path == "payload" and flags & MODULE.os.O_WRONLY and not swapped:
            swapped = True
            (destination / "nested").rename(moved_destination)
            (destination / "nested").symlink_to(outside, target_is_directory=True)
        return real_open(path, flags, *args, **kwargs)

    monkeypatch.setattr(MODULE.os, "open", racing_open)
    with pytest.raises((OSError, ValueError)):
        MODULE.copy_bounded_tree(source, destination)

    assert swapped is True
    assert not (outside / "payload").exists()
    assert (moved_destination / "payload").read_text(encoding="utf-8") == "trusted\n"


def test_source_snapshot_rejects_replaced_source_ancestor(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    root = tmp_path / "repo"
    (root / "src").mkdir(parents=True)
    (root / "src" / "lib.rs").write_text("fn trusted() {}\n", encoding="utf-8")
    moved_source = tmp_path / "moved-source"
    snapshot = tmp_path / "snapshot"
    real_read = MODULE._read_regular_stable_at
    reads = 0

    def racing_read(
        parent_fd: int,
        name: str,
        metadata: object,
        display: object,
    ) -> bytes:
        nonlocal reads
        if Path(display) == root / "src" / "lib.rs":
            reads += 1
            if reads == 2:
                (root / "src").rename(moved_source)
                (root / "src").symlink_to(
                    moved_source, target_is_directory=True
                )
        return real_read(parent_fd, name, metadata, display)

    monkeypatch.setattr(MODULE, "_read_regular_stable_at", racing_read)
    with pytest.raises((OSError, ValueError)):
        MODULE.capture_source_snapshot(root, ["src/lib.rs"], snapshot)

    assert reads >= 2
    assert not snapshot.exists()
    assert (moved_source / "lib.rs").read_text(encoding="utf-8") == (
        "fn trusted() {}\n"
    )


def test_failed_tree_copy_never_deletes_replacement_directory(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    source = tmp_path / "source"
    source.mkdir()
    (source / "payload").write_text("trusted\n", encoding="utf-8")
    destination = tmp_path / "copy"
    saved_owned_copy = tmp_path / "saved-owned-copy"
    caller_directory = tmp_path / "caller-directory"
    caller_directory.mkdir()
    (caller_directory / "sentinel").write_text("must survive\n", encoding="utf-8")
    real_read = MODULE._read_regular_stable_at
    reads = 0

    def racing_read(
        parent_fd: int,
        name: str,
        metadata: object,
        display: object,
    ) -> bytes:
        nonlocal reads
        if Path(display) == source / "payload":
            reads += 1
            if reads == 2:
                destination.rename(saved_owned_copy)
                caller_directory.rename(destination)
                raise ValueError("forced failure after destination replacement")
        return real_read(parent_fd, name, metadata, display)

    monkeypatch.setattr(MODULE, "_read_regular_stable_at", racing_read)
    with pytest.raises(ValueError, match="forced failure"):
        MODULE.copy_bounded_tree(source, destination)

    assert (destination / "sentinel").read_text(encoding="utf-8") == "must survive\n"
    assert saved_owned_copy.is_dir()


def test_report_and_state_cleanup_never_delete_replacements(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    out = tmp_path / "report.json"
    descriptors = MODULE.reserve_report_paths(out)
    identities = MODULE.reserved_report_identities(descriptors)
    for descriptor in descriptors:
        MODULE.os.close(descriptor)
    caller_file = tmp_path / "caller-file"
    caller_file.write_text("caller file survives\n", encoding="utf-8")
    saved_report = tmp_path / "saved-owned-report"

    state = MODULE.create_private_state(tmp_path / "report.state")
    (state.home / "private").write_text("state\n", encoding="utf-8")
    caller_directory = tmp_path / "caller-directory"
    caller_directory.mkdir()
    (caller_directory / "sentinel").write_text(
        "caller directory survives\n", encoding="utf-8"
    )
    saved_state = tmp_path / "saved-owned-state"
    real_rename = MODULE.os.rename
    real_rename_noreplace = MODULE._rename_noreplace_at
    report_swapped = False
    state_swapped = False
    rollback_collided = False

    def racing_rename(
        source: object, destination: object, *args: object, **kwargs: object
    ) -> None:
        nonlocal report_swapped, state_swapped
        if source == state.name and not state_swapped:
            state_swapped = True
            real_rename(state.root, saved_state)
            real_rename(caller_directory, state.root)
        real_rename(source, destination, *args, **kwargs)

    real_link = MODULE.os.link

    def racing_link(
        source: object, destination: object, *args: object, **kwargs: object
    ) -> None:
        nonlocal report_swapped
        if source == out.name and not report_swapped:
            report_swapped = True
            real_rename(out, saved_report)
            real_rename(caller_file, out)
        real_link(source, destination, *args, **kwargs)

    def racing_rename_noreplace(
        parent_fd: int, source: str, destination: str
    ) -> None:
        nonlocal rollback_collided
        if destination == state.name and not rollback_collided:
            rollback_collided = True
            MODULE.os.mkdir(destination, 0o700, dir_fd=parent_fd)
            collision = MODULE.os.open(
                destination, MODULE._DIRECTORY_FLAGS, dir_fd=parent_fd
            )
            try:
                sentinel = MODULE.os.open(
                    "collision-sentinel",
                    MODULE.os.O_WRONLY
                    | MODULE.os.O_CREAT
                    | MODULE.os.O_EXCL,
                    0o600,
                    dir_fd=collision,
                )
                MODULE.os.close(sentinel)
            finally:
                MODULE.os.close(collision)
        real_rename_noreplace(parent_fd, source, destination)

    monkeypatch.setattr(MODULE.os, "rename", racing_rename)
    monkeypatch.setattr(MODULE.os, "link", racing_link)
    monkeypatch.setattr(MODULE, "_rename_noreplace_at", racing_rename_noreplace)
    MODULE.remove_reserved_report_paths(out, identities)
    with pytest.raises(ValueError, match="replacement retained as") as caught:
        MODULE.remove_private_state(state)

    assert report_swapped is True
    assert state_swapped is True
    assert rollback_collided is True
    assert saved_report.is_file()
    assert saved_state.is_dir()
    assert out.read_text(encoding="utf-8") == "caller file survives\n"
    assert (state.root / "collision-sentinel").is_file()
    retained_name = (
        str(caught.value).split("retained as '", 1)[1].split("'", 1)[0]
    )
    retained = tmp_path / retained_name
    assert (retained / "sentinel").read_text(encoding="utf-8") == (
        "caller directory survives\n"
    )
    assert [
        path
        for path in tmp_path.iterdir()
        if path.name.startswith(".iroha-profile-cleanup-")
    ] == [retained]


def test_report_cleanup_rolls_back_a_swap_at_quarantine_rename(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    out = tmp_path / "report.json"
    descriptors = MODULE.reserve_report_paths(out)
    identities = MODULE.reserved_report_identities(descriptors)
    for descriptor in descriptors:
        MODULE.os.close(descriptor)
    caller_file = tmp_path / "caller-file"
    caller_file.write_text("caller survives at output\n", encoding="utf-8")
    saved_owned_report = tmp_path / "saved-owned-report"
    real_rename = MODULE.os.rename
    swapped = False

    def racing_rename(
        source: object, destination: object, *args: object, **kwargs: object
    ) -> None:
        nonlocal swapped
        if source == out.name and not swapped:
            swapped = True
            real_rename(out, saved_owned_report)
            real_rename(caller_file, out)
        real_rename(source, destination, *args, **kwargs)

    monkeypatch.setattr(MODULE.os, "rename", racing_rename)
    with pytest.raises(ValueError, match="replacement restored"):
        MODULE.remove_reserved_report_paths(out, identities)

    assert swapped is True
    assert out.read_text(encoding="utf-8") == "caller survives at output\n"
    assert saved_owned_report.is_file()
    assert not any(
        path.name.startswith(".iroha-profile-cleanup-")
        for path in tmp_path.iterdir()
    )


def test_report_cleanup_restores_swap_at_atomic_final_removal(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    out = tmp_path / "report.json"
    descriptors = MODULE.reserve_report_paths(out)
    identities = MODULE.reserved_report_identities(descriptors)
    for descriptor in descriptors:
        MODULE.os.close(descriptor)
    foreign = tmp_path / "foreign"
    foreign.write_text("must survive\n", encoding="utf-8")
    saved_owned = tmp_path / "saved-owned"
    real_swap = MODULE._rename_swap_at
    swapped = False

    def racing_swap(parent_fd: int, left: str, right: str) -> None:
        nonlocal swapped
        if not swapped:
            swapped = True
            MODULE.os.rename(
                left,
                saved_owned.name,
                src_dir_fd=parent_fd,
                dst_dir_fd=parent_fd,
            )
            MODULE.os.rename(
                foreign.name,
                left,
                src_dir_fd=parent_fd,
                dst_dir_fd=parent_fd,
            )
        real_swap(parent_fd, left, right)

    monkeypatch.setattr(MODULE, "_rename_swap_at", racing_swap)
    with pytest.raises(ValueError, match="foreign entry restored"):
        MODULE._remove_owned_path(out, identities[0])

    assert swapped is True
    assert not foreign.exists()
    quarantines = [
        path
        for path in tmp_path.iterdir()
        if path.name.startswith(".iroha-profile-cleanup-")
    ]
    assert len(quarantines) == 1
    assert quarantines[0].read_text(encoding="utf-8") == "must survive\n"
    assert saved_owned.is_file()


def test_writable_tree_rejects_hardlinks_to_caller_inputs(tmp_path: Path) -> None:
    caller = tmp_path / "caller.rs"
    caller.write_text("caller\n", encoding="utf-8")
    target = tmp_path / "target"
    target.mkdir()
    target_link = target / "artifact"
    MODULE.os.link(caller, target_link)

    with pytest.raises(ValueError, match="hard-linked"):
        MODULE.validate_writable_tree(target, label="--target-dir")

    cache = tmp_path / "cargo-home"
    (cache / "registry").mkdir(parents=True)
    cache_link = cache / "registry" / "seed"
    MODULE.os.link(caller, cache_link)
    with pytest.raises(ValueError, match="hard-linked"):
        MODULE.copy_bounded_tree(
            cache,
            tmp_path / "private-cache",
            roots=("registry",),
            reject_source_hardlinks=True,
        )
    assert caller.read_text(encoding="utf-8") == "caller\n"


def test_cargo_controls_never_disclose_original_caller_paths(tmp_path: Path) -> None:
    root = tmp_path / "repo"
    root.mkdir()
    cargo_home = tmp_path / "cargo-home"
    rustup_home = tmp_path / "rustup-home"
    cargo_home.mkdir()
    rustup_home.mkdir()
    caller_target = root / "caller-target.json"
    caller_target.write_text("{}\n", encoding="utf-8")
    root_alias = tmp_path / "repo-alias"
    root_alias.symlink_to(root, target_is_directory=True)

    with pytest.raises(ValueError, match="target triple"):
        MODULE.validate_cargo_controls(
            MODULE.normalized_cargo_args(
                ["build", "--target", str(caller_target)], 1
            ),
            root,
            (cargo_home, rustup_home),
        )
    with pytest.raises(ValueError, match="must not disclose"):
        MODULE.validate_cargo_controls(
            MODULE.normalized_cargo_args(
                ["build", f"--features=leak={cargo_home / 'secret'}"], 1
            ),
            root,
            (cargo_home, rustup_home),
        )
    with pytest.raises(ValueError, match="must not disclose"):
        MODULE.validate_cargo_controls(
            MODULE.normalized_cargo_args(
                ["build", f"--features={root_alias / 'caller-target.json'}"],
                1,
            ),
            root,
            (cargo_home, rustup_home),
        )
    assert caller_target.exists()


def test_git_inventory_uses_closed_config_and_external_cwd(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    root = tmp_path / "repo"
    root.mkdir()
    safe_cwd = tmp_path / "safe"
    safe_cwd.mkdir()
    observed: dict[str, object] = {}

    def check_output(command: list[str], **kwargs: object) -> bytes:
        observed["command"] = command
        observed["cwd"] = kwargs["cwd"]
        return b"Cargo.toml\0"

    monkeypatch.setattr(MODULE.subprocess, "check_output", check_output)
    paths = MODULE.tracked_and_untracked_paths(
        root, {"PATH": "/bin"}, "/fake/git", safe_cwd
    )

    assert paths == ["Cargo.toml"]
    assert observed["cwd"] == safe_cwd
    command = observed["command"]
    assert "--no-pager" in command
    assert "--no-optional-locks" in command
    assert "core.fsmonitor=false" in command
    assert "core.hooksPath=/dev/null" in command
    assert "core.untrackedCache=false" in command
    assert f"core.excludesFile={MODULE.os.devnull}" in command
    assert command[command.index("-C") + 1] == str(root)


def test_verify_isolated_tool_binds_path_original_and_copy(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    original = tmp_path / "original"
    invoked = tmp_path / "private"
    original.write_bytes(b"tool-v1")
    invoked.write_bytes(b"tool-v1")
    original.chmod(0o700)
    invoked.chmod(0o700)
    digest = MODULE.sha256_bytes(b"tool-v1")
    identity = {
        "discovered_path": str(original),
        "launcher_path": str(original),
        "launcher_sha256": digest,
        "resolved_path": str(original),
        "invoked_path": str(invoked),
        "sha256": digest,
    }
    monkeypatch.setattr(MODULE.shutil, "which", lambda *_args, **_kwargs: str(original))

    MODULE.verify_isolated_tool("cargo", identity, str(tmp_path))
    original.write_bytes(b"tool-v2")
    with pytest.raises(ValueError, match="launcher changed"):
        MODULE.verify_isolated_tool("cargo", identity, str(tmp_path))


def test_parse_cargo_messages_has_stable_unit_inventory() -> None:
    """Absolute artifact paths and message order do not affect unit identity."""
    artifact_a = {
        "reason": "compiler-artifact",
        "package_id": "path+file:///repo/crates/a#a@0.1.0",
        "manifest_path": "/repo/crates/a/Cargo.toml",
        "target": {"name": "a", "kind": ["lib"], "crate_types": ["lib"], "src_path": "/repo/crates/a/src/lib.rs"},
        "profile": {
            "opt_level": "0",
            "debuginfo": 2,
            "debug_assertions": True,
            "overflow_checks": True,
            "test": False,
        },
        "features": ["z", "a"],
        "filenames": ["/one/target/debug/liba.rlib"],
        "fresh": False,
    }
    artifact_b = {
        **artifact_a,
        "package_id": "registry+https://example.invalid#index#b@1.0.0",
        "manifest_path": "/cache/b/Cargo.toml",
        "target": {"name": "b", "kind": ["proc-macro"], "crate_types": ["proc-macro"], "src_path": "/cache/b/src/lib.rs"},
        "features": [],
        "filenames": ["/two/target/debug/libb.so"],
        "fresh": True,
    }
    lines = [
        "not json\n",
        "[]\n",
        MODULE.canonical_json_bytes(artifact_b).decode() + "\n",
        MODULE.canonical_json_bytes(artifact_a).decode() + "\n",
    ]
    streamed = MODULE.CargoMessages()
    for line in lines:
        streamed.consume(line)
    assert [unit["name"] for unit in streamed.units] == ["b", "a"]
    assert streamed.fresh == streamed.compiled == 1

    messages = MODULE.parse_cargo_messages(iter(lines))
    units = messages.units
    assert messages.artifacts == [artifact_b, artifact_a]
    assert [unit["name"] for unit in units] == ["a", "b"]
    assert units[0]["package_id"] == "workspace#a@0.1.0"
    assert units[0]["features"] == ["a", "z"]
    assert units[0]["source_path"] == "src/lib.rs"
    assert units[0]["profile"] == artifact_a["profile"]
    assert messages.fresh == 1
    assert messages.compiled == 1
    assert all("filenames" not in unit for unit in units)


def test_cargo_abbreviated_path_ids_retain_distinct_package_names() -> None:
    for base in ("/source", "/another%20checkout"):
        assert MODULE.normalized_package_id(f"path+file://{base}/crates/model#1.0.0") == "workspace#model@1.0.0"
        assert MODULE.normalized_package_id(f"path+file://{base}/crates/client#1.0.0") == "workspace#client@1.0.0"
        assert MODULE.normalized_package_id(f"path+file://{base}/core#mochi-core@1.0.0") == "workspace#mochi-core@1.0.0"
    with pytest.raises(ValueError, match="version"):
        MODULE.normalized_package_id("path+file:///source/model")


@pytest.mark.parametrize(
    "field,replacement",
    (
        ("source", {"bytes": 2, "deleted": 0, "files": 1, "sha256": "bb"}),
        ("git_revision", "new-revision"),
        ("cargo_lock_sha256", "new-lock"),
        ("toolchain", {"cargo": "cargo changed", "rustc": "rustc changed"}),
        ("selected_env", {"SOURCE_DATE_EPOCH": "1"}),
    ),
)
def test_changed_input_fields_detects_profile_input_drift(
    field: str, replacement: object
) -> None:
    """Every mutable source, revision, lock, and toolchain input is rechecked."""
    before = {
        "cargo_args": ["build", "--locked"],
        "cargo_lock_sha256": "old-lock",
        "git_revision": "old-revision",
        "jobs": 1,
        "label": "test",
        "profile_mode": "cold",
        "selected_env": {},
        "source": {"bytes": 1, "deleted": 0, "files": 1, "sha256": "aa"},
        "toolchain": {"cargo": "cargo stable", "rustc": "rustc stable"},
    }
    after = copy.deepcopy(before)
    after[field] = replacement

    assert MODULE.changed_input_fields(before, after) == [field]
    assert MODULE.changed_input_fields(before, copy.deepcopy(before)) == []


def test_main_isolates_source_cache_and_rustup_and_cleans_state(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    """A fake Cargo sees only copies; its source/cache writes cannot reach inputs."""

    fixture = _fake_profile_fixture(
        tmp_path, monkeypatch, mutate_source_snapshot=True
    )
    source = fixture["root"] / "source.rs"
    caller_source = source.read_bytes()
    caller_cache = MODULE.bounded_tree_fingerprint(fixture["cargo_home"])
    caller_rustup = MODULE.bounded_tree_fingerprint(fixture["rustup_home"])

    returncode = _run_profile(fixture)

    report = json.loads(fixture["report"].read_text(encoding="utf-8"))
    assert returncode == MODULE.INPUT_DRIFT_EXIT_CODE
    assert report["schema_version"] == 4
    assert report["valid"] is False
    assert report["result"]["returncode"] == 0
    assert report["input_validation"]["stable"] is False
    assert report["input_validation"]["changed_fields"] == ["execution_source"]
    assert report["input_sha256"] != report["input_validation"]["post_input_sha256"]
    assert source.read_bytes() == caller_source
    assert MODULE.bounded_tree_fingerprint(fixture["cargo_home"]) == caller_cache
    assert MODULE.bounded_tree_fingerprint(fixture["rustup_home"]) == caller_rustup
    assert not MODULE.private_state_path(fixture["report"]).exists()


@pytest.mark.parametrize("present", [False, True])
def test_isolated_main_rejects_gitlinks_even_when_the_worktree_path_is_missing(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch, capsys: pytest.CaptureFixture[str], present: bool
) -> None:
    """Local-only empty gitlink handling must not admit submodules in release snapshots."""
    fixture = _fake_profile_fixture(tmp_path, monkeypatch)
    if present:
        (fixture["root"] / "docs").mkdir()
    monkeypatch.setattr(MODULE, "git_index_entries", lambda *_: (
        ("docs", "160000", "a" * 40, 0),
    ))
    monkeypatch.setattr(MODULE, "capture_source_snapshot", lambda *_args, **_kwargs:
                        pytest.fail("isolated capture must reject the gitlink before copying"))
    returncode = _run_profile(fixture)
    assert returncode != 0
    assert "do not support Git submodules" in capsys.readouterr().err
    assert not MODULE.private_state_path(fixture["report"]).exists()


def test_main_binds_warm_target_and_accepts_private_cache_writes(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    fixture = _fake_profile_fixture(tmp_path, monkeypatch)
    fixture["target"].mkdir()
    (fixture["target"] / "warm-artifact").write_text("warm input\n", encoding="utf-8")
    warm = MODULE.bounded_tree_fingerprint(fixture["target"])
    caller_cache = MODULE.bounded_tree_fingerprint(fixture["cargo_home"])
    caller_rustup = MODULE.bounded_tree_fingerprint(fixture["rustup_home"])

    returncode = _run_profile(fixture, reuse_target=True)

    report = json.loads(fixture["report"].read_text(encoding="utf-8"))
    assert returncode == 0
    assert report["valid"] is True
    assert report["input"]["profile_mode"] == "warm"
    assert report["input"]["target_initial"] == MODULE.tree_fingerprint_json(warm)
    assert MODULE.bounded_tree_fingerprint(fixture["cargo_home"]) == caller_cache
    assert MODULE.bounded_tree_fingerprint(fixture["rustup_home"]) == caller_rustup
    assert not MODULE.private_state_path(fixture["report"]).exists()


def test_main_recaptures_tool_versions_and_caller_lock(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    fixture = _fake_profile_fixture(tmp_path, monkeypatch)
    lock = fixture["root"] / "Cargo.lock"
    original_lock = lock.read_bytes()
    probe = MODULE.command_output
    calls = []

    def version_probe(command, cwd, environment):
        output = probe(command, cwd, environment)
        if command[-1] == "-Vv":
            calls.append(Path(command[0]).name)
            if len(calls) == 4:
                # Change the caller's lock after the source tree has been rechecked.
                lock.write_bytes(b"changed lock")
                return "fake rustc 2.0"
        return output

    monkeypatch.setattr(MODULE, "command_output", version_probe)
    assert _run_profile(fixture) == MODULE.INPUT_DRIFT_EXIT_CODE
    report = json.loads(fixture["report"].read_text(encoding="utf-8"))
    assert calls == ["cargo", "rustc", "cargo", "rustc"]
    validation = report["input_validation"]
    assert validation["changed_fields"] == ["cargo_lock_sha256", "toolchain"]
    assert report["input"]["cargo_lock_sha256"] == MODULE.sha256_bytes(original_lock)
    assert validation["post_input"]["cargo_lock_sha256"] == MODULE.sha256_bytes(lock.read_bytes())
    assert validation["post_input"]["toolchain"]["rustc"]["version"] == "fake rustc 2.0"


def test_main_cleans_every_owned_path_when_late_manifest_resolution_fails(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    fixture = _fake_profile_fixture(tmp_path, monkeypatch)
    manifest = fixture["root"] / "Cargo.toml"
    real_reserve = MODULE.reserve_report_paths

    def reserve_then_remove_manifest(out: Path) -> tuple[int, int, int]:
        descriptors = real_reserve(out)
        manifest.unlink()
        return descriptors

    monkeypatch.setattr(MODULE, "reserve_report_paths", reserve_then_remove_manifest)
    returncode = _run_profile(fixture, "--manifest-path", str(manifest))

    assert returncode == 2
    assert not MODULE.private_state_path(fixture["report"]).exists()
    assert all(not path.exists() for path in MODULE.report_paths(fixture["report"]))


def _enable_fake_compilation(fixture: dict[str, Path], mutation: str) -> None:
    """Make fake Cargo launch the private wrapper and emit an actual artifact."""
    tools = fixture["rustup_home"] / "toolchains" / "test" / "bin"
    compiler = tools / "rustc"
    compiler.write_text(
        f"#!{sys.executable}\n"
        "import json, pathlib, sys\n"
        "if '-Vv' in sys.argv:\n"
        "    print('fake rustc 1.0'); sys.exit(0)\n"
        "out = pathlib.Path(sys.argv[sys.argv.index('--out-dir') + 1]) / 'libfixture.rlib'\n"
        "out.parent.mkdir(parents=True, exist_ok=True)\n"
        "out.write_bytes(b'compiled artifact')\n"
        "print(json.dumps({'artifact': str(out), 'emit': 'link'}), file=sys.stderr)\n",
        encoding="utf-8",
    )
    cargo = tools / "cargo"
    cargo.write_text(
        f"#!{sys.executable}\n"
        "import json, os, pathlib, subprocess, sys\n"
        "if '-Vv' in sys.argv:\n"
        "    print('fake cargo 1.0'); sys.exit(0)\n"
        f"mutation = {mutation!r}\n"
        "root = pathlib.Path.cwd()\n"
        "if mutation == 'source':\n"
        "    source = root / 'source.rs'; source.chmod(0o600); source.write_text('snapshot changed\\n')\n"
        "pathlib.Path(os.environ['CARGO_HOME'], 'build-write').write_text('private cache write\\n')\n"
        "timings = pathlib.Path(os.environ['CARGO_TARGET_DIR']) / 'cargo-timings'\n"
        "timings.mkdir(parents=True, exist_ok=True); (timings / 'cargo-timing.html').write_text('timing\\n')\n"
        "if mutation == 'no-artifacts':\n"
        "    print(json.dumps({'reason':'build-finished','success':True})); sys.exit(0)\n"
        "out_dir = pathlib.Path(os.environ['CARGO_TARGET_DIR']) / 'debug'\n"
        "out_dir.mkdir(parents=True, exist_ok=True)\n"
        "artifact = out_dir / 'libfixture.rlib'\n"
        "if mutation == 'ignored-wrapper-error':\n"
        "    subprocess.run([os.environ['RUSTC'], '--unsupported-fixture'])\n"
        "if mutation == 'missing':\n"
        "    artifact.write_bytes(b'compiled artifact')\n"
        "else:\n"
        "    os.environ['CARGO_MANIFEST_DIR'] = str(root)\n"
        "    result = subprocess.run([os.environ['RUSTC'],\n"
        "        '--crate-name', 'fixture', str(root / 'source.rs'), '--crate-type', 'lib',\n"
        "        '--error-format=json', '--json=diagnostic-rendered-ansi', '--out-dir', str(out_dir)])\n"
        "    if result.returncode: sys.exit(result.returncode)\n"
        "profile = {'opt_level':'0','debuginfo':0,'debug_assertions':True,'overflow_checks':True,'test':False}\n"
        "if mutation == 'profile': profile['opt_level'] = '3'\n"
        "if mutation == 'artifact': artifact.write_bytes(b'drifted artifact')\n"
        "if mutation == 'helper':\n"
        "    helper = pathlib.Path(os.environ['RUSTC']).parent / 'profile_rustc.py'\n"
        "    helper.chmod(0o600); helper.write_text('# changed helper\\n')\n"
        "print(json.dumps({'reason':'compiler-artifact', 'package_id':'path+file://' + str(root) + '#fixture@1.0.0',\n"
        "    'manifest_path': str(root / 'Cargo.toml'),\n"
        "    'target': {'name':'fixture', 'kind':['lib'], 'crate_types':['lib'], 'src_path':str(root / 'source.rs')},\n"
        "    'profile':profile, 'features':[], 'filenames':[str(artifact)], 'fresh':False}))\n"
        "if mutation != 'no-completion': print(json.dumps({'reason':'build-finished','success':True}))\n",
        encoding="utf-8",
    )

    compiler.chmod(0o700)
    cargo.chmod(0o700)


@pytest.mark.parametrize("mutation", ["none", "missing", "profile", "artifact", "helper", "no-artifacts", "no-completion", "ignored-wrapper-error"])
def test_main_requires_complete_matching_compiler_measurements(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch, mutation: str,
) -> None:
    fixture = _fake_profile_fixture(tmp_path, monkeypatch)
    _enable_fake_compilation(fixture, mutation)
    code = _run_profile(fixture)
    report = json.loads(fixture["report"].read_text(encoding="utf-8"))
    assert code == (0 if mutation == "none" else MODULE.MEASUREMENT_EXIT_CODE)
    assert report["valid"] is (mutation == "none")
    assert report["result"]["returncode"] == 0
    if mutation == "ignored-wrapper-error":
        assert "instrumentation failed" in report["result"]["compiler_measurement_error"]
    assert report["result"]["cargo_process_peak_rss_bytes"] > 0
    assert "max_rss_raw" not in report["result"]
    assert report["input"]["compiler_measurement"]["method"] == "wait4-per-compiler"
    if mutation == "none":
        evidence = report["result"]["compiler_measurements"]
        assert report["result"]["compiler_measurements_sha256"] == MODULE.sha256_bytes(MODULE.canonical_json_bytes(evidence))
        compiled = evidence["compiled"]
        assert len(compiled) == 1
        assert compiled[0]["unit"] == report["result"]["unit_inventory"][0]
        assert compiled[0]["unit"]["source_path"] == "source.rs"
        assert compiled[0]["peak_rss_bytes"] > 0
        assert report["result"]["compiler_measurement_error"] is None
    else:
        assert report["result"]["compiler_measurement_error"] is not None
    records = report["result"]["compiler_records"]
    if mutation in ("none", "missing", "profile", "artifact", "no-artifacts"):
        assert isinstance(records, list)
        assert report["result"]["compiler_records_sha256"] == MODULE.sha256_bytes(MODULE.canonical_json_bytes(records))
    if mutation in ("profile", "artifact"):
        assert len(records) == 1
        assert records[0]["peak_rss_bytes"] > 0
        assert report["result"]["compiler_measurements"] is None
    assert not MODULE.private_state_path(fixture["report"]).exists()


@pytest.mark.skipif(sys.platform != "darwin", reason="macOS rust-objcopy loader")
def test_isolated_measurement_can_strip_a_real_executable(tmp_path: Path) -> None:
    """The shell clears DYLD paths and rustc can exit zero even if stripping fails."""
    compiler = subprocess.check_output(["rustup", "which", "rustc"], text=True).strip()
    root = tmp_path.resolve()
    (root / "Cargo.toml").write_text('[package]\nname="strip_fixture"\nversion="0.1.0"\n')
    (root / "main.rs").write_text('//! Strip fixture.\nfn main() { println!("ready"); }\n')
    state = MODULE.create_private_state(root / "profile.state")
    try:
        env = {"PATH": os.environ["PATH"], "CARGO_MANIFEST_DIR": str(root)}
        identity = MODULE.prepare_compiler_measurement(state, compiler, env)
        binary = root / "strip_fixture"
        result = subprocess.run(
            [env["RUSTC"], "--crate-name", "strip_fixture", "--error-format=json",
             "main.rs", "-C", "strip=debuginfo", "-o", str(binary)],
            cwd=root, env=env, capture_output=True, text=True, check=True, timeout=120,
        )
        assert "stripping debug info" not in result.stderr, result.stderr
        assert "Library not loaded" not in result.stderr
        record, = MODULE.RUSTC_PROFILE.read_records(state.root / "compiler-records")
        assert not record["probe"] and record["returncode"] == 0 and record["peak_rss_bytes"] > 0
        assert subprocess.check_output([binary], text=True).strip() == "ready"
        assert MODULE.verify_compiler_measurement(state, identity, compiler) == identity
    finally:
        MODULE.remove_private_state(state)


def test_measurement_binds_profiler_outside_frozen_source(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    """Separate instrumentation is identified and must not drift during the run."""
    entrypoint = tmp_path / "profiler.py"
    entrypoint.write_text("# pinned profiler\n", encoding="utf-8")
    monkeypatch.setattr(MODULE, "__file__", str(entrypoint))
    state = MODULE.create_private_state(tmp_path / "profile.state")
    try:
        environment = {"RUSTC_WRAPPER": "/ambient/cache", "RUSTC_WORKSPACE_WRAPPER": "/ambient/workspace-cache"}
        identity = MODULE.prepare_compiler_measurement(state, "/private/rustc", environment)
        assert environment["RUSTC_WRAPPER"] == ""
        assert environment["RUSTC_WORKSPACE_WRAPPER"] == ""
        assert environment["RUSTC"] == str(state.tools / "rustc")
        assert identity["profiler"] == MODULE.RUSTC_PROFILE.stable_file_identity(entrypoint)
        assert MODULE.verify_compiler_measurement(state, identity, "/private/rustc") == identity
        wrapper = state.tools / "rustc"
        original = wrapper.read_bytes()
        wrapper.chmod(0o700)
        wrapper.write_text("# changed launcher\n", encoding="utf-8")
        with pytest.raises(ValueError, match="launcher changed"):
            MODULE.verify_compiler_measurement(state, identity, "/private/rustc")
        wrapper.write_bytes(original)
        wrapper.chmod(0o500)
        entrypoint.write_text("# changed profiler\n", encoding="utf-8")
        with pytest.raises(ValueError, match="profiler entry point changed"):
            MODULE.verify_compiler_measurement(state, identity, "/private/rustc")
    finally:
        MODULE.remove_private_state(state)


@pytest.mark.parametrize("fill_missing", [False, True])
def test_main_seals_dangling_source_links_and_detects_new_target_bytes(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch, fill_missing: bool
) -> None:
    """Optional native links survive capture; build-time source additions invalidate it."""
    fixture = _fake_profile_fixture(tmp_path, monkeypatch)
    (fixture["root"] / "bridge").symlink_to("missing-native")
    git = tmp_path / "fake-bin" / "git"
    git.write_text(
        git.read_text(encoding="utf-8").replace("source.rs\\0", "source.rs\\0bridge\\0"),
        encoding="utf-8",
    )
    if fill_missing:
        cargo = fixture["rustup_home"] / "toolchains" / "test" / "bin" / "cargo"
        cargo.write_text(
            cargo.read_text(encoding="utf-8").replace(
                "root = pathlib.Path.cwd()\n",
                "root = pathlib.Path.cwd()\nroot.chmod(0o700)\n"
                "(root / 'missing-native').write_bytes(b'new native bytes')\n",
            ), encoding="utf-8",
        )
    code = _run_profile(fixture)
    report = json.loads(fixture["report"].read_text(encoding="utf-8"))
    assert code == (MODULE.INPUT_DRIFT_EXIT_CODE if fill_missing else 0)
    assert report["valid"] is (not fill_missing)
    assert report["input"]["source"]["files"] == 4
    assert report["result"]["returncode"] == 0
    assert report["input_validation"]["stable"] is (not fill_missing)
    assert (fixture["root"] / "bridge").is_symlink()
    assert not (fixture["root"] / "missing-native").exists()


@pytest.mark.parametrize("field", ["source", "profile", "manifest", "feature", "kind"])
def test_artifact_unit_rejects_incomplete_identity(field: str) -> None:
    message = {
        "reason": "compiler-artifact", "package_id": "workspace#fixture@1.0.0",
        "manifest_path": "/source/Cargo.toml",
        "target": {"src_path": "/source/lib.rs", "name": "fixture", "kind": ["lib"], "crate_types": ["lib"]},
        "profile": {"opt_level": "0", "debuginfo": 0, "debug_assertions": True, "overflow_checks": True, "test": False},
        "features": [],
    }
    if field == "source":
        del message["target"]["src_path"]
    elif field == "kind":
        message["target"]["kind"] = []
    elif field == "profile":
        del message["profile"]["overflow_checks"]
    elif field == "feature":
        message["features"] = None
    else:
        del message["manifest_path"]
    assert MODULE.artifact_unit(message) is None
