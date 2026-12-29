#!/usr/bin/env python3
"""Build and qualify immutable inputs for the Sumeragi formal corridor.

``manifest`` derives the full source identity of one clean exact commit.
``bundle`` packages only caller-supplied, already-installed formal tools, an
offline Cargo cache, the pinned Rust toolchain, and the reviewed formal
workspace files.  ``qualify`` downloads one numeric GitHub Actions artifact,
reauthenticates the sole deterministic bundle inside it, and exclusively
publishes a candidate qualification record.

This operator never runs Cargo, rustc, Java, TLAPS/TLC, Apalache, Verus, or any
payload from the bundle.  It never downloads or installs tool payloads.  The
runtime preflight remains pending-only until a separate executor is reviewed.
"""

from __future__ import annotations

import argparse
import copy
import hashlib
import json
import os
import re
import secrets
import stat
import struct
import sys
import tempfile
import unicodedata
import zipfile
from dataclasses import dataclass
from pathlib import Path, PurePosixPath
from typing import Any, BinaryIO, Sequence

SCRIPT_DIRECTORY = Path(__file__).resolve().parent
if str(SCRIPT_DIRECTORY) not in sys.path:
    sys.path.insert(0, str(SCRIPT_DIRECTORY))

import authenticated_source_identity as source_identity
import prepare_authenticated_cargo_inputs as transport
import qualify_authenticated_cargo_inputs as cargo_qualifier
import run_authenticated_cargo_windows as corridor
import run_authenticated_sumeragi_formal as formal


BUNDLE_NAME = "iroha-authenticated-sumeragi-formal-inputs-v1.zip"
EXPECTED_REPOSITORY = "hyperledger/iroha"
FIXED_ZIP_TIME = (1980, 1, 1, 0, 0, 0)
READ_CHUNK_BYTES = 1024 * 1024
MAX_BUNDLE_BYTES = 16 * 1024 * 1024 * 1024
MAX_OUTER_OVERHEAD = 64 * 1024 * 1024
MAX_FILE_BYTES = corridor.MAX_SOURCE_FILE_BYTES
MAX_TREE_BYTES = MAX_BUNDLE_BYTES
MAX_ARCHIVE_RECORDS = 400_000
MAX_CACHE_RECORDS = 250_000
MAX_PAYLOAD_RECORDS = 150_000
MAX_SMALL_TEXT_BYTES = 1024 * 1024
MAX_ARTIFACT_ID = (1 << 63) - 1
MAX_CENTRAL_DIRECTORY_BYTES = 128 * 1024 * 1024
ZIP_END_OVERHEAD = 22 + 56 + 20
ZIP_MEMBER_FIXED_OVERHEAD = 30 + 20 + 24 + 46 + 32
TOOLCHAIN = "1.93.1-x86_64-unknown-linux-gnu"
REVIEW_VALUE = re.compile(r"[!-~]{1,256}\Z")
SHA256 = re.compile(r"[0-9a-f]{64}\Z")
ARTIFACT_ID = re.compile(r"[1-9][0-9]{0,18}\Z")
TOOL_PINS: dict[str, dict[str, str | int]] = copy.deepcopy(formal.TOOL_PINS)
EXPECTED_ARCHIVE_ROOTS = {
    "cargo-home",
    "formal-tools",
    "formal-workspace",
    "rustup-home",
}
EXPECTED_TOOL_ROOTS = {"apalache", "java", "tla2tools", "tlapm", "verus"}
__all__ = (
    "BUNDLE_NAME",
    "BundleInspection",
    "inspect_bundle",
    "inspect_bundle_identity",
    "inspect_materialized_bundle",
    "materialize_and_inspect_bundle",
    "materialize_bundle",
)


@dataclass(frozen=True)
class TreeEntry:
    """One stable directory or file selected for the deterministic archive."""

    path: Path
    relative: str
    is_directory: bool
    executable: bool
    size: int
    identity: tuple[int, ...]


@dataclass(frozen=True)
class ArchiveItem:
    """One deterministic archive member, backed by bytes or a stable path."""

    relative: str
    is_directory: bool
    executable: bool
    size: int
    source: Path | None = None
    identity: tuple[int, ...] | None = None
    payload: bytes | None = None


@dataclass(frozen=True)
class BundleInspection:
    """Authenticated identities recovered from one complete formal bundle."""

    bundle: cargo_qualifier.BundleFile
    cargo_cache: corridor.TreeFingerprint
    payload_tree: corridor.TreeFingerprint


def _artifact_id(value: str) -> str:
    if ARTIFACT_ID.fullmatch(value) is None or int(value) > MAX_ARTIFACT_ID:
        raise argparse.ArgumentTypeError(
            "artifact ID must be a positive canonical signed-64-bit decimal"
        )
    return value


def parse_args(argv: Sequence[str] | None = None) -> argparse.Namespace:
    """Parse the explicit source, bundle, and immutable-artifact operations."""

    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="operation", required=True)

    manifest_parser = commands.add_parser(
        "manifest", help="derive a full clean exact-commit source identity"
    )
    manifest_parser.add_argument("--root", type=Path, required=True)
    manifest_parser.add_argument("--source-commit", required=True)

    bundle_parser = commands.add_parser(
        "bundle", help="build the deterministic formal-input upload member"
    )
    bundle_parser.add_argument("--harness-lock", type=Path, required=True)
    bundle_parser.add_argument("--cargo-home", type=Path, required=True)
    bundle_parser.add_argument("--formal-tools", type=Path, required=True)
    bundle_parser.add_argument("--rustup-home", type=Path, required=True)
    bundle_parser.add_argument("--out", type=Path, required=True)

    qualify_parser = commands.add_parser(
        "qualify", help="bind an uploaded formal bundle to its numeric artifact ID"
    )
    qualify_parser.add_argument(
        "--repository",
        default=os.environ.get("GITHUB_REPOSITORY"),
        help="GitHub owner/repository containing the immutable Actions artifact.",
    )
    qualify_parser.add_argument("--artifact-id", type=_artifact_id, required=True)
    qualify_parser.add_argument("--source-commit", required=True)
    qualify_parser.add_argument(
        "--workspace-source-manifest-sha256", required=True
    )
    qualify_parser.add_argument("--reviewed-by", required=True)
    qualify_parser.add_argument("--out", type=Path, required=True)

    args = parser.parse_args(argv)
    if args.operation == "manifest":
        if source_identity.COMMIT.fullmatch(args.source_commit) is None:
            parser.error("--source-commit must be a lowercase 40-character commit")
    elif args.operation == "qualify":
        if args.repository != EXPECTED_REPOSITORY:
            parser.error(f"--repository must be exactly {EXPECTED_REPOSITORY}")
        if source_identity.COMMIT.fullmatch(args.source_commit) is None:
            parser.error("--source-commit must be a lowercase 40-character commit")
        if SHA256.fullmatch(args.workspace_source_manifest_sha256) is None:
            parser.error(
                "--workspace-source-manifest-sha256 must be a lowercase SHA-256"
            )
        if REVIEW_VALUE.fullmatch(args.reviewed_by) is None:
            parser.error(
                "--reviewed-by must be 1..256 printable non-space ASCII bytes"
            )
    return args


def _canonical_input_root(path: Path, *, label: str) -> Path:
    absolute = path.absolute()
    resolved = absolute.resolve(strict=True)
    if absolute != resolved or absolute.is_symlink() or not absolute.is_dir():
        raise ValueError(f"{label} must be a canonical non-symlink directory")
    if resolved == Path(resolved.anchor):
        raise ValueError(f"{label} must not be a filesystem root")
    return resolved


def _canonical_output(path: Path, *, label: str, required_name: str | None = None) -> Path:
    absolute = path.absolute()
    parent = absolute.parent.resolve(strict=True)
    if absolute != parent / absolute.name or absolute.name in ("", ".", ".."):
        raise ValueError(f"{label} must be normalized in an existing directory")
    if required_name is not None and absolute.name != required_name:
        raise ValueError(f"{label} must end in {required_name}")
    if os.path.lexists(absolute):
        raise FileExistsError(f"refusing to replace existing output: {absolute}")
    return absolute


def _path_identity(path: Path) -> tuple[int, ...]:
    metadata = path.lstat()
    return tuple(
        int(getattr(metadata, field)) for field in corridor.STABLE_STAT_FIELDS
    )


def _is_reparse(metadata: os.stat_result) -> bool:
    return corridor._is_reparse_point(metadata)


def _validate_relative_path(relative: str, keys: set[str]) -> None:
    if unicodedata.normalize("NFC", relative) != relative:
        raise ValueError(f"bundle path is not NFC-normalized: {relative!r}")
    corridor.validate_git_path(relative)
    if any(len(component.encode("utf-8")) > 255 for component in relative.split("/")):
        raise ValueError(f"bundle path component is too long: {relative!r}")
    if any(ord(character) == 127 for character in relative):
        raise ValueError(f"bundle path contains a control character: {relative!r}")
    corridor.register_windows_path(relative, keys, label="formal input bundle")


def _root_names(root: Path) -> set[str]:
    return {entry.name for entry in os.scandir(root)}


