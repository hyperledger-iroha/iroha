#!/usr/bin/env python3
"""Run ordinary Cargo CI lanes in a portable authenticated snapshot.

This runner is the Windows counterpart to ``run_authenticated_cargo.py``.
It deliberately does not import the Unix descriptor-anchored profiler.  The
source snapshot is reconstructed from the requested Git commit's objects,
then supplied with a minimal, self-contained Git database so repository tests
which use read-only commands such as ``git ls-files`` keep working.

Compile-unit profiling remains a Unix/self-hosted operation.  A pending lock
qualification is rejected before this program resolves or executes any tool.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import re
import secrets
import shutil
import stat
import subprocess
import sys
import tempfile
import unicodedata
from dataclasses import dataclass
from pathlib import Path, PurePosixPath
from typing import Any, BinaryIO, Iterable, Sequence

import authenticated_cargo_target as cargo_target


SCHEMA_VERSION = 1
QUALIFICATION_STATUS = "qualified"
REQUIRED_RUST_RELEASE = "1.93.1"
MAX_QUALIFICATION_BYTES = 64 * 1024
MAX_LOCK_BYTES = 16 * 1024 * 1024
MAX_CACHE_BUNDLE_BYTES = 8 * 1024 * 1024 * 1024
MAX_SOURCE_RECORDS = 250_000
MAX_CACHE_RECORDS = 250_000
MAX_SOURCE_FILE_BYTES = 4 * 1024 * 1024 * 1024
MAX_SOURCE_BYTES = 64 * 1024 * 1024 * 1024
MAX_PATH_BYTES = 4096
MAX_PATH_DEPTH = 128
ENV_NAME = re.compile(r"[A-Z][A-Z0-9_]*\Z")
LOWER_SHA256 = re.compile(r"[0-9a-f]{64}\Z")
LOWER_COMMIT = re.compile(r"[0-9a-f]{40}\Z")
WINDOWS_FORBIDDEN_CHARACTERS = frozenset('<>:"\\|?*')
WINDOWS_RESERVED_NAMES = frozenset(
    {"CON", "PRN", "AUX", "NUL"}
    | {f"COM{number}" for number in range(1, 10)}
    | {f"LPT{number}" for number in range(1, 10)}
)
FORBIDDEN_PASSTHROUGH = frozenset(
    {
        "CARGO",
        "CARGO_HOME",
        "CARGO_NET_OFFLINE",
        "CARGO_TARGET_DIR",
        "HOME",
        "IROHA_GIT_COMMIT_HASH",
        "RUSTC",
        "RUSTFLAGS",
        "RUSTUP_AUTO_INSTALL",
        "RUSTUP_HOME",
        "TEMP",
        "TMP",
        "TMPDIR",
        "USERPROFILE",
        "VERGEN_GIT_SHA",
    }
)
LOCK_REQUIRED_SUBCOMMANDS = frozenset(
    {
        "build",
        "check",
        "clippy",
        "doc",
        "llvm-cov",
        "metadata",
        "run",
        "test",
    }
)
SUPPORTED_CARGO_SUBCOMMANDS = LOCK_REQUIRED_SUBCOMMANDS | frozenset({"fmt"})
RUST_CI_CHECKS = ("clippy", "build", "test", "doc")
PACKAGE_NAME_CHARACTERS = frozenset(
    "-_0123456789abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ"
)
WINDOWS_HOST_ENVIRONMENT = (
    "COMSPEC",
    "NUMBER_OF_PROCESSORS",
    "OS",
    "PATH",
    "PATHEXT",
    "PROCESSOR_ARCHITECTURE",
    "PROCESSOR_IDENTIFIER",
    "PROCESSOR_LEVEL",
    "PROCESSOR_REVISION",
    "SYSTEMDRIVE",
    "SYSTEMROOT",
    "WINDIR",
)
WINDOWS_TOOLCHAIN_ENVIRONMENT = (
    "DEVENVDIR",
    "EXTENSIONSDKDIR",
    "FRAMEWORK40VERSION",
    "FRAMEWORKDIR",
    "FRAMEWORKDIR32",
    "FRAMEWORKVERSION",
    "FRAMEWORKVERSION32",
    "INCLUDE",
    "LIB",
    "LIBPATH",
    "NETFXSDKDIR",
    "UCRTVERSION",
    "UNIVERSALCRTSDKDIR",
    "VCIDEINSTALLDIR",
    "VCINSTALLDIR",
    "VCTOOLSINSTALLDIR",
    "VCTOOLSREDISTDIR",
    "VCTOOLSVERSION",
    "VSINSTALLDIR",
    "VISUALSTUDIOVERSION",
    "WINDOWSLIBPATH",
    "WINDOWSSDKBINPATH",
    "WINDOWSSDKDIR",
    "WINDOWSSDKLIBVERSION",
    "WINDOWSSDKVERSION",
    "__DOTNET_ADD_64BIT",
    "__DOTNET_PREFERRED_BITNESS",
    "__VSCMD_PREINIT_PATH",
    "__VSCMD_SCRIPT_ERR_COUNT",
    "__VSCMD_VER",
)
STABLE_STAT_FIELDS = (
    "st_dev",
    "st_ino",
    "st_mode",
    "st_nlink",
    "st_size",
    "st_mtime_ns",
    "st_ctime_ns",
)


@dataclass(frozen=True)
class StableFile:
    """Bytes and opening identity of one authenticated regular file."""

    path: Path
    payload: bytes
    sha256: str
    identity: tuple[int, ...]


@dataclass(frozen=True)
class Qualification:
    """Reviewed lock, source-manifest, and toolchain identity."""

    artifact_id: str
    cargo_cache_bundle_bytes: int
    cargo_cache_bundle_sha256: str
    cargo_cache_tree_bytes: int
    cargo_cache_tree_files: int
    cargo_cache_tree_records: int
    cargo_cache_tree_sha256: str
    cargo_lock_bytes: int
    cargo_lock_sha256: str
    manifest_tree_sha256: str
    reviewed_by: str
    rust_release: str


@dataclass(frozen=True)
class QualificationRecord:
    """Parsed qualification plus its complete checked-file identity."""

    value: Qualification
    source: StableFile


@dataclass(frozen=True)
class GitEntry:
    """One validated leaf from the requested Git tree."""

    mode: str
    oid: str
    path: str
    size: int
    sha256: str | None = None

    @property
    def logical_kind(self) -> str:
        if self.mode == "120000":
            return "symlink"
        if self.mode == "160000":
            return "gitlink"
        return "file"

    @property
    def executable(self) -> bool:
        return self.mode == "100755"


@dataclass(frozen=True)
class SourceFingerprint:
    """Canonical content identity for Git-selected source files."""

    sha256: str
    files: int
    bytes: int
    deleted: int = 0


@dataclass(frozen=True)
class TreeFingerprint:
    """Portable content identity for a materialized directory tree."""

    sha256: str
    records: int
    files: int
    bytes: int


@dataclass(frozen=True)
class ToolIdentity:
    """Canonical path and content digest for one executable launcher."""

    name: str
    path: Path
    sha256: str
    launcher_path: Path | None = None
    launcher_sha256: str | None = None


@dataclass(frozen=True)
class OwnedState:
    """Invocation-owned temporary directory and its cleanup token."""

    path: Path
    identity: tuple[int, int]
    token: str


def canonical_json_bytes(value: Any) -> bytes:
    """Encode deterministic compact JSON for hashing."""

    return json.dumps(
        value, ensure_ascii=False, sort_keys=True, separators=(",", ":")
    ).encode("utf-8")


def sha256_bytes(payload: bytes) -> str:
    """Return the lowercase SHA-256 digest of ``payload``."""

    return hashlib.sha256(payload).hexdigest()


def _stat_identity(value: os.stat_result) -> tuple[int, ...]:
    return tuple(int(getattr(value, field)) for field in STABLE_STAT_FIELDS)


def _directory_identity(path: Path) -> tuple[int, int]:
    metadata = path.lstat()
    if not stat.S_ISDIR(metadata.st_mode) or path.is_symlink():
        raise ValueError(f"expected a non-symlink directory: {path}")
    return int(metadata.st_dev), int(metadata.st_ino)


def _same_canonical_path(left: Path, right: Path) -> bool:
    return os.path.normcase(str(left)) == os.path.normcase(str(right))


def read_stable_file(
    path: Path,
    *,
    label: str,
    max_bytes: int,
    required_name: str | None = None,
    allow_empty: bool = False,
    require_single_link: bool = True,
) -> StableFile:
    """Read a canonical, single-link regular file and detect path races."""

    argument = path.absolute()
    resolved = argument.resolve(strict=True)
    if not _same_canonical_path(argument, resolved):
        raise ValueError(f"{label} must be a canonical non-symlink path")
    if required_name is not None and resolved.name != required_name:
        raise ValueError(f"{label} must end in {required_name}")
    flags = os.O_RDONLY | getattr(os, "O_BINARY", 0)
    flags |= getattr(os, "O_CLOEXEC", 0) | getattr(os, "O_NOFOLLOW", 0)
    descriptor = os.open(resolved, flags)
    try:
        before = os.fstat(descriptor)
        if not stat.S_ISREG(before.st_mode):
            raise ValueError(f"{label} must be a regular file")
        if require_single_link and before.st_nlink != 1:
            raise ValueError(f"{label} must be singly linked")
        if (not allow_empty and before.st_size <= 0) or before.st_size > max_bytes:
            raise ValueError(f"{label} has an invalid byte length")
        chunks: list[bytes] = []
        observed = 0
        while True:
            chunk = os.read(descriptor, min(1024 * 1024, max_bytes + 1 - observed))
            if not chunk:
                break
            observed += len(chunk)
            if observed > max_bytes:
                raise ValueError(f"{label} exceeds its byte limit")
            chunks.append(chunk)
        after = os.fstat(descriptor)
    finally:
        os.close(descriptor)
    identity = _stat_identity(before)
    if identity != _stat_identity(after):
        raise ValueError(f"{label} changed while it was read")
    named = os.stat(resolved, follow_symlinks=False)
    if identity != _stat_identity(named):
        raise ValueError(f"{label} path changed while it was read")
    payload = b"".join(chunks)
    if len(payload) != before.st_size:
        raise ValueError(f"{label} changed length while it was read")
    return StableFile(resolved, payload, sha256_bytes(payload), identity)


def hash_stable_file(
    path: Path,
    *,
    label: str,
    max_bytes: int,
    allow_empty: bool = False,
    require_single_link: bool = True,
) -> tuple[int, str]:
    """Hash a stable regular file incrementally without retaining its payload."""

    argument = path.absolute()
    resolved = argument.resolve(strict=True)
    if not _same_canonical_path(argument, resolved):
        raise ValueError(f"{label} must be a canonical non-symlink path")
    flags = os.O_RDONLY | getattr(os, "O_BINARY", 0)
    flags |= getattr(os, "O_CLOEXEC", 0) | getattr(os, "O_NOFOLLOW", 0)
    descriptor = os.open(resolved, flags)
    try:
        before = os.fstat(descriptor)
        if not stat.S_ISREG(before.st_mode):
            raise ValueError(f"{label} must be a regular file")
        if require_single_link and before.st_nlink != 1:
            raise ValueError(f"{label} must be singly linked")
        if (not allow_empty and before.st_size <= 0) or before.st_size > max_bytes:
            raise ValueError(f"{label} has an invalid byte length")
        digest = hashlib.sha256()
        observed = 0
        while True:
            chunk = os.read(descriptor, min(1024 * 1024, max_bytes + 1 - observed))
            if not chunk:
                break
            observed += len(chunk)
            if observed > max_bytes:
                raise ValueError(f"{label} exceeds its byte limit")
            digest.update(chunk)
        after = os.fstat(descriptor)
    finally:
        os.close(descriptor)
    identity = _stat_identity(before)
    if identity != _stat_identity(after):
        raise ValueError(f"{label} changed while it was read")
    named = os.stat(resolved, follow_symlinks=False)
    if identity != _stat_identity(named) or observed != before.st_size:
        raise ValueError(f"{label} changed while it was read")
    return observed, digest.hexdigest()


def _require_sha256(value: Any, field: str) -> str:
    if not isinstance(value, str) or LOWER_SHA256.fullmatch(value) is None:
        raise ValueError(f"{field} must be a lowercase 64-character SHA-256")
    return value


def load_qualification(path: Path) -> QualificationRecord:
    """Read a reviewed qualification without resolving or running any tool."""

    source = read_stable_file(
        path, label="--qualification", max_bytes=MAX_QUALIFICATION_BYTES
    )
    try:
        raw = json.loads(source.payload.decode("utf-8", errors="strict"))
    except (UnicodeDecodeError, json.JSONDecodeError) as error:
        raise ValueError(f"cannot read qualification: {error}") from error
    expected_keys = {
        "cargo_cache",
        "cargo_lock",
        "manifest_tree_sha256",
        "qualification",
        "required_rust_release",
        "review",
        "schema_version",
    }
    if not isinstance(raw, dict) or set(raw) != expected_keys:
        raise ValueError("qualification must contain exactly the reviewed schema fields")
    if raw.get("schema_version") != SCHEMA_VERSION:
        raise ValueError(f"qualification schema_version must be {SCHEMA_VERSION}")
    if raw.get("qualification") != QUALIFICATION_STATUS:
        raise ValueError(
            "reviewed external Cargo.lock metadata is unavailable; "
            "qualification must be 'qualified'"
        )
    if raw.get("required_rust_release") != REQUIRED_RUST_RELEASE:
        raise ValueError(f"qualification must require Rust {REQUIRED_RUST_RELEASE}")
    lock = raw.get("cargo_lock")
    cache = raw.get("cargo_cache")
    review = raw.get("review")
    if (
        not isinstance(lock, dict)
        or set(lock) != {"bytes", "sha256"}
        or not isinstance(review, dict)
        or set(review) != {"artifact_id", "reviewed_by"}
    ):
        raise ValueError("qualification cargo_lock and review have invalid fields")
    if (
        not isinstance(cache, dict)
        or set(cache) != {"bundle", "tree"}
        or not isinstance(cache.get("bundle"), dict)
        or set(cache["bundle"]) != {"bytes", "sha256"}
        or not isinstance(cache.get("tree"), dict)
        or set(cache["tree"]) != {"bytes", "files", "records", "sha256"}
    ):
        raise ValueError("qualification cargo_cache has invalid fields")
    lock_bytes = lock.get("bytes")
    if (
        not isinstance(lock_bytes, int)
        or isinstance(lock_bytes, bool)
        or lock_bytes <= 0
        or lock_bytes > MAX_LOCK_BYTES
    ):
        raise ValueError("qualification cargo_lock.bytes must be valid and positive")
    artifact_id = review.get("artifact_id")
    reviewed_by = review.get("reviewed_by")
    if (
        not isinstance(artifact_id, str)
        or re.fullmatch(r"[1-9][0-9]{0,19}", artifact_id) is None
    ):
        raise ValueError(
            "qualification review.artifact_id must be a canonical positive decimal ID"
        )
    if (
        not isinstance(reviewed_by, str)
        or not reviewed_by
        or reviewed_by != reviewed_by.strip()
        or len(reviewed_by) > 256
        or any(
            ord(character) < 0x21 or ord(character) > 0x7E
            for character in reviewed_by
        )
    ):
        raise ValueError(
            "qualification review.reviewed_by must be printable ASCII"
        )
    bundle_bytes = cache["bundle"].get("bytes")
    if (
        not isinstance(bundle_bytes, int)
        or isinstance(bundle_bytes, bool)
        or bundle_bytes <= 0
        or bundle_bytes > MAX_CACHE_BUNDLE_BYTES
    ):
        raise ValueError("qualification cargo_cache.bundle.bytes is invalid")
    cache_tree_integers: dict[str, int] = {}
    for field in ("bytes", "files", "records"):
        value = cache["tree"].get(field)
        if not isinstance(value, int) or isinstance(value, bool) or value <= 0:
            raise ValueError(f"qualification cargo_cache.tree.{field} is invalid")
        cache_tree_integers[field] = value
    if cache_tree_integers["bytes"] > MAX_SOURCE_BYTES:
        raise ValueError("qualification cargo_cache.tree.bytes exceeds its limit")
    if cache_tree_integers["records"] > MAX_CACHE_RECORDS:
        raise ValueError("qualification cargo_cache.tree.records exceeds its limit")
    if cache_tree_integers["records"] < cache_tree_integers["files"] + 2:
        raise ValueError("qualification cargo_cache.tree.records is inconsistent")
    value = Qualification(
        artifact_id=artifact_id,
        cargo_cache_bundle_bytes=bundle_bytes,
        cargo_cache_bundle_sha256=_require_sha256(
            cache["bundle"].get("sha256"), "cargo_cache.bundle.sha256"
        ),
        cargo_cache_tree_bytes=cache_tree_integers["bytes"],
        cargo_cache_tree_files=cache_tree_integers["files"],
        cargo_cache_tree_records=cache_tree_integers["records"],
        cargo_cache_tree_sha256=_require_sha256(
            cache["tree"].get("sha256"), "cargo_cache.tree.sha256"
        ),
        cargo_lock_bytes=lock_bytes,
        cargo_lock_sha256=_require_sha256(lock.get("sha256"), "cargo_lock.sha256"),
        manifest_tree_sha256=_require_sha256(
            raw.get("manifest_tree_sha256"), "manifest_tree_sha256"
        ),
        reviewed_by=reviewed_by,
        rust_release=REQUIRED_RUST_RELEASE,
    )
    return QualificationRecord(value, source)


def assert_qualification_unchanged(record: QualificationRecord) -> None:
    """Re-read the checked qualification and compare its full identity."""

    observed = load_qualification(record.source.path)
    if observed.source.identity != record.source.identity or observed != record:
        raise ValueError("qualification changed during corridor execution")


def read_authenticated_lock(path: Path, qualification: Qualification) -> StableFile:
    """Read and validate the reviewed canonical Cargo v4 lockfile."""

    lock = read_stable_file(
        path,
        label="--cargo-lock",
        max_bytes=MAX_LOCK_BYTES,
        required_name="Cargo.lock",
    )
    if len(lock.payload) != qualification.cargo_lock_bytes:
        raise ValueError("--cargo-lock byte length differs from qualification")
    if lock.sha256 != qualification.cargo_lock_sha256:
        raise ValueError("--cargo-lock SHA-256 differs from qualification")
    try:
        text = lock.payload.decode("utf-8", errors="strict")
    except UnicodeDecodeError as error:
        raise ValueError("--cargo-lock must be canonical UTF-8") from error
    header = text.split("[[package]]", 1)[0]
    if (
        "\x00" in text
        or "\r" in text
        or not text.endswith("\n")
        or re.search(r"(?m)^version = 4$", header) is None
        or "[[package]]\n" not in text
    ):
        raise ValueError("--cargo-lock must be a canonical Cargo v4 lockfile")
    return lock


def assert_stable_file_unchanged(opening: StableFile, *, label: str) -> None:
    """Re-read one file and require the opening identity and bytes."""

    observed = read_stable_file(
        opening.path,
        label=label,
        max_bytes=max(len(opening.payload), 1),
        required_name=opening.path.name if label == "--cargo-lock" else None,
        allow_empty=not opening.payload,
    )
    if observed.identity != opening.identity or observed.payload != opening.payload:
        raise ValueError(f"{label} changed during corridor execution")


def parse_args(argv: Sequence[str] | None = None) -> argparse.Namespace:
    """Parse the Windows ordinary-corridor command line."""

    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--root", type=Path, default=Path(__file__).resolve().parents[1]
    )
    parser.add_argument(
        "--qualification", type=Path, default=Path("ci/authenticated_cargo_lock.json")
    )
    parser.add_argument("--cargo-lock", type=Path, required=True)
    parser.add_argument("--source-commit", required=True)
    parser.add_argument("--target-dir", type=Path, required=True)
    parser.add_argument("--target-session", required=True)
    parser.add_argument("--evidence", type=Path, required=True)
    parser.add_argument("--pass-env", action="append", default=[])
    parser.add_argument(
        "--profile-label",
        help="Rejected: compile-unit profiling is Unix/self-hosted only.",
    )
    parser.add_argument("command", nargs=argparse.REMAINDER)
    args = parser.parse_args(argv)
    if args.command and args.command[0] == "--":
        args.command = args.command[1:]
    if not args.command:
        parser.error("a Cargo-bearing command is required after --")
    if LOWER_COMMIT.fullmatch(args.source_commit) is None:
        parser.error("--source-commit must be a lowercase 40-character commit")
    try:
        cargo_target.validate_target_session(args.target_session)
    except ValueError as error:
        parser.error(str(error))
    if args.profile_label is not None:
        parser.error("compile-unit profiling is unavailable on the Windows runner")
    duplicates = sorted(
        name for name in set(args.pass_env) if args.pass_env.count(name) > 1
    )
    if duplicates:
        parser.error(f"--pass-env names must be unique: {', '.join(duplicates)}")
    for name in args.pass_env:
        if ENV_NAME.fullmatch(name) is None or name in FORBIDDEN_PASSTHROUGH:
            parser.error(f"--pass-env is invalid or corridor-owned: {name}")
    return args


def _cargo_subcommand(command: Sequence[str]) -> tuple[int, str]:
    positions = [index for index, value in enumerate(command) if value == "cargo"]
    if len(positions) != 1:
        raise ValueError("command must contain exactly one literal cargo executable")
    cargo_index = positions[0]
    if cargo_index not in (0, 2) or (
        cargo_index == 2 and list(command[:2]) != ["mold", "--run"]
    ):
        raise ValueError("Cargo may be direct or exactly `mold --run cargo ...`")
    subcommand_index = cargo_index + 1
    if subcommand_index >= len(command):
        raise ValueError("Cargo subcommand is missing")
    if command[subcommand_index].startswith("+"):
        raise ValueError("toolchain override syntax is forbidden inside the corridor")
    subcommand = command[subcommand_index]
    if subcommand not in SUPPORTED_CARGO_SUBCOMMANDS:
        raise ValueError(f"unsupported Cargo subcommand: {subcommand}")
    return cargo_index, subcommand


def _parse_csv(value: str, *, label: str) -> tuple[str, ...]:
    items = tuple(value.split(","))
    if not items or any(not item for item in items) or len(set(items)) != len(items):
        raise ValueError(f"{label} must be a non-empty CSV with unique values")
    return items


def rust_ci_commands(command: Sequence[str]) -> list[list[str]]:
    """Expand the one finite ``rust-ci`` shape without invoking its classifier."""

    if len(command) != 5 or command[1] != "--packages" or command[3] != "--checks":
        raise ValueError(
            "rust-ci command must be `rust-ci --packages LIST --checks LIST`"
        )
    packages = _parse_csv(command[2], label="rust-ci packages")
    if any(not set(package) <= PACKAGE_NAME_CHARACTERS for package in packages):
        raise ValueError("rust-ci contains an invalid Cargo package name")
    checks = _parse_csv(command[4], label="rust-ci checks")
    if any(check not in RUST_CI_CHECKS for check in checks):
        raise ValueError("rust-ci contains an unsupported check")
    package_args = [item for package in packages for item in ("-p", package)]
    commands: list[list[str]] = []
    for check in checks:
        if check == "clippy":
            commands.append(
                [
                    "cargo",
                    "clippy",
                    "--locked",
                    "--all-targets",
                    "--all-features",
                    *package_args,
                    "--",
                    "-D",
                    "warnings",
                ]
            )
        elif check == "build":
            commands.append(
                ["cargo", "build", "--locked", "--all-targets", *package_args]
            )
        elif check == "test":
            commands.append(
                ["cargo", "test", "--locked", "--all-targets", *package_args]
            )
        else:
            commands.append(
                ["cargo", "doc", "--locked", "--no-deps", *package_args]
            )
    return commands


def validate_command(command: Sequence[str]) -> tuple[int, str]:
    """Require a finite Cargo command with explicit lock semantics."""

    if not command or any(not value or "\0" in value for value in command):
        raise ValueError("command arguments must be non-empty and NUL-free")
    if command[0] == "rust-ci":
        rust_ci_commands(command)
        return -1, "rust-ci"
    cargo_index, subcommand = _cargo_subcommand(command)
    cargo_args = list(command[cargo_index + 2 :])
    prefix = cargo_args[: cargo_args.index("--")] if "--" in cargo_args else cargo_args
    forbidden = ("--manifest-path", "--target-dir", "--config", "--frozen", "--offline")
    if any(
        value == option or value.startswith(f"{option}=")
        for value in prefix
        for option in forbidden
    ):
        raise ValueError("runner owns manifest, target, configuration, and offline flags")
    if subcommand in LOCK_REQUIRED_SUBCOMMANDS and prefix.count("--locked") != 1:
        raise ValueError(f"cargo {subcommand} requires exactly one --locked flag")
    if subcommand not in LOCK_REQUIRED_SUBCOMMANDS and "--locked" in prefix:
        raise ValueError(f"cargo {subcommand} does not accept --locked")
    return cargo_index, subcommand


def _windows_path_key(path: str) -> str:
    return "/".join(
        unicodedata.normalize("NFC", component).casefold()
        for component in path.split("/")
    )


def register_windows_path(path: str, keys: set[str], *, label: str) -> None:
    """Reject a path colliding after Windows Unicode/case normalization."""

    key = _windows_path_key(path)
    if key in keys:
        raise ValueError(f"{label} has a Windows path collision: {path}")
    keys.add(key)


def validate_git_path(path: str) -> str:
    """Reject Git paths which cannot be materialized unambiguously on Windows."""

    if not path or len(path.encode("utf-8")) > MAX_PATH_BYTES:
        raise ValueError("Git source path is empty or too long")
    if "\n" in path or "\r" in path or "\0" in path:
        raise ValueError(f"Git source path contains a control delimiter: {path!r}")
    pure = PurePosixPath(path)
    parts = pure.parts
    if pure.is_absolute() or not parts or len(parts) > MAX_PATH_DEPTH:
        raise ValueError(f"Git source path is absolute or too deep: {path!r}")
    for component in parts:
        if component in ("", ".", "..") or component.endswith((" ", ".")):
            raise ValueError(f"Git source path is not Windows-safe: {path!r}")
        if any(ord(character) < 32 for character in component):
            raise ValueError(f"Git source path contains a control character: {path!r}")
        if any(character in WINDOWS_FORBIDDEN_CHARACTERS for character in component):
            raise ValueError(f"Git source path is not Windows-safe: {path!r}")
        base = component.split(".", 1)[0].upper()
        if base in WINDOWS_RESERVED_NAMES:
            raise ValueError(f"Git source path uses a reserved Windows name: {path!r}")
    return path


def parse_git_tree(raw: bytes, *, object_format: str) -> list[GitEntry]:
    """Parse a recursive ``git ls-tree -z -l`` response fail-closed."""

    oid_length = {"sha1": 40, "sha256": 64}.get(object_format)
    if oid_length is None:
        raise ValueError(f"unsupported Git object format: {object_format}")
    entries: list[GitEntry] = []
    path_keys: set[str] = set()
    pattern = re.compile(
        rb"(?:(100644|100755|120000) blob ([0-9a-f]+) +([0-9]+)|"
        rb"(160000) commit ([0-9a-f]+) +-)\t(.*)\Z",
        re.DOTALL,
    )
    for encoded in raw.split(b"\0"):
        if not encoded:
            continue
        match = pattern.fullmatch(encoded)
        if match is None:
            raise ValueError("Git tree contains an unsupported or malformed entry")
        mode = (match.group(1) or match.group(4)).decode("ascii")
        oid = (match.group(2) or match.group(5)).decode("ascii")
        if len(oid) != oid_length:
            raise ValueError("Git tree object ID has the wrong length")
        try:
            path = match.group(6).decode("utf-8", errors="strict")
        except UnicodeDecodeError as error:
            raise ValueError("Git tree path is not UTF-8") from error
        validate_git_path(path)
        path_key = _windows_path_key(path)
        if path_key == ".git" or path_key.startswith(".git/"):
            raise ValueError("Git source tree reserves .git for authenticated metadata")
        if path_key == "cargo.lock":
            raise ValueError("Git source tree unexpectedly contains Cargo.lock")
        if path_key in path_keys:
            raise ValueError(f"Git tree contains a Windows path collision: {path}")
        path_keys.add(path_key)
        size = int(match.group(3)) if match.group(3) is not None else 0
        if size > MAX_SOURCE_FILE_BYTES:
            raise ValueError(f"Git blob exceeds its per-file byte limit: {path}")
        entries.append(GitEntry(mode, oid, path, size))
        if len(entries) > MAX_SOURCE_RECORDS:
            raise ValueError("Git source tree contains too many files")
    if not entries or sum(entry.size for entry in entries) > MAX_SOURCE_BYTES:
        raise ValueError("Git source tree is empty or exceeds its byte limit")
    if entries != sorted(entries, key=lambda entry: entry.path.encode("utf-8")):
        raise ValueError("Git source tree is not in canonical path order")
    if not any(entry.path == "Cargo.toml" for entry in entries):
        raise ValueError("Git source tree does not contain the root Cargo.toml")
    if any(entry.path == "Cargo.lock" for entry in entries):
        raise ValueError("Git source tree unexpectedly contains Cargo.lock")
    return entries


def _read_exact(stream: BinaryIO, size: int) -> bytes:
    chunks: list[bytes] = []
    remaining = size
    while remaining:
        chunk = stream.read(remaining)
        if not chunk:
            raise ValueError("git cat-file ended inside a blob")
        chunks.append(chunk)
        remaining -= len(chunk)
    return b"".join(chunks)


def _destination(snapshot: Path, relative: str) -> Path:
    destination = snapshot.joinpath(*relative.split("/"))
    try:
        destination.relative_to(snapshot)
    except ValueError as error:
        raise ValueError(f"snapshot path escaped its root: {relative}") from error
    return destination


def materialize_git_blobs(
    *,
    git_prefix: Sequence[str],
    entries: Sequence[GitEntry],
    snapshot: Path,
    cwd: Path,
    environment: dict[str, str],
) -> list[GitEntry]:
    """Stream exact Git blobs into a new, symlink-free source directory."""

    snapshot.mkdir(mode=0o700)
    process = subprocess.Popen(
        [*git_prefix, "cat-file", "--batch"],
        cwd=cwd,
        env=environment,
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
    )
    assert process.stdin is not None and process.stdout is not None
    materialized: list[GitEntry] = []
    try:
        for entry in entries:
            if entry.logical_kind == "gitlink":
                destination = _destination(snapshot, entry.path)
                destination.parent.mkdir(mode=0o700, parents=True, exist_ok=True)
                destination.mkdir(mode=0o700)
                materialized.append(
                    GitEntry(
                        entry.mode,
                        entry.oid,
                        entry.path,
                        0,
                        sha256_bytes(entry.oid.encode("ascii")),
                    )
                )
                continue
            process.stdin.write(entry.oid.encode("ascii") + b"\n")
            process.stdin.flush()
            header = process.stdout.readline()
            match = re.fullmatch(rb"([0-9a-f]+) blob ([0-9]+)\n", header)
            if match is None:
                raise ValueError(f"git cat-file rejected source blob: {entry.path}")
            if match.group(1).decode("ascii") != entry.oid:
                raise ValueError(f"git cat-file returned the wrong object: {entry.path}")
            size = int(match.group(2))
            if size != entry.size:
                raise ValueError(f"Git blob length changed: {entry.path}")
            destination = _destination(snapshot, entry.path)
            destination.parent.mkdir(mode=0o700, parents=True, exist_ok=True)
            digest = hashlib.sha256()
            remaining = size
            with destination.open("xb") as output:
                while remaining:
                    chunk = process.stdout.read(min(1024 * 1024, remaining))
                    if not chunk:
                        raise ValueError("git cat-file ended inside a blob")
                    output.write(chunk)
                    digest.update(chunk)
                    remaining -= len(chunk)
                output.flush()
                os.fsync(output.fileno())
            if process.stdout.read(1) != b"\n":
                raise ValueError(f"git cat-file framing changed: {entry.path}")
            destination.chmod(0o700 if entry.executable else 0o600)
            materialized.append(
                GitEntry(
                    entry.mode,
                    entry.oid,
                    entry.path,
                    entry.size,
                    digest.hexdigest(),
                )
            )
        process.stdin.close()
        if process.stdout.read(1):
            raise ValueError("git cat-file returned unsolicited output")
        stderr = process.stderr.read() if process.stderr is not None else b""
        returncode = process.wait()
        if returncode != 0:
            detail = stderr.decode("utf-8", errors="replace").strip()
            raise ValueError(f"git cat-file failed: {detail}")
    except BaseException:
        if process.stdin is not None and not process.stdin.closed:
            process.stdin.close()
        process.kill()
        process.wait()
        raise
    return materialized


def source_fingerprint(entries: Iterable[GitEntry]) -> SourceFingerprint:
    """Hash logical Git file kinds, modes, and materialized blob content."""

    digest = hashlib.sha256()
    files = 0
    byte_count = 0
    for entry in sorted(entries, key=lambda item: item.path.encode("utf-8")):
        if entry.sha256 is None:
            raise ValueError(f"source entry lacks content identity: {entry.path}")
        record = {
            "bytes": entry.size,
            "executable": entry.executable,
            "kind": entry.logical_kind,
            "path": entry.path,
            "sha256": entry.sha256,
        }
        digest.update(canonical_json_bytes(record))
        digest.update(b"\n")
        files += 1
        byte_count += entry.size
    return SourceFingerprint(digest.hexdigest(), files, byte_count)


def manifest_fingerprint(entries: Sequence[GitEntry]) -> SourceFingerprint:
    """Return the qualification-compatible Cargo manifest tree identity."""

    manifests = [
        entry
        for entry in entries
        if entry.path == "Cargo.toml" or entry.path.endswith("/Cargo.toml")
    ]
    if not any(entry.path == "Cargo.toml" for entry in manifests):
        raise ValueError("source snapshot omits the root Cargo.toml")
    return source_fingerprint(manifests)


def assert_materialized_source(
    snapshot: Path,
    entries: Sequence[GitEntry],
    expected: SourceFingerprint,
) -> None:
    """Re-hash every logical source entry and reject extras outside ``.git``."""

    refreshed: list[GitEntry] = []
    expected_paths = {
        entry.path for entry in entries if entry.logical_kind != "gitlink"
    }
    gitlink_paths = {
        entry.path for entry in entries if entry.logical_kind == "gitlink"
    }
    observed_paths: set[str] = set()
    for directory, directory_names, file_names in os.walk(snapshot, followlinks=False):
        relative_directory = Path(directory).relative_to(snapshot)
        if relative_directory.parts and relative_directory.parts[0] == ".git":
            directory_names[:] = []
            continue
        relative_posix = relative_directory.as_posix()
        if relative_posix in gitlink_paths:
            if directory_names or file_names:
                raise ValueError(
                    f"source snapshot gitlink directory is not empty: {relative_posix}"
                )
            directory_names[:] = []
            continue
        for name in list(directory_names):
            path = Path(directory) / name
            if path.is_symlink() or _is_reparse_point(path.lstat()):
                raise ValueError(f"source snapshot contains a link or reparse point: {path}")
        for name in file_names:
            path = Path(directory) / name
            relative = path.relative_to(snapshot).as_posix()
            if relative == "Cargo.lock":
                continue
            metadata = path.lstat()
            if (
                path.is_symlink()
                or _is_reparse_point(metadata)
                or not stat.S_ISREG(metadata.st_mode)
            ):
                raise ValueError(f"source snapshot contains an unsupported entry: {path}")
            observed_paths.add(relative)
    if observed_paths != expected_paths:
        raise ValueError("source snapshot path inventory changed")
    for entry in entries:
        if entry.logical_kind == "gitlink":
            destination = _destination(snapshot, entry.path)
            metadata = destination.lstat()
            if (
                destination.is_symlink()
                or _is_reparse_point(metadata)
                or not stat.S_ISDIR(metadata.st_mode)
            ):
                raise ValueError(f"snapshot gitlink changed: {entry.path}")
            refreshed.append(entry)
            continue
        path = _destination(snapshot, entry.path)
        opened = read_stable_file(
            path,
            label=f"snapshot source {entry.path}",
            max_bytes=max(entry.size, 1),
            allow_empty=entry.size == 0,
        )
        if len(opened.payload) != entry.size:
            raise ValueError(f"source snapshot file length changed: {entry.path}")
        refreshed.append(
            GitEntry(
                entry.mode,
                entry.oid,
                entry.path,
                entry.size,
                opened.sha256,
            )
        )
    if source_fingerprint(refreshed) != expected:
        raise ValueError("source snapshot content changed")


def _is_reparse_point(metadata: os.stat_result) -> bool:
    attributes = int(getattr(metadata, "st_file_attributes", 0))
    flag = int(getattr(stat, "FILE_ATTRIBUTE_REPARSE_POINT", 0))
    return bool(flag and attributes & flag)


def portable_tree_fingerprint(root: Path) -> TreeFingerprint:
    """Hash a bounded regular-file directory tree without inode semantics."""

    digest = hashlib.sha256()
    records = 0
    files = 0
    byte_count = 0
    for directory, directory_names, file_names in os.walk(root, followlinks=False):
        directory_names.sort()
        file_names.sort()
        relative_directory = Path(directory).relative_to(root)
        if relative_directory != Path("."):
            relative = relative_directory.as_posix()
            validate_git_path(relative)
            digest.update(canonical_json_bytes({"kind": "directory", "path": relative}))
            digest.update(b"\n")
            records += 1
        for name in directory_names:
            path = Path(directory) / name
            metadata = path.lstat()
            if path.is_symlink() or _is_reparse_point(metadata):
                raise ValueError(f"snapshot tree contains a link or reparse point: {path}")
        for name in file_names:
            path = Path(directory) / name
            metadata = path.lstat()
            if (
                path.is_symlink()
                or _is_reparse_point(metadata)
                or not stat.S_ISREG(metadata.st_mode)
            ):
                raise ValueError(f"snapshot tree contains an unsupported entry: {path}")
            relative = path.relative_to(root).as_posix()
            validate_git_path(relative)
            opened = read_stable_file(
                path,
                label=f"snapshot tree file {relative}",
                max_bytes=MAX_SOURCE_FILE_BYTES,
                allow_empty=True,
            )
            digest.update(
                canonical_json_bytes(
                    {
                        "bytes": len(opened.payload),
                        "kind": "file",
                        "path": relative,
                        "sha256": opened.sha256,
                    }
                )
            )
            digest.update(b"\n")
            records += 1
            files += 1
            byte_count += len(opened.payload)
            if records > MAX_SOURCE_RECORDS * 2 or byte_count > MAX_SOURCE_BYTES:
                raise ValueError("snapshot tree exceeds its bounded input limits")
    return TreeFingerprint(digest.hexdigest(), records, files, byte_count)


def toolchain_tree_fingerprint(root: Path) -> TreeFingerprint:
    """Hash a canonical Rustup tree including executable-mode semantics."""

    root = _canonical_directory(root, label="Rustup toolchain tree")
    digest = hashlib.sha256()
    records = 0
    files = 0
    byte_count = 0
    path_keys: set[str] = set()
    for directory, directory_names, file_names in os.walk(root, followlinks=False):
        directory_names.sort()
        file_names.sort()
        relative_directory = Path(directory).relative_to(root)
        if relative_directory != Path("."):
            relative = relative_directory.as_posix()
            validate_git_path(relative)
            register_windows_path(relative, path_keys, label="Rustup toolchain")
            digest.update(canonical_json_bytes({"kind": "directory", "path": relative}))
            digest.update(b"\n")
            records += 1
        for name in directory_names:
            path = Path(directory) / name
            metadata = path.lstat()
            if path.is_symlink() or _is_reparse_point(metadata):
                raise ValueError(
                    f"Rustup toolchain contains a link or reparse point: {path}"
                )
        for name in file_names:
            path = Path(directory) / name
            metadata = path.lstat()
            if (
                path.is_symlink()
                or _is_reparse_point(metadata)
                or not stat.S_ISREG(metadata.st_mode)
            ):
                raise ValueError(f"Rustup toolchain contains an unsupported entry: {path}")
            relative = path.relative_to(root).as_posix()
            validate_git_path(relative)
            register_windows_path(relative, path_keys, label="Rustup toolchain")
            opened = read_stable_file(
                path,
                label=f"Rustup toolchain file {relative}",
                max_bytes=MAX_SOURCE_FILE_BYTES,
                allow_empty=True,
                require_single_link=True,
            )
            executable = bool(metadata.st_mode & 0o111) if os.name != "nt" else False
            digest.update(
                canonical_json_bytes(
                    {
                        "bytes": len(opened.payload),
                        "executable": executable,
                        "kind": "file",
                        "path": relative,
                        "sha256": opened.sha256,
                    }
                )
            )
            digest.update(b"\n")
            records += 1
            files += 1
            byte_count += len(opened.payload)
            if records > MAX_SOURCE_RECORDS * 2 or byte_count > MAX_SOURCE_BYTES:
                raise ValueError("Rustup toolchain exceeds its bounded input limits")
    if files == 0 or byte_count == 0:
        raise ValueError("Rustup toolchain must contain non-empty files")
    return TreeFingerprint(digest.hexdigest(), records, files, byte_count)


def copy_private_toolchain(source: Path, destination: Path) -> tuple[TreeFingerprint, TreeFingerprint]:
    """Create and authenticate an invocation-private Rustup tree copy."""

    source = _canonical_directory(source, label="RUSTUP_HOME")
    opening = toolchain_tree_fingerprint(source)
    if os.path.lexists(destination):
        raise ValueError("private Rustup destination already exists")
    destination.mkdir(mode=0o700)

    def copy_directory(source_directory: Path, destination_directory: Path) -> None:
        for source_path in sorted(source_directory.iterdir(), key=lambda path: path.name):
            metadata = source_path.lstat()
            if source_path.is_symlink() or _is_reparse_point(metadata):
                raise ValueError("caller Rustup toolchain changed while copied")
            destination_path = destination_directory / source_path.name
            if stat.S_ISDIR(metadata.st_mode):
                destination_path.mkdir(mode=0o700)
                copy_directory(source_path, destination_path)
            elif stat.S_ISREG(metadata.st_mode):
                relative = source_path.relative_to(source).as_posix()
                opened = read_stable_file(
                    source_path,
                    label=f"Rustup toolchain file {relative}",
                    max_bytes=MAX_SOURCE_FILE_BYTES,
                    allow_empty=True,
                    require_single_link=True,
                )
                with destination_path.open("xb") as output:
                    output.write(opened.payload)
                    output.flush()
                    os.fsync(output.fileno())
                executable = bool(metadata.st_mode & 0o111) if os.name != "nt" else False
                destination_path.chmod(0o700 if executable else 0o600)
            else:
                raise ValueError("caller Rustup toolchain changed while copied")

    copy_directory(source, destination)
    private = toolchain_tree_fingerprint(destination)
    closing = toolchain_tree_fingerprint(source)
    if private != opening or closing != opening:
        raise ValueError("caller Rustup toolchain changed or copied incorrectly")
    return opening, private


def cargo_cache_tree_fingerprint(root: Path) -> TreeFingerprint:
    """Hash the portable ``git``/``registry`` Cargo cache input tree."""

    root = _canonical_directory(root, label="authenticated Cargo cache")
    digest = hashlib.sha256()
    budget = {"records": 0, "files": 0, "bytes": 0}
    path_keys: set[str] = set()

    def add(record: dict[str, Any]) -> None:
        budget["records"] += 1
        if budget["records"] > MAX_CACHE_RECORDS:
            raise ValueError("authenticated Cargo cache contains too many entries")
        digest.update(canonical_json_bytes(record))
        digest.update(b"\n")

    def visit(directory: Path, relative_directory: str) -> None:
        entries = sorted(directory.iterdir(), key=lambda path: path.name)
        for path in entries:
            relative = (
                f"{relative_directory}/{path.name}"
                if relative_directory
                else path.name
            )
            if relative == "git/checkouts" or relative.startswith("git/checkouts/"):
                raise ValueError(
                    "authenticated Cargo cache expanded source is forbidden: "
                    f"{relative}"
                )
            if relative == "registry/src" or relative.startswith("registry/src/"):
                raise ValueError(
                    "authenticated Cargo cache expanded source is forbidden: "
                    f"{relative}"
                )
            validate_git_path(relative)
            register_windows_path(
                relative, path_keys, label="authenticated Cargo cache"
            )
            metadata = path.lstat()
            if path.is_symlink() or _is_reparse_point(metadata):
                raise ValueError(
                    f"authenticated Cargo cache contains a link or reparse point: {relative}"
                )
            if stat.S_ISDIR(metadata.st_mode):
                add({"kind": "directory", "path": relative})
                visit(path, relative)
            elif stat.S_ISREG(metadata.st_mode):
                if metadata.st_mode & 0o111:
                    raise ValueError(
                        "authenticated Cargo cache contains an executable file: "
                        f"{relative}"
                    )
                payload_bytes, payload_sha256 = hash_stable_file(
                    path,
                    label=f"Cargo cache file {relative}",
                    max_bytes=MAX_SOURCE_FILE_BYTES,
                    allow_empty=True,
                    require_single_link=False,
                )
                add(
                    {
                        "bytes": payload_bytes,
                        "executable": False,
                        "kind": "file",
                        "path": relative,
                        "sha256": payload_sha256,
                    }
                )
                budget["files"] += 1
                budget["bytes"] += payload_bytes
                if budget["bytes"] > MAX_SOURCE_BYTES:
                    raise ValueError("authenticated Cargo cache exceeds its byte limit")
            else:
                raise ValueError(
                    f"authenticated Cargo cache contains an unsupported entry: {relative}"
                )

    top_level = sorted(path.name for path in root.iterdir())
    if not top_level or any(name not in ("git", "registry") for name in top_level):
        raise ValueError(
            "authenticated Cargo cache must contain only git/ and registry/"
        )
    if any(not (root / name).is_dir() for name in ("git", "registry")):
        raise ValueError(
            "authenticated Cargo cache git/ and registry/ roots must be directories"
        )
    visit(root, "")
    if budget["files"] == 0 or budget["bytes"] == 0:
        raise ValueError("authenticated Cargo cache must contain non-empty files")
    return TreeFingerprint(
        digest.hexdigest(),
        budget["records"],
        budget["files"],
        budget["bytes"],
    )


def expected_cache_tree(qualification: Qualification) -> TreeFingerprint:
    """Return the reviewed Cargo cache tree identity."""

    return TreeFingerprint(
        qualification.cargo_cache_tree_sha256,
        qualification.cargo_cache_tree_records,
        qualification.cargo_cache_tree_files,
        qualification.cargo_cache_tree_bytes,
    )


def copy_authenticated_cargo_cache(
    source: Path,
    destination: Path,
    qualification: Qualification,
) -> tuple[TreeFingerprint, TreeFingerprint]:
    """Verify and copy a reviewed cache into invocation-private state."""

    source = _canonical_directory(source, label="IROHA_CI_CARGO_HOME")
    expected = expected_cache_tree(qualification)
    opening = cargo_cache_tree_fingerprint(source)
    if opening != expected:
        raise ValueError("prepared Cargo cache tree differs from qualification")
    if os.path.lexists(destination):
        raise ValueError("private Cargo cache destination already exists")
    destination.mkdir(mode=0o700)

    def copy_directory(source_directory: Path, destination_directory: Path) -> None:
        for source_path in sorted(
            source_directory.iterdir(), key=lambda path: path.name
        ):
            metadata = source_path.lstat()
            if source_path.is_symlink() or _is_reparse_point(metadata):
                raise ValueError("prepared Cargo cache changed while copied")
            destination_path = destination_directory / source_path.name
            if stat.S_ISDIR(metadata.st_mode):
                destination_path.mkdir(mode=0o700)
                copy_directory(source_path, destination_path)
            elif stat.S_ISREG(metadata.st_mode):
                relative = source_path.relative_to(source).as_posix()
                opened = read_stable_file(
                    source_path,
                    label=f"Cargo cache file {relative}",
                    max_bytes=MAX_SOURCE_FILE_BYTES,
                    allow_empty=True,
                )
                with destination_path.open("xb") as output:
                    output.write(opened.payload)
                    output.flush()
                    os.fsync(output.fileno())
                destination_path.chmod(0o600)
            else:
                raise ValueError("prepared Cargo cache changed while copied")

    copy_directory(source, destination)
    copied = cargo_cache_tree_fingerprint(destination)
    closing = cargo_cache_tree_fingerprint(source)
    if copied != expected or closing != opening:
        raise ValueError("prepared Cargo cache changed or copied incorrectly")
    return opening, copied


def _command_output(
    command: Sequence[str], *, cwd: Path, environment: dict[str, str]
) -> str:
    return subprocess.check_output(
        command, cwd=cwd, env=environment, text=True
    ).strip()


def _closed_git_prefix(git: Path, root: Path) -> list[str]:
    return [
        str(git),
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


def resolve_tool(
    name: str,
    *,
    search_path: str,
    root: Path,
    rustup_home: Path | None = None,
) -> ToolIdentity:
    """Resolve and content-authenticate one external executable."""

    found = shutil.which(name, path=search_path)
    if found is None:
        raise ValueError(f"required tool is not executable on PATH: {name}")
    launcher = Path(found).absolute().resolve(strict=True)
    try:
        launcher.relative_to(root)
    except ValueError:
        pass
    else:
        raise ValueError(f"{name} must resolve outside the source root")
    launcher_file = read_stable_file(
        launcher,
        label=f"{name} executable",
        max_bytes=1024 * 1024 * 1024,
        require_single_link=False,
    )
    if not os.access(launcher, os.X_OK):
        raise ValueError(f"required tool is not executable: {name}")
    executable = launcher
    rustup_found = shutil.which("rustup", path=search_path)
    if name != "rustup" and rustup_found is not None:
        rustup_path = Path(rustup_found).absolute().resolve(strict=True)
        rustup_file = read_stable_file(
            rustup_path,
            label="rustup executable",
            max_bytes=1024 * 1024 * 1024,
            require_single_link=False,
        )
        if rustup_file.sha256 == launcher_file.sha256:
            rustup_environment = {
                key: os.environ[key]
                for key in WINDOWS_HOST_ENVIRONMENT
                if key in os.environ and os.environ[key]
            }
            rustup_environment.setdefault("PATH", os.defpath)
            rustup_environment.update(
                {
                    "RUSTUP_AUTO_INSTALL": "0",
                    "RUSTUP_TOOLCHAIN": REQUIRED_RUST_RELEASE,
                }
            )
            if rustup_home is not None:
                rustup_environment["RUSTUP_HOME"] = str(rustup_home)
            selected = subprocess.check_output(
                [
                    str(rustup_path),
                    "which",
                    "--toolchain",
                    REQUIRED_RUST_RELEASE,
                    name,
                ],
                cwd=root,
                env=rustup_environment,
                text=True,
            ).strip()
            selected_path = Path(selected)
            if not selected or not selected_path.is_absolute():
                raise ValueError(f"rustup returned an invalid path for {name}")
            executable = selected_path.resolve(strict=True)
    try:
        executable.relative_to(root)
    except ValueError:
        pass
    else:
        raise ValueError(f"{name} executable must resolve outside the source root")
    executable_file = read_stable_file(
        executable,
        label=f"resolved {name} executable",
        max_bytes=1024 * 1024 * 1024,
        require_single_link=False,
    )
    if not os.access(executable, os.X_OK):
        raise ValueError(f"resolved tool is not executable: {name}")
    return ToolIdentity(
        name,
        executable,
        executable_file.sha256,
        launcher,
        launcher_file.sha256,
    )


def assert_tool_unchanged(
    opening: ToolIdentity,
    *,
    search_path: str,
    root: Path,
    rustup_home: Path | None = None,
) -> None:
    observed = resolve_tool(
        opening.name,
        search_path=search_path,
        root=root,
        rustup_home=rustup_home,
    )
    if observed != opening:
        raise ValueError(f"{opening.name} tool identity changed")


def rustc_release(version_output: str) -> str:
    """Extract the release field from ``rustc -Vv``."""

    for line in version_output.splitlines():
        if line.startswith("release: "):
            release = line.removeprefix("release: ").strip()
            if re.fullmatch(r"[0-9]+\.[0-9]+\.[0-9]+(?:-[0-9A-Za-z.-]+)?", release):
                return release
    raise ValueError("rustc -Vv did not report a valid release")


def cargo_release(version_output: str) -> str:
    """Extract the release field from ``cargo -Vv``."""

    first = version_output.splitlines()[0] if version_output.splitlines() else ""
    match = re.fullmatch(
        r"cargo ([0-9]+\.[0-9]+\.[0-9]+(?:-[0-9A-Za-z.-]+)?) .+", first
    )
    if match is None:
        raise ValueError("cargo -Vv did not report a valid release")
    return match.group(1)


def source_checkpoint(
    *,
    root: Path,
    git: ToolIdentity,
    environment: dict[str, str],
    safe_cwd: Path,
    expected_commit: str,
) -> None:
    """Require the caller worktree to remain one exact clean commit."""

    prefix = _closed_git_prefix(git.path, root)
    top = _command_output(
        [*prefix, "rev-parse", "--show-toplevel"], cwd=safe_cwd, environment=environment
    )
    if not _same_canonical_path(Path(top).resolve(strict=True), root):
        raise ValueError("Git worktree does not match --root")
    commit = _command_output(
        [*prefix, "rev-parse", "--verify", "HEAD^{commit}"],
        cwd=safe_cwd,
        environment=environment,
    )
    if commit != expected_commit:
        raise ValueError(f"source commit mismatch: expected {expected_commit}, observed {commit}")
    dirty = subprocess.check_output(
        [*prefix, "status", "--porcelain=v1", "-z", "--untracked-files=all"],
        cwd=safe_cwd,
        env=environment,
    )
    if dirty:
        raise ValueError("source worktree must be exactly clean")
    if os.path.lexists(root / "Cargo.lock"):
        raise ValueError("workspace Cargo.lock must be absent")


def git_entries_for_commit(
    *,
    root: Path,
    git: ToolIdentity,
    environment: dict[str, str],
    safe_cwd: Path,
    commit: str,
) -> tuple[str, str, list[GitEntry]]:
    """Read the exact commit tree and validate its Windows materialization."""

    prefix = _closed_git_prefix(git.path, root)
    object_format = _command_output(
        [*prefix, "rev-parse", "--show-object-format"],
        cwd=safe_cwd,
        environment=environment,
    )
    tree = _command_output(
        [*prefix, "rev-parse", f"{commit}^{{tree}}"],
        cwd=safe_cwd,
        environment=environment,
    )
    raw = subprocess.check_output(
        [*prefix, "ls-tree", "-rz", "--full-tree", "-l", commit],
        cwd=safe_cwd,
        env=environment,
    )
    return object_format, tree, parse_git_tree(raw, object_format=object_format)


def qualification_path_in_root(
    record: QualificationRecord, root: Path
) -> str:
    """Return the qualification's validated repository-relative Git path."""

    try:
        relative = record.source.path.relative_to(root)
    except ValueError as error:
        raise ValueError("--qualification must be inside --root") from error
    relative_path = validate_git_path(relative.as_posix())
    path_key = _windows_path_key(relative_path)
    if path_key == ".git" or path_key.startswith(".git/"):
        raise ValueError("--qualification cannot be stored inside .git")
    return relative_path


