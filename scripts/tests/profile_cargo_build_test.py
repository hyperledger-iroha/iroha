"""Unit tests for the reproducible Cargo build profiler."""

from __future__ import annotations

import copy
import importlib.util
import json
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
    sys.path.insert(0, str(SCRIPT.parent))
    SPEC.loader.exec_module(MODULE)
finally:
    sys.path.pop(0)
    sys.dont_write_bytecode = _PREVIOUS_DONT_WRITE_BYTECODE


class _ChunkedStdout:
    def __init__(self, chunks: list[bytes]) -> None:
        self.chunks = chunks
        self.index = 0
        self.closed = False

    def read(self, _size: int) -> bytes:
        if self.index >= len(self.chunks):
            return b""
        chunk = self.chunks[self.index]
        self.index += 1
        return chunk

    def close(self) -> None:
        self.closed = True


class _FakeGitProcess:
    def __init__(self, chunks: list[bytes], returncode: int = 0) -> None:
        self.stdout = _ChunkedStdout(chunks)
        self.final_returncode = returncode
        self.returncode: int | None = None
        self.killed = False
        self.waits = 0

    def poll(self) -> int | None:
        return self.returncode

    def kill(self) -> None:
        self.killed = True
        self.returncode = -9

    def wait(self) -> int:
        self.waits += 1
        if self.returncode is None:
            self.returncode = self.final_returncode
        return self.returncode


