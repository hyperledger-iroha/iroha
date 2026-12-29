#!/usr/bin/env python3
"""Build and qualify the immutable nightly fuzz input bundle.

This operator tool deliberately has no fuzz-workload path. ``manifest`` derives
the complete source identity from one clean exact commit. ``bundle`` packages
two externally supplied Cargo v4 locks, a normalized offline Cargo cache, the
complete pinned Rustup toolchain tree, and the reviewed Rustup/cargo-fuzz
executables into one deterministic ZIP. After an operator uploads those exact
bytes as the sole member of a GitHub Actions artifact, ``qualify`` downloads
the numeric artifact coordinate and publishes a new, exclusive candidate
qualification record.

The checked pending record is never edited. Producing a qualified candidate
does not enable execution: ``run_authenticated_fuzz.py`` continues to reject
qualified records until the separately reviewed offline executor exists.
"""

from __future__ import annotations

import argparse
import copy
import hashlib
import os
import re
import stat
import struct
import sys
import tempfile
import zipfile
from dataclasses import dataclass
from pathlib import Path, PurePosixPath
from typing import Any, BinaryIO, Callable, Sequence

import authenticated_source_identity
import prepare_authenticated_cargo_inputs as artifact_transport
import qualify_authenticated_cargo_inputs as cargo_inputs
import run_authenticated_cargo_windows as corridor
import run_authenticated_fuzz as contract


BUNDLE_NAME = "iroha-authenticated-fuzz-inputs-v1.zip"
FIXED_ZIP_TIME = (1980, 1, 1, 0, 0, 0)
TOOLCHAIN_LEAF = f"{contract.PINNED_NIGHTLY}-{contract.PINNED_HOST}"
TOOLCHAIN_PREFIX = f"rustup-home/toolchains/{TOOLCHAIN_LEAF}"
MAX_BUNDLE_BYTES = corridor.MAX_CACHE_BUNDLE_BYTES
MAX_OUTER_OVERHEAD = artifact_transport.MAX_OUTER_OVERHEAD
MAX_MEMBER_BYTES = corridor.MAX_SOURCE_FILE_BYTES
MAX_TREE_BYTES = corridor.MAX_SOURCE_BYTES
MAX_CACHE_RECORDS = corridor.MAX_CACHE_RECORDS
MAX_TOOLCHAIN_RECORDS = corridor.MAX_SOURCE_RECORDS * 2
MAX_MEMBERS = MAX_CACHE_RECORDS + MAX_TOOLCHAIN_RECORDS + 16
READ_CHUNK_BYTES = 1024 * 1024
MAX_ZIP_COMMENT_BYTES = 65_535
ZIP_END_RECORD_BYTES = 22
REVIEW_VALUE = re.compile(r"[!-~]{1,256}\Z")
SHA256 = re.compile(r"[0-9a-f]{64}\Z")
COMMIT = re.compile(r"[0-9a-f]{40}\Z")
ARTIFACT_ID = re.compile(r"[1-9][0-9]{0,18}\Z")
MAX_ARTIFACT_ID = (1 << 63) - 1
STATIC_DIRECTORIES = (
    "cargo-home",
    "locks",
    "locks/ivm",
    "locks/norito",
    "rustup-home",
    "rustup-home/toolchains",
    TOOLCHAIN_PREFIX,
    "tools",
)
LOCK_PATHS = {
    "ivm": "locks/ivm/Cargo.lock",
    "norito": "locks/norito/Cargo.lock",
}
TOOL_PATHS = {
    "cargo_fuzz": "tools/cargo-fuzz",
    "rustup": "tools/rustup",
}
EMBEDDED_TOOL_PATHS = {
    "cargo": f"{TOOLCHAIN_PREFIX}/bin/cargo",
    "rustc": f"{TOOLCHAIN_PREFIX}/bin/rustc",
    "rustdoc": f"{TOOLCHAIN_PREFIX}/bin/rustdoc",
}


@dataclass(frozen=True)
class FileSource:
    """Stable identity and archive mode for one regular input file."""

    path: Path
    bytes: int
    sha256: str
    identity: tuple[int, ...]
    executable: bool


@dataclass(frozen=True)
class TreeEntry:
    """One normalized directory-tree member."""

    path: Path
    relative: str
    is_directory: bool
    executable: bool
    identity: tuple[int, ...]
    bytes: int = 0
    sha256: str | None = None


@dataclass(frozen=True)
class ArchiveMember:
    """One canonical inner-bundle member."""

    name: str
    is_directory: bool
    executable: bool
    bytes: int
    payload: bytes | None = None
    source: FileSource | TreeEntry | None = None


@dataclass(frozen=True)
class BundleIdentity:
    """Stable byte identity of one deterministic inner bundle."""

    path: Path
    bytes: int
    sha256: str
    identity: tuple[int, ...]


@dataclass(frozen=True)
class BundleInspection:
    """Authenticated materialization retained through qualification."""

    identity: BundleIdentity
    root: Path
    root_identity: tuple[int, int]
    locks: dict[str, corridor.StableFile]
    cargo_cache: corridor.TreeFingerprint
    toolchain: corridor.TreeFingerprint
    cargo_fuzz: FileSource
    rustup: FileSource
    embedded_tools: dict[str, FileSource]


def parse_args(argv: Sequence[str] | None = None) -> argparse.Namespace:
    """Parse one explicit operator pass."""

    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="operation", required=True)

    manifest = commands.add_parser(
        "manifest", help="derive the complete source identity of a clean commit"
    )
    manifest.add_argument("--root", type=Path, required=True)
    manifest.add_argument("--source-commit", required=True)

    bundle = commands.add_parser(
        "bundle", help="build the deterministic Actions upload member"
    )
    bundle.add_argument("--norito-cargo-lock", type=Path, required=True)
    bundle.add_argument("--ivm-cargo-lock", type=Path, required=True)
    bundle.add_argument("--cargo-home", type=Path, required=True)
    bundle.add_argument("--rustup-toolchain", type=Path, required=True)
    bundle.add_argument("--rustup", type=Path, required=True)
    bundle.add_argument("--cargo-fuzz", type=Path, required=True)
    bundle.add_argument("--out", type=Path, required=True)

    qualify = commands.add_parser(
        "qualify", help="bind an uploaded bundle to its numeric artifact ID"
    )
    qualify.add_argument(
        "--repository",
        default=os.environ.get("GITHUB_REPOSITORY"),
        help="GitHub owner/repository containing the immutable Actions artifact.",
    )
    qualify.add_argument("--source-commit", required=True)
    qualify.add_argument("--workspace-source-manifest-sha256", required=True)
    qualify.add_argument("--artifact-id", required=True)
    qualify.add_argument("--reviewed-by", required=True)
    qualify.add_argument("--out", type=Path, required=True)

    args = parser.parse_args(argv)
    if args.operation in {"manifest", "qualify"} and COMMIT.fullmatch(
        args.source_commit
    ) is None:
        parser.error("--source-commit must be a lowercase 40-character commit")
    if args.operation == "qualify":
        expected_repository = contract.PENDING_QUALIFICATION["artifact_repository"]
        if args.repository != expected_repository:
            parser.error(f"--repository must be exactly {expected_repository}")
        if SHA256.fullmatch(args.workspace_source_manifest_sha256) is None:
            parser.error(
                "--workspace-source-manifest-sha256 must be a lowercase SHA-256"
            )
        if (
            ARTIFACT_ID.fullmatch(args.artifact_id) is None
            or int(args.artifact_id) > MAX_ARTIFACT_ID
        ):
            parser.error(
                "--artifact-id must be a positive canonical signed-64-bit decimal"
            )
        if REVIEW_VALUE.fullmatch(args.reviewed_by) is None:
            parser.error(
                "--reviewed-by must be 1..256 printable non-space ASCII bytes"
            )
    return args


def source_manifest_document(root: Path, source_commit: str) -> dict[str, Any]:
    """Use the shared complete clean-commit source-identity contract."""

    return authenticated_source_identity.source_identity_document(root, source_commit)


def _canonical_directory(path: Path, *, label: str) -> Path:
    absolute = path.absolute()
    resolved = absolute.resolve(strict=True)
    if (
        absolute != resolved
        or absolute.is_symlink()
        or not absolute.is_dir()
        or resolved == Path(resolved.anchor)
    ):
        raise ValueError(f"{label} must be a canonical non-symlink directory")
    return resolved


def _file_source(
    path: Path,
    *,
    label: str,
    require_executable: bool,
) -> FileSource:
    """Hash one stable, singly linked regular file and retain its identity."""

    absolute = path.absolute()
    resolved = absolute.resolve(strict=True)
    if absolute != resolved or absolute.is_symlink():
        raise ValueError(f"{label} must be a canonical non-symlink path")
    opening = cargo_inputs._path_identity(resolved)
    metadata = resolved.lstat()
    executable = bool(metadata.st_mode & 0o111)
    if (
        not stat.S_ISREG(metadata.st_mode)
        or metadata.st_nlink != 1
        or metadata.st_size <= 0
        or metadata.st_size > MAX_MEMBER_BYTES
    ):
        raise ValueError(f"{label} must be a bounded singly linked regular file")
    if executable != require_executable:
        policy = "executable" if require_executable else "non-executable"
        raise ValueError(f"{label} must be {policy}")
    size, digest = corridor.hash_stable_file(
        resolved,
        label=label,
        max_bytes=MAX_MEMBER_BYTES,
        require_single_link=True,
    )
    if cargo_inputs._path_identity(resolved) != opening:
        raise ValueError(f"{label} changed while fingerprinted")
    return FileSource(resolved, size, digest, opening, executable)


