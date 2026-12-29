#!/usr/bin/env python3
"""Run a reproducible Cargo build profile and emit a machine-readable report."""

from __future__ import annotations

import argparse
import ctypes
import errno
import hashlib
import json
import os
import platform
import re
import resource
import secrets
import shutil
import stat
import subprocess
import sys
import time
import urllib.parse
import zlib
from contextlib import contextmanager
from dataclasses import dataclass
from pathlib import Path
from typing import Any, Iterable, Iterator, Sequence

import authenticated_cargo_target as cargo_target


SCHEMA_VERSION = 3
COMPILE_UNIT_IDENTITY = "cargo-package-target-features-profile-v3"
INPUT_DRIFT_EXIT_CODE = 3
PROFILE_ENV_KEYS = (
    "CARGO_INCREMENTAL",
    "CARGO_PROFILE_DEV_CODEGEN_UNITS",
    "CARGO_PROFILE_DEV_DEBUG",
    "CARGO_PROFILE_DEV_INCREMENTAL",
    "CARGO_PROFILE_RELEASE_CODEGEN_UNITS",
    "CARGO_PROFILE_RELEASE_DEBUG",
    "CARGO_PROFILE_RELEASE_INCREMENTAL",
    "MACOSX_DEPLOYMENT_TARGET",
    "SOURCE_DATE_EPOCH",
)
_HOST_ENV_KEYS = (
    "PATH",
    "SYSTEMROOT",
)
_MAX_TREE_RECORDS = 250_000
_MAX_TREE_FILE_BYTES = 4 * 1024 * 1024 * 1024
_MAX_TREE_TOTAL_BYTES = 64 * 1024 * 1024 * 1024
_MAX_CARGO_MESSAGE_LINE_BYTES = 64 * 1024 * 1024
_MAX_CARGO_MESSAGE_LOG_BYTES = 4 * 1024 * 1024 * 1024
_MIN_FREE_BYTES_AFTER_COPY = 1024 * 1024 * 1024
_MAX_TREE_DEPTH = 128
_MAX_TREE_PATH_BYTES = 4096
_MAX_LOCK_BYTES = 16 * 1024 * 1024
_MAX_QUALIFICATION_BYTES = 64 * 1024
_MAX_CACHE_BUNDLE_BYTES = 8 * 1024 * 1024 * 1024
_STABLE_STAT_FIELDS = (
    "st_dev",
    "st_ino",
    "st_mode",
    "st_uid",
    "st_gid",
    "st_nlink",
    "st_size",
    "st_mtime_ns",
    "st_ctime_ns",
)


@dataclass(frozen=True)
class SourceFingerprint:
    """Digest and size of the non-ignored repository input tree."""

    sha256: str
    files: int
    bytes: int
    deleted: int


@dataclass(frozen=True)
class TreeFingerprint:
    """Canonical content identity for one bounded directory tree."""

    sha256: str
    records: int
    files: int
    bytes: int


@dataclass(frozen=True)
class AuthenticatedFile:
    """Stable identity and bytes of one caller-authenticated regular file."""

    path: Path
    payload: bytes
    sha256: str
    size: int
    identity: tuple[int, ...]


@dataclass
class PrivateState:
    """Invocation-private roots and the identity used for safe cleanup."""

    root: Path
    identity: tuple[int, int]
    parent_fd: int
    root_fd: int
    name: str
    home: Path
    temporary: Path
    tools: Path
    source: Path
    cargo_home: Path
    rustup_home: Path
    closed: bool = False


def parse_args(argv: Sequence[str] | None = None) -> argparse.Namespace:
    """Parse command-line arguments."""
    parser = argparse.ArgumentParser(
        description=(
            "Profile a locked Cargo build with a stable source/toolchain input "
            "fingerprint. The target directory must be outside the repository."
        )
    )
    parser.add_argument(
        "--root",
        type=Path,
        default=Path(__file__).resolve().parents[1],
        help="Repository root (default: inferred from this script).",
    )
    parser.add_argument(
        "--control-root",
        type=Path,
        help=(
            "Clean checkout containing the audited profiler/qualification. "
            "Defaults to --root for the ordinary single-checkout corridor."
        ),
    )
    parser.add_argument(
        "--control-commit",
        help=(
            "Exact commit for --control-root. Defaults to --source-commit when "
            "the control and measured source are the same checkout."
        ),
    )
    parser.add_argument(
        "--target-dir",
        type=Path,
        required=True,
        help="External Cargo target directory used for the measured build.",
    )
    parser.add_argument(
        "--out",
        type=Path,
        required=True,
        help="JSON report path. A .jsonl message log and .stderr.log are adjacent.",
    )
    parser.add_argument(
        "--cargo-home",
        type=Path,
        required=True,
        help="Canonical external, caller-private Cargo cache root.",
    )
    parser.add_argument(
        "--cargo-cache-bundle-sha256",
        required=True,
        help="Reviewed transport-bundle SHA-256 for --cargo-home.",
    )
    parser.add_argument(
        "--cargo-cache-bundle-bytes",
        type=int,
        required=True,
        help="Reviewed transport-bundle byte length for --cargo-home.",
    )
    parser.add_argument(
        "--cargo-cache-tree-sha256",
        required=True,
        help="Reviewed portable git/registry tree SHA-256 for --cargo-home.",
    )
    parser.add_argument(
        "--cargo-cache-tree-bytes",
        type=int,
        required=True,
        help="Reviewed portable git/registry tree file-byte count.",
    )
    parser.add_argument(
        "--cargo-cache-tree-files",
        type=int,
        required=True,
        help="Reviewed portable git/registry tree file count.",
    )
    parser.add_argument(
        "--cargo-cache-tree-records",
        type=int,
        required=True,
        help="Reviewed portable git/registry tree record count.",
    )
    parser.add_argument(
        "--rustup-home",
        type=Path,
        required=True,
        help="Canonical external, caller-private Rustup toolchain root.",
    )
    parser.add_argument(
        "--cargo-lock",
        type=Path,
        required=True,
        help="Canonical external operator-reviewed Cargo.lock.",
    )
    parser.add_argument(
        "--cargo-lock-sha256",
        required=True,
        help="Reviewed lowercase SHA-256 of --cargo-lock.",
    )
    parser.add_argument(
        "--cargo-lock-bytes",
        type=int,
        required=True,
        help="Reviewed exact byte length of --cargo-lock.",
    )
    parser.add_argument(
        "--qualification",
        type=Path,
        required=True,
        help="Canonical checked qualification artifact.",
    )
    parser.add_argument(
        "--qualification-sha256",
        required=True,
        help="Authenticated lowercase SHA-256 of --qualification.",
    )
    parser.add_argument(
        "--qualification-bytes",
        type=int,
        required=True,
        help="Authenticated exact byte length of --qualification.",
    )
    parser.add_argument(
        "--qualification-artifact-id",
        required=True,
        help="Reviewed artifact identity carried by --qualification.",
    )
    parser.add_argument(
        "--qualification-reviewed-by",
        required=True,
        help="Independent reviewer identity carried by --qualification.",
    )
    parser.add_argument(
        "--source-commit",
        required=True,
        help="Expected full 40-character source HEAD commit.",
    )
    parser.add_argument(
        "--manifest-tree-sha256",
        required=True,
        help="Reviewed Cargo-manifest-tree SHA-256 for the profiled source.",
    )
    parser.add_argument(
        "--rust-release",
        default="1.93.1",
        help="Required rustc release (default: 1.93.1).",
    )
    parser.add_argument(
        "--jobs",
        type=int,
        default=1,
        help="Cargo build jobs (default: 1 for comparable measurements).",
    )
    parser.add_argument(
        "--label",
        default="cargo-build-profile",
        help="Stable caller-supplied label stored in the report.",
    )
    parser.add_argument(
        "--reuse-target",
        action="store_true",
        help="Allow a non-empty target directory for an explicit warm build.",
    )
    parser.add_argument(
        "cargo_args",
        nargs=argparse.REMAINDER,
        help="Cargo command after `--` (default: `build --workspace`).",
    )
    args = parser.parse_args(argv)
    if args.jobs <= 0:
        parser.error("--jobs must be greater than zero")
    if args.cargo_lock_bytes <= 0:
        parser.error("--cargo-lock-bytes must be greater than zero")
    if args.qualification_bytes <= 0:
        parser.error("--qualification-bytes must be greater than zero")
    for option, value in (
        ("--cargo-cache-bundle-bytes", args.cargo_cache_bundle_bytes),
        ("--cargo-cache-tree-bytes", args.cargo_cache_tree_bytes),
        ("--cargo-cache-tree-files", args.cargo_cache_tree_files),
        ("--cargo-cache-tree-records", args.cargo_cache_tree_records),
    ):
        if value <= 0:
            parser.error(f"{option} must be greater than zero")
    if args.cargo_cache_bundle_bytes > _MAX_CACHE_BUNDLE_BYTES:
        parser.error("--cargo-cache-bundle-bytes exceeds its byte limit")
    if args.cargo_cache_tree_bytes > _MAX_TREE_TOTAL_BYTES:
        parser.error("--cargo-cache-tree-bytes exceeds its byte limit")
    if args.cargo_cache_tree_records > _MAX_TREE_RECORDS:
        parser.error("--cargo-cache-tree-records exceeds its entry limit")
    if args.cargo_cache_tree_records < args.cargo_cache_tree_files + 2:
        parser.error(
            "--cargo-cache-tree-records must cover every file and both cache roots"
        )
    for option, value in (
        ("--cargo-cache-bundle-sha256", args.cargo_cache_bundle_sha256),
        ("--cargo-cache-tree-sha256", args.cargo_cache_tree_sha256),
        ("--cargo-lock-sha256", args.cargo_lock_sha256),
        ("--qualification-sha256", args.qualification_sha256),
        ("--manifest-tree-sha256", args.manifest_tree_sha256),
    ):
        if not isinstance(value, str) or len(value) != 64 or any(
            character not in "0123456789abcdef" for character in value
        ):
            parser.error(f"{option} must be a lowercase 64-character SHA-256")
    if (
        len(args.source_commit) != 40
        or any(character not in "0123456789abcdef" for character in args.source_commit)
    ):
        parser.error("--source-commit must be a lowercase 40-character Git commit")
    if (args.control_root is None) != (args.control_commit is None):
        parser.error("--control-root and --control-commit must be supplied together")
    if args.control_commit is not None and (
        len(args.control_commit) != 40
        or any(
            character not in "0123456789abcdef"
            for character in args.control_commit
        )
    ):
        parser.error("--control-commit must be a lowercase 40-character Git commit")
    if not args.rust_release or any(
        character not in "0123456789abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ.-"
        for character in args.rust_release
    ):
        parser.error("--rust-release is invalid")
    if re.fullmatch(r"[1-9][0-9]{0,19}", args.qualification_artifact_id) is None:
        parser.error("--qualification-artifact-id must be a positive decimal ID")
    reviewer = args.qualification_reviewed_by
    if (
        not reviewer
        or reviewer != reviewer.strip()
        or len(reviewer) > 256
        or any(ord(character) < 0x21 or ord(character) > 0x7E for character in reviewer)
    ):
        parser.error(
            "--qualification-reviewed-by must be 1..256 printable non-space ASCII bytes"
        )
    return args


def sha256_bytes(payload: bytes) -> str:
    """Return a lowercase SHA-256 digest."""
    return hashlib.sha256(payload).hexdigest()


def canonical_json_bytes(value: Any) -> bytes:
    """Serialize a value into a stable compact JSON representation."""
    return json.dumps(
        value,
        ensure_ascii=False,
        sort_keys=True,
        separators=(",", ":"),
    ).encode("utf-8")


def read_authenticated_file(
    path: Path,
    *,
    expected_sha256: str,
    expected_bytes: int,
    label: str,
    maximum_bytes: int,
    required_name: str | None = None,
    singly_linked: bool = True,
) -> AuthenticatedFile:
    """Read one canonical regular file through an fd and bind full identity."""

    argument = path.absolute()
    resolved = argument.resolve(strict=True)
    if resolved != argument or (required_name is not None and resolved.name != required_name):
        suffix = f" ending in {required_name}" if required_name is not None else ""
        raise ValueError(f"{label} must be a canonical path{suffix}")
    flags = os.O_RDONLY | getattr(os, "O_CLOEXEC", 0) | getattr(os, "O_NOFOLLOW", 0)
    descriptor = os.open(resolved, flags)
    try:
        before = os.fstat(descriptor)
        if not stat.S_ISREG(before.st_mode):
            raise ValueError(f"{label} must be a regular file")
        if singly_linked and before.st_nlink != 1:
            raise ValueError(f"{label} must be singly linked")
        if before.st_mode & 0o111:
            raise ValueError(f"{label} must not be executable")
        if before.st_size <= 0 or before.st_size > maximum_bytes:
            raise ValueError(f"{label} has an invalid byte length")
        chunks: list[bytes] = []
        observed = 0
        while True:
            chunk = os.read(descriptor, min(1024 * 1024, maximum_bytes + 1 - observed))
            if not chunk:
                break
            observed += len(chunk)
            if observed > maximum_bytes:
                raise ValueError(f"{label} exceeds its byte limit")
            chunks.append(chunk)
        after = os.fstat(descriptor)
    finally:
        os.close(descriptor)
    identity = tuple(getattr(before, field) for field in _STABLE_STAT_FIELDS)
    if identity != tuple(getattr(after, field) for field in _STABLE_STAT_FIELDS):
        raise ValueError(f"{label} changed while it was read")
    path_metadata = os.stat(resolved, follow_symlinks=False)
    if tuple(
        getattr(path_metadata, field) for field in _STABLE_STAT_FIELDS
    ) != identity:
        raise ValueError(f"{label} changed identity while it was read")
    payload = b"".join(chunks)
    digest = sha256_bytes(payload)
    if len(payload) != expected_bytes or before.st_size != expected_bytes:
        raise ValueError(
            f"{label} byte length mismatch: expected {expected_bytes}, "
            f"observed {len(payload)}"
        )
    if digest != expected_sha256:
        raise ValueError(
            f"{label} SHA-256 mismatch: expected {expected_sha256}, observed {digest}"
        )
    return AuthenticatedFile(
        path=resolved,
        payload=payload,
        sha256=digest,
        size=len(payload),
        identity=identity,
    )


def read_authenticated_lock(
    path: Path,
    *,
    expected_sha256: str,
    expected_bytes: int,
) -> AuthenticatedFile:
    """Read and authenticate one immutable external Cargo lockfile."""

    authenticated = read_authenticated_file(
        path,
        expected_sha256=expected_sha256,
        expected_bytes=expected_bytes,
        label="--cargo-lock",
        maximum_bytes=_MAX_LOCK_BYTES,
        required_name="Cargo.lock",
    )
    try:
        text_payload = authenticated.payload.decode("utf-8", errors="strict")
    except UnicodeDecodeError as error:
        raise ValueError("--cargo-lock must be canonical UTF-8") from error
    if (
        "\x00" in text_payload
        or "\r" in text_payload
        or not text_payload.endswith("\n")
        or not re.search(r"(?m)^version = 4$", text_payload.split("[[package]]", 1)[0])
        or "[[package]]\n" not in text_payload
    ):
        raise ValueError("--cargo-lock must be a canonical Cargo v4 lockfile")
    return authenticated


def assert_authenticated_file_unchanged(
    authenticated: AuthenticatedFile,
    *,
    label: str,
    maximum_bytes: int,
    required_name: str | None = None,
) -> None:
    """Reauthenticate a held file against content and complete opening identity."""

    observed = read_authenticated_file(
        authenticated.path,
        expected_sha256=authenticated.sha256,
        expected_bytes=authenticated.size,
        label=label,
        maximum_bytes=maximum_bytes,
        required_name=required_name,
    )
    if observed.identity != authenticated.identity:
        raise ValueError(f"{label} identity changed during the Cargo command")


def validate_qualification_claims(
    authenticated: AuthenticatedFile,
    *,
    artifact_id: str,
    reviewed_by: str,
    cargo_lock_sha256: str,
    cargo_lock_bytes: int,
    cargo_cache_bundle_sha256: str,
    cargo_cache_bundle_bytes: int,
    cargo_cache_tree: TreeFingerprint,
    manifest_tree_sha256: str,
    rust_release: str,
) -> None:
    """Require CLI claims to match the authenticated qualification record."""

    def reject_constant(value: str) -> None:
        raise ValueError(f"non-finite JSON number is forbidden: {value}")

    def unique_object(pairs: list[tuple[str, Any]]) -> dict[str, Any]:
        value: dict[str, Any] = {}
        for key, item in pairs:
            if key in value:
                raise ValueError(f"duplicate JSON key: {key}")
            value[key] = item
        return value

    try:
        document = json.loads(
            authenticated.payload.decode("utf-8", errors="strict"),
            object_pairs_hook=unique_object,
            parse_constant=reject_constant,
        )
    except (UnicodeDecodeError, json.JSONDecodeError, ValueError) as error:
        raise ValueError("--qualification is not valid UTF-8 JSON") from error
    expected_keys = {
        "cargo_cache",
        "cargo_lock",
        "manifest_tree_sha256",
        "qualification",
        "required_rust_release",
        "review",
        "schema_version",
    }
    if not isinstance(document, dict) or set(document) != expected_keys:
        raise ValueError("--qualification has ambiguous schema fields")
    if document.get("schema_version") != 1:
        raise ValueError("--qualification must use schema_version 1")
    if document.get("qualification") != "qualified":
        raise ValueError("--qualification is not qualified")
    if document.get("required_rust_release") != "1.93.1":
        raise ValueError("--qualification must require Rust 1.93.1")
    lock = document.get("cargo_lock")
    cache = document.get("cargo_cache")
    review = document.get("review")
    if (
        not isinstance(lock, dict)
        or set(lock) != {"bytes", "sha256"}
        or not isinstance(cache, dict)
        or set(cache) != {"bundle", "tree"}
        or not isinstance(cache.get("bundle"), dict)
        or set(cache["bundle"]) != {"bytes", "sha256"}
        or not isinstance(cache.get("tree"), dict)
        or set(cache["tree"]) != {"bytes", "files", "records", "sha256"}
        or not isinstance(review, dict)
        or set(review) != {"artifact_id", "reviewed_by"}
    ):
        raise ValueError("--qualification cache, lock, and review claims must be objects")
    integer_claims = {
        "cargo_cache.bundle.bytes": cache["bundle"].get("bytes"),
        "cargo_cache.tree.bytes": cache["tree"].get("bytes"),
        "cargo_cache.tree.files": cache["tree"].get("files"),
        "cargo_cache.tree.records": cache["tree"].get("records"),
        "cargo_lock.bytes": lock.get("bytes"),
    }
    for label, value in integer_claims.items():
        if not isinstance(value, int) or isinstance(value, bool) or value <= 0:
            raise ValueError(f"--qualification {label} must be positive")
    if integer_claims["cargo_lock.bytes"] > _MAX_LOCK_BYTES:
        raise ValueError("--qualification cargo_lock.bytes exceeds its limit")
    if integer_claims["cargo_cache.bundle.bytes"] > _MAX_CACHE_BUNDLE_BYTES:
        raise ValueError("--qualification cargo_cache.bundle.bytes exceeds its limit")
    if integer_claims["cargo_cache.tree.bytes"] > _MAX_TREE_TOTAL_BYTES:
        raise ValueError("--qualification cargo_cache.tree.bytes exceeds its limit")
    if integer_claims["cargo_cache.tree.records"] > _MAX_TREE_RECORDS:
        raise ValueError("--qualification cargo_cache.tree.records exceeds its limit")
    if integer_claims["cargo_cache.tree.records"] < (
        integer_claims["cargo_cache.tree.files"] + 2
    ):
        raise ValueError("--qualification cargo_cache.tree.records is inconsistent")
    expected = {
        "artifact_id": review.get("artifact_id"),
        "cargo_lock_bytes": lock.get("bytes"),
        "cargo_lock_sha256": lock.get("sha256"),
        "cargo_cache_bundle_bytes": cache["bundle"].get("bytes"),
        "cargo_cache_bundle_sha256": cache["bundle"].get("sha256"),
        "cargo_cache_tree": cache["tree"],
        "manifest_tree_sha256": document.get("manifest_tree_sha256"),
        "reviewed_by": review.get("reviewed_by"),
        "rust_release": document.get("required_rust_release"),
    }
    observed = {
        "artifact_id": artifact_id,
        "cargo_lock_bytes": cargo_lock_bytes,
        "cargo_lock_sha256": cargo_lock_sha256,
        "cargo_cache_bundle_bytes": cargo_cache_bundle_bytes,
        "cargo_cache_bundle_sha256": cargo_cache_bundle_sha256,
        "cargo_cache_tree": tree_fingerprint_json(cargo_cache_tree),
        "manifest_tree_sha256": manifest_tree_sha256,
        "reviewed_by": reviewed_by,
        "rust_release": rust_release,
    }
    if observed != expected:
        raise ValueError("qualification claims do not match its authenticated bytes")