def git_blob_oid(payload: bytes, *, object_format: str) -> str:
    """Compute Git's object ID for exact blob bytes."""

    algorithm = {"sha1": "sha1", "sha256": "sha256"}.get(object_format)
    if algorithm is None:
        raise ValueError(f"unsupported Git object format: {object_format}")
    digest = hashlib.new(algorithm)
    digest.update(f"blob {len(payload)}\0".encode("ascii"))
    digest.update(payload)
    return digest.hexdigest()


def assert_qualification_bound_to_commit(
    record: QualificationRecord,
    *,
    relative_path: str,
    entries: Sequence[GitEntry],
    object_format: str,
    root: Path,
    git: ToolIdentity,
    environment: dict[str, str],
    safe_cwd: Path,
) -> None:
    """Bind the live qualification, index, and claimed commit to one blob."""

    assert_qualification_unchanged(record)
    matches = [entry for entry in entries if entry.path == relative_path]
    if len(matches) != 1 or matches[0].logical_kind != "file":
        raise ValueError("--qualification must be a regular file tracked by --source-commit")
    committed = matches[0]
    if committed.size != len(record.source.payload):
        raise ValueError("--qualification byte length differs from its committed blob")
    payload_oid = git_blob_oid(record.source.payload, object_format=object_format)
    if payload_oid != committed.oid:
        raise ValueError("--qualification bytes differ from its committed blob OID")

    prefix = _closed_git_prefix(git.path, root)
    index_entry = subprocess.check_output(
        [*prefix, "ls-files", "--stage", "-z", "--full-name", "--", relative_path],
        cwd=safe_cwd,
        env=environment,
    )
    expected_index_entry = (
        f"{committed.mode} {committed.oid} 0\t{relative_path}\0".encode("utf-8")
    )
    if index_entry != expected_index_entry:
        raise ValueError("--qualification index entry differs from --source-commit")
    committed_payload = subprocess.check_output(
        [*prefix, "cat-file", "blob", committed.oid],
        cwd=safe_cwd,
        env=environment,
    )
    if committed_payload != record.source.payload:
        raise ValueError("--qualification bytes differ from its committed blob")