def _lock_source(path: Path, *, label: str) -> corridor.StableFile:
    lock = cargo_inputs._lock_input(path)
    metadata = lock.path.lstat()
    if metadata.st_mode & 0o111:
        raise ValueError(f"{label} must be non-executable")
    return lock


def _toolchain_root(path: Path) -> Path:
    root = _canonical_directory(path, label="--rustup-toolchain")
    if root.name != TOOLCHAIN_LEAF:
        raise ValueError(f"--rustup-toolchain must end in {TOOLCHAIN_LEAF}")
    return root


def _toolchain_inventory(
    root: Path, *, retain_entries: bool = True
) -> tuple[list[TreeEntry], corridor.TreeFingerprint]:
    """Inventory and fingerprint a stable toolchain without buffering its files."""

    def scan(*, retain_entries: bool) -> tuple[
        list[TreeEntry], corridor.TreeFingerprint
    ]:
        entries: list[TreeEntry] = []
        digest = hashlib.sha256()
        records = 0
        files = 0
        byte_count = 0
        path_keys: set[str] = set()
        opening_root = cargo_inputs._path_identity(root)

        def add_record(record: dict[str, Any], entry: TreeEntry) -> None:
            nonlocal records
            records += 1
            if records > MAX_TOOLCHAIN_RECORDS:
                raise ValueError("Rustup toolchain contains too many entries")
            digest.update(corridor.canonical_json_bytes(record))
            digest.update(b"\n")
            if retain_entries:
                entries.append(entry)

        def visit(directory: Path, relative_directory: str) -> None:
            nonlocal files, byte_count
            opening_directory = cargo_inputs._path_identity(directory)
            child_directories: list[tuple[Path, str, tuple[int, ...]]] = []
            for child in sorted(directory.iterdir(), key=lambda item: item.name):
                relative = (
                    f"{relative_directory}/{child.name}"
                    if relative_directory
                    else child.name
                )
                corridor.validate_git_path(relative)
                corridor.register_windows_path(
                    relative, path_keys, label="Rustup toolchain"
                )
                metadata = child.lstat()
                identity = cargo_inputs._path_identity(child)
                if child.is_symlink() or corridor._is_reparse_point(metadata):
                    raise ValueError(f"Rustup toolchain contains a link: {relative}")
                if stat.S_ISDIR(metadata.st_mode):
                    child_directories.append((child, relative, identity))
                elif stat.S_ISREG(metadata.st_mode):
                    if metadata.st_nlink != 1:
                        raise ValueError(
                            "Rustup toolchain contains a hard-linked file: "
                            f"{relative}"
                        )
                    executable = bool(metadata.st_mode & 0o111)
                    size, file_sha256 = corridor.hash_stable_file(
                        child,
                        label=f"Rustup toolchain file {relative}",
                        max_bytes=MAX_MEMBER_BYTES,
                        allow_empty=True,
                        require_single_link=True,
                    )
                    if cargo_inputs._path_identity(child) != identity:
                        raise ValueError(
                            "Rustup toolchain file changed while inventoried: "
                            f"{relative}"
                        )
                    add_record(
                        {
                            "bytes": size,
                            "executable": executable,
                            "kind": "file",
                            "path": relative,
                            "sha256": file_sha256,
                        },
                        TreeEntry(
                            child,
                            relative,
                            False,
                            executable,
                            identity,
                            size,
                            file_sha256,
                        ),
                    )
                    files += 1
                    byte_count += size
                    if byte_count > MAX_TREE_BYTES:
                        raise ValueError("Rustup toolchain exceeds its byte limit")
                else:
                    raise ValueError(
                        f"Rustup toolchain contains a special entry: {relative}"
                    )
            for child, relative, identity in child_directories:
                if cargo_inputs._path_identity(child) != identity:
                    raise ValueError(
                        "Rustup toolchain directory changed while inventoried: "
                        f"{relative}"
                    )
                add_record(
                    {"kind": "directory", "path": relative},
                    TreeEntry(child, relative, True, False, identity),
                )
                visit(child, relative)
            if cargo_inputs._path_identity(directory) != opening_directory:
                raise ValueError(
                    "Rustup toolchain directory changed while inventoried: "
                    f"{directory}"
                )

        visit(root, "")
        if files == 0 or byte_count == 0:
            raise ValueError("Rustup toolchain must contain non-empty files")
        if cargo_inputs._path_identity(root) != opening_root:
            raise ValueError("Rustup toolchain root changed while inventoried")
        return entries, corridor.TreeFingerprint(
            digest.hexdigest(), records, files, byte_count
        )

    entries, opening_fingerprint = scan(retain_entries=retain_entries)
    _discarded, closing_fingerprint = scan(retain_entries=False)
    if closing_fingerprint != opening_fingerprint:
        raise ValueError("Rustup toolchain changed after inventory")
    return entries, opening_fingerprint


def _toolchain_tree_fingerprint(root: Path) -> corridor.TreeFingerprint:
    """Return the exact runtime tree identity through bounded streaming reads."""

    _entries, fingerprint = _toolchain_inventory(root, retain_entries=False)
    return fingerprint


def _zip_info(
    name: str, *, directory: bool, executable: bool, size: int
) -> zipfile.ZipInfo:
    info = zipfile.ZipInfo(name + ("/" if directory else ""), FIXED_ZIP_TIME)
    info.compress_type = zipfile.ZIP_STORED
    info.create_system = 3
    info.external_attr = (
        ((stat.S_IFDIR | 0o700) << 16) | 0x10
        if directory
        else (stat.S_IFREG | (0o700 if executable else 0o600)) << 16
    )
    info.file_size = size
    return info


def _member_path(name: str) -> PurePosixPath:
    if "\\" in name or "\0" in name:
        raise ValueError("fuzz input bundle contains a non-portable path")
    directory_suffix = "/" if name.endswith("/") else ""
    raw = name[:-1] if directory_suffix else name
    candidate = PurePosixPath(raw)
    if (
        not candidate.parts
        or candidate.is_absolute()
        or any(part in ("", ".", "..") for part in candidate.parts)
        or name != candidate.as_posix() + directory_suffix
    ):
        raise ValueError("fuzz input bundle contains an unsafe path")
    corridor.validate_git_path(candidate.as_posix())
    return candidate


def _archive_members(
    *,
    locks: dict[str, corridor.StableFile],
    cache_root: Path,
    toolchain_root: Path,
    cargo_fuzz: FileSource,
    rustup: FileSource,
) -> tuple[
    list[ArchiveMember], corridor.TreeFingerprint, corridor.TreeFingerprint
]:
    cache_entries, cache_identities = cargo_inputs.cache_inventory(cache_root)
    cache_fingerprint = corridor.cargo_cache_tree_fingerprint(cache_root)
    toolchain_entries, toolchain_fingerprint = _toolchain_inventory(toolchain_root)
    members: list[ArchiveMember] = [
        ArchiveMember(name, True, False, 0) for name in STATIC_DIRECTORIES
    ]
    for family, relative in LOCK_PATHS.items():
        lock = locks[family]
        members.append(
            ArchiveMember(relative, False, False, len(lock.payload), lock.payload)
        )
    for entry in cache_entries:
        name = f"cargo-home/{entry.relative}"
        source: FileSource | None = None
        size = 0
        if not entry.is_directory:
            expected_identity = cache_identities[entry.relative]
            size, file_sha256 = corridor.hash_stable_file(
                entry.path,
                label=f"Cargo cache file {entry.relative}",
                max_bytes=MAX_MEMBER_BYTES,
                allow_empty=True,
                require_single_link=False,
            )
            if (
                size != expected_identity[4]
                or cargo_inputs._path_identity(entry.path) != expected_identity
            ):
                raise ValueError(
                    f"Cargo cache file changed while inventoried: {entry.relative}"
                )
            source = FileSource(
                entry.path,
                size,
                file_sha256,
                expected_identity,
                False,
            )
        members.append(
            ArchiveMember(
                name,
                entry.is_directory,
                False,
                size,
                source=source,
            )
        )
    for entry in toolchain_entries:
        members.append(
            ArchiveMember(
                f"{TOOLCHAIN_PREFIX}/{entry.relative}",
                entry.is_directory,
                entry.executable,
                entry.bytes,
                source=None if entry.is_directory else entry,
            )
        )
    members.extend(
        (
            ArchiveMember(
                TOOL_PATHS["cargo_fuzz"],
                False,
                True,
                cargo_fuzz.bytes,
                source=cargo_fuzz,
            ),
            ArchiveMember(
                TOOL_PATHS["rustup"],
                False,
                True,
                rustup.bytes,
                source=rustup,
            ),
        )
    )
    members.sort(key=lambda member: member.name.encode("utf-8"))
    names = [member.name for member in members]
    if len(names) != len(set(names)) or len(names) > MAX_MEMBERS:
        raise ValueError("fuzz input bundle member inventory is invalid")
    path_keys: set[str] = set()
    for member in members:
        normalized = _member_path(member.name).as_posix()
        corridor.register_windows_path(
            normalized, path_keys, label="fuzz input bundle"
        )
    # Stored ZIP overhead is bounded by local/central headers, names, ZIP64
    # fields, and end records.  A 1024-byte envelope per member is deliberately
    # larger than the format's possible fixed overhead.
    upper_bound = 64 * 1024 + sum(
        member.bytes + 2 * len(member.name.encode("utf-8")) + 1024
        for member in members
    )
    if upper_bound > MAX_BUNDLE_BYTES:
        raise ValueError("fuzz input bundle exceeds its byte limit")
    return members, cache_fingerprint, toolchain_fingerprint