def assert_authenticated_lock_unchanged(
    authenticated: AuthenticatedFile,
) -> None:
    """Reauthenticate an external lock against its complete opening identity."""

    assert_authenticated_file_unchanged(
        authenticated,
        label="--cargo-lock",
        maximum_bytes=_MAX_LOCK_BYTES,
        required_name="Cargo.lock",
    )


def command_output(
    command: Sequence[str], cwd: Path, environment: dict[str, str]
) -> str:
    """Run a read-only identity command and return normalized stdout."""
    return subprocess.check_output(
        command, cwd=cwd, env=environment, text=True
    ).strip()


def rustc_release(version_output: str) -> str:
    """Extract the exact release from ``rustc -Vv`` output."""

    for line in version_output.splitlines():
        if line.startswith("release: "):
            release = line.removeprefix("release: ").strip()
            if re.fullmatch(r"[0-9]+\.[0-9]+\.[0-9]+(?:-[0-9A-Za-z.-]+)?", release):
                return release
    raise ValueError("rustc -Vv did not report a valid release")


def cargo_release(version_output: str) -> str:
    """Extract the exact release from ``cargo -Vv`` output."""

    first = version_output.splitlines()[0] if version_output.splitlines() else ""
    match = re.fullmatch(
        r"cargo ([0-9]+\.[0-9]+\.[0-9]+(?:-[0-9A-Za-z.-]+)?) .+", first
    )
    if match is None:
        raise ValueError("cargo -Vv did not report a valid release")
    return match.group(1)


def host_identity() -> dict[str, Any]:
    """Return stable host fields required for same-host comparison."""

    return {
        "logical_cpus": os.cpu_count(),
        "machine": platform.machine(),
        "platform": platform.platform(),
        "processor": platform.processor(),
        "python_implementation": platform.python_implementation(),
        "python_version": platform.python_version(),
        "system": platform.system(),
    }


def resolve_inside(path: Path, parent: Path) -> bool:
    """Return whether `path` resolves inside `parent`."""
    try:
        path.resolve().relative_to(parent.resolve())
    except ValueError:
        return False
    return True


def paths_overlap(left: Path, right: Path) -> bool:
    """Return whether either resolved path contains the other."""

    return resolve_inside(left, right) or resolve_inside(right, left)


def _stat_unchanged(before: os.stat_result, after: os.stat_result) -> bool:
    return all(
        getattr(before, field) == getattr(after, field)
        for field in _STABLE_STAT_FIELDS
    )


def _bounded_relative_path(relative: str) -> None:
    candidate = Path(relative)
    if (
        not relative
        or candidate.is_absolute()
        or ".." in candidate.parts
        or len(candidate.parts) > _MAX_TREE_DEPTH
        or len(relative.encode("utf-8", "surrogateescape")) > _MAX_TREE_PATH_BYTES
    ):
        raise ValueError(f"unsafe or over-limit snapshot path: {relative!r}")


_DIRECTORY_FLAGS = (
    os.O_RDONLY
    | getattr(os, "O_DIRECTORY", 0)
    | getattr(os, "O_CLOEXEC", 0)
    | getattr(os, "O_NOFOLLOW", 0)
)


def _identity(metadata: os.stat_result) -> tuple[int, int]:
    return metadata.st_dev, metadata.st_ino


def _path_components(path: Path) -> tuple[Path, tuple[str, ...]]:
    absolute = path.absolute()
    if not absolute.is_absolute() or not absolute.anchor:
        raise ValueError(f"path must be absolute: {path}")
    components = tuple(absolute.parts[1:])
    if any(component in ("", ".", "..") for component in components):
        raise ValueError(f"path is not lexically canonical: {path}")
    return Path(absolute.anchor), components


def _open_directory_anchored(path: Path, *, create: bool = False) -> int:
    """Open every directory component relative to its already-open parent."""

    anchor, components = _path_components(path)
    descriptor = os.open(anchor, _DIRECTORY_FLAGS)
    try:
        for component in components:
            try:
                child = os.open(component, _DIRECTORY_FLAGS, dir_fd=descriptor)
            except FileNotFoundError:
                if not create:
                    raise
                os.mkdir(component, 0o700, dir_fd=descriptor)
                created = os.stat(component, dir_fd=descriptor, follow_symlinks=False)
                child = os.open(component, _DIRECTORY_FLAGS, dir_fd=descriptor)
                if _identity(os.fstat(child)) != _identity(created):
                    os.close(child)
                    raise ValueError(
                        f"directory was replaced while created: {path}"
                    )
            os.close(descriptor)
            descriptor = child
        metadata = os.fstat(descriptor)
        if not stat.S_ISDIR(metadata.st_mode):
            raise ValueError(f"path is not a real directory: {path}")
        return descriptor
    except BaseException:
        os.close(descriptor)
        raise


def _open_parent_anchored(path: Path, *, create: bool = False) -> tuple[int, str]:
    absolute = path.absolute()
    if not absolute.name:
        raise ValueError(f"path must name a non-root entry: {path}")
    return _open_directory_anchored(absolute.parent, create=create), absolute.name


def _directory_identity(path: Path) -> tuple[int, int]:
    descriptor = _open_directory_anchored(path)
    try:
        return _identity(os.fstat(descriptor))
    finally:
        os.close(descriptor)


def _directory_names_fd(descriptor: int) -> tuple[str, ...]:
    return tuple(sorted(os.listdir(descriptor)))


def _lstat_at(parent_fd: int, name: str) -> os.stat_result:
    return os.stat(name, dir_fd=parent_fd, follow_symlinks=False)


def _open_child_directory_at(
    parent_fd: int,
    name: str,
    before: os.stat_result | None = None,
    *,
    display: Path | str,
) -> int:
    descriptor = os.open(name, _DIRECTORY_FLAGS, dir_fd=parent_fd)
    opened = os.fstat(descriptor)
    if not stat.S_ISDIR(opened.st_mode) or (
        before is not None and not _stat_unchanged(before, opened)
    ):
        os.close(descriptor)
        raise ValueError(f"snapshot directory changed while opened: {display}")
    return descriptor


def _open_relative_parent_fd(root_fd: int, relative: str) -> tuple[int, str]:
    _bounded_relative_path(relative)
    parts = Path(relative).parts
    descriptor = os.dup(root_fd)
    try:
        for component in parts[:-1]:
            child = _open_child_directory_at(
                descriptor, component, display=relative
            )
            os.close(descriptor)
            descriptor = child
        return descriptor, parts[-1]
    except BaseException:
        os.close(descriptor)
        raise


def _ensure_relative_parent_fd(root_fd: int, relative: str) -> tuple[int, str]:
    _bounded_relative_path(relative)
    parts = Path(relative).parts
    descriptor = os.dup(root_fd)
    try:
        for component in parts[:-1]:
            try:
                child = _open_child_directory_at(
                    descriptor, component, display=relative
                )
            except FileNotFoundError:
                os.mkdir(component, 0o700, dir_fd=descriptor)
                created = _lstat_at(descriptor, component)
                child = _open_child_directory_at(
                    descriptor, component, created, display=relative
                )
            os.close(descriptor)
            descriptor = child
        return descriptor, parts[-1]
    except BaseException:
        os.close(descriptor)
        raise


def _read_regular_stable_at(
    parent_fd: int,
    name: str,
    before: os.stat_result,
    display: Path | str,
) -> bytes:
    """Read a regular file through a held parent directory descriptor."""

    if before.st_size > _MAX_TREE_FILE_BYTES:
        raise ValueError(f"snapshot file exceeds its size limit: {display}")
    flags = os.O_RDONLY | getattr(os, "O_CLOEXEC", 0) | getattr(os, "O_NOFOLLOW", 0)
    descriptor = os.open(name, flags, dir_fd=parent_fd)
    try:
        opened = os.fstat(descriptor)
        if not stat.S_ISREG(opened.st_mode) or not _stat_unchanged(before, opened):
            raise ValueError(f"snapshot file changed while opened: {display}")
        chunks: list[bytes] = []
        total = 0
        while True:
            chunk = os.read(descriptor, 1024 * 1024)
            if not chunk:
                break
            total += len(chunk)
            if total > _MAX_TREE_FILE_BYTES:
                raise ValueError(f"snapshot file exceeds its size limit: {display}")
            chunks.append(chunk)
        after = os.fstat(descriptor)
        if total != opened.st_size or not _stat_unchanged(opened, after):
            raise ValueError(f"snapshot file changed while read: {display}")
        if not _stat_unchanged(after, _lstat_at(parent_fd, name)):
            raise ValueError(f"snapshot file was replaced while read: {display}")
        return b"".join(chunks)
    finally:
        os.close(descriptor)


def _hash_regular_stable_at(
    parent_fd: int,
    name: str,
    before: os.stat_result,
    display: Path | str,
    *,
    algorithm: str = "sha256",
    prefix: bytes = b"",
) -> tuple[int, str]:
    """Hash a regular file through a held parent without retaining its bytes."""

    if before.st_size > _MAX_TREE_FILE_BYTES:
        raise ValueError(f"snapshot file exceeds its size limit: {display}")
    flags = os.O_RDONLY | getattr(os, "O_CLOEXEC", 0) | getattr(os, "O_NOFOLLOW", 0)
    descriptor = os.open(name, flags, dir_fd=parent_fd)
    try:
        opened = os.fstat(descriptor)
        if not stat.S_ISREG(opened.st_mode) or not _stat_unchanged(before, opened):
            raise ValueError(f"snapshot file changed while opened: {display}")
        digest = hashlib.new(algorithm, prefix)
        total = 0
        while True:
            chunk = os.read(descriptor, 1024 * 1024)
            if not chunk:
                break
            total += len(chunk)
            if total > _MAX_TREE_FILE_BYTES:
                raise ValueError(f"snapshot file exceeds its size limit: {display}")
            digest.update(chunk)
        after = os.fstat(descriptor)
        if total != opened.st_size or not _stat_unchanged(opened, after):
            raise ValueError(f"snapshot file changed while read: {display}")
        if not _stat_unchanged(after, _lstat_at(parent_fd, name)):
            raise ValueError(f"snapshot file was replaced while read: {display}")
        return total, digest.hexdigest()
    finally:
        os.close(descriptor)


def _read_regular_stable(path: Path, before: os.stat_result) -> bytes:
    parent_fd, name = _open_parent_anchored(path)
    try:
        return _read_regular_stable_at(parent_fd, name, before, path)
    finally:
        os.close(parent_fd)


def _hash_regular_stable(path: Path, before: os.stat_result) -> tuple[int, str]:
    """Return one stable regular file's byte length and SHA-256 incrementally."""

    parent_fd, name = _open_parent_anchored(path)
    try:
        return _hash_regular_stable_at(parent_fd, name, before, path)
    finally:
        os.close(parent_fd)


def _read_symlink_stable_at(
    parent_fd: int,
    name: str,
    before: os.stat_result,
    display: Path | str,
) -> str:
    target = os.readlink(name, dir_fd=parent_fd)
    after = _lstat_at(parent_fd, name)
    if (
        not stat.S_ISLNK(after.st_mode)
        or not _stat_unchanged(before, after)
        or os.readlink(name, dir_fd=parent_fd) != target
    ):
        raise ValueError(f"source symlink changed while read: {display}")
    return target


def _relative_target_components(
    relative: str, target: str, display: Path | str
) -> tuple[str, ...]:
    if Path(target).is_absolute():
        raise ValueError(f"snapshot symlink has an absolute target: {display}")
    components = list(Path(relative).parent.parts)
    for component in Path(target).parts:
        if component in ("", "."):
            continue
        if component == "..":
            if not components:
                raise ValueError(f"snapshot symlink escapes its input root: {display}")
            components.pop()
        else:
            components.append(component)
    return tuple(components)


def _internal_symlink_target(relative: str, target: str, display: Path | str) -> str:
    _relative_target_components(relative, target, display)
    return target


def _verify_symlink_target_fd(
    root_fd: int,
    relative: str,
    target: str,
    display: Path | str,
) -> None:
    """Resolve a symlink below a held root without following pathname ancestors."""

    pending = list(_relative_target_components(relative, target, display))
    descriptor = os.dup(root_fd)
    resolved: list[str] = []
    symlinks = 0
    try:
        while pending:
            component = pending.pop(0)
            metadata = _lstat_at(descriptor, component)
            if stat.S_ISLNK(metadata.st_mode):
                symlinks += 1
                if symlinks > 40:
                    raise ValueError(
                        f"snapshot symlink chain is too deep: {display}"
                    )
                nested_target = _read_symlink_stable_at(
                    descriptor, component, metadata, display
                )
                nested_relative = "/".join((*resolved, component))
                pending = list(
                    _relative_target_components(
                        nested_relative, nested_target, display
                    )
                ) + pending
                os.close(descriptor)
                descriptor = os.dup(root_fd)
                resolved.clear()
                continue
            if pending:
                if not stat.S_ISDIR(metadata.st_mode):
                    raise ValueError(
                        f"snapshot symlink target is unavailable: {display}"
                    )
                child = _open_child_directory_at(
                    descriptor, component, metadata, display=display
                )
                os.close(descriptor)
                descriptor = child
                resolved.append(component)
            elif not (
                stat.S_ISDIR(metadata.st_mode) or stat.S_ISREG(metadata.st_mode)
            ):
                raise ValueError(
                    f"snapshot symlink target has an unsupported type: {display}"
                )
    except (FileNotFoundError, NotADirectoryError) as error:
        raise ValueError(
            f"snapshot symlink target is unavailable: {display}"
        ) from error
    finally:
        os.close(descriptor)


def _safe_symlink_target_at(
    root_fd: int,
    parent_fd: int,
    name: str,
    before: os.stat_result,
    relative: str,
    display: Path | str,
) -> str:
    target = _read_symlink_stable_at(parent_fd, name, before, display)
    _internal_symlink_target(relative, target, display)
    _verify_symlink_target_fd(root_fd, relative, target, display)
    return target


def _safe_symlink_target(path: Path, before: os.stat_result, root: Path) -> str:
    relative = str(path.relative_to(root))
    root_fd = _open_directory_anchored(root)
    parent_fd, name = _open_parent_anchored(path)
    try:
        return _safe_symlink_target_at(
            root_fd, parent_fd, name, before, relative, path
        )
    finally:
        os.close(parent_fd)
        os.close(root_fd)


def _read_symlink_stable(path: Path, before: os.stat_result) -> str:
    parent_fd, name = _open_parent_anchored(path)
    try:
        return _read_symlink_stable_at(parent_fd, name, before, path)
    finally:
        os.close(parent_fd)


def _path_still_names(path: Path, identity: tuple[int, int]) -> bool:
    try:
        parent_fd, name = _open_parent_anchored(path)
    except (FileNotFoundError, NotADirectoryError, OSError, ValueError):
        return False
    try:
        try:
            metadata = _lstat_at(parent_fd, name)
        except FileNotFoundError:
            return False
        return _identity(metadata) == identity
    finally:
        os.close(parent_fd)


def _cleanup_name() -> str:
    return f".iroha-profile-cleanup-{secrets.token_hex(16)}"


def _rename_with_flags_at(
    parent_fd: int, source: str, destination: str, flags: int
) -> None:
    """Rename within one directory with platform-native atomic flags."""

    library = ctypes.CDLL(None, use_errno=True)
    if sys.platform == "darwin":
        rename = library.renameatx_np
        rename.argtypes = [
            ctypes.c_int,
            ctypes.c_char_p,
            ctypes.c_int,
            ctypes.c_char_p,
            ctypes.c_uint,
        ]
        rename.restype = ctypes.c_int
        result = rename(
            parent_fd,
            os.fsencode(source),
            parent_fd,
            os.fsencode(destination),
            flags,
        )
    elif sys.platform.startswith("linux") and hasattr(library, "renameat2"):
        rename = library.renameat2
        rename.argtypes = [
            ctypes.c_int,
            ctypes.c_char_p,
            ctypes.c_int,
            ctypes.c_char_p,
            ctypes.c_uint,
        ]
        rename.restype = ctypes.c_int
        result = rename(
            parent_fd,
            os.fsencode(source),
            parent_fd,
            os.fsencode(destination),
            flags,
        )
    else:
        raise OSError(
            errno.ENOTSUP,
            "atomic flagged rename is unavailable",
        )
    if result != 0:
        error_number = ctypes.get_errno()
        raise OSError(error_number, os.strerror(error_number), destination)


def _rename_noreplace_at(parent_fd: int, source: str, destination: str) -> None:
    """Rename within one directory without replacing the destination entry."""

    # RENAME_EXCL on Darwin and RENAME_NOREPLACE on Linux.
    _rename_with_flags_at(
        parent_fd,
        source,
        destination,
        0x00000004 if sys.platform == "darwin" else 1,
    )


def _rename_swap_at(parent_fd: int, left: str, right: str) -> None:
    """Atomically exchange two entries in one directory."""

    # RENAME_SWAP on Darwin and RENAME_EXCHANGE on Linux.
    _rename_with_flags_at(
        parent_fd,
        left,
        right,
        0x00000002 if sys.platform == "darwin" else 2,
    )


def _discard_quarantined_entry_at(
    parent_fd: int,
    quarantine: str,
    identity: tuple[int, int],
    *,
    directory: bool,
) -> None:
    """Delete an owned quarantine without a check-then-delete pathname race."""

    tombstone = _cleanup_name()
    flags = os.O_WRONLY | os.O_CREAT | os.O_EXCL | getattr(os, "O_CLOEXEC", 0)
    if hasattr(os, "O_NOFOLLOW"):
        flags |= os.O_NOFOLLOW
    descriptor = os.open(tombstone, flags, 0o600, dir_fd=parent_fd)
    os.close(descriptor)
    tombstone_identity = _identity(_lstat_at(parent_fd, tombstone))
    swapped = False
    try:
        _rename_swap_at(parent_fd, quarantine, tombstone)
        swapped = True
        moved = _lstat_at(parent_fd, tombstone)
        if _identity(moved) != identity:
            try:
                _rename_swap_at(parent_fd, quarantine, tombstone)
                swapped = False
            except OSError as rollback:
                raise ValueError(
                    "cleanup quarantine changed during atomic removal; "
                    f"foreign entry retained as {tombstone!r} and cleanup "
                    f"tombstone retained as {quarantine!r}"
                ) from rollback
            raise ValueError(
                "cleanup quarantine changed during atomic removal; "
                "foreign entry restored"
            )
        if directory:
            os.rmdir(tombstone, dir_fd=parent_fd)
        else:
            os.unlink(tombstone, dir_fd=parent_fd)
        swapped = False
        # The original quarantine name now names only our one-link tombstone.
        if _identity(_lstat_at(parent_fd, quarantine)) != tombstone_identity:
            raise ValueError("cleanup tombstone changed identity")
        os.unlink(quarantine, dir_fd=parent_fd)
    except BaseException:
        if not swapped:
            try:
                if _identity(_lstat_at(parent_fd, tombstone)) == tombstone_identity:
                    os.unlink(tombstone, dir_fd=parent_fd)
            except (FileNotFoundError, OSError):
                pass
        raise


def _remove_directory_contents_fd(descriptor: int) -> None:
    for name in _directory_names_fd(descriptor):
        metadata = _lstat_at(descriptor, name)
        _remove_owned_entry_at(descriptor, name, _identity(metadata))