def build_minimal_git_database(
    *,
    source_prefix: Sequence[str],
    snapshot: Path,
    entries: Sequence[GitEntry],
    object_format: str,
    expected_tree: str,
    expected_commit: str,
    cwd: Path,
    environment: dict[str, str],
) -> None:
    """Create a self-contained exact-HEAD index for read-only Git consumers."""

    init = [str(source_prefix[0]), "init", "--quiet"]
    if object_format != "sha1":
        init.append(f"--object-format={object_format}")
    init.append(str(snapshot))
    subprocess.run(init, cwd=cwd, env=environment, check=True)
    snapshot_prefix = _closed_git_prefix(Path(source_prefix[0]), snapshot)
    subprocess.run(
        [*snapshot_prefix, "config", "core.symlinks", "false"],
        cwd=cwd,
        env=environment,
        check=True,
    )
    info = snapshot / ".git" / "info"
    info.mkdir(mode=0o700, exist_ok=True)
    (info / "exclude").write_text("/Cargo.lock\n", encoding="utf-8")
    blob_entries = [entry for entry in entries if entry.logical_kind != "gitlink"]
    path_input = b"".join(
        entry.path.encode("utf-8") + b"\n" for entry in blob_entries
    )
    hashed = subprocess.check_output(
        [*snapshot_prefix, "hash-object", "-w", "--no-filters", "--stdin-paths"],
        cwd=snapshot,
        env=environment,
        input=path_input,
    ).splitlines()
    if hashed != [entry.oid.encode("ascii") for entry in blob_entries]:
        raise ValueError("materialized Git blob identities differ from the source tree")
    index_input = b"".join(
        f"{entry.mode} {entry.oid}\t{entry.path}".encode("utf-8") + b"\0"
        for entry in entries
    )
    subprocess.run(
        [*snapshot_prefix, "update-index", "--add", "-z", "--index-info"],
        cwd=cwd,
        env=environment,
        input=index_input,
        check=True,
    )
    written_tree = _command_output(
        [*snapshot_prefix, "write-tree"], cwd=cwd, environment=environment
    )
    if written_tree != expected_tree:
        raise ValueError("minimal snapshot Git tree differs from the requested commit")
    commit_payload = subprocess.check_output(
        [*source_prefix, "cat-file", "commit", expected_commit],
        cwd=cwd,
        env=environment,
    )
    copied_commit = subprocess.check_output(
        [*snapshot_prefix, "hash-object", "-t", "commit", "-w", "--stdin"],
        cwd=cwd,
        env=environment,
        input=commit_payload,
        text=False,
    ).decode("ascii").strip()
    if copied_commit != expected_commit:
        raise ValueError("snapshot commit object identity changed")
    subprocess.run(
        [*snapshot_prefix, "update-ref", "refs/heads/authenticated", expected_commit],
        cwd=cwd,
        env=environment,
        check=True,
    )
    subprocess.run(
        [*snapshot_prefix, "symbolic-ref", "HEAD", "refs/heads/authenticated"],
        cwd=cwd,
        env=environment,
        check=True,
    )
    observed = _command_output(
        [*snapshot_prefix, "rev-parse", "--verify", "HEAD^{commit}"],
        cwd=cwd,
        environment=environment,
    )
    if observed != expected_commit:
        raise ValueError("minimal snapshot Git HEAD differs from the requested commit")
    dirty = subprocess.check_output(
        [*snapshot_prefix, "status", "--porcelain=v1", "-z", "--untracked-files=all"],
        cwd=cwd,
        env=environment,
    )
    if dirty:
        raise ValueError("minimal snapshot Git worktree is not clean")


