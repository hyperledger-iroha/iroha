"""Portable contract tests for the Windows authenticated Cargo corridor."""

from __future__ import annotations

import importlib.util
import json
import os
import stat
import subprocess
import sys
from pathlib import Path
from typing import Any

import pytest


ROOT = Path(__file__).resolve().parents[2]
SCRIPT = ROOT / "scripts" / "run_authenticated_cargo_windows.py"
ADAPTER = ROOT / "scripts" / "run_ci_cargo.sh"
TARGET_SESSION = "e" * 64
sys.path.insert(0, str(SCRIPT.parent))
SPEC = importlib.util.spec_from_file_location("run_authenticated_cargo_windows", SCRIPT)
assert SPEC is not None and SPEC.loader is not None
WINDOWS = importlib.util.module_from_spec(SPEC)
sys.modules[SPEC.name] = WINDOWS
SPEC.loader.exec_module(WINDOWS)


def _pending() -> dict[str, Any]:
    return {
        "cargo_cache": {
            "bundle": {"bytes": None, "sha256": None},
            "tree": {
                "bytes": None,
                "files": None,
                "records": None,
                "sha256": None,
            },
        },
        "cargo_lock": {"bytes": None, "sha256": None},
        "manifest_tree_sha256": None,
        "qualification": "pending",
        "required_rust_release": "1.93.1",
        "review": {"artifact_id": None, "reviewed_by": None},
        "schema_version": 1,
    }


def _qualified() -> dict[str, Any]:
    return {
        "cargo_cache": {
            "bundle": {"bytes": 456, "sha256": "c" * 64},
            "tree": {
                "bytes": 345,
                "files": 3,
                "records": 5,
                "sha256": "d" * 64,
            },
        },
        "cargo_lock": {"bytes": 123, "sha256": "a" * 64},
        "manifest_tree_sha256": "b" * 64,
        "qualification": "qualified",
        "required_rust_release": "1.93.1",
        "review": {
            "artifact_id": "123456789",
            "reviewed_by": "independent-reviewer",
        },
        "schema_version": 1,
    }


def _write_json(path: Path, payload: dict[str, Any]) -> Path:
    path.write_text(json.dumps(payload) + "\n", encoding="utf-8")
    return path


def _git(
    root: Path,
    *arguments: str,
    input_bytes: bytes | None = None,
) -> bytes:
    return subprocess.check_output(
        ["git", "-C", str(root), *arguments], input=input_bytes
    )


def _git_fixture(tmp_path: Path) -> tuple[Path, str, str]:
    root = tmp_path / "source"
    subprocess.run(["git", "init", "--quiet", str(root)], check=True)
    subprocess.run(
        ["git", "-C", str(root), "config", "user.name", "Corridor Fixture"],
        check=True,
    )
    subprocess.run(
        ["git", "-C", str(root), "config", "user.email", "fixture@example.invalid"],
        check=True,
    )
    (root / "src").mkdir()
    (root / "Cargo.toml").write_text(
        '[package]\nname = "fixture"\nversion = "0.1.0"\n', encoding="utf-8"
    )
    (root / "src" / "lib.rs").write_text("pub fn fixture() {}\n", encoding="utf-8")
    (root / "empty").write_bytes(b"")
    subprocess.run(["git", "-C", str(root), "add", "."], check=True)
    subprocess.run(
        ["git", "-C", str(root), "commit", "--quiet", "-m", "fixture"],
        check=True,
    )
    commit = _git(root, "rev-parse", "HEAD").decode().strip()
    tree = _git(root, "rev-parse", "HEAD^{tree}").decode().strip()
    return root, commit, tree