def _inventory_tree(
    root: Path,
    prefix: str,
    *,
    allow_executable: bool,
    maximum_records: int,
) -> list[TreeEntry]:
    """Return one lexical, race-checked, portable tree inventory."""

    entries: list[TreeEntry] = []
    path_keys: set[str] = set()
    total_bytes = 0

    def visit(path: Path, relative: str) -> None:
        nonlocal total_bytes
        _validate_relative_path(relative, path_keys)
        metadata = path.lstat()
        if path.is_symlink() or _is_reparse(metadata):
            raise ValueError(f"input tree contains a link or reparse point: {relative}")
        opening = _path_identity(path)
        if stat.S_ISDIR(metadata.st_mode):
            entry = TreeEntry(path, relative, True, False, 0, opening)
            entries.append(entry)
            if len(entries) > maximum_records:
                raise ValueError(f"input tree exceeds its record limit: {prefix}")
            children = sorted(path.iterdir(), key=lambda item: item.name)
            for child in children:
                visit(child, f"{relative}/{child.name}")
            if _path_identity(path) != opening:
                raise ValueError(f"input directory changed during inventory: {relative}")
            return
        if not stat.S_ISREG(metadata.st_mode):
            raise ValueError(f"input tree contains a special entry: {relative}")
        if metadata.st_nlink != 1:
            raise ValueError(f"input tree contains a hard-linked file: {relative}")
        if metadata.st_size < 0 or metadata.st_size > MAX_FILE_BYTES:
            raise ValueError(f"input tree file exceeds its byte limit: {relative}")
        executable = bool(metadata.st_mode & 0o111)
        if executable and not allow_executable:
            raise ValueError(f"offline Cargo cache contains an executable: {relative}")
        total_bytes += metadata.st_size
        if total_bytes > MAX_TREE_BYTES:
            raise ValueError(f"input tree exceeds its total byte limit: {prefix}")
        entries.append(
            TreeEntry(
                path,
                relative,
                False,
                executable,
                metadata.st_size,
                opening,
            )
        )
        if len(entries) > maximum_records:
            raise ValueError(f"input tree exceeds its record limit: {prefix}")

    visit(root, prefix)
    return entries


def _open_regular(path: Path, expected: tuple[int, ...]) -> int:
    flags = os.O_RDONLY | getattr(os, "O_BINARY", 0)
    flags |= getattr(os, "O_CLOEXEC", 0) | getattr(os, "O_NOFOLLOW", 0)
    descriptor = os.open(path, flags)
    metadata = os.fstat(descriptor)
    observed = tuple(
        int(getattr(metadata, field)) for field in corridor.STABLE_STAT_FIELDS
    )
    if (
        not stat.S_ISREG(metadata.st_mode)
        or metadata.st_nlink != 1
        or observed != expected
    ):
        os.close(descriptor)
        raise ValueError(f"input file changed before read: {path}")
    return descriptor


def _descriptor_identity(descriptor: int) -> tuple[int, ...]:
    metadata = os.fstat(descriptor)
    return tuple(
        int(getattr(metadata, field)) for field in corridor.STABLE_STAT_FIELDS
    )


def _require_held_identity(
    path: Path,
    descriptor: int,
    expected: tuple[int, ...],
    *,
    label: str,
) -> None:
    """Require a held regular descriptor and its name to retain one identity."""

    metadata = os.fstat(descriptor)
    try:
        named = _path_identity(path)
    except OSError as error:
        raise ValueError(f"{label} changed while held open") from error
    if (
        not stat.S_ISREG(metadata.st_mode)
        or metadata.st_nlink != 1
        or _descriptor_identity(descriptor) != expected
        or named != expected
    ):
        raise ValueError(f"{label} changed while held open")


def _hash_entry(entry: TreeEntry) -> tuple[int, str]:
    descriptor = _open_regular(entry.path, entry.identity)
    digest = hashlib.sha256()
    observed = 0
    try:
        while True:
            chunk = os.read(
                descriptor, min(READ_CHUNK_BYTES, MAX_FILE_BYTES + 1 - observed)
            )
            if not chunk:
                break
            observed += len(chunk)
            if observed > MAX_FILE_BYTES:
                raise ValueError(f"input file exceeds its byte limit: {entry.relative}")
            digest.update(chunk)
        closing = tuple(
            int(getattr(os.fstat(descriptor), field))
            for field in corridor.STABLE_STAT_FIELDS
        )
    finally:
        os.close(descriptor)
    if (
        closing != entry.identity
        or _path_identity(entry.path) != entry.identity
        or observed != entry.size
    ):
        raise ValueError(f"input file changed while hashed: {entry.relative}")
    return observed, digest.hexdigest()


def _tree_fingerprint(entries: Sequence[TreeEntry]) -> corridor.TreeFingerprint:
    digest = hashlib.sha256()
    files = 0
    byte_count = 0
    for entry in entries:
        if entry.is_directory:
            record: dict[str, Any] = {"kind": "directory", "path": entry.relative}
        else:
            observed, sha256 = _hash_entry(entry)
            files += 1
            byte_count += observed
            record = {
                "bytes": observed,
                "executable": entry.executable,
                "kind": "file",
                "path": entry.relative,
                "sha256": sha256,
            }
        digest.update(corridor.canonical_json_bytes(record))
        digest.update(b"\n")
    if files == 0 or byte_count == 0:
        raise ValueError("authenticated input tree must contain non-empty files")
    return corridor.TreeFingerprint(digest.hexdigest(), len(entries), files, byte_count)


def _read_small_text(path: Path, *, label: str) -> str:
    metadata = path.lstat()
    if (
        path.is_symlink()
        or _is_reparse(metadata)
        or not stat.S_ISREG(metadata.st_mode)
        or metadata.st_nlink != 1
        or metadata.st_size <= 0
        or metadata.st_size > MAX_SMALL_TEXT_BYTES
    ):
        raise ValueError(f"{label} must be a bounded singly linked regular file")
    expected = _path_identity(path)
    descriptor = _open_regular(path, expected)
    payload = bytearray()
    try:
        while len(payload) <= MAX_SMALL_TEXT_BYTES:
            chunk = os.read(
                descriptor,
                min(READ_CHUNK_BYTES, MAX_SMALL_TEXT_BYTES + 1 - len(payload)),
            )
            if not chunk:
                break
            payload.extend(chunk)
        closing = tuple(
            int(getattr(os.fstat(descriptor), field))
            for field in corridor.STABLE_STAT_FIELDS
        )
    finally:
        os.close(descriptor)
    if (
        closing != expected
        or _path_identity(path) != expected
        or len(payload) != metadata.st_size
        or len(payload) > MAX_SMALL_TEXT_BYTES
    ):
        raise ValueError(f"{label} changed while read")
    try:
        text = bytes(payload).decode("utf-8", errors="strict")
    except UnicodeDecodeError as error:
        raise ValueError(f"{label} must be UTF-8") from error
    if "\0" in text or "\r" in text:
        raise ValueError(f"{label} is not canonical text")
    return text


def _require_file(path: Path, *, label: str, executable: bool | None = None) -> None:
    metadata = path.lstat()
    if (
        path.is_symlink()
        or _is_reparse(metadata)
        or not stat.S_ISREG(metadata.st_mode)
        or metadata.st_nlink != 1
    ):
        raise ValueError(f"{label} must be a singly linked regular file")
    is_executable = bool(metadata.st_mode & 0o111)
    if executable is not None and is_executable != executable:
        expectation = "executable" if executable else "non-executable"
        raise ValueError(f"{label} must be {expectation}")


def _require_sha256(path: Path, expected: str, *, label: str) -> None:
    _require_file(path, label=label)
    entry = TreeEntry(
        path,
        label,
        False,
        bool(path.lstat().st_mode & 0o111),
        path.lstat().st_size,
        _path_identity(path),
    )
    _, observed = _hash_entry(entry)
    if observed != expected:
        raise ValueError(f"{label} differs from the repository pin")


def _require_archive_marker(path: Path, expected: str, *, label: str) -> None:
    """Require one operator-supplied canonical archive provenance marker."""

    if not os.path.lexists(path):
        raise ValueError(f"{label} is required")
    _require_file(path, label=label, executable=False)
    text = _read_small_text(path, label=label)
    if text != f"{expected}\n":
        raise ValueError(f"{label} differs from the repository archive pin")