def _remove_owned_entry_at(
    parent_fd: int,
    name: str,
    identity: tuple[int, int],
) -> bool:
    """Quarantine, verify, then remove only the named inode identity."""

    try:
        current = _lstat_at(parent_fd, name)
    except FileNotFoundError:
        return False
    if _identity(current) != identity:
        return False
    if stat.S_ISDIR(current.st_mode) and not stat.S_ISLNK(current.st_mode):
        quarantine = _cleanup_name()
        os.rename(
            name,
            quarantine,
            src_dir_fd=parent_fd,
            dst_dir_fd=parent_fd,
        )
        moved = _lstat_at(parent_fd, quarantine)
        if _identity(moved) != identity:
            try:
                _rename_noreplace_at(parent_fd, quarantine, name)
            except OSError as rollback:
                raise ValueError(
                    "cleanup directory changed while quarantined; replacement "
                    f"retained as {quarantine!r} because {name!r} could not be "
                    "restored without replacing another entry"
                ) from rollback
            restored = _lstat_at(parent_fd, name)
            if _identity(restored) != _identity(moved):
                raise ValueError("cleanup directory rollback changed identity")
            raise ValueError(
                "cleanup directory changed before quarantine; replacement restored"
            )
        child = _open_child_directory_at(
            parent_fd, quarantine, moved, display=quarantine
        )
        try:
            os.fchmod(child, 0o700)
            _remove_directory_contents_fd(child)
        finally:
            os.close(child)
        _discard_quarantined_entry_at(
            parent_fd, quarantine, identity, directory=True
        )
        return True

    guard = _cleanup_name()
    os.link(
        name,
        guard,
        src_dir_fd=parent_fd,
        dst_dir_fd=parent_fd,
        follow_symlinks=False,
    )
    linked = _lstat_at(parent_fd, guard)
    if _identity(linked) != identity:
        os.unlink(guard, dir_fd=parent_fd)
        return False
    try:
        original = _lstat_at(parent_fd, name)
    except FileNotFoundError:
        original = None
    if original is None or _identity(original) != identity:
        os.unlink(guard, dir_fd=parent_fd)
        return False
    quarantine = _cleanup_name()
    os.rename(
        name,
        quarantine,
        src_dir_fd=parent_fd,
        dst_dir_fd=parent_fd,
    )
    moved = _lstat_at(parent_fd, quarantine)
    if _identity(moved) != identity:
        try:
            _rename_noreplace_at(parent_fd, quarantine, name)
        except OSError as rollback:
            if _identity(_lstat_at(parent_fd, guard)) == identity:
                os.unlink(guard, dir_fd=parent_fd)
            raise ValueError(
                "cleanup file changed while quarantined; replacement retained "
                f"as {quarantine!r} because {name!r} could not be restored "
                "without replacing another entry"
            ) from rollback
        if _identity(_lstat_at(parent_fd, name)) != _identity(moved):
            raise ValueError("cleanup file rollback changed identity")
        if _identity(_lstat_at(parent_fd, guard)) == identity:
            os.unlink(guard, dir_fd=parent_fd)
        raise ValueError(
            "cleanup file changed before quarantine; replacement restored"
        )
    if _identity(_lstat_at(parent_fd, guard)) != identity:
        raise ValueError("cleanup file guard changed identity")
    os.unlink(guard, dir_fd=parent_fd)
    _discard_quarantined_entry_at(
        parent_fd, quarantine, identity, directory=False
    )
    return True


def _remove_owned_path(path: Path, identity: tuple[int, int]) -> bool:
    parent_fd, name = _open_parent_anchored(path)
    try:
        return _remove_owned_entry_at(parent_fd, name, identity)
    finally:
        os.close(parent_fd)


def _bounded_tree_fingerprint_fd(
    root_fd: int,
    root_display: Path,
    roots: Sequence[str] | None = None,
    *,
    reject_hardlinks: bool = False,
) -> TreeFingerprint:
    digest = hashlib.sha256()
    budget = {"records": 0, "files": 0, "bytes": 0}

    def add_record(record: dict[str, Any]) -> None:
        budget["records"] += 1
        if budget["records"] > _MAX_TREE_RECORDS:
            raise ValueError("snapshot input contains too many entries")
        digest.update(canonical_json_bytes(record))
        digest.update(b"\n")

    def visit(parent_fd: int, name: str, relative: str) -> None:
        _bounded_relative_path(relative)
        before = _lstat_at(parent_fd, name)
        display = root_display / relative
        if stat.S_ISDIR(before.st_mode) and not stat.S_ISLNK(before.st_mode):
            directory = _open_child_directory_at(
                parent_fd, name, before, display=display
            )
            try:
                names = _directory_names_fd(directory)
                add_record({"kind": "directory", "path": relative})
                for child_name in names:
                    visit(directory, child_name, f"{relative}/{child_name}")
                if (
                    not _stat_unchanged(before, os.fstat(directory))
                    or names != _directory_names_fd(directory)
                ):
                    raise ValueError(f"snapshot directory changed while read: {display}")
            finally:
                os.close(directory)
            if not _stat_unchanged(before, _lstat_at(parent_fd, name)):
                raise ValueError(f"snapshot directory was replaced: {display}")
            return
        if stat.S_ISREG(before.st_mode):
            if reject_hardlinks and before.st_nlink != 1:
                raise ValueError(
                    f"snapshot input contains a hard-linked file: {display}"
                )
            payload_bytes, payload_sha256 = _hash_regular_stable_at(
                parent_fd, name, before, display
            )
            budget["files"] += 1
            budget["bytes"] += payload_bytes
            if budget["bytes"] > _MAX_TREE_TOTAL_BYTES:
                raise ValueError("snapshot input exceeds its total byte limit")
            add_record(
                {
                    "bytes": payload_bytes,
                    "executable": bool(before.st_mode & 0o111),
                    "kind": "file",
                    "path": relative,
                    "sha256": payload_sha256,
                }
            )
            return
        if stat.S_ISLNK(before.st_mode):
            add_record(
                {
                    "kind": "symlink",
                    "path": relative,
                    "target": _safe_symlink_target_at(
                        root_fd, parent_fd, name, before, relative, display
                    ),
                }
            )
            return
        raise ValueError(f"snapshot input contains a special file: {display}")

    selected = tuple(sorted(roots)) if roots is not None else _directory_names_fd(root_fd)
    for relative in selected:
        _bounded_relative_path(relative)
        parent_fd, name = _open_relative_parent_fd(root_fd, relative)
        try:
            try:
                _lstat_at(parent_fd, name)
            except FileNotFoundError:
                add_record({"kind": "missing", "path": relative})
            else:
                visit(parent_fd, name, relative)
        finally:
            os.close(parent_fd)
    return TreeFingerprint(
        sha256=digest.hexdigest(),
        records=budget["records"],
        files=budget["files"],
        bytes=budget["bytes"],
    )


def bounded_tree_fingerprint(
    root: Path,
    roots: Sequence[str] | None = None,
    *,
    expected_identity: tuple[int, int] | None = None,
    reject_hardlinks: bool = False,
) -> TreeFingerprint:
    """Hash a bounded tree without following symlinks or accepting special files."""

    root = root.absolute()
    descriptor = _open_directory_anchored(root)
    identity = _identity(os.fstat(descriptor))
    try:
        if expected_identity is not None and identity != expected_identity:
            raise ValueError(f"snapshot input root identity changed: {root}")
        result = _bounded_tree_fingerprint_fd(
            descriptor,
            root,
            roots,
            reject_hardlinks=reject_hardlinks,
        )
        if not _path_still_names(root, identity):
            raise ValueError(f"snapshot input root was replaced: {root}")
        return result
    finally:
        os.close(descriptor)


def cargo_cache_tree_fingerprint(
    root: Path,
    *,
    expected_identity: tuple[int, int] | None = None,
    reject_hardlinks: bool = False,
) -> TreeFingerprint:
    """Hash the portable reviewed ``git``/``registry`` Cargo cache tree."""

    root = root.absolute()
    root_fd = _open_directory_anchored(root)
    root_identity = _identity(os.fstat(root_fd))
    digest = hashlib.sha256()
    budget = {"records": 0, "files": 0, "bytes": 0}

    def add(record: dict[str, Any]) -> None:
        budget["records"] += 1
        if budget["records"] > _MAX_TREE_RECORDS:
            raise ValueError("authenticated Cargo cache contains too many entries")
        digest.update(canonical_json_bytes(record))
        digest.update(b"\n")

    def visit(parent_fd: int, name: str, relative: str) -> None:
        _bounded_relative_path(relative)
        if relative == "git/checkouts" or relative.startswith("git/checkouts/"):
            raise ValueError(
                "authenticated Cargo cache expanded source is forbidden: "
                f"{root / relative}"
            )
        if relative == "registry/src" or relative.startswith("registry/src/"):
            raise ValueError(
                "authenticated Cargo cache expanded source is forbidden: "
                f"{root / relative}"
            )
        before = _lstat_at(parent_fd, name)
        display = root / relative
        if stat.S_ISDIR(before.st_mode) and not stat.S_ISLNK(before.st_mode):
            directory = _open_child_directory_at(
                parent_fd, name, before, display=display
            )
            try:
                names = _directory_names_fd(directory)
                add({"kind": "directory", "path": relative})
                for child_name in names:
                    visit(directory, child_name, f"{relative}/{child_name}")
                if (
                    not _stat_unchanged(before, os.fstat(directory))
                    or names != _directory_names_fd(directory)
                ):
                    raise ValueError(
                        f"authenticated Cargo cache changed while read: {display}"
                    )
            finally:
                os.close(directory)
            if not _stat_unchanged(before, _lstat_at(parent_fd, name)):
                raise ValueError(
                    f"authenticated Cargo cache entry was replaced: {display}"
                )
            return
        if stat.S_ISREG(before.st_mode):
            if reject_hardlinks and before.st_nlink != 1:
                raise ValueError(
                    f"private Cargo cache contains a hard-linked file: {display}"
                )
            if before.st_mode & 0o111:
                raise ValueError(
                    f"authenticated Cargo cache contains an executable file: {display}"
                )
            payload_bytes, payload_sha256 = _hash_regular_stable_at(
                parent_fd, name, before, display
            )
            budget["files"] += 1
            budget["bytes"] += payload_bytes
            if budget["bytes"] > _MAX_TREE_TOTAL_BYTES:
                raise ValueError("authenticated Cargo cache exceeds its byte limit")
            add(
                {
                    "bytes": payload_bytes,
                    "executable": False,
                    "kind": "file",
                    "path": relative,
                    "sha256": payload_sha256,
                }
            )
            return
        raise ValueError(
            f"authenticated Cargo cache contains a link or special entry: {display}"
        )

    try:
        if expected_identity is not None and root_identity != expected_identity:
            raise ValueError("authenticated Cargo cache root identity changed")
        names = _directory_names_fd(root_fd)
        if names != ("git", "registry"):
            raise ValueError(
                "authenticated Cargo cache must contain exactly git/ and registry/"
            )
        for name in names:
            metadata = _lstat_at(root_fd, name)
            if not stat.S_ISDIR(metadata.st_mode) or stat.S_ISLNK(metadata.st_mode):
                raise ValueError(
                    "authenticated Cargo cache git/ and registry/ roots must be directories"
                )
        for name in names:
            visit(root_fd, name, name)
        if budget["files"] == 0 or budget["bytes"] == 0:
            raise ValueError("authenticated Cargo cache must contain non-empty files")
        if not _path_still_names(root, root_identity):
            raise ValueError("authenticated Cargo cache root was replaced")
        return TreeFingerprint(
            digest.hexdigest(),
            budget["records"],
            budget["files"],
            budget["bytes"],
        )
    finally:
        os.close(root_fd)


def copy_bounded_tree(
    source: Path,
    destination: Path,
    *,
    roots: Sequence[str] | None = None,
    expected_source_identity: tuple[int, int] | None = None,
    reject_source_hardlinks: bool = False,
) -> TreeFingerprint:
    """Create an inode-independent bounded tree copy and verify both endpoints."""

    source = source.absolute()
    destination = destination.absolute()
    if os.path.lexists(destination):
        raise ValueError(f"snapshot destination already exists: {destination}")
    if paths_overlap(source, destination):
        raise ValueError("snapshot source and destination must be disjoint")
    source_fd = _open_directory_anchored(source)
    source_identity = _identity(os.fstat(source_fd))
    if (
        expected_source_identity is not None
        and source_identity != expected_source_identity
    ):
        os.close(source_fd)
        raise ValueError(f"snapshot input root identity changed: {source}")
    try:
        before = _bounded_tree_fingerprint_fd(
            source_fd,
            source,
            roots,
            reject_hardlinks=reject_source_hardlinks,
        )
        destination_parent_fd, destination_name = _open_parent_anchored(destination)
    except BaseException:
        os.close(source_fd)
        raise
    try:
        filesystem = os.fstatvfs(destination_parent_fd)
    except BaseException:
        os.close(destination_parent_fd)
        os.close(source_fd)
        raise
    available = filesystem.f_bavail * filesystem.f_frsize
    if before.bytes + _MIN_FREE_BYTES_AFTER_COPY > available:
        os.close(destination_parent_fd)
        os.close(source_fd)
        raise ValueError("snapshot copy would exhaust filesystem free space")
    destination_identity: tuple[int, int] | None = None
    try:
        os.mkdir(destination_name, 0o700, dir_fd=destination_parent_fd)
        destination_metadata = _lstat_at(destination_parent_fd, destination_name)
        destination_identity = _identity(destination_metadata)
        destination_fd = _open_child_directory_at(
            destination_parent_fd,
            destination_name,
            destination_metadata,
            display=destination,
        )
    except BaseException:
        if destination_identity is not None:
            _remove_owned_entry_at(
                destination_parent_fd, destination_name, destination_identity
            )
        os.close(destination_parent_fd)
        os.close(source_fd)
        raise
    assert destination_identity is not None

    def copy_entry(
        source_parent_fd: int,
        destination_parent: int,
        name: str,
        relative: str,
    ) -> None:
        before_entry = _lstat_at(source_parent_fd, name)
        display = source / relative
        if stat.S_ISDIR(before_entry.st_mode) and not stat.S_ISLNK(
            before_entry.st_mode
        ):
            source_directory = _open_child_directory_at(
                source_parent_fd, name, before_entry, display=display
            )
            try:
                names = _directory_names_fd(source_directory)
                os.mkdir(name, 0o700, dir_fd=destination_parent)
                destination_entry_metadata = _lstat_at(destination_parent, name)
                destination_directory = _open_child_directory_at(
                    destination_parent,
                    name,
                    destination_entry_metadata,
                    display=destination / relative,
                )
                try:
                    for child_name in names:
                        copy_entry(
                            source_directory,
                            destination_directory,
                            child_name,
                            f"{relative}/{child_name}",
                        )
                finally:
                    os.close(destination_directory)
                if (
                    not _stat_unchanged(before_entry, os.fstat(source_directory))
                    or names != _directory_names_fd(source_directory)
                ):
                    raise ValueError(
                        f"snapshot directory changed while copied: {display}"
                    )
            finally:
                os.close(source_directory)
            if not _stat_unchanged(before_entry, _lstat_at(source_parent_fd, name)):
                raise ValueError(f"snapshot directory was replaced: {display}")
            return
        if stat.S_ISREG(before_entry.st_mode):
            if reject_source_hardlinks and before_entry.st_nlink != 1:
                raise ValueError(
                    f"snapshot input contains a hard-linked file: {display}"
                )
            payload = _read_regular_stable_at(
                source_parent_fd, name, before_entry, display
            )
            flags = os.O_WRONLY | os.O_CREAT | os.O_EXCL
            if hasattr(os, "O_NOFOLLOW"):
                flags |= os.O_NOFOLLOW
            descriptor = os.open(name, flags, 0o600, dir_fd=destination_parent)
            try:
                view = memoryview(payload)
                while view:
                    written = os.write(descriptor, view)
                    if written <= 0:
                        raise ValueError(
                            f"could not finish snapshot copy: {display}"
                        )
                    view = view[written:]
                os.fchmod(descriptor, 0o700 if before_entry.st_mode & 0o111 else 0o600)
                os.fsync(descriptor)
                copied = os.fstat(descriptor)
                if (
                    copied.st_nlink != 1
                    or copied.st_size != len(payload)
                    or (copied.st_dev, copied.st_ino)
                    == (before_entry.st_dev, before_entry.st_ino)
                ):
                    raise ValueError(
                        f"snapshot copy is not inode-independent: {destination / relative}"
                    )
            finally:
                os.close(descriptor)
            return
        if stat.S_ISLNK(before_entry.st_mode):
            target = _safe_symlink_target_at(
                source_fd,
                source_parent_fd,
                name,
                before_entry,
                relative,
                display,
            )
            os.symlink(target, name, dir_fd=destination_parent)
            return
        raise ValueError(f"snapshot input contains a special file: {display}")

    selected = tuple(sorted(roots)) if roots is not None else _directory_names_fd(source_fd)
    try:
        for relative in selected:
            _bounded_relative_path(relative)
            source_parent, source_name = _open_relative_parent_fd(source_fd, relative)
            destination_parent, destination_entry_name = _ensure_relative_parent_fd(
                destination_fd, relative
            )
            try:
                try:
                    _lstat_at(source_parent, source_name)
                except FileNotFoundError:
                    continue
                copy_entry(
                    source_parent,
                    destination_parent,
                    source_name,
                    relative,
                )
                if source_name != destination_entry_name:
                    raise AssertionError("snapshot copy entry names diverged")
            finally:
                os.close(source_parent)
                os.close(destination_parent)
        after = _bounded_tree_fingerprint_fd(
            source_fd,
            source,
            roots,
            reject_hardlinks=reject_source_hardlinks,
        )
        copied = _bounded_tree_fingerprint_fd(
            destination_fd,
            destination,
            roots,
            reject_hardlinks=True,
        )
        if before != after:
            raise ValueError("snapshot input changed while it was copied")
        if before != copied:
            raise ValueError("snapshot copy does not match its input")
        if not _path_still_names(source, source_identity):
            raise ValueError("snapshot input root changed while it was copied")
        if (
            _identity(_lstat_at(destination_parent_fd, destination_name))
            != destination_identity
        ):
            raise ValueError("snapshot destination was replaced while copied")
        return before
    except BaseException:
        _remove_owned_entry_at(
            destination_parent_fd, destination_name, destination_identity
        )
        raise
    finally:
        os.close(destination_fd)
        os.close(destination_parent_fd)
        os.close(source_fd)


def tree_fingerprint_json(value: TreeFingerprint) -> dict[str, Any]:
    return {
        "bytes": value.bytes,
        "files": value.files,
        "records": value.records,
        "sha256": value.sha256,
    }


def report_paths(out: Path) -> tuple[Path, Path, Path]:
    """Return the report and its two adjacent transcript paths."""

    return (
        out,
        out.with_suffix(out.suffix + ".jsonl"),
        out.with_suffix(out.suffix + ".stderr.log"),
    )


def private_state_path(out: Path) -> Path:
    """Return the invocation-private HOME/tmp root adjacent to one report."""

    return out.with_suffix(out.suffix + ".state")


def validate_private_roots(
    root: Path,
    target_dir: Path,
    out: Path,
    cargo_home: Path,
    rustup_home: Path,
    *,
    control_root: Path | None = None,
) -> tuple[Path, Path]:
    """Validate explicit canonical cache/toolchain roots outside all outputs."""

    validated = []
    control_root = root if control_root is None else control_root
    forbidden = (
        root,
        control_root,
        target_dir,
        private_state_path(out),
        *report_paths(out),
    )
    for label, path in (("--cargo-home", cargo_home), ("--rustup-home", rustup_home)):
        if not path.is_absolute() or path != path.resolve():
            raise ValueError(f"{label} must be an absolute canonical path")
        if not path.is_dir() or path.is_symlink():
            raise ValueError(f"{label} must be a non-symlink directory")
        metadata = path.stat()
        if stat.S_IMODE(metadata.st_mode) & 0o077:
            raise ValueError(f"{label} must be caller-private (mode 0700)")
        if hasattr(os, "geteuid") and metadata.st_uid != os.geteuid():
            raise ValueError(f"{label} must be owned by the current user")
        if any(paths_overlap(path, other) for other in forbidden):
            raise ValueError(f"{label} must be external and disjoint")
        validated.append(path)
    if paths_overlap(*validated):
        raise ValueError("--cargo-home and --rustup-home must be disjoint")
    return validated[0], validated[1]


RUSTUP_MANAGED_TOOLS = frozenset(
    {
        "cargo",
        "cargo-clippy",
        "cargo-fmt",
        "clippy-driver",
        "rustc",
        "rustdoc",
        "rustfmt",
    }
)