def _qualification_git_fixture(
    tmp_path: Path,
) -> tuple[Path, Path, str, WINDOWS.QualificationRecord, WINDOWS.ToolIdentity, dict[str, str]]:
    root, _, _ = _git_fixture(tmp_path)
    (root / "ci").mkdir()
    qualification = _write_json(
        root / "ci" / "authenticated_cargo_lock.json", _qualified()
    )
    subprocess.run(
        ["git", "-C", str(root), "add", "ci/authenticated_cargo_lock.json"],
        check=True,
    )
    subprocess.run(
        ["git", "-C", str(root), "commit", "--quiet", "-m", "qualification"],
        check=True,
    )
    commit = _git(root, "rev-parse", "HEAD").decode().strip()
    environment = os.environ.copy()
    git = WINDOWS.resolve_tool("git", search_path=environment["PATH"], root=root)
    return (
        root,
        qualification,
        commit,
        WINDOWS.load_qualification(qualification),
        git,
        environment,
    )


def test_module_imports_without_unix_profiler_or_resource_dependency() -> None:
    source = SCRIPT.read_text(encoding="utf-8")
    assert "profile_cargo_build" not in source
    assert "import resource" not in source
    assert "dir_fd=" not in source
    assert WINDOWS.REQUIRED_RUST_RELEASE == "1.93.1"


def test_pending_qualification_precedes_every_child_and_side_effect(
    monkeypatch: pytest.MonkeyPatch, tmp_path: Path
) -> None:
    qualification = _write_json(tmp_path / "qualification.json", _pending())
    calls: list[tuple[Any, ...]] = []

    def forbidden(*args: Any, **kwargs: Any) -> Any:
        calls.append(args)
        raise AssertionError("pending qualification reached a child")

    monkeypatch.setattr(subprocess, "run", forbidden)
    monkeypatch.setattr(subprocess, "check_output", forbidden)
    monkeypatch.setattr(subprocess, "Popen", forbidden)
    status = WINDOWS.main(
        [
            "--qualification",
            str(qualification),
            "--cargo-lock",
            str(tmp_path / "Cargo.lock"),
            "--source-commit",
            "1" * 40,
            "--target-dir",
            str(tmp_path / "target"),
            "--target-session",
            TARGET_SESSION,
            "--evidence",
            str(tmp_path / "evidence.json"),
            "--",
            "cargo",
            "build",
            "--locked",
            "--workspace",
        ]
    )

    assert status == 2
    assert calls == []
    assert not (tmp_path / "target").exists()
    assert not (tmp_path / "evidence.json").exists()


def test_qualification_is_stably_bound_and_rechecked(tmp_path: Path) -> None:
    path = _write_json(tmp_path / "qualification.json", _qualified())
    opening = WINDOWS.load_qualification(path)
    assert opening.source.sha256 == WINDOWS.sha256_bytes(path.read_bytes())
    WINDOWS.assert_qualification_unchanged(opening)

    payload = _qualified()
    payload["review"]["reviewed_by"] = "different-reviewer"
    _write_json(path, payload)
    with pytest.raises(ValueError, match="qualification changed"):
        WINDOWS.assert_qualification_unchanged(opening)


@pytest.mark.parametrize(
    "reviewed_by",
    (" leading", "trailing ", "embedded space", "snowman-☃", "x" * 257),
)
def test_qualification_reviewer_matches_unix_printable_ascii_contract(
    tmp_path: Path, reviewed_by: str
) -> None:
    payload = _qualified()
    payload["review"]["reviewed_by"] = reviewed_by
    qualification = _write_json(tmp_path / "qualification.json", payload)
    with pytest.raises(ValueError, match="reviewed_by must be printable ASCII"):
        WINDOWS.load_qualification(qualification)


def test_qualification_uses_the_unix_64_kib_bound(tmp_path: Path) -> None:
    qualification = tmp_path / "qualification.json"
    qualification.write_bytes(b"{" + b" " * WINDOWS.MAX_QUALIFICATION_BYTES + b"}")
    with pytest.raises(ValueError, match="invalid byte length|byte limit"):
        WINDOWS.load_qualification(qualification)