def _stream_member(
    member: ArchiveMember, destination: BinaryIO
) -> tuple[int, str]:
    if member.payload is not None:
        destination.write(member.payload)
        return len(member.payload), hashlib.sha256(member.payload).hexdigest()
    source = member.source
    if source is None or isinstance(source, corridor.StableFile):
        raise AssertionError("file member has no stable source")
    observed, digest = cargo_inputs._stream_file(
        source.path,
        destination,
        expected_identity=source.identity,
        maximum=MAX_MEMBER_BYTES,
    )
    expected_sha256 = source.sha256
    if observed != member.bytes or digest != expected_sha256:
        raise ValueError(f"bundle input changed while archived: {member.name}")
    return observed, digest


def _read_descriptor_at(descriptor: int, offset: int, size: int) -> bytes:
    """Read one small exact archive-control span from a held descriptor."""

    if offset < 0 or size < 0:
        raise ValueError("ZIP control-record bounds are invalid")
    os.lseek(descriptor, offset, os.SEEK_SET)
    payload = bytearray()
    while len(payload) < size:
        chunk = os.read(descriptor, size - len(payload))
        if not chunk:
            break
        payload.extend(chunk)
    return bytes(payload)


def _bounded_zip_record_count(
    descriptor: int,
    archive_bytes: int,
    *,
    maximum: int,
    label: str,
    canonical_members: bool = False,
) -> int:
    """Reject excessive central-directory counts before ``ZipFile`` allocates."""

    tail_bytes = min(
        archive_bytes, MAX_ZIP_COMMENT_BYTES + ZIP_END_RECORD_BYTES
    )
    tail_offset = archive_bytes - tail_bytes
    tail = _read_descriptor_at(descriptor, tail_offset, tail_bytes)
    signature = b"PK\x05\x06"
    end_offset = tail.rfind(signature)
    if end_offset < 0 or len(tail) - end_offset < ZIP_END_RECORD_BYTES:
        raise ValueError(f"{label} omits its ZIP end record")
    (
        _signature,
        disk,
        central_disk,
        records_on_disk,
        records,
        central_bytes,
        central_offset,
        comment_bytes,
    ) = struct.unpack_from("<4s4H2LH", tail, end_offset)
    if (
        end_offset + ZIP_END_RECORD_BYTES + comment_bytes != len(tail)
        or disk != 0
        or central_disk != 0
        or records_on_disk != records
    ):
        raise ValueError(f"{label} has an invalid ZIP end record")

    locator_offset = tail_offset + end_offset - 20
    locator = (
        _read_descriptor_at(descriptor, locator_offset, 20)
        if locator_offset >= 0
        else b""
    )
    if len(locator) == 20 and locator[:4] == b"PK\x06\x07":
        _locator_signature, zip64_disk, zip64_offset, disks = struct.unpack(
            "<4sLQL", locator
        )
        if zip64_disk != 0 or disks != 1:
            raise ValueError(f"{label} uses a multi-disk ZIP")
        zip64 = _read_descriptor_at(descriptor, zip64_offset, 56)
        if len(zip64) != 56 or zip64[:4] != b"PK\x06\x06":
            raise ValueError(f"{label} has an invalid ZIP64 end record")
        (
            _zip64_signature,
            zip64_size,
            _made_by,
            _required,
            zip64_record_disk,
            zip64_central_disk,
            zip64_records_on_disk,
            zip64_records,
            zip64_central_bytes,
            zip64_central_offset,
        ) = struct.unpack("<4sQ2H2L4Q", zip64)
        if (
            zip64_size < 44
            or zip64_record_disk != 0
            or zip64_central_disk != 0
            or zip64_records_on_disk != zip64_records
        ):
            raise ValueError(f"{label} has an invalid ZIP64 end record")
        records = zip64_records
        central_bytes = zip64_central_bytes
        central_offset = zip64_central_offset
        central_end = zip64_offset
        if zip64_offset + 12 + zip64_size != locator_offset:
            raise ValueError(f"{label} has a non-canonical ZIP64 end record")
    elif central_bytes == 0xFFFFFFFF or central_offset == 0xFFFFFFFF:
        raise ValueError(f"{label} omits its required ZIP64 end record")
    else:
        central_end = tail_offset + end_offset

    if not 0 < records <= maximum:
        raise ValueError(f"{label} has an invalid member count")
    if (
        central_offset < 0
        or central_bytes < 0
        or central_offset + central_bytes != central_end
        or central_end > archive_bytes
    ):
        raise ValueError(f"{label} has invalid central-directory bounds")

    observed_records = 0
    with os.fdopen(os.dup(descriptor), "rb", closefd=True) as central:
        central.seek(central_offset)
        position = central_offset
        while position < central_end:
            header = central.read(46)
            if len(header) != 46 or header[:4] != b"PK\x01\x02":
                raise ValueError(f"{label} has an invalid central-directory entry")
            name_bytes, extra_bytes, member_comment_bytes = struct.unpack_from(
                "<3H", header, 28
            )
            if canonical_members and (
                not 0 < name_bytes <= corridor.MAX_PATH_BYTES
                or extra_bytes > 28
                or member_comment_bytes != 0
            ):
                raise ValueError(
                    f"{label} central-directory metadata is not canonical"
                )
            variable_bytes = name_bytes + extra_bytes + member_comment_bytes
            position += 46 + variable_bytes
            if position > central_end:
                raise ValueError(f"{label} central-directory entry exceeds its bounds")
            central.seek(variable_bytes, os.SEEK_CUR)
            observed_records += 1
            if observed_records > maximum:
                raise ValueError(f"{label} has an invalid member count")
    if observed_records != records or position != central_end:
        raise ValueError(f"{label} central-directory count is inconsistent")
    return observed_records


def _bundle_identity(path: Path) -> BundleIdentity:
    """Hash one archive through a held descriptor and retain its named identity."""

    opening = artifact_transport._stable_archive_identity(path, MAX_BUNDLE_BYTES)
    flags = os.O_RDONLY | getattr(os, "O_BINARY", 0)
    flags |= getattr(os, "O_CLOEXEC", 0) | getattr(os, "O_NOFOLLOW", 0)
    descriptor = os.open(path, flags)
    digest = hashlib.sha256()
    observed = 0
    try:
        before = tuple(
            int(getattr(os.fstat(descriptor), field))
            for field in corridor.STABLE_STAT_FIELDS
        )
        if before != opening:
            raise ValueError("fuzz input bundle changed before it was opened")
        while True:
            chunk = os.read(
                descriptor,
                min(READ_CHUNK_BYTES, MAX_BUNDLE_BYTES + 1 - observed),
            )
            if not chunk:
                break
            observed += len(chunk)
            if observed > MAX_BUNDLE_BYTES:
                raise ValueError("fuzz input bundle exceeds its byte limit")
            digest.update(chunk)
        after = tuple(
            int(getattr(os.fstat(descriptor), field))
            for field in corridor.STABLE_STAT_FIELDS
        )
    finally:
        os.close(descriptor)
    if (
        observed != opening[4]
        or after != opening
        or artifact_transport._stable_archive_identity(path, MAX_BUNDLE_BYTES)
        != opening
    ):
        raise ValueError("fuzz input bundle changed while hashed")
    return BundleIdentity(path, observed, digest.hexdigest(), opening)