def _fake_profile_fixture(
    tmp_path: Path,
    monkeypatch: pytest.MonkeyPatch,
    *,
    mutate_source_snapshot: bool = False,
    split_control: bool = False,
) -> dict[str, Path]:
    """Create a Git/Cargo/rustc-free profiler fixture using executable fakes."""

    root = tmp_path / "repo"
    root.mkdir()
    (root / "Cargo.toml").write_text("[workspace]\n", encoding="utf-8")
    (root / "source.rs").write_text("fn caller() {}\n", encoding="utf-8")
    control_root = root
    qualification = root / "qualification.json"
    if split_control:
        control_root = tmp_path / "control"
        control_root.mkdir()
        (control_root / "Cargo.toml").write_text(
            "[workspace]\n", encoding="utf-8"
        )
        (control_root / "control.rs").write_text(
            "fn audited_driver() {}\n", encoding="utf-8"
        )
        qualification = control_root / "qualification.json"
    reviewed = tmp_path / "reviewed"
    reviewed.mkdir()
    lock = reviewed / "Cargo.lock"
    lock.write_text(
        'version = 4\n\n[[package]]\nname = "fixture"\nversion = "0.0.0"\n',
        encoding="utf-8",
    )

    cargo_home = tmp_path / "caller-cargo-home"
    (cargo_home / "registry").mkdir(parents=True)
    (cargo_home / "registry" / "seed").write_text("cache seed\n", encoding="utf-8")
    (cargo_home / "git").mkdir()
    (cargo_home / "git" / "seed").write_text("git cache seed\n", encoding="utf-8")
    cargo_home.chmod(0o700)
    rustup_home = tmp_path / "caller-rustup-home"
    toolchain_bin = rustup_home / "toolchains" / "test" / "bin"
    toolchain_bin.mkdir(parents=True)
    rustup_home.chmod(0o700)

    source_action = (
        'chmod u+w "$PWD/source.rs"\nprintf "snapshot changed\\n" > "$PWD/source.rs"\n'
        if mutate_source_snapshot
        else ""
    )
    cargo = toolchain_bin / "cargo"
    cargo.write_text(
        "#!/bin/sh\n"
        'if [ "${1:-}" = "-Vv" ]; then printf "cargo 1.93.1 (fixture)\\n"; exit 0; fi\n'
        + source_action
        + 'printf "private cache write\\n" > "$CARGO_HOME/build-write"\n'
        + 'mkdir -p "$CARGO_TARGET_DIR/cargo-timings"\n'
        + 'printf "timing\\n" > "$CARGO_TARGET_DIR/cargo-timings/cargo-timing.html"\n'
        + "exit 0\n",
        encoding="utf-8",
    )
    rustc = toolchain_bin / "rustc"
    rustc.write_text(
        "#!/bin/sh\nprintf 'rustc 1.93.1 (fixture)\\nrelease: 1.93.1\\n'\n",
        encoding="utf-8",
    )
    cargo.chmod(0o700)
    rustc.chmod(0o700)

    fake_bin = tmp_path / "fake-bin"
    fake_bin.mkdir()
    (fake_bin / "cargo").symlink_to(cargo)
    (fake_bin / "rustc").symlink_to(rustc)
    git = fake_bin / "git"
    git.write_text(
        "#!/bin/sh\n"
        "case \" $* \" in\n"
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
        "    tagged=\n"
        "    for option in \"$@\"; do\n"
        "      if [ \"$option\" = -t ]; then tagged=1; fi\n"
        "    done\n"
        "    if [ -n \"$tagged\" ]; then\n"
        "      printf 'H Cargo.toml\\0H qualification.json\\0H source.rs\\0'\n"
        "    else\n"
        "      printf 'Cargo.toml\\0qualification.json\\0source.rs\\0'\n"
        "    fi\n"
        "    exit 0\n"
        "  fi\n"
        "  if [ \"$argument\" = status ]; then\n"
        "    exit 0\n"
        "  fi\n"
        "  if [ \"$argument\" = rev-parse ]; then\n"
        "    for option in \"$@\"; do\n"
        "      if [ \"$option\" = --show-object-format ]; then\n"
        "        printf 'sha1\\n'; exit 0\n"
        "      fi\n"
        "    done\n"
        "    printf 'aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\\n'\n"
        "    exit 0\n"
        "  fi\n"
        "done\n"
        "exit 2\n",
        encoding="utf-8",
    )
    git.chmod(0o700)
    monkeypatch.setenv("PATH", f"{fake_bin}:/usr/bin:/bin")
    # Functional isolation tests use deterministic fake Git output.  The exact
    # commit/blob verifier itself is covered with a real repository in the Unix
    # corridor tests.
    source_inventory = ["Cargo.toml", "source.rs"] if split_control else [
        "Cargo.toml",
        "qualification.json",
        "source.rs",
    ]
    control_inventory = ["Cargo.toml", "control.rs", "qualification.json"]
    monkeypatch.setattr(
        MODULE,
        "require_clean_source_at_commit",
        lambda selected_root, *_args, **_kwargs: (
            control_inventory
            if split_control and selected_root.resolve() == control_root.resolve()
            else source_inventory
        ),
    )
    monkeypatch.setattr(MODULE, "gitlinks_at_commit", lambda *_args, **_kwargs: {})
    monkeypatch.setattr(
        MODULE, "build_minimal_git_database", lambda *_args, **_kwargs: None
    )
    monkeypatch.setattr(
        MODULE, "assert_snapshot_git_unchanged", lambda *_args, **_kwargs: None
    )
    return {
        "root": root,
        "control_root": control_root,
        "cargo_home": cargo_home,
        "rustup_home": rustup_home,
        "target": tmp_path / "target",
        "report": tmp_path / "reports" / "report.json",
        "lock": lock,
        "qualification": qualification,
    }


def _authenticated_arguments(fixture: dict[str, Path]) -> list[str]:
    lock = fixture["lock"]
    payload = lock.read_bytes()
    manifest = MODULE.cargo_manifest_tree_fingerprint(
        fixture["root"], ["Cargo.toml", "source.rs"]
    )
    qualification = fixture["qualification"]
    cargo_cache = MODULE.cargo_cache_tree_fingerprint(fixture["cargo_home"])
    qualification.write_text(
        json.dumps(
            {
                "cargo_lock": {
                    "bytes": len(payload),
                    "sha256": MODULE.sha256_bytes(payload),
                },
                "cargo_cache": {
                    "bundle": {"bytes": 456, "sha256": "c" * 64},
                    "tree": MODULE.tree_fingerprint_json(cargo_cache),
                },
                "manifest_tree_sha256": manifest.sha256,
                "qualification": "qualified",
                "required_rust_release": "1.93.1",
                "review": {
                    "artifact_id": "123",
                    "reviewed_by": "fixture-reviewer",
                },
                "schema_version": 1,
            },
            sort_keys=True,
        )
        + "\n",
        encoding="utf-8",
    )
    qualification_payload = qualification.read_bytes()
    return [
        "--cargo-lock",
        str(lock),
        "--cargo-lock-sha256",
        MODULE.sha256_bytes(payload),
        "--cargo-lock-bytes",
        str(len(payload)),
        "--qualification",
        str(qualification),
        "--qualification-sha256",
        MODULE.sha256_bytes(qualification_payload),
        "--qualification-bytes",
        str(len(qualification_payload)),
        "--qualification-artifact-id",
        "123",
        "--qualification-reviewed-by",
        "fixture-reviewer",
        "--cargo-cache-bundle-sha256",
        "c" * 64,
        "--cargo-cache-bundle-bytes",
        "456",
        "--cargo-cache-tree-sha256",
        cargo_cache.sha256,
        "--cargo-cache-tree-bytes",
        str(cargo_cache.bytes),
        "--cargo-cache-tree-files",
        str(cargo_cache.files),
        "--cargo-cache-tree-records",
        str(cargo_cache.records),
        "--source-commit",
        "a" * 40,
        "--manifest-tree-sha256",
        manifest.sha256,
    ]


