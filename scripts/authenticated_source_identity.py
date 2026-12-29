#!/usr/bin/env python3
"""Derive one authenticated full-source identity from a clean exact commit.

This helper is execution-free: it resolves only Git, verifies that the index and
worktree are the claimed commit byte-for-byte, rejects a workspace
``Cargo.lock``, and hashes every tracked source entry (including inert
gitlinks).  Specialized input qualifiers use the same document so their
``workspace_source_manifest_sha256`` fields cannot drift in meaning.
"""

from __future__ import annotations

import argparse
import json
import os
from pathlib import Path
import re
import stat
import sys
from typing import Any, Sequence


COMMIT = re.compile(r"[0-9a-f]{40}\Z")
SCRIPT_DIRECTORY = Path(__file__).resolve().parent
ROOT_STAT_FIELDS = (
    "st_dev",
    "st_ino",
    "st_mode",
    "st_nlink",
    "st_uid",
    "st_size",
    "st_mtime_ns",
    "st_ctime_ns",
)


def _profile_module() -> Any:
    """Load the Unix descriptor-backed verifier only when source is inspected."""

    script_directory = str(SCRIPT_DIRECTORY)
    sys.path[:] = [entry for entry in sys.path if entry != script_directory]
    sys.path.insert(0, script_directory)
    import profile_cargo_build

    expected = (SCRIPT_DIRECTORY / "profile_cargo_build.py").resolve(strict=True)
    observed = Path(profile_cargo_build.__file__).resolve(strict=True)
    if observed != expected:
        raise ValueError("profile source verifier did not resolve beside this helper")
    return profile_cargo_build


def canonical_root(path: Path) -> Path:
    """Return one canonical, non-symlink, non-filesystem-root directory."""

    absolute = path.absolute()
    resolved = absolute.resolve(strict=True)
    if absolute != resolved or absolute.is_symlink() or not absolute.is_dir():
        raise ValueError("--root must be a canonical non-symlink directory")
    if resolved == Path(resolved.anchor):
        raise ValueError("--root must not be a filesystem root")
    return resolved


def _root_stat_identity(metadata: os.stat_result) -> tuple[int, ...]:
    """Return the stable fields used to detect root-directory changes."""

    return tuple(int(getattr(metadata, field)) for field in ROOT_STAT_FIELDS)


def _open_guarded_root(root: Path, expected_identity: tuple[int, int]) -> int:
    """Open the canonical source root without following a replacement link."""

    flags = os.O_RDONLY | getattr(os, "O_DIRECTORY", 0)
    flags |= getattr(os, "O_CLOEXEC", 0) | getattr(os, "O_NOFOLLOW", 0)
    descriptor = os.open(root, flags)
    metadata = os.fstat(descriptor)
    if (
        not stat.S_ISDIR(metadata.st_mode)
        or (metadata.st_dev, metadata.st_ino) != expected_identity
    ):
        os.close(descriptor)
        raise ValueError("repository source root changed before inspection")
    return descriptor


def _reject_root_cargo_lock(
    root: Path,
    descriptor: int,
    opening_identity: tuple[int, ...],
    *,
    checkpoint: str,
) -> None:
    """Reject any root Cargo.lock, including ignored and transient entries."""

    before = os.fstat(descriptor)
    if _root_stat_identity(before) != opening_identity:
        raise ValueError(
            "repository source root changed while checking Cargo.lock "
            f"({checkpoint})"
        )
    try:
        os.stat("Cargo.lock", dir_fd=descriptor, follow_symlinks=False)
    except FileNotFoundError:
        pass
    else:
        raise ValueError("workspace source root must not contain Cargo.lock")
    after = os.fstat(descriptor)
    named = os.stat(root, follow_symlinks=False)
    if (
        _root_stat_identity(after) != opening_identity
        or _root_stat_identity(named) != opening_identity
        or not stat.S_ISDIR(named.st_mode)
    ):
        raise ValueError(
            "repository source root changed while checking Cargo.lock "
            f"({checkpoint})"
        )