def build_bundle(
    path: Path,
    *,
    locks: dict[str, corridor.StableFile],
    cache_root: Path,
    toolchain_root: Path,
    cargo_fuzz: FileSource,
    rustup: FileSource,
) -> tuple[BundleIdentity, corridor.TreeFingerprint, corridor.TreeFingerprint]:
    """Write one deterministic inner bundle and recheck every source tree."""

    members, cache_fingerprint, toolchain_fingerprint = _archive_members(
        locks=locks,
        cache_root=cache_root,
        toolchain_root=toolchain_root,
        cargo_fuzz=cargo_fuzz,
        rustup=rustup,
    )
    descriptor = os.open(
        path,
        os.O_RDWR | os.O_CREAT | os.O_EXCL | getattr(os, "O_CLOEXEC", 0),
        0o600,
    )
    try:
        with os.fdopen(descriptor, "w+b", closefd=True) as output:
            descriptor = -1
            with zipfile.ZipFile(
                output, "w", compression=zipfile.ZIP_STORED, allowZip64=True
            ) as archive:
                for member in members:
                    info = _zip_info(
                        member.name,
                        directory=member.is_directory,
                        executable=member.executable,
                        size=member.bytes,
                    )
                    if member.is_directory:
                        archive.writestr(info, b"")
                    elif member.payload is not None:
                        archive.writestr(info, member.payload)
                    else:
                        with archive.open(info, "w", force_zip64=True) as destination:
                            _stream_member(member, destination)
            output.flush()
            os.fsync(output.fileno())
    finally:
        if descriptor >= 0:
            os.close(descriptor)
    identity = _bundle_identity(path)
    if (
        corridor.cargo_cache_tree_fingerprint(cache_root) != cache_fingerprint
        or _toolchain_tree_fingerprint(toolchain_root) != toolchain_fingerprint
        or _file_source(
            cargo_fuzz.path,
            label="--cargo-fuzz",
            require_executable=True,
        )
        != cargo_fuzz
        or _file_source(rustup.path, label="--rustup", require_executable=True)
        != rustup
    ):
        raise ValueError("fuzz bundle inputs changed while finalized")
    for family, lock in locks.items():
        if _lock_source(lock.path, label=f"{family} Cargo.lock") != lock:
            raise ValueError(f"{family} Cargo.lock changed while bundled")
    return identity, cache_fingerprint, toolchain_fingerprint


def _expected_path(name: str, *, directory: bool) -> tuple[str, bool]:
    """Classify one exact inner-bundle path and its executable policy."""

    plain = name.rstrip("/")
    if plain in STATIC_DIRECTORIES:
        if not directory:
            raise ValueError(f"required bundle directory is a file: {plain}")
        return "directory", False
    if directory:
        if plain in {"cargo-home/git", "cargo-home/registry"} or plain.startswith(
            ("cargo-home/git/", "cargo-home/registry/")
        ):
            return "cargo-cache", False
        if plain.startswith(f"{TOOLCHAIN_PREFIX}/"):
            return "toolchain", False
        raise ValueError(f"unexpected fuzz input bundle directory: {plain}")
    if plain in LOCK_PATHS.values():
        return "lock", False
    if plain in TOOL_PATHS.values():
        return "tool", True
    if plain.startswith("cargo-home/git/") or plain.startswith(
        "cargo-home/registry/"
    ):
        parts = PurePosixPath(plain).parts
        if parts[:3] in (
            ("cargo-home", "git", "checkouts"),
            ("cargo-home", "registry", "src"),
        ):
            raise ValueError("fuzz bundle contains expanded Cargo source")
        return "cargo-cache", False
    if plain.startswith(f"{TOOLCHAIN_PREFIX}/"):
        return "toolchain", False
    raise ValueError(f"unexpected fuzz input bundle file: {plain}")


def _extract_bundle(path: Path, destination: Path) -> None:
    """Validate and extract one byte-canonical fuzz input bundle."""

    identity = _bundle_identity(path)
    flags = os.O_RDONLY | getattr(os, "O_BINARY", 0)
    flags |= getattr(os, "O_CLOEXEC", 0) | getattr(os, "O_NOFOLLOW", 0)
    directory_flags = os.O_RDONLY | getattr(os, "O_DIRECTORY", 0)
    directory_flags |= getattr(os, "O_CLOEXEC", 0) | getattr(
        os, "O_NOFOLLOW", 0
    )
    destination_descriptor = os.open(destination, directory_flags)
    destination_metadata = os.fstat(destination_descriptor)
    destination_identity = (
        destination_metadata.st_dev,
        destination_metadata.st_ino,
    )
    if (
        not stat.S_ISDIR(destination_metadata.st_mode)
        or os.listdir(destination_descriptor)
    ):
        os.close(destination_descriptor)
        raise ValueError("fuzz bundle destination must be an empty directory")
    try:
        descriptor = os.open(path, flags)
    except BaseException:
        os.close(destination_descriptor)
        raise
    try:
        before = tuple(
            int(getattr(os.fstat(descriptor), field))
            for field in corridor.STABLE_STAT_FIELDS
        )
        if before != identity.identity:
            raise ValueError("fuzz input bundle changed before ZIP inspection")
        expected_records = _bounded_zip_record_count(
            descriptor,
            identity.bytes,
            maximum=MAX_MEMBERS,
            label="fuzz input bundle",
            canonical_members=True,
        )
        with os.fdopen(descriptor, "rb", closefd=True) as source:
            descriptor = -1
            try:
                archive = zipfile.ZipFile(source)
            except zipfile.BadZipFile as error:
                raise ValueError(f"invalid fuzz input bundle ZIP: {error}") from error
            with archive:
                if archive.comment:
                    raise ValueError("fuzz input bundle archive comment is forbidden")
                infos = archive.infolist()
                if len(infos) != expected_records:
                    raise ValueError("fuzz input bundle has an invalid member count")
                observed_names = [info.filename for info in infos]
                if len(observed_names) != len(set(observed_names)):
                    raise ValueError("fuzz input bundle contains duplicate members")
                expected_order = sorted(
                    observed_names,
                    key=lambda name: name.rstrip("/").encode("utf-8"),
                )
                if observed_names != expected_order:
                    raise ValueError(
                        "fuzz input bundle members are not in canonical order"
                    )
                path_keys: set[str] = set()
                total = 0
                record_counts = {"cargo-cache": 0, "toolchain": 0}
                classifications: dict[str, str] = {}
                files: set[str] = set()
                for info in infos:
                    if info.orig_filename != info.filename:
                        raise ValueError(
                            "fuzz input bundle contains an ambiguous member name"
                        )
                    relative = _member_path(info.filename)
                    normalized = relative.as_posix()
                    corridor.register_windows_path(
                        normalized, path_keys, label="fuzz input bundle"
                    )
                    utf8_flag = (
                        0x800
                        if any(ord(character) > 127 for character in info.filename)
                        else 0
                    )
                    if info.flag_bits != utf8_flag:
                        raise ValueError(
                            "fuzz input bundle member flags are not canonical"
                        )
                    zip64 = (
                        info.file_size > zipfile.ZIP64_LIMIT
                        or info.compress_size > zipfile.ZIP64_LIMIT
                        or info.header_offset > zipfile.ZIP64_LIMIT
                    )
                    expected_version = 45 if zip64 else 20
                    zip64_values: list[int] = []
                    if (
                        info.file_size > zipfile.ZIP64_LIMIT
                        or info.compress_size > zipfile.ZIP64_LIMIT
                    ):
                        zip64_values.extend((info.file_size, info.compress_size))
                    if info.header_offset > zipfile.ZIP64_LIMIT:
                        zip64_values.append(info.header_offset)
                    expected_extra = (
                        struct.pack(
                            "<HH" + "Q" * len(zip64_values),
                            1,
                            8 * len(zip64_values),
                            *zip64_values,
                        )
                        if zip64_values
                        else b""
                    )
                    if (
                        info.date_time != FIXED_ZIP_TIME
                        or info.compress_type != zipfile.ZIP_STORED
                        or info.compress_size != info.file_size
                        or info.create_system != 3
                        or info.create_version != expected_version
                        or info.extract_version != expected_version
                        or info.reserved != 0
                        or info.volume != 0
                        or info.internal_attr != 0
                        or info.comment
                        or info.extra != expected_extra
                    ):
                        raise ValueError(
                            "fuzz input bundle is not deterministically encoded"
                        )
                    if not artifact_transport.regular_zip_entry(
                        info, allow_directory=True
                    ):
                        raise ValueError(
                            "fuzz input bundle contains a link or special member"
                        )
                    kind, fixed_executable = _expected_path(
                        info.filename, directory=info.is_dir()
                    )
                    classifications[normalized] = kind
                    if kind in record_counts:
                        record_counts[kind] += 1
                    if record_counts["cargo-cache"] > MAX_CACHE_RECORDS:
                        raise ValueError(
                            "fuzz bundle Cargo cache has too many records"
                        )
                    if record_counts["toolchain"] > MAX_TOOLCHAIN_RECORDS:
                        raise ValueError(
                            "fuzz bundle toolchain has too many records"
                        )
                    archived_mode = (info.external_attr >> 16) & 0xFFFF
                    expected_mode = (
                        stat.S_IFDIR | 0o700
                        if info.is_dir()
                        else stat.S_IFREG
                        | (
                            0o700
                            if kind == "tool"
                            or (
                                kind == "toolchain"
                                and bool(archived_mode & 0o111)
                            )
                            else 0o600
                        )
                    )
                    expected_attributes = (expected_mode << 16) | (
                        0x10 if info.is_dir() else 0
                    )
                    if info.external_attr != expected_attributes:
                        raise ValueError(
                            "fuzz bundle member mode is not canonical: "
                            f"{normalized}"
                        )
                    if fixed_executable and not archived_mode & 0o111:
                        raise ValueError(
                            f"fuzz bundle tool is not executable: {normalized}"
                        )
                    if info.is_dir() and (
                        info.file_size != 0 or info.CRC != 0
                    ):
                        raise ValueError(
                            "fuzz input bundle directory has a payload"
                        )
                    if not info.is_dir():
                        files.add(normalized)
                        if info.file_size < 0 or info.file_size > MAX_MEMBER_BYTES:
                            raise ValueError(
                                "fuzz input bundle member exceeds its byte limit"
                            )
                        if (
                            kind == "lock"
                            and info.file_size > corridor.MAX_LOCK_BYTES
                        ):
                            raise ValueError(
                                "fuzz input bundle lock exceeds its byte limit"
                            )
                        total += info.file_size
                        if total > MAX_BUNDLE_BYTES:
                            raise ValueError(
                                "fuzz input bundle expands beyond its byte limit"
                            )

                required = set(STATIC_DIRECTORIES) | set(LOCK_PATHS.values()) | set(
                    TOOL_PATHS.values()
                ) | set(EMBEDDED_TOOL_PATHS.values()) | {
                    "cargo-home/git",
                    "cargo-home/registry",
                }
                if not required <= set(classifications):
                    missing = ", ".join(sorted(required - set(classifications)))
                    raise ValueError(
                        f"fuzz input bundle omits required members: {missing}"
                    )
                embedded_files = set(EMBEDDED_TOOL_PATHS.values())
                if not embedded_files <= files:
                    missing = ", ".join(sorted(embedded_files - files))
                    raise ValueError(
                        f"fuzz input bundle omits embedded tools: {missing}"
                    )

                for info in infos:
                    relative = _member_path(info.filename)
                    target = destination.joinpath(*relative.parts)
                    if info.is_dir():
                        target.mkdir(mode=0o700, parents=False, exist_ok=False)
                        continue
                    output_flags = os.O_WRONLY | os.O_CREAT | os.O_EXCL
                    output_flags |= getattr(os, "O_CLOEXEC", 0) | getattr(
                        os, "O_NOFOLLOW", 0
                    )
                    archived_mode = (info.external_attr >> 16) & 0o777
                    output_descriptor = os.open(
                        target, output_flags, archived_mode
                    )
                    try:
                        with archive.open(info) as member_source, os.fdopen(
                            output_descriptor, "wb", closefd=True
                        ) as output:
                            output_descriptor = -1
                            observed, _digest = artifact_transport.stream_bounded(
                                member_source, output, info.file_size
                            )
                            if observed != info.file_size:
                                raise ValueError(
                                    "fuzz bundle member length changed: "
                                    f"{info.filename}"
                                )
                            output.flush()
                            os.fchmod(output.fileno(), archived_mode)
                            os.fsync(output.fileno())
                    finally:
                        if output_descriptor >= 0:
                            os.close(output_descriptor)
            closing = tuple(
                int(getattr(os.fstat(source.fileno()), field))
                for field in corridor.STABLE_STAT_FIELDS
            )
    finally:
        if descriptor >= 0:
            os.close(descriptor)
        destination_closing = os.fstat(destination_descriptor)
        os.close(destination_descriptor)
    named_destination = destination.lstat()
    if (
        closing != identity.identity
        or cargo_inputs._path_identity(path) != identity.identity
        or (
            destination_closing.st_dev,
            destination_closing.st_ino,
        )
        != destination_identity
        or (named_destination.st_dev, named_destination.st_ino)
        != destination_identity
    ):
        raise ValueError("fuzz input bundle or destination changed while extracted")