def _validate_formal_tools(root: Path) -> None:
    if _root_names(root) != EXPECTED_TOOL_ROOTS:
        raise ValueError("--formal-tools must contain exactly the five pinned tool roots")

    java = root / "java"
    if _root_names(java) != {"temurin-17"}:
        raise ValueError("formal Java payload must use java/temurin-17")
    java_home = java / "temurin-17"
    _require_file(java_home / "bin" / "java", label="Temurin Java", executable=True)
    _require_file(
        java_home / "release", label="Temurin release metadata", executable=False
    )
    release = _read_small_text(java_home / "release", label="Temurin release metadata")
    if (
        release.count('IMPLEMENTOR="Eclipse Adoptium"') != 1
        or re.search(r'(?m)^JAVA_VERSION="17(?:[.+_-][^"\n]*)?"$', release) is None
    ):
        raise ValueError("Java payload is not Temurin major 17")

    tlapm_pin = TOOL_PINS["tlapm"]
    tlapm = (
        root
        / "tlapm"
        / str(tlapm_pin["commit"])
        / "x86_64-linux-gnu"
    )
    if _root_names(root / "tlapm") != {str(tlapm_pin["commit"])} or _root_names(
        root / "tlapm" / str(tlapm_pin["commit"])
    ) != {"x86_64-linux-gnu"}:
        raise ValueError("TLAPM payload topology differs from the pinned Linux tool")
    _require_file(tlapm / "tlapm" / "bin" / "tlapm", label="TLAPM", executable=True)
    _require_archive_marker(
        tlapm / "archive.sha256",
        str(tlapm_pin["archive_sha256"]),
        label="TLAPM archive marker",
    )

    tla_pin = TOOL_PINS["tla2tools"]
    tla_root = root / "tla2tools"
    if _root_names(tla_root) != {str(tla_pin["version"])}:
        raise ValueError("TLA2Tools payload topology differs from its pinned version")
    _require_sha256(
        tla_root / str(tla_pin["version"]) / "tla2tools.jar",
        str(tla_pin["jar_sha256"]),
        label="TLA2Tools jar",
    )
    _require_file(
        tla_root / str(tla_pin["version"]) / "tla2tools.jar",
        label="TLA2Tools jar",
        executable=False,
    )

    apalache_pin = TOOL_PINS["apalache"]
    apalache_root = root / "apalache"
    apalache_version = f"v{apalache_pin['version']}"
    if _root_names(apalache_root) != {apalache_version}:
        raise ValueError("Apalache payload topology differs from its pinned version")
    apalache = apalache_root / apalache_version
    _require_sha256(
        apalache / "bin" / "apalache-mc",
        str(apalache_pin["launcher_sha256"]),
        label="Apalache launcher",
    )
    _require_file(
        apalache / "bin" / "apalache-mc",
        label="Apalache launcher",
        executable=True,
    )
    _require_sha256(
        apalache / "lib" / "apalache.jar",
        str(apalache_pin["jar_sha256"]),
        label="Apalache jar",
    )
    _require_file(
        apalache / "lib" / "apalache.jar",
        label="Apalache jar",
        executable=False,
    )
    _require_archive_marker(
        apalache / "archive.sha256",
        str(apalache_pin["archive_sha256"]),
        label="Apalache archive marker",
    )

    verus_pin = TOOL_PINS["verus"]
    verus_root = root / "verus"
    version = str(verus_pin["version"])
    platform = str(verus_pin["platform"])
    if _root_names(verus_root) != {version} or _root_names(
        verus_root / version
    ) != {platform}:
        raise ValueError("Verus payload topology differs from the pinned Linux tool")
    verus = verus_root / version / platform
    _require_file(verus / "verus", label="Verus", executable=True)
    _require_file(verus / "cargo-verus", label="cargo-verus", executable=True)
    _require_archive_marker(
        verus / "archive.sha256",
        str(verus_pin["archive_sha256"]),
        label="Verus archive marker",
    )


def _validate_rustup(root: Path) -> None:
    if _root_names(root) != {"settings.toml", "toolchains"}:
        raise ValueError(
            "--rustup-home must contain exactly settings.toml and toolchains/"
        )
    _require_file(
        root / "settings.toml", label="Rustup settings", executable=False
    )
    settings = _read_small_text(root / "settings.toml", label="Rustup settings")
    if len(re.findall(r"(?m)^default_toolchain\s*=", settings)) != 1 or re.search(
        rf'(?m)^default_toolchain\s*=\s*"{re.escape(TOOLCHAIN)}"\s*$', settings
    ) is None:
        raise ValueError("Rustup settings do not select the pinned 1.93.1 toolchain")
    toolchains = root / "toolchains"
    if _root_names(toolchains) != {TOOLCHAIN}:
        raise ValueError("Rustup toolchains/ must contain only the pinned Linux toolchain")
    toolchain = toolchains / TOOLCHAIN
    for name in ("cargo", "rustc", "rustdoc"):
        _require_file(
            toolchain / "bin" / name,
            label=f"pinned toolchain {name}",
            executable=True,
        )


def _validate_cache(root: Path) -> None:
    if _root_names(root) != {"git", "registry"}:
        raise ValueError("--cargo-home must contain exactly git/ and registry/")
    for name in ("git", "registry"):
        metadata = (root / name).lstat()
        if (
            (root / name).is_symlink()
            or _is_reparse(metadata)
            or not stat.S_ISDIR(metadata.st_mode)
        ):
            raise ValueError("Cargo cache roots must be ordinary directories")
    if (root / "git" / "checkouts").exists() or (root / "registry" / "src").exists():
        raise ValueError("offline Cargo cache must not contain expanded source trees")


def _validate_lock(path: Path) -> corridor.StableFile:
    lock = cargo_qualifier._lock_input(path)
    if (
        len(lock.payload) != formal.HARNESS_LOCK_BYTES
        or lock.sha256 != formal.HARNESS_LOCK_SHA256
    ):
        raise ValueError("formal harness lock differs from the reviewed source contract")
    return lock


def _inventories(
    cargo_home: Path, formal_tools: Path, rustup_home: Path
) -> tuple[list[TreeEntry], list[TreeEntry], corridor.TreeFingerprint, corridor.TreeFingerprint]:
    cache_entries = _inventory_tree(
        cargo_home,
        "cargo-home",
        allow_executable=False,
        maximum_records=MAX_CACHE_RECORDS,
    )
    tool_entries = _inventory_tree(
        formal_tools,
        "formal-tools",
        allow_executable=True,
        maximum_records=MAX_PAYLOAD_RECORDS,
    )
    rustup_entries = _inventory_tree(
        rustup_home,
        "rustup-home",
        allow_executable=True,
        maximum_records=MAX_PAYLOAD_RECORDS,
    )
    payload_entries = sorted(
        [*tool_entries, *rustup_entries], key=lambda entry: entry.relative
    )
    if len(payload_entries) > MAX_PAYLOAD_RECORDS:
        raise ValueError("formal tool and Rustup payload exceeds its record limit")
    all_entries = [*cache_entries, *payload_entries]
    keys: set[str] = set()
    for entry in all_entries:
        _validate_relative_path(entry.relative, keys)
    cache_fingerprint = _tree_fingerprint(cache_entries)
    payload_fingerprint = _tree_fingerprint(payload_entries)
    if cache_fingerprint.bytes + payload_fingerprint.bytes > MAX_TREE_BYTES:
        raise ValueError("formal bundle input trees exceed their total byte limit")
    return cache_entries, payload_entries, cache_fingerprint, payload_fingerprint


def _archive_items(
    lock: corridor.StableFile,
    cache_entries: Sequence[TreeEntry],
    payload_entries: Sequence[TreeEntry],
) -> list[ArchiveItem]:
    items = [
        ArchiveItem("formal-workspace", True, False, 0),
        ArchiveItem(
            "formal-workspace/Cargo.lock",
            False,
            False,
            len(lock.payload),
            payload=lock.payload,
        ),
        ArchiveItem(
            "formal-workspace/Cargo.toml",
            False,
            False,
            len(formal.FORMAL_MANIFEST_BYTES),
            payload=formal.FORMAL_MANIFEST_BYTES,
        ),
    ]
    for entry in [*cache_entries, *payload_entries]:
        items.append(
            ArchiveItem(
                entry.relative,
                entry.is_directory,
                entry.executable,
                entry.size,
                source=entry.path,
                identity=entry.identity,
            )
        )
    items.sort(key=lambda item: item.relative)
    if len(items) > MAX_ARCHIVE_RECORDS:
        raise ValueError("formal input bundle exceeds its archive record limit")
    keys: set[str] = set()
    for item in items:
        _validate_relative_path(item.relative, keys)
    _stored_zip_upper_bound(items)
    return items


def _stored_zip_upper_bound(items: Sequence[ArchiveItem]) -> int:
    """Reject a stored ZIP whose data plus worst-case metadata exceeds its cap."""

    total = ZIP_END_OVERHEAD
    central_directory_bytes = 0
    for item in items:
        archived_name = item.relative + ("/" if item.is_directory else "")
        name_bytes = len(archived_name.encode("utf-8"))
        # Count a local and central filename plus worst-case ZIP64 extras and
        # a data descriptor even though the seekable writer normally omits it.
        total += item.size + ZIP_MEMBER_FIXED_OVERHEAD + 2 * name_bytes
        if total > MAX_BUNDLE_BYTES:
            raise ValueError(
                "formal input bundle would exceed its stored-ZIP byte limit"
            )
        central_directory_bytes += 46 + 32 + name_bytes
        if central_directory_bytes > MAX_CENTRAL_DIRECTORY_BYTES:
            raise ValueError(
                "formal input bundle central directory would exceed its byte limit"
            )
    return total