def closed_git_environment(root: Path, profile: Any) -> dict[str, str]:
    """Return the small, write-free environment used for Git inventory."""

    environment = {
        key: os.environ[key]
        for key in ("PATH", "SYSTEMROOT")
        if key in os.environ and os.environ[key]
    }
    environment.setdefault("PATH", os.defpath)
    for entry in environment["PATH"].split(os.pathsep):
        if not entry or not Path(entry).is_absolute():
            raise ValueError("PATH entries must be absolute and non-empty")
        if profile.resolve_inside(Path(entry), root):
            raise ValueError("PATH must not select Git from the repository")
    environment.update(
        {
            "GIT_ATTR_NOSYSTEM": "1",
            "GIT_CONFIG_COUNT": "5",
            "GIT_CONFIG_GLOBAL": os.devnull,
            "GIT_CONFIG_KEY_0": "core.fsmonitor",
            "GIT_CONFIG_KEY_1": "core.hooksPath",
            "GIT_CONFIG_KEY_2": "core.untrackedCache",
            "GIT_CONFIG_KEY_3": "core.excludesFile",
            "GIT_CONFIG_KEY_4": "core.pager",
            "GIT_CONFIG_NOSYSTEM": "1",
            "GIT_CONFIG_SYSTEM": os.devnull,
            "GIT_CONFIG_VALUE_0": "false",
            "GIT_CONFIG_VALUE_1": os.devnull,
            "GIT_CONFIG_VALUE_2": "false",
            "GIT_CONFIG_VALUE_3": os.devnull,
            "GIT_CONFIG_VALUE_4": "",
            "GIT_NO_LAZY_FETCH": "1",
            "GIT_NO_REPLACE_OBJECTS": "1",
            "GIT_OPTIONAL_LOCKS": "0",
            "GIT_PAGER": "",
            "GIT_TERMINAL_PROMPT": "0",
            "HOME": str(root.parent),
            "LANG": "C",
            "LC_ALL": "C",
        }
    )
    return environment


def source_identity_document(root: Path, source_commit: str) -> dict[str, Any]:
    """Return a twice-read, descriptor-anchored identity for one exact commit."""

    if COMMIT.fullmatch(source_commit) is None:
        raise ValueError("--source-commit must be a lowercase 40-character commit")
    profile = _profile_module()
    root = canonical_root(root)
    root_identity = profile._directory_identity(root)
    root_descriptor = _open_guarded_root(root, root_identity)
    opening_root_identity = _root_stat_identity(os.fstat(root_descriptor))
    try:
        _reject_root_cargo_lock(
            root,
            root_descriptor,
            opening_root_identity,
            checkpoint="before source inspection",
        )
        safe_cwd = root.parent
        environment = closed_git_environment(root, profile)
        git_tool = profile.resolve_tool(
            "git", root, environment["PATH"], environment
        )
        git = git_tool["resolved_path"]
        profile.validate_git_worktree(root, environment, git, safe_cwd)

        def capture() -> Any:
            paths = profile.require_clean_source_at_commit(
                root, environment, git, safe_cwd, source_commit
            )
            _reject_root_cargo_lock(
                root,
                root_descriptor,
                opening_root_identity,
                checkpoint="during source inspection",
            )
            gitlinks = profile.gitlinks_at_commit(
                root, environment, git, safe_cwd, source_commit
            )
            fingerprint = profile.source_fingerprint(
                root,
                paths,
                expected_identity=root_identity,
                reject_hardlinks=True,
                gitlinks=gitlinks,
            )
            _reject_root_cargo_lock(
                root,
                root_descriptor,
                opening_root_identity,
                checkpoint="after source fingerprint",
            )
            return fingerprint

        first = capture()
        _reject_root_cargo_lock(
            root,
            root_descriptor,
            opening_root_identity,
            checkpoint="between source inspections",
        )
        second = capture()
        _reject_root_cargo_lock(
            root,
            root_descriptor,
            opening_root_identity,
            checkpoint="after source inspection",
        )
        if first != second:
            raise ValueError("source changed while its exact identity was derived")
        if profile._directory_identity(root) != root_identity:
            raise ValueError("repository source root changed while inspected")
        fingerprint = first
        return {
            "source_commit": source_commit,
            "workspace_source_manifest": {
                "bytes": fingerprint.bytes,
                "deleted": fingerprint.deleted,
                "files": fingerprint.files,
                "sha256": fingerprint.sha256,
            },
        }
    finally:
        os.close(root_descriptor)


def parse_args(argv: Sequence[str] | None = None) -> argparse.Namespace:
    """Parse the exact source root and commit."""

    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root", type=Path, required=True)
    parser.add_argument("--source-commit", required=True)
    return parser.parse_args(argv)


def main(argv: Sequence[str] | None = None) -> int:
    """Print one compact canonical identity or fail without partial output."""

    args = parse_args(argv)
    try:
        document = source_identity_document(args.root, args.source_commit)
    except (OSError, ValueError) as error:
        print(f"authenticated_source_identity: {error}", file=sys.stderr)
        return 2
    print(json.dumps(document, sort_keys=True, separators=(",", ":"), allow_nan=False))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