def inspect_bundle(path: Path, *, working_directory: Path) -> BundleInspection:
    """Materialize and authenticate every reserved input from one inner bundle."""

    identity = _bundle_identity(path)
    working_root = _canonical_directory(
        working_directory, label="bundle inspection working directory"
    )
    root = Path(
        tempfile.mkdtemp(prefix=".authenticated-fuzz-inputs-", dir=working_root)
    ).resolve(strict=True)
    root_identity = (root.stat().st_dev, root.stat().st_ino)
    try:
        _extract_bundle(path, root)
        if {entry.name for entry in root.iterdir()} != {
            "cargo-home",
            "locks",
            "rustup-home",
            "tools",
        }:
            raise ValueError("fuzz input bundle has unexpected top-level members")
        locks = {
            family: _lock_source(root / relative, label=f"{family} Cargo.lock")
            for family, relative in LOCK_PATHS.items()
        }
        cache_root = cargo_inputs._cache_root(root / "cargo-home")
        cargo_cache = corridor.cargo_cache_tree_fingerprint(cache_root)
        toolchain_root = _toolchain_root(root / TOOLCHAIN_PREFIX)
        toolchain = _toolchain_tree_fingerprint(toolchain_root)
        cargo_fuzz = _file_source(
            root / TOOL_PATHS["cargo_fuzz"],
            label="bundled cargo-fuzz",
            require_executable=True,
        )
        rustup = _file_source(
            root / TOOL_PATHS["rustup"],
            label="bundled rustup",
            require_executable=True,
        )
        embedded_tools = {
            name: _file_source(
                root / relative,
                label=f"bundled nightly {name}",
                require_executable=True,
            )
            for name, relative in EMBEDDED_TOOL_PATHS.items()
        }
        replay_path = root / ".canonical-replay.zip"
        replay_identity, replay_cache, replay_toolchain = build_bundle(
            replay_path,
            locks=locks,
            cache_root=cache_root,
            toolchain_root=toolchain_root,
            cargo_fuzz=cargo_fuzz,
            rustup=rustup,
        )
        try:
            if (
                (replay_identity.bytes, replay_identity.sha256)
                != (identity.bytes, identity.sha256)
                or replay_cache != cargo_cache
                or replay_toolchain != toolchain
            ):
                raise ValueError(
                    "fuzz input bundle does not have its canonical byte encoding"
                )
        finally:
            _unlink_owned_file(
                replay_path,
                (replay_identity.identity[0], replay_identity.identity[1]),
            )
            if os.path.lexists(replay_path):
                raise ValueError("canonical fuzz bundle replay changed identity")
        if _bundle_identity(path) != identity:
            raise ValueError("fuzz input bundle changed during inspection")
        return BundleInspection(
            identity,
            root,
            root_identity,
            locks,
            cargo_cache,
            toolchain,
            cargo_fuzz,
            rustup,
            embedded_tools,
        )
    except BaseException:
        _remove_owned_tree(root, root_identity)
        raise


def _remove_owned_tree(path: Path, expected_identity: tuple[int, int]) -> None:
    """Remove one owned tree through held directory descriptors, never links."""

    directory_flags = os.O_RDONLY | getattr(os, "O_DIRECTORY", 0)
    directory_flags |= getattr(os, "O_CLOEXEC", 0) | getattr(
        os, "O_NOFOLLOW", 0
    )
    try:
        descriptor = os.open(path, directory_flags)
    except FileNotFoundError:
        return

    def clear(directory_descriptor: int) -> None:
        for name in os.listdir(directory_descriptor):
            try:
                metadata = os.stat(
                    name,
                    dir_fd=directory_descriptor,
                    follow_symlinks=False,
                )
            except FileNotFoundError:
                continue
            if stat.S_ISDIR(metadata.st_mode):
                child_descriptor = os.open(
                    name, directory_flags, dir_fd=directory_descriptor
                )
                try:
                    opened = os.fstat(child_descriptor)
                    if (
                        opened.st_dev,
                        opened.st_ino,
                    ) != (metadata.st_dev, metadata.st_ino):
                        raise ValueError(
                            "fuzz bundle cleanup child changed identity"
                        )
                    clear(child_descriptor)
                    named = os.stat(
                        name,
                        dir_fd=directory_descriptor,
                        follow_symlinks=False,
                    )
                    if (named.st_dev, named.st_ino) != (
                        opened.st_dev,
                        opened.st_ino,
                    ):
                        raise ValueError(
                            "fuzz bundle cleanup child path changed identity"
                        )
                    os.rmdir(name, dir_fd=directory_descriptor)
                finally:
                    os.close(child_descriptor)
            else:
                os.unlink(name, dir_fd=directory_descriptor)

    try:
        metadata = os.fstat(descriptor)
        if (
            not stat.S_ISDIR(metadata.st_mode)
            or (metadata.st_dev, metadata.st_ino) != expected_identity
        ):
            raise ValueError("fuzz bundle inspection root changed identity")
        clear(descriptor)
        closing = os.fstat(descriptor)
        if (closing.st_dev, closing.st_ino) != expected_identity:
            raise ValueError("fuzz bundle inspection root changed during cleanup")
    finally:
        os.close(descriptor)
    try:
        named = path.lstat()
    except FileNotFoundError:
        return
    if (
        not stat.S_ISDIR(named.st_mode)
        or (named.st_dev, named.st_ino) != expected_identity
    ):
        raise ValueError("fuzz bundle inspection path changed during cleanup")
    os.rmdir(path)