def resolve_tool(
    name: str,
    root: Path,
    search_path: str,
    environment: dict[str, str],
    forbidden_roots: Sequence[Path] = (),
) -> dict[str, str]:
    """Resolve and hash the actual executable used for one tool command."""

    found = shutil.which(name, path=search_path)
    if found is None:
        raise ValueError(f"required tool is not executable on PATH: {name}")
    discovered = Path(found).absolute()
    launcher = discovered.resolve(strict=True)
    launcher_metadata = launcher.stat()
    if (
        not stat.S_ISREG(launcher_metadata.st_mode)
        or not os.access(launcher, os.X_OK)
        or resolve_inside(launcher, root)
        or any(resolve_inside(launcher, path) for path in forbidden_roots)
    ):
        raise ValueError(f"{name} launcher must be an external regular executable")
    launcher_sha256 = _hash_regular_stable(launcher, launcher_metadata)[1]
    executable = launcher
    if name in RUSTUP_MANAGED_TOOLS and _is_rustup_proxy(
        discovered, launcher, search_path, launcher_sha256
    ):
        try:
            safe_cwd = Path(environment["HOME"]).resolve(strict=True)
        except (KeyError, OSError) as error:
            raise ValueError(
                "tool identity resolution requires a private HOME"
            ) from error
        if not safe_cwd.is_dir() or resolve_inside(safe_cwd, root):
            raise ValueError("tool identity HOME must be an external directory")
        toolchain = environment.get("RUSTUP_TOOLCHAIN")
        if not toolchain:
            raise ValueError("rustup-managed tool resolution requires RUSTUP_TOOLCHAIN")
        selected = subprocess.check_output(
            [str(launcher), "which", "--toolchain", toolchain, name],
            cwd=safe_cwd,
            env=environment,
            text=True,
        ).strip()
        if not selected:
            raise ValueError(f"rustup returned an empty executable path for {name}")
        selected_path = Path(selected)
        if not selected_path.is_absolute():
            raise ValueError(f"rustup returned a non-absolute path for {name}")
        executable = selected_path.resolve(strict=True)
    metadata = executable.stat()
    if (
        not stat.S_ISREG(metadata.st_mode)
        or not os.access(executable, os.X_OK)
        or resolve_inside(executable, root)
        or any(resolve_inside(executable, path) for path in forbidden_roots)
    ):
        raise ValueError(f"{name} must resolve to an external regular executable")
    return {
        "discovered_path": str(discovered),
        "launcher_path": str(launcher),
        "launcher_sha256": launcher_sha256,
        "resolved_path": str(executable),
        "sha256": _hash_regular_stable(executable, metadata)[1],
    }


def _copy_executable(
    source: Path,
    destination: Path,
    destination_parent_fd: int | None = None,
) -> tuple[str, os.stat_result]:
    """Copy one stable executable to a private, inode-independent path."""

    source_parent_fd, source_name = _open_parent_anchored(source)
    try:
        before = _lstat_at(source_parent_fd, source_name)
        if not stat.S_ISREG(before.st_mode) or not os.access(
            source_name,
            os.X_OK,
            dir_fd=source_parent_fd,
            follow_symlinks=False,
        ):
            raise ValueError(
                f"tool launcher is not an executable regular file: {source}"
            )
        payload = _read_regular_stable_at(
            source_parent_fd, source_name, before, source
        )
    finally:
        os.close(source_parent_fd)
    digest = sha256_bytes(payload)
    owns_parent_fd = destination_parent_fd is None
    if destination_parent_fd is None:
        destination_parent_fd, destination_name = _open_parent_anchored(destination)
    else:
        destination_name = destination.name
    assert destination_parent_fd is not None
    try:
        copied = _lstat_at(destination_parent_fd, destination_name)
    except FileNotFoundError:
        copied = None
    if copied is not None:
        if (
            not stat.S_ISREG(copied.st_mode)
            or not os.access(
                destination_name,
                os.X_OK,
                dir_fd=destination_parent_fd,
                follow_symlinks=False,
            )
            or sha256_bytes(
                _read_regular_stable_at(
                    destination_parent_fd,
                    destination_name,
                    copied,
                    destination,
                )
            )
            != digest
        ):
            if owns_parent_fd:
                os.close(destination_parent_fd)
            raise ValueError(f"private tool path conflicts: {destination}")
        if owns_parent_fd:
            os.close(destination_parent_fd)
        return digest, copied
    try:
        descriptor = os.open(
            destination_name,
            os.O_WRONLY
            | os.O_CREAT
            | os.O_EXCL
            | getattr(os, "O_CLOEXEC", 0)
            | getattr(os, "O_NOFOLLOW", 0),
            0o700,
            dir_fd=destination_parent_fd,
        )
    except BaseException:
        if owns_parent_fd:
            os.close(destination_parent_fd)
        raise
    try:
        view = memoryview(payload)
        while view:
            written = os.write(descriptor, view)
            if written <= 0:
                raise ValueError(f"could not finish copying tool: {source}")
            view = view[written:]
        os.fchmod(descriptor, 0o700)
        os.fsync(descriptor)
        copied = os.fstat(descriptor)
        if (
            copied.st_nlink != 1
            or (copied.st_dev, copied.st_ino) == (before.st_dev, before.st_ino)
        ):
            raise ValueError(
                f"private tool copy is not inode-independent: {destination}"
            )
    finally:
        os.close(descriptor)
        if owns_parent_fd:
            os.close(destination_parent_fd)
    return digest, copied


def _is_rustup_proxy(
    discovered: Path, launcher: Path, search_path: str, launcher_sha256: str
) -> bool:
    if launcher.name.startswith("rustup"):
        return True
    rustup_found = shutil.which("rustup", path=search_path)
    if rustup_found is None:
        return False
    rustup = Path(rustup_found).resolve(strict=True)
    metadata = rustup.stat()
    launcher_metadata = launcher.stat()
    if (metadata.st_dev, metadata.st_ino) == (
        launcher_metadata.st_dev,
        launcher_metadata.st_ino,
    ):
        return True
    return stat.S_ISREG(metadata.st_mode) and sha256_bytes(
        _read_regular_stable(rustup, metadata)
    ) == launcher_sha256


def _copy_private_tool(
    state: PrivateState, source: Path, name: str
) -> tuple[str, os.stat_result]:
    tools_metadata = _lstat_at(state.root_fd, "tools")
    tools_fd = _open_child_directory_at(
        state.root_fd, "tools", tools_metadata, display=state.tools
    )
    try:
        return _copy_executable(source, state.tools / name, tools_fd)
    finally:
        os.close(tools_fd)


def resolve_isolated_tool(
    name: str,
    root: Path,
    search_path: str,
    environment: dict[str, str],
    state: PrivateState,
    caller_rustup_home: Path,
    safe_cwd: Path,
    forbidden_roots: Sequence[Path] = (),
) -> dict[str, str]:
    """Resolve a tool, then invoke only an inode-independent private copy."""

    found = shutil.which(name, path=search_path)
    if found is None:
        raise ValueError(f"required tool is not executable on PATH: {name}")
    discovered = Path(found).absolute()
    launcher = discovered.resolve(strict=True)
    if (
        resolve_inside(launcher, root)
        or any(resolve_inside(launcher, path) for path in forbidden_roots)
    ):
        raise ValueError(f"{name} launcher must be external to profile inputs/outputs")
    launcher_sha256 = sha256_bytes(_read_regular_stable(launcher, launcher.lstat()))

    if name == "git":
        invoked = state.tools / "git"
        _copy_private_tool(state, launcher, "git")
        original_resolved = launcher
    elif name in ("cargo", "rustc"):
        try:
            relative = launcher.relative_to(caller_rustup_home)
        except ValueError:
            relative = None
        if relative is not None:
            invoked = (state.rustup_home / relative).resolve(strict=True)
            original_resolved = launcher
        elif _is_rustup_proxy(discovered, launcher, search_path, launcher_sha256):
            private_rustup = state.tools / "rustup"
            _copy_private_tool(state, launcher, "rustup")
            selected = subprocess.check_output(
                [str(private_rustup), "which", name],
                cwd=safe_cwd,
                env=environment,
                text=True,
            ).strip()
            if not selected:
                raise ValueError(f"rustup returned an empty executable path for {name}")
            selected_path = Path(selected)
            if not selected_path.is_absolute():
                raise ValueError(f"rustup returned a non-absolute path for {name}")
            invoked = selected_path.resolve(strict=True)
            relative = invoked.relative_to(state.rustup_home)
            original_resolved = (caller_rustup_home / relative).resolve(strict=True)
        else:
            raise ValueError(
                f"{name} must be selected by rustup or reside inside --rustup-home"
            )
        if not resolve_inside(invoked, state.rustup_home):
            raise ValueError(f"{name} escaped the private Rustup snapshot")
    else:
        raise ValueError(f"unsupported profile tool: {name}")

    metadata = invoked.stat()
    if not stat.S_ISREG(metadata.st_mode) or not os.access(invoked, os.X_OK):
        raise ValueError(f"private {name} is not an executable regular file")
    original_metadata = original_resolved.stat()
    if (
        not stat.S_ISREG(original_metadata.st_mode)
        or not os.access(original_resolved, os.X_OK)
    ):
        raise ValueError(f"resolved {name} is not an executable regular file")
    digest = sha256_bytes(_read_regular_stable(invoked, invoked.lstat()))
    if sha256_bytes(
        _read_regular_stable(original_resolved, original_metadata)
    ) != digest:
        raise ValueError(f"private {name} copy does not match its resolved input")
    return {
        "discovered_path": str(discovered),
        "launcher_path": str(launcher),
        "launcher_sha256": launcher_sha256,
        "resolved_path": str(original_resolved),
        "invoked_path": str(invoked),
        "sha256": digest,
    }


def verify_isolated_tool(
    name: str,
    identity: dict[str, str],
    search_path: str,
) -> None:
    """Fail if PATH selection, caller launcher, or private executable changed."""

    found = shutil.which(name, path=search_path)
    if found is None or str(Path(found).absolute()) != identity["discovered_path"]:
        raise ValueError(f"{name} PATH resolution changed during profiling")
    launcher = Path(found).resolve(strict=True)
    if (
        str(launcher) != identity["launcher_path"]
        or sha256_bytes(_read_regular_stable(launcher, launcher.lstat()))
        != identity["launcher_sha256"]
    ):
        raise ValueError(f"{name} launcher changed during profiling")
    resolved = Path(identity["resolved_path"])
    if sha256_bytes(
        _read_regular_stable(resolved, resolved.lstat())
    ) != identity["sha256"]:
        raise ValueError(f"resolved {name} executable changed during profiling")
    invoked = Path(identity.get("invoked_path", identity["resolved_path"]))
    if (
        sha256_bytes(_read_regular_stable(invoked, invoked.lstat()))
        != identity["sha256"]
    ):
        raise ValueError(f"private {name} executable changed during profiling")


def public_tool_identity(identity: dict[str, str]) -> dict[str, str]:
    """Remove invocation-private paths from stable report input identity."""

    return {key: value for key, value in identity.items() if key != "invoked_path"}


def tool_invocation_path(identity: dict[str, str]) -> str:
    return identity.get("invoked_path", identity["resolved_path"])


def expose_private_tools(
    state: PrivateState,
    tools: dict[str, dict[str, str]],
    environment: dict[str, str],
) -> None:
    """Prepend private Cargo/rustc/Git selections for nested child lookups."""

    tools_metadata = _lstat_at(state.root_fd, "tools")
    tools_fd = _open_child_directory_at(
        state.root_fd, "tools", tools_metadata, display=state.tools
    )
    try:
        for name, identity in tools.items():
            link = state.tools / name
            target = os.path.relpath(tool_invocation_path(identity), state.tools)
            try:
                existing = _lstat_at(tools_fd, name)
            except FileNotFoundError:
                os.symlink(target, name, dir_fd=tools_fd)
                continue
            if stat.S_ISLNK(existing.st_mode):
                if os.readlink(name, dir_fd=tools_fd) != target:
                    raise ValueError(f"private tool alias conflicts: {link}")
            elif Path(tool_invocation_path(identity)) != link:
                raise ValueError(f"private tool alias conflicts: {link}")
    finally:
        os.close(tools_fd)
    environment["PATH"] = str(state.tools) + os.pathsep + environment["PATH"]


def create_private_state(path: Path) -> PrivateState:
    """Create an absent invocation-private input and process-state root."""

    path = path.absolute()
    parent_fd, name = _open_parent_anchored(path)
    root_fd: int | None = None
    identity: tuple[int, int] | None = None
    try:
        os.mkdir(name, 0o700, dir_fd=parent_fd)
        metadata = _lstat_at(parent_fd, name)
        identity = _identity(metadata)
        root_fd = _open_child_directory_at(
            parent_fd, name, metadata, display=path
        )
        opened = os.fstat(root_fd)
        if (
            hasattr(os, "geteuid")
            and opened.st_uid != os.geteuid()
            or stat.S_IMODE(opened.st_mode) != 0o700
        ):
            raise ValueError("invocation-private state root is unsafe")
        for child_name in ("home", "tmp", "tools"):
            os.mkdir(child_name, 0o700, dir_fd=root_fd)
            child = _lstat_at(root_fd, child_name)
            if not stat.S_ISDIR(child.st_mode) or stat.S_ISLNK(child.st_mode):
                raise ValueError("invocation-private state child is unsafe")
        return PrivateState(
            root=path,
            identity=identity,
            parent_fd=parent_fd,
            root_fd=root_fd,
            name=name,
            home=path / "home",
            temporary=path / "tmp",
            tools=path / "tools",
            source=path / "source",
            cargo_home=path / "cargo-home",
            rustup_home=path / "rustup-home",
        )
    except BaseException:
        if root_fd is not None:
            os.close(root_fd)
        if identity is not None:
            _remove_owned_entry_at(parent_fd, name, identity)
        os.close(parent_fd)
        raise


def remove_private_state(state: PrivateState) -> None:
    """Remove state through its held descriptor and inode-bound parent entry."""

    if state.closed:
        return
    cleanup_error: Exception | None = None
    try:
        if _identity(os.fstat(state.root_fd)) != state.identity:
            raise ValueError("private state descriptor identity changed")
        os.fchmod(state.root_fd, 0o700)
        _remove_directory_contents_fd(state.root_fd)
        if not _remove_owned_entry_at(
            state.parent_fd, state.name, state.identity
        ):
            raise ValueError(
                "private state root was replaced; owned contents were cleaned "
                "without deleting the replacement"
            )
    except Exception as error:
        cleanup_error = error
    finally:
        os.close(state.root_fd)
        os.close(state.parent_fd)
        state.closed = True
    if cleanup_error is not None:
        raise cleanup_error


def base_environment(
    root: Path,
    cargo_home: Path,
    rustup_home: Path,
    state_dir: Path,
) -> dict[str, str]:
    """Return the closed environment used to resolve and run profile tools."""

    root = root.resolve()
    allowed = _HOST_ENV_KEYS + PROFILE_ENV_KEYS
    environment = {
        key: os.environ[key]
        for key in allowed
        if key in os.environ and os.environ[key]
    }
    environment.setdefault("PATH", os.defpath)
    for entry in environment["PATH"].split(os.pathsep):
        if not entry or not Path(entry).is_absolute():
            raise ValueError("PATH entries must be absolute and non-empty")
        if resolve_inside(Path(entry), root):
            raise ValueError("PATH must not select tools from the repository")
    environment.update(
        {
            "CARGO_HOME": str(cargo_home),
            "CARGO_NET_OFFLINE": "true",
            "CARGO_TERM_COLOR": "never",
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
            "GIT_OPTIONAL_LOCKS": "0",
            "GIT_PAGER": "",
            "GIT_TERMINAL_PROMPT": "0",
            "HOME": str(state_dir / "home"),
            "LANG": "C",
            "LC_ALL": "C",
            "RUSTUP_HOME": str(rustup_home),
            "TEMP": str(state_dir / "tmp"),
            "TMP": str(state_dir / "tmp"),
            "TMPDIR": str(state_dir / "tmp"),
        }
    )
    return environment


def validate_search_path_disjoint(
    search_path: str, forbidden_roots: Sequence[Path]
) -> None:
    """Keep caller input/cache roots out of the PATH disclosed to Cargo."""

    for entry in search_path.split(os.pathsep):
        directory = Path(entry).resolve()
        if any(paths_overlap(directory, root) for root in forbidden_roots):
            raise ValueError("PATH entries must be disjoint from caller input roots")


def minimal_environment(
    root: Path,
    source_root: Path,
    target_dir: Path,
    jobs: int | None,
    cargo_home: Path,
    rustup_home: Path,
    state_dir: Path,
    rustc: Path,
    sealed_revision: str,
) -> dict[str, str]:
    """Return the closed, source-safe environment used for one Cargo profile."""

    environment = base_environment(root, cargo_home, rustup_home, state_dir)
    if jobs is not None:
        environment["CARGO_BUILD_JOBS"] = str(jobs)
    environment["CARGO_TARGET_DIR"] = str(target_dir)
    environment["GIT_CEILING_DIRECTORIES"] = str(source_root.parent)
    environment["IROHA_GIT_COMMIT_HASH"] = sealed_revision
    environment["RUSTC"] = str(rustc)
    environment["VERGEN_GIT_SHA"] = sealed_revision
    return environment


def validate_paths(
    root: Path,
    target_dir: Path,
    out: Path,
    reuse_target: bool,
    *,
    control_root: Path | None = None,
) -> None:
    """Validate that profiling outputs cannot perturb repository inputs."""
    unresolved_outputs = (
        *report_paths(out.absolute()),
        private_state_path(out.absolute()),
    )
    root = root.resolve()
    control_root = root if control_root is None else control_root
    control_root = control_root.resolve()
    target_dir = target_dir.resolve()
    out = out.resolve()
    outputs = (*report_paths(out), private_state_path(out))
    if not (root / "Cargo.toml").is_file():
        raise ValueError(f"repository root has no Cargo.toml: {root}")
    if not (control_root / "Cargo.toml").is_file():
        raise ValueError(
            f"control repository root has no Cargo.toml: {control_root}"
        )
    if root != control_root and paths_overlap(root, control_root):
        raise ValueError("--root and --control-root must be equal or disjoint")
    if paths_overlap(target_dir, root) or paths_overlap(target_dir, control_root):
        raise ValueError("--target-dir must be outside both repository roots")
    if target_dir == Path(target_dir.anchor):
        raise ValueError("--target-dir must not be a filesystem root")
    for output in outputs:
        if resolve_inside(output, root) or resolve_inside(output, control_root):
            raise ValueError(
                "--out must be outside both repositories together with its logs"
            )
        if paths_overlap(output, target_dir):
            raise ValueError("--out and its logs must be outside --target-dir")
    for output in unresolved_outputs:
        if os.path.lexists(output):
            raise ValueError(f"profiling output already exists: {output}")
    if target_dir.exists() and not target_dir.is_dir():
        raise ValueError("--target-dir exists and is not a directory")
    if target_dir.exists() and not reuse_target:
        try:
            next(target_dir.iterdir())
        except StopIteration:
            pass
        else:
            raise ValueError(
                "--target-dir is non-empty; pass --reuse-target for a warm profile"
            )


def validate_writable_tree(path: Path, *, label: str) -> TreeFingerprint:
    """Fingerprint a writable output/input tree and reject write-through links."""

    try:
        return bounded_tree_fingerprint(path, reject_hardlinks=True)
    except ValueError as error:
        if "hard-linked file" in str(error):
            raise ValueError(f"{label} must not contain hard-linked files") from error
        raise


def _closed_git_command(git: str, root: Path) -> list[str]:
    """Return the fixed prefix for read-only, configuration-closed Git reads."""

    return [
        git,
        "--no-pager",
        "--no-optional-locks",
        "-c",
        "core.fsmonitor=false",
        "-c",
        f"core.hooksPath={os.devnull}",
        "-c",
        "core.untrackedCache=false",
        "-c",
        f"core.excludesFile={os.devnull}",
        "-C",
        str(root),
    ]


@contextmanager
def _bounded_git_records(
    command: Sequence[str], cwd: Path, environment: dict[str, str]
) -> Iterator[Iterable[bytes]]:
    """Yield bounded NUL-delimited Git output and reap the owned child."""

    process = subprocess.Popen(
        command, cwd=cwd, env=environment, stdout=subprocess.PIPE
    )
    assert process.stdout is not None
    maximum = _MAX_TREE_PATH_BYTES + 128

    def records() -> Iterable[bytes]:
        tail = b""
        count = 0
        while chunk := process.stdout.read(64 * 1024):
            items = (tail + chunk).split(b"\0")
            tail = items.pop()
            for record in items:
                if not record or len(record) > maximum:
                    raise ValueError("Git inventory contains an invalid record")
                count += 1
                if count > _MAX_TREE_RECORDS:
                    raise ValueError("Git inventory exceeds its record limit")
                yield record
            if len(tail) > maximum:
                raise ValueError("Git inventory contains an over-limit record")
        if tail:
            raise ValueError("Git inventory ends with an unterminated record")
        returncode = process.wait()
        if returncode:
            raise subprocess.CalledProcessError(returncode, command)

    iterator = records()
    try:
        yield iterator
    finally:
        try:
            iterator.close()
            process.stdout.close()
        finally:
            if process.poll() is None:
                try:
                    process.kill()
                except ProcessLookupError:
                    pass
            process.wait()