def install_lock(snapshot: Path, lock: StableFile) -> StableFile:
    """Install the authenticated external lock into the disposable snapshot."""

    destination = snapshot / "Cargo.lock"
    with destination.open("xb") as output:
        output.write(lock.payload)
        output.flush()
        os.fsync(output.fileno())
    destination.chmod(0o400)
    installed = read_stable_file(
        destination,
        label="snapshot Cargo.lock",
        max_bytes=MAX_LOCK_BYTES,
        required_name="Cargo.lock",
    )
    if installed.payload != lock.payload or installed.sha256 != lock.sha256:
        raise ValueError("installed snapshot Cargo.lock differs from reviewed lock")
    return installed


def snapshot_git_checkpoint(
    *,
    snapshot: Path,
    git: ToolIdentity,
    commit: str,
    safe_cwd: Path,
    environment: dict[str, str],
) -> None:
    """Require the disposable index/worktree to remain the requested commit."""

    prefix = _closed_git_prefix(git.path, snapshot)
    observed = _command_output(
        [*prefix, "rev-parse", "--verify", "HEAD^{commit}"],
        cwd=safe_cwd,
        environment=environment,
    )
    if observed != commit:
        raise ValueError("disposable snapshot Git commit changed")
    dirty = subprocess.check_output(
        [*prefix, "status", "--porcelain=v1", "-z", "--untracked-files=all"],
        cwd=safe_cwd,
        env=environment,
    )
    if dirty:
        raise ValueError("disposable snapshot Git worktree changed")