def cleanup_inspection(inspection: BundleInspection) -> None:
    """Remove only the owned materialization returned by :func:`inspect_bundle`."""

    _remove_owned_tree(inspection.root, inspection.root_identity)


def _assert_inspection_unchanged(inspection: BundleInspection) -> None:
    """Reauthenticate extracted values immediately before publication."""

    metadata = inspection.root.lstat()
    if (
        inspection.root.is_symlink()
        or not stat.S_ISDIR(metadata.st_mode)
        or (metadata.st_dev, metadata.st_ino) != inspection.root_identity
    ):
        raise ValueError("downloaded fuzz input root changed identity")
    exact_directories = {
        inspection.root: {"cargo-home", "locks", "rustup-home", "tools"},
        inspection.root / "locks": {"ivm", "norito"},
        inspection.root / "locks" / "ivm": {"Cargo.lock"},
        inspection.root / "locks" / "norito": {"Cargo.lock"},
        inspection.root / "tools": {"cargo-fuzz", "rustup"},
        inspection.root / "rustup-home": {"toolchains"},
        inspection.root / "rustup-home" / "toolchains": {TOOLCHAIN_LEAF},
    }
    if any(
        {entry.name for entry in directory.iterdir()} != names
        for directory, names in exact_directories.items()
    ):
        raise ValueError("downloaded fuzz input layout changed during qualification")
    if _bundle_identity(inspection.identity.path) != inspection.identity:
        raise ValueError("downloaded fuzz bundle changed during qualification")
    if (
        corridor.cargo_cache_tree_fingerprint(inspection.root / "cargo-home")
        != inspection.cargo_cache
        or _toolchain_tree_fingerprint(inspection.root / TOOLCHAIN_PREFIX)
        != inspection.toolchain
    ):
        raise ValueError("downloaded fuzz input tree changed during qualification")
    for family, lock in inspection.locks.items():
        if _lock_source(lock.path, label=f"{family} Cargo.lock") != lock:
            raise ValueError(f"downloaded {family} Cargo.lock changed")
    for label, source in (
        ("cargo-fuzz", inspection.cargo_fuzz),
        ("rustup", inspection.rustup),
        *inspection.embedded_tools.items(),
    ):
        if _file_source(
            source.path, label=f"downloaded {label}", require_executable=True
        ) != source:
            raise ValueError(f"downloaded {label} changed during qualification")


def extract_actions_bundle(outer: Path, destination: Path) -> BundleIdentity:
    """Extract the sole canonical inner bundle from one Actions artifact ZIP."""

    maximum = MAX_BUNDLE_BYTES + MAX_OUTER_OVERHEAD
    opening = artifact_transport._stable_archive_identity(outer, maximum)
    input_flags = os.O_RDONLY | getattr(os, "O_BINARY", 0)
    input_flags |= getattr(os, "O_CLOEXEC", 0) | getattr(
        os, "O_NOFOLLOW", 0
    )
    input_descriptor = os.open(outer, input_flags)
    destination_identity: tuple[int, int] | None = None
    try:
        before = tuple(
            int(getattr(os.fstat(input_descriptor), field))
            for field in corridor.STABLE_STAT_FIELDS
        )
        if before != opening:
            raise ValueError("Actions artifact changed before it was opened")
        expected_records = _bounded_zip_record_count(
            input_descriptor,
            opening[4],
            maximum=MAX_MEMBERS,
            label="Actions artifact",
        )
        if expected_records != 1:
            raise ValueError(
                f"Actions artifact must contain exactly one {BUNDLE_NAME}"
            )
        with os.fdopen(input_descriptor, "rb", closefd=True) as artifact_source:
            input_descriptor = -1
            with zipfile.ZipFile(artifact_source) as archive:
                entries = archive.infolist()
                if (
                    len(entries) != expected_records
                    or entries[0].filename != BUNDLE_NAME
                ):
                    raise ValueError(
                        f"Actions artifact must contain exactly one {BUNDLE_NAME}"
                    )
                entry = entries[0]
                if (
                    entry.orig_filename != entry.filename
                    or not artifact_transport.regular_zip_entry(
                        entry, allow_directory=False
                    )
                    or entry.file_size <= 0
                    or entry.file_size > MAX_BUNDLE_BYTES
                ):
                    raise ValueError("Actions fuzz bundle member is unsafe")
                output_flags = os.O_WRONLY | os.O_CREAT | os.O_EXCL
                output_flags |= getattr(os, "O_CLOEXEC", 0) | getattr(
                    os, "O_NOFOLLOW", 0
                )
                output_descriptor = os.open(destination, output_flags, 0o600)
                created = os.fstat(output_descriptor)
                destination_identity = (created.st_dev, created.st_ino)
                try:
                    with archive.open(entry) as member_source, os.fdopen(
                        output_descriptor, "wb", closefd=True
                    ) as output:
                        output_descriptor = -1
                        observed, digest = artifact_transport.stream_bounded(
                            member_source, output, MAX_BUNDLE_BYTES
                        )
                        if observed != entry.file_size:
                            raise ValueError(
                                "Actions artifact member length is inconsistent"
                            )
                        output.flush()
                        os.fsync(output.fileno())
                finally:
                    if output_descriptor >= 0:
                        os.close(output_descriptor)
            closing = tuple(
                int(getattr(os.fstat(artifact_source.fileno()), field))
                for field in corridor.STABLE_STAT_FIELDS
            )
    except BaseException:
        if destination_identity is not None:
            _unlink_owned_file(destination, destination_identity)
        raise
    finally:
        if input_descriptor >= 0:
            os.close(input_descriptor)
    if (
        closing != opening
        or artifact_transport._stable_archive_identity(outer, maximum) != opening
    ):
        if destination_identity is not None:
            _unlink_owned_file(destination, destination_identity)
        raise ValueError("Actions artifact changed while extracted")
    identity = _bundle_identity(destination)
    if identity.bytes != observed or identity.sha256 != digest:
        if destination_identity is not None:
            _unlink_owned_file(destination, destination_identity)
        raise ValueError("downloaded fuzz bundle changed after extraction")
    return identity


def download_actions_bundle(
    repository: str,
    artifact_id: str,
    token: str,
    *,
    working_directory: Path,
) -> tuple[Path, Path, BundleIdentity, tuple[int, int]]:
    """Download the immutable Actions coordinate without forwarding its token."""

    staging, staging_identity = _owned_staging_directory(
        working_directory, prefix=".authenticated-fuzz-download-"
    )
    outer = staging / "artifact.zip"
    bundle = staging / BUNDLE_NAME
    try:
        downloaded = artifact_transport.download_artifact(
            repository,
            artifact_id,
            token,
            MAX_BUNDLE_BYTES + MAX_OUTER_OVERHEAD,
            outer,
        )
        if downloaded != outer:
            raise ValueError("Actions artifact downloader returned an unexpected path")
        identity = extract_actions_bundle(outer, bundle)
        return outer, bundle, identity, staging_identity
    except BaseException:
        _remove_owned_tree(staging, staging_identity)
        raise


def qualification_document(
    *,
    source_commit: str,
    source_manifest_sha256: str,
    artifact_id: str,
    reviewed_by: str,
    inspection: BundleInspection,
) -> dict[str, Any]:
    """Populate every variable field in the reserved schema-v1 contract."""

    document = copy.deepcopy(contract.PENDING_QUALIFICATION)
    document["cargo_cache"]["normalized_tree"] = {
        "bytes": inspection.cargo_cache.bytes,
        "files": inspection.cargo_cache.files,
        "records": inspection.cargo_cache.records,
        "sha256": inspection.cargo_cache.sha256,
    }
    document["cargo_fuzz"]["bytes"] = inspection.cargo_fuzz.bytes
    document["cargo_fuzz"]["sha256"] = inspection.cargo_fuzz.sha256
    for family, lock in inspection.locks.items():
        document["fuzz_workspaces"][family]["lock"]["bytes"] = len(lock.payload)
        document["fuzz_workspaces"][family]["lock"]["sha256"] = lock.sha256
    document["input_bundle"].update(
        {
            "artifact_id": artifact_id,
            "bytes": inspection.identity.bytes,
            "sha256": inspection.identity.sha256,
        }
    )
    document["nightly_toolchain"]["tree"] = {
        "bytes": inspection.toolchain.bytes,
        "files": inspection.toolchain.files,
        "records": inspection.toolchain.records,
        "sha256": inspection.toolchain.sha256,
    }
    for name, source in inspection.embedded_tools.items():
        document["nightly_toolchain"][name]["bytes"] = source.bytes
        document["nightly_toolchain"][name]["sha256"] = source.sha256
    document["qualification"] = "qualified"
    document["reason"] = None
    document["required_source_commit"] = source_commit
    document["reviewed_by"] = reviewed_by
    document["rustup"]["bytes"] = inspection.rustup.bytes
    document["rustup"]["sha256"] = inspection.rustup.sha256
    document["workspace_source_manifest_sha256"] = source_manifest_sha256
    validate_candidate_document(document)
    return document


