#!/usr/bin/env python3
"""Build and qualify immutable offline inputs for both Nexus PR suites.

``manifest`` derives the complete source identity of one clean exact commit.
``bundle`` creates one suite-specific deterministic upload member containing a
Cargo v4 lock, normalized offline Cargo cache, and a complete pinned Rust
toolchain.  After each bundle is uploaded as the sole member of a distinct
Actions artifact, ``qualify`` downloads both exact numeric artifact coordinates
and exclusively writes one reviewed candidate qualification.  This tool never
executes Cargo, rustc, a test, or a Nexus network workload.
"""

from __future__ import annotations

import argparse
from contextlib import contextmanager
from dataclasses import dataclass
import hashlib
import json
import os
from pathlib import Path, PurePosixPath
import re
import secrets
import stat
import struct
import sys
import tempfile
from typing import Any, BinaryIO, Iterator, Sequence
import zipfile

import authenticated_source_identity
import prepare_authenticated_cargo_inputs as artifact_transport
import qualify_authenticated_cargo_inputs as cargo_qualifier
import run_authenticated_cargo_windows as corridor
import run_authenticated_nexus_pr as nexus


BUNDLE_SCHEMA_VERSION = 1
QUALIFICATION_SCHEMA_VERSION = 2
ARTIFACT_IDENTITY = "iroha-nexus-pr-offline-inputs-v1"
QUALIFIED_REASON = (
    "Immutable offline inputs are independently qualified; execution remains "
    "unsupported until the disposable exact-source executor is reviewed."
)
MANIFEST_NAME = "nexus_input_bundle_manifest.v1.json"
FIXED_ZIP_TIME = (1980, 1, 1, 0, 0, 0)
READ_CHUNK_BYTES = 1024 * 1024
MAX_MANIFEST_BYTES = 1024 * 1024
MAX_MEMBER_BYTES = corridor.MAX_SOURCE_FILE_BYTES
MAX_TREE_BYTES = corridor.MAX_SOURCE_BYTES
MAX_TREE_RECORDS = corridor.MAX_CACHE_RECORDS
MAX_BUNDLE_BYTES = 16 * 1024 * 1024 * 1024
MAX_OUTER_OVERHEAD = artifact_transport.MAX_OUTER_OVERHEAD
MAX_CENTRAL_DIRECTORY_BYTES = 128 * 1024 * 1024
MAX_ARTIFACT_ID = (1 << 63) - 1
REQUIRED_REPOSITORY = "hyperledger/iroha"
TOOLCHAIN_DIRECTORY = (
    f"{nexus.REQUIRED_RUST_RELEASE}-{nexus.REQUIRED_HOST}"
)
REVIEW_VALUE = re.compile(r"[!-~]{1,256}\Z")
SHA256 = re.compile(r"[0-9a-f]{64}\Z")
COMMIT = re.compile(r"[0-9a-f]{40}\Z")
ARTIFACT_ID = re.compile(r"[1-9][0-9]{0,18}\Z")
SCRIPT_ROOT = Path(__file__).resolve().parents[1]
PENDING_RECORD = SCRIPT_ROOT / nexus.QUALIFICATION_PATH


@dataclass(frozen=True)
class TreeEntry:
    """One stable directory or regular file selected for an input tree."""

    path: Path
    relative: str
    is_directory: bool
    executable: bool
    identity: tuple[int, ...]


@dataclass(frozen=True)
class BundleIdentity:
    """Stable byte identity of one suite-specific inner upload member."""

    path: Path
    bytes: int
    sha256: str
    identity: tuple[int, ...]


@dataclass(frozen=True)
class BundleInspection:
    """Authenticated contents recovered from one canonical inner bundle."""

    identity: BundleIdentity
    manifest: dict[str, Any]


def _parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(description=__doc__)
    operations = parser.add_subparsers(dest="operation", required=True)

    manifest = operations.add_parser(
        "manifest", help="derive the full source identity of a clean exact commit"
    )
    manifest.add_argument("--root", type=Path, required=True)
    manifest.add_argument("--source-commit", required=True)

    bundle = operations.add_parser(
        "bundle", help="build one deterministic suite-specific upload member"
    )
    bundle.add_argument("--suite", choices=nexus.SUITES, required=True)
    bundle.add_argument("--source-commit", required=True)
    bundle.add_argument("--workspace-source-manifest-sha256", required=True)
    bundle.add_argument("--cargo-lock", type=Path, required=True)
    bundle.add_argument("--cargo-home", type=Path, required=True)
    bundle.add_argument("--toolchain-root", type=Path, required=True)
    bundle.add_argument("--out", type=Path, required=True)

    qualify = operations.add_parser(
        "qualify", help="authenticate both uploaded suite artifacts"
    )
    qualify.add_argument(
        "--repository",
        default=REQUIRED_REPOSITORY,
        help=(
            "Pinned GitHub repository containing both immutable artifacts "
            f"(must be {REQUIRED_REPOSITORY})."
        ),
    )
    qualify.add_argument("--cross-dataspace-artifact-id", required=True)
    qualify.add_argument("--cross-lane-artifact-id", required=True)
    qualify.add_argument("--source-commit", required=True)
    qualify.add_argument("--workspace-source-manifest-sha256", required=True)
    qualify.add_argument("--reviewed-by", required=True)
    qualify.add_argument("--out", type=Path, required=True)
    return parser


def parse_args(argv: Sequence[str] | None = None) -> argparse.Namespace:
    """Parse and validate non-filesystem CLI claims."""

    parser = _parser()
    args = parser.parse_args(argv)
    if args.operation in {"manifest", "bundle", "qualify"}:
        if COMMIT.fullmatch(args.source_commit) is None:
            parser.error("--source-commit must be a lowercase 40-character commit")
    if args.operation in {"bundle", "qualify"} and SHA256.fullmatch(
        args.workspace_source_manifest_sha256
    ) is None:
        parser.error(
            "--workspace-source-manifest-sha256 must be a lowercase SHA-256"
        )
    if args.operation == "qualify":
        if args.repository != REQUIRED_REPOSITORY:
            parser.error(f"--repository must be exactly {REQUIRED_REPOSITORY}")
        artifact_ids = (
            args.cross_dataspace_artifact_id,
            args.cross_lane_artifact_id,
        )
        if any(
            ARTIFACT_ID.fullmatch(value) is None
            or int(value) > MAX_ARTIFACT_ID
            for value in artifact_ids
        ):
            parser.error(
                "artifact IDs must be positive canonical signed-64-bit decimals"
            )
        if artifact_ids[0] == artifact_ids[1]:
            parser.error("each Nexus suite must use a distinct Actions artifact")
        if REVIEW_VALUE.fullmatch(args.reviewed_by) is None:
            parser.error(
                "--reviewed-by must be 1..256 printable non-space ASCII bytes"
            )
    return args


def _canonical_output(
    path: Path, *, required_name: str | None = None
) -> Path:
    absolute = path.absolute()
    parent = absolute.parent.resolve(strict=True)
    if absolute != parent / absolute.name or absolute.name in {"", ".", ".."}:
        raise ValueError("--out must be normalized in an existing directory")
    if required_name is not None and absolute.name != required_name:
        raise ValueError(f"--out must end in {required_name}")
    if os.path.lexists(absolute):
        raise FileExistsError(f"refusing to replace existing output: {absolute}")
    return absolute


def _stable_fields(metadata: os.stat_result) -> tuple[int, ...]:
    return tuple(
        int(getattr(metadata, field)) for field in corridor.STABLE_STAT_FIELDS
    )


def _path_identity(path: Path) -> tuple[int, ...]:
    return _stable_fields(path.lstat())


@contextmanager
def _held_regular_stream(
    path: Path,
    *,
    label: str,
    maximum: int,
    expected_identity: tuple[int, ...] | None = None,
    allow_empty: bool = True,
    require_single_link: bool = True,
) -> Iterator[tuple[BinaryIO, os.stat_result, tuple[int, ...]]]:
    """Hold one path's exact regular-file inode through a bounded operation."""

    flags = os.O_RDONLY | getattr(os, "O_BINARY", 0)
    flags |= getattr(os, "O_CLOEXEC", 0) | getattr(os, "O_NOFOLLOW", 0)
    descriptor = os.open(path, flags)
    stream: BinaryIO | None = None
    try:
        before = os.fstat(descriptor)
        identity = _stable_fields(before)
        if (
            not stat.S_ISREG(before.st_mode)
            or (require_single_link and before.st_nlink != 1)
            or before.st_size < 0
            or (not allow_empty and before.st_size == 0)
            or before.st_size > maximum
            or (expected_identity is not None and identity != expected_identity)
            or _path_identity(path) != identity
        ):
            raise ValueError(f"{label} must be a stable bounded regular file")
        stream = os.fdopen(descriptor, "rb", closefd=True)
        descriptor = -1
        yield stream, before, identity
        after = os.fstat(stream.fileno())
        if _stable_fields(after) != identity or _path_identity(path) != identity:
            raise ValueError(f"{label} changed during use")
    finally:
        if stream is not None:
            stream.close()
        elif descriptor >= 0:
            os.close(descriptor)


def _hash_seekable_stream(
    source: BinaryIO, *, maximum: int, expected_size: int, label: str
) -> tuple[int, str]:
    source.seek(0)
    digest = hashlib.sha256()
    observed = 0
    while True:
        chunk = source.read(min(READ_CHUNK_BYTES, maximum + 1 - observed))
        if not chunk:
            break
        observed += len(chunk)
        if observed > maximum:
            raise ValueError(f"{label} exceeds its byte limit")
        digest.update(chunk)
    if observed != expected_size:
        raise ValueError(f"{label} length differs from its held inode")
    source.seek(0)
    return observed, digest.hexdigest()