def validate_git_worktree(
    root: Path, environment: dict[str, str], git: str, safe_cwd: Path
) -> None:
    """Require Git's configured worktree to be exactly the caller source root."""

    top_level = command_output(
        [*_closed_git_command(git, root), "rev-parse", "--show-toplevel"],
        safe_cwd,
        environment,
    )
    if Path(top_level).resolve(strict=True) != root.resolve(strict=True):
        raise ValueError("Git worktree does not match the repository root")


def tracked_and_untracked_paths(
    root: Path,
    environment: dict[str, str],
    git: str,
    safe_cwd: Path,
) -> list[str]:
    """List tracked and non-ignored untracked repository paths."""
    command = [
        *_closed_git_command(git, root),
        "ls-files",
        "-z",
        "--cached",
        "--others",
        "--exclude-standard",
    ]
    with _bounded_git_records(command, safe_cwd, environment) as records:
        paths = sorted(
            entry.decode("utf-8", "surrogateescape") for entry in records
        )
    for relative in paths:
        _bounded_relative_path(relative)
    return paths


def _git_tree_entries(
    root: Path,
    environment: dict[str, str],
    git: str,
    safe_cwd: Path,
    expected_commit: str,
) -> tuple[str, dict[str, tuple[str, str]]]:
    """Return the claimed commit's exact blob modes and object identities."""

    object_format = command_output(
        [*_closed_git_command(git, root), "rev-parse", "--show-object-format"],
        safe_cwd,
        environment,
    )
    oid_length = {"sha1": 40, "sha256": 64}.get(object_format)
    if oid_length is None:
        raise ValueError(f"unsupported Git object format: {object_format}")
    command = [
        *_closed_git_command(git, root),
        "ls-tree",
        "-r",
        "-z",
        "--full-tree",
        expected_commit,
    ]
    entries: dict[str, tuple[str, str]] = {}
    with _bounded_git_records(command, safe_cwd, environment) as records:
        for record in records:
            header, separator, encoded_path = record.partition(b"\t")
            fields = header.split(b" ")
            if separator != b"\t" or len(fields) != 3:
                raise ValueError("claimed commit has a malformed Git tree entry")
            encoded_mode, kind, encoded_oid = fields
            if (
                (kind == b"blob" and encoded_mode in (b"100644", b"100755", b"120000"))
                or (kind == b"commit" and encoded_mode == b"160000")
            ) is False:
                raise ValueError("claimed commit contains an unsupported entry")
            if len(encoded_oid) != oid_length or re.fullmatch(b"[0-9a-f]+", encoded_oid) is None:
                raise ValueError("claimed commit has a malformed Git object identity")
            relative = encoded_path.decode("utf-8", "surrogateescape")
            _bounded_relative_path(relative)
            if relative in entries:
                raise ValueError("claimed commit repeats a source path")
            entries[relative] = (encoded_mode.decode("ascii"), encoded_oid.decode("ascii"))
    return object_format, entries


def _index_entries(
    root: Path,
    environment: dict[str, str],
    git: str,
    safe_cwd: Path,
    oid_length: int,
) -> dict[str, tuple[str, str]]:
    """Return exact stage-zero index entries without consulting clean filters."""

    command = [*_closed_git_command(git, root), "ls-files", "--stage", "-z"]
    entries: dict[str, tuple[str, str]] = {}
    with _bounded_git_records(command, safe_cwd, environment) as records:
        for record in records:
            header, separator, encoded_path = record.partition(b"\t")
            fields = header.split(b" ")
            if separator != b"\t" or len(fields) != 3 or fields[2] != b"0":
                raise ValueError("source index contains an unmerged or malformed entry")
            encoded_mode, encoded_oid, _stage = fields
            if (
                encoded_mode not in (b"100644", b"100755", b"120000", b"160000")
                or len(encoded_oid) != oid_length
                or re.fullmatch(b"[0-9a-f]+", encoded_oid) is None
            ):
                raise ValueError("source index contains an unsupported entry")
            relative = encoded_path.decode("utf-8", "surrogateescape")
            _bounded_relative_path(relative)
            if relative in entries:
                raise ValueError("source index repeats a path")
            entries[relative] = (encoded_mode.decode("ascii"), encoded_oid.decode("ascii"))
    return entries


def gitlinks_at_commit(
    root: Path,
    environment: dict[str, str],
    git: str,
    safe_cwd: Path,
    expected_commit: str,
) -> dict[str, str]:
    """Return inert gitlink paths bound to their claimed commit object IDs."""

    _object_format, entries = _git_tree_entries(
        root, environment, git, safe_cwd, expected_commit
    )
    return {
        relative: oid
        for relative, (mode, oid) in entries.items()
        if mode == "160000"
    }


def _require_commit_worktree_bytes(
    root: Path,
    paths: Sequence[str],
    object_format: str,
    entries: dict[str, tuple[str, str]],
) -> None:
    """Hash actual tracked bytes and modes against the claimed commit tree."""

    expected_paths = sorted(entries)
    if list(paths) != expected_paths:
        raise ValueError(
            "source must be exactly clean at the claimed commit; non-ignored "
            "untracked or missing tracked bytes are present"
        )
    root_fd = _open_directory_anchored(root)
    root_identity = _identity(os.fstat(root_fd))
    try:
        for relative in paths:
            mode, expected_oid = entries[relative]
            try:
                parent_fd, name = _open_relative_parent_fd(root_fd, relative)
            except (FileNotFoundError, NotADirectoryError) as error:
                if mode == "160000":
                    continue
                raise ValueError(
                    "source must be exactly clean at the claimed commit; "
                    f"tracked path is missing: {relative}"
                ) from error
            try:
                try:
                    metadata = _lstat_at(parent_fd, name)
                except FileNotFoundError:
                    if mode == "160000":
                        continue
                    raise ValueError(
                        "source must be exactly clean at the claimed commit; "
                        f"tracked path is missing: {relative}"
                    )
                if mode == "160000":
                    if not stat.S_ISDIR(metadata.st_mode) or stat.S_ISLNK(metadata.st_mode):
                        raise ValueError(
                            f"tracked gitlink type differs from claimed commit: {relative}"
                        )
                    directory = _open_child_directory_at(
                        parent_fd, name, metadata, display=root / relative
                    )
                    try:
                        with os.scandir(directory) as children:
                            if next(children, None) is not None:
                                raise ValueError(
                                    "tracked gitlink checkout must be inert and empty: "
                                    f"{relative}"
                                )
                    finally:
                        os.close(directory)
                    continue
                if mode == "120000":
                    if not stat.S_ISLNK(metadata.st_mode):
                        raise ValueError(
                            f"tracked source type differs from claimed commit: {relative}"
                        )
                    payload = os.fsencode(
                        _read_symlink_stable_at(
                            parent_fd, name, metadata, root / relative
                        )
                    )
                    observed_oid = hashlib.new(
                        object_format,
                        f"blob {len(payload)}\0".encode("ascii") + payload,
                    ).hexdigest()
                else:
                    if not stat.S_ISREG(metadata.st_mode):
                        raise ValueError(
                            f"tracked source type differs from claimed commit: {relative}"
                        )
                    executable = bool(metadata.st_mode & 0o111)
                    if executable != (mode == "100755"):
                        raise ValueError(
                            f"tracked source mode differs from claimed commit: {relative}"
                        )
                    _size, observed_oid = _hash_regular_stable_at(
                        parent_fd,
                        name,
                        metadata,
                        root / relative,
                        algorithm=object_format,
                        prefix=f"blob {metadata.st_size}\0".encode("ascii"),
                    )
            finally:
                os.close(parent_fd)
            if observed_oid != expected_oid:
                raise ValueError(
                    "source must be exactly clean at the claimed commit; "
                    f"tracked bytes differ: {relative}"
                )
        if not _path_still_names(root, root_identity):
            raise ValueError("repository source root changed during commit verification")
    finally:
        os.close(root_fd)


def require_clean_source_at_commit(
    root: Path,
    environment: dict[str, str],
    git: str,
    safe_cwd: Path,
    expected_commit: str,
) -> list[str]:
    """Require exact HEAD bytes with no tracked or non-ignored untracked drift."""

    revision = closed_git_revision(root, environment, git, safe_cwd)
    if revision != expected_commit:
        raise ValueError(
            f"source commit mismatch: expected {expected_commit}, observed {revision}"
        )
    command = [
        *_closed_git_command(git, root),
        "ls-files",
        "-t",
        "-v",
        "-f",
        "-z",
        "--cached",
    ]
    with _bounded_git_records(command, safe_cwd, environment) as records:
        if any(len(entry) < 3 or entry[:2] != b"H " for entry in records):
            raise ValueError(
                "source index contains hidden, sparse, unmerged, or fsmonitor-clean "
                "entries; exact tracked bytes cannot be established"
            )
    object_format, commit_entries = _git_tree_entries(
        root, environment, git, safe_cwd, expected_commit
    )
    index_entries = _index_entries(
        root,
        environment,
        git,
        safe_cwd,
        {"sha1": 40, "sha256": 64}[object_format],
    )
    if index_entries != commit_entries:
        raise ValueError(
            "source must be exactly clean at the claimed commit; staged or index "
            "changes are present"
        )
    del index_entries
    paths = tracked_and_untracked_paths(root, environment, git, safe_cwd)
    # Git lists an uninitialized gitlink as its tracked path only when the
    # empty directory exists.  Materialize that inert representation in the
    # inventory even when the optional checkout is absent.
    paths = sorted(
        set(paths)
        | {
            relative
            for relative, (mode, _oid) in commit_entries.items()
            if mode == "160000"
        }
    )
    _require_commit_worktree_bytes(root, paths, object_format, commit_entries)
    if any(relative == "Cargo.lock" for relative in paths):
        raise ValueError("workspace source inventory must not contain Cargo.lock")
    return paths


def _source_fingerprint_fd(
    root_fd: int,
    root_display: Path,
    paths: Iterable[str],
    *,
    reject_hardlinks: bool = False,
    gitlinks: dict[str, str] | None = None,
) -> SourceFingerprint:
    digest = hashlib.sha256()
    file_count = 0
    byte_count = 0
    deleted_count = 0
    ordered_paths = []
    for relative in paths:
        if len(ordered_paths) >= _MAX_TREE_RECORDS:
            raise ValueError("source snapshot contains too many paths")
        _bounded_relative_path(relative)
        ordered_paths.append(relative)
    for relative in sorted(ordered_paths):
        gitlink_oid = gitlinks.get(relative) if gitlinks is not None else None
        try:
            parent_fd, name = _open_relative_parent_fd(root_fd, relative)
        except (FileNotFoundError, NotADirectoryError):
            parent_fd = None
        if parent_fd is None:
            if gitlink_oid is not None:
                record = {
                    "bytes": 0,
                    "executable": False,
                    "kind": "gitlink",
                    "path": relative.replace(os.sep, "/"),
                    "sha256": sha256_bytes(gitlink_oid.encode("ascii")),
                }
                digest.update(canonical_json_bytes(record))
                digest.update(b"\n")
                file_count += 1
                continue
            record = {
                "bytes": 0,
                "executable": False,
                "kind": "deleted",
                "path": relative.replace(os.sep, "/"),
                "sha256": None,
            }
            digest.update(canonical_json_bytes(record))
            digest.update(b"\n")
            deleted_count += 1
            continue
        try:
            try:
                metadata = _lstat_at(parent_fd, name)
            except FileNotFoundError:
                if gitlink_oid is not None:
                    record = {
                        "bytes": 0,
                        "executable": False,
                        "kind": "gitlink",
                        "path": relative.replace(os.sep, "/"),
                        "sha256": sha256_bytes(gitlink_oid.encode("ascii")),
                    }
                    digest.update(canonical_json_bytes(record))
                    digest.update(b"\n")
                    file_count += 1
                    continue
                record = {
                    "bytes": 0,
                    "executable": False,
                    "kind": "deleted",
                    "path": relative.replace(os.sep, "/"),
                    "sha256": None,
                }
                digest.update(canonical_json_bytes(record))
                digest.update(b"\n")
                deleted_count += 1
                continue
            if gitlink_oid is not None:
                if not stat.S_ISDIR(metadata.st_mode) or stat.S_ISLNK(metadata.st_mode):
                    raise ValueError(f"Git-selected gitlink is not a directory: {relative}")
                directory = _open_child_directory_at(
                    parent_fd, name, metadata, display=root_display / relative
                )
                try:
                    with os.scandir(directory) as children:
                        if next(children, None) is not None:
                            raise ValueError(
                                f"Git-selected gitlink is not inert: {relative}"
                            )
                finally:
                    os.close(directory)
                payload = gitlink_oid.encode("ascii")
                payload_bytes = 0
                payload_sha256 = sha256_bytes(payload)
                kind = "gitlink"
            elif stat.S_ISDIR(metadata.st_mode):
                raise ValueError(
                    "Git-selected source path is a directory "
                    f"(submodules unsupported): {relative}"
                )
            elif stat.S_ISLNK(metadata.st_mode):
                payload = _read_symlink_stable_at(
                    parent_fd, name, metadata, root_display / relative
                ).encode("utf-8", "surrogateescape")
                payload_bytes = len(payload)
                payload_sha256 = sha256_bytes(payload)
                kind = "symlink"
            elif stat.S_ISREG(metadata.st_mode):
                if reject_hardlinks and metadata.st_nlink != 1:
                    raise ValueError(
                        "repository source contains a hard-linked file: "
                        f"{relative}"
                    )
                payload_bytes, payload_sha256 = _hash_regular_stable_at(
                    parent_fd, name, metadata, root_display / relative
                )
                kind = "file"
            else:
                raise ValueError(f"unsupported source path type: {relative}")
        finally:
            os.close(parent_fd)
        record = {
            "bytes": payload_bytes,
            "executable": False if kind == "gitlink" else bool(metadata.st_mode & stat.S_IXUSR),
            "kind": kind,
            "path": relative.replace(os.sep, "/"),
            "sha256": payload_sha256,
        }
        digest.update(canonical_json_bytes(record))
        digest.update(b"\n")
        file_count += 1
        byte_count += payload_bytes
        if byte_count > _MAX_TREE_TOTAL_BYTES:
            raise ValueError("source snapshot exceeds its total byte limit")
    return SourceFingerprint(
        digest.hexdigest(),
        file_count,
        byte_count,
        deleted_count,
    )


def source_fingerprint(
    root: Path,
    paths: Iterable[str],
    *,
    expected_identity: tuple[int, int] | None = None,
    reject_hardlinks: bool = False,
    gitlinks: dict[str, str] | None = None,
) -> SourceFingerprint:
    """Hash source paths through one descriptor-anchored repository root."""

    root = root.absolute()
    descriptor = _open_directory_anchored(root)
    identity = _identity(os.fstat(descriptor))
    try:
        if expected_identity is not None and identity != expected_identity:
            raise ValueError(f"source root identity changed: {root}")
        result = _source_fingerprint_fd(
            descriptor,
            root,
            paths,
            reject_hardlinks=reject_hardlinks,
            gitlinks=gitlinks,
        )
        if not _path_still_names(root, identity):
            raise ValueError(f"source root was replaced while read: {root}")
        return result
    finally:
        os.close(descriptor)


def cargo_manifest_tree_fingerprint(
    root: Path,
    paths: Iterable[str],
    *,
    expected_identity: tuple[int, int] | None = None,
) -> SourceFingerprint:
    """Hash every selected ``Cargo.toml`` path in deterministic path order."""

    manifests = sorted(
        relative
        for relative in paths
        if relative == "Cargo.toml" or relative.endswith("/Cargo.toml")
    )
    if "Cargo.toml" not in manifests:
        raise ValueError("source inventory does not contain the root Cargo.toml")
    return source_fingerprint(
        root,
        manifests,
        expected_identity=expected_identity,
        reject_hardlinks=True,
    )


def install_authenticated_lock(destination_root: Path, lock: AuthenticatedFile) -> None:
    """Install authenticated lock bytes into an otherwise sealed source snapshot."""

    destination = destination_root / "Cargo.lock"
    flags = os.O_WRONLY | os.O_CREAT | os.O_EXCL | getattr(os, "O_CLOEXEC", 0)
    flags |= getattr(os, "O_NOFOLLOW", 0)
    descriptor = os.open(destination, flags, 0o400)
    try:
        offset = 0
        while offset < len(lock.payload):
            offset += os.write(descriptor, lock.payload[offset:])
        os.fsync(descriptor)
        metadata = os.fstat(descriptor)
    finally:
        os.close(descriptor)
    if not stat.S_ISREG(metadata.st_mode) or metadata.st_size != lock.size:
        raise ValueError("authenticated Cargo.lock snapshot installation failed")
    payload = _read_regular_stable(destination, destination.lstat())
    if sha256_bytes(payload) != lock.sha256:
        raise ValueError("authenticated Cargo.lock snapshot digest changed")


def capture_source_snapshot(
    root: Path,
    paths: Sequence[str],
    destination: Path,
    *,
    expected_root_identity: tuple[int, int] | None = None,
    reject_source_hardlinks: bool = False,
    gitlinks: dict[str, str] | None = None,
) -> SourceFingerprint:
    """Copy the exact dirty source input to a verified inode-independent tree."""

    root = root.absolute()
    destination = destination.absolute()
    if os.path.lexists(destination):
        raise ValueError(f"source snapshot destination already exists: {destination}")
    source_fd = _open_directory_anchored(root)
    source_identity = _identity(os.fstat(source_fd))
    if (
        expected_root_identity is not None
        and source_identity != expected_root_identity
    ):
        os.close(source_fd)
        raise ValueError(f"repository source root identity changed: {root}")
    destination_parent_fd, destination_name = _open_parent_anchored(destination)
    destination_fd: int | None = None
    destination_identity: tuple[int, int] | None = None
    try:
        before = _source_fingerprint_fd(
            source_fd,
            root,
            paths,
            reject_hardlinks=reject_source_hardlinks,
            gitlinks=gitlinks,
        )
        filesystem = os.fstatvfs(destination_parent_fd)
        available = filesystem.f_bavail * filesystem.f_frsize
        if before.bytes + _MIN_FREE_BYTES_AFTER_COPY > available:
            raise ValueError("source snapshot would exhaust filesystem free space")
        os.mkdir(destination_name, 0o700, dir_fd=destination_parent_fd)
        destination_metadata = _lstat_at(destination_parent_fd, destination_name)
        destination_identity = _identity(destination_metadata)
        destination_fd = _open_child_directory_at(
            destination_parent_fd,
            destination_name,
            destination_metadata,
            display=destination,
        )
        for relative in sorted(paths):
            _bounded_relative_path(relative)
            try:
                source_parent, source_name = _open_relative_parent_fd(
                    source_fd, relative
                )
            except (FileNotFoundError, NotADirectoryError):
                if gitlinks is not None and relative in gitlinks:
                    target_parent, target_name = _ensure_relative_parent_fd(
                        destination_fd, relative
                    )
                    try:
                        os.mkdir(target_name, 0o700, dir_fd=target_parent)
                    finally:
                        os.close(target_parent)
                continue
            target_parent, target_name = _ensure_relative_parent_fd(
                destination_fd, relative
            )
            try:
                try:
                    metadata = _lstat_at(source_parent, source_name)
                except FileNotFoundError:
                    if gitlinks is not None and relative in gitlinks:
                        os.mkdir(target_name, 0o700, dir_fd=target_parent)
                    continue
                if gitlinks is not None and relative in gitlinks:
                    if not stat.S_ISDIR(metadata.st_mode) or stat.S_ISLNK(metadata.st_mode):
                        raise ValueError(f"Git-selected gitlink is not a directory: {relative}")
                    directory = _open_child_directory_at(
                        source_parent, source_name, metadata, display=root / relative
                    )
                    try:
                        if _directory_names_fd(directory):
                            raise ValueError(f"Git-selected gitlink is not inert: {relative}")
                    finally:
                        os.close(directory)
                    os.mkdir(target_name, 0o700, dir_fd=target_parent)
                elif stat.S_ISDIR(metadata.st_mode):
                    raise ValueError(
                        "Git-selected source directory cannot be snapshotted: "
                        f"{relative}"
                    )
                elif stat.S_ISREG(metadata.st_mode):
                    if reject_source_hardlinks and metadata.st_nlink != 1:
                        raise ValueError(
                            "repository source contains a hard-linked file: "
                            f"{relative}"
                        )
                    payload = _read_regular_stable_at(
                        source_parent,
                        source_name,
                        metadata,
                        root / relative,
                    )
                    descriptor = os.open(
                        target_name,
                        os.O_WRONLY
                        | os.O_CREAT
                        | os.O_EXCL
                        | getattr(os, "O_CLOEXEC", 0)
                        | getattr(os, "O_NOFOLLOW", 0),
                        0o700 if metadata.st_mode & stat.S_IXUSR else 0o600,
                        dir_fd=target_parent,
                    )
                    try:
                        view = memoryview(payload)
                        while view:
                            written = os.write(descriptor, view)
                            if written <= 0:
                                raise ValueError(
                                    f"could not finish copying source: {relative}"
                                )
                            view = view[written:]
                        os.fchmod(
                            descriptor,
                            0o700 if metadata.st_mode & stat.S_IXUSR else 0o600,
                        )
                        os.fsync(descriptor)
                        copied = os.fstat(descriptor)
                        if (
                            copied.st_nlink != 1
                            or (copied.st_dev, copied.st_ino)
                            == (metadata.st_dev, metadata.st_ino)
                        ):
                            raise ValueError(
                                f"source copy is not inode-independent: {relative}"
                            )
                    finally:
                        os.close(descriptor)
                elif stat.S_ISLNK(metadata.st_mode):
                    os.symlink(
                        _safe_symlink_target_at(
                            source_fd,
                            source_parent,
                            source_name,
                            metadata,
                            relative,
                            root / relative,
                        ),
                        target_name,
                        dir_fd=target_parent,
                    )
                elif gitlinks is None or relative not in gitlinks:
                    raise ValueError(f"unsupported source path type: {relative}")
            finally:
                os.close(source_parent)
                os.close(target_parent)
        after = _source_fingerprint_fd(
            source_fd,
            root,
            paths,
            reject_hardlinks=reject_source_hardlinks,
            gitlinks=gitlinks,
        )
        copied_fingerprint = _source_fingerprint_fd(
            destination_fd,
            destination,
            paths,
            reject_hardlinks=True,
            gitlinks=gitlinks,
        )
        if before != after:
            raise ValueError(
                "repository source changed while its snapshot was captured"
            )
        if before != copied_fingerprint:
            raise ValueError("source snapshot does not match the repository input")
        if not _path_still_names(root, source_identity):
            raise ValueError("repository source root was replaced during capture")
        if (
            destination_identity is None
            or _identity(_lstat_at(destination_parent_fd, destination_name))
            != destination_identity
        ):
            raise ValueError("source snapshot destination was replaced")
        return before
    except BaseException:
        if destination_identity is not None:
            _remove_owned_entry_at(
                destination_parent_fd, destination_name, destination_identity
            )
        raise
    finally:
        if destination_fd is not None:
            os.close(destination_fd)
        os.close(destination_parent_fd)
        os.close(source_fd)