def _commit_qualification_entries(
    *,
    root: Path,
    commit: str,
    git: WINDOWS.ToolIdentity,
    environment: dict[str, str],
    safe_cwd: Path,
) -> tuple[str, list[WINDOWS.GitEntry]]:
    object_format, _, entries = WINDOWS.git_entries_for_commit(
        root=root,
        git=git,
        environment=environment,
        safe_cwd=safe_cwd,
        commit=commit,
    )
    return object_format, entries


def test_qualification_must_be_inside_source_root(tmp_path: Path) -> None:
    root, _, _ = _git_fixture(tmp_path)
    qualification = WINDOWS.load_qualification(
        _write_json(tmp_path / "external-qualification.json", _qualified())
    )
    with pytest.raises(ValueError, match="must be inside --root"):
        WINDOWS.qualification_path_in_root(qualification, root)


def test_qualification_is_bound_to_exact_commit_blob(tmp_path: Path) -> None:
    root, qualification_path, commit, record, git, environment = (
        _qualification_git_fixture(tmp_path)
    )
    relative = WINDOWS.qualification_path_in_root(record, root)
    object_format, entries = _commit_qualification_entries(
        root=root,
        commit=commit,
        git=git,
        environment=environment,
        safe_cwd=tmp_path,
    )
    WINDOWS.assert_qualification_bound_to_commit(
        record,
        relative_path=relative,
        entries=entries,
        object_format=object_format,
        root=root,
        git=git,
        environment=environment,
        safe_cwd=tmp_path,
    )
    assert qualification_path.is_file()


@pytest.mark.parametrize("index_flag", ("--assume-unchanged", "--skip-worktree"))
def test_hidden_qualification_worktree_drift_differs_from_commit(
    tmp_path: Path, index_flag: str
) -> None:
    root, qualification_path, commit, _, git, environment = (
        _qualification_git_fixture(tmp_path)
    )
    relative = "ci/authenticated_cargo_lock.json"
    subprocess.run(
        ["git", "-C", str(root), "update-index", index_flag, relative], check=True
    )
    payload = _qualified()
    payload["review"]["reviewed_by"] = "replacement-reviewer"
    _write_json(qualification_path, payload)
    assert _git(root, "status", "--porcelain=v1") == b""
    WINDOWS.source_checkpoint(
        root=root,
        git=git,
        environment=environment,
        safe_cwd=tmp_path,
        expected_commit=commit,
    )
    record = WINDOWS.load_qualification(qualification_path)
    object_format, entries = _commit_qualification_entries(
        root=root,
        commit=commit,
        git=git,
        environment=environment,
        safe_cwd=tmp_path,
    )
    with pytest.raises(ValueError, match="committed blob OID"):
        WINDOWS.assert_qualification_bound_to_commit(
            record,
            relative_path=relative,
            entries=entries,
            object_format=object_format,
            root=root,
            git=git,
            environment=environment,
            safe_cwd=tmp_path,
        )


def test_clean_filter_cannot_conceal_qualification_commit_blob_mismatch(
    tmp_path: Path,
) -> None:
    root, qualification_path, _, _, git, environment = _qualification_git_fixture(
        tmp_path
    )
    (root / ".gitattributes").write_text(
        "ci/authenticated_cargo_lock.json filter=conceal\n", encoding="utf-8"
    )
    subprocess.run(
        [
            "git",
            "-C",
            str(root),
            "config",
            "filter.conceal.clean",
            "sed 's/replacement-reviewer/independent-reviewer/'",
        ],
        check=True,
    )
    subprocess.run(
        ["git", "-C", str(root), "config", "filter.conceal.smudge", "cat"],
        check=True,
    )
    subprocess.run(["git", "-C", str(root), "add", ".gitattributes"], check=True)
    subprocess.run(
        ["git", "-C", str(root), "commit", "--quiet", "-m", "conceal filter"],
        check=True,
    )
    commit = _git(root, "rev-parse", "HEAD").decode().strip()
    payload = _qualified()
    payload["review"]["reviewed_by"] = "replacement-reviewer"
    _write_json(qualification_path, payload)
    assert _git(root, "status", "--porcelain=v1") == b""
    WINDOWS.source_checkpoint(
        root=root,
        git=git,
        environment=environment,
        safe_cwd=tmp_path,
        expected_commit=commit,
    )
    record = WINDOWS.load_qualification(qualification_path)
    relative = WINDOWS.qualification_path_in_root(record, root)
    object_format, entries = _commit_qualification_entries(
        root=root,
        commit=commit,
        git=git,
        environment=environment,
        safe_cwd=tmp_path,
    )
    with pytest.raises(ValueError, match="committed blob OID"):
        WINDOWS.assert_qualification_bound_to_commit(
            record,
            relative_path=relative,
            entries=entries,
            object_format=object_format,
            root=root,
            git=git,
            environment=environment,
            safe_cwd=tmp_path,
        )