@contextmanager
def _held_bundle_stream(
    path: Path, *, expected: BundleIdentity | None = None
) -> Iterator[tuple[BinaryIO, BundleIdentity]]:
    """Hold and double-hash one exact bundle while callers inspect it."""

    expected_identity = expected.identity if expected is not None else None
    with _held_regular_stream(
        path,
        label="Nexus input bundle",
        maximum=MAX_BUNDLE_BYTES,
        expected_identity=expected_identity,
        allow_empty=False,
    ) as (source, metadata, identity):
        size, sha256 = _hash_seekable_stream(
            source,
            maximum=MAX_BUNDLE_BYTES,
            expected_size=metadata.st_size,
            label="Nexus input bundle",
        )
        observed = BundleIdentity(path, size, sha256, identity)
        if expected is not None and observed != expected:
            raise ValueError("Nexus input bundle identity differs")
        yield source, observed
        closing = _hash_seekable_stream(
            source,
            maximum=MAX_BUNDLE_BYTES,
            expected_size=metadata.st_size,
            label="Nexus input bundle",
        )
        if closing != (size, sha256):
            raise ValueError("Nexus input bundle changed during use")


def _read_bounded_payload(
    path: Path,
    *,
    label: str,
    maximum: int,
    expected_identity: tuple[int, ...] | None = None,
) -> tuple[bytes, str, tuple[int, ...]]:
    """Read a small file through one held descriptor with complete rechecks."""

    with _held_regular_stream(
        path,
        label=label,
        maximum=maximum,
        expected_identity=expected_identity,
        allow_empty=False,
    ) as (source, metadata, identity):
        payload = bytearray()
        digest = hashlib.sha256()
        while True:
            chunk = source.read(
                min(READ_CHUNK_BYTES, maximum + 1 - len(payload))
            )
            if not chunk:
                break
            payload.extend(chunk)
            if len(payload) > maximum:
                raise ValueError(f"{label} exceeds its byte limit")
            digest.update(chunk)
        if len(payload) != metadata.st_size:
            raise ValueError(f"{label} length differs from its held inode")
        return bytes(payload), digest.hexdigest(), identity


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
        (
            locator_signature,
            locator_disk,
            zip64_offset,
            locator_disks,
        ) = struct.unpack("<4sLQL", locator)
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


def _canonical_directory(path: Path, *, label: str) -> Path:
    absolute = path.absolute()
    resolved = absolute.resolve(strict=True)
    if absolute != resolved or absolute.is_symlink() or not absolute.is_dir():
        raise ValueError(f"{label} must be a canonical non-symlink directory")
    if resolved == Path(resolved.anchor):
        raise ValueError(f"{label} must not be a filesystem root")
    return resolved


def _cargo_root(path: Path) -> Path:
    root = _canonical_directory(path, label="--cargo-home")
    names = sorted(entry.name for entry in os.scandir(root))
    if names != ["git", "registry"]:
        raise ValueError("--cargo-home must contain exactly git/ and registry/")
    for name in names:
        child = root / name
        metadata = child.lstat()
        if child.is_symlink() or not stat.S_ISDIR(metadata.st_mode):
            raise ValueError("--cargo-home roots must be ordinary directories")
    return root


def _toolchain_root(path: Path) -> Path:
    root = _canonical_directory(path, label="--toolchain-root")
    if root.name != TOOLCHAIN_DIRECTORY:
        raise ValueError(
            f"--toolchain-root must end in {TOOLCHAIN_DIRECTORY}"
        )
    return root


def _read_and_hash_file(
    path: Path,
    *,
    label: str,
    expected_identity: tuple[int, ...] | None = None,
    maximum: int = MAX_MEMBER_BYTES,
    require_single_link: bool = True,
) -> tuple[int, str, tuple[int, ...]]:
    """Hash one regular file with a held descriptor and complete race checks."""

    flags = os.O_RDONLY | getattr(os, "O_BINARY", 0)
    flags |= getattr(os, "O_CLOEXEC", 0) | getattr(os, "O_NOFOLLOW", 0)
    descriptor = os.open(path, flags)
    try:
        before = os.fstat(descriptor)
        identity = _stable_fields(before)
        if (
            not stat.S_ISREG(before.st_mode)
            or (require_single_link and before.st_nlink != 1)
            or before.st_size < 0
            or before.st_size > maximum
            or (expected_identity is not None and identity != expected_identity)
        ):
            raise ValueError(f"{label} must be a bounded regular file")
        digest = hashlib.sha256()
        observed = 0
        while True:
            chunk = os.read(
                descriptor, min(READ_CHUNK_BYTES, maximum + 1 - observed)
            )
            if not chunk:
                break
            observed += len(chunk)
            if observed > maximum:
                raise ValueError(f"{label} exceeds its byte limit")
            digest.update(chunk)
        after = os.fstat(descriptor)
    finally:
        os.close(descriptor)
    if (
        _stable_fields(after) != identity
        or _path_identity(path) != identity
        or observed != before.st_size
    ):
        raise ValueError(f"{label} changed while read")
    return observed, digest.hexdigest(), identity


def _stream_file(
    entry: TreeEntry, destination: BinaryIO, *, maximum: int = MAX_MEMBER_BYTES
) -> tuple[int, str]:
    """Stream one stable regular input to an archive member while hashing."""

    flags = os.O_RDONLY | getattr(os, "O_BINARY", 0)
    flags |= getattr(os, "O_CLOEXEC", 0) | getattr(os, "O_NOFOLLOW", 0)
    descriptor = os.open(entry.path, flags)
    try:
        before = os.fstat(descriptor)
        if (
            not stat.S_ISREG(before.st_mode)
            or _stable_fields(before) != entry.identity
        ):
            raise ValueError(f"bundle input changed before streaming: {entry.relative}")
        digest = hashlib.sha256()
        observed = 0
        while True:
            chunk = os.read(
                descriptor, min(READ_CHUNK_BYTES, maximum + 1 - observed)
            )
            if not chunk:
                break
            observed += len(chunk)
            if observed > maximum:
                raise ValueError(f"bundle member exceeds limit: {entry.relative}")
            digest.update(chunk)
            destination.write(chunk)
        after = os.fstat(descriptor)
    finally:
        os.close(descriptor)
    if (
        _stable_fields(after) != entry.identity
        or _path_identity(entry.path) != entry.identity
    ):
        raise ValueError(f"bundle input changed while streamed: {entry.relative}")
    return observed, digest.hexdigest()


def _inventory_tree(root: Path, *, label: str) -> list[TreeEntry]:
    """Inventory one portable no-link directory tree in lexical pre-order."""

    entries: list[TreeEntry] = []
    path_keys: set[str] = set()

    def visit(directory: Path, prefix: str) -> None:
        for path in sorted(directory.iterdir(), key=lambda item: item.name):
            relative = f"{prefix}/{path.name}" if prefix else path.name
            corridor.validate_git_path(relative)
            corridor.register_windows_path(relative, path_keys, label=label)
            metadata = path.lstat()
            if path.is_symlink() or corridor._is_reparse_point(metadata):
                raise ValueError(f"{label} contains a link: {relative}")
            identity = _stable_fields(metadata)
            if stat.S_ISDIR(metadata.st_mode):
                entries.append(TreeEntry(path, relative, True, False, identity))
                visit(path, relative)
                if _path_identity(path) != identity:
                    raise ValueError(f"{label} directory changed: {relative}")
            elif stat.S_ISREG(metadata.st_mode):
                if metadata.st_nlink != 1:
                    raise ValueError(f"{label} contains a hard-linked file: {relative}")
                entries.append(
                    TreeEntry(
                        path,
                        relative,
                        False,
                        bool(metadata.st_mode & 0o111),
                        identity,
                    )
                )
            else:
                raise ValueError(f"{label} contains a special entry: {relative}")
            if len(entries) > MAX_TREE_RECORDS:
                raise ValueError(f"{label} contains too many entries")

    visit(root, "")
    return entries


def _fingerprint_entries(
    entries: Sequence[TreeEntry], *, label: str, require_files: bool = True
) -> tuple[corridor.TreeFingerprint, dict[str, dict[str, Any]]]:
    digest = hashlib.sha256()
    records: dict[str, dict[str, Any]] = {}
    files = 0
    byte_count = 0
    for entry in entries:
        if entry.is_directory:
            record: dict[str, Any] = {
                "kind": "directory",
                "path": entry.relative,
            }
        else:
            size, sha256, _identity = _read_and_hash_file(
                entry.path,
                label=f"{label} file {entry.relative}",
                expected_identity=entry.identity,
                require_single_link=label != "Cargo cache",
            )
            record = {
                "bytes": size,
                "executable": entry.executable,
                "kind": "file",
                "path": entry.relative,
                "sha256": sha256,
            }
            files += 1
            byte_count += size
            if byte_count > MAX_TREE_BYTES:
                raise ValueError(f"{label} exceeds its total byte limit")
        records[entry.relative] = record
        digest.update(corridor.canonical_json_bytes(record))
        digest.update(b"\n")
    if require_files and (files == 0 or byte_count == 0):
        raise ValueError(f"{label} must contain non-empty files")
    return (
        corridor.TreeFingerprint(digest.hexdigest(), len(entries), files, byte_count),
        records,
    )