def _write_loose_git_object(
    git_directory: Path,
    object_format: str,
    kind: str,
    payload: bytes,
    expected_oid: str,
) -> None:
    """Write one identity-checked loose object into a new private Git database."""

    encoded = f"{kind} {len(payload)}\0".encode("ascii") + payload
    digest = hashlib.new(object_format, encoded).hexdigest()
    if digest != expected_oid:
        raise ValueError(f"snapshot {kind} object identity differs from claimed commit")
    object_directory = git_directory / "objects" / digest[:2]
    object_directory.mkdir(mode=0o700, exist_ok=True)
    destination = object_directory / digest[2:]
    flags = os.O_WRONLY | os.O_CREAT | os.O_EXCL | getattr(os, "O_CLOEXEC", 0)
    flags |= getattr(os, "O_NOFOLLOW", 0)
    try:
        descriptor = os.open(destination, flags, 0o600)
    except FileExistsError:
        existing = _read_regular_stable(destination, destination.lstat())
        try:
            decoded = zlib.decompress(existing)
        except zlib.error as error:
            raise ValueError("existing loose Git object is invalid") from error
        if decoded != encoded:
            raise ValueError("existing loose Git object has conflicting bytes")
        return
    try:
        view = memoryview(zlib.compress(encoded))
        while view:
            written = os.write(descriptor, view)
            if written <= 0:
                raise OSError("loose Git object write made no progress")
            view = view[written:]
        os.fsync(descriptor)
    finally:
        os.close(descriptor)


def build_minimal_git_database(
    *,
    caller_root: Path,
    snapshot: Path,
    git: str,
    environment: dict[str, str],
    safe_cwd: Path,
    expected_commit: str,
) -> None:
    """Create a self-contained exact-HEAD database for read-only Git consumers."""

    object_format, entries = _git_tree_entries(
        caller_root, environment, git, safe_cwd, expected_commit
    )
    expected_tree = command_output(
        [*_closed_git_command(git, caller_root), "rev-parse", f"{expected_commit}^{{tree}}"],
        safe_cwd,
        environment,
    )
    template = safe_cwd / ".empty-git-template"
    template.mkdir(mode=0o700)
    init = [git, "init", "--quiet", f"--template={template}"]
    if object_format != "sha1":
        init.append(f"--object-format={object_format}")
    init.append(str(snapshot))
    subprocess.run(init, cwd=safe_cwd, env=environment, check=True)
    git_directory = snapshot / ".git"
    info = git_directory / "info"
    info.mkdir(mode=0o700, exist_ok=True)
    exclude = info / "exclude"
    exclude.write_text("/Cargo.lock\n", encoding="utf-8")

    for relative, (mode, oid) in entries.items():
        if mode == "160000":
            continue
        parent_fd, name = _open_parent_anchored(snapshot / relative)
        try:
            metadata = _lstat_at(parent_fd, name)
            if mode == "120000":
                payload = os.fsencode(
                    _read_symlink_stable_at(
                        parent_fd, name, metadata, snapshot / relative
                    )
                )
            else:
                payload = _read_regular_stable_at(
                    parent_fd, name, metadata, snapshot / relative
                )
        finally:
            os.close(parent_fd)
        _write_loose_git_object(git_directory, object_format, "blob", payload, oid)

    index_input = b"".join(
        f"{mode} {oid}\t{relative}".encode("utf-8", "surrogateescape") + b"\0"
        for relative, (mode, oid) in entries.items()
    )
    snapshot_prefix = _closed_git_command(git, snapshot)
    subprocess.run(
        [*snapshot_prefix, "update-index", "--add", "-z", "--index-info"],
        cwd=safe_cwd,
        env=environment,
        input=index_input,
        check=True,
    )
    written_tree = command_output(
        [*snapshot_prefix, "write-tree"], safe_cwd, environment
    )
    if written_tree != expected_tree:
        raise ValueError("minimal snapshot Git tree differs from claimed commit")
    commit_payload = subprocess.check_output(
        [*_closed_git_command(git, caller_root), "cat-file", "commit", expected_commit],
        cwd=safe_cwd,
        env=environment,
    )
    _write_loose_git_object(
        git_directory, object_format, "commit", commit_payload, expected_commit
    )
    subprocess.run(
        [*snapshot_prefix, "update-ref", "refs/heads/authenticated", expected_commit],
        cwd=safe_cwd,
        env=environment,
        check=True,
    )
    subprocess.run(
        [*snapshot_prefix, "symbolic-ref", "HEAD", "refs/heads/authenticated"],
        cwd=safe_cwd,
        env=environment,
        check=True,
    )
    assert_snapshot_git_unchanged(
        snapshot=snapshot,
        git=git,
        expected_commit=expected_commit,
        safe_cwd=safe_cwd,
        environment=environment,
    )


def assert_snapshot_git_unchanged(
    *,
    snapshot: Path,
    git: str,
    expected_commit: str,
    safe_cwd: Path,
    environment: dict[str, str],
) -> None:
    """Require the disposable snapshot index and exact HEAD to remain clean."""

    prefix = _closed_git_command(git, snapshot)
    observed = command_output(
        [*prefix, "rev-parse", "--verify", "HEAD^{commit}"],
        safe_cwd,
        environment,
    )
    if observed != expected_commit:
        raise ValueError("disposable snapshot Git commit changed")
    dirty = subprocess.check_output(
        [
            *prefix,
            "status",
            "--porcelain=v1",
            "-z",
            "--untracked-files=all",
            "--ignore-submodules=none",
        ],
        cwd=safe_cwd,
        env=environment,
    )
    if dirty:
        raise ValueError("disposable snapshot Git worktree changed")


def make_source_read_only(root: Path) -> None:
    """Make the held private source tree read-only without path traversal."""

    root = root.absolute()
    root_fd = _open_directory_anchored(root)
    root_identity = _identity(os.fstat(root_fd))

    def seal(directory_fd: int, display: Path) -> None:
        for name in _directory_names_fd(directory_fd):
            metadata = _lstat_at(directory_fd, name)
            child_display = display / name
            if stat.S_ISREG(metadata.st_mode):
                descriptor = os.open(
                    name,
                    os.O_RDONLY
                    | getattr(os, "O_CLOEXEC", 0)
                    | getattr(os, "O_NOFOLLOW", 0),
                    dir_fd=directory_fd,
                )
                try:
                    os.fchmod(
                        descriptor,
                        0o500 if metadata.st_mode & stat.S_IXUSR else 0o400,
                    )
                finally:
                    os.close(descriptor)
                after = _lstat_at(directory_fd, name)
                if not stat.S_ISREG(after.st_mode) or _identity(after) != _identity(
                    metadata
                ):
                    raise ValueError(f"source snapshot file changed: {child_display}")
            elif stat.S_ISDIR(metadata.st_mode) and not stat.S_ISLNK(
                metadata.st_mode
            ):
                child = _open_child_directory_at(
                    directory_fd, name, metadata, display=child_display
                )
                try:
                    seal(child, child_display)
                    os.fchmod(child, 0o500)
                finally:
                    os.close(child)
            elif stat.S_ISLNK(metadata.st_mode):
                continue
            else:
                raise ValueError(
                    f"source snapshot contains a special file: {child_display}"
                )

    try:
        seal(root_fd, root)
        os.fchmod(root_fd, 0o500)
        if not _path_still_names(root, root_identity):
            raise ValueError("source snapshot root was replaced while sealed")
    finally:
        os.close(root_fd)


def normalized_cargo_args(raw: Sequence[str], jobs: int) -> list[str]:
    """Build an offline, locked, JSON-emitting Cargo argument vector."""
    cargo_args = list(raw)
    if cargo_args and cargo_args[0] == "--":
        cargo_args.pop(0)
    if not cargo_args:
        cargo_args = ["build", "--workspace"]
    if cargo_args[0].startswith("-"):
        raise ValueError("the first Cargo argument must be a subcommand")
    if cargo_args[0] not in ("build", "check", "test"):
        raise ValueError("Cargo subcommand must be build, check, or test")
    separator = cargo_args.index("--") if "--" in cargo_args else len(cargo_args)
    cargo_controls = cargo_args[:separator]
    if "--locked" not in cargo_controls:
        cargo_args.insert(1, "--locked")
        separator += 1
        cargo_controls = cargo_args[:separator]
    if "--offline" not in cargo_controls:
        locked_index = cargo_controls.index("--locked")
        cargo_args.insert(locked_index + 1, "--offline")
        separator += 1
        cargo_controls = cargo_args[:separator]
    if cargo_args[0] == "test" and "--no-run" not in cargo_controls:
        cargo_args.insert(1, "--no-run")
        separator += 1
        cargo_controls = cargo_args[:separator]
    additions: list[str] = []
    if not any(
        item == "--message-format" or item.startswith("--message-format=")
        for item in cargo_controls
    ):
        additions.extend(["--message-format", "json-render-diagnostics"])
    if not any(
        item == "--timings" or item.startswith("--timings=")
        for item in cargo_controls
    ):
        additions.append("--timings")
    if not any(
        item in ("-j", "--jobs")
        or (item.startswith("-j") and item != "-j")
        or item.startswith("--jobs=")
        for item in cargo_controls
    ):
        additions.extend(["--jobs", str(jobs)])
    cargo_args[separator:separator] = additions
    return cargo_args


def validate_cargo_controls(
    cargo_args: Sequence[str],
    root: Path,
    caller_private_roots: Sequence[Path] = (),
) -> None:
    """Reject Cargo controls that can redirect writes or escape source closure."""

    separator = cargo_args.index("--") if "--" in cargo_args else len(cargo_args)
    controls = cargo_args[:separator]
    forbidden_strings = tuple(
        str(path.resolve()) for path in (root, *caller_private_roots)
    )

    def exposes_caller_root(candidate: str) -> bool:
        if any(forbidden in candidate for forbidden in forbidden_strings):
            return True
        path_candidate = Path(candidate)
        return path_candidate.is_absolute() and any(
            resolve_inside(path_candidate, Path(forbidden))
            for forbidden in forbidden_strings
        )

    def validate_target_triple(value: str) -> None:
        if (
            not value
            or Path(value).is_absolute()
            or value in (".", "..")
            or "/" in value
            or "\\" in value
        ):
            raise ValueError("--target must be a target triple, not a path")
    for option in ("--locked", "--offline"):
        if controls.count(option) != 1 or any(
            argument.startswith(option + "=") for argument in controls
        ):
            raise ValueError(f"Cargo controls require exactly one {option}")
    index = 0
    while index < len(controls):
        argument = controls[index]
        if argument in (
            "--artifact-dir",
            "--config",
            "--lockfile-path",
            "--target-dir",
        ) or argument.startswith(
            ("--artifact-dir=", "--config=", "--lockfile-path=", "--target-dir=")
        ):
            option = argument.split("=", 1)[0]
            raise ValueError(f"{option} is controlled by the profiler")
        if argument == "--target":
            if index + 1 == len(controls):
                raise ValueError("--target requires a value")
            validate_target_triple(controls[index + 1])
            index += 2
            continue
        elif argument.startswith("--target="):
            validate_target_triple(argument.split("=", 1)[1])
        if argument == "--manifest-path":
            index += 1
            if index == len(controls) or controls[index].startswith("-"):
                raise ValueError("--manifest-path requires a path value")
            value = controls[index]
        elif argument.startswith("--manifest-path="):
            value = argument.split("=", 1)[1]
            if not value:
                raise ValueError("--manifest-path requires a path value")
        else:
            candidates = (argument, argument.split("=", 1)[-1])
            if any(exposes_caller_root(candidate) for candidate in candidates):
                raise ValueError(
                    "Cargo arguments must not disclose caller source/cache/tool roots"
                )
            index += 1
            continue
        manifest = Path(value)
        if not manifest.is_absolute():
            manifest = root / manifest
        manifest = manifest.resolve()
        if not resolve_inside(manifest, root) or not manifest.is_file():
            raise ValueError(
                "--manifest-path must name a manifest inside the repository"
            )
        index += 1
    for argument in cargo_args[separator + 1 :]:
        if exposes_caller_root(argument):
            raise ValueError(
                "Cargo arguments must not disclose caller source/cache/tool roots"
            )


def cargo_execution_args(
    cargo_args: Sequence[str], caller_root: Path, source_root: Path
) -> list[str]:
    """Map every allowed manifest path into the private source snapshot."""

    execution = list(cargo_args)
    separator = execution.index("--") if "--" in execution else len(execution)
    index = 0
    while index < separator:
        argument = execution[index]
        if argument == "--manifest-path":
            value_index = index + 1
            manifest = Path(execution[value_index])
            if not manifest.is_absolute():
                manifest = caller_root / manifest
            relative = manifest.resolve(strict=True).relative_to(caller_root)
            execution[value_index] = str(source_root / relative)
            index += 2
            continue
        if argument.startswith("--manifest-path="):
            manifest = Path(argument.split("=", 1)[1])
            if not manifest.is_absolute():
                manifest = caller_root / manifest
            relative = manifest.resolve(strict=True).relative_to(caller_root)
            execution[index] = f"--manifest-path={source_root / relative}"
        index += 1
    return execution


def normalized_package_id(package_id: str, source_root: Path | None = None) -> str:
    """Retain Cargo's complete unique package identifier.

    The path source is part of Cargo's uniqueness contract. Erasing it merges
    distinct local packages that happen to share a name and version, which
    undercounts compiler artifacts. Absolute private-snapshot prefixes may vary
    between captures, but the ratchet compares counts and authenticates each
    capture's exact inventory independently.
    """
    if source_root is None or not package_id.startswith("path+file://"):
        return package_id
    source, separator, fragment = package_id.partition("#")
    if not separator:
        raise ValueError("Cargo local package identity has no fragment")
    parsed = urllib.parse.urlsplit(source.removeprefix("path+"))
    if parsed.scheme != "file" or parsed.query or parsed.fragment:
        raise ValueError("Cargo local package identity has an invalid file URL")
    try:
        decoded = urllib.parse.unquote(parsed.path, errors="strict")
    except (UnicodeDecodeError, ValueError) as error:
        raise ValueError("Cargo local package identity has invalid escaping") from error
    if urllib.parse.quote(decoded, safe="/:-._~") != parsed.path:
        raise ValueError("Cargo local package identity is not canonically escaped")
    if parsed.netloc:
        raise ValueError("Cargo local package identity has a remote file authority")
    package_path = Path(decoded)
    if not package_path.is_absolute() or package_path.as_posix() != decoded:
        raise ValueError("Cargo local package identity path is not canonical")
    if decoded != "/" and decoded.endswith("/"):
        raise ValueError("Cargo local package identity path is not canonical")
    if not source_root.is_absolute() or source_root.as_posix() != str(source_root):
        raise ValueError("private package source root is not canonical")
    if not package_path.is_absolute():
        raise ValueError("Cargo local package identity is not absolute")
    try:
        relative = package_path.relative_to(source_root)
    except ValueError as error:
        raise ValueError("Cargo local package identity escapes the private source") from error
    if any(part in ("", ".", "..") for part in relative.parts):
        raise ValueError("Cargo local package identity has an unsafe relative path")
    stable = "/workspace"
    if relative.parts:
        stable += "/" + "/".join(
            urllib.parse.quote(part, safe="-._~") for part in relative.parts
        )
    return f"path+file://{stable}#{fragment}"


def artifact_unit(
    message: dict[str, Any], source_root: Path | None = None
) -> dict[str, Any] | None:
    """Project one Cargo compiler-artifact message into a stable unit identity."""
    if message.get("reason") != "compiler-artifact":
        return None
    target = message.get("target")
    profile = message.get("profile")
    package_id = message.get("package_id")
    if not isinstance(target, dict) or not isinstance(profile, dict):
        raise ValueError("Cargo compiler artifact has malformed target/profile identity")
    if not isinstance(package_id, str) or not package_id:
        raise ValueError("Cargo compiler artifact has malformed package identity")

    def string_array(value: Any, label: str) -> list[str]:
        if not isinstance(value, list) or not all(
            isinstance(item, str) for item in value
        ):
            raise ValueError(f"Cargo compiler artifact has malformed {label}")
        return value

    name = target.get("name")
    if not isinstance(name, str) or not name:
        raise ValueError("Cargo compiler artifact has malformed target name")
    try:
        canonical_json_bytes(profile)
    except (TypeError, ValueError) as error:
        raise ValueError("Cargo compiler artifact profile is not JSON") from error
    return {
        "crate_types": sorted(string_array(target.get("crate_types"), "crate types")),
        "features": sorted(string_array(message.get("features"), "features")),
        "kind": sorted(string_array(target.get("kind"), "target kind")),
        "name": name,
        "package_id": normalized_package_id(package_id, source_root),
        "profile": profile,
    }


def parse_cargo_messages(lines: Iterable[str]) -> tuple[list[dict[str, Any]], int, int]:
    """Extract stable unit identities and fresh/compiled counts from Cargo JSON."""
    units: dict[bytes, dict[str, Any]] = {}
    freshness: dict[bytes, bool] = {}
    for line in lines:
        try:
            message = json.loads(line)
        except json.JSONDecodeError:
            continue
        if not isinstance(message, dict):
            continue
        unit = artifact_unit(message)
        if unit is None:
            continue
        key = canonical_json_bytes(unit)
        units[key] = unit
        freshness[key] = freshness.get(key, True) and bool(message.get("fresh", False))
    ordered_keys = sorted(units)
    inventory = [units[key] for key in ordered_keys]
    fresh = sum(freshness[key] for key in ordered_keys)
    return inventory, fresh, len(inventory) - fresh