@pytest.mark.parametrize(
    "path",
    (
        "../escape",
        "/absolute",
        "CON/file",
        "trailing./file",
        "case/file",
        ".git/config",
        "Cargo.lock",
    ),
)
def test_windows_unsafe_or_reserved_tree_paths_fail_closed(path: str) -> None:
    oid = "a" * 40
    raw = f"100644 blob {oid}       1\t{path}\0".encode()
    with pytest.raises(ValueError):
        WINDOWS.parse_git_tree(raw, object_format="sha1")


def test_case_colliding_git_paths_fail_closed() -> None:
    raw = (
        f"100644 blob {'a' * 40}       1\tCargo.toml\0"
        f"100644 blob {'b' * 40}       1\tSource.rs\0"
        f"100644 blob {'c' * 40}       1\tsource.rs\0"
    ).encode()
    with pytest.raises(ValueError, match="Windows path collision"):
        WINDOWS.parse_git_tree(raw, object_format="sha1")


def test_git_object_snapshot_is_exact_clean_and_inode_independent(tmp_path: Path) -> None:
    root, commit, tree = _git_fixture(tmp_path)
    snapshot = tmp_path / "snapshot"
    environment = os.environ.copy()
    git = WINDOWS.resolve_tool("git", search_path=environment["PATH"], root=root)
    prefix = WINDOWS._closed_git_prefix(git.path, root)
    object_format, observed_tree, entries = WINDOWS.git_entries_for_commit(
        root=root,
        git=git,
        environment=environment,
        safe_cwd=tmp_path,
        commit=commit,
    )
    assert observed_tree == tree
    materialized = WINDOWS.materialize_git_blobs(
        git_prefix=prefix,
        entries=entries,
        snapshot=snapshot,
        cwd=tmp_path,
        environment=environment,
    )
    source = WINDOWS.source_fingerprint(materialized)
    WINDOWS.build_minimal_git_database(
        source_prefix=prefix,
        snapshot=snapshot,
        entries=materialized,
        object_format=object_format,
        expected_tree=tree,
        expected_commit=commit,
        cwd=tmp_path,
        environment=environment,
    )

    assert _git(snapshot, "rev-parse", "HEAD").decode().strip() == commit
    assert _git(snapshot, "rev-parse", "HEAD^{tree}").decode().strip() == tree
    assert _git(snapshot, "status", "--porcelain=v1") == b""
    assert _git(snapshot, "ls-files", "-z") == _git(root, "ls-files", "-z")
    WINDOWS.assert_materialized_source(snapshot, materialized, source)
    original = (root / "src" / "lib.rs").stat()
    copied = (snapshot / "src" / "lib.rs").stat()
    assert (original.st_dev, original.st_ino) != (copied.st_dev, copied.st_ino)