def _cargo_inventory(
    root: Path,
) -> tuple[list[TreeEntry], corridor.TreeFingerprint, dict[str, dict[str, Any]]]:
    raw_entries, identities = cargo_qualifier.cache_inventory(root)
    entries = [
        TreeEntry(
            entry.path,
            entry.relative,
            entry.is_directory,
            False,
            identities[entry.relative],
        )
        for entry in raw_entries
    ]
    fingerprint, records = _fingerprint_entries(entries, label="Cargo cache")
    observed = corridor.cargo_cache_tree_fingerprint(root)
    if observed != fingerprint:
        raise ValueError("Cargo cache fingerprint differs from the runtime contract")
    return entries, fingerprint, records


def _toolchain_inventory(
    root: Path,
) -> tuple[
    list[TreeEntry],
    corridor.TreeFingerprint,
    dict[str, dict[str, Any]],
    dict[str, dict[str, Any]],
]:
    entries = _inventory_tree(root, label="Rust toolchain")
    fingerprint, records = _fingerprint_entries(entries, label="Rust toolchain")
    tools: dict[str, dict[str, Any]] = {}
    for name, archive_path in nexus.TOOL_PATHS.items():
        relative = archive_path.removeprefix("toolchain/")
        record = records.get(relative)
        if (
            record is None
            or record.get("kind") != "file"
            or not record.get("executable")
            or record.get("bytes", 0) <= 0
        ):
            raise ValueError(
                f"--toolchain-root must contain executable {relative}"
            )
        tools[name] = {
            "bytes": record["bytes"],
            "relative_path": archive_path,
            "sha256": record["sha256"],
        }
    return entries, fingerprint, records, tools


def _lock_input(path: Path) -> corridor.StableFile:
    return cargo_qualifier._lock_input(path)


def _source_contract(suite: str) -> tuple[dict[str, Any], str]:
    pending = nexus.load_pending(PENDING_RECORD)
    item = pending["suites"][suite]
    contract = {
        "contract": item["contract"],
        "source_files": item["source_files"],
    }
    return contract, hashlib.sha256(corridor.canonical_json_bytes(contract)).hexdigest()


def _tree_json(value: corridor.TreeFingerprint) -> dict[str, Any]:
    return {
        "bytes": value.bytes,
        "files": value.files,
        "records": value.records,
        "sha256": value.sha256,
    }


def _bundle_manifest(
    *,
    suite: str,
    source_commit: str,
    workspace_source_manifest_sha256: str,
    lock: corridor.StableFile,
    cache: corridor.TreeFingerprint,
    toolchain: corridor.TreeFingerprint,
    tools: dict[str, dict[str, Any]],
) -> dict[str, Any]:
    source_contract, source_contract_sha256 = _source_contract(suite)
    return {
        "artifact_identity": ARTIFACT_IDENTITY,
        "cargo_cache": {"tree": _tree_json(cache)},
        "cargo_lock": {"bytes": len(lock.payload), "sha256": lock.sha256},
        "required_source_commit": source_commit,
        "schema_version": BUNDLE_SCHEMA_VERSION,
        "source_contract_sha256": source_contract_sha256,
        "suite": suite,
        "suite_contract": source_contract,
        "toolchain": {
            "host": nexus.REQUIRED_HOST,
            "release": nexus.REQUIRED_RUST_RELEASE,
            "root": "toolchain",
            "tools": tools,
            "tree": _tree_json(toolchain),
        },
        "workspace_source_manifest_sha256": workspace_source_manifest_sha256,
    }


def _zip_info(
    name: str, *, directory: bool, executable: bool = False, size: int = 0
) -> zipfile.ZipInfo:
    info = zipfile.ZipInfo(name + ("/" if directory else ""), FIXED_ZIP_TIME)
    info.compress_type = zipfile.ZIP_STORED
    info.create_system = 3
    info.external_attr = (
        (stat.S_IFDIR | 0o700) << 16 | 0x10
        if directory
        else (stat.S_IFREG | (0o700 if executable else 0o600)) << 16
    )
    info.file_size = size
    return info


def _record_from_stream(
    entry: TreeEntry, archive: zipfile.ZipFile, archive_name: str
) -> dict[str, Any]:
    if entry.is_directory:
        archive.writestr(_zip_info(archive_name, directory=True), b"")
        return {"kind": "directory", "path": entry.relative}
    size = entry.identity[corridor.STABLE_STAT_FIELDS.index("st_size")]
    info = _zip_info(
        archive_name,
        directory=False,
        executable=entry.executable,
        size=size,
    )
    info.create_version = 45
    info.extract_version = 45
    with archive.open(info, "w", force_zip64=True) as member:
        observed, sha256 = _stream_file(entry, member)
    return {
        "bytes": observed,
        "executable": entry.executable,
        "kind": "file",
        "path": entry.relative,
        "sha256": sha256,
    }


def _fingerprint_streamed(records: Sequence[dict[str, Any]]) -> corridor.TreeFingerprint:
    digest = hashlib.sha256()
    files = 0
    byte_count = 0
    for record in records:
        digest.update(corridor.canonical_json_bytes(record))
        digest.update(b"\n")
        if record["kind"] == "file":
            files += 1
            byte_count += record["bytes"]
    return corridor.TreeFingerprint(digest.hexdigest(), len(records), files, byte_count)


def _stored_zip_upper_bound(payload_bytes: int, member_names: Sequence[str]) -> int:
    """Return a conservative complete stored-ZIP size, including ZIP64 metadata."""

    if payload_bytes < 0 or not member_names:
        raise ValueError("stored ZIP size inputs are invalid")
    # Local header (30), central header (46), a possible local ZIP64 size field
    # (20), a possible central ZIP64 size/offset field (28), and each UTF-8 name
    # in both headers.  Reserve both ZIP64 end records (76) plus EOCD (22).
    return payload_bytes + 98 + sum(
        124 + 2 * len(name.encode("utf-8")) for name in member_names
    )


def _central_directory_upper_bound(member_names: Sequence[str]) -> int:
    return sum(46 + len(name.encode("utf-8")) + 28 for name in member_names)


def _validate_cache_records(records: Sequence[dict[str, Any]]) -> None:
    """Require the extracted Cargo tree to remain a normalized offline cache."""

    if not records:
        raise ValueError("Nexus bundle Cargo cache is empty")
    by_path = {record["path"]: record for record in records}
    if len(by_path) != len(records):
        raise ValueError("Nexus bundle Cargo cache repeats a path")
    for root in ("git", "registry"):
        if by_path.get(root) != {"kind": "directory", "path": root}:
            raise ValueError(
                "Nexus bundle Cargo cache must contain git/ and registry/ roots"
            )
    if {path.split("/", 1)[0] for path in by_path} != {"git", "registry"}:
        raise ValueError("Nexus bundle Cargo cache has an unexpected root")
    _validate_explicit_tree(records, label="Nexus bundle Cargo cache")
    for path in by_path:
        if path == "git/checkouts" or path.startswith("git/checkouts/"):
            raise ValueError("Nexus bundle Cargo cache contains expanded Git source")
        if path == "registry/src" or path.startswith("registry/src/"):
            raise ValueError(
                "Nexus bundle Cargo cache contains expanded registry source"
            )


def _validate_explicit_tree(
    records: Sequence[dict[str, Any]], *, label: str
) -> None:
    """Require every archived descendant to have an explicit directory parent."""

    by_path = {record["path"]: record for record in records}
    if len(by_path) != len(records):
        raise ValueError(f"{label} repeats a path")
    for path in by_path:
        parts = PurePosixPath(path).parts
        for depth in range(1, len(parts)):
            ancestor = "/".join(parts[:depth])
            if by_path.get(ancestor) != {
                "kind": "directory",
                "path": ancestor,
            }:
                raise ValueError(f"{label} omits directory {ancestor}")


def _bundle_identity(path: Path) -> BundleIdentity:
    size, sha256, identity = _read_and_hash_file(
        path,
        label="Nexus input bundle",
        maximum=MAX_BUNDLE_BYTES,
    )
    if size <= 0:
        raise ValueError("Nexus input bundle must not be empty")
    return BundleIdentity(path, size, sha256, identity)