def _positive_integer(
    value: Any, *, label: str, maximum: int
) -> int:
    if type(value) is not int or not 0 < value <= maximum:
        raise ValueError(f"{label} must be a positive bounded integer")
    return value


def _sha256(value: Any, *, label: str) -> str:
    if not isinstance(value, str) or SHA256.fullmatch(value) is None:
        raise ValueError(f"{label} must be a lowercase SHA-256")
    return value


def validate_candidate_document(document: dict[str, Any]) -> dict[str, Any]:
    """Require a schema-closed, fully populated qualified candidate."""

    if not isinstance(document, dict) or set(document) != set(
        contract.PENDING_QUALIFICATION
    ):
        raise ValueError("fuzz qualification has ambiguous top-level fields")
    expected = copy.deepcopy(contract.PENDING_QUALIFICATION)
    if (
        document.get("qualification") != "qualified"
        or document.get("reason") is not None
    ):
        raise ValueError("fuzz candidate must be qualified with a null reason")
    commit = document.get("required_source_commit")
    reviewer = document.get("reviewed_by")
    source_manifest = document.get("workspace_source_manifest_sha256")
    if not isinstance(commit, str) or COMMIT.fullmatch(commit) is None:
        raise ValueError("fuzz candidate source commit is invalid")
    if not isinstance(reviewer, str) or REVIEW_VALUE.fullmatch(reviewer) is None:
        raise ValueError("fuzz candidate reviewer is invalid")
    _sha256(source_manifest, label="workspace source manifest")
    expected.update(
        {
            "qualification": "qualified",
            "reason": None,
            "required_source_commit": commit,
            "reviewed_by": reviewer,
            "workspace_source_manifest_sha256": source_manifest,
        }
    )

    bundle = document.get("input_bundle")
    if not isinstance(bundle, dict) or set(bundle) != {
        "artifact_id",
        "bytes",
        "format",
        "sha256",
    }:
        raise ValueError("fuzz candidate bundle identity is ambiguous")
    artifact_id = bundle.get("artifact_id")
    if (
        not isinstance(artifact_id, str)
        or ARTIFACT_ID.fullmatch(artifact_id) is None
        or int(artifact_id) > MAX_ARTIFACT_ID
    ):
        raise ValueError("fuzz candidate artifact ID is invalid")
    bundle_bytes = _positive_integer(
        bundle.get("bytes"), label="input bundle bytes", maximum=MAX_BUNDLE_BYTES
    )
    bundle_sha256 = _sha256(bundle.get("sha256"), label="input bundle")
    expected["input_bundle"].update(
        {
            "artifact_id": artifact_id,
            "bytes": bundle_bytes,
            "sha256": bundle_sha256,
        }
    )

    cache = document.get("cargo_cache")
    if not isinstance(cache, dict) or set(cache) != {"normalized_tree"}:
        raise ValueError("fuzz candidate Cargo cache identity is ambiguous")
    cache_tree = cache.get("normalized_tree")
    if not isinstance(cache_tree, dict) or set(cache_tree) != {
        "bytes",
        "files",
        "records",
        "sha256",
    }:
        raise ValueError("fuzz candidate Cargo cache tree is ambiguous")
    cache_bytes = _positive_integer(
        cache_tree.get("bytes"), label="Cargo cache bytes", maximum=MAX_TREE_BYTES
    )
    cache_files = _positive_integer(
        cache_tree.get("files"), label="Cargo cache files", maximum=MAX_CACHE_RECORDS
    )
    cache_records = _positive_integer(
        cache_tree.get("records"),
        label="Cargo cache records",
        maximum=MAX_CACHE_RECORDS,
    )
    if cache_records < cache_files + 2:
        raise ValueError("fuzz candidate Cargo cache tree counts are inconsistent")
    expected["cargo_cache"]["normalized_tree"] = {
        "bytes": cache_bytes,
        "files": cache_files,
        "records": cache_records,
        "sha256": _sha256(cache_tree.get("sha256"), label="Cargo cache tree"),
    }

    toolchain = document.get("nightly_toolchain")
    if not isinstance(toolchain, dict) or set(toolchain) != {
        "cargo",
        "name",
        "rustc",
        "rustdoc",
        "tree",
    }:
        raise ValueError("fuzz candidate nightly toolchain is ambiguous")
    tree = toolchain.get("tree")
    if not isinstance(tree, dict) or set(tree) != {
        "bytes",
        "files",
        "records",
        "sha256",
    }:
        raise ValueError("fuzz candidate toolchain tree is ambiguous")
    tree_bytes = _positive_integer(
        tree.get("bytes"), label="toolchain bytes", maximum=MAX_TREE_BYTES
    )
    tree_files = _positive_integer(
        tree.get("files"),
        label="toolchain files",
        maximum=MAX_TOOLCHAIN_RECORDS,
    )
    tree_records = _positive_integer(
        tree.get("records"),
        label="toolchain records",
        maximum=MAX_TOOLCHAIN_RECORDS,
    )
    if tree_records < tree_files:
        raise ValueError("fuzz candidate toolchain tree counts are inconsistent")
    expected["nightly_toolchain"]["tree"] = {
        "bytes": tree_bytes,
        "files": tree_files,
        "records": tree_records,
        "sha256": _sha256(tree.get("sha256"), label="toolchain tree"),
    }

    variable_files = (
        ("cargo_fuzz", document.get("cargo_fuzz"), expected["cargo_fuzz"]),
        ("rustup", document.get("rustup"), expected["rustup"]),
        *(
            (
                f"nightly {name}",
                toolchain.get(name),
                expected["nightly_toolchain"][name],
            )
            for name in ("cargo", "rustc", "rustdoc")
        ),
    )
    variable_sizes: dict[str, int] = {}
    for label, observed, target in variable_files:
        if not isinstance(observed, dict) or set(observed) != set(target):
            raise ValueError(f"fuzz candidate {label} identity is ambiguous")
        size = _positive_integer(
            observed.get("bytes"), label=f"{label} bytes", maximum=MAX_MEMBER_BYTES
        )
        variable_sizes[label] = size
        target["bytes"] = size
        target["sha256"] = _sha256(
            observed.get("sha256"), label=f"{label} file"
        )
    embedded_bytes = sum(
        variable_sizes[f"nightly {name}"] for name in EMBEDDED_TOOL_PATHS
    )
    if (
        tree_files < len(EMBEDDED_TOOL_PATHS)
        or tree_records < tree_files + 1
        or tree_bytes < embedded_bytes
    ):
        raise ValueError("fuzz candidate toolchain tree counts are inconsistent")

    workspaces = document.get("fuzz_workspaces")
    if not isinstance(workspaces, dict) or set(workspaces) != {"ivm", "norito"}:
        raise ValueError("fuzz candidate workspace identities are ambiguous")
    lock_bytes = 0
    for family in ("ivm", "norito"):
        observed_workspace = workspaces.get(family)
        target_workspace = expected["fuzz_workspaces"][family]
        if not isinstance(observed_workspace, dict) or set(observed_workspace) != {
            "lock",
            "manifest",
        }:
            raise ValueError(f"fuzz candidate {family} workspace is ambiguous")
        observed_lock = observed_workspace.get("lock")
        target_lock = target_workspace["lock"]
        if not isinstance(observed_lock, dict) or set(observed_lock) != set(
            target_lock
        ):
            raise ValueError(f"fuzz candidate {family} lock is ambiguous")
        size = _positive_integer(
            observed_lock.get("bytes"),
            label=f"{family} lock bytes",
            maximum=corridor.MAX_LOCK_BYTES,
        )
        lock_bytes += size
        target_lock["bytes"] = size
        target_lock["sha256"] = _sha256(
            observed_lock.get("sha256"), label=f"{family} lock"
        )

    minimum_payload = (
        cache_bytes
        + tree_bytes
        + variable_sizes["cargo_fuzz"]
        + variable_sizes["rustup"]
        + lock_bytes
    )
    if bundle_bytes < minimum_payload:
        raise ValueError("fuzz candidate bundle byte count is inconsistent")

    if not contract._json_equal(document, expected):
        raise ValueError("fuzz candidate differs from the reserved schema contract")
    return document


def load_candidate(path: Path) -> dict[str, Any]:
    """Strictly load one stable qualified candidate from disk."""

    payload = contract._read_regular(path, contract.MAX_QUALIFICATION_BYTES)
    return validate_candidate_document(contract._strict_json(payload, path))


def _canonical_output(path: Path, *, required_name: str | None = None) -> Path:
    return cargo_inputs._canonical_output(
        path, label="--out", required_name=required_name
    )


def _owned_staging_directory(parent: Path, *, prefix: str) -> tuple[Path, tuple[int, int]]:
    """Create one invocation-private directory beside the eventual output."""

    canonical_parent = _canonical_directory(parent, label="output parent")
    root = Path(tempfile.mkdtemp(prefix=prefix, dir=canonical_parent)).resolve(
        strict=True
    )
    metadata = root.lstat()
    if root.is_symlink() or not stat.S_ISDIR(metadata.st_mode):
        raise ValueError("failed to create a private qualifier staging directory")
    root.chmod(0o700)
    return root, (metadata.st_dev, metadata.st_ino)