def test_symlink_blob_is_materialized_inert_but_index_keeps_git_mode(
    tmp_path: Path,
) -> None:
    root, commit, _ = _git_fixture(tmp_path)
    link_payload = b"../outside"
    oid = _git(root, "hash-object", "-w", "--stdin", input_bytes=link_payload).decode().strip()
    index_input = f"120000 {oid}\tfixture-link\0".encode()
    subprocess.run(
        ["git", "-C", str(root), "update-index", "--add", "-z", "--index-info"],
        input=index_input,
        check=True,
    )
    subprocess.run(
        ["git", "-C", str(root), "commit", "--quiet", "-m", "add link blob"],
        check=True,
    )
    commit = _git(root, "rev-parse", "HEAD").decode().strip()
    tree = _git(root, "rev-parse", "HEAD^{tree}").decode().strip()
    environment = os.environ.copy()
    git = WINDOWS.resolve_tool("git", search_path=environment["PATH"], root=root)
    prefix = WINDOWS._closed_git_prefix(git.path, root)
    object_format, _, entries = WINDOWS.git_entries_for_commit(
        root=root,
        git=git,
        environment=environment,
        safe_cwd=tmp_path,
        commit=commit,
    )
    snapshot = tmp_path / "snapshot"
    materialized = WINDOWS.materialize_git_blobs(
        git_prefix=prefix,
        entries=entries,
        snapshot=snapshot,
        cwd=tmp_path,
        environment=environment,
    )
    WINDOWS.build_minimal_git_database(
        source_prefix=prefix,
        snapshot=snapshot,
        entries=materialized,
        object_format=object_format,
        expected_tree=tree,
        expected_commit=commit,
        cwd=tmp_path,
        environment=environment,
    )

    link = snapshot / "fixture-link"
    assert link.is_file()
    assert not link.is_symlink()
    assert link.read_bytes() == link_payload
    assert _git(snapshot, "ls-files", "-s", "fixture-link").startswith(b"120000 ")
    assert _git(snapshot, "status", "--porcelain=v1") == b""


def test_gitlink_is_exact_index_metadata_without_submodule_checkout(
    tmp_path: Path,
) -> None:
    root, _, _ = _git_fixture(tmp_path)
    gitlink_oid = "3f379811fcc86cca2345ec59c56686501b710afe"
    subprocess.run(
        [
            "git",
            "-C",
            str(root),
            "update-index",
            "--add",
            "--cacheinfo",
            f"160000,{gitlink_oid},optional-docs",
        ],
        check=True,
    )
    subprocess.run(
        ["git", "-C", str(root), "commit", "--quiet", "-m", "add gitlink"],
        check=True,
    )
    commit = _git(root, "rev-parse", "HEAD").decode().strip()
    tree = _git(root, "rev-parse", "HEAD^{tree}").decode().strip()
    environment = os.environ.copy()
    git = WINDOWS.resolve_tool("git", search_path=environment["PATH"], root=root)
    prefix = WINDOWS._closed_git_prefix(git.path, root)
    object_format, _, entries = WINDOWS.git_entries_for_commit(
        root=root,
        git=git,
        environment=environment,
        safe_cwd=tmp_path,
        commit=commit,
    )
    snapshot = tmp_path / "snapshot"
    materialized = WINDOWS.materialize_git_blobs(
        git_prefix=prefix,
        entries=entries,
        snapshot=snapshot,
        cwd=tmp_path,
        environment=environment,
    )
    WINDOWS.build_minimal_git_database(
        source_prefix=prefix,
        snapshot=snapshot,
        entries=materialized,
        object_format=object_format,
        expected_tree=tree,
        expected_commit=commit,
        cwd=tmp_path,
        environment=environment,
    )

    gitlink = snapshot / "optional-docs"
    assert gitlink.is_dir()
    assert list(gitlink.iterdir()) == []
    assert _git(snapshot, "ls-files", "-s", "optional-docs").startswith(b"160000 ")
    assert _git(snapshot, "status", "--porcelain=v1") == b""