def build_bundle(
    path: Path,
    *,
    suite: str,
    source_commit: str,
    workspace_source_manifest_sha256: str,
    lock: corridor.StableFile,
    cargo_root: Path,
    toolchain_root: Path,
) -> BundleIdentity:
    """Create one canonical suite-specific bundle and verify all inputs twice."""

    cargo_entries, cache, cargo_records = _cargo_inventory(cargo_root)
    tool_entries, toolchain, tool_records, tools = _toolchain_inventory(
        toolchain_root
    )
    manifest = _bundle_manifest(
        suite=suite,
        source_commit=source_commit,
        workspace_source_manifest_sha256=workspace_source_manifest_sha256,
        lock=lock,
        cache=cache,
        toolchain=toolchain,
        tools=tools,
    )
    manifest_payload = corridor.canonical_json_bytes(manifest) + b"\n"
    if len(manifest_payload) > MAX_MANIFEST_BYTES:
        raise ValueError("Nexus bundle manifest exceeds its byte limit")
    payload_bytes = (
        len(manifest_payload) + len(lock.payload) + cache.bytes + toolchain.bytes
    )
    member_names = [MANIFEST_NAME, "Cargo.lock"]
    member_names.extend(
        f"cargo-home/{entry.relative}" + ("/" if entry.is_directory else "")
        for entry in cargo_entries
    )
    member_names.extend(
        f"toolchain/{entry.relative}" + ("/" if entry.is_directory else "")
        for entry in tool_entries
    )
    if (
        _stored_zip_upper_bound(payload_bytes, member_names) > MAX_BUNDLE_BYTES
        or _central_directory_upper_bound(member_names)
        > MAX_CENTRAL_DIRECTORY_BYTES
    ):
        raise ValueError("Nexus bundle exceeds its complete archive byte limit")

    descriptor = os.open(
        path,
        os.O_RDWR | os.O_CREAT | os.O_EXCL | getattr(os, "O_CLOEXEC", 0),
        0o600,
    )
    try:
        with os.fdopen(descriptor, "w+b", closefd=True) as output:
            descriptor = -1
            with zipfile.ZipFile(
                output,
                "w",
                compression=zipfile.ZIP_STORED,
                allowZip64=True,
            ) as archive:
                archive.writestr(
                    _zip_info(
                        MANIFEST_NAME,
                        directory=False,
                        size=len(manifest_payload),
                    ),
                    manifest_payload,
                )
                archive.writestr(
                    _zip_info(
                        "Cargo.lock",
                        directory=False,
                        size=len(lock.payload),
                    ),
                    lock.payload,
                )
                streamed_cache = [
                    _record_from_stream(entry, archive, f"cargo-home/{entry.relative}")
                    for entry in cargo_entries
                ]
                streamed_toolchain = [
                    _record_from_stream(entry, archive, f"toolchain/{entry.relative}")
                    for entry in tool_entries
                ]
            output.flush()
            os.fsync(output.fileno())
    finally:
        if descriptor >= 0:
            os.close(descriptor)
    if _fingerprint_streamed(streamed_cache) != cache:
        raise ValueError("Cargo cache changed while bundled")
    if _fingerprint_streamed(streamed_toolchain) != toolchain:
        raise ValueError("Rust toolchain changed while bundled")
    if _cargo_inventory(cargo_root)[1:] != (cache, cargo_records):
        raise ValueError("Cargo cache changed while bundle finalized")
    closing_toolchain = _toolchain_inventory(toolchain_root)
    if closing_toolchain[1:] != (toolchain, tool_records, tools):
        raise ValueError("Rust toolchain changed while bundle finalized")
    return _bundle_identity(path)


def _strict_json(payload: bytes, *, label: str) -> dict[str, Any]:
    def pairs(rows: list[tuple[str, Any]]) -> dict[str, Any]:
        value: dict[str, Any] = {}
        for key, item in rows:
            if key in value:
                raise ValueError(f"{label} contains duplicate JSON field {key}")
            value[key] = item
        return value

    def constant(value: str) -> None:
        raise ValueError(f"{label} contains non-finite value {value}")

    try:
        value = json.loads(
            payload.decode("utf-8", errors="strict"),
            object_pairs_hook=pairs,
            parse_constant=constant,
        )
    except (UnicodeDecodeError, json.JSONDecodeError) as error:
        raise ValueError(f"{label} is not strict UTF-8 JSON") from error
    if not isinstance(value, dict):
        raise ValueError(f"{label} must be a JSON object")
    return value


def _safe_member(info: zipfile.ZipInfo) -> PurePosixPath:
    directory_spelling = info.filename.endswith("/")
    raw = info.filename[:-1] if directory_spelling else info.filename
    path = PurePosixPath(raw)
    if (
        not raw
        or info.orig_filename != info.filename
        or info.filename.startswith(("/", "\\"))
        or "\\" in info.filename
        or path.is_absolute()
        or any(part in {"", ".", ".."} for part in path.parts)
        or path.as_posix() != raw
    ):
        raise ValueError(f"Nexus bundle contains unsafe path: {info.filename!r}")
    corridor.validate_git_path(path.as_posix())
    return path


def _expected_zip_extra(info: zipfile.ZipInfo) -> bytes:
    values: list[int] = []
    if (
        info.file_size > zipfile.ZIP64_LIMIT
        or info.compress_size > zipfile.ZIP64_LIMIT
    ):
        values.extend((info.file_size, info.compress_size))
    if info.header_offset > zipfile.ZIP64_LIMIT:
        values.append(info.header_offset)
    if not values:
        return b""
    return struct.pack("<HH" + "Q" * len(values), 1, 8 * len(values), *values)


def _entry_kind(
    info: zipfile.ZipInfo, *, force_zip64: bool = False
) -> tuple[bool, bool]:
    mode = info.external_attr >> 16
    file_type = stat.S_IFMT(mode)
    try:
        info.filename.encode("ascii")
    except UnicodeEncodeError:
        expected_flags = 0x800
    else:
        expected_flags = 0
    expected_extra = _expected_zip_extra(info)
    expected_version = 45 if force_zip64 or expected_extra else 20
    if (
        info.create_system != 3
        or info.compress_type != zipfile.ZIP_STORED
        or info.date_time != FIXED_ZIP_TIME
        or info.flag_bits != expected_flags
        or info.comment
        or info.extra != expected_extra
        or info.compress_size != info.file_size
        or info.create_version != expected_version
        or info.extract_version != expected_version
        or info.volume != 0
        or info.internal_attr != 0
        or info.reserved != 0
    ):
        raise ValueError(f"Nexus bundle member is non-canonical: {info.filename}")
    if info.is_dir():
        expected_attr = (stat.S_IFDIR | 0o700) << 16 | 0x10
        if (
            file_type != stat.S_IFDIR
            or stat.S_IMODE(mode) != 0o700
            or info.external_attr != expected_attr
        ):
            raise ValueError(f"Nexus bundle directory mode differs: {info.filename}")
        return True, False
    permissions = stat.S_IMODE(mode)
    expected_attr = (stat.S_IFREG | permissions) << 16
    if (
        file_type != stat.S_IFREG
        or permissions not in {0o600, 0o700}
        or info.external_attr != expected_attr
    ):
        raise ValueError(f"Nexus bundle member is not a canonical regular file: {info.filename}")
    return False, permissions == 0o700


def _validate_local_header(
    source: BinaryIO, info: zipfile.ZipInfo, *, force_zip64: bool
) -> int:
    """Validate one exact local header and return the following byte offset."""

    source.seek(info.header_offset)
    header_payload = source.read(zipfile.sizeFileHeader)
    if len(header_payload) != zipfile.sizeFileHeader:
        raise zipfile.BadZipFile(
            f"Nexus bundle local header is truncated: {info.filename}"
        )
    header = struct.unpack(zipfile.structFileHeader, header_payload)
    filename_bytes = source.read(header[zipfile._FH_FILENAME_LENGTH])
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
        struct.pack(
            "<HHQQ", 1, 16, info.file_size, info.compress_size
        )
        if requires_zip64
        else b""
    )
    expected_size_field = (
        0xFFFFFFFF
        if info.file_size > zipfile.ZIP64_LIMIT
        else info.file_size
    )
    expected_compressed_field = (
        0xFFFFFFFF
        if info.compress_size > zipfile.ZIP64_LIMIT
        else info.compress_size
    )
    if (
        header[zipfile._FH_SIGNATURE] != zipfile.stringFileHeader
        or header[zipfile._FH_EXTRACT_VERSION]
        != (45 if requires_zip64 else 20)
        or header[zipfile._FH_EXTRACT_SYSTEM] != 0
        or header[zipfile._FH_GENERAL_PURPOSE_FLAG_BITS] != info.flag_bits
        or header[zipfile._FH_COMPRESSION_METHOD] != zipfile.ZIP_STORED
        or header[zipfile._FH_LAST_MOD_TIME] != 0
        or header[zipfile._FH_LAST_MOD_DATE] != 33
        or header[zipfile._FH_CRC] != info.CRC
        or header[zipfile._FH_COMPRESSED_SIZE] != expected_compressed_field
        or header[zipfile._FH_UNCOMPRESSED_SIZE] != expected_size_field
        or filename_bytes != expected_filename
        or extra != expected_extra
    ):
        raise ValueError(
            f"Nexus bundle local header is non-canonical: {info.filename}"
        )
    return (
        info.header_offset
        + zipfile.sizeFileHeader
        + len(filename_bytes)
        + len(extra)
        + info.compress_size
    )


def _read_member(
    archive: zipfile.ZipFile,
    info: zipfile.ZipInfo,
    *,
    maximum: int,
    buffer: bool = False,
) -> tuple[int, str, bytes | None]:
    digest = hashlib.sha256()
    observed = 0
    buffered = bytearray() if buffer else None
    with archive.open(info) as source:
        while True:
            chunk = source.read(min(READ_CHUNK_BYTES, maximum + 1 - observed))
            if not chunk:
                break
            observed += len(chunk)
            if observed > maximum:
                raise ValueError(f"Nexus bundle member exceeds limit: {info.filename}")
            digest.update(chunk)
            if buffered is not None:
                buffered.extend(chunk)
    if observed != info.file_size:
        raise ValueError(f"Nexus bundle member length differs: {info.filename}")
    return observed, digest.hexdigest(), bytes(buffered) if buffered is not None else None