def _canonical_directory(path: Path, *, label: str) -> Path:
    absolute = path.absolute()
    resolved = absolute.resolve(strict=True)
    if (
        not _same_canonical_path(absolute, resolved)
        or not resolved.is_dir()
        or resolved.is_symlink()
    ):
        raise ValueError(f"{label} must be a canonical non-symlink directory")
    return resolved


def _is_inside(path: Path, parent: Path) -> bool:
    try:
        path.resolve().relative_to(parent.resolve())
    except ValueError:
        return False
    return True


def paths_overlap(left: Path, right: Path) -> bool:
    return _is_inside(left, right) or _is_inside(right, left)


def reserve_evidence(path: Path, *, root: Path, target: Path) -> tuple[Any, Path, tuple[int, ...]]:
    """Exclusively reserve one normalized evidence file outside all inputs."""

    absolute = path.absolute()
    parent = _canonical_directory(absolute.parent, label="evidence parent")
    normalized = parent / absolute.name
    if not _same_canonical_path(absolute, normalized) or absolute.name in ("", ".", ".."):
        raise ValueError("--evidence must be a normalized file path")
    if paths_overlap(absolute, root) or paths_overlap(absolute, target):
        raise ValueError("--evidence must be outside source and --target-dir")
    output = absolute.open("x+b")
    identity = _stat_identity(os.fstat(output.fileno()))
    return output, absolute, identity