def _preflight_zip_directory(
    source: BinaryIO,
    *,
    label: str,
    maximum_entries: int,
    maximum_directory_bytes: int,
) -> None:
    """Bound a canonical ZIP central directory before ``zipfile`` allocates it."""

    source.seek(0, os.SEEK_END)
    size = source.tell()
    if size < 22:
        raise zipfile.BadZipFile(f"{label} is shorter than a ZIP end record")
    source.seek(size - 22)
    end = source.read(22)
    if len(end) != 22:
        raise zipfile.BadZipFile(f"{label} end record is truncated")
    (
        signature,
        disk,
        central_disk,
        disk_entries,
        entries,
        directory_bytes,
        directory_offset,
        comment_bytes,
    ) = struct.unpack("<4s4H2LH", end)
    if signature != b"PK\x05\x06":
        raise zipfile.BadZipFile(f"{label} end record signature differs")
    if comment_bytes != 0:
        raise ValueError(f"{label} must have one canonical comment-free end record")
    if disk != 0 or central_disk != 0 or disk_entries != entries:
        raise ValueError(f"{label} must be a single-disk ZIP")

    sentinel = (
        entries == 0xFFFF
        or directory_bytes == 0xFFFFFFFF
        or directory_offset == 0xFFFFFFFF
    )
    central_end = size - 22
    if sentinel:
        if size < 22 + 20 + 56:
            raise zipfile.BadZipFile(f"{label} ZIP64 records are truncated")
        locator_offset = size - 22 - 20
        source.seek(locator_offset)
        locator = source.read(20)
        if len(locator) != 20:
            raise zipfile.BadZipFile(f"{label} ZIP64 locator is truncated")
        locator_signature, locator_disk, zip64_offset, locator_disks = struct.unpack(
            "<4sLQL", locator
        )
        if (
            locator_signature != b"PK\x06\x07"
            or locator_disk != 0
            or locator_disks != 1
            or zip64_offset + 56 != locator_offset
        ):
            raise ValueError(f"{label} ZIP64 locator is non-canonical")
        source.seek(zip64_offset)
        zip64 = source.read(56)
        if len(zip64) != 56:
            raise zipfile.BadZipFile(f"{label} ZIP64 end record is truncated")
        (
            zip64_signature,
            record_bytes,
            made_by,
            needed,
            zip64_disk,
            zip64_central_disk,
            zip64_disk_entries,
            zip64_entries,
            zip64_directory_bytes,
            zip64_directory_offset,
        ) = struct.unpack("<4sQ2H2L4Q", zip64)
        if (
            zip64_signature != b"PK\x06\x06"
            or record_bytes != 44
            or made_by < 45
            or needed < 45
            or zip64_disk != 0
            or zip64_central_disk != 0
            or zip64_disk_entries != zip64_entries
            or (entries != 0xFFFF and entries != zip64_entries)
            or (
                directory_bytes != 0xFFFFFFFF
                and directory_bytes != zip64_directory_bytes
            )
            or (
                directory_offset != 0xFFFFFFFF
                and directory_offset != zip64_directory_offset
            )
        ):
            raise ValueError(f"{label} ZIP64 end record is non-canonical")
        entries = zip64_entries
        directory_bytes = zip64_directory_bytes
        directory_offset = zip64_directory_offset
        central_end = zip64_offset
    if (
        entries <= 0
        or entries > maximum_entries
        or directory_bytes <= 0
        or directory_bytes > maximum_directory_bytes
        or directory_offset + directory_bytes != central_end
    ):
        raise ValueError(f"{label} central directory exceeds its canonical bounds")
    source.seek(0)


def _zip_info(item: ArchiveItem) -> zipfile.ZipInfo:
    info = zipfile.ZipInfo(
        item.relative + ("/" if item.is_directory else ""), FIXED_ZIP_TIME
    )
    info.compress_type = zipfile.ZIP_STORED
    info.create_system = 3
    info.external_attr = (
        (stat.S_IFDIR | 0o700) << 16 | 0x10
        if item.is_directory
        else (stat.S_IFREG | (0o700 if item.executable else 0o600)) << 16
    )
    info.file_size = item.size
    info.compress_size = item.size
    # ZipFile overwrites this when writing.  Supplying the canonical initial
    # value also makes direct validation of generated metadata well-defined.
    info.header_offset = 0
    return info


def _stream_item(item: ArchiveItem, destination: BinaryIO) -> tuple[int, str]:
    if item.source is None or item.identity is None:
        raise ValueError("archive source item is incomplete")
    entry = TreeEntry(
        item.source,
        item.relative,
        False,
        item.executable,
        item.size,
        item.identity,
    )
    descriptor = _open_regular(entry.path, entry.identity)
    digest = hashlib.sha256()
    observed = 0
    try:
        while True:
            chunk = os.read(
                descriptor, min(READ_CHUNK_BYTES, MAX_FILE_BYTES + 1 - observed)
            )
            if not chunk:
                break
            observed += len(chunk)
            if observed > MAX_FILE_BYTES:
                raise ValueError(f"input file exceeds its byte limit: {item.relative}")
            digest.update(chunk)
            destination.write(chunk)
        closing = tuple(
            int(getattr(os.fstat(descriptor), field))
            for field in corridor.STABLE_STAT_FIELDS
        )
    finally:
        os.close(descriptor)
    if (
        closing != entry.identity
        or _path_identity(entry.path) != entry.identity
        or observed != entry.size
    ):
        raise ValueError(f"input file changed while packaged: {item.relative}")
    return observed, digest.hexdigest()


def build_bundle(path: Path, items: Sequence[ArchiveItem]) -> cargo_qualifier.BundleFile:
    """Write one deterministic stored ZIP through an exclusive descriptor."""

    descriptor = os.open(
        path,
        os.O_RDWR | os.O_CREAT | os.O_EXCL | getattr(os, "O_CLOEXEC", 0),
        0o600,
    )
    created_inode = (os.fstat(descriptor).st_dev, os.fstat(descriptor).st_ino)
    try:
        try:
            with os.fdopen(descriptor, "w+b", closefd=True) as output:
                descriptor = -1
                with zipfile.ZipFile(
                    output, "w", compression=zipfile.ZIP_STORED, allowZip64=True
                ) as archive:
                    for item in items:
                        info = _zip_info(item)
                        if item.is_directory:
                            archive.writestr(info, b"")
                        elif item.payload is not None:
                            archive.writestr(info, item.payload)
                        else:
                            with archive.open(info, "w", force_zip64=True) as member:
                                observed, _ = _stream_item(item, member)
                            if observed != item.size:
                                raise ValueError(
                                    f"bundle member length changed: {item.relative}"
                                )
                output.flush()
                os.fsync(output.fileno())
        finally:
            if descriptor >= 0:
                os.close(descriptor)
        return inspect_bundle_identity(path)
    except BaseException:
        _unlink_owned_inode(path, created_inode)
        raise


def _inspect_regular_identity(
    path: Path, maximum: int, *, label: str
) -> cargo_qualifier.BundleFile:
    metadata = path.lstat()
    if (
        path.is_symlink()
        or _is_reparse(metadata)
        or not stat.S_ISREG(metadata.st_mode)
        or metadata.st_nlink != 1
        or metadata.st_size <= 0
        or metadata.st_size > maximum
    ):
        raise ValueError(f"{label} must be a bounded singly linked regular file")
    opening = _path_identity(path)
    digest = hashlib.sha256()
    size = 0
    descriptor = _open_regular(path, opening)
    try:
        while True:
            chunk = os.read(
                descriptor, min(READ_CHUNK_BYTES, maximum + 1 - size)
            )
            if not chunk:
                break
            size += len(chunk)
            if size > maximum:
                raise ValueError(f"{label} exceeds its byte limit")
            digest.update(chunk)
        closing = tuple(
            int(getattr(os.fstat(descriptor), field))
            for field in corridor.STABLE_STAT_FIELDS
        )
    finally:
        os.close(descriptor)
    if closing != opening or _path_identity(path) != opening:
        raise ValueError(f"{label} changed while hashed")
    return cargo_qualifier.BundleFile(path, size, digest.hexdigest(), opening)


def inspect_bundle_identity(path: Path) -> cargo_qualifier.BundleFile:
    """Return one stable bounded formal-bundle identity."""

    return _inspect_regular_identity(
        path, MAX_BUNDLE_BYTES, label="formal input bundle"
    )