def test_snapshot_mutation_is_detected(tmp_path: Path) -> None:
    root, commit, _ = _git_fixture(tmp_path)
    environment = os.environ.copy()
    git = WINDOWS.resolve_tool("git", search_path=environment["PATH"], root=root)
    prefix = WINDOWS._closed_git_prefix(git.path, root)
    _, _, entries = WINDOWS.git_entries_for_commit(
        root=root,
        git=git,
        environment=environment,
        safe_cwd=tmp_path,
        commit=commit,
    )
    snapshot = tmp_path / "snapshot"
    materialized = WINDOWS.materialize_git_blobs(
        git_prefix=prefix,
        entries=entries,
        snapshot=snapshot,
        cwd=tmp_path,
        environment=environment,
    )
    opening = WINDOWS.source_fingerprint(materialized)
    (snapshot / "src" / "lib.rs").write_text("mutated\n", encoding="utf-8")
    with pytest.raises(ValueError, match="length changed|content changed"):
        WINDOWS.assert_materialized_source(snapshot, materialized, opening)


def test_owned_cleanup_refuses_replaced_directory(tmp_path: Path) -> None:
    state = WINDOWS.create_owned_state(tmp_path)
    original = state.path.with_name(state.path.name + "-original")
    state.path.rename(original)
    state.path.mkdir()
    (state.path / "foreign.txt").write_text("keep\n", encoding="utf-8")

    WINDOWS.remove_owned_state(state)

    assert (state.path / "foreign.txt").is_file()
    assert original.is_dir()


def test_child_environment_seals_commit_markers_and_offline_mode(tmp_path: Path) -> None:
    state = WINDOWS.OwnedState(tmp_path, WINDOWS._directory_identity(tmp_path), "fixture")
    cargo = WINDOWS.ToolIdentity("cargo", tmp_path / "cargo.exe", "a" * 64)
    rustc = WINDOWS.ToolIdentity("rustc", tmp_path / "rustc.exe", "b" * 64)
    environment = WINDOWS._private_child_environment(
        snapshot=tmp_path / "snapshot",
        target=tmp_path / "target",
        state=state,
        cargo=cargo,
        cargo_home=tmp_path / "cargo-home",
        rustup_home=tmp_path / "rustup-home",
        rustc=rustc,
        source_commit="1" * 40,
        pass_env=(),
    )

    assert environment["CARGO_NET_OFFLINE"] == "true"
    assert environment["CARGO_HOME"] == str(tmp_path / "cargo-home")
    assert environment["RUSTUP_HOME"] == str(tmp_path / "rustup-home")
    assert environment["IROHA_GIT_COMMIT_HASH"] == "1" * 40
    assert environment["VERGEN_GIT_SHA"] == "1" * 40
    assert environment["RUSTUP_AUTO_INSTALL"] == "0"
    assert environment["RUSTUP_TOOLCHAIN"] == "1.93.1"


def test_reviewed_cargo_cache_is_copied_into_private_state(tmp_path: Path) -> None:
    source = (tmp_path / "prepared-cargo-home").resolve()
    (source / "git" / "db" / "fixture").mkdir(parents=True)
    (source / "registry" / "cache").mkdir(parents=True)
    (source / "git" / "db" / "fixture" / "HEAD").write_text(
        "fixture\n", encoding="utf-8"
    )
    (source / "registry" / "cache" / "crate.crate").write_bytes(b"crate")
    opening = WINDOWS.cargo_cache_tree_fingerprint(source)
    payload = _qualified()
    payload["cargo_cache"]["tree"] = {
        "bytes": opening.bytes,
        "files": opening.files,
        "records": opening.records,
        "sha256": opening.sha256,
    }
    qualification_path = _write_json(tmp_path / "qualification.json", payload)
    qualification = WINDOWS.load_qualification(qualification_path).value
    destination = (tmp_path / "private-cargo-home").resolve()

    source_identity, copied_identity = WINDOWS.copy_authenticated_cargo_cache(
        source, destination, qualification
    )

    assert source_identity == opening == copied_identity
    assert (destination / "registry" / "cache" / "crate.crate").read_bytes() == b"crate"
    source_file = source / "registry" / "cache" / "crate.crate"
    copied_file = destination / "registry" / "cache" / "crate.crate"
    assert (source_file.stat().st_dev, source_file.stat().st_ino) != (
        copied_file.stat().st_dev,
        copied_file.stat().st_ino,
    )