def _unlink_owned_file(path: Path, expected_identity: tuple[int, int]) -> None:
    """Unlink an output only while its name still resolves to the owned inode."""

    try:
        metadata = path.lstat()
    except FileNotFoundError:
        return
    if (
        stat.S_ISREG(metadata.st_mode)
        and (metadata.st_dev, metadata.st_ino) == expected_identity
    ):
        path.unlink()


def _publish_verified(
    temporary: Path,
    output: Path,
    *,
    expected_bytes: int,
    expected_sha256: str,
    maximum: int,
    validator: Callable[[Path], None],
) -> tuple[int, int]:
    """Publish exactly the held, revalidated inode and roll it back on failure."""

    flags = os.O_RDONLY | getattr(os, "O_BINARY", 0)
    flags |= getattr(os, "O_CLOEXEC", 0) | getattr(os, "O_NOFOLLOW", 0)
    descriptor = os.open(temporary, flags)
    before = os.fstat(descriptor)
    owned_identity = (before.st_dev, before.st_ino)
    rollback_identity = owned_identity
    try:
        if (
            not stat.S_ISREG(before.st_mode)
            or before.st_nlink != 1
            or before.st_size != expected_bytes
            or not 0 < expected_bytes <= maximum
        ):
            raise ValueError("validated qualifier output changed before publication")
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
                raise ValueError("qualifier output exceeds its publication limit")
            digest.update(chunk)
        after_read = os.fstat(descriptor)
        if (
            tuple(
                int(getattr(before, field))
                for field in corridor.STABLE_STAT_FIELDS
            )
            != tuple(
                int(getattr(after_read, field))
                for field in corridor.STABLE_STAT_FIELDS
            )
            or cargo_inputs._path_identity(temporary)
            != tuple(
                int(getattr(before, field))
                for field in corridor.STABLE_STAT_FIELDS
            )
            or observed != expected_bytes
            or digest.hexdigest() != expected_sha256
        ):
            raise ValueError("validated qualifier output changed before publication")
        validator(temporary)
        if cargo_inputs._path_identity(temporary) != tuple(
            int(getattr(before, field)) for field in corridor.STABLE_STAT_FIELDS
        ):
            raise ValueError("validated qualifier output path changed before publication")
        try:
            cargo_inputs._publish_one(temporary, output)
            published = output.lstat()
            rollback_identity = (published.st_dev, published.st_ino)
            held = os.fstat(descriptor)
            if (
                not stat.S_ISREG(published.st_mode)
                or (published.st_dev, published.st_ino) != owned_identity
                or (held.st_dev, held.st_ino) != owned_identity
                or published.st_mode != held.st_mode
                or published.st_nlink != 1
                or published.st_size != expected_bytes
            ):
                raise ValueError("published qualifier output has the wrong inode")
            size, sha256 = corridor.hash_stable_file(
                output,
                label="published qualifier output",
                max_bytes=maximum,
                require_single_link=True,
            )
            if size != expected_bytes or sha256 != expected_sha256:
                raise ValueError("published qualifier output bytes changed")
            validator(output)
            named = output.lstat()
            if (named.st_dev, named.st_ino) != owned_identity:
                raise ValueError("published qualifier output path changed identity")
        except BaseException:
            _unlink_owned_file(output, rollback_identity)
            raise
    finally:
        os.close(descriptor)
    return owned_identity


def run(argv: Sequence[str] | None = None) -> int:
    """Execute one manifest, bundle, or downloaded-artifact qualification pass."""

    args = parse_args(argv)
    if args.operation == "manifest":
        document = source_manifest_document(args.root, args.source_commit)
        sys.stdout.write(
            corridor.canonical_json_bytes(document).decode("utf-8") + "\n"
        )
        return 0

    if args.operation == "bundle":
        output = _canonical_output(args.out, required_name=BUNDLE_NAME)
        locks = {
            "norito": _lock_source(
                args.norito_cargo_lock, label="--norito-cargo-lock"
            ),
            "ivm": _lock_source(args.ivm_cargo_lock, label="--ivm-cargo-lock"),
        }
        cache_root = cargo_inputs._cache_root(args.cargo_home)
        toolchain_root = _toolchain_root(args.rustup_toolchain)
        rustup = _file_source(
            args.rustup, label="--rustup", require_executable=True
        )
        cargo_fuzz = _file_source(
            args.cargo_fuzz, label="--cargo-fuzz", require_executable=True
        )
        staging, staging_identity = _owned_staging_directory(
            output.parent, prefix=".authenticated-fuzz-build-"
        )
        temporary = staging / output.name
        inspection: BundleInspection | None = None
        published_identity: tuple[int, int] | None = None
        try:
            identity, expected_cache, expected_toolchain = build_bundle(
                temporary,
                locks=locks,
                cache_root=cache_root,
                toolchain_root=toolchain_root,
                cargo_fuzz=cargo_fuzz,
                rustup=rustup,
            )
            inspection = inspect_bundle(temporary, working_directory=staging)
            if (
                inspection.identity != identity
                or inspection.cargo_cache != expected_cache
                or inspection.toolchain != expected_toolchain
            ):
                raise ValueError("generated fuzz input bundle failed self-verification")
            _assert_inspection_unchanged(inspection)

            def validate_published_bundle(candidate: Path) -> None:
                observed = _bundle_identity(candidate)
                if (observed.bytes, observed.sha256) != (
                    identity.bytes,
                    identity.sha256,
                ):
                    raise ValueError(
                        "published fuzz input bundle identity is invalid"
                    )

            published_identity = _publish_verified(
                temporary,
                output,
                expected_bytes=identity.bytes,
                expected_sha256=identity.sha256,
                maximum=MAX_BUNDLE_BYTES,
                validator=validate_published_bundle,
            )
        finally:
            try:
                if inspection is not None:
                    cleanup_inspection(inspection)
                _remove_owned_tree(staging, staging_identity)
            except BaseException:
                if published_identity is not None:
                    _unlink_owned_file(output, published_identity)
                raise
        return 0

    assert args.operation == "qualify"
    output = _canonical_output(args.out)
    token = os.environ.get("IROHA_CI_ARTIFACT_TOKEN")
    if not token or "\r" in token or "\n" in token:
        raise ValueError(
            "IROHA_CI_ARTIFACT_TOKEN is required only while authenticating the upload"
        )
    try:
        (
            outer,
            downloaded_bundle,
            downloaded_identity,
            staging_identity,
        ) = download_actions_bundle(
            args.repository,
            args.artifact_id,
            token,
            working_directory=output.parent,
        )
    finally:
        if os.environ.get("IROHA_CI_ARTIFACT_TOKEN") == token:
            os.environ.pop("IROHA_CI_ARTIFACT_TOKEN", None)
        token = ""
    inspection: BundleInspection | None = None
    staging = outer.parent
    temporary = staging / output.name
    published_identity: tuple[int, int] | None = None
    try:
        inspection = inspect_bundle(
            downloaded_bundle, working_directory=staging
        )
        if inspection.identity != downloaded_identity:
            raise ValueError("downloaded fuzz bundle identity changed")
        document = qualification_document(
            source_commit=args.source_commit,
            source_manifest_sha256=args.workspace_source_manifest_sha256,
            artifact_id=args.artifact_id,
            reviewed_by=args.reviewed_by,
            inspection=inspection,
        )
        cargo_inputs._write_json_exclusive(temporary, document)
        if load_candidate(temporary) != document:
            raise ValueError("temporary fuzz candidate differs from reviewed values")
        candidate_bytes, candidate_sha256 = corridor.hash_stable_file(
            temporary,
            label="temporary fuzz candidate",
            max_bytes=contract.MAX_QUALIFICATION_BYTES,
            require_single_link=True,
        )
        _assert_inspection_unchanged(inspection)

        def validate_published_candidate(candidate: Path) -> None:
            if load_candidate(candidate) != document:
                raise ValueError(
                    "published fuzz candidate differs from reviewed values"
                )

        published_identity = _publish_verified(
            temporary,
            output,
            expected_bytes=candidate_bytes,
            expected_sha256=candidate_sha256,
            maximum=contract.MAX_QUALIFICATION_BYTES,
            validator=validate_published_candidate,
        )
    finally:
        try:
            if inspection is not None:
                cleanup_inspection(inspection)
            _remove_owned_tree(staging, staging_identity)
        except BaseException:
            if published_identity is not None:
                _unlink_owned_file(output, published_identity)
            raise
    return 0


def main(argv: Sequence[str] | None = None) -> int:
    try:
        return run(argv)
    except (OSError, ValueError, zipfile.BadZipFile) as error:
        print(f"qualify_authenticated_fuzz_inputs: {error}", file=sys.stderr)
        return 2


if __name__ == "__main__":
    raise SystemExit(main())