def _safe_member(info: zipfile.ZipInfo, keys: set[str]) -> tuple[str, bool, bool]:
    try:
        info.filename.encode("ascii")
    except UnicodeEncodeError:
        expected_flags = 0x800
    else:
        expected_flags = 0
    if info.flag_bits != expected_flags or info.compress_type != zipfile.ZIP_STORED:
        raise ValueError("formal input bundle member must be unencrypted and stored")
    if info.date_time != FIXED_ZIP_TIME or info.create_system != 3 or info.comment:
        raise ValueError("formal input bundle member metadata is not deterministic")
    if info.orig_filename != info.filename:
        raise ValueError("formal input bundle member name is ambiguous")
    name = info.filename
    if "\\" in name or "\0" in name:
        raise ValueError("formal input bundle contains a non-portable path")
    raw = name[:-1] if name.endswith("/") else name
    candidate = PurePosixPath(raw)
    if (
        not candidate.parts
        or candidate.is_absolute()
        or any(part in ("", ".", "..") for part in candidate.parts)
    ):
        raise ValueError("formal input bundle contains an unsafe path")
    relative = candidate.as_posix()
    if raw != relative:
        raise ValueError("formal input bundle path is not lexically normalized")
    _validate_relative_path(relative, keys)
    mode = (info.external_attr >> 16) & 0xFFFF
    kind = stat.S_IFMT(mode)
    is_directory = info.is_dir()
    if is_directory:
        expected_external_attr = (stat.S_IFDIR | 0o700) << 16 | 0x10
        if (
            kind != stat.S_IFDIR
            or (mode & 0o777) != 0o700
            or info.external_attr != expected_external_attr
            or info.file_size != 0
            or info.compress_size != 0
        ):
            raise ValueError("formal input bundle directory mode is invalid")
        executable = False
    else:
        permissions = mode & 0o777
        expected_external_attr = (stat.S_IFREG | permissions) << 16
        if (
            kind != stat.S_IFREG
            or permissions not in (0o600, 0o700)
            or info.external_attr != expected_external_attr
        ):
            raise ValueError("formal input bundle file mode is invalid")
        executable = permissions == 0o700
        if info.file_size < 0 or info.file_size > MAX_FILE_BYTES:
            raise ValueError("formal input bundle contains an oversized file")
        if info.compress_size != info.file_size:
            raise ValueError("stored formal input bundle member length is inconsistent")
    zip64_values: list[int] = []
    if info.file_size > zipfile.ZIP64_LIMIT:
        zip64_values.append(info.file_size)
    if info.compress_size > zipfile.ZIP64_LIMIT:
        zip64_values.append(info.compress_size)
    if info.header_offset > zipfile.ZIP64_LIMIT:
        zip64_values.append(info.header_offset)
    expected_extra = (
        struct.pack("<HH", 0x0001, 8 * len(zip64_values))
        + b"".join(struct.pack("<Q", value) for value in zip64_values)
        if zip64_values
        else b""
    )
    expected_version = 45 if zip64_values else 20
    if (
        info.extra != expected_extra
        or info.create_version != expected_version
        or info.extract_version != expected_version
        or info.internal_attr != 0
        or info.volume != 0
        or info.reserved != 0
    ):
        raise ValueError("formal input bundle central metadata is not canonical")
    if candidate.parts[:3] in (
        ("cargo-home", "git", "checkouts"),
        ("cargo-home", "registry", "src"),
    ):
        raise ValueError("formal input bundle contains expanded Cargo source")
    return relative, is_directory, executable


def _validate_local_header(
    source: BinaryIO, info: zipfile.ZipInfo, *, force_zip64: bool
) -> int:
    """Validate one exact local header and return its following byte offset."""

    source.seek(info.header_offset)
    payload = source.read(zipfile.sizeFileHeader)
    if len(payload) != zipfile.sizeFileHeader:
        raise zipfile.BadZipFile(
            f"formal input bundle local header is truncated: {info.filename}"
        )
    header = struct.unpack(zipfile.structFileHeader, payload)
    filename = source.read(header[zipfile._FH_FILENAME_LENGTH])
    extra = source.read(header[zipfile._FH_EXTRA_FIELD_LENGTH])
    try:
        expected_filename = info.filename.encode("ascii")
    except UnicodeEncodeError:
        expected_filename = info.filename.encode("utf-8")
    requires_zip64 = (
        force_zip64
        or info.file_size > zipfile.ZIP64_LIMIT
        or info.compress_size > zipfile.ZIP64_LIMIT
    )
    expected_extra = (
        struct.pack("<HHQQ", 1, 16, info.file_size, info.compress_size)
        if requires_zip64
        else b""
    )
    expected_size = (
        0xFFFFFFFF
        if info.file_size > zipfile.ZIP64_LIMIT
        else info.file_size
    )
    expected_compressed = (
        0xFFFFFFFF
        if info.compress_size > zipfile.ZIP64_LIMIT
        else info.compress_size
    )
    if (
        header[zipfile._FH_SIGNATURE] != zipfile.stringFileHeader
        or header[zipfile._FH_EXTRACT_VERSION] != info.extract_version
        or header[zipfile._FH_EXTRACT_SYSTEM] != 0
        or header[zipfile._FH_GENERAL_PURPOSE_FLAG_BITS] != info.flag_bits
        or header[zipfile._FH_COMPRESSION_METHOD] != zipfile.ZIP_STORED
        or header[zipfile._FH_LAST_MOD_TIME] != 0
        or header[zipfile._FH_LAST_MOD_DATE] != 33
        or header[zipfile._FH_CRC] != info.CRC
        or header[zipfile._FH_COMPRESSED_SIZE] != expected_compressed
        or header[zipfile._FH_UNCOMPRESSED_SIZE] != expected_size
        or filename != expected_filename
        or extra != expected_extra
    ):
        raise ValueError(
            f"formal input bundle local header is non-canonical: {info.filename}"
        )
    return (
        info.header_offset
        + zipfile.sizeFileHeader
        + len(filename)
        + len(extra)
        + info.compress_size
    )


def materialize_bundle(bundle: Path, destination_root: Path) -> set[str]:
    """Safely extract one authenticated-layout bundle into an empty directory.

    The caller owns the destination lifetime.  This function never replaces an
    entry and leaves any partial tree in place on failure so the caller can
    discard its independently owned staging directory.
    """

    absolute = destination_root.absolute()
    staging = absolute.resolve(strict=True)
    if (
        absolute != staging
        or absolute.is_symlink()
        or not absolute.is_dir()
        or any(staging.iterdir())
    ):
        raise ValueError("bundle destination must be a canonical empty directory")
    staging_identity = (staging.stat().st_dev, staging.stat().st_ino)
    opening = inspect_bundle_identity(bundle)
    descriptor = _open_regular(bundle, opening.identity)
    try:
        with os.fdopen(descriptor, "rb", closefd=True) as held_bundle:
            descriptor = -1
            try:
                _preflight_zip_directory(
                    held_bundle,
                    label="formal input bundle",
                    maximum_entries=MAX_ARCHIVE_RECORDS,
                    maximum_directory_bytes=MAX_CENTRAL_DIRECTORY_BYTES,
                )
                try:
                    archive = zipfile.ZipFile(held_bundle)
                except zipfile.BadZipFile as error:
                    raise ValueError(
                        f"invalid formal input bundle ZIP: {error}"
                    ) from error
                with archive:
                    if archive.comment:
                        raise ValueError(
                            "formal input bundle archive comment is forbidden"
                        )
                    infos = archive.infolist()
                    if not infos or len(infos) > MAX_ARCHIVE_RECORDS:
                        raise ValueError(
                            "formal input bundle has an invalid record count"
                        )
                    keys: set[str] = set()
                    paths: set[str] = set()
                    directories: set[str] = set()
                    validated: list[tuple[zipfile.ZipInfo, str, bool, bool]] = []
                    total = 0
                    previous = ""
                    local_end = 0
                    for info in infos:
                        if info.header_offset != local_end:
                            raise ValueError(
                                "formal input bundle local members are not "
                                "contiguous and ordered"
                            )
                        relative, is_directory, executable = _safe_member(info, keys)
                        force_zip64 = (
                            not is_directory
                            and relative
                            not in {
                                "formal-workspace/Cargo.lock",
                                "formal-workspace/Cargo.toml",
                            }
                        )
                        local_end = _validate_local_header(
                            held_bundle, info, force_zip64=force_zip64
                        )
                        if relative in paths:
                            raise ValueError(
                                "formal input bundle contains duplicate paths"
                            )
                        if previous and relative <= previous:
                            raise ValueError(
                                "formal input bundle members are not in lexical order"
                            )
                        previous = relative
                        paths.add(relative)
                        if is_directory:
                            directories.add(relative)
                        else:
                            total += info.file_size
                            if total > MAX_TREE_BYTES:
                                raise ValueError(
                                    "formal input bundle exceeds its total byte limit"
                                )
                        validated.append(
                            (info, relative, is_directory, executable)
                        )
                    if local_end != archive.start_dir:
                        raise ValueError(
                            "formal input bundle local records have trailing padding"
                        )
                    roots = {PurePosixPath(path).parts[0] for path in paths}
                    if roots != EXPECTED_ARCHIVE_ROOTS:
                        raise ValueError(
                            "formal input bundle top-level layout is not exact"
                        )
                    for path in paths:
                        parts = PurePosixPath(path).parts
                        for depth in range(1, len(parts)):
                            ancestor = "/".join(parts[:depth])
                            if ancestor not in directories:
                                raise ValueError(
                                    "formal input bundle omits explicit directory: "
                                    f"{ancestor}"
                                )
                    for info, relative, is_directory, executable in validated:
                        destination = staging.joinpath(
                            *PurePosixPath(relative).parts
                        )
                        if is_directory:
                            destination.mkdir(
                                mode=0o700, parents=False, exist_ok=False
                            )
                            continue
                        flags = os.O_WRONLY | os.O_CREAT | os.O_EXCL
                        flags |= getattr(os, "O_CLOEXEC", 0) | getattr(
                            os, "O_NOFOLLOW", 0
                        )
                        output_descriptor = os.open(
                            destination, flags, 0o700 if executable else 0o600
                        )
                        try:
                            with archive.open(info) as source:
                                observed = 0
                                while True:
                                    chunk = source.read(
                                        min(
                                            READ_CHUNK_BYTES,
                                            info.file_size + 1 - observed,
                                        )
                                    )
                                    if not chunk:
                                        break
                                    observed += len(chunk)
                                    if observed > info.file_size:
                                        raise ValueError(
                                            "formal input bundle member expanded "
                                            "unexpectedly"
                                        )
                                    view = memoryview(chunk)
                                    while view:
                                        written = os.write(output_descriptor, view)
                                        if written <= 0:
                                            raise OSError(
                                                "formal input extraction made no "
                                                "progress"
                                            )
                                        view = view[written:]
                            if observed != info.file_size:
                                raise ValueError(
                                    "formal input bundle member length is invalid"
                                )
                            os.fsync(output_descriptor)
                        finally:
                            os.close(output_descriptor)
            finally:
                _require_held_identity(
                    bundle,
                    held_bundle.fileno(),
                    opening.identity,
                    label="formal input bundle",
                )
    finally:
        if descriptor >= 0:
            os.close(descriptor)
    if (staging.stat().st_dev, staging.stat().st_ino) != staging_identity:
        raise ValueError("bundle destination changed identity during extraction")
    return paths