def timing_html(target_dir: Path) -> dict[str, Any] | None:
    """Describe Cargo's stable HTML timing artifact when present."""
    path = target_dir / "cargo-timings" / "cargo-timing.html"
    if not path.is_file():
        return None
    if not resolve_inside(path.resolve(strict=True), target_dir):
        raise ValueError("Cargo timing output escapes the target directory")
    metadata = path.lstat()
    if not stat.S_ISREG(metadata.st_mode):
        raise ValueError("Cargo timing output is not a regular file")
    payload = _read_regular_stable(path, metadata)
    return {
        "bytes": len(payload),
        "path": "cargo-timings/cargo-timing.html",
        "sha256": sha256_bytes(payload),
    }


def reserve_report_paths(out: Path) -> tuple[int, int, int]:
    """Exclusively reserve the report and transcripts before Cargo starts."""

    descriptors: list[int] = []
    created: list[tuple[str, tuple[int, int]]] = []
    flags = os.O_WRONLY | os.O_CREAT | os.O_EXCL
    if hasattr(os, "O_NOFOLLOW"):
        flags |= os.O_NOFOLLOW
    parent_fd = _open_directory_anchored(out.parent)
    try:
        for path in report_paths(out):
            if path.parent != out.parent:
                raise ValueError("profiling report paths must share one parent")
            descriptor = os.open(path.name, flags, 0o600, dir_fd=parent_fd)
            descriptors.append(descriptor)
            metadata = os.fstat(descriptor)
            created.append((path.name, _identity(metadata)))
    except BaseException:
        for descriptor in descriptors:
            os.close(descriptor)
        for name, identity in created:
            _remove_owned_entry_at(parent_fd, name, identity)
        raise
    finally:
        os.close(parent_fd)
    return descriptors[0], descriptors[1], descriptors[2]


def reserved_report_identities(
    descriptors: Sequence[int],
) -> tuple[tuple[int, int], ...]:
    """Capture the inode identities of freshly reserved report entries."""

    return tuple(
        (metadata.st_dev, metadata.st_ino)
        for metadata in (os.fstat(descriptor) for descriptor in descriptors)
    )


def remove_reserved_report_paths(
    out: Path, identities: Sequence[tuple[int, int]] | None = None
) -> None:
    """Remove only the fresh report entries reserved by this invocation."""

    if identities is None or len(identities) != len(report_paths(out)):
        raise ValueError("reserved profiling output identities are required")
    parent_fd = _open_directory_anchored(out.parent)
    try:
        for path, identity in zip(report_paths(out), identities):
            _remove_owned_entry_at(parent_fd, path.name, identity)
    finally:
        os.close(parent_fd)


def validate_reserved_report_paths(
    out: Path, identities: Sequence[tuple[int, int]]
) -> None:
    """Require every published path still to name its reserved inode."""

    if len(identities) != len(report_paths(out)):
        raise ValueError("reserved profiling output identity count is invalid")
    parent_fd = _open_directory_anchored(out.parent)
    try:
        for path, identity in zip(report_paths(out), identities):
            metadata = _lstat_at(parent_fd, path.name)
            if _identity(metadata) != identity:
                raise ValueError(f"reserved profiling output was replaced: {path}")
    finally:
        os.close(parent_fd)


def write_json_stream(output: Any, value: Any) -> None:
    """Write pretty, deterministic JSON with one trailing newline."""

    output.write(
        json.dumps(value, ensure_ascii=False, indent=2, sort_keys=True) + "\n"
    )


def selected_profile_environment(environment: dict[str, str]) -> dict[str, str]:
    """Return build-affecting environment inputs in stable key order."""
    return {
        key: environment[key]
        for key in PROFILE_ENV_KEYS
        if key in environment and environment[key]
    }


def closed_git_revision(
    root: Path,
    environment: dict[str, str],
    git: str,
    safe_cwd: Path,
) -> str:
    """Read HEAD with optional locks, hooks, and fsmonitor disabled."""

    return command_output(
        [*_closed_git_command(git, root), "rev-parse", "HEAD"],
        safe_cwd,
        environment,
    )


def capture_input_manifest(
    root: Path,
    cargo_args: Sequence[str],
    jobs: int,
    label: str,
    reuse_target: bool,
    environment: dict[str, str],
    cargo_tool: dict[str, str],
    rustc_tool: dict[str, str],
    git_tool: dict[str, str],
    *,
    cargo_lock_sha256: str,
    cargo_lock_bytes: int,
    qualification_sha256: str,
    qualification_bytes: int,
    qualification_artifact_id: str,
    qualification_reviewed_by: str,
    cargo_cache_bundle_sha256: str,
    cargo_cache_bundle_bytes: int,
    cargo_cache_tree: TreeFingerprint,
    manifest_tree: SourceFingerprint,
    safe_cwd: Path | None = None,
    source_paths: Sequence[str] | None = None,
    source: SourceFingerprint | None = None,
    git_revision: str | None = None,
    cargo_cache: TreeFingerprint | None = None,
    rustup_tree: TreeFingerprint | None = None,
    target_initial: TreeFingerprint | None = None,
    path_identity: str | None = None,
    cargo_version: str | None = None,
    rustc_version: str | None = None,
    control_identity: dict[str, Any] | None = None,
) -> dict[str, Any]:
    """Capture every repository and toolchain input used by a profile."""
    if safe_cwd is None:
        raise ValueError("input capture requires an external safe working directory")
    capture_cwd = safe_cwd
    paths = (
        list(source_paths)
        if source_paths is not None
        else tracked_and_untracked_paths(
            root, environment, tool_invocation_path(git_tool), capture_cwd
        )
    )
    captured_source = source or source_fingerprint(root, paths)
    revision = git_revision or closed_git_revision(
        root, environment, tool_invocation_path(git_tool), capture_cwd
    )
    return {
        "cargo_args": list(cargo_args),
        "cargo_lock_bytes": cargo_lock_bytes,
        "cargo_lock_sha256": cargo_lock_sha256,
        "control": control_identity,
        "qualification": {
            "artifact_id": qualification_artifact_id,
            "bytes": qualification_bytes,
            "cargo_cache_bundle_bytes": cargo_cache_bundle_bytes,
            "cargo_cache_bundle_sha256": cargo_cache_bundle_sha256,
            "cargo_cache_tree": tree_fingerprint_json(cargo_cache_tree),
            "reviewed_by": qualification_reviewed_by,
            "sha256": qualification_sha256,
        },
        "git_revision": revision,
        "host": host_identity(),
        "jobs": jobs,
        "label": label,
        "path": path_identity if path_identity is not None else environment["PATH"],
        "profile_mode": "warm" if reuse_target else "cold",
        "selected_env": selected_profile_environment(environment),
        "source": {
            "bytes": captured_source.bytes,
            "deleted": captured_source.deleted,
            "files": captured_source.files,
            "sha256": captured_source.sha256,
        },
        "manifest_tree": {
            "bytes": manifest_tree.bytes,
            "deleted": manifest_tree.deleted,
            "files": manifest_tree.files,
            "sha256": manifest_tree.sha256,
        },
        "cargo_cache": (
            tree_fingerprint_json(cargo_cache) if cargo_cache is not None else None
        ),
        "rustup_tree": (
            tree_fingerprint_json(rustup_tree) if rustup_tree is not None else None
        ),
        "target_initial": (
            tree_fingerprint_json(target_initial)
            if target_initial is not None
            else None
        ),
        "toolchain": {
            "cargo": {
                **public_tool_identity(cargo_tool),
                "version": cargo_version
                if cargo_version is not None
                else command_output(
                    [tool_invocation_path(cargo_tool), "-Vv"], capture_cwd, environment
                ),
            },
            "rustc": {
                **public_tool_identity(rustc_tool),
                "version": rustc_version
                if rustc_version is not None
                else command_output(
                    [tool_invocation_path(rustc_tool), "-Vv"], capture_cwd, environment
                ),
            },
            "git": public_tool_identity(git_tool),
        },
    }


def changed_input_fields(
    before: dict[str, Any], after: dict[str, Any]
) -> list[str]:
    """Return sorted manifest fields whose values changed during profiling."""
    return sorted(
        key
        for key in before.keys() | after.keys()
        if before.get(key) != after.get(key)
    )