def test_caller_rustup_tree_is_copied_and_checkpointable(tmp_path: Path) -> None:
    source = (tmp_path / "caller-rustup-home").resolve()
    binary = source / "toolchains" / "1.93.1" / "bin" / "rustc"
    binary.parent.mkdir(parents=True)
    binary.write_bytes(b"reviewed rustc toolchain input")
    binary.chmod(0o700)

    destination = (tmp_path / "private-rustup-home").resolve()
    opening, copied = WINDOWS.copy_private_toolchain(source, destination)
    assert opening == copied == WINDOWS.toolchain_tree_fingerprint(destination)

    binary.write_bytes(b"mutated rustc toolchain input")
    assert WINDOWS.toolchain_tree_fingerprint(source) != opening


def test_cargo_cache_content_or_links_fail_closed(tmp_path: Path) -> None:
    cache = (tmp_path / "cargo-home").resolve()
    (cache / "git").mkdir(parents=True)
    (cache / "registry").mkdir(parents=True)
    (cache / "registry" / "crate").write_bytes(b"crate")
    opening = WINDOWS.cargo_cache_tree_fingerprint(cache)
    (cache / "registry" / "crate").write_bytes(b"other")
    assert WINDOWS.cargo_cache_tree_fingerprint(cache) != opening

    target = tmp_path / "outside"
    target.write_bytes(b"outside")
    link = cache / "registry" / "link"
    try:
        link.symlink_to(target)
    except OSError:
        pytest.skip("host cannot create symlinks")
    with pytest.raises(ValueError, match="link or reparse point"):
        WINDOWS.cargo_cache_tree_fingerprint(cache)


def test_windows_reusable_target_enforces_portable_provenance_and_links(
    tmp_path: Path,
) -> None:
    source = tmp_path / "source-root"
    source.mkdir()
    target = tmp_path / "target"
    lease = WINDOWS.cargo_target.acquire_target(
        target,
        source_root=source,
        source_commit="1" * 40,
        session=TARGET_SESSION,
        windows_paths=True,
    )
    try:
        assert lease.provenance_json()["session"] == TARGET_SESSION
        with pytest.raises(ValueError, match="concurrent use"):
            WINDOWS.cargo_target.acquire_target(
                target,
                source_root=source,
                source_commit="1" * 40,
                session=TARGET_SESSION,
                windows_paths=True,
            )
        artifact = target / "debug" / "fixture.exe"
        artifact.parent.mkdir()
        artifact.write_bytes(b"fixture")
        assert lease.fingerprint().files == 1
    finally:
        lease.release()

    reopened = WINDOWS.cargo_target.acquire_target(
        target,
        source_root=source,
        source_commit="1" * 40,
        session=TARGET_SESSION,
        windows_paths=True,
    )
    try:
        outside = tmp_path / "outside"
        outside.write_bytes(b"shared")
        os.link(outside, target / "escaping-hardlink")
        with pytest.raises(ValueError, match="hardlink escapes"):
            reopened.fingerprint()
        (target / "escaping-hardlink").unlink()
    finally:
        reopened.release()


def test_windows_child_rejects_runner_temp_ancestor_cargo_config(tmp_path: Path) -> None:
    child = tmp_path / "runner-temp" / "evidence" / "state"
    child.mkdir(parents=True)
    config = tmp_path / "runner-temp" / ".cargo" / "config"
    config.parent.mkdir()
    config.write_text('[source.crates-io]\nreplace-with = "attacker"\n', encoding="utf-8")
    with pytest.raises(ValueError, match="ancestor configuration is forbidden"):
        WINDOWS.cargo_target.assert_no_ancestor_cargo_config(child)