def write_evidence(
    output: Any,
    path: Path,
    identity: tuple[int, ...],
    payload: dict[str, Any],
) -> None:
    """Write evidence only while the reserved path still names this file."""

    if _stat_identity(os.fstat(output.fileno())) != identity:
        raise ValueError("reserved evidence file identity changed")
    if _stat_identity(os.stat(path, follow_symlinks=False)) != identity:
        raise ValueError("reserved evidence path was replaced")
    encoded = (json.dumps(payload, indent=2, sort_keys=True) + "\n").encode("utf-8")
    output.seek(0)
    output.write(encoded)
    output.truncate()
    output.flush()
    os.fsync(output.fileno())


def create_owned_state(parent: Path) -> OwnedState:
    """Create a token-bound temporary root under one validated parent."""

    path = Path(tempfile.mkdtemp(prefix="iroha-authenticated-cargo-windows-", dir=parent))
    resolved = path.resolve(strict=True)
    path.chmod(0o700)
    identity = _directory_identity(resolved)
    token = secrets.token_hex(32)
    marker = resolved / ".iroha-owned-state"
    marker.write_text(token + "\n", encoding="ascii")
    return OwnedState(resolved, identity, token)


def _rmtree_onerror(function: Any, path: str, error: Any) -> None:
    del error
    os.chmod(path, stat.S_IWRITE | stat.S_IREAD | stat.S_IEXEC)
    function(path)