def _validate_manifest_shape(manifest: dict[str, Any], suite: str) -> None:
    expected = {
        "artifact_identity",
        "cargo_cache",
        "cargo_lock",
        "required_source_commit",
        "schema_version",
        "source_contract_sha256",
        "suite",
        "suite_contract",
        "toolchain",
        "workspace_source_manifest_sha256",
    }
    if set(manifest) != expected:
        raise ValueError("Nexus bundle manifest has ambiguous fields")
    if (
        manifest["artifact_identity"] != ARTIFACT_IDENTITY
        or type(manifest["schema_version"]) is not int
        or manifest["schema_version"] != BUNDLE_SCHEMA_VERSION
        or manifest["suite"] != suite
        or not isinstance(manifest["required_source_commit"], str)
        or COMMIT.fullmatch(manifest["required_source_commit"]) is None
        or not isinstance(
            manifest["workspace_source_manifest_sha256"], str
        )
        or SHA256.fullmatch(manifest["workspace_source_manifest_sha256"])
        is None
    ):
        raise ValueError("Nexus bundle manifest has the wrong contract")
    source_contract, source_contract_sha256 = _source_contract(suite)
    if (
        corridor.canonical_json_bytes(manifest["suite_contract"])
        != corridor.canonical_json_bytes(source_contract)
        or manifest["source_contract_sha256"] != source_contract_sha256
    ):
        raise ValueError("Nexus bundle source contract differs")
    cache = manifest["cargo_cache"]
    if not isinstance(cache, dict) or set(cache) != {"tree"}:
        raise ValueError("Nexus bundle Cargo cache identity is ambiguous")
    _validate_tree_claim(cache["tree"], label="Nexus bundle Cargo cache")
    lock = manifest["cargo_lock"]
    if not isinstance(lock, dict) or set(lock) != {"bytes", "sha256"}:
        raise ValueError("Nexus bundle Cargo.lock identity is ambiguous")
    _positive_int(
        lock["bytes"],
        label="Nexus bundle Cargo.lock bytes",
        maximum=corridor.MAX_LOCK_BYTES,
    )
    if not isinstance(lock["sha256"], str) or SHA256.fullmatch(lock["sha256"]) is None:
        raise ValueError("Nexus bundle Cargo.lock digest is invalid")
    toolchain = manifest["toolchain"]
    if not isinstance(toolchain, dict) or set(toolchain) != {
        "host",
        "release",
        "root",
        "tools",
        "tree",
    }:
        raise ValueError("Nexus bundle toolchain identity is ambiguous")
    if (
        toolchain["host"] != nexus.REQUIRED_HOST
        or toolchain["release"] != nexus.REQUIRED_RUST_RELEASE
        or toolchain["root"] != "toolchain"
    ):
        raise ValueError("Nexus bundle toolchain platform differs")
    _validate_tree_claim(toolchain["tree"], label="Nexus bundle toolchain")
    tools = toolchain["tools"]
    if not isinstance(tools, dict) or set(tools) != set(nexus.TOOL_PATHS):
        raise ValueError("Nexus bundle tool identities are ambiguous")
    for name, relative in nexus.TOOL_PATHS.items():
        tool = tools[name]
        if not isinstance(tool, dict) or set(tool) != {
            "bytes",
            "relative_path",
            "sha256",
        }:
            raise ValueError(f"Nexus bundle {name} identity is ambiguous")
        _positive_int(
            tool["bytes"],
            label=f"Nexus bundle {name} bytes",
            maximum=MAX_MEMBER_BYTES,
        )
        if tool["relative_path"] != relative:
            raise ValueError(f"Nexus bundle {name} path differs")
        if not isinstance(tool["sha256"], str) or SHA256.fullmatch(tool["sha256"]) is None:
            raise ValueError(f"Nexus bundle {name} digest is invalid")


def inspect_bundle(path: Path, *, suite: str) -> BundleInspection:
    """Stream-authenticate an existing canonical suite-specific bundle."""

    with _held_bundle_stream(path) as (source, identity):
        _preflight_zip_directory(
            source,
            label="Nexus input bundle",
            maximum_entries=2 + 2 * MAX_TREE_RECORDS,
            maximum_directory_bytes=MAX_CENTRAL_DIRECTORY_BYTES,
        )
        return _inspect_bundle_stream(source, identity=identity, suite=suite)


def _inspect_bundle_stream(
    source: BinaryIO, *, identity: BundleIdentity, suite: str
) -> BundleInspection:
    path_keys: set[str] = set()
    cargo_records: list[dict[str, Any]] = []
    tool_records: list[dict[str, Any]] = []
    with zipfile.ZipFile(source) as archive:
        infos = archive.infolist()
        if archive.comment:
            raise ValueError("Nexus bundle archive comment is forbidden")
        names = [info.filename for info in infos]
        if len(names) != len(set(names)):
            raise ValueError("Nexus bundle contains duplicate members")
        if len(infos) < 7 or names[:2] != [MANIFEST_NAME, "Cargo.lock"]:
            raise ValueError("Nexus bundle must begin with manifest and Cargo.lock")
        if len(infos) > 2 + 2 * MAX_TREE_RECORDS:
            raise ValueError("Nexus bundle contains too many members")
        local_end = 0
        for index, info in enumerate(infos):
            if info.header_offset != local_end:
                raise ValueError(
                    "Nexus bundle local members are not contiguous and ordered"
                )
            _safe_member(info)
            corridor.register_windows_path(
                info.filename.rstrip("/"), path_keys, label="Nexus bundle"
            )
            if info.file_size < 0 or info.file_size > MAX_MEMBER_BYTES:
                raise ValueError(f"Nexus bundle member has invalid size: {info.filename}")
            force_zip64 = index >= 2 and not info.is_dir()
            _entry_kind(info, force_zip64=force_zip64)
            local_end = _validate_local_header(
                source, info, force_zip64=force_zip64
            )
        if local_end != archive.start_dir:
            raise ValueError("Nexus bundle local records have trailing padding")
        if names[2:] != sorted(names[2:]):
            raise ValueError("Nexus bundle tree member order is not canonical")

        manifest_info = infos[0]
        manifest_directory, manifest_executable = _entry_kind(manifest_info)
        if (
            manifest_directory
            or manifest_executable
            or manifest_info.file_size > MAX_MANIFEST_BYTES
        ):
            raise ValueError("Nexus bundle manifest member is unsafe")
        _size, _sha, manifest_payload = _read_member(
            archive, manifest_info, maximum=MAX_MANIFEST_BYTES, buffer=True
        )
        assert manifest_payload is not None
        manifest = _strict_json(manifest_payload, label="Nexus bundle manifest")
        if manifest_payload != corridor.canonical_json_bytes(manifest) + b"\n":
            raise ValueError("Nexus bundle manifest is not canonical JSON")
        _validate_manifest_shape(manifest, suite)

        lock_info = infos[1]
        lock_directory, lock_executable = _entry_kind(lock_info)
        if lock_directory or lock_executable or lock_info.file_size > corridor.MAX_LOCK_BYTES:
            raise ValueError("Nexus bundle Cargo.lock member is unsafe")
        _lock_size, _lock_sha, lock_payload = _read_member(
            archive, lock_info, maximum=corridor.MAX_LOCK_BYTES, buffer=True
        )
        assert lock_payload is not None
        _validate_lock_payload(lock_payload, manifest["cargo_lock"])

        total_payload = len(manifest_payload) + len(lock_payload)
        for info in infos[2:]:
            is_directory, executable = _entry_kind(
                info, force_zip64=not info.is_dir()
            )
            name = info.filename.rstrip("/")
            if name.startswith("cargo-home/"):
                relative = name.removeprefix("cargo-home/")
                target = cargo_records
                if executable:
                    raise ValueError("Nexus bundle Cargo cache contains executable file")
            elif name.startswith("toolchain/"):
                relative = name.removeprefix("toolchain/")
                target = tool_records
            else:
                raise ValueError(f"Nexus bundle has unexpected member: {info.filename}")
            if not relative:
                raise ValueError("Nexus bundle contains an empty tree path")
            if is_directory:
                if info.file_size != 0:
                    raise ValueError(f"Nexus bundle directory is not empty: {info.filename}")
                record: dict[str, Any] = {"kind": "directory", "path": relative}
            else:
                size, sha256, _payload = _read_member(
                    archive, info, maximum=MAX_MEMBER_BYTES
                )
                record = {
                    "bytes": size,
                    "executable": executable,
                    "kind": "file",
                    "path": relative,
                    "sha256": sha256,
                }
                total_payload += size
                if total_payload > MAX_BUNDLE_BYTES:
                    raise ValueError("Nexus bundle payload exceeds aggregate limit")
            target.append(record)

    cache = _fingerprint_streamed(cargo_records)
    toolchain = _fingerprint_streamed(tool_records)
    _validate_cache_records(cargo_records)
    _validate_explicit_tree(tool_records, label="Nexus bundle toolchain")
    if manifest["cargo_cache"] != {"tree": _tree_json(cache)}:
        raise ValueError("Nexus bundle Cargo cache identity differs")
    if manifest["toolchain"].get("tree") != _tree_json(toolchain):
        raise ValueError("Nexus bundle toolchain identity differs")
    expected_toolchain_keys = {"host", "release", "root", "tools", "tree"}
    if set(manifest["toolchain"]) != expected_toolchain_keys:
        raise ValueError("Nexus bundle toolchain claims are ambiguous")
    if (
        manifest["toolchain"]["host"] != nexus.REQUIRED_HOST
        or manifest["toolchain"]["release"] != nexus.REQUIRED_RUST_RELEASE
        or manifest["toolchain"]["root"] != "toolchain"
    ):
        raise ValueError("Nexus bundle toolchain platform differs")
    records_by_path = {
        f"toolchain/{record['path']}": record
        for record in tool_records
        if record["kind"] == "file"
    }
    expected_tools = {}
    for name, relative in nexus.TOOL_PATHS.items():
        record = records_by_path.get(relative)
        if record is None or not record["executable"] or record["bytes"] <= 0:
            raise ValueError(f"Nexus bundle lacks executable {relative}")
        expected_tools[name] = {
            "bytes": record["bytes"],
            "relative_path": relative,
            "sha256": record["sha256"],
        }
    if manifest["toolchain"]["tools"] != expected_tools:
        raise ValueError("Nexus bundle tool identities differ")
    return BundleInspection(identity, manifest)