def test_subject_import_does_not_replace_the_canonical_profile_module() -> None:
    assert SPEC.name == "profile_cargo_build_test_subject"
    assert sys.modules.get("profile_cargo_build") is not MODULE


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


def test_source_fingerprint_is_order_independent_and_content_bound(
    tmp_path: Path,
) -> None:
    """The source identity binds path, mode, and content in sorted path order."""
    (tmp_path / "a.rs").write_text("fn a() {}\n", encoding="utf-8")
    (tmp_path / "b.rs").write_text("fn b() {}\n", encoding="utf-8")
    first = MODULE.source_fingerprint(tmp_path, ["a.rs", "b.rs"])
    assert first == MODULE.SourceFingerprint(
        sha256="8efccd1d38469d34e1ba12f310e5ca2d1fa0898201e3f2f7d4dbff1260fb9622",
        files=2,
        bytes=20,
        deleted=0,
    )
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


def test_source_fingerprint_caps_iterable_before_sorting(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    visited: list[str] = []

    def paths():  # noqa: ANN202
        for relative in ("a.rs", "b.rs", "c.rs", "must-not-be-read.rs"):
            visited.append(relative)
            yield relative

    monkeypatch.setattr(MODULE, "_MAX_TREE_RECORDS", 2)
    with pytest.raises(ValueError, match="too many paths"):
        MODULE.source_fingerprint(tmp_path, paths())

    assert visited == ["a.rs", "b.rs", "c.rs"]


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
            if reads == 1:
                (root / "src").rename(moved_source)
                (root / "src").symlink_to(
                    moved_source, target_is_directory=True
                )
        return real_read(parent_fd, name, metadata, display)

    monkeypatch.setattr(MODULE, "_read_regular_stable_at", racing_read)
    with pytest.raises((OSError, ValueError)):
        MODULE.capture_source_snapshot(root, ["src/lib.rs"], snapshot)

    assert reads == 1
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
            if reads == 1:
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


def test_cargo_cache_copy_accepts_internal_hardlinks_but_breaks_them(
    tmp_path: Path,
) -> None:
    source = tmp_path / "cargo-home"
    database = source / "git" / "db" / "dependency"
    checkout = source / "git" / "checkouts" / "dependency" / "revision"
    database.mkdir(parents=True)
    checkout.mkdir(parents=True)
    pack = database / "pack-file"
    pack.write_bytes(b"reviewed cargo cache\n")
    checkout_pack = checkout / "pack-file"
    MODULE.os.link(pack, checkout_pack)
    assert pack.stat().st_nlink == 2

    destination = tmp_path / "private-cargo-home"
    source_fingerprint = MODULE.copy_bounded_tree(
        source,
        destination,
        roots=("git", "registry"),
        reject_source_hardlinks=False,
    )

    copied_pack = destination / "git" / "db" / "dependency" / "pack-file"
    copied_checkout_pack = (
        destination
        / "git"
        / "checkouts"
        / "dependency"
        / "revision"
        / "pack-file"
    )
    assert source_fingerprint == MODULE.bounded_tree_fingerprint(
        source,
        ("git", "registry"),
        reject_hardlinks=False,
    )
    assert copied_pack.read_bytes() == pack.read_bytes()
    assert copied_checkout_pack.read_bytes() == checkout_pack.read_bytes()
    assert copied_pack.stat().st_nlink == 1
    assert copied_checkout_pack.stat().st_nlink == 1
    assert copied_pack.stat().st_ino != copied_checkout_pack.stat().st_ino
    assert MODULE.bounded_tree_fingerprint(
        destination,
        ("git", "registry"),
        reject_hardlinks=True,
    ) == source_fingerprint


def test_portable_authenticated_cargo_cache_fingerprint_and_mutation(
    tmp_path: Path,
) -> None:
    cache = tmp_path / "cargo-home"
    (cache / "git").mkdir(parents=True)
    (cache / "registry").mkdir()
    seed = cache / "registry" / "seed"
    seed.write_bytes(b"reviewed cache\n")
    MODULE.os.link(seed, cache / "git" / "shared")
    opening = MODULE.cargo_cache_tree_fingerprint(
        cache, reject_hardlinks=False
    )
    assert opening.files == 2
    with pytest.raises(ValueError, match="hard-linked"):
        MODULE.cargo_cache_tree_fingerprint(cache, reject_hardlinks=True)

    private = tmp_path / "private"
    MODULE.copy_bounded_tree(
        cache,
        private,
        roots=("git", "registry"),
        reject_source_hardlinks=False,
    )
    assert MODULE.cargo_cache_tree_fingerprint(
        private, reject_hardlinks=True
    ) == opening
    seed.write_bytes(b"mutated cache\n")
    assert MODULE.cargo_cache_tree_fingerprint(cache) != opening


def test_portable_authenticated_cargo_cache_rejects_links_and_missing_roots(
    tmp_path: Path,
) -> None:
    cache = tmp_path / "cargo-home"
    (cache / "registry").mkdir(parents=True)
    (cache / "registry" / "seed").write_bytes(b"seed\n")
    with pytest.raises(ValueError, match="exactly git/ and registry"):
        MODULE.cargo_cache_tree_fingerprint(cache)

    (cache / "git").mkdir()
    (cache / "git" / "link").symlink_to("../registry/seed")
    with pytest.raises(ValueError, match="link or special"):
        MODULE.cargo_cache_tree_fingerprint(cache)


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
    process = _FakeGitProcess([b"Car", b"go.tom", b"l\0", b""])

    def popen(command: list[str], **kwargs: object) -> _FakeGitProcess:
        observed["command"] = command
        observed["cwd"] = kwargs["cwd"]
        observed["stdout"] = kwargs["stdout"]
        return process

    monkeypatch.setattr(MODULE.subprocess, "Popen", popen)
    paths = MODULE.tracked_and_untracked_paths(
        root, {"PATH": "/bin"}, "/fake/git", safe_cwd
    )

    assert paths == ["Cargo.toml"]
    assert observed["cwd"] == safe_cwd
    assert observed["stdout"] == MODULE.subprocess.PIPE
    assert process.stdout.closed is True
    assert process.killed is False
    assert process.waits == 2
    command = observed["command"]
    assert "--no-pager" in command
    assert "--no-optional-locks" in command
    assert "core.fsmonitor=false" in command
    assert "core.hooksPath=/dev/null" in command
    assert "core.untrackedCache=false" in command
    assert f"core.excludesFile={MODULE.os.devnull}" in command
    assert command[command.index("-C") + 1] == str(root)


def test_git_inventory_enforces_record_limit_while_streaming(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    root = tmp_path / "repo"
    root.mkdir()
    safe_cwd = tmp_path / "safe"
    safe_cwd.mkdir()
    process = _FakeGitProcess(
        [b"a\0", b"b\0", b"c\0", b"must-not-be-read\0", b""]
    )
    monkeypatch.setattr(MODULE, "_MAX_TREE_RECORDS", 2)
    monkeypatch.setattr(MODULE.subprocess, "Popen", lambda *args, **kwargs: process)

    with pytest.raises(ValueError, match="inventory exceeds its record limit"):
        MODULE.tracked_and_untracked_paths(
            root, {"PATH": "/bin"}, "/fake/git", safe_cwd
        )

    assert process.stdout.index == 3
    assert process.stdout.closed is True
    assert process.killed is True
    assert process.waits == 1


@pytest.mark.parametrize(
    ("chunks", "message", "reads"),
    (
        ([b"x" * (MODULE._MAX_TREE_PATH_BYTES + 129), b"sentinel\0"], "over-limit", 1),
        ([b"unterminated", b""], "unterminated", 2),
    ),
)
def test_git_inventory_rejects_bounded_malformed_streams(
    tmp_path: Path,
    monkeypatch: pytest.MonkeyPatch,
    chunks: list[bytes],
    message: str,
    reads: int,
) -> None:
    root = tmp_path / "repo"
    root.mkdir()
    safe_cwd = tmp_path / "safe"
    safe_cwd.mkdir()
    process = _FakeGitProcess(chunks)
    monkeypatch.setattr(MODULE.subprocess, "Popen", lambda *args, **kwargs: process)

    with pytest.raises(ValueError, match=message):
        MODULE.tracked_and_untracked_paths(
            root, {"PATH": "/bin"}, "/fake/git", safe_cwd
        )

    assert process.stdout.index == reads
    assert process.stdout.closed is True
    assert process.killed is True
    assert process.waits == 1


def test_git_inventory_preserves_nonzero_child_status(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    root = tmp_path / "repo"
    root.mkdir()
    safe_cwd = tmp_path / "safe"
    safe_cwd.mkdir()
    process = _FakeGitProcess([b""], returncode=7)
    monkeypatch.setattr(MODULE.subprocess, "Popen", lambda *args, **kwargs: process)

    with pytest.raises(MODULE.subprocess.CalledProcessError) as failure:
        MODULE.tracked_and_untracked_paths(
            root, {"PATH": "/bin"}, "/fake/git", safe_cwd
        )

    assert failure.value.returncode == 7
    assert process.stdout.closed is True
    assert process.killed is False


@pytest.mark.parametrize("algorithm", ("sha1", "sha256"))
def test_stable_hash_supports_streamed_git_blob_identity(
    tmp_path: Path, algorithm: str
) -> None:
    payload = b"0123456789abcdef" * (128 * 1024) + b"x"
    path = tmp_path / "large.bin"
    path.write_bytes(payload)
    prefix = f"blob {len(payload)}\0".encode("ascii")
    parent_fd = MODULE._open_directory_anchored(tmp_path)
    try:
        size, observed = MODULE._hash_regular_stable_at(
            parent_fd,
            path.name,
            path.lstat(),
            path,
            algorithm=algorithm,
            prefix=prefix,
        )
    finally:
        MODULE.os.close(parent_fd)

    assert size == len(payload)
    assert observed == MODULE.hashlib.new(algorithm, prefix + payload).hexdigest()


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
        "target": {"name": "a", "kind": ["lib"], "crate_types": ["lib"]},
        "profile": {
            "opt_level": "0",
            "debuginfo": 2,
            "debug_assertions": True,
            "test": False,
        },
        "features": ["z", "a"],
        "filenames": ["/one/target/debug/liba.rlib"],
        "fresh": False,
    }
    artifact_b = {
        **artifact_a,
        "package_id": "registry+https://example.invalid#index#b@1.0.0",
        "target": {"name": "b", "kind": ["proc-macro"], "crate_types": ["proc-macro"]},
        "features": [],
        "filenames": ["/two/target/debug/libb.so"],
        "fresh": True,
    }
    lines = [
        "not json\n",
        MODULE.canonical_json_bytes(artifact_b).decode() + "\n",
        MODULE.canonical_json_bytes(artifact_a).decode() + "\n",
    ]
    units, fresh, compiled = MODULE.parse_cargo_messages(lines)
    assert [unit["name"] for unit in units] == ["a", "b"]
    assert units[0]["package_id"] == "path+file:///repo/crates/a#a@0.1.0"
    assert units[0]["features"] == ["a", "z"]
    assert fresh == 1
    assert compiled == 1
    assert all("filenames" not in unit for unit in units)


def test_parse_cargo_messages_deduplicates_units_and_compiled_wins() -> None:
    """Repeated Cargo artifacts remain one unit and a rebuild beats freshness."""

    artifact = {
        "reason": "compiler-artifact",
        "package_id": "path+file:///repo/crates/a#a@0.1.0",
        "target": {"name": "a", "kind": ["lib"], "crate_types": ["lib"]},
        "profile": {
            "opt_level": "0",
            "debuginfo": 2,
            "debug_assertions": True,
            "overflow_checks": True,
            "test": False,
        },
        "features": [],
        "fresh": True,
    }
    compiled = {**artifact, "fresh": False}
    lines = [
        MODULE.canonical_json_bytes(artifact).decode() + "\n",
        MODULE.canonical_json_bytes(compiled).decode() + "\n",
    ]
    units, fresh, compiled_count = MODULE.parse_cargo_messages(lines)
    assert len(units) == 1
    assert fresh == 0
    assert compiled_count == 1
    assert units[0]["profile"]["overflow_checks"] is True


def test_parse_cargo_messages_keeps_distinct_same_version_path_packages() -> None:
    artifact = {
        "reason": "compiler-artifact",
        "package_id": "path+file:///sealed/source/crates/first#same@1.0.0",
        "target": {"name": "same", "kind": ["lib"], "crate_types": ["lib"]},
        "profile": {"opt_level": "0", "test": False},
        "features": [],
        "fresh": False,
    }
    other = {
        **artifact,
        "package_id": "path+file:///sealed/source/crates/second#same@1.0.0",
    }
    units, fresh, compiled = MODULE.parse_cargo_messages(
        [
            MODULE.canonical_json_bytes(artifact).decode() + "\n",
            MODULE.canonical_json_bytes(other).decode() + "\n",
        ]
    )
    assert len(units) == 2
    assert fresh == 0
    assert compiled == 2


def test_artifact_unit_schema_v4_source_normalization_keeps_relative_paths(
    tmp_path: Path,
) -> None:
    source = tmp_path / "private source"
    source.mkdir()
    encoded = MODULE.urllib.parse.quote(source.as_posix(), safe="/:-._~")
    artifact = {
        "reason": "compiler-artifact",
        "package_id": f"path+file://{encoded}/crates/one#same@1.0.0",
        "target": {"name": "same", "kind": ["lib"], "crate_types": ["lib"]},
        "profile": {"opt_level": "0", "test": False},
        "features": [],
        "fresh": False,
    }
    other = {
        **artifact,
        "package_id": f"path+file://{encoded}/crates/two#same@1.0.0",
    }
    assert MODULE.artifact_unit(artifact, source)["package_id"] == (
        "path+file:///workspace/crates/one#same@1.0.0"
    )
    assert MODULE.artifact_unit(other, source)["package_id"] == (
        "path+file:///workspace/crates/two#same@1.0.0"
    )
    assert MODULE.artifact_unit(artifact)["package_id"] == artifact["package_id"]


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

    returncode = MODULE.main(
        [
            "--root",
            str(fixture["root"]),
            "--target-dir",
            str(fixture["target"]),
            "--out",
            str(fixture["report"]),
            "--cargo-home",
            str(fixture["cargo_home"]),
            "--rustup-home",
            str(fixture["rustup_home"]),
            *_authenticated_arguments(fixture),
            "--",
            "build",
        ]
    )

    report = json.loads(fixture["report"].read_text(encoding="utf-8"))
    assert returncode == MODULE.INPUT_DRIFT_EXIT_CODE
    assert report["schema_version"] == 3
    assert report["valid"] is False
    assert report["result"]["returncode"] == 0
    assert report["input_validation"]["stable"] is False
    assert report["input_validation"]["changed_fields"] == ["execution_source"]
    assert report["input_sha256"] != report["input_validation"]["post_input_sha256"]
    assert source.read_bytes() == caller_source
    assert MODULE.bounded_tree_fingerprint(fixture["cargo_home"]) == caller_cache
    assert MODULE.bounded_tree_fingerprint(fixture["rustup_home"]) == caller_rustup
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

    returncode = MODULE.main(
        [
            "--root",
            str(fixture["root"]),
            "--target-dir",
            str(fixture["target"]),
            "--reuse-target",
            "--out",
            str(fixture["report"]),
            "--cargo-home",
            str(fixture["cargo_home"]),
            "--rustup-home",
            str(fixture["rustup_home"]),
            *_authenticated_arguments(fixture),
            "--",
            "build",
        ]
    )

    report = json.loads(fixture["report"].read_text(encoding="utf-8"))
    assert returncode == 0
    assert report["valid"] is True
    assert report["input"]["profile_mode"] == "warm"
    qualification_payload = fixture["qualification"].read_bytes()
    cargo_cache = MODULE.cargo_cache_tree_fingerprint(fixture["cargo_home"])
    assert report["input"]["qualification"] == {
        "artifact_id": "123",
        "bytes": len(qualification_payload),
        "cargo_cache_bundle_bytes": 456,
        "cargo_cache_bundle_sha256": "c" * 64,
        "cargo_cache_tree": MODULE.tree_fingerprint_json(cargo_cache),
        "reviewed_by": "fixture-reviewer",
        "sha256": MODULE.sha256_bytes(qualification_payload),
    }
    assert report["result"]["unit_identity"] == MODULE.COMPILE_UNIT_IDENTITY
    assert report["result"]["message_log_bytes"] == 0
    assert report["result"]["message_log_sha256"] == MODULE.sha256_bytes(b"")
    assert report["input"]["target_initial"] == MODULE.tree_fingerprint_json(warm)
    assert MODULE.bounded_tree_fingerprint(fixture["cargo_home"]) == caller_cache
    assert MODULE.bounded_tree_fingerprint(fixture["rustup_home"]) == caller_rustup
    assert not MODULE.private_state_path(fixture["report"]).exists()


def test_main_authenticates_separate_control_and_historical_source(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    fixture = _fake_profile_fixture(tmp_path, monkeypatch, split_control=True)
    control_paths = ["Cargo.toml", "control.rs", "qualification.json"]
    authenticated = _authenticated_arguments(fixture)
    expected_control = MODULE.source_fingerprint(
        fixture["control_root"], control_paths
    )

    returncode = MODULE.main(
        [
            "--root",
            str(fixture["root"]),
            "--control-root",
            str(fixture["control_root"]),
            "--control-commit",
            "b" * 40,
            "--target-dir",
            str(fixture["target"]),
            "--out",
            str(fixture["report"]),
            "--cargo-home",
            str(fixture["cargo_home"]),
            "--rustup-home",
            str(fixture["rustup_home"]),
            *authenticated,
            "--",
            "build",
        ]
    )

    assert returncode == 0
    report = json.loads(fixture["report"].read_text(encoding="utf-8"))
    assert report["valid"] is True
    assert report["input"]["git_revision"] == "a" * 40
    assert report["input"]["control"] == {
        "git_revision": "b" * 40,
        "qualification_path": "qualification.json",
        "source": {
            "bytes": expected_control.bytes,
            "deleted": expected_control.deleted,
            "files": expected_control.files,
            "sha256": expected_control.sha256,
        },
    }
    assert report["input_validation"]["post_input"]["control"] == report[
        "input"
    ]["control"]


def test_main_requires_qualification_tracked_by_control_commit(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    fixture = _fake_profile_fixture(tmp_path, monkeypatch, split_control=True)
    monkeypatch.setattr(
        MODULE,
        "require_clean_source_at_commit",
        lambda selected_root, *_args, **_kwargs: (
            ["Cargo.toml", "control.rs"]
            if selected_root.resolve() == fixture["control_root"].resolve()
            else ["Cargo.toml", "source.rs"]
        ),
    )

    returncode = MODULE.main(
        [
            "--root",
            str(fixture["root"]),
            "--control-root",
            str(fixture["control_root"]),
            "--control-commit",
            "b" * 40,
            "--target-dir",
            str(fixture["target"]),
            "--out",
            str(fixture["report"]),
            "--cargo-home",
            str(fixture["cargo_home"]),
            "--rustup-home",
            str(fixture["rustup_home"]),
            *_authenticated_arguments(fixture),
            "--",
            "build",
        ]
    )

    assert returncode == 2
    assert not fixture["report"].exists()


def test_main_rejects_oversized_cargo_message_line_without_unbounded_read(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    fixture = _fake_profile_fixture(tmp_path, monkeypatch)
    cargo = fixture["rustup_home"] / "toolchains" / "test" / "bin" / "cargo"
    cargo.write_text(
        "#!/bin/sh\n"
        'if [ "${1:-}" = "-Vv" ]; then printf "cargo 1.93.1 (fixture)\\n"; exit 0; fi\n'
        "printf 'abcdefghijklmnopqrstuvwxyz0123456789'\n"
        "exit 0\n",
        encoding="utf-8",
    )
    cargo.chmod(0o700)
    monkeypatch.setattr(MODULE, "_MAX_CARGO_MESSAGE_LINE_BYTES", 16)

    returncode = MODULE.main(
        [
            "--root",
            str(fixture["root"]),
            "--target-dir",
            str(fixture["target"]),
            "--out",
            str(fixture["report"]),
            "--cargo-home",
            str(fixture["cargo_home"]),
            "--rustup-home",
            str(fixture["rustup_home"]),
            *_authenticated_arguments(fixture),
            "--",
            "build",
        ]
    )

    assert returncode == 2
    assert not fixture["report"].exists()
    assert not MODULE.private_state_path(fixture["report"]).exists()


def test_main_rejects_ancestor_cargo_config_before_tool_or_cargo_child(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    fixture = _fake_profile_fixture(tmp_path, monkeypatch)
    ambient = tmp_path / ".cargo"
    ambient.mkdir()
    (ambient / "config.toml").write_text(
        '[build]\nrustc-wrapper = "/tmp/unreviewed-wrapper"\n',
        encoding="utf-8",
    )
    monkeypatch.setattr(
        MODULE,
        "resolve_isolated_tool",
        lambda *_args, **_kwargs: (_ for _ in ()).throw(
            AssertionError("ancestor Cargo config reached tool discovery")
        ),
    )
    returncode = MODULE.main(
        [
            "--root",
            str(fixture["root"]),
            "--target-dir",
            str(fixture["target"]),
            "--out",
            str(fixture["report"]),
            "--cargo-home",
            str(fixture["cargo_home"]),
            "--rustup-home",
            str(fixture["rustup_home"]),
            *_authenticated_arguments(fixture),
            "--",
            "build",
        ]
    )
    assert returncode == 2
    assert not fixture["report"].exists()
    assert not MODULE.private_state_path(fixture["report"]).exists()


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
    returncode = MODULE.main(
        [
            "--root",
            str(fixture["root"]),
            "--target-dir",
            str(fixture["target"]),
            "--out",
            str(fixture["report"]),
            "--cargo-home",
            str(fixture["cargo_home"]),
            "--rustup-home",
            str(fixture["rustup_home"]),
            *_authenticated_arguments(fixture),
            "--",
            "build",
            "--manifest-path",
            str(manifest),
        ]
    )

    assert returncode == 2
    assert not MODULE.private_state_path(fixture["report"]).exists()
    assert all(not path.exists() for path in MODULE.report_paths(fixture["report"]))


@pytest.mark.parametrize(
    "name", ("cargo-fmt", "rustfmt", "cargo-clippy", "clippy-driver")
)
def test_resolve_tool_authenticates_selected_rustup_component(
    tmp_path: Path, name: str
) -> None:
    """A rustup proxy digest cannot stand in for the component it launches."""

    root = tmp_path / "repo"
    root.mkdir()
    home = tmp_path / "home"
    home.mkdir()
    tool_bin = tmp_path / "toolchain" / "bin"
    tool_bin.mkdir(parents=True)
    selected = tool_bin / name
    selected.write_text("#!/bin/sh\nexit 0\n", encoding="utf-8")
    selected.chmod(0o700)
    launcher_bin = tmp_path / "launcher-bin"
    launcher_bin.mkdir()
    rustup = launcher_bin / "rustup"
    rustup.write_text(
        "#!/bin/sh\n"
        'test "$1" = which\n'
        'test "$2" = --toolchain\n'
        'test "$3" = 1.93.1\n'
        'printf "%s/%s\\n" "$FIXTURE_TOOL_BIN" "$4"\n',
        encoding="utf-8",
    )
    rustup.chmod(0o700)
    (launcher_bin / name).symlink_to(rustup)
    environment = {
        "FIXTURE_TOOL_BIN": str(tool_bin),
        "HOME": str(home),
        "PATH": str(launcher_bin),
        "RUSTUP_TOOLCHAIN": "1.93.1",
    }

    identity = MODULE.resolve_tool(
        name, root, str(launcher_bin), environment
    )

    assert identity["launcher_path"] == str(rustup)
    assert identity["resolved_path"] == str(selected)
    assert identity["launcher_sha256"] == MODULE.sha256_bytes(rustup.read_bytes())
    assert identity["sha256"] == MODULE.sha256_bytes(selected.read_bytes())