def remove_owned_state(state: OwnedState) -> None:
    """Quarantine and remove only a directory retaining our identity/token."""

    try:
        if _directory_identity(state.path) != state.identity:
            return
        marker = state.path / ".iroha-owned-state"
        if marker.read_text(encoding="ascii") != state.token + "\n":
            return
    except (OSError, UnicodeError, ValueError):
        return
    quarantine = state.path.with_name(
        f".{state.path.name}.cleanup-{secrets.token_hex(16)}"
    )
    if os.path.lexists(quarantine):
        return
    os.rename(state.path, quarantine)
    try:
        if _directory_identity(quarantine) != state.identity:
            return
        if (quarantine / ".iroha-owned-state").read_text(encoding="ascii") != state.token + "\n":
            return
        for directory, directory_names, file_names in os.walk(
            quarantine, followlinks=False
        ):
            for name in [*directory_names, *file_names]:
                path = Path(directory) / name
                metadata = path.lstat()
                if path.is_symlink() or _is_reparse_point(metadata):
                    return
    except (OSError, UnicodeError, ValueError):
        return
    shutil.rmtree(quarantine, onerror=_rmtree_onerror)


def _private_child_environment(
    *,
    snapshot: Path,
    target: Path,
    state: OwnedState,
    cargo: ToolIdentity,
    cargo_home: Path,
    rustup_home: Path,
    rustc: ToolIdentity,
    source_commit: str,
    pass_env: Sequence[str],
) -> dict[str, str]:
    """Build the sealed Windows child environment."""

    selected_names = WINDOWS_HOST_ENVIRONMENT + WINDOWS_TOOLCHAIN_ENVIRONMENT
    environment = {
        name: os.environ[name]
        for name in selected_names
        if name in os.environ and os.environ[name]
    }
    environment.setdefault("PATH", os.defpath)
    home = state.path / "home"
    temporary = state.path / "tmp"
    environment.update(
        {
            "CARGO": str(cargo.path),
            "CARGO_HOME": str(cargo_home),
            "CARGO_NET_OFFLINE": "true",
            "CARGO_TARGET_DIR": str(target),
            "CARGO_TERM_COLOR": "never",
            "GIT_CEILING_DIRECTORIES": str(snapshot.parent),
            "GIT_CONFIG_GLOBAL": os.devnull,
            "GIT_CONFIG_NOSYSTEM": "1",
            "GIT_OPTIONAL_LOCKS": "0",
            "HOME": str(home),
            "IROHA_GIT_COMMIT_HASH": source_commit,
            "LANG": "C",
            "LC_ALL": "C",
            "RUSTC": str(rustc.path),
            "RUSTUP_AUTO_INSTALL": "0",
            "RUSTUP_HOME": str(rustup_home),
            "RUSTUP_TOOLCHAIN": REQUIRED_RUST_RELEASE,
            "TEMP": str(temporary),
            "TMP": str(temporary),
            "TMPDIR": str(temporary),
            "USERPROFILE": str(home),
            "VERGEN_GIT_SHA": source_commit,
        }
    )
    for name in pass_env:
        if name in os.environ:
            environment[name] = os.environ[name]
    return environment


def _tool_json(tool: ToolIdentity) -> dict[str, str]:
    return {
        "launcher_path": str(tool.launcher_path or tool.path),
        "launcher_sha256": tool.launcher_sha256 or tool.sha256,
        "path": str(tool.path),
        "sha256": tool.sha256,
    }


def _fingerprint_json(value: SourceFingerprint | TreeFingerprint) -> dict[str, Any]:
    payload = {
        "bytes": value.bytes,
        "files": value.files,
        "sha256": value.sha256,
    }
    if isinstance(value, TreeFingerprint):
        payload["records"] = value.records
    else:
        payload["deleted"] = value.deleted
    return payload


def _make_snapshot_read_only(snapshot: Path) -> None:
    for directory, directory_names, file_names in os.walk(snapshot):
        directory_names.sort()
        file_names.sort()
        for name in file_names:
            path = Path(directory) / name
            mode = path.lstat().st_mode
            path.chmod(stat.S_IREAD | (stat.S_IEXEC if mode & stat.S_IXUSR else 0))