def verify_materialized_bundle(
    root: Path, *, suite: str, expected_manifest: dict[str, Any]
) -> None:
    """Verify one extracted input tree against an inspected bundle manifest."""

    root = _canonical_directory(root, label="materialized Nexus bundle")
    if sorted(path.name for path in root.iterdir()) != [
        "Cargo.lock",
        "cargo-home",
        MANIFEST_NAME,
        "toolchain",
    ]:
        raise ValueError("materialized Nexus bundle has unexpected top-level entries")
    manifest_payload, _manifest_sha256, _manifest_identity = _read_bounded_payload(
        root / MANIFEST_NAME,
        label="materialized Nexus bundle manifest",
        maximum=MAX_MANIFEST_BYTES,
    )
    manifest = _strict_json(
        manifest_payload, label="materialized Nexus bundle manifest"
    )
    if (
        manifest_payload != corridor.canonical_json_bytes(manifest) + b"\n"
        or manifest != expected_manifest
    ):
        raise ValueError("materialized Nexus bundle manifest differs")
    _validate_manifest_shape(manifest, suite)
    lock = _lock_input(root / "Cargo.lock")
    if manifest["cargo_lock"] != {
        "bytes": len(lock.payload),
        "sha256": lock.sha256,
    }:
        raise ValueError("materialized Nexus Cargo.lock identity differs")
    cargo_root = _cargo_root(root / "cargo-home")
    if manifest["cargo_cache"] != {
        "tree": _tree_json(corridor.cargo_cache_tree_fingerprint(cargo_root))
    }:
        raise ValueError("materialized Nexus Cargo cache identity differs")
    toolchain_root = _canonical_directory(
        root / "toolchain", label="materialized Rust toolchain"
    )
    _entries, tree, _records, tools = _toolchain_inventory(toolchain_root)
    if manifest["toolchain"] != {
        "host": nexus.REQUIRED_HOST,
        "release": nexus.REQUIRED_RUST_RELEASE,
        "root": "toolchain",
        "tools": tools,
        "tree": _tree_json(tree),
    }:
        raise ValueError("materialized Nexus toolchain identity differs")


def materialize_bundle(
    path: Path, destination: Path, *, suite: str
) -> BundleInspection:
    """Extract one inspected suite bundle into a new private input directory.

    The future disposable-source executor can use this API without weakening
    the packer/qualifier's archive rules.  It creates no executable process and
    publishes nothing outside the caller-selected new directory.
    """

    inspection = inspect_bundle(path, suite=suite)
    absolute = destination.absolute()
    parent = absolute.parent.resolve(strict=True)
    if absolute != parent / absolute.name or absolute.name in {"", ".", ".."}:
        raise ValueError("materialization destination must be normalized")
    if os.path.lexists(absolute):
        raise FileExistsError("materialization destination already exists")
    absolute.mkdir(mode=0o700)
    try:
        (absolute / "cargo-home").mkdir(mode=0o700)
        (absolute / "toolchain").mkdir(mode=0o700)
        with _held_bundle_stream(path, expected=inspection.identity) as (
            source,
            _identity,
        ):
            _preflight_zip_directory(
                source,
                label="Nexus input bundle",
                maximum_entries=2 + 2 * MAX_TREE_RECORDS,
                maximum_directory_bytes=MAX_CENTRAL_DIRECTORY_BYTES,
            )
            with zipfile.ZipFile(source) as archive:
                for info in archive.infolist():
                    member = _safe_member(info)
                    force_zip64 = (
                        info.filename not in {MANIFEST_NAME, "Cargo.lock"}
                        and not info.is_dir()
                    )
                    is_directory, executable = _entry_kind(
                        info, force_zip64=force_zip64
                    )
                    target = absolute.joinpath(*member.parts)
                    if is_directory:
                        target.mkdir(mode=0o700)
                        continue
                    maximum = (
                        MAX_MANIFEST_BYTES
                        if info.filename == MANIFEST_NAME
                        else corridor.MAX_LOCK_BYTES
                        if info.filename == "Cargo.lock"
                        else MAX_MEMBER_BYTES
                    )
                    flags = os.O_WRONLY | os.O_CREAT | os.O_EXCL
                    flags |= getattr(os, "O_CLOEXEC", 0) | getattr(
                        os, "O_NOFOLLOW", 0
                    )
                    descriptor = os.open(
                        target, flags, 0o700 if executable else 0o600
                    )
                    observed = 0
                    try:
                        with archive.open(info) as archive_member, os.fdopen(
                            descriptor, "wb", closefd=True
                        ) as output:
                            descriptor = -1
                            while True:
                                chunk = archive_member.read(
                                    min(
                                        READ_CHUNK_BYTES,
                                        maximum + 1 - observed,
                                    )
                                )
                                if not chunk:
                                    break
                                observed += len(chunk)
                                if observed > maximum:
                                    raise ValueError(
                                        "bundle member exceeds limit: "
                                        f"{info.filename}"
                                    )
                                output.write(chunk)
                            output.flush()
                            os.fchmod(
                                output.fileno(),
                                0o700 if executable else 0o600,
                            )
                            os.fsync(output.fileno())
                    finally:
                        if descriptor >= 0:
                            os.close(descriptor)
                    if observed != info.file_size:
                        raise ValueError(
                            "materialized member length differs: "
                            f"{info.filename}"
                        )
        verify_materialized_bundle(
            absolute, suite=suite, expected_manifest=inspection.manifest
        )
        return inspection
    except BaseException:
        # TODO: A future executor should materialize below its own disposable
        # mount namespace.  Conservatively retain this private partial tree on
        # failure: recursively deleting a caller-visible path would introduce
        # a same-UID replacement race.
        raise


def _validate_lock_payload(payload: bytes, expected: Any) -> None:
    if not isinstance(expected, dict) or set(expected) != {"bytes", "sha256"}:
        raise ValueError("Nexus bundle Cargo.lock identity is ambiguous")
    try:
        text = payload.decode("utf-8", errors="strict")
    except UnicodeDecodeError as error:
        raise ValueError("Nexus bundle Cargo.lock is not UTF-8") from error
    header = text.split("[[package]]", 1)[0]
    if (
        not payload
        or "\0" in text
        or "\r" in text
        or not text.endswith("\n")
        or re.search(r"(?m)^version = 4$", header) is None
        or "[[package]]\n" not in text
    ):
        raise ValueError("Nexus bundle Cargo.lock is not canonical Cargo v4")
    observed = {"bytes": len(payload), "sha256": hashlib.sha256(payload).hexdigest()}
    if observed != expected:
        raise ValueError("Nexus bundle Cargo.lock identity differs")


def extract_actions_bundle(
    outer: Path, destination: Path, *, suite: str
) -> BundleIdentity:
    """Extract the sole fixed-name member from one Actions artifact ZIP."""

    maximum = MAX_BUNDLE_BYTES + MAX_OUTER_OVERHEAD
    expected_name = nexus.BUNDLE_NAMES[suite]
    with _held_regular_stream(
        outer,
        label="Actions artifact ZIP",
        maximum=maximum,
        allow_empty=False,
    ) as (source, _outer_metadata, _outer_identity):
        _preflight_zip_directory(
            source,
            label="Actions artifact ZIP",
            maximum_entries=1,
            maximum_directory_bytes=16 * 1024,
        )
        with zipfile.ZipFile(source) as archive:
            infos = archive.infolist()
            if (
                len(infos) != 1
                or infos[0].filename != expected_name
                or infos[0].orig_filename != infos[0].filename
            ):
                raise ValueError(
                    f"Actions artifact must contain exactly one {expected_name}"
                )
            info = infos[0]
            if info.header_offset != 0 or archive.comment or info.comment:
                raise ValueError("Actions artifact ZIP metadata is non-canonical")
            if not artifact_transport.regular_zip_entry(
                info, allow_directory=False
            ):
                raise ValueError("Actions artifact member is not a regular file")
            if info.compress_type not in {zipfile.ZIP_STORED, zipfile.ZIP_DEFLATED}:
                raise ValueError("Actions artifact uses unsupported compression")
            if not 0 < info.file_size <= MAX_BUNDLE_BYTES:
                raise ValueError("Actions artifact member has an invalid byte length")
            flags = os.O_RDWR | os.O_CREAT | os.O_EXCL
            flags |= getattr(os, "O_CLOEXEC", 0) | getattr(os, "O_NOFOLLOW", 0)
            descriptor = os.open(destination, flags, 0o600)
            try:
                with archive.open(info) as archive_member, os.fdopen(
                    descriptor, "w+b", closefd=True
                ) as output:
                    descriptor = -1
                    observed, sha256 = artifact_transport.stream_bounded(
                        archive_member, output, MAX_BUNDLE_BYTES
                    )
                    output.flush()
                    os.fsync(output.fileno())
                    metadata = os.fstat(output.fileno())
                    output_identity = _stable_fields(metadata)
                    if (
                        not stat.S_ISREG(metadata.st_mode)
                        or metadata.st_nlink != 1
                        or metadata.st_size != observed
                        or _path_identity(destination) != output_identity
                    ):
                        raise ValueError(
                            "downloaded Nexus bundle output changed during extraction"
                        )
                    closing = _hash_seekable_stream(
                        output,
                        maximum=MAX_BUNDLE_BYTES,
                        expected_size=observed,
                        label="downloaded Nexus bundle",
                    )
                    if closing != (observed, sha256):
                        raise ValueError(
                            "downloaded Nexus bundle differs after extraction"
                        )
                    identity = BundleIdentity(
                        destination, observed, sha256, output_identity
                    )
            finally:
                if descriptor >= 0:
                    os.close(descriptor)
    return identity