def inspect_materialized_bundle(
    root: Path,
) -> tuple[corridor.TreeFingerprint, corridor.TreeFingerprint]:
    """Validate and fingerprint one already-materialized formal input tree."""

    root = _canonical_input_root(root, label="materialized formal input root")
    root_identity = _path_identity(root)
    workspace = root / "formal-workspace"
    cargo_home = root / "cargo-home"
    formal_tools = root / "formal-tools"
    rustup_home = root / "rustup-home"

    def validate_contract() -> None:
        if _root_names(root) != EXPECTED_ARCHIVE_ROOTS:
            raise ValueError("formal input bundle materialized unexpected roots")
        if _root_names(workspace) != {"Cargo.lock", "Cargo.toml"}:
            raise ValueError("formal workspace bundle layout is not exact")
        manifest_payload = formal._read_regular(
            workspace / "Cargo.toml", formal.MAX_SOURCE_BYTES
        )
        if manifest_payload != formal.FORMAL_MANIFEST_BYTES:
            raise ValueError(
                "formal Cargo.toml differs from its reviewed generated bytes"
            )
        _validate_lock(workspace / "Cargo.lock")
        _validate_cache(cargo_home)
        _validate_formal_tools(formal_tools)
        _validate_rustup(rustup_home)

    validate_contract()
    first = _inventories(cargo_home, formal_tools, rustup_home)
    validate_contract()
    second = _inventories(cargo_home, formal_tools, rustup_home)
    if first != second or _path_identity(root) != root_identity:
        raise ValueError("materialized formal inputs changed while inspected")
    return first[2], first[3]


def materialize_and_inspect_bundle(
    path: Path, destination_root: Path
) -> BundleInspection:
    """Materialize, validate, and bind one bundle to its recovered identities."""

    bundle = inspect_bundle_identity(path)
    materialize_bundle(path, destination_root)
    cache, payload = inspect_materialized_bundle(destination_root)
    if inspect_bundle_identity(path) != bundle:
        raise ValueError("formal input bundle changed while materialized")
    return BundleInspection(bundle, cache, payload)


def _clear_owned_directory(descriptor: int) -> None:
    """Clear only ordinary entries still anchored below one held directory FD."""

    for name in sorted(os.listdir(descriptor)):
        named = os.stat(name, dir_fd=descriptor, follow_symlinks=False)
        if stat.S_ISDIR(named.st_mode):
            flags = os.O_RDONLY | getattr(os, "O_DIRECTORY", 0)
            flags |= getattr(os, "O_CLOEXEC", 0) | getattr(os, "O_NOFOLLOW", 0)
            child = os.open(name, flags, dir_fd=descriptor)
            try:
                held = os.fstat(child)
                if (
                    (held.st_dev, held.st_ino) != (named.st_dev, named.st_ino)
                    or not stat.S_ISDIR(held.st_mode)
                ):
                    raise ValueError("cleanup directory changed before it was opened")
                _clear_owned_directory(child)
                repeated = os.stat(name, dir_fd=descriptor, follow_symlinks=False)
                if (repeated.st_dev, repeated.st_ino) != (held.st_dev, held.st_ino):
                    raise ValueError("cleanup directory path was replaced")
            finally:
                os.close(child)
            os.rmdir(name, dir_fd=descriptor)
            continue
        if stat.S_ISREG(named.st_mode) and named.st_nlink == 1:
            flags = os.O_RDONLY | getattr(os, "O_BINARY", 0)
            flags |= getattr(os, "O_CLOEXEC", 0) | getattr(os, "O_NOFOLLOW", 0)
            child = os.open(name, flags, dir_fd=descriptor)
            try:
                held = os.fstat(child)
                if (
                    (held.st_dev, held.st_ino) != (named.st_dev, named.st_ino)
                    or not stat.S_ISREG(held.st_mode)
                    or held.st_nlink != 1
                ):
                    raise ValueError("cleanup file changed before it was opened")
                repeated = os.stat(name, dir_fd=descriptor, follow_symlinks=False)
                if (repeated.st_dev, repeated.st_ino) != (held.st_dev, held.st_ino):
                    raise ValueError("cleanup file path was replaced")
            finally:
                os.close(child)
            os.unlink(name, dir_fd=descriptor)
            continue
        raise ValueError("refusing to remove a replaced or special cleanup entry")
    if os.listdir(descriptor):
        raise ValueError("cleanup directory changed while emptied")


def _remove_owned_tree(path: Path, expected_inode: tuple[int, int]) -> None:
    """Quarantine and remove only the exact temporary directory we created."""

    try:
        opening = path.lstat()
    except FileNotFoundError:
        return
    if (
        (opening.st_dev, opening.st_ino) != expected_inode
        or path.is_symlink()
        or not stat.S_ISDIR(opening.st_mode)
    ):
        raise ValueError("bundle inspection directory was replaced; refusing cleanup")
    container = Path(
        tempfile.mkdtemp(prefix=f".{path.name}.cleanup-", dir=path.parent)
    )
    container_inode = (container.stat().st_dev, container.stat().st_ino)
    quarantined = container / "tree"
    try:
        os.rename(path, quarantined)
        moved = quarantined.lstat()
        if (moved.st_dev, moved.st_ino) != expected_inode:
            # A same-UID peer replaced the name between validation and rename.
            # Retain that replacement in quarantine; moving it back could
            # overwrite a newer caller-owned path in a second race window.
            raise ValueError("bundle inspection directory changed during quarantine")
        flags = os.O_RDONLY | getattr(os, "O_DIRECTORY", 0)
        flags |= getattr(os, "O_CLOEXEC", 0) | getattr(os, "O_NOFOLLOW", 0)
        descriptor = os.open(quarantined, flags)
        try:
            held = os.fstat(descriptor)
            if (held.st_dev, held.st_ino) != expected_inode:
                raise ValueError("quarantined inspection directory changed identity")
            _clear_owned_directory(descriptor)
        finally:
            os.close(descriptor)
        repeated = quarantined.lstat()
        if (repeated.st_dev, repeated.st_ino) != expected_inode:
            raise ValueError("quarantined inspection path was replaced")
        os.rmdir(quarantined)
        repeated_container = container.lstat()
        if (repeated_container.st_dev, repeated_container.st_ino) != container_inode:
            raise ValueError("inspection cleanup container was replaced")
        os.rmdir(container)
    except BaseException:
        # Never recurse through a name whose exact identity is no longer ours.
        raise


def inspect_bundle(path: Path, *, working_directory: Path) -> BundleInspection:
    """Extract and fully reauthenticate one deterministic formal-input bundle."""

    bundle = inspect_bundle_identity(path)
    staging = Path(
        tempfile.mkdtemp(prefix=".iroha-formal-input-inspect-", dir=working_directory)
    ).resolve(strict=True)
    identity = (staging.stat().st_dev, staging.stat().st_ino)
    try:
        inspection = materialize_and_inspect_bundle(path, staging)
        if inspection.bundle != bundle:
            raise ValueError("formal input bundle changed while inspected")
        return inspection
    finally:
        _remove_owned_tree(staging, identity)


def _actions_bundle_entry(entries: Sequence[zipfile.ZipInfo]) -> zipfile.ZipInfo:
    if len(entries) != 1:
        raise ValueError(f"Actions artifact must contain exactly one {BUNDLE_NAME}")
    entry = entries[0]
    if entry.orig_filename != entry.filename:
        raise ValueError("Actions artifact bundle entry name is ambiguous")
    if entry.filename != BUNDLE_NAME:
        raise ValueError(f"Actions artifact must contain exactly one {BUNDLE_NAME}")
    if not transport.regular_zip_entry(entry, allow_directory=False):
        raise ValueError("Actions artifact bundle entry is not a regular file")
    if entry.flag_bits & 0x1:
        raise ValueError("Actions artifact bundle entry must not be encrypted")
    if entry.file_size <= 0 or entry.file_size > MAX_BUNDLE_BYTES:
        raise ValueError("uploaded formal input bundle has an invalid byte length")
    return entry