def main(argv: Sequence[str] | None = None) -> int:
    """Run the requested Cargo profile and write its report."""
    args = parse_args(argv)
    root = args.root.resolve()
    control_root = (
        args.control_root.resolve() if args.control_root is not None else root
    )
    control_commit = args.control_commit or args.source_commit
    state: PrivateState | None = None
    out: Path | None = None
    reserved_identities: tuple[tuple[int, int], ...] | None = None
    reserved_descriptors: tuple[int, int, int] | None = None
    authenticated_lock: AuthenticatedFile | None = None
    authenticated_qualification: AuthenticatedFile | None = None
    manifest_tree: SourceFingerprint | None = None
    control_paths: list[str] | None = None
    control_source: SourceFingerprint | None = None
    control_gitlinks: dict[str, str] | None = None
    try:
        if root == control_root and args.source_commit != control_commit:
            raise ValueError(
                "one checkout cannot be clean at different source and control commits"
            )
        validate_paths(
            root,
            args.target_dir,
            args.out,
            args.reuse_target,
            control_root=control_root,
        )
        target_dir = args.target_dir.resolve()
        out = args.out.resolve()
        cargo_home, rustup_home = validate_private_roots(
            root,
            target_dir,
            out,
            args.cargo_home,
            args.rustup_home,
            control_root=control_root,
        )
        workspace_lock = root / "Cargo.lock"
        if os.path.lexists(workspace_lock):
            raise ValueError(
                "workspace Cargo.lock must be absent; use only --cargo-lock"
            )
        authenticated_lock = read_authenticated_lock(
            args.cargo_lock,
            expected_sha256=args.cargo_lock_sha256,
            expected_bytes=args.cargo_lock_bytes,
        )
        authenticated_qualification = read_authenticated_file(
            args.qualification,
            expected_sha256=args.qualification_sha256,
            expected_bytes=args.qualification_bytes,
            label="--qualification",
            maximum_bytes=_MAX_QUALIFICATION_BYTES,
        )
        expected_cargo_cache_tree = TreeFingerprint(
            args.cargo_cache_tree_sha256,
            args.cargo_cache_tree_records,
            args.cargo_cache_tree_files,
            args.cargo_cache_tree_bytes,
        )
        validate_qualification_claims(
            authenticated_qualification,
            artifact_id=args.qualification_artifact_id,
            reviewed_by=args.qualification_reviewed_by,
            cargo_lock_sha256=args.cargo_lock_sha256,
            cargo_lock_bytes=args.cargo_lock_bytes,
            cargo_cache_bundle_sha256=args.cargo_cache_bundle_sha256,
            cargo_cache_bundle_bytes=args.cargo_cache_bundle_bytes,
            cargo_cache_tree=expected_cargo_cache_tree,
            manifest_tree_sha256=args.manifest_tree_sha256,
            rust_release=args.rust_release,
        )
        if any(
            paths_overlap(authenticated.path, forbidden)
            for authenticated in (authenticated_lock, authenticated_qualification)
            for forbidden in (
                target_dir,
                out,
                private_state_path(out),
                cargo_home,
                rustup_home,
            )
        ):
            raise ValueError(
                "authenticated qualification and lock must be disjoint from "
                "tools, caches, and outputs"
            )
        if paths_overlap(authenticated_lock.path, root) or paths_overlap(
            authenticated_lock.path, control_root
        ):
            raise ValueError(
                "--cargo-lock must be external to the source and control roots"
            )
        if not resolve_inside(authenticated_qualification.path, control_root):
            raise ValueError(
                "--qualification must be the checked control-source artifact"
            )
        if paths_overlap(authenticated_lock.path, authenticated_qualification.path):
            raise ValueError("--cargo-lock and --qualification must be disjoint")
        caller_root_identity = _directory_identity(root)
        caller_control_identity = _directory_identity(control_root)
        caller_cargo_identity = _directory_identity(cargo_home)
        caller_rustup_identity = _directory_identity(rustup_home)
        cargo_args = normalized_cargo_args(args.cargo_args, args.jobs)
        validate_cargo_controls(
            cargo_args, root, (cargo_home, rustup_home)
        )
        target_descriptor = _open_directory_anchored(target_dir, create=True)
        os.close(target_descriptor)
        output_parent_descriptor = _open_directory_anchored(
            out.parent, create=True
        )
        os.close(output_parent_descriptor)
        state = create_private_state(private_state_path(out))
        # `source/` is created later; checking the owned state root here still
        # rejects every ambient ancestor Cargo configuration before any tool
        # discovery or child process.
        cargo_target.assert_no_ancestor_cargo_config(state.root)
        reviewed_cargo_cache = cargo_cache_tree_fingerprint(
            cargo_home,
            expected_identity=caller_cargo_identity,
            reject_hardlinks=False,
        )
        if reviewed_cargo_cache != expected_cargo_cache_tree:
            raise ValueError("prepared Cargo cache tree differs from qualification")
        cargo_cache_input = copy_bounded_tree(
            cargo_home,
            state.cargo_home,
            roots=("git", "registry"),
            expected_source_identity=caller_cargo_identity,
            # Cargo legitimately hard-links pack/index files between its Git
            # database and checkout caches.  The private copy is still created
            # file-by-file and is required to contain only single-link inodes.
            reject_source_hardlinks=False,
        )
        if cargo_cache_tree_fingerprint(
            state.cargo_home, reject_hardlinks=True
        ) != expected_cargo_cache_tree:
            raise ValueError("private Cargo cache copy differs from qualification")
        rustup_input = copy_bounded_tree(
            rustup_home,
            state.rustup_home,
            expected_source_identity=caller_rustup_identity,
            reject_source_hardlinks=True,
        )
        discovery_environment = base_environment(
            root, state.cargo_home, state.rustup_home, state.root
        )
        search_path = discovery_environment["PATH"]
        validate_search_path_disjoint(
            search_path,
            (
                root,
                control_root,
                cargo_home,
                rustup_home,
                target_dir,
                state.root,
            ),
        )
        forbidden_tools = (target_dir, state.root)
        git_tool = resolve_isolated_tool(
            "git",
            root,
            search_path,
            discovery_environment,
            state,
            rustup_home,
            state.home,
            (*forbidden_tools, control_root, cargo_home, rustup_home),
        )
        validate_git_worktree(
            root,
            discovery_environment,
            tool_invocation_path(git_tool),
            state.home,
        )
        if control_root != root:
            validate_git_worktree(
                control_root,
                discovery_environment,
                tool_invocation_path(git_tool),
                state.home,
            )
        source_paths = require_clean_source_at_commit(
            root,
            discovery_environment,
            tool_invocation_path(git_tool),
            state.home,
            args.source_commit,
        )
        source_gitlinks = gitlinks_at_commit(
            root,
            discovery_environment,
            tool_invocation_path(git_tool),
            state.home,
            args.source_commit,
        )
        if control_root == root:
            control_paths = source_paths
            control_gitlinks = source_gitlinks
        else:
            control_paths = require_clean_source_at_commit(
                control_root,
                discovery_environment,
                tool_invocation_path(git_tool),
                state.home,
                control_commit,
            )
            control_gitlinks = gitlinks_at_commit(
                control_root,
                discovery_environment,
                tool_invocation_path(git_tool),
                state.home,
                control_commit,
            )
        qualification_relative = str(
            authenticated_qualification.path.relative_to(control_root)
        )
        if qualification_relative not in control_paths:
            raise ValueError(
                "--qualification must be tracked by the claimed control commit"
            )
        if not _path_still_names(root, caller_root_identity):
            raise ValueError("repository source root changed during Git inventory")
        if not _path_still_names(control_root, caller_control_identity):
            raise ValueError("control source root changed during Git inventory")
        manifest_tree = cargo_manifest_tree_fingerprint(
            root,
            source_paths,
            expected_identity=caller_root_identity,
        )
        if manifest_tree.sha256 != args.manifest_tree_sha256:
            raise ValueError(
                "Cargo manifest-tree SHA-256 mismatch: expected "
                f"{args.manifest_tree_sha256}, observed {manifest_tree.sha256}"
            )
        captured_source = capture_source_snapshot(
            root,
            source_paths,
            state.source,
            expected_root_identity=caller_root_identity,
            reject_source_hardlinks=True,
            gitlinks=source_gitlinks,
        )
        assert control_paths is not None and control_gitlinks is not None
        control_source = (
            captured_source
            if control_root == root
            else source_fingerprint(
                control_root,
                control_paths,
                expected_identity=caller_control_identity,
                reject_hardlinks=True,
                gitlinks=control_gitlinks,
            )
        )
        build_minimal_git_database(
            caller_root=root,
            snapshot=state.source,
            git=tool_invocation_path(git_tool),
            environment=discovery_environment,
            safe_cwd=state.home,
            expected_commit=args.source_commit,
        )
        snapshot_manifest_tree = cargo_manifest_tree_fingerprint(
            state.source,
            source_paths,
        )
        if snapshot_manifest_tree != manifest_tree:
            raise ValueError("Cargo manifest tree changed in the source snapshot")
        install_authenticated_lock(state.source, authenticated_lock)
        git_revision = closed_git_revision(
            root,
            discovery_environment,
            tool_invocation_path(git_tool),
            state.home,
        )
        if git_revision != args.source_commit:
            raise ValueError(
                f"source commit mismatch: expected {args.source_commit}, observed {git_revision}"
            )
        if not _path_still_names(root, caller_root_identity):
            raise ValueError("repository source root changed during Git revision read")
        if not _path_still_names(control_root, caller_control_identity):
            raise ValueError("control source root changed during Git revision read")
        cargo_tool = resolve_isolated_tool(
            "cargo",
            root,
            search_path,
            discovery_environment,
            state,
            rustup_home,
            state.source,
            (*forbidden_tools, control_root),
        )
        rustc_tool = resolve_isolated_tool(
            "rustc",
            root,
            search_path,
            discovery_environment,
            state,
            rustup_home,
            state.source,
            (*forbidden_tools, control_root),
        )
        cargo_version = command_output(
            [tool_invocation_path(cargo_tool), "-Vv"],
            state.home,
            discovery_environment,
        )
        rustc_version = command_output(
            [tool_invocation_path(rustc_tool), "-Vv"],
            state.home,
            discovery_environment,
        )
        observed_rust_release = rustc_release(rustc_version)
        if observed_rust_release != args.rust_release:
            raise ValueError(
                f"rustc release mismatch: expected {args.rust_release}, "
                f"observed {observed_rust_release}"
            )
        observed_cargo_release = cargo_release(cargo_version)
        if observed_cargo_release != args.rust_release:
            raise ValueError(
                f"cargo release mismatch: expected {args.rust_release}, "
                f"observed {observed_cargo_release}"
            )
        environment = minimal_environment(
            root,
            state.source,
            target_dir,
            args.jobs,
            state.cargo_home,
            state.rustup_home,
            state.root,
            Path(tool_invocation_path(rustc_tool)),
            git_revision,
        )
        expose_private_tools(
            state,
            {"cargo": cargo_tool, "git": git_tool, "rustc": rustc_tool},
            environment,
        )
        target_initial = validate_writable_tree(
            target_dir, label="--target-dir"
        )
        private_cargo_input = validate_writable_tree(
            state.cargo_home, label="private Cargo cache"
        )
        private_rustup_input = validate_writable_tree(
            state.rustup_home, label="private Rustup tree"
        )
        source_execution_input = bounded_tree_fingerprint(
            state.source, reject_hardlinks=True
        )
        snapshot_lock = state.source / "Cargo.lock"
        snapshot_lock_sha256 = sha256_bytes(
            _read_regular_stable(snapshot_lock, snapshot_lock.lstat())
        )
        make_source_read_only(state.source)
        assert control_source is not None
        control_input_identity = {
            "git_revision": control_commit,
            "qualification_path": qualification_relative.replace(os.sep, "/"),
            "source": {
                "bytes": control_source.bytes,
                "deleted": control_source.deleted,
                "files": control_source.files,
                "sha256": control_source.sha256,
            },
        }
        input_manifest = capture_input_manifest(
            root,
            cargo_args,
            args.jobs,
            args.label,
            args.reuse_target,
            environment,
            cargo_tool,
            rustc_tool,
            git_tool,
            cargo_lock_sha256=authenticated_lock.sha256,
            cargo_lock_bytes=authenticated_lock.size,
            qualification_sha256=authenticated_qualification.sha256,
            qualification_bytes=authenticated_qualification.size,
            qualification_artifact_id=args.qualification_artifact_id,
            qualification_reviewed_by=args.qualification_reviewed_by,
            cargo_cache_bundle_sha256=args.cargo_cache_bundle_sha256,
            cargo_cache_bundle_bytes=args.cargo_cache_bundle_bytes,
            cargo_cache_tree=expected_cargo_cache_tree,
            manifest_tree=manifest_tree,
            safe_cwd=state.source,
            source_paths=source_paths,
            source=captured_source,
            git_revision=git_revision,
            cargo_cache=cargo_cache_input,
            rustup_tree=rustup_input,
            target_initial=target_initial,
            path_identity=search_path,
            cargo_version=cargo_version,
            rustc_version=rustc_version,
            control_identity=control_input_identity,
        )
        if snapshot_lock_sha256 != authenticated_lock.sha256:
            raise ValueError("source snapshot Cargo.lock is not the authenticated lock")
        input_manifest["required_rust_release"] = args.rust_release
        input_manifest["execution_source"] = tree_fingerprint_json(
            source_execution_input
        )
        input_manifest["private_cargo_input"] = tree_fingerprint_json(
            private_cargo_input
        )
        input_manifest["private_rustup_input"] = tree_fingerprint_json(
            private_rustup_input
        )
        assert_authenticated_lock_unchanged(authenticated_lock)
        assert_snapshot_git_unchanged(
            snapshot=state.source,
            git=tool_invocation_path(git_tool),
            expected_commit=args.source_commit,
            safe_cwd=state.home,
            environment=discovery_environment,
        )
        assert_authenticated_file_unchanged(
            authenticated_qualification,
            label="--qualification",
            maximum_bytes=_MAX_QUALIFICATION_BYTES,
        )
        pre_child_paths = require_clean_source_at_commit(
            root,
            discovery_environment,
            tool_invocation_path(git_tool),
            state.home,
            args.source_commit,
        )
        pre_child_source = source_fingerprint(
            root,
            pre_child_paths,
            expected_identity=caller_root_identity,
            reject_hardlinks=True,
            gitlinks=source_gitlinks,
        )
        if pre_child_paths != source_paths or pre_child_source != captured_source:
            raise ValueError("repository source changed before the Cargo command")
        if control_root != root:
            validate_git_worktree(
                control_root,
                discovery_environment,
                tool_invocation_path(git_tool),
                state.home,
            )
        pre_control_paths = require_clean_source_at_commit(
            control_root,
            discovery_environment,
            tool_invocation_path(git_tool),
            state.home,
            control_commit,
        )
        pre_control_source = source_fingerprint(
            control_root,
            pre_control_paths,
            expected_identity=caller_control_identity,
            reject_hardlinks=True,
            gitlinks=control_gitlinks,
        )
        if (
            pre_control_paths != control_paths
            or pre_control_source != control_source
        ):
            raise ValueError("control source changed before the Cargo command")
        if cargo_cache_tree_fingerprint(
            cargo_home,
            expected_identity=caller_cargo_identity,
            reject_hardlinks=False,
        ) != expected_cargo_cache_tree:
            raise ValueError("prepared Cargo cache changed before the Cargo command")
        cargo_target.assert_no_ancestor_cargo_config(state.source)
        reserved_descriptors = reserve_report_paths(out)
        reserved_identities = reserved_report_identities(reserved_descriptors)
        execution_args = cargo_execution_args(cargo_args, root, state.source)
        command = [tool_invocation_path(cargo_tool), *execution_args]
        report_descriptor, message_descriptor, stderr_descriptor = reserved_descriptors
    except (OSError, ValueError, subprocess.SubprocessError) as error:
        if reserved_descriptors is not None:
            if reserved_identities is None:
                try:
                    reserved_identities = reserved_report_identities(
                        reserved_descriptors
                    )
                except OSError:
                    pass
            for descriptor in reserved_descriptors:
                try:
                    os.close(descriptor)
                except OSError:
                    pass
            if out is not None and reserved_identities is not None:
                try:
                    remove_reserved_report_paths(out, reserved_identities)
                except (OSError, ValueError) as cleanup:
                    print(
                        "profile_cargo_build: report cleanup failed: "
                        f"{cleanup}",
                        file=sys.stderr,
                    )
        cleanup_error: Exception | None = None
        if state is not None:
            try:
                remove_private_state(state)
            except (OSError, ValueError) as cleanup:
                cleanup_error = cleanup
        print(f"profile_cargo_build: {error}", file=sys.stderr)
        if cleanup_error is not None:
            print(
                f"profile_cargo_build: private state cleanup failed: {cleanup_error}",
                file=sys.stderr,
            )
        return 2

    input_sha256 = sha256_bytes(canonical_json_bytes(input_manifest))

    assert state is not None and out is not None and reserved_identities is not None
    _, message_log, stderr_log = report_paths(out)
    print(
        "profile_cargo_build: "
        f"input={input_sha256} mode={input_manifest['profile_mode']} "
        f"command={' '.join(command)}",
        file=sys.stderr,
    )

    usage_before = resource.getrusage(resource.RUSAGE_CHILDREN)
    started_at_unix_ns = time.time_ns()
    started_ns = time.monotonic_ns()
    units_by_key: dict[bytes, dict[str, Any]] = {}
    unit_freshness: dict[bytes, bool] = {}
    messages = None
    errors = None
    try:
        messages = os.fdopen(message_descriptor, "wb")
        message_descriptor = -1
        errors = os.fdopen(stderr_descriptor, "w", encoding="utf-8")
        stderr_descriptor = -1
    except OSError as error:
        if messages is not None:
            messages.close()
        elif message_descriptor >= 0:
            os.close(message_descriptor)
        if errors is not None:
            errors.close()
        elif stderr_descriptor >= 0:
            os.close(stderr_descriptor)
        os.close(report_descriptor)
        try:
            remove_reserved_report_paths(out, reserved_identities)
        except (OSError, ValueError) as cleanup:
            print(
                f"profile_cargo_build: report cleanup failed: {cleanup}",
                file=sys.stderr,
            )
        try:
            remove_private_state(state)
        except (OSError, ValueError) as cleanup:
            print(
                f"profile_cargo_build: private state cleanup failed: {cleanup}",
                file=sys.stderr,
            )
        print(f"profile_cargo_build: {error}", file=sys.stderr)
        return 2
    assert messages is not None and errors is not None
    try:
        with messages, errors:
            assert authenticated_qualification is not None
            assert_authenticated_file_unchanged(
                authenticated_qualification,
                label="--qualification",
                maximum_bytes=_MAX_QUALIFICATION_BYTES,
            )
            if cargo_cache_tree_fingerprint(
                cargo_home,
                expected_identity=caller_cargo_identity,
                reject_hardlinks=False,
            ) != expected_cargo_cache_tree:
                raise ValueError("prepared Cargo cache changed before Cargo started")
            cargo_target.assert_no_ancestor_cargo_config(state.source)
            assert_snapshot_git_unchanged(
                snapshot=state.source,
                git=tool_invocation_path(git_tool),
                expected_commit=args.source_commit,
                safe_cwd=state.home,
                environment=discovery_environment,
            )
            verify_isolated_tool("cargo", cargo_tool, search_path)
            verify_isolated_tool("rustc", rustc_tool, search_path)
            if command_output(
                [tool_invocation_path(cargo_tool), "-Vv"],
                state.home,
                discovery_environment,
            ) != cargo_version:
                raise ValueError("cargo identity output changed before Cargo started")
            if command_output(
                [tool_invocation_path(rustc_tool), "-Vv"],
                state.home,
                discovery_environment,
            ) != rustc_version:
                raise ValueError("rustc identity output changed before Cargo started")
            process = subprocess.Popen(
                command,
                cwd=state.source,
                env=environment,
                stdout=subprocess.PIPE,
                stderr=errors,
            )
            assert process.stdout is not None
            message_error: str | None = None
            discarding_oversized_line = False
            retained_message_bytes = 0
            while True:
                line = process.stdout.readline(_MAX_CARGO_MESSAGE_LINE_BYTES + 1)
                if not line:
                    break
                if retained_message_bytes + len(line) <= _MAX_CARGO_MESSAGE_LOG_BYTES:
                    messages.write(line)
                    retained_message_bytes += len(line)
                elif message_error is None:
                    message_error = "Cargo message stream exceeds its aggregate byte limit"
                ends_line = line.endswith(b"\n")
                if len(line) > _MAX_CARGO_MESSAGE_LINE_BYTES or not ends_line:
                    if message_error is None:
                        message_error = (
                            "Cargo message stream contains an unterminated or oversized line"
                        )
                    discarding_oversized_line = not ends_line
                    continue
                if discarding_oversized_line:
                    discarding_oversized_line = False
                    continue
                try:
                    message = json.loads(line)
                except (UnicodeDecodeError, json.JSONDecodeError):
                    continue
                if not isinstance(message, dict):
                    continue
                try:
                    unit = artifact_unit(message)
                except (TypeError, ValueError) as error:
                    if message_error is None:
                        message_error = f"invalid Cargo compiler-artifact message: {error}"
                    continue
                if unit is None:
                    continue
                try:
                    unit_key = canonical_json_bytes(unit)
                except (TypeError, ValueError) as error:
                    if message_error is None:
                        message_error = f"invalid Cargo compiler-unit identity: {error}"
                    continue
                units_by_key[unit_key] = unit
                unit_freshness[unit_key] = unit_freshness.get(
                    unit_key, True
                ) and bool(message.get("fresh", False))
            returncode = process.wait()
            if message_error is not None:
                raise ValueError(message_error)
            cargo_target.assert_no_ancestor_cargo_config(state.source)
            assert authenticated_lock is not None
            assert_authenticated_lock_unchanged(authenticated_lock)
            assert authenticated_qualification is not None
            assert_authenticated_file_unchanged(
                authenticated_qualification,
                label="--qualification",
                maximum_bytes=_MAX_QUALIFICATION_BYTES,
            )
            if cargo_cache_tree_fingerprint(
                cargo_home,
                expected_identity=caller_cargo_identity,
                reject_hardlinks=False,
            ) != expected_cargo_cache_tree:
                raise ValueError("prepared Cargo cache changed during Cargo")
    except (OSError, ValueError, subprocess.SubprocessError) as error:
        os.close(report_descriptor)
        try:
            remove_reserved_report_paths(out, reserved_identities)
        except (OSError, ValueError) as cleanup:
            print(
                f"profile_cargo_build: report cleanup failed: {cleanup}",
                file=sys.stderr,
            )
        try:
            remove_private_state(state)
        except (OSError, ValueError) as cleanup:
            print(
                f"profile_cargo_build: private state cleanup failed: {cleanup}",
                file=sys.stderr,
            )
        print(f"profile_cargo_build: {error}", file=sys.stderr)
        return 2
    elapsed_ns = time.monotonic_ns() - started_ns
    ended_at_unix_ns = time.time_ns()
    usage_after = resource.getrusage(resource.RUSAGE_CHILDREN)

    post_input_manifest: dict[str, Any] | None = None
    input_capture_error: str | None = None
    try:
        cargo_target.assert_no_ancestor_cargo_config(state.source)
        verify_isolated_tool("cargo", cargo_tool, search_path)
        verify_isolated_tool("rustc", rustc_tool, search_path)
        verify_isolated_tool("git", git_tool, search_path)
        validate_git_worktree(
            root,
            environment,
            tool_invocation_path(git_tool),
            state.home,
        )
        if control_root != root:
            validate_git_worktree(
                control_root,
                environment,
                tool_invocation_path(git_tool),
                state.home,
            )
        post_source_paths = require_clean_source_at_commit(
            root,
            environment,
            tool_invocation_path(git_tool),
            state.home,
            args.source_commit,
        )
        if "Cargo.lock" in post_source_paths or os.path.lexists(root / "Cargo.lock"):
            raise ValueError("workspace Cargo.lock appeared during the Cargo command")
        post_source = source_fingerprint(
            root,
            post_source_paths,
            expected_identity=caller_root_identity,
            reject_hardlinks=True,
            gitlinks=source_gitlinks,
        )
        post_manifest_tree = cargo_manifest_tree_fingerprint(
            root,
            post_source_paths,
            expected_identity=caller_root_identity,
        )
        if manifest_tree is None or post_manifest_tree != manifest_tree:
            raise ValueError("Cargo manifest tree changed during the Cargo command")
        post_revision = closed_git_revision(
            root, environment, tool_invocation_path(git_tool), state.home
        )
        if post_revision != args.source_commit:
            raise ValueError("source commit changed during the Cargo command")
        post_control_paths = require_clean_source_at_commit(
            control_root,
            environment,
            tool_invocation_path(git_tool),
            state.home,
            control_commit,
        )
        post_control_source = source_fingerprint(
            control_root,
            post_control_paths,
            expected_identity=caller_control_identity,
            reject_hardlinks=True,
            gitlinks=control_gitlinks,
        )
        if post_control_paths != control_paths:
            raise ValueError("control source inventory changed during the Cargo command")
        assert authenticated_lock is not None
        assert_authenticated_lock_unchanged(authenticated_lock)
        assert_snapshot_git_unchanged(
            snapshot=state.source,
            git=tool_invocation_path(git_tool),
            expected_commit=args.source_commit,
            safe_cwd=state.home,
            environment=environment,
        )
        assert authenticated_qualification is not None
        assert_authenticated_file_unchanged(
            authenticated_qualification,
            label="--qualification",
            maximum_bytes=_MAX_QUALIFICATION_BYTES,
        )
        post_snapshot_lock = state.source / "Cargo.lock"
        if sha256_bytes(
            _read_regular_stable(post_snapshot_lock, post_snapshot_lock.lstat())
        ) != authenticated_lock.sha256:
            raise ValueError("source snapshot Cargo.lock changed during Cargo")
        post_cargo_cache = bounded_tree_fingerprint(
            cargo_home,
            ("git", "registry"),
            expected_identity=caller_cargo_identity,
            reject_hardlinks=False,
        )
        if cargo_cache_tree_fingerprint(
            cargo_home,
            expected_identity=caller_cargo_identity,
            reject_hardlinks=False,
        ) != expected_cargo_cache_tree:
            raise ValueError("prepared Cargo cache changed during the Cargo command")
        post_rustup_tree = bounded_tree_fingerprint(
            rustup_home,
            expected_identity=caller_rustup_identity,
            reject_hardlinks=True,
        )
        post_cargo_version = command_output(
            [tool_invocation_path(cargo_tool), "-Vv"],
            state.home,
            discovery_environment,
        )
        post_rustc_version = command_output(
            [tool_invocation_path(rustc_tool), "-Vv"],
            state.home,
            discovery_environment,
        )
        if rustc_release(post_rustc_version) != args.rust_release:
            raise ValueError("rustc release changed during the Cargo command")
        if cargo_release(post_cargo_version) != args.rust_release:
            raise ValueError("cargo release changed during the Cargo command")
        post_input_manifest = capture_input_manifest(
            root,
            cargo_args,
            args.jobs,
            args.label,
            args.reuse_target,
            environment,
            cargo_tool,
            rustc_tool,
            git_tool,
            cargo_lock_sha256=authenticated_lock.sha256,
            cargo_lock_bytes=authenticated_lock.size,
            qualification_sha256=authenticated_qualification.sha256,
            qualification_bytes=authenticated_qualification.size,
            qualification_artifact_id=args.qualification_artifact_id,
            qualification_reviewed_by=args.qualification_reviewed_by,
            cargo_cache_bundle_sha256=args.cargo_cache_bundle_sha256,
            cargo_cache_bundle_bytes=args.cargo_cache_bundle_bytes,
            cargo_cache_tree=expected_cargo_cache_tree,
            manifest_tree=post_manifest_tree,
            safe_cwd=state.source,
            source_paths=post_source_paths,
            source=post_source,
            git_revision=post_revision,
            cargo_cache=post_cargo_cache,
            rustup_tree=post_rustup_tree,
            target_initial=target_initial,
            path_identity=search_path,
            cargo_version=post_cargo_version,
            rustc_version=post_rustc_version,
            control_identity={
                "git_revision": control_commit,
                "qualification_path": qualification_relative.replace(
                    os.sep, "/"
                ),
                "source": {
                    "bytes": post_control_source.bytes,
                    "deleted": post_control_source.deleted,
                    "files": post_control_source.files,
                    "sha256": post_control_source.sha256,
                },
            },
        )
        post_input_manifest["required_rust_release"] = args.rust_release
        post_input_manifest["execution_source"] = tree_fingerprint_json(
            bounded_tree_fingerprint(state.source, reject_hardlinks=True)
        )
        post_input_manifest["private_cargo_input"] = tree_fingerprint_json(
            private_cargo_input
        )
        post_input_manifest["private_rustup_input"] = tree_fingerprint_json(
            validate_writable_tree(
                state.rustup_home, label="private Rustup tree"
            )
        )
    except (OSError, ValueError, subprocess.SubprocessError) as error:
        input_capture_error = f"{type(error).__name__}: {error}"

    if post_input_manifest is None:
        changed_fields = ["post_input_capture"]
        post_input_sha256 = None
    else:
        changed_fields = changed_input_fields(input_manifest, post_input_manifest)
        post_input_sha256 = sha256_bytes(canonical_json_bytes(post_input_manifest))
    input_stable = not changed_fields

    cleanup_error: str | None = None
    try:
        remove_private_state(state)
    except (OSError, ValueError) as error:
        cleanup_error = f"{type(error).__name__}: {error}"
        if "private_state_cleanup" not in changed_fields:
            changed_fields.append("private_state_cleanup")
            changed_fields.sort()
        input_stable = False

    unit_keys = sorted(units_by_key)
    units = [units_by_key[key] for key in unit_keys]
    fresh_units = sum(unit_freshness[key] for key in unit_keys)
    compiled_units = len(units) - fresh_units
    unit_inventory_sha256 = sha256_bytes(canonical_json_bytes(units))
    try:
        target_final = validate_writable_tree(target_dir, label="--target-dir")
        validate_reserved_report_paths(out, reserved_identities)
        message_log_bytes, message_log_sha256 = _hash_regular_stable(
            message_log, message_log.lstat()
        )
        report = {
            "schema_version": SCHEMA_VERSION,
            "valid": returncode == 0 and input_stable,
            "input": input_manifest,
            "input_sha256": input_sha256,
            "input_validation": {
                "changed_fields": changed_fields,
                "error": input_capture_error,
                "post_input": post_input_manifest,
                "post_input_sha256": post_input_sha256,
                "private_state_cleanup_error": cleanup_error,
                "stable": input_stable,
            },
            "result": {
                "compiled_units": compiled_units,
                "ended_at_unix_ns": ended_at_unix_ns,
                "elapsed_ns": elapsed_ns,
                "fresh_units": fresh_units,
                "max_rss_raw_before": usage_before.ru_maxrss,
                "max_rss_raw": usage_after.ru_maxrss,
                "max_rss_unit": "bytes" if sys.platform == "darwin" else "KiB",
                "message_log": message_log.name,
                "message_log_bytes": message_log_bytes,
                "message_log_sha256": message_log_sha256,
                "platform": platform.platform(),
                "returncode": returncode,
                "stderr_log": stderr_log.name,
                "started_at_unix_ns": started_at_unix_ns,
                "system_cpu_seconds": usage_after.ru_stime - usage_before.ru_stime,
                "target_final": tree_fingerprint_json(target_final),
                "timings_html": timing_html(target_dir),
                "unit_identity": COMPILE_UNIT_IDENTITY,
                "unit_inventory": units,
                "unit_inventory_sha256": unit_inventory_sha256,
                "user_cpu_seconds": usage_after.ru_utime - usage_before.ru_utime,
            },
        }
        with os.fdopen(report_descriptor, "w", encoding="utf-8") as report_output:
            report_descriptor = -1
            write_json_stream(report_output, report)
        validate_reserved_report_paths(out, reserved_identities)
    except (OSError, ValueError) as error:
        if report_descriptor >= 0:
            os.close(report_descriptor)
        try:
            remove_reserved_report_paths(out, reserved_identities)
        except (OSError, ValueError) as cleanup:
            print(
                f"profile_cargo_build: report cleanup failed: {cleanup}",
                file=sys.stderr,
            )
        print(f"profile_cargo_build: {error}", file=sys.stderr)
        return 2
    if cleanup_error is not None:
        profiler_returncode = 2
    else:
        profiler_returncode = (
            INPUT_DRIFT_EXIT_CODE
            if returncode == 0 and not input_stable
            else returncode
        )
    print(
        "profile_cargo_build: "
        f"returncode={returncode} elapsed_ns={elapsed_ns} "
        f"compiled={compiled_units} fresh={fresh_units} "
        f"units={unit_inventory_sha256} input_stable={input_stable} report={out}",
        file=sys.stderr,
    )
    if not input_stable:
        print(
            "profile_cargo_build: report invalidated by input drift: "
            + ", ".join(changed_fields),
            file=sys.stderr,
        )
    return profiler_returncode


if __name__ == "__main__":
    raise SystemExit(main())