def download_actions_bundle(
    repository: str,
    artifact_id: str,
    token: str,
    *,
    suite: str,
    working_directory: Path,
) -> tuple[Path, Path, BundleIdentity]:
    nonce = secrets.token_hex(16)
    name = nexus.BUNDLE_NAMES[suite]
    outer = working_directory / f".{name}.artifact-{nonce}.zip"
    bundle = working_directory / f".{name}.download-{nonce}"
    maximum = MAX_BUNDLE_BYTES + MAX_OUTER_OVERHEAD
    try:
        downloaded = artifact_transport.download_artifact(
            repository, artifact_id, token, maximum, outer
        )
        if downloaded != outer:
            raise ValueError("Actions artifact downloader returned unexpected path")
        identity = extract_actions_bundle(outer, bundle, suite=suite)
        return outer, bundle, identity
    except BaseException:
        outer.unlink(missing_ok=True)
        bundle.unlink(missing_ok=True)
        raise


def qualification_document(
    inspections: dict[str, BundleInspection],
    artifact_ids: dict[str, str],
    *,
    source_commit: str,
    workspace_source_manifest_sha256: str,
    reviewed_by: str,
) -> dict[str, Any]:
    """Return one schema-closed candidate binding both independent artifacts."""

    pending = nexus.load_pending(PENDING_RECORD)
    suites: dict[str, Any] = {}
    for suite in nexus.SUITES:
        inspection = inspections[suite]
        manifest = inspection.manifest
        if (
            manifest["required_source_commit"] != source_commit
            or manifest["workspace_source_manifest_sha256"]
            != workspace_source_manifest_sha256
        ):
            raise ValueError(f"{suite} bundle source identity differs")
        item = pending["suites"][suite]
        suites[suite] = {
            "cargo_cache": manifest["cargo_cache"],
            "cargo_lock": manifest["cargo_lock"],
            "contract": item["contract"],
            "input_bundle": {
                "artifact_id": artifact_ids[suite],
                "bytes": inspection.identity.bytes,
                "name": nexus.BUNDLE_NAMES[suite],
                "sha256": inspection.identity.sha256,
            },
            "required_source_commit": source_commit,
            "reviewed_by": reviewed_by,
            "source_files": item["source_files"],
            "toolchain": manifest["toolchain"],
            "workspace_source_manifest_sha256": workspace_source_manifest_sha256,
        }
    document = {
        "qualification": "qualified",
        "reason": QUALIFIED_REASON,
        "schema_version": QUALIFICATION_SCHEMA_VERSION,
        "suites": suites,
    }
    validate_qualified_candidate(document)
    return document


def _positive_int(value: Any, *, label: str, maximum: int) -> int:
    if type(value) is not int or not 0 < value <= maximum:
        raise ValueError(f"{label} must be a bounded positive integer")
    return value


def _validate_tree_claim(value: Any, *, label: str) -> None:
    if not isinstance(value, dict) or set(value) != {
        "bytes",
        "files",
        "records",
        "sha256",
    }:
        raise ValueError(f"{label} tree identity is ambiguous")
    _positive_int(
        value["bytes"], label=f"{label}.bytes", maximum=MAX_TREE_BYTES
    )
    files = _positive_int(
        value["files"], label=f"{label}.files", maximum=MAX_TREE_RECORDS
    )
    records = _positive_int(
        value["records"], label=f"{label}.records", maximum=MAX_TREE_RECORDS
    )
    if records < files:
        raise ValueError(f"{label} tree counts are inconsistent")
    if not isinstance(value["sha256"], str) or SHA256.fullmatch(value["sha256"]) is None:
        raise ValueError(f"{label}.sha256 must be a lowercase SHA-256")


def validate_qualified_candidate(document: dict[str, Any]) -> None:
    """Validate a produced input qualification without enabling execution."""

    if set(document) != {"qualification", "reason", "schema_version", "suites"}:
        raise ValueError("candidate Nexus qualification has ambiguous fields")
    if (
        document["qualification"] != "qualified"
        or document["schema_version"] != QUALIFICATION_SCHEMA_VERSION
        or document["reason"] != QUALIFIED_REASON
    ):
        raise ValueError("candidate Nexus qualification header is invalid")
    suites = document["suites"]
    if not isinstance(suites, dict) or set(suites) != set(nexus.SUITES):
        raise ValueError("candidate Nexus qualification must contain both suites")
    pending = nexus.load_pending(PENDING_RECORD)
    artifact_ids: set[str] = set()
    source_commits: set[str] = set()
    source_manifests: set[str] = set()
    reviewers: set[str] = set()
    for suite in nexus.SUITES:
        item = suites[suite]
        if not isinstance(item, dict) or set(item) != {
            "cargo_cache",
            "cargo_lock",
            "contract",
            "input_bundle",
            "required_source_commit",
            "reviewed_by",
            "source_files",
            "toolchain",
            "workspace_source_manifest_sha256",
        }:
            raise ValueError(f"candidate {suite} qualification is ambiguous")
        if (
            corridor.canonical_json_bytes(item["contract"])
            != corridor.canonical_json_bytes(
                pending["suites"][suite]["contract"]
            )
            or corridor.canonical_json_bytes(item["source_files"])
            != corridor.canonical_json_bytes(
                pending["suites"][suite]["source_files"]
            )
        ):
            raise ValueError(f"candidate {suite} source contract differs")
        source_commit = item["required_source_commit"]
        source_manifest = item["workspace_source_manifest_sha256"]
        reviewer = item["reviewed_by"]
        if not isinstance(source_commit, str) or COMMIT.fullmatch(source_commit) is None:
            raise ValueError(f"candidate {suite} source commit is invalid")
        if not isinstance(source_manifest, str) or SHA256.fullmatch(source_manifest) is None:
            raise ValueError(f"candidate {suite} source manifest is invalid")
        if not isinstance(reviewer, str) or REVIEW_VALUE.fullmatch(reviewer) is None:
            raise ValueError(f"candidate {suite} reviewer is invalid")
        source_commits.add(source_commit)
        source_manifests.add(source_manifest)
        reviewers.add(reviewer)

        bundle = item["input_bundle"]
        if not isinstance(bundle, dict) or set(bundle) != {
            "artifact_id",
            "bytes",
            "name",
            "sha256",
        }:
            raise ValueError(f"candidate {suite} bundle identity is ambiguous")
        artifact_id = bundle["artifact_id"]
        if (
            not isinstance(artifact_id, str)
            or ARTIFACT_ID.fullmatch(artifact_id) is None
        ):
            raise ValueError(f"candidate {suite} artifact ID is invalid")
        if int(artifact_id) > MAX_ARTIFACT_ID:
            raise ValueError(f"candidate {suite} artifact ID is invalid")
        artifact_ids.add(artifact_id)
        _positive_int(
            bundle["bytes"],
            label=f"candidate {suite} bundle bytes",
            maximum=MAX_BUNDLE_BYTES,
        )
        if bundle["name"] != nexus.BUNDLE_NAMES[suite]:
            raise ValueError(f"candidate {suite} bundle name differs")
        if not isinstance(bundle["sha256"], str) or SHA256.fullmatch(bundle["sha256"]) is None:
            raise ValueError(f"candidate {suite} bundle SHA-256 is invalid")

        lock = item["cargo_lock"]
        if not isinstance(lock, dict) or set(lock) != {"bytes", "sha256"}:
            raise ValueError(f"candidate {suite} Cargo lock identity is ambiguous")
        _positive_int(
            lock["bytes"],
            label=f"candidate {suite} Cargo lock bytes",
            maximum=corridor.MAX_LOCK_BYTES,
        )
        if not isinstance(lock["sha256"], str) or SHA256.fullmatch(lock["sha256"]) is None:
            raise ValueError(f"candidate {suite} Cargo lock SHA-256 is invalid")
        cache = item["cargo_cache"]
        if not isinstance(cache, dict) or set(cache) != {"tree"}:
            raise ValueError(f"candidate {suite} Cargo cache identity is ambiguous")
        _validate_tree_claim(cache["tree"], label=f"candidate {suite} Cargo cache")

        toolchain = item["toolchain"]
        if not isinstance(toolchain, dict) or set(toolchain) != {
            "host",
            "release",
            "root",
            "tools",
            "tree",
        }:
            raise ValueError(f"candidate {suite} toolchain identity is ambiguous")
        if (
            toolchain["host"] != nexus.REQUIRED_HOST
            or toolchain["release"] != nexus.REQUIRED_RUST_RELEASE
            or toolchain["root"] != "toolchain"
        ):
            raise ValueError(f"candidate {suite} toolchain platform differs")
        _validate_tree_claim(
            toolchain["tree"], label=f"candidate {suite} toolchain"
        )
        tools = toolchain["tools"]
        if not isinstance(tools, dict) or set(tools) != set(nexus.TOOL_PATHS):
            raise ValueError(f"candidate {suite} tool identities are ambiguous")
        for name, relative in nexus.TOOL_PATHS.items():
            tool = tools[name]
            if not isinstance(tool, dict) or set(tool) != {
                "bytes",
                "relative_path",
                "sha256",
            }:
                raise ValueError(f"candidate {suite} {name} identity is ambiguous")
            _positive_int(
                tool["bytes"],
                label=f"candidate {suite} {name} bytes",
                maximum=MAX_MEMBER_BYTES,
            )
            if tool["relative_path"] != relative:
                raise ValueError(f"candidate {suite} {name} path differs")
            if not isinstance(tool["sha256"], str) or SHA256.fullmatch(tool["sha256"]) is None:
                raise ValueError(f"candidate {suite} {name} SHA-256 is invalid")
    if len(artifact_ids) != len(nexus.SUITES):
        raise ValueError("candidate Nexus suites must use distinct artifacts")
    if len(source_commits) != 1 or len(source_manifests) != 1 or len(reviewers) != 1:
        raise ValueError("candidate Nexus suites must share source and reviewer identity")