def test_shell_adapter_windows_branch_passes_stable_target_session(
    tmp_path: Path,
) -> None:
    fixture_root = tmp_path / "checkout"
    fixture_scripts = fixture_root / "scripts"
    fixture_scripts.mkdir(parents=True)
    (fixture_scripts / SCRIPT.name).write_text(
        "import json, sys\nprint(json.dumps(sys.argv[1:]))\n", encoding="utf-8"
    )
    (fixture_root / "ci").mkdir()
    (fixture_root / "ci" / "authenticated_cargo_lock.json").write_text(
        "{}\n", encoding="utf-8"
    )
    prepared = tmp_path / "iroha-authenticated-cargo-inputs"
    (prepared / "cargo-home").mkdir(parents=True)
    (prepared / "Cargo.lock").write_text("fixture\n", encoding="utf-8")
    fake_bin = tmp_path / "bin"
    fake_bin.mkdir()
    cygpath = fake_bin / "cygpath"
    cygpath.write_text(
        '#!/usr/bin/env bash\nprintf "%s\\n" "${!#}"\n', encoding="utf-8"
    )
    cygpath.chmod(0o700)
    environment = os.environ.copy()
    environment.update(
        {
            "GITHUB_JOB": "windows-test",
            "GITHUB_RUN_ATTEMPT": "1",
            "GITHUB_RUN_ID": "987654",
            "GITHUB_SHA": "1" * 40,
            "PATH": str(fake_bin) + os.pathsep + environment["PATH"],
            "RUNNER_OS": "Windows",
            "RUNNER_TEMP": str(tmp_path),
        }
    )
    result = subprocess.run(
        [str(ADAPTER), "ordinary", "--", "cargo", "build", "--locked"],
        cwd=fixture_root,
        env=environment,
        check=False,
        capture_output=True,
        text=True,
    )
    assert result.returncode == 0, result.stderr
    forwarded = json.loads(result.stdout)
    session = forwarded[forwarded.index("--target-session") + 1]
    expected = WINDOWS.sha256_bytes(
        b"iroha.authenticated-cargo-target-session.v1\0"
        b"987654\0"
        b"1\0"
        b"windows-test"
    )
    assert session == expected
    assert forwarded[forwarded.index("--target-dir") + 1] == str(
        tmp_path / "iroha-authenticated-cargo-target"
    )


@pytest.mark.parametrize(
    "command",
    (
        ["cargo", "build", "--locked", "--workspace"],
        ["cargo", "fmt", "--all", "--", "--check"],
        ["mold", "--run", "cargo", "llvm-cov", "nextest", "--locked"],
        ["rust-ci", "--packages", "ivm,iroha_primitives", "--checks", "build,test"],
    ),
)
def test_command_surface_is_finite_and_locked(command: list[str]) -> None:
    WINDOWS.validate_command(command)


@pytest.mark.parametrize(
    "command",
    (
        ["cargo", "build", "--workspace"],
        ["cargo", "+nightly", "build", "--locked"],
        ["env", "cargo", "build", "--locked"],
        ["cargo", "test", "--locked", "--offline"],
        ["rust-ci", "--packages", "ivm;touch-bad", "--checks", "build"],
    ),
)
def test_ambiguous_or_unlocked_commands_fail_closed(command: list[str]) -> None:
    with pytest.raises(ValueError):
        WINDOWS.validate_command(command)


def test_windows_profile_mode_is_rejected_by_argument_parser(tmp_path: Path) -> None:
    with pytest.raises(SystemExit):
        WINDOWS.parse_args(
            [
                "--cargo-lock",
                str(tmp_path / "Cargo.lock"),
                "--source-commit",
                "1" * 40,
                "--target-dir",
                str(tmp_path / "target"),
                "--target-session",
                TARGET_SESSION,
                "--evidence",
                str(tmp_path / "profile.json"),
                "--profile-label",
                "workspace_release",
                "--",
                "cargo",
                "build",
                "--locked",
                "--workspace",
                "--release",
            ]
        )