def run(argv: Sequence[str] | None = None) -> int:
    """Authenticate, execute, checkpoint, and report one ordinary lane."""

    args = parse_args(argv)
    # This must stay first.  Pending review state cannot trigger tool lookup,
    # directory creation, evidence reservation, or a child process.
    qualification_record = load_qualification(args.qualification)
    qualification = qualification_record.value
    _, subcommand = validate_command(args.command)
    root = _canonical_directory(args.root, label="--root")
    if not (root / "Cargo.toml").is_file():
        raise ValueError("--root is not a Cargo workspace")
    qualification_relative = qualification_path_in_root(
        qualification_record, root
    )
    target = cargo_target.normalized_target_path(args.target_dir)
    if target == Path(target.anchor) or paths_overlap(target, root):
        raise ValueError("--target-dir must be external to source and non-root")
    output, evidence_path, evidence_identity = reserve_evidence(
        args.evidence, root=root, target=target
    )
    state: OwnedState | None = None
    target_lease: cargo_target.TargetLease | None = None
    target_child_started = False
    evidence: dict[str, Any] = {
        "schema_version": SCHEMA_VERSION,
        "valid": False,
        "platform_corridor": "windows-portable-git-object-v1",
        "qualification": {
            "artifact_id": qualification.artifact_id,
            "bytes": len(qualification_record.source.payload),
            "cargo_cache_bundle_bytes": qualification.cargo_cache_bundle_bytes,
            "cargo_cache_bundle_sha256": qualification.cargo_cache_bundle_sha256,
            "cargo_cache_tree_bytes": qualification.cargo_cache_tree_bytes,
            "cargo_cache_tree_files": qualification.cargo_cache_tree_files,
            "cargo_cache_tree_records": qualification.cargo_cache_tree_records,
            "cargo_cache_tree_sha256": qualification.cargo_cache_tree_sha256,
            "cargo_lock_bytes": qualification.cargo_lock_bytes,
            "cargo_lock_sha256": qualification.cargo_lock_sha256,
            "manifest_tree_sha256": qualification.manifest_tree_sha256,
            "reviewed_by": qualification.reviewed_by,
            "rust_release": qualification.rust_release,
            "sha256": qualification_record.source.sha256,
        },
        "source_commit": args.source_commit,
        "command": list(args.command),
        "rustup_tree": None,
        "target": None,
    }
    try:
        lock = read_authenticated_lock(args.cargo_lock, qualification)
        cache_argument = os.environ.get("IROHA_CI_CARGO_HOME")
        if not cache_argument:
            raise ValueError(
                "IROHA_CI_CARGO_HOME must name the prepared authenticated Cargo cache"
            )
        authenticated_cache = _canonical_directory(
            Path(cache_argument), label="IROHA_CI_CARGO_HOME"
        )
        for forbidden in (root, target, evidence_path):
            if paths_overlap(lock.path, forbidden):
                raise ValueError("--cargo-lock must be external and disjoint")
            if paths_overlap(authenticated_cache, forbidden):
                raise ValueError("IROHA_CI_CARGO_HOME must be external and disjoint")
        if paths_overlap(authenticated_cache, lock.path):
            raise ValueError("authenticated lock and Cargo cache must be disjoint")
        rustup_argument = os.environ.get("RUSTUP_HOME")
        if not rustup_argument:
            raise ValueError("RUSTUP_HOME must name the caller Rustup toolchain tree")
        caller_rustup_home = _canonical_directory(
            Path(rustup_argument), label="RUSTUP_HOME"
        )
        for forbidden in (root, target, evidence_path, lock.path, authenticated_cache):
            if paths_overlap(caller_rustup_home, forbidden):
                raise ValueError("RUSTUP_HOME must be external and disjoint")
        target_lease = cargo_target.acquire_target(
            target,
            source_root=root,
            source_commit=args.source_commit,
            session=args.target_session,
            windows_paths=True,
        )
        target_initial = target_lease.fingerprint()
        evidence["target"] = {
            "initial": cargo_target.fingerprint_json(target_initial),
            "final": None,
            "provenance": target_lease.provenance_json(),
        }
        state = create_owned_state(evidence_path.parent)
        (state.path / "home").mkdir(mode=0o700)
        (state.path / "tmp").mkdir(mode=0o700)
        cargo_target.assert_no_ancestor_cargo_config(state.path)
        snapshot = state.path / "source"
        private_cargo_home = state.path / "cargo-home"
        cache_opening, private_cache_opening = copy_authenticated_cargo_cache(
            authenticated_cache,
            private_cargo_home,
            qualification,
        )
        private_rustup_home = state.path / "rustup-home"
        rustup_opening, private_rustup_opening = copy_private_toolchain(
            caller_rustup_home,
            private_rustup_home,
        )

        search_path = os.environ.get("PATH", os.defpath)
        git = resolve_tool("git", search_path=search_path, root=root)
        discovery_environment = {
            name: os.environ[name]
            for name in WINDOWS_HOST_ENVIRONMENT + WINDOWS_TOOLCHAIN_ENVIRONMENT
            if name in os.environ and os.environ[name]
        }
        discovery_environment.setdefault("PATH", os.defpath)
        discovery_environment.update(
            {
                "GIT_CONFIG_GLOBAL": os.devnull,
                "GIT_CONFIG_NOSYSTEM": "1",
                "GIT_OPTIONAL_LOCKS": "0",
                "HOME": str(state.path / "home"),
                "LANG": "C",
                "LC_ALL": "C",
                "RUSTUP_AUTO_INSTALL": "0",
                "RUSTUP_HOME": str(private_rustup_home),
                "RUSTUP_TOOLCHAIN": qualification.rust_release,
                "TEMP": str(state.path / "tmp"),
                "TMP": str(state.path / "tmp"),
                "USERPROFILE": str(state.path / "home"),
            }
        )
        source_checkpoint(
            root=root,
            git=git,
            environment=discovery_environment,
            safe_cwd=state.path,
            expected_commit=args.source_commit,
        )
        object_format, expected_tree, entries = git_entries_for_commit(
            root=root,
            git=git,
            environment=discovery_environment,
            safe_cwd=state.path,
            commit=args.source_commit,
        )
        assert_qualification_bound_to_commit(
            qualification_record,
            relative_path=qualification_relative,
            entries=entries,
            object_format=object_format,
            root=root,
            git=git,
            environment=discovery_environment,
            safe_cwd=state.path,
        )
        source_prefix = _closed_git_prefix(git.path, root)
        materialized = materialize_git_blobs(
            git_prefix=source_prefix,
            entries=entries,
            snapshot=snapshot,
            cwd=state.path,
            environment=discovery_environment,
        )
        source = source_fingerprint(materialized)
        manifests = manifest_fingerprint(materialized)
        if manifests.sha256 != qualification.manifest_tree_sha256:
            raise ValueError(
                "Cargo manifest-tree SHA-256 differs from the reviewed qualification"
            )
        build_minimal_git_database(
            source_prefix=source_prefix,
            snapshot=snapshot,
            entries=materialized,
            object_format=object_format,
            expected_tree=expected_tree,
            expected_commit=args.source_commit,
            cwd=state.path,
            environment=discovery_environment,
        )
        installed_lock = install_lock(snapshot, lock)
        snapshot_git_checkpoint(
            snapshot=snapshot,
            git=git,
            commit=args.source_commit,
            safe_cwd=state.path,
            environment=discovery_environment,
        )

        cargo = resolve_tool(
            "cargo",
            search_path=search_path,
            root=root,
            rustup_home=private_rustup_home,
        )
        rustc = resolve_tool(
            "rustc",
            search_path=search_path,
            root=root,
            rustup_home=private_rustup_home,
        )
        rustc_version = _command_output(
            [str(rustc.path), "-Vv"], cwd=state.path, environment=discovery_environment
        )
        cargo_version = _command_output(
            [str(cargo.path), "-Vv"], cwd=state.path, environment=discovery_environment
        )
        if rustc_release(rustc_version) != qualification.rust_release:
            raise ValueError(f"rustc release must be {qualification.rust_release}")
        if cargo_release(cargo_version) != qualification.rust_release:
            raise ValueError(f"cargo release must be {qualification.rust_release}")

        if subcommand == "rust-ci":
            cargo_commands = rust_ci_commands(args.command)
        else:
            cargo_commands = [list(args.command)]
        supplemental_names: set[str] = set()
        for command in cargo_commands:
            _, command_subcommand = _cargo_subcommand(command)
            supplemental_names.update(
                {
                    "fmt": ("cargo-fmt", "rustfmt"),
                    "clippy": ("cargo-clippy", "clippy-driver"),
                    "llvm-cov": ("cargo-llvm-cov",),
                }.get(command_subcommand, ())
            )
            cargo_index, _ = _cargo_subcommand(command)
            cargo_args = command[cargo_index + 2 :]
            if command_subcommand == "llvm-cov" and "nextest" in cargo_args:
                supplemental_names.add("cargo-nextest")
            if command_subcommand == "doc" or (
                command_subcommand == "llvm-cov" and "--doc" in cargo_args
            ):
                supplemental_names.add("rustdoc")
            if command[:2] == ["mold", "--run"]:
                supplemental_names.add("mold")
        supplemental = {
            name: resolve_tool(
                name,
                search_path=search_path,
                root=root,
                rustup_home=private_rustup_home,
            )
            for name in sorted(supplemental_names)
        }

        child_environment = _private_child_environment(
            snapshot=snapshot,
            target=target,
            state=state,
            cargo=cargo,
            cargo_home=private_cargo_home,
            rustup_home=private_rustup_home,
            rustc=rustc,
            source_commit=args.source_commit,
            pass_env=args.pass_env,
        )
        assert_materialized_source(snapshot, materialized, source)
        _make_snapshot_read_only(snapshot)
        snapshot_tree = portable_tree_fingerprint(snapshot)

        def checkpoint() -> None:
            if target_lease is None:
                raise ValueError("Cargo target lease is unavailable")
            target_lease.fingerprint()
            cargo_target.assert_no_ancestor_cargo_config(state.path)
            assert_qualification_bound_to_commit(
                qualification_record,
                relative_path=qualification_relative,
                entries=entries,
                object_format=object_format,
                root=root,
                git=git,
                environment=discovery_environment,
                safe_cwd=state.path,
            )
            assert_stable_file_unchanged(lock, label="--cargo-lock")
            if cargo_cache_tree_fingerprint(authenticated_cache) != cache_opening:
                raise ValueError("prepared authenticated Cargo cache changed")
            if toolchain_tree_fingerprint(caller_rustup_home) != rustup_opening:
                raise ValueError("caller Rustup toolchain tree changed")
            if toolchain_tree_fingerprint(private_rustup_home) != private_rustup_opening:
                raise ValueError("private Rustup toolchain tree changed")
            assert_stable_file_unchanged(installed_lock, label="snapshot Cargo.lock")
            source_checkpoint(
                root=root,
                git=git,
                environment=discovery_environment,
                safe_cwd=state.path,
                expected_commit=args.source_commit,
            )
            snapshot_git_checkpoint(
                snapshot=snapshot,
                git=git,
                commit=args.source_commit,
                safe_cwd=state.path,
                environment=discovery_environment,
            )
            assert_materialized_source(snapshot, materialized, source)
            if portable_tree_fingerprint(snapshot) != snapshot_tree:
                raise ValueError("disposable source snapshot changed")
            assert_tool_unchanged(git, search_path=search_path, root=root)
            assert_tool_unchanged(
                cargo,
                search_path=search_path,
                root=root,
                rustup_home=private_rustup_home,
            )
            assert_tool_unchanged(
                rustc,
                search_path=search_path,
                root=root,
                rustup_home=private_rustup_home,
            )
            for tool in supplemental.values():
                assert_tool_unchanged(
                    tool,
                    search_path=search_path,
                    root=root,
                    rustup_home=private_rustup_home,
                )
            if _command_output(
                [str(rustc.path), "-Vv"], cwd=state.path, environment=child_environment
            ) != rustc_version:
                raise ValueError("rustc identity output changed")
            if _command_output(
                [str(cargo.path), "-Vv"], cwd=state.path, environment=child_environment
            ) != cargo_version:
                raise ValueError("cargo identity output changed")

        returncode = 0
        for raw_command in cargo_commands:
            command = list(raw_command)
            cargo_index, _ = _cargo_subcommand(command)
            command[cargo_index] = str(cargo.path)
            if cargo_index == 2:
                command[0] = str(supplemental["mold"].path)
            checkpoint()
            target_child_started = True
            result = subprocess.run(
                command,
                cwd=snapshot,
                env=child_environment,
                check=False,
            )
            checkpoint()
            if result.returncode != 0:
                returncode = result.returncode
                break
        if target_lease is None:
            raise ValueError("Cargo target lease is unavailable")
        target_final = target_lease.fingerprint()
        evidence.update(
            {
                "cargo_subcommand": subcommand,
                "cargo_commands": len(cargo_commands),
                "cargo_cache": {
                    "copied_to_invocation_private_state": True,
                    "input": _fingerprint_json(cache_opening),
                    "private_initial": _fingerprint_json(private_cache_opening),
                },
                "returncode": returncode,
                "rustup_tree": {
                    "copied_to_invocation_private_state": True,
                    "input": _fingerprint_json(rustup_opening),
                    "private_initial": _fingerprint_json(private_rustup_opening),
                },
                "source": _fingerprint_json(source),
                "snapshot": {
                    "disposable": True,
                    "git_object_format": object_format,
                    "git_tree": expected_tree,
                    "inert_materialized_symlinks": [
                        entry.path for entry in materialized if entry.logical_kind == "symlink"
                    ],
                    "tree": _fingerprint_json(snapshot_tree),
                },
                "target": {
                    **evidence["target"],
                    "final": cargo_target.fingerprint_json(target_final),
                },
                "tools": {
                    "cargo": _tool_json(cargo),
                    "git": _tool_json(git),
                    "rustc": _tool_json(rustc),
                    **{name: _tool_json(tool) for name, tool in supplemental.items()},
                },
                "valid": returncode == 0,
            }
        )
        write_evidence(output, evidence_path, evidence_identity, evidence)
        return returncode
    except BaseException as error:
        evidence["error"] = f"{type(error).__name__}: {error}"
        try:
            write_evidence(output, evidence_path, evidence_identity, evidence)
        except BaseException as evidence_error:
            raise ValueError(
                "corridor failed "
                f"({error}); fail-closed evidence write also failed ({evidence_error})"
            ) from error
        raise
    finally:
        output.close()
        cleanup_errors: list[str] = []
        if target_lease is not None:
            try:
                if target_child_started or not target_lease.created_root:
                    target_lease.release()
                else:
                    target_lease.abort_initialization()
            except (OSError, ValueError) as error:
                cleanup_errors.append(f"Cargo target cleanup failed: {error}")
        if state is not None:
            try:
                remove_owned_state(state)
            except (OSError, ValueError) as error:
                cleanup_errors.append(f"private state cleanup failed: {error}")
        if cleanup_errors:
            raise ValueError("; ".join(cleanup_errors))


def main(argv: Sequence[str] | None = None) -> int:
    try:
        return run(argv)
    except (
        OSError,
        ValueError,
        subprocess.SubprocessError,
    ) as error:
        print(f"run_authenticated_cargo_windows: {error}", file=sys.stderr)
        return 2


if __name__ == "__main__":
    raise SystemExit(main())