def _write_json_exclusive(
    path: Path, document: dict[str, Any]
) -> tuple[int, str, tuple[int, ...]]:
    payload = (
        json.dumps(document, indent=2, sort_keys=True, allow_nan=False) + "\n"
    ).encode("utf-8")
    flags = os.O_WRONLY | os.O_CREAT | os.O_EXCL
    flags |= getattr(os, "O_CLOEXEC", 0) | getattr(os, "O_NOFOLLOW", 0)
    descriptor = os.open(path, flags, 0o600)
    try:
        view = memoryview(payload)
        while view:
            written = os.write(descriptor, view)
            if written <= 0:
                raise OSError("qualification write made no progress")
            view = view[written:]
        os.fsync(descriptor)
        metadata = os.fstat(descriptor)
        identity = _stable_fields(metadata)
        if (
            not stat.S_ISREG(metadata.st_mode)
            or metadata.st_nlink != 1
            or metadata.st_size != len(payload)
            or _path_identity(path) != identity
        ):
            raise ValueError("candidate qualification output changed while written")
    finally:
        os.close(descriptor)
    return len(payload), hashlib.sha256(payload).hexdigest(), identity


def _inode(metadata: os.stat_result) -> tuple[int, int]:
    return int(metadata.st_dev), int(metadata.st_ino)


def _unlink_if_inode(path: Path, expected: tuple[int, int]) -> bool:
    """Best-effort removal which refuses an already observed replacement."""

    try:
        metadata = os.stat(path, follow_symlinks=False)
        if _inode(metadata) == expected:
            path.unlink()
            return True
    except FileNotFoundError:
        return False
    return False


def _publish_one(
    temporary: Path,
    output: Path,
    *,
    expected_bytes: int,
    expected_sha256: str,
    expected_identity: tuple[int, ...],
) -> None:
    """No-clobber publish only the exact already validated temporary inode."""

    flags = os.O_RDONLY | getattr(os, "O_BINARY", 0)
    flags |= getattr(os, "O_CLOEXEC", 0) | getattr(os, "O_NOFOLLOW", 0)
    descriptor = os.open(temporary, flags)
    published_inode: tuple[int, int] | None = None
    try:
        before = os.fstat(descriptor)
        expected_inode = _inode(before)
        if (
            _stable_fields(before) != expected_identity
            or _path_identity(temporary) != expected_identity
            or expected_bytes != before.st_size
        ):
            raise ValueError("publication temporary identity differs")
        with os.fdopen(descriptor, "rb", closefd=True) as source:
            descriptor = -1
            if _hash_seekable_stream(
                source,
                maximum=MAX_BUNDLE_BYTES,
                expected_size=expected_bytes,
                label="publication temporary",
            ) != (expected_bytes, expected_sha256):
                raise ValueError("publication temporary bytes differ")

            os.link(temporary, output, follow_symlinks=False)
            # Rollback may remove only the validated inode.  In particular,
            # never adopt an output replacement's inode as cleanup authority.
            published_inode = expected_inode
            output_metadata = os.stat(output, follow_symlinks=False)
            if _inode(output_metadata) != expected_inode:
                raise ValueError("publication linked a replacement temporary")
            after_link = os.fstat(source.fileno())
            after_link_identity = _stable_fields(after_link)
            if (
                _inode(after_link) != expected_inode
                or after_link.st_nlink != 2
                or after_link.st_size != expected_bytes
                or after_link.st_mode != before.st_mode
                or after_link.st_uid != before.st_uid
                or _inode(os.stat(temporary, follow_symlinks=False))
                != expected_inode
                or _inode(os.stat(output, follow_symlinks=False))
                != expected_inode
                or _hash_seekable_stream(
                    source,
                    maximum=MAX_BUNDLE_BYTES,
                    expected_size=expected_bytes,
                    label="published output",
                )
                != (expected_bytes, expected_sha256)
                or _stable_fields(os.fstat(source.fileno()))
                != after_link_identity
            ):
                raise ValueError("published output identity or bytes differ")

            directory = os.open(
                output.parent, os.O_RDONLY | getattr(os, "O_DIRECTORY", 0)
            )
            try:
                os.fsync(directory)
                if not _unlink_if_inode(temporary, expected_inode):
                    raise ValueError(
                        "publication temporary changed before cleanup"
                    )
                if (
                    _inode(os.stat(output, follow_symlinks=False))
                    != expected_inode
                    or os.fstat(source.fileno()).st_nlink != 1
                ):
                    raise ValueError("published output changed while finalized")
                os.fsync(directory)
            finally:
                os.close(directory)
    except BaseException:
        if published_inode is not None:
            _unlink_if_inode(output, published_inode)
        raise
    finally:
        if descriptor >= 0:
            os.close(descriptor)


def run(argv: Sequence[str] | None = None) -> int:
    args = parse_args(argv)
    if args.operation == "manifest":
        document = authenticated_source_identity.source_identity_document(
            args.root, args.source_commit
        )
        sys.stdout.write(corridor.canonical_json_bytes(document).decode() + "\n")
        return 0

    if args.operation == "bundle":
        output = _canonical_output(
            args.out, required_name=nexus.BUNDLE_NAMES[args.suite]
        )
        lock = _lock_input(args.cargo_lock)
        cargo_root = _cargo_root(args.cargo_home)
        toolchain_root = _toolchain_root(args.toolchain_root)
        with tempfile.TemporaryDirectory(
            prefix=f".{output.name}.bundle-", dir=output.parent
        ) as private_directory:
            temporary = Path(private_directory) / output.name
            identity = build_bundle(
                temporary,
                suite=args.suite,
                source_commit=args.source_commit,
                workspace_source_manifest_sha256=(
                    args.workspace_source_manifest_sha256
                ),
                lock=lock,
                cargo_root=cargo_root,
                toolchain_root=toolchain_root,
            )
            inspection = inspect_bundle(temporary, suite=args.suite)
            if inspection.identity != identity:
                raise ValueError("generated Nexus bundle failed self-verification")
            _publish_one(
                temporary,
                output,
                expected_bytes=identity.bytes,
                expected_sha256=identity.sha256,
                expected_identity=identity.identity,
            )
        return 0

    assert args.operation == "qualify"
    output = _canonical_output(args.out)
    token = os.environ.get("IROHA_CI_ARTIFACT_TOKEN")
    if not token or "\r" in token or "\n" in token:
        raise ValueError("IROHA_CI_ARTIFACT_TOKEN is required for qualification")
    artifact_ids = {
        "cross-dataspace": args.cross_dataspace_artifact_id,
        "cross-lane": args.cross_lane_artifact_id,
    }
    with tempfile.TemporaryDirectory(
        prefix=f".{output.name}.qualify-", dir=output.parent
    ) as private_directory:
        working_directory = Path(private_directory)
        downloads: dict[str, tuple[Path, BundleIdentity]] = {}
        try:
            for suite in nexus.SUITES:
                _outer, bundle, downloaded_identity = download_actions_bundle(
                    args.repository,
                    artifact_ids[suite],
                    token,
                    suite=suite,
                    working_directory=working_directory,
                )
                downloads[suite] = (bundle, downloaded_identity)
        finally:
            if os.environ.get("IROHA_CI_ARTIFACT_TOKEN") == token:
                os.environ.pop("IROHA_CI_ARTIFACT_TOKEN", None)
            token = ""

        inspections: dict[str, BundleInspection] = {}
        for suite in nexus.SUITES:
            bundle, downloaded_identity = downloads[suite]
            inspection = inspect_bundle(bundle, suite=suite)
            if inspection.identity != downloaded_identity:
                raise ValueError(f"downloaded {suite} bundle identity changed")
            inspections[suite] = inspection
        document = qualification_document(
            inspections,
            artifact_ids,
            source_commit=args.source_commit,
            workspace_source_manifest_sha256=(
                args.workspace_source_manifest_sha256
            ),
            reviewed_by=args.reviewed_by,
        )
        temporary = working_directory / output.name
        candidate_bytes, candidate_sha256, candidate_identity = (
            _write_json_exclusive(temporary, document)
        )
        # TODO: Keep the checked runner execution-disabled until a disposable
        # exact-source Nexus executor receives independent review.
        candidate_payload, observed_sha256, observed_identity = (
            _read_bounded_payload(
                temporary,
                label="candidate qualification",
                maximum=nexus.MAX_RECORD_BYTES,
                expected_identity=candidate_identity,
            )
        )
        if (
            len(candidate_payload) != candidate_bytes
            or observed_sha256 != candidate_sha256
            or observed_identity != candidate_identity
        ):
            raise ValueError("candidate qualification changed while written")
        parsed = _strict_json(
            candidate_payload, label="candidate qualification"
        )
        if corridor.canonical_json_bytes(parsed) != corridor.canonical_json_bytes(
            document
        ):
            raise ValueError("candidate qualification differs from its document")
        validate_qualified_candidate(parsed)
        for suite, inspection in inspections.items():
            with _held_bundle_stream(
                inspection.identity.path, expected=inspection.identity
            ):
                pass
        _publish_one(
            temporary,
            output,
            expected_bytes=candidate_bytes,
            expected_sha256=candidate_sha256,
            expected_identity=candidate_identity,
        )
    return 0


def main(argv: Sequence[str] | None = None) -> int:
    try:
        return run(argv)
    except (OSError, ValueError, zipfile.BadZipFile) as error:
        print(f"qualify_authenticated_nexus_pr_inputs: {error}", file=sys.stderr)
        return 2


if __name__ == "__main__":
    raise SystemExit(main())