def _extract_actions_bundle(
    outer: Path,
    destination: Path,
    *,
    expected_outer_identity: tuple[int, ...] | None = None,
) -> cargo_qualifier.BundleFile:
    maximum = MAX_BUNDLE_BYTES + MAX_OUTER_OVERHEAD
    opening = transport._stable_archive_identity(outer, maximum)
    if expected_outer_identity is not None and opening != expected_outer_identity:
        raise ValueError("Actions artifact ZIP changed after download")
    outer_descriptor = _open_regular(outer, opening)
    destination_inode: tuple[int, int] | None = None
    try:
        with os.fdopen(outer_descriptor, "rb", closefd=True) as held_outer:
            outer_descriptor = -1
            try:
                _preflight_zip_directory(
                    held_outer,
                    label="Actions artifact ZIP",
                    maximum_entries=1,
                    maximum_directory_bytes=16 * 1024,
                )
                with zipfile.ZipFile(held_outer) as archive:
                    entry = _actions_bundle_entry(archive.infolist())
                    flags = os.O_WRONLY | os.O_CREAT | os.O_EXCL
                    flags |= getattr(os, "O_CLOEXEC", 0) | getattr(
                        os, "O_NOFOLLOW", 0
                    )
                    descriptor = os.open(destination, flags, 0o600)
                    created = os.fstat(descriptor)
                    destination_inode = (created.st_dev, created.st_ino)
                    try:
                        with archive.open(entry) as source, os.fdopen(
                            descriptor, "wb", closefd=True
                        ) as output:
                            descriptor = -1
                            observed, digest = transport.stream_bounded(
                                source, output, MAX_BUNDLE_BYTES
                            )
                            output.flush()
                            os.fsync(output.fileno())
                    finally:
                        if descriptor >= 0:
                            os.close(descriptor)
            finally:
                _require_held_identity(
                    outer,
                    held_outer.fileno(),
                    opening,
                    label="Actions artifact ZIP",
                )
        identity = inspect_bundle_identity(destination)
        if identity.size != observed or identity.sha256 != digest:
            raise ValueError("downloaded formal input bundle changed after extraction")
        return identity
    except BaseException:
        if destination_inode is not None:
            _unlink_owned_inode(destination, destination_inode)
        raise
    finally:
        if outer_descriptor >= 0:
            os.close(outer_descriptor)


def _download_actions_bundle(
    repository: str,
    artifact_id: str,
    token: str,
    *,
    working_directory: Path,
) -> tuple[Path, tuple[int, int], Path, cargo_qualifier.BundleFile]:
    nonce = secrets.token_hex(16)
    outer = working_directory / f".{BUNDLE_NAME}.artifact-{nonce}.zip"
    bundle = working_directory / f".{BUNDLE_NAME}.download-{nonce}"
    maximum = MAX_BUNDLE_BYTES + MAX_OUTER_OVERHEAD
    outer_inode: tuple[int, int] | None = None
    bundle_identity: cargo_qualifier.BundleFile | None = None
    try:
        downloaded = transport.download_artifact(
            repository, artifact_id, token, maximum, outer
        )
        if downloaded != outer:
            raise ValueError("Actions artifact downloader returned an unexpected path")
        opening = transport._stable_archive_identity(outer, maximum)
        outer_inode = (opening[0], opening[1])
        bundle_identity = _extract_actions_bundle(
            outer, bundle, expected_outer_identity=opening
        )
        return outer, outer_inode, bundle, bundle_identity
    except BaseException:
        if outer_inode is not None:
            _unlink_owned_inode(outer, outer_inode)
        if bundle_identity is not None:
            _unlink_owned_inode(
                bundle,
                (bundle_identity.identity[0], bundle_identity.identity[1]),
            )
        raise


def qualification_document(
    *,
    artifact_id: str,
    inspection: BundleInspection,
    reviewed_by: str,
    source_commit: str,
    workspace_source_manifest_sha256: str,
) -> dict[str, Any]:
    """Return the schema-compatible qualified candidate record.

    Schema v1 reviews the offline Cargo cache as part of the indivisible bundle
    rather than duplicating its tree fingerprint in the JSON record.  Therefore
    ``input_bundle.sha256`` is the cache's review binding.  A future executor can
    also retain the directly recovered ``BundleInspection.cargo_cache`` value in
    run evidence after it authenticates that exact bundle.
    """

    # TODO: Keep this candidate unusable by the PR preflight until a separately
    # reviewed exact-source, read-only formal executor consumes the same bundle.

    return {
        "formal_workspace": copy.deepcopy(formal.PENDING_QUALIFICATION["formal_workspace"]),
        "formal_tools": {
            "payload_tree": {
                "bytes": inspection.payload_tree.bytes,
                "files": inspection.payload_tree.files,
                "sha256": inspection.payload_tree.sha256,
            },
            "requirements": copy.deepcopy(TOOL_PINS),
        },
        "input_bundle": {
            "artifact_id": int(artifact_id),
            "bytes": inspection.bundle.size,
            "sha256": inspection.bundle.sha256,
        },
        "qualification": "qualified",
        "reason": None,
        "required_source_commit": source_commit,
        "reviewed_by": reviewed_by,
        "schema_version": formal.SCHEMA_VERSION,
        "workspace_source_manifest_sha256": workspace_source_manifest_sha256,
    }


def _validate_candidate(document: dict[str, Any], inspection: BundleInspection) -> None:
    expected_keys = set(formal.PENDING_QUALIFICATION)
    if not isinstance(document, dict) or set(document) != expected_keys:
        raise ValueError("generated formal qualification has an ambiguous schema")
    if (
        document["qualification"] != "qualified"
        or document["reason"] is not None
        or type(document["schema_version"]) is not int
        or document["schema_version"] != formal.SCHEMA_VERSION
    ):
        raise ValueError("generated formal qualification status is invalid")
    if document["formal_workspace"] != formal.PENDING_QUALIFICATION["formal_workspace"]:
        raise ValueError("generated formal qualification changed the workspace contract")
    source_commit = document["required_source_commit"]
    source_manifest = document["workspace_source_manifest_sha256"]
    reviewer = document["reviewed_by"]
    if (
        not isinstance(source_commit, str)
        or source_identity.COMMIT.fullmatch(source_commit) is None
        or not isinstance(source_manifest, str)
        or SHA256.fullmatch(source_manifest) is None
        or not isinstance(reviewer, str)
        or REVIEW_VALUE.fullmatch(reviewer) is None
    ):
        raise ValueError("generated formal qualification source review is invalid")
    tools = document["formal_tools"]
    if not isinstance(tools, dict) or set(tools) != {
        "payload_tree",
        "requirements",
    }:
        raise ValueError("generated formal qualification tool schema is ambiguous")
    if tools["requirements"] != TOOL_PINS:
        raise ValueError("generated formal qualification changed the tool pins")
    bundle = document["input_bundle"]
    if not isinstance(bundle, dict) or set(bundle) != {
        "artifact_id",
        "bytes",
        "sha256",
    }:
        raise ValueError("generated formal qualification bundle schema is ambiguous")
    if (
        type(bundle["artifact_id"]) is not int
        or not 0 < bundle["artifact_id"] <= MAX_ARTIFACT_ID
        or type(bundle["bytes"]) is not int
        or bundle["bytes"] != inspection.bundle.size
        or not isinstance(bundle["sha256"], str)
        or bundle["sha256"] != inspection.bundle.sha256
        or SHA256.fullmatch(bundle["sha256"]) is None
    ):
        raise ValueError("generated formal qualification does not bind the bundle")
    payload = tools["payload_tree"]
    if not isinstance(payload, dict) or set(payload) != {
        "bytes",
        "files",
        "sha256",
    }:
        raise ValueError("generated formal qualification payload schema is ambiguous")
    if payload != {
        "bytes": inspection.payload_tree.bytes,
        "files": inspection.payload_tree.files,
        "sha256": inspection.payload_tree.sha256,
    }:
        raise ValueError("generated formal qualification does not bind the payload tree")


def _write_json_exclusive(
    path: Path, document: dict[str, Any]
) -> cargo_qualifier.BundleFile:
    payload = (json.dumps(document, indent=2, sort_keys=True, allow_nan=False) + "\n").encode(
        "utf-8"
    )
    if not payload or len(payload) > formal.MAX_QUALIFICATION_BYTES:
        raise ValueError("formal qualification candidate exceeds its byte limit")
    descriptor = os.open(
        path,
        os.O_WRONLY | os.O_CREAT | os.O_EXCL | getattr(os, "O_CLOEXEC", 0),
        0o600,
    )
    created_inode = (os.fstat(descriptor).st_dev, os.fstat(descriptor).st_ino)
    try:
        try:
            view = memoryview(payload)
            while view:
                written = os.write(descriptor, view)
                if written <= 0:
                    raise OSError("qualification write made no progress")
                view = view[written:]
            os.fsync(descriptor)
            metadata = os.fstat(descriptor)
            identity = tuple(
                int(getattr(metadata, field))
                for field in corridor.STABLE_STAT_FIELDS
            )
            if (
                not stat.S_ISREG(metadata.st_mode)
                or metadata.st_nlink != 1
                or metadata.st_size != len(payload)
                or _path_identity(path) != identity
            ):
                raise ValueError(
                    "formal qualification candidate changed while written"
                )
        finally:
            os.close(descriptor)
        if _path_identity(path) != identity:
            raise ValueError("formal qualification candidate changed after write")
        return cargo_qualifier.BundleFile(
            path,
            len(payload),
            hashlib.sha256(payload).hexdigest(),
            identity,
        )
    except BaseException:
        _unlink_owned_inode(path, created_inode)
        raise


def _temporary(parent: Path, stem: str) -> Path:
    return parent / f".{stem}.qualify-{secrets.token_hex(16)}"


def _named_inode_matches(
    path: Path,
    expected: cargo_qualifier.BundleFile,
    *,
    links: int,
) -> bool:
    try:
        metadata = path.lstat()
    except FileNotFoundError:
        return False
    identity = expected.identity
    return (
        not path.is_symlink()
        and not _is_reparse(metadata)
        and stat.S_ISREG(metadata.st_mode)
        and (metadata.st_dev, metadata.st_ino) == (identity[0], identity[1])
        and metadata.st_mode == identity[2]
        and metadata.st_nlink == links
        and metadata.st_size == expected.size == identity[4]
        and metadata.st_mtime_ns == identity[5]
    )


def _unlink_owned_inode(path: Path, identity: tuple[int, int]) -> bool:
    """Unlink a name only while it still denotes the exact owned inode."""

    try:
        metadata = path.lstat()
    except FileNotFoundError:
        return False
    if (metadata.st_dev, metadata.st_ino) != identity:
        return False
    os.unlink(path)
    return True


def _validate_linked_payload(
    path: Path, expected: cargo_qualifier.BundleFile, *, links: int
) -> None:
    if not _named_inode_matches(path, expected, links=links):
        raise ValueError("published file identity changed across the hard-link boundary")
    flags = os.O_RDONLY | getattr(os, "O_BINARY", 0)
    flags |= getattr(os, "O_CLOEXEC", 0) | getattr(os, "O_NOFOLLOW", 0)
    descriptor = os.open(path, flags)
    digest = hashlib.sha256()
    observed = 0
    try:
        before = os.fstat(descriptor)
        while True:
            chunk = os.read(
                descriptor, min(READ_CHUNK_BYTES, expected.size + 1 - observed)
            )
            if not chunk:
                break
            observed += len(chunk)
            if observed > expected.size:
                raise ValueError("published file exceeded its validated byte length")
            digest.update(chunk)
        after = os.fstat(descriptor)
    finally:
        os.close(descriptor)
    fields = corridor.STABLE_STAT_FIELDS
    if (
        tuple(int(getattr(before, field)) for field in fields)
        != tuple(int(getattr(after, field)) for field in fields)
        or (after.st_dev, after.st_ino)
        != (expected.identity[0], expected.identity[1])
        or after.st_nlink != links
        or observed != expected.size
        or digest.hexdigest() != expected.sha256
        or not _named_inode_matches(path, expected, links=links)
    ):
        raise ValueError("published file bytes changed across the hard-link boundary")


def _fsync_directory(path: Path) -> None:
    descriptor = os.open(path, os.O_RDONLY | getattr(os, "O_DIRECTORY", 0))
    try:
        os.fsync(descriptor)
    finally:
        os.close(descriptor)


def _publish_one(
    temporary: Path,
    output: Path,
    expected: cargo_qualifier.BundleFile,
) -> None:
    """Durably publish exact validated bytes or roll back the exact linked inode."""

    expected_inode = (expected.identity[0], expected.identity[1])
    observed = _inspect_regular_identity(
        temporary,
        max(expected.size, 1),
        label="validated publication temporary",
    )
    if observed != expected:
        raise ValueError("publication temporary changed after validation")
    held_descriptor = _open_regular(temporary, expected.identity)
    published = False
    published_inode: tuple[int, int] | None = None
    try:
        os.link(temporary, output, follow_symlinks=False)
        published = True
        # Cleanup authority is limited to the validated inode.  Never adopt a
        # raced output replacement as something this operation may unlink.
        published_inode = expected_inode
        linked = output.lstat()
        held = os.fstat(held_descriptor)
        if (linked.st_dev, linked.st_ino) != expected_inode:
            raise ValueError("publication hard link did not bind the validated inode")
        if (
            (held.st_dev, held.st_ino) != expected_inode
            or held.st_mode != expected.identity[2]
            or held.st_nlink != 2
            or held.st_size != expected.size
            or held.st_mtime_ns != expected.identity[5]
            or not _named_inode_matches(temporary, expected, links=2)
        ):
            raise ValueError("publication temporary changed while linked")
        _validate_linked_payload(output, expected, links=2)
        _fsync_directory(output.parent)
        if not _unlink_owned_inode(temporary, expected_inode):
            raise ValueError("publication temporary changed before cleanup")
        if not _named_inode_matches(output, expected, links=1):
            raise ValueError("published file changed after temporary cleanup")
        _fsync_directory(output.parent)
    except BaseException:
        if published and published_inode is not None:
            _unlink_owned_inode(output, published_inode)
        _unlink_owned_inode(temporary, expected_inode)
        try:
            _fsync_directory(output.parent)
        except OSError:
            pass
        raise
    finally:
        os.close(held_descriptor)


def _bundle_operation(args: argparse.Namespace) -> int:
    output = _canonical_output(args.out, label="--out", required_name=BUNDLE_NAME)
    cargo_home = _canonical_input_root(args.cargo_home, label="--cargo-home")
    formal_tools = _canonical_input_root(args.formal_tools, label="--formal-tools")
    rustup_home = _canonical_input_root(args.rustup_home, label="--rustup-home")
    roots = (cargo_home, formal_tools, rustup_home)
    if len(set(roots)) != len(roots):
        raise ValueError("bundle input roots must be distinct")
    for root in roots:
        if output.is_relative_to(root):
            raise ValueError("--out must not be inside a bundled input tree")
    _validate_cache(cargo_home)
    _validate_formal_tools(formal_tools)
    _validate_rustup(rustup_home)
    lock = _validate_lock(args.harness_lock)
    first = _inventories(cargo_home, formal_tools, rustup_home)
    cache_entries, payload_entries, expected_cache, expected_payload = first
    items = _archive_items(lock, cache_entries, payload_entries)
    temporary = _temporary(output.parent, output.name)
    built: cargo_qualifier.BundleFile | None = None
    try:
        built = build_bundle(temporary, items)
        second = _inventories(cargo_home, formal_tools, rustup_home)
        if second != first:
            raise ValueError("formal bundle inputs changed while packaged")
        inspection = inspect_bundle(temporary, working_directory=output.parent)
        if (
            inspection.cargo_cache != expected_cache
            or inspection.payload_tree != expected_payload
        ):
            raise ValueError("generated formal input bundle failed self-verification")
        _publish_one(temporary, output, inspection.bundle)
    finally:
        if built is not None:
            _unlink_owned_inode(
                temporary, (built.identity[0], built.identity[1])
            )
    return 0


def _qualify_operation(args: argparse.Namespace) -> int:
    output = _canonical_output(args.out, label="--out")
    token = os.environ.get("IROHA_CI_ARTIFACT_TOKEN")
    if not token or "\r" in token or "\n" in token:
        raise ValueError(
            "IROHA_CI_ARTIFACT_TOKEN is required only while authenticating the upload"
        )
    try:
        outer, outer_inode, downloaded, downloaded_identity = (
            _download_actions_bundle(
                args.repository,
                args.artifact_id,
                token,
                working_directory=output.parent,
            )
        )
    finally:
        if os.environ.get("IROHA_CI_ARTIFACT_TOKEN") == token:
            os.environ.pop("IROHA_CI_ARTIFACT_TOKEN", None)
        token = ""
    temporary = _temporary(output.parent, output.name)
    candidate: cargo_qualifier.BundleFile | None = None
    try:
        inspection = inspect_bundle(downloaded, working_directory=output.parent)
        if inspection.bundle != downloaded_identity:
            raise ValueError("downloaded formal input bundle identity changed")
        document = qualification_document(
            artifact_id=args.artifact_id,
            inspection=inspection,
            reviewed_by=args.reviewed_by,
            source_commit=args.source_commit,
            workspace_source_manifest_sha256=args.workspace_source_manifest_sha256,
        )
        _validate_candidate(document, inspection)
        candidate = _write_json_exclusive(temporary, document)
        reread = formal._strict_json(
            formal._read_regular(temporary, formal.MAX_QUALIFICATION_BYTES), temporary
        )
        if reread != document:
            raise ValueError("generated formal qualification changed while reread")
        if _inspect_regular_identity(
            temporary,
            formal.MAX_QUALIFICATION_BYTES,
            label="formal qualification candidate",
        ) != candidate:
            raise ValueError("formal qualification candidate changed after validation")
        if inspect_bundle_identity(downloaded) != inspection.bundle:
            raise ValueError("formal input bundle changed during qualification")
        _publish_one(temporary, output, candidate)
    finally:
        if candidate is not None:
            _unlink_owned_inode(
                temporary, (candidate.identity[0], candidate.identity[1])
            )
        _unlink_owned_inode(outer, outer_inode)
        _unlink_owned_inode(
            downloaded,
            (downloaded_identity.identity[0], downloaded_identity.identity[1]),
        )
    return 0


def run(argv: Sequence[str] | None = None) -> int:
    """Execute one source, bundle, or immutable-artifact qualification operation."""

    args = parse_args(argv)
    if args.operation == "manifest":
        document = source_identity.source_identity_document(args.root, args.source_commit)
        print(json.dumps(document, sort_keys=True, separators=(",", ":"), allow_nan=False))
        return 0
    if args.operation == "bundle":
        return _bundle_operation(args)
    assert args.operation == "qualify"
    return _qualify_operation(args)


def main(argv: Sequence[str] | None = None) -> int:
    try:
        return run(argv)
    except (
        OSError,
        RuntimeError,
        NotImplementedError,
        ValueError,
        zipfile.BadZipFile,
        zipfile.LargeZipFile,
    ) as error:
        print(f"qualify_authenticated_sumeragi_formal_inputs: {error}", file=sys.stderr)
        return 2


if __name__ == "__main__":
    raise SystemExit(main())
