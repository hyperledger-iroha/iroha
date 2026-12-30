#!/usr/bin/env python3
"""Verify that the privacy SDK imports authenticated private wheels.

The wheel is read, sealed, and structurally validated before any
``iroha_python`` or ``iroha_native`` module is imported.  Installed destinations are derived from
the validated wheel members and the private environment's site-packages
directories; module-controlled ``__file__`` attributes are never used to
discover trusted files.
"""

from __future__ import annotations

import base64
import csv
import hashlib
import importlib.machinery
import importlib.metadata
import importlib.util
import io
import json
import os
import re
import site
import stat
import struct
import subprocess
import sys
import sysconfig
import tempfile
import unicodedata
import zipfile
import zipimport
from dataclasses import dataclass, fields
from pathlib import Path, PurePosixPath, PureWindowsPath
from typing import Iterable, NoReturn, Sequence


@dataclass(frozen=True)
class WheelOwner:
    """One fixed first-release distribution and its permitted extension owner."""

    package: str
    distribution: str
    native: bool

    @property
    def initializer(self) -> str:
        """Return the only permitted top-level package initializer."""
        return f"{self.package}/__init__.py"


NATIVE_OWNER = WheelOwner("iroha_native", "iroha-native", True)
SDK_OWNER = WheelOwner("iroha_python", "iroha-python", False)
NORITO_OWNER = WheelOwner("norito", "iroha-norito", False)
TORII_OWNER = WheelOwner("iroha_torii_client", "iroha-torii-client", False)
DEPENDENCY_OWNERS = (NORITO_OWNER, TORII_OWNER)
WHEEL_OWNERS = (NATIVE_OWNER, SDK_OWNER, *DEPENDENCY_OWNERS)
NORITO_ENTRY = "norito-dump = norito.cli:main"
PACKAGE_NAME = NATIVE_OWNER.package
NATIVE_MODULE_NAME = "iroha_native._crypto"
NATIVE_STEM = "_crypto"
NATIVE_FILE_ENDINGS = (".so", ".dylib", ".pyd")
DIST_INFO_SUFFIX = ".dist-info"
DIST_INFO_REQUIRED_FILES = ("METADATA", "WHEEL", "RECORD")
PIP_GENERATED_DIST_INFO_FILES = ("INSTALLER", "REQUESTED", "direct_url.json")

MAX_WHEEL_BYTES = 512 * 1024 * 1024
MAX_ARCHIVE_MEMBERS = 4_096
MAX_MEMBER_NAME_BYTES = 4_096
MAX_PATH_COMPONENTS = 64
MAX_MEMBER_BYTES = 256 * 1024 * 1024
MAX_TOTAL_UNCOMPRESSED_BYTES = 512 * 1024 * 1024
MAX_COMPRESSION_RATIO = 200
READ_CHUNK_BYTES = 1024 * 1024
ALLOWED_COMPRESSION = frozenset((zipfile.ZIP_STORED, zipfile.ZIP_DEFLATED))
_SHA256_RE = re.compile(r"[0-9a-f]{64}\Z")
_EOCD = struct.Struct("<4s4H2LH")
_CENTRAL_DIRECTORY_HEADER = struct.Struct("<4s6H3L5H2L")
_LOCAL_FILE_HEADER = struct.Struct("<4s5H3L2H")
_DATA_DESCRIPTOR = struct.Struct("<4s3L")
_DATA_DESCRIPTOR_WITHOUT_SIGNATURE = struct.Struct("<3L")


class VerificationError(RuntimeError):
    """The installed privacy wheel does not satisfy the release gate."""


def _fail(message: str) -> NoReturn:
    raise VerificationError(message)


@dataclass(frozen=True)
class FileSeal:
    """Stable identity, metadata, and SHA-256 for one regular file."""

    sha256: str
    device: int
    inode: int
    size: int
    mtime_ns: int
    ctime_ns: int
    mode: int

    @classmethod
    def parse(cls, value: str) -> "FileSeal":
        """Parse the seal emitted by ``privacy_python_sdk_file_seal``."""

        fields = value.split(":")
        if len(fields) != 7 or _SHA256_RE.fullmatch(fields[0]) is None:
            _fail("expected wheel seal has an invalid format")
        try:
            numeric = tuple(int(field, 10) for field in fields[1:6])
            mode = int(fields[6], 8)
        except ValueError:
            _fail("expected wheel seal has an invalid numeric field")
        if any(number < 0 for number in numeric):
            _fail("expected wheel seal has a negative numeric field")
        if mode < 0 or mode > 0o7777:
            _fail("expected wheel seal has an invalid file mode")
        parsed = cls(fields[0], *numeric, mode)
        if parsed.render() != value:
            _fail("expected wheel seal is not canonically encoded")
        return parsed

    @classmethod
    def from_stat(cls, digest: str, metadata: os.stat_result) -> "FileSeal":
        """Create a seal from a digest and an open descriptor's metadata."""

        return cls(
            digest,
            metadata.st_dev,
            metadata.st_ino,
            metadata.st_size,
            metadata.st_mtime_ns,
            metadata.st_ctime_ns,
            stat.S_IMODE(metadata.st_mode),
        )

    def render(self) -> str:
        """Return the shell helper's canonical seal representation."""

        return ":".join(
            (
                self.sha256,
                str(self.device),
                str(self.inode),
                str(self.size),
                str(self.mtime_ns),
                str(self.ctime_ns),
                oct(self.mode),
            )
        )


@dataclass(frozen=True)
class WheelMember:
    """One authenticated regular-file member from the private wheel."""

    name: str
    sha256: str
    size: int


@dataclass(frozen=True)
class WheelArchive:
    """Validated captured wheel layout; no file, installation or execution authority.

    The caller owns and authenticates the original captured bytes. This immutable
    description grants no path/seal authority and never imports package code.
    """

    owner: WheelOwner
    package_member: str
    native_member: str | None
    dist_info_root: str
    metadata_version: str
    package_members: tuple[WheelMember, ...]
    package_directories: tuple[str, ...]
    dist_info_members: tuple[WheelMember, ...]
    dist_info_directories: tuple[str, ...]


@dataclass(frozen=True)
class WheelPreflight(WheelArchive):
    """The parsed wheel layout with its authenticated original file identity."""

    path: Path
    seal: FileSeal


@dataclass(frozen=True)
class InstalledLayout:
    """Trusted installed destinations derived from a validated wheel."""

    site_root: Path
    package_root: Path
    package_path: Path
    native_path: Path | None
    dist_info_root: Path
    owner: WheelOwner


@dataclass(frozen=True)
class StableFile:
    """A stable read of an installed regular file."""

    path: Path
    seal: FileSeal


@dataclass(frozen=True)
class InstalledWheelContent:
    """Verified installed bytes only; no live file, seal or execution authority."""

    owner: WheelOwner
    source_uri: str
    wheel_sha256: str
    files: tuple[WheelMember, ...]
    package: WheelMember
    native: WheelMember | None


@dataclass(frozen=True)
class InstalledFileSet:
    """Stable seals for every installed wheel-owned or modeled file."""

    files: tuple[StableFile, ...]
    package: StableFile
    native: StableFile | None
    content: InstalledWheelContent


@dataclass(frozen=True)
class AuthenticatedDependencyRoot:
    """One explicit repository source root used only for package dependencies."""

    path: Path
    module_name: str
    initializer_path: Path
    initializer_seal: FileSeal
    tree_state: tuple[str, ...]


def _stable_stat_tuple(metadata: os.stat_result) -> tuple[int, ...]:
    return (
        metadata.st_dev,
        metadata.st_ino,
        metadata.st_mode,
        metadata.st_nlink,
        metadata.st_size,
        metadata.st_mtime_ns,
        metadata.st_ctime_ns,
    )


def _canonical_directory(path: Path, label: str) -> Path:
    if not path.is_absolute() or Path(os.path.abspath(path)) != path:
        _fail(f"{label} must be an absolute normalized path")
    try:
        resolved = path.resolve(strict=True)
    except OSError as error:
        _fail(f"{label} is unavailable: {error}")
    if resolved != path or path.is_symlink() or not resolved.is_dir():
        _fail(f"{label} must be a canonical real directory")
    return resolved


def _open_regular_reader(path: Path, flags: int) -> int:
    """Open raw input while allowing an original Windows mover to remain retained.

    Sharing deletion grants no deletion authority. The native delivery owner keeps
    its exclusive original handle; this reader still verifies before/after metadata
    and the named identity. Reparse points are opened themselves and then refused.
    """
    if os.name != "nt":
        return os.open(path, flags)

    import ctypes
    from ctypes import wintypes
    import msvcrt

    kernel = ctypes.WinDLL("kernel32", use_last_error=True)
    create = kernel.CreateFileW
    create.argtypes = (wintypes.LPCWSTR, wintypes.DWORD, wintypes.DWORD,
                       ctypes.c_void_p, wintypes.DWORD, wintypes.DWORD, wintypes.HANDLE)
    create.restype = wintypes.HANDLE
    close = kernel.CloseHandle
    close.argtypes = (wintypes.HANDLE,)
    close.restype = wintypes.BOOL
    information = kernel.GetFileInformationByHandleEx
    information.argtypes = (wintypes.HANDLE, ctypes.c_int, ctypes.c_void_p, wintypes.DWORD)
    information.restype = wintypes.BOOL

    class AttributeTag(ctypes.Structure):
        _fields_ = [("attributes", wintypes.DWORD), ("reparse_tag", wintypes.DWORD)]

    # GENERIC_READ, SHARE_READ|WRITE|DELETE, OPEN_EXISTING, OPEN_REPARSE_POINT.
    handle = create(str(path), 0x80000000, 0x7, None, 3, 0x00200000, None)
    if handle == ctypes.c_void_p(-1).value:
        raise ctypes.WinError(ctypes.get_last_error())
    try:
        tag = AttributeTag()
        if not information(handle, 9, ctypes.byref(tag), ctypes.sizeof(tag)):
            raise ctypes.WinError(ctypes.get_last_error())
        if tag.attributes & 0x400:  # FILE_ATTRIBUTE_REPARSE_POINT.
            raise OSError("native input must not be a reparse point")
        descriptor = msvcrt.open_osfhandle(handle, os.O_RDONLY | os.O_BINARY | os.O_NOINHERIT)
        handle = None  # The CRT descriptor now owns this exact native handle.
        return descriptor
    finally:
        if handle is not None:
            close(handle)


def _read_stable_regular_file(
    path: Path,
    *,
    label: str,
    max_bytes: int,
    expected_seal: FileSeal | None = None,
    allow_empty: bool = False,
) -> tuple[bytes, FileSeal]:
    """Read and seal a canonical, singly linked regular file."""

    if not path.is_absolute() or Path(os.path.abspath(path)) != path:
        _fail(f"{label} must have an absolute normalized path")
    if path.is_symlink():
        _fail(f"{label} must not be a symbolic link")
    try:
        canonical_path = path.resolve(strict=True)
    except OSError as error:
        _fail(f"{label} is unavailable: {error}")
    if canonical_path != path:
        _fail(f"{label} must have no symbolic-link path components")

    flags = (os.O_RDONLY | getattr(os, "O_CLOEXEC", 0) | getattr(os, "O_NOFOLLOW", 0)
             | getattr(os, "O_BINARY", 0))
    try:
        descriptor = _open_regular_reader(canonical_path, flags)
    except OSError as error:
        _fail(f"unable to open {label}: {error}")
    try:
        before = os.fstat(descriptor)
        if not stat.S_ISREG(before.st_mode) or before.st_nlink != 1:
            _fail(f"{label} must be a singly linked regular file")
        if (
            (before.st_size == 0 and not allow_empty)
            or before.st_size < 0
            or before.st_size > max_bytes
        ):
            _fail(f"{label} violates its {max_bytes}-byte size bound")

        digest = hashlib.sha256()
        chunks: list[bytes] = []
        observed = 0
        while chunk := os.read(descriptor, READ_CHUNK_BYTES):
            observed += len(chunk)
            if observed > max_bytes:
                _fail(f"{label} exceeds its {max_bytes}-byte size bound")
            digest.update(chunk)
            chunks.append(chunk)
        after = os.fstat(descriptor)
    finally:
        os.close(descriptor)

    try:
        path_state = os.stat(canonical_path, follow_symlinks=False)
    except OSError as error:
        _fail(f"{label} became unavailable after it was read: {error}")
    if (
        _stable_stat_tuple(before) != _stable_stat_tuple(after)
        or observed != before.st_size
        or (path_state.st_dev, path_state.st_ino) != (before.st_dev, before.st_ino)
    ):
        _fail(f"{label} changed while it was sealed")

    observed_seal = FileSeal.from_stat(digest.hexdigest(), before)
    if expected_seal is not None and observed_seal != expected_seal:
        _fail(f"{label} does not match the expected shell-provided seal")
    return b"".join(chunks), observed_seal


def assert_expected_file_seal(
    path: Path, expected_seal: FileSeal, *, label: str, max_bytes: int
) -> None:
    """Require a file to retain an earlier authenticated seal."""

    _read_stable_regular_file(
        path,
        label=label,
        max_bytes=max_bytes,
        expected_seal=expected_seal,
    )


def _canonical_zip_member_name(info: zipfile.ZipInfo) -> str:
    """Validate one archive name and return its canonical POSIX spelling."""

    original = info.orig_filename
    name = info.filename
    if "\\" in original:
        _fail(f"wheel member is not a POSIX path: {original!r}")
    if original != name or "\x00" in original:
        _fail("wheel member name contains a NUL alias")
    if not name:
        _fail("wheel contains an empty member name")
    if any(ord(character) < 0x20 or ord(character) == 0x7F for character in name):
        _fail(f"wheel member contains a control character: {name!r}")
    try:
        encoded_name = name.encode("utf-8", errors="strict")
    except UnicodeError:
        _fail(f"wheel member is not valid UTF-8 text: {name!r}")
    if len(encoded_name) > MAX_MEMBER_NAME_BYTES:
        _fail("wheel member name exceeds the path-length bound")
    if unicodedata.normalize("NFC", name) != name:
        _fail(f"wheel member name is not NFC-normalized: {name!r}")

    is_directory = name.endswith("/")
    path_text = name[:-1] if is_directory else name
    if not path_text or path_text.startswith("/"):
        _fail(f"wheel member must be a relative POSIX path: {name!r}")
    if PureWindowsPath(path_text).drive:
        _fail(f"wheel member must not contain a drive path: {name!r}")
    components = path_text.split("/")
    if len(components) > MAX_PATH_COMPONENTS:
        _fail("wheel member exceeds the path-depth bound")
    if any(component in ("", ".", "..") for component in components):
        _fail(f"wheel member contains a dot or empty path alias: {name!r}")
    if any(
        ":" in component or component.endswith((".", " ")) for component in components
    ):
        _fail(f"wheel member contains a platform path alias: {name!r}")

    pure_path = PurePosixPath(path_text)
    if pure_path.is_absolute() or pure_path.as_posix() != path_text:
        _fail(f"wheel member path is not canonical: {name!r}")
    canonical = path_text + ("/" if is_directory else "")
    if canonical != name or info.is_dir() != is_directory:
        _fail(f"wheel member directory spelling is not canonical: {name!r}")
    return canonical


def _assert_safe_zip_mode(info: zipfile.ZipInfo, name: str) -> None:
    """Reject symlinks, devices, sockets, and file/directory mode mismatches."""

    unix_mode = (info.external_attr >> 16) & 0xFFFF
    file_type = stat.S_IFMT(unix_mode)
    expected_type = stat.S_IFDIR if info.is_dir() else stat.S_IFREG
    if file_type not in (0, expected_type):
        _fail(f"wheel member has a symbolic-link or special-file mode: {name!r}")
    dos_directory = bool(info.external_attr & 0x10)
    if dos_directory != info.is_dir() and info.create_system != 3:
        _fail(f"wheel member has inconsistent directory attributes: {name!r}")
    if info.is_dir() and (info.file_size != 0 or info.compress_size != 0):
        _fail(f"wheel directory member contains data: {name!r}")


def _member_is_native_like(name: str) -> bool:
    if name.endswith("/"):
        return False
    basename = PurePosixPath(name).name
    return basename.casefold().endswith(NATIVE_FILE_ENDINGS)


def _stream_member_digest(wheel: zipfile.ZipFile, info: zipfile.ZipInfo) -> str:
    digest = hashlib.sha256()
    observed = 0
    with wheel.open(info, "r") as source:
        while chunk := source.read(READ_CHUNK_BYTES):
            observed += len(chunk)
            if observed > info.file_size or observed > MAX_MEMBER_BYTES:
                _fail(f"wheel member exceeded its declared bound: {info.filename!r}")
            digest.update(chunk)
    if observed != info.file_size:
        _fail(f"wheel member size changed while read: {info.filename!r}")
    return digest.hexdigest()


def _read_member_bytes(
    wheel: zipfile.ZipFile, info: zipfile.ZipInfo, *, label: str
) -> bytes:
    """Read one already-bounded archive member exactly."""

    chunks: list[bytes] = []
    observed = 0
    with wheel.open(info, "r") as source:
        while chunk := source.read(READ_CHUNK_BYTES):
            observed += len(chunk)
            if observed > info.file_size or observed > MAX_MEMBER_BYTES:
                _fail(f"{label} exceeded its declared bound")
            chunks.append(chunk)
    if observed != info.file_size:
        _fail(f"{label} size changed while read")
    return b"".join(chunks)


def _record_hash(digest: str) -> str:
    encoded = base64.urlsafe_b64encode(bytes.fromhex(digest)).rstrip(b"=")
    return f"sha256={encoded.decode('ascii')}"


def _assert_record_payload(
    payload: bytes,
    *,
    expected_files: dict[str, tuple[str, int]],
    record_name: str,
    label: str,
) -> None:
    """Require exact, canonical SHA-256 RECORD coverage."""

    try:
        text = payload.decode("utf-8", errors="strict")
        rows = tuple(csv.reader(io.StringIO(text, newline=""), strict=True))
    except (UnicodeError, csv.Error) as error:
        _fail(f"{label} is not strict UTF-8 CSV: {error}")
    if not rows:
        _fail(f"{label} must not be empty")

    observed: set[str] = set()
    expected_names = set(expected_files)
    expected_names.add(record_name)
    for row in rows:
        if len(row) != 3:
            _fail(f"{label} row must contain exactly three columns")
        name, hash_field, size_field = row
        if name in observed:
            _fail(f"{label} contains a duplicate member row")
        if name not in expected_names:
            _fail(f"{label} contains an unexpected member row: {name!r}")
        observed.add(name)
        if name == record_name:
            if hash_field or size_field:
                _fail(f"{label} must leave its own hash and size empty")
            continue
        digest, size = expected_files[name]
        if hash_field != _record_hash(digest) or size_field != str(size):
            _fail(f"{label} hash or size does not match {name!r}")
    if observed != expected_names:
        _fail(f"{label} does not cover every installed file exactly once")


def _metadata_identity(payload: bytes, owner: WheelOwner) -> tuple[str, str]:
    """Extract one exact distribution name/version pair from METADATA."""

    try:
        text = payload.decode("utf-8", errors="strict")
    except UnicodeError as error:
        _fail(f"wheel METADATA is not strict UTF-8: {error}")
    names: list[str] = []
    versions: list[str] = []
    for line in text.splitlines():
        if not line:
            break
        if line.startswith((" ", "\t")):
            continue
        key, separator, value = line.partition(":")
        if not separator:
            _fail("wheel METADATA contains a malformed header")
        if key.casefold() == "name":
            names.append(value.strip())
        elif key.casefold() == "version":
            versions.append(value.strip())
    if len(names) != 1 or len(versions) != 1:
        _fail("wheel METADATA must contain exactly one Name and Version")
    normalized_name = re.sub(r"[-_.]+", "-", names[0]).casefold()
    if normalized_name != owner.distribution:
        _fail("wheel METADATA names a different distribution")
    version = versions[0]
    if (
        not version
        or version != version.strip()
        or any(ord(character) < 0x21 or ord(character) == 0x7F for character in version)
    ):
        _fail("wheel METADATA contains an invalid Version")
    return names[0], version


def preflight_zip_directory(
    payload: bytes,
    *,
    max_members: int,
    max_name_bytes: int,
    allow_member_extra: bool,
    allow_member_comments: bool,
) -> None:
    """Bound the original central directory before ZipFile allocates its inventory.

    Callers first enforce their whole-original byte limit. This fixed-header walk
    allocates no directory or member collection and does not extract or replace
    the existing ZIP/RECORD parser. It bounds actual records, raw central names and variable
    extents rather than trusting only the end-record count, which ZipFile ignores
    while constructing its full inventory. Wheel profiles preserve member extras
    and comments, including their bounded Unicode metadata; downstream canonical
    name checks remain necessary. The canonical execution writer permits neither.
    """
    if (type(payload) is not bytes or type(max_members) is not int
            or not 0 < max_members <= 0xFFFF or type(max_name_bytes) is not int
            or not 0 < max_name_bytes <= 0xFFFF or type(allow_member_extra) is not bool
            or type(allow_member_comments) is not bool):
        _fail("ZIP directory requires immutable original bytes and bounded policy")
    if len(payload) < _EOCD.size:
        raise zipfile.BadZipFile("ZIP has no complete canonical end record")
    end = len(payload) - _EOCD.size
    signature, disk, central_disk, disk_count, count, size, offset, comment = _EOCD.unpack_from(payload, end)
    if signature != b"PK\x05\x06":
        raise zipfile.BadZipFile("ZIP contains data outside its canonical ZIP records")
    # ZipFile probes this exact suffix even with unsaturated classic fields.
    # A locator embedded in a permitted final-member comment can redirect its
    # eager parser to a different directory than the one admitted below.
    if end >= 20 and payload[end - 20:end - 16] == b"PK\x06\x07":
        _fail("ZIP must not contain a ZIP64 directory alias")
    if comment != 0:
        _fail("ZIP must have one canonical un-commented ZIP end record")
    if disk != 0 or central_disk != 0 or disk_count != count:
        _fail("ZIP must not use split or spanned ZIP records")
    if not 0 < count <= max_members:
        _fail(f"archive member bound: requires between one and {max_members} members")
    if offset + size != end:
        _fail("ZIP must not contain a prepended payload or data outside its canonical ZIP records")
    maximum_record = (_CENTRAL_DIRECTORY_HEADER.size + max_name_bytes
                      + (0xFFFF if allow_member_extra else 0)
                      + (0xFFFF if allow_member_comments else 0))
    if not count * _CENTRAL_DIRECTORY_HEADER.size <= size <= max_members * maximum_record:
        _fail("ZIP central-directory byte bound")
    position, observed = offset, 0
    while position < end:
        if observed >= count or observed >= max_members or position + _CENTRAL_DIRECTORY_HEADER.size > end:
            _fail("ZIP central-directory member count or extent differs")
        header = _CENTRAL_DIRECTORY_HEADER.unpack_from(payload, position)
        name_size, extra_size, comment_size, start_disk = header[10:14]
        if header[0] != b"PK\x01\x02" or start_disk != 0:
            _fail("ZIP central record is not a single-disk file header")
        if not 0 < name_size <= max_name_bytes:
            _fail("ZIP member exceeds its path-length bound")
        if (not allow_member_extra and extra_size != 0) or (not allow_member_comments and comment_size != 0):
            _fail("ZIP member extra or comment differs from its canonical policy")
        position += _CENTRAL_DIRECTORY_HEADER.size + name_size + extra_size + comment_size
        if position > end:
            _fail("ZIP central record exceeds its original directory")
        observed += 1
    if position != end or observed != count:
        _fail("ZIP central-directory member count or extent differs")


def _assert_canonical_zip_envelope(
    payload: bytes, wheel: zipfile.ZipFile, infos: Sequence[zipfile.ZipInfo]
) -> None:
    """Require one non-spanned ZIP with no prepended/appended/comment payload."""

    if len(payload) < _EOCD.size:
        _fail("fresh wheel is too short to contain a canonical ZIP end record")
    (
        signature,
        disk_number,
        central_disk,
        disk_members,
        total_members,
        central_size,
        central_offset,
        comment_size,
    ) = _EOCD.unpack(payload[-_EOCD.size :])
    if signature != b"PK\x05\x06":
        _fail("fresh wheel must not contain data outside its canonical ZIP records")
    if comment_size != 0 or wheel.comment:
        _fail("fresh wheel must have one canonical un-commented ZIP end record")
    if disk_number != 0 or central_disk != 0 or disk_members != total_members:
        _fail("fresh wheel must not use split or spanned ZIP records")
    if total_members != len(infos):
        _fail("fresh wheel central-directory member count is inconsistent")
    if central_offset != wheel.start_dir:
        _fail("fresh wheel must not contain a prepended payload or ZIP64 alias")
    if central_offset + central_size != len(payload) - _EOCD.size:
        _fail("fresh wheel must not contain data outside its canonical ZIP records")
    _assert_contiguous_local_records(payload, central_offset, infos)


def _assert_contiguous_local_records(
    payload: bytes,
    central_offset: int,
    infos: Sequence[zipfile.ZipInfo],
) -> None:
    """Require local records and explicit data descriptors to cover every byte."""

    ordered_infos = sorted(infos, key=lambda info: info.header_offset)
    expected_offset = 0
    for index, info in enumerate(ordered_infos):
        if info.header_offset != expected_offset:
            _fail(
                "fresh wheel local records do not contiguously cover "
                "the pre-central payload"
            )
        fixed_header_end = expected_offset + _LOCAL_FILE_HEADER.size
        if fixed_header_end > central_offset:
            _fail("fresh wheel local record overlaps its central directory")
        (
            signature,
            extract_version,
            local_flags,
            compression,
            _modified_time,
            _modified_date,
            local_crc,
            local_compressed_size,
            local_file_size,
            name_size,
            extra_size,
        ) = _LOCAL_FILE_HEADER.unpack(payload[expected_offset:fixed_header_end])
        if signature != b"PK\x03\x04":
            _fail("fresh wheel contains a non-canonical local record signature")
        if (
            extract_version != info.extract_version
            or local_flags != info.flag_bits
            or compression != info.compress_type
        ):
            _fail("fresh wheel local and central record policies disagree")

        name_end = fixed_header_end + name_size
        extra_end = name_end + extra_size
        data_end = extra_end + info.compress_size
        if data_end > central_offset:
            _fail("fresh wheel local record exceeds its pre-central payload")
        try:
            expected_name = info.orig_filename.encode("utf-8", errors="strict")
        except UnicodeError:
            _fail("fresh wheel local member name is not canonical UTF-8")
        if payload[fixed_header_end:name_end] != expected_name:
            _fail("fresh wheel local and central member names disagree")
        if local_compressed_size == 0xFFFFFFFF or local_file_size == 0xFFFFFFFF:
            _fail("fresh wheel must not use ZIP64 local-size aliases")

        next_offset = (
            ordered_infos[index + 1].header_offset
            if index + 1 < len(ordered_infos)
            else central_offset
        )
        if info.flag_bits & 0x08:
            if local_crc != 0 or local_compressed_size != 0 or local_file_size != 0:
                _fail("fresh wheel data-descriptor local header is not canonical")
            descriptor = payload[data_end:next_offset]
            if len(descriptor) == _DATA_DESCRIPTOR.size:
                (
                    descriptor_signature,
                    descriptor_crc,
                    descriptor_compressed_size,
                    descriptor_file_size,
                ) = _DATA_DESCRIPTOR.unpack(descriptor)
                if descriptor_signature != b"PK\x07\x08":
                    _fail("fresh wheel data descriptor has an invalid signature")
            elif len(descriptor) == _DATA_DESCRIPTOR_WITHOUT_SIGNATURE.size:
                (
                    descriptor_crc,
                    descriptor_compressed_size,
                    descriptor_file_size,
                ) = _DATA_DESCRIPTOR_WITHOUT_SIGNATURE.unpack(descriptor)
            else:
                _fail(
                    "fresh wheel data descriptor does not exactly cover "
                    "its local record"
                )
            if (
                descriptor_crc != info.CRC
                or descriptor_compressed_size != info.compress_size
                or descriptor_file_size != info.file_size
            ):
                _fail("fresh wheel data descriptor disagrees with its central record")
        else:
            if (
                local_crc != info.CRC
                or local_compressed_size != info.compress_size
                or local_file_size != info.file_size
            ):
                _fail("fresh wheel local and central sizes or CRC disagree")
            if data_end != next_offset:
                _fail(
                    "fresh wheel local records do not contiguously cover "
                    "the pre-central payload"
                )
        expected_offset = next_offset
    if expected_offset != central_offset:
        _fail(
            "fresh wheel local records do not contiguously cover "
            "the pre-central payload"
        )


def seal_wheel(wheel_path: Path) -> FileSeal:
    """Return a stable seal for one canonical private wheel candidate."""

    _payload, seal = _read_stable_regular_file(
        wheel_path,
        label="fresh private wheel",
        max_bytes=MAX_WHEEL_BYTES,
    )
    return seal


def preflight_wheel(
    wheel_path: Path,
    expected_wheel_seal: str | FileSeal,
    *,
    extension_suffixes: Sequence[str] | None = None,
    owner: WheelOwner = NATIVE_OWNER,
) -> WheelPreflight:
    """Authenticate and structurally validate a wheel without importing it."""

    if owner not in WHEEL_OWNERS:
        _fail("wheel owner must be a fixed native or SDK distribution or local dependency")
    expected = (
        FileSeal.parse(expected_wheel_seal)
        if isinstance(expected_wheel_seal, str)
        else expected_wheel_seal
    )
    if not isinstance(expected, FileSeal):
        _fail("expected wheel seal must be a FileSeal or its canonical text")
    payload, observed_seal = _read_stable_regular_file(
        wheel_path,
        label="fresh private wheel",
        max_bytes=MAX_WHEEL_BYTES,
        expected_seal=expected,
    )

    archive = parse_wheel_bytes(
        payload, extension_suffixes=extension_suffixes, owner=owner
    )
    return WheelPreflight(
        path=wheel_path,
        seal=observed_seal,
        **{field.name: getattr(archive, field.name) for field in fields(WheelArchive)},
    )


def parse_wheel_bytes(
    payload: bytes,
    *,
    extension_suffixes: Sequence[str] | None = None,
    owner: WheelOwner = NATIVE_OWNER,
) -> WheelArchive:
    """Validate one bounded immutable captured wheel without opening or importing it.

    This is the sole archive/RECORD parser used by file preflight and indexed
    evidence consumers. It authenticates no source path, expected digest,
    installed files or process execution; those remain the caller's original
    input owner's responsibility. Mutable buffers and implicit conversions are
    rejected so every check examines the same captured byte sequence.
    """

    if owner not in WHEEL_OWNERS:
        _fail("wheel owner must be a fixed native or SDK distribution or local dependency")
    if type(payload) is not bytes:
        _fail("captured wheel must be exact immutable bytes")
    if not payload or len(payload) > MAX_WHEEL_BYTES:
        _fail(f"fresh private wheel violates its {MAX_WHEEL_BYTES}-byte size bound")

    suffixes = tuple(
        importlib.machinery.EXTENSION_SUFFIXES
        if extension_suffixes is None
        else extension_suffixes
    )
    if not suffixes or any(
        not suffix
        or "/" in suffix
        or "\\" in suffix
        or not suffix.endswith((".so", ".pyd"))
        for suffix in suffixes
    ):
        _fail("current interpreter reported invalid extension suffixes")
    expected_native_names = {
        f"{owner.package}/{NATIVE_STEM}{suffix}" for suffix in suffixes
    }

    try:
        preflight_zip_directory(
            payload, max_members=MAX_ARCHIVE_MEMBERS,
            max_name_bytes=MAX_MEMBER_NAME_BYTES,
            allow_member_extra=True, allow_member_comments=True,
        )
        with zipfile.ZipFile(io.BytesIO(payload), "r") as wheel:
            infos = wheel.infolist()
            if not infos or len(infos) > MAX_ARCHIVE_MEMBERS:
                _fail(
                    "fresh wheel must contain between one and "
                    f"{MAX_ARCHIVE_MEMBERS} members"
                )
            _assert_canonical_zip_envelope(payload, wheel, infos)
            if min(info.header_offset for info in infos) != 0:
                _fail("fresh wheel must not contain a prepended payload")

            normalized_names: dict[str, str] = {}
            infos_by_name: dict[str, zipfile.ZipInfo] = {}
            header_offsets: set[int] = set()
            total_uncompressed = 0
            for info in infos:
                name = _canonical_zip_member_name(info)
                normalized_key = unicodedata.normalize(
                    "NFC", name.rstrip("/")
                ).casefold()
                prior = normalized_names.get(normalized_key)
                if prior is not None:
                    _fail(
                        "wheel members are not unique after path normalization: "
                        f"{prior!r} and {name!r}"
                    )
                normalized_names[normalized_key] = name
                infos_by_name[name] = info

                _assert_safe_zip_mode(info, name)
                if info.flag_bits & 0x1:
                    _fail(f"wheel member must not be encrypted: {name!r}")
                if info.compress_type not in ALLOWED_COMPRESSION:
                    _fail(f"wheel member uses unsupported compression: {name!r}")
                if (
                    info.file_size < 0
                    or info.compress_size < 0
                    or info.file_size > MAX_MEMBER_BYTES
                    or info.compress_size > MAX_WHEEL_BYTES
                ):
                    _fail(f"wheel member violates an archive size bound: {name!r}")
                if info.file_size > 0 and info.compress_size == 0 and not info.is_dir():
                    _fail(f"wheel member has an invalid zero compressed size: {name!r}")
                if (
                    info.compress_size > 0
                    and info.file_size > info.compress_size * MAX_COMPRESSION_RATIO
                ):
                    _fail(f"wheel member exceeds the compression-ratio bound: {name!r}")
                total_uncompressed += info.file_size
                if total_uncompressed > MAX_TOTAL_UNCOMPRESSED_BYTES:
                    _fail("wheel exceeds the total uncompressed-size bound")
                if (
                    info.header_offset < 0
                    or info.header_offset >= wheel.start_dir
                    or info.header_offset in header_offsets
                ):
                    _fail(f"wheel member has an invalid local-header offset: {name!r}")
                header_offsets.add(info.header_offset)

            package_infos = [
                info
                for name, info in infos_by_name.items()
                if name == owner.initializer
            ]
            package_tree_infos = [
                info
                for name, info in infos_by_name.items()
                if name.startswith(f"{owner.package}/")
            ]
            reserved_sources = {
                name
                for name in infos_by_name
                if name.startswith(f"{owner.package}/")
                and len(PurePosixPath(name).parts) > 1
                and PurePosixPath(name).parts[1].casefold()
                in {"_native", "_native.py", "_crypto", "_crypto.py"}
            }
            if reserved_sources:
                _fail(
                    "wheel must not contain a retired native forwarder or reserved native Python source path"
                )
            current_native_infos = [
                info
                for name, info in infos_by_name.items()
                if name in expected_native_names
            ]
            native_like_names = {
                name for name in infos_by_name if _member_is_native_like(name)
            }
            if len(package_infos) != 1:
                _fail("fresh wheel must contain exactly one package initializer")
            if owner.native:
                if len(current_native_infos) != 1:
                    _fail(
                        "fresh wheel must contain exactly one "
                        "current-platform native module"
                    )
                selected_native_name = current_native_infos[0].filename
                if native_like_names != {selected_native_name}:
                    _fail(
                        "fresh wheel contains a loose, nested, or non-current native module"
                    )
            else:
                selected_native_name = None
                if native_like_names:
                    _fail("pure SDK wheel must not contain a native module")
            top_level_roots = {
                PurePosixPath(name.rstrip("/")).parts[0] for name in infos_by_name
            }
            dist_info_roots = {
                root
                for root in top_level_roots
                if root.startswith(owner.distribution.replace("-", "_") + "-")
                and root.endswith(DIST_INFO_SUFFIX)
            }
            if len(dist_info_roots) != 1:
                _fail(
                    "fresh wheel must contain exactly one iroha_native dist-info root"
                )
            dist_info_root = next(iter(dist_info_roots))
            if top_level_roots != {owner.package, dist_info_root}:
                _fail(
                    "fresh wheel must not contain scripts, data roots, or other packages"
                )
            required_dist_info_members = {
                f"{dist_info_root}/{filename}" for filename in DIST_INFO_REQUIRED_FILES
            }
            if not required_dist_info_members.issubset(infos_by_name):
                _fail("fresh wheel dist-info must contain METADATA, WHEEL, and RECORD")
            generated_dist_info_members = {
                f"{dist_info_root}/{filename}"
                for filename in PIP_GENERATED_DIST_INFO_FILES
            }
            if generated_dist_info_members.intersection(infos_by_name):
                _fail("fresh wheel must not preseed pip-generated dist-info files")
            forbidden_package_members = {
                info.filename
                for info in package_tree_infos
                if not info.is_dir()
                and PurePosixPath(info.filename)
                .name.casefold()
                .endswith((".pyc", ".pyo"))
            }
            if forbidden_package_members:
                _fail("fresh wheel package must not contain bytecode")

            member_digests: dict[str, str] = {}
            for info in infos:
                if not info.is_dir():
                    member_digests[info.filename] = _stream_member_digest(wheel, info)
            metadata_name = f"{dist_info_root}/METADATA"
            record_name = f"{dist_info_root}/RECORD"
            metadata_payload = _read_member_bytes(
                wheel,
                infos_by_name[metadata_name],
                label="wheel METADATA",
            )
            _metadata_distribution_name, metadata_version = _metadata_identity(
                metadata_payload, owner
            )
            metadata_headers = metadata_payload.decode(
                "utf-8", errors="strict"
            ).splitlines()
            if "" in metadata_headers:
                metadata_headers = metadata_headers[: metadata_headers.index("")]
            if owner.native and any(
                line.casefold().startswith("requires-dist:")
                for line in metadata_headers
            ):
                _fail("native owner must not declare Python distribution dependencies")
            if not owner.native:
                wheel_metadata = _read_member_bytes(
                    wheel,
                    infos_by_name[f"{dist_info_root}/WHEEL"],
                    label="wheel WHEEL",
                ).decode("utf-8", errors="strict")
                headers = wheel_metadata.splitlines()
                if [
                    line
                    for line in headers
                    if line.lower().startswith("root-is-purelib:")
                ] != ["Root-Is-Purelib: true"]:
                    _fail("pure SDK wheel must declare Root-Is-Purelib: true")
                tags = [
                    line.removeprefix("Tag: ")
                    for line in headers
                    if line.startswith("Tag: ")
                ]
                if not tags or any(not tag.endswith("-none-any") for tag in tags):
                    _fail(
                        "pure SDK wheel must advertise platform-independent Python tags"
                    )
                requirements = [
                    line.removeprefix("Requires-Dist: ").strip()
                    for line in metadata_headers
                    if line.startswith("Requires-Dist: ")
                ]
                native_requirements = [
                    re.sub(r"\s+", "", requirement)
                    for requirement in requirements
                    if re.match(
                        r"iroha[-_.]native(?:\s|[=;(]|$)", requirement, re.IGNORECASE
                    )
                ]
                if owner == SDK_OWNER and native_requirements != [f"iroha-native=={metadata_version}"]:
                    _fail(
                        "pure SDK wheel must require exactly its matching native owner version"
                    )
                if owner in DEPENDENCY_OWNERS:
                    expected = ['iroha-native==0.0.1;extra=="native"'] if owner == TORII_OWNER else []
                    if native_requirements != expected:
                        _fail("dependency wheel declares unexpected native requirements")
                    entry = f"{dist_info_root}/entry_points.txt"
                    expected_entry = None
                    if owner == NORITO_OWNER:
                        script = f"[console_scripts]\n{NORITO_ENTRY}\n".encode()
                        expected_entry = hashlib.sha256(script).hexdigest()
                    if member_digests.get(entry) != expected_entry:
                        _fail("dependency wheel declares unexpected console scripts")
            wheel_record_payload = _read_member_bytes(
                wheel,
                infos_by_name[record_name],
                label="wheel RECORD",
            )
            _assert_record_payload(
                wheel_record_payload,
                expected_files={
                    name: (member_digests[name], info.file_size)
                    for name, info in infos_by_name.items()
                    if not info.is_dir() and name != record_name
                },
                record_name=record_name,
                label="wheel RECORD",
            )
    except VerificationError:
        raise
    except (
        EOFError,
        UnicodeError,
        NotImplementedError,
        RuntimeError,
        zipfile.BadZipFile,
        zipfile.LargeZipFile,
    ) as error:
        _fail(f"fresh private wheel is not a valid bounded ZIP archive: {error}")

    return WheelArchive(
        owner=owner,
        package_member=owner.initializer,
        native_member=selected_native_name,
        dist_info_root=dist_info_root,
        metadata_version=metadata_version,
        package_members=tuple(
            WheelMember(
                name=info.filename,
                sha256=member_digests[info.filename],
                size=info.file_size,
            )
            for info in sorted(
                package_tree_infos,
                key=lambda candidate: candidate.filename,
            )
            if not info.is_dir()
        ),
        package_directories=tuple(
            info.filename
            for info in sorted(
                package_tree_infos,
                key=lambda candidate: candidate.filename,
            )
            if info.is_dir()
        ),
        dist_info_members=tuple(
            WheelMember(
                name=info.filename,
                sha256=member_digests[info.filename],
                size=info.file_size,
            )
            for info in sorted(
                infos,
                key=lambda candidate: candidate.filename,
            )
            if not info.is_dir() and info.filename.startswith(f"{dist_info_root}/")
        ),
        dist_info_directories=tuple(
            info.filename
            for info in sorted(
                infos,
                key=lambda candidate: candidate.filename,
            )
            if info.is_dir() and info.filename.startswith(f"{dist_info_root}/")
        ),
    )


def canonical_site_roots(
    environment_root: Path, site_roots: Iterable[Path]
) -> tuple[Path, ...]:
    """Validate and normalize private-environment site-packages roots."""

    environment_root = _canonical_directory(environment_root, "private venv")
    roots: set[Path] = set()
    for path in site_roots:
        root = _canonical_directory(path, "private venv site-packages")
        if not root.is_relative_to(environment_root):
            _fail(f"site-packages escaped the private venv: {root}")
        roots.add(root)
    if not roots:
        _fail("private venv has no site-packages directory")
    return tuple(sorted(roots, key=os.fspath))


def _path_lexists(path: Path) -> bool:
    return os.path.lexists(path)


def _tree_expectations(
    *,
    root_name: str,
    members: Sequence[WheelMember],
    explicit_directories: Sequence[str],
) -> tuple[set[str], set[str]]:
    files: set[str] = set()
    directories: set[str] = set()
    prefix = f"{root_name}/"
    for member in members:
        if not member.name.startswith(prefix):
            _fail("authenticated wheel member escaped its recorded root")
        relative = member.name.removeprefix(prefix)
        if not relative:
            _fail("authenticated wheel file has an empty relative path")
        files.add(relative)
        parts = PurePosixPath(relative).parts
        directories.update(
            PurePosixPath(*parts[:index]).as_posix() for index in range(1, len(parts))
        )
    for name in explicit_directories:
        if not name.startswith(prefix):
            _fail("authenticated wheel directory escaped its recorded root")
        relative = name.removeprefix(prefix).removesuffix("/")
        if relative:
            directories.add(relative)
            parts = PurePosixPath(relative).parts
            directories.update(
                PurePosixPath(*parts[:index]).as_posix()
                for index in range(1, len(parts))
            )
    if files.intersection(directories):
        _fail("authenticated wheel layout aliases a file and directory")
    return files, directories


def _inspect_exact_installed_tree(
    root: Path,
    *,
    expected_files: set[str],
    expected_directories: set[str],
    label: str,
) -> dict[str, Path]:
    """Reject every missing, extra, aliased, linked, or special tree entry."""

    _canonical_directory(root, label)
    observed_files: dict[str, Path] = {}
    observed_directories: set[str] = set()
    pending = [root]
    observed_entries = 0
    while pending:
        directory = pending.pop()
        try:
            entries = sorted(directory.iterdir(), key=lambda path: path.name)
        except OSError as error:
            _fail(f"unable to inspect {label}: {error}")
        for entry in entries:
            observed_entries += 1
            if observed_entries > MAX_ARCHIVE_MEMBERS:
                _fail(f"{label} exceeds the installed entry-count bound")
            try:
                relative = entry.relative_to(root).as_posix()
                metadata = entry.lstat()
            except OSError as error:
                _fail(f"unable to stat {label} entry: {error}")
            if entry.is_symlink():
                _fail(f"{label} contains a symbolic link")
            if stat.S_ISDIR(metadata.st_mode):
                if entry.name.casefold() == "__pycache__":
                    _fail(f"{label} contains a bytecode cache directory")
                try:
                    if entry.resolve(strict=True) != entry:
                        _fail(f"{label} contains a non-canonical directory")
                except OSError as error:
                    _fail(f"unable to resolve {label} directory: {error}")
                observed_directories.add(relative)
                pending.append(entry)
                continue
            if not stat.S_ISREG(metadata.st_mode):
                _fail(f"{label} contains a non-regular file")
            if metadata.st_nlink != 1:
                _fail(f"{label} contains a multiply linked file")
            folded_name = entry.name.casefold()
            if folded_name.endswith((".pyc", ".pyo")):
                _fail(f"{label} contains bytecode")
            observed_files[relative] = entry
    if set(observed_files) != expected_files:
        _fail(f"{label} file layout does not exactly match the fresh wheel")
    if observed_directories != expected_directories:
        _fail(f"{label} directory layout does not exactly match the fresh wheel")
    return observed_files


def _is_matching_distribution_entry(
    name: str, owner: WheelOwner = NATIVE_OWNER
) -> bool:
    folded = name.casefold()
    distribution_aliases = (
        owner.package,
        owner.distribution,
        owner.distribution.replace("-", "."),
        owner.distribution.replace("-", "_"),
    )
    return any(
        folded == f"{alias}{suffix}"
        or folded.startswith(f"{alias}-")
        and folded.endswith(suffix)
        for alias in distribution_aliases
        for suffix in (".dist-info", ".egg-info")
    )


def _assert_installed_layout(
    wheel: WheelPreflight,
    layout: InstalledLayout,
) -> tuple[dict[str, Path], dict[str, Path]]:
    package_files, package_directories = _tree_expectations(
        root_name=wheel.owner.package,
        members=wheel.package_members,
        explicit_directories=wheel.package_directories,
    )
    installed_package_files = _inspect_exact_installed_tree(
        layout.package_root,
        expected_files=package_files,
        expected_directories=package_directories,
        label="installed iroha_native package",
    )

    dist_info_files, dist_info_directories = _tree_expectations(
        root_name=wheel.dist_info_root,
        members=wheel.dist_info_members,
        explicit_directories=wheel.dist_info_directories,
    )
    dist_info_files.update(PIP_GENERATED_DIST_INFO_FILES)
    installed_dist_info_files = _inspect_exact_installed_tree(
        layout.dist_info_root,
        expected_files=dist_info_files,
        expected_directories=dist_info_directories,
        label="installed iroha_native dist-info",
    )
    return installed_package_files, installed_dist_info_files


def derive_installed_layout(
    *,
    environment_root: Path,
    site_roots: Iterable[Path],
    wheel: WheelPreflight,
) -> InstalledLayout:
    """Derive and authenticate the unique complete installed layout."""

    roots = canonical_site_roots(environment_root, site_roots)
    package_parts = PurePosixPath(wheel.package_member).parts
    native_parts = (
        PurePosixPath(wheel.native_member).parts if wheel.native_member else None
    )
    matches: list[InstalledLayout] = []
    matching_distribution_entries: list[Path] = []
    for root in roots:
        try:
            top_level_entries = tuple(root.iterdir())
        except OSError as error:
            _fail(f"unable to inspect private site-packages: {error}")
        matching_distribution_entries.extend(
            entry
            for entry in top_level_entries
            if _is_matching_distribution_entry(entry.name, wheel.owner)
        )
        package_root = root / wheel.owner.package
        if _path_lexists(package_root):
            matches.append(
                InstalledLayout(
                    site_root=root,
                    package_root=package_root,
                    package_path=root.joinpath(*package_parts),
                    native_path=root.joinpath(*native_parts) if native_parts else None,
                    owner=wheel.owner,
                    dist_info_root=root / wheel.dist_info_root,
                )
            )
    if len(matches) != 1:
        _fail(
            "fresh wheel must have exactly one complete installation in "
            "private site-packages"
        )
    layout = matches[0]
    _canonical_directory(layout.package_root, "installed iroha_native package")
    _canonical_directory(
        layout.dist_info_root,
        "installed iroha_native dist-info",
    )
    if matching_distribution_entries != [layout.dist_info_root]:
        _fail(
            "private venv must contain exactly one matching iroha-native "
            "distribution origin"
        )
    _assert_installed_layout(wheel, layout)
    return layout


def _assert_direct_url(payload: bytes, *, source_uri: str, wheel_sha256: str) -> None:
    def unique(pairs):
        result = {}
        for key, value in pairs:
            if key in result:
                _fail("installed direct_url.json repeats a field")
            result[key] = value
        return result

    try:
        value = json.loads(payload.decode("utf-8", errors="strict"), object_pairs_hook=unique)
    except (UnicodeError, json.JSONDecodeError) as error:
        _fail(f"installed direct_url.json is invalid: {error}")
    if not isinstance(value, dict) or set(value) != {"archive_info", "url"}:
        _fail("installed direct_url.json has an unexpected top-level policy")
    if value["url"] != source_uri:
        _fail("installed direct_url.json does not name the authenticated wheel")
    archive_info = value["archive_info"]
    if not isinstance(archive_info, dict) or set(archive_info) not in (
        {"hashes"},
        {"hash", "hashes"},
    ):
        _fail("installed direct_url.json has an unexpected archive policy")
    if archive_info["hashes"] != {"sha256": wheel_sha256}:
        _fail("installed direct_url.json has the wrong wheel digest")
    if "hash" in archive_info and archive_info["hash"] != f"sha256={wheel_sha256}":
        _fail("installed direct_url.json has the wrong legacy wheel digest")


def verify_installed_wheel_bytes(
    wheel: WheelArchive, *, source_uri: str, wheel_sha256: str,
    installed_files: dict[str, bytes], norito_command: WheelMember | None = None,
) -> InstalledWheelContent:
    """Check captured installed bytes against the sole parsed original wheel.

    The caller authenticates original archive bytes and the source URI/digest.
    Names are relative to site-packages. No filesystem path is opened and no
    physical seal or process observation is manufactured from these values.
    """
    from urllib.parse import unquote, urlsplit

    if type(wheel) not in (WheelArchive, WheelPreflight) or wheel.owner not in WHEEL_OWNERS:
        _fail("installed byte verification requires the sole parsed wheel owner")
    if type(source_uri) is not str or type(wheel_sha256) is not str or not _SHA256_RE.fullmatch(wheel_sha256):
        _fail("installed byte source identity is malformed")
    try:
        uri = urlsplit(source_uri)
        decoded = unquote(uri.path, errors="strict")
        # URI labels retain the original host's path grammar even when an
        # offline consumer runs on a different supported platform. Real path
        # existence and seals remain the live owner's responsibility.
        if uri.netloc:
            label = PureWindowsPath("//" + uri.netloc + decoded)
        elif re.match(r"^/[A-Za-z]:/", decoded):
            label = PureWindowsPath(decoded[1:])
        else:
            label = PurePosixPath(decoded)
        if (uri.scheme != "file" or uri.query or uri.fragment or "\x00" in decoded
                or not label.is_absolute() or ".." in label.parts or label.as_uri() != source_uri):
            _fail("installed byte source URI is not canonical")
    except (ValueError, UnicodeError) as error:
        _fail(f"installed byte source URI is not canonical: {error}")
    record_name = f"{wheel.dist_info_root}/RECORD"
    originals = {member.name: member for member in (*wheel.package_members, *wheel.dist_info_members)
                 if member.name != record_name}
    generated = {f"{wheel.dist_info_root}/INSTALLER": b"pip\n",
                 f"{wheel.dist_info_root}/REQUESTED": b""}
    direct_name = f"{wheel.dist_info_root}/direct_url.json"
    expected = set(originals) | set(generated) | {direct_name, record_name}
    if type(installed_files) is not dict or set(installed_files) != expected:
        _fail("installed byte inventory differs from the original wheel")
    if (len(installed_files) > MAX_ARCHIVE_MEMBERS + len(PIP_GENERATED_DIST_INFO_FILES)
            or any(type(raw) is not bytes or len(raw) > MAX_MEMBER_BYTES for raw in installed_files.values())
            or sum(map(len, installed_files.values())) > MAX_TOTAL_UNCOMPRESSED_BYTES):
        _fail("installed bytes exceed their admitted bounds")
    members = {}
    for name, raw in installed_files.items():
        member = WheelMember(name, hashlib.sha256(raw).hexdigest(), len(raw))
        original = originals.get(name)
        if original is not None and member.sha256 != original.sha256:
            _fail(f"installed {name} does not match the fresh wheel")
        if original is not None and member.size != original.size:
            _fail(f"installed {name} size does not match the fresh wheel")
        if name in generated and raw != generated[name]:
            _fail(f"installed {name} does not match the modeled pip output")
        members[name] = member
    _assert_direct_url(installed_files[direct_name], source_uri=source_uri, wheel_sha256=wheel_sha256)
    record_files = {name: (member.sha256, member.size)
                    for name, member in members.items() if name != record_name}
    if wheel.owner == NORITO_OWNER:
        # Only the isolated live verifier may bind the separately derived pip
        # launcher. Never resolve a script path supplied by RECORD.
        if norito_command is None or not re.fullmatch(
            r"(?:\.\./)+(?:bin/norito-dump|Scripts/norito-dump\.exe)", norito_command.name
        ):
            _fail("Norito installation requires the authenticated norito-dump command")
        record_files[norito_command.name] = (norito_command.sha256, norito_command.size)
    elif norito_command is not None:
        _fail("only Norito owns an installed console command")
    _assert_record_payload(installed_files[record_name], expected_files=record_files,
                           record_name=record_name, label="installed RECORD")
    return InstalledWheelContent(wheel.owner, source_uri, wheel_sha256,
                                 tuple(members[name] for name in sorted(members)),
                                 members[wheel.package_member],
                                 members[wheel.native_member] if wheel.native_member else None)


def verify_installed_files(
    wheel: WheelPreflight,
    layout: InstalledLayout,
) -> InstalledFileSet:
    """Retain actual installed file seals around the sole captured-byte relation."""
    package_paths, dist_info_paths = _assert_installed_layout(wheel, layout)
    paths = {f"{wheel.owner.package}/{relative}": path for relative, path in package_paths.items()}
    paths.update({f"{wheel.dist_info_root}/{relative}": path for relative, path in dist_info_paths.items()})
    if len(paths) > MAX_ARCHIVE_MEMBERS + len(PIP_GENERATED_DIST_INFO_FILES):
        _fail("installed bytes exceed their admitted file count")
    captured, stable, total = {}, {}, 0
    for name, path in sorted(paths.items()):
        if not path.is_relative_to(layout.site_root):
            _fail(f"installed {name} escaped private venv site-packages")
        raw, seal = _read_stable_regular_file(
            path, label=f"installed {name}",
            max_bytes=min(MAX_MEMBER_BYTES, MAX_TOTAL_UNCOMPRESSED_BYTES - total),
            allow_empty=True)
        total += len(raw)
        captured[name] = raw
        stable[name] = StableFile(path=path, seal=seal)
    command = None
    if wheel.owner == NORITO_OWNER:
        name, launcher = _norito_command(layout)
        stable[name] = launcher
        command = WheelMember(name, launcher.seal.sha256, launcher.seal.size)
    content = verify_installed_wheel_bytes(
        wheel, source_uri=wheel.path.as_uri(), wheel_sha256=wheel.seal.sha256,
        installed_files=captured, norito_command=command,
    )
    return InstalledFileSet(files=tuple(stable[name] for name in sorted(stable)),
                            package=stable[wheel.package_member],
                            native=stable[wheel.native_member] if wheel.native_member else None,
                            content=content)


def reject_preseeded_modules(modules: dict[str, object] | None = None) -> None:
    """Reject an interpreter that already contains the package or descendants."""

    module_table = sys.modules if modules is None else modules
    seeded = sorted(
        name
        for name in module_table
        if any(
            name == owner.package or name.startswith(f"{owner.package}.")
            for owner in (NATIVE_OWNER, SDK_OWNER)
        )
    )
    if seeded:
        _fail(
            "privacy wheel verification rejects preseeded package modules: "
            + ", ".join(seeded)
        )


def _spec_origin(spec: importlib.machinery.ModuleSpec, label: str) -> Path:
    if not spec.has_location or not isinstance(spec.origin, str):
        _fail(f"{label} import spec must have a concrete filesystem origin")
    origin = Path(spec.origin)
    if not origin.is_absolute():
        _fail(f"{label} import spec origin must be absolute")
    try:
        canonical = origin.resolve(strict=True)
    except OSError as error:
        _fail(f"{label} import spec origin is unavailable: {error}")
    if canonical != origin:
        _fail(f"{label} import spec origin must be canonical")
    return canonical


def _capture_dependency_tree(
    package_root: Path, module_name: str, *, directories: set[Path] | None = None
) -> tuple[str, ...]:
    """Seal sources and optionally collect importer paths from this same walk."""

    state: list[str] = []
    pending = [package_root]
    while pending:
        directory = pending.pop()
        _canonical_directory(directory, f"authenticated {module_name} source directory")
        if directories is not None:
            directories.add(directory)
            if len(directories) > MAX_ARCHIVE_MEMBERS:
                _fail("authenticated source directories exceed the path bound")
        try:
            entries = sorted(directory.iterdir(), key=lambda path: path.name)
        except OSError as error:
            _fail(f"unable to inspect authenticated {module_name} sources: {error}")
        for entry in entries:
            if len(state) >= MAX_ARCHIVE_MEMBERS:
                _fail(
                    f"authenticated {module_name} source tree exceeds "
                    "the entry-count bound"
                )
            try:
                relative = entry.relative_to(package_root).as_posix()
                metadata = entry.lstat()
            except OSError as error:
                _fail(f"unable to stat authenticated {module_name} source: {error}")
            if stat.S_ISLNK(metadata.st_mode):
                _fail(
                    f"authenticated {module_name} source tree contains a symbolic link"
                )
            if getattr(metadata, "st_file_attributes", 0) & stat.FILE_ATTRIBUTE_REPARSE_POINT:
                _fail(f"authenticated {module_name} source tree contains a reparse point")
            if stat.S_ISDIR(metadata.st_mode):
                if entry.name.casefold() == "__pycache__":
                    _fail(f"authenticated {module_name} source tree contains bytecode")
                state.append(
                    f"d:{relative}:{metadata.st_dev}:{metadata.st_ino}:"
                    f"{stat.S_IMODE(metadata.st_mode):o}"
                )
                pending.append(entry)
                continue
            if not stat.S_ISREG(metadata.st_mode) or metadata.st_nlink != 1:
                _fail(
                    f"authenticated {module_name} source tree contains "
                    "a special or multiply linked file"
                )
            folded_name = entry.name.casefold()
            if folded_name.endswith((".pyc", ".pyo", *NATIVE_FILE_ENDINGS)):
                _fail(
                    f"authenticated {module_name} source tree contains "
                    "a bytecode or native loader alias"
                )
            if folded_name.endswith(".py"):
                _, seal = _read_stable_regular_file(
                    entry,
                    label=f"authenticated {module_name} source",
                    max_bytes=MAX_MEMBER_BYTES,
                )
                state.append(f"p:{relative}:{seal.render()}")
            else:
                state.append(
                    f"f:{relative}:{metadata.st_dev}:{metadata.st_ino}:"
                    f"{metadata.st_size}:{metadata.st_mtime_ns}:"
                    f"{metadata.st_ctime_ns}:{stat.S_IMODE(metadata.st_mode):o}"
                )
    return tuple(sorted(state))


def authenticate_dependency_roots(
    *,
    environment_root: Path,
    norito_root: Path,
    torii_root: Path,
) -> tuple[AuthenticatedDependencyRoot, AuthenticatedDependencyRoot]:
    """Authenticate the two fixed repository roots needed by ``__init__.py``."""

    canonical_norito = _canonical_directory(
        norito_root, "authenticated Norito source root"
    )
    canonical_torii = _canonical_directory(
        torii_root, "authenticated Torii client source root"
    )
    if (
        canonical_norito.name != "src"
        or canonical_norito.parent.name != "norito_py"
        or canonical_torii.name != "iroha_torii_client"
        or canonical_norito.parent.parent != canonical_torii.parent
    ):
        _fail(
            "authenticated dependency roots do not have the expected repository layout"
        )
    if canonical_norito == canonical_torii:
        _fail("authenticated dependency roots must be distinct")
    for root in (canonical_norito, canonical_torii):
        if root.is_relative_to(environment_root) or environment_root.is_relative_to(
            root
        ):
            _fail("authenticated dependency roots must remain outside the private venv")
        try:
            entries = tuple(root.iterdir())
        except OSError as error:
            _fail(f"unable to inspect authenticated dependency root: {error}")
        if len(entries) > MAX_ARCHIVE_MEMBERS:
            _fail("authenticated dependency root exceeds the entry-count bound")
        for entry in entries:
            normalized = unicodedata.normalize("NFC", entry.name).casefold()
            if normalized in {
                owner.package + suffix
                for owner in (NATIVE_OWNER, SDK_OWNER)
                for suffix in ("", ".py")
            }:
                _fail("authenticated dependency root contains an iroha_native shadow")
            if any(
                _is_matching_distribution_entry(entry.name, owner)
                for owner in (NATIVE_OWNER, SDK_OWNER)
            ):
                _fail(
                    "authenticated dependency root contains an iroha-native "
                    "distribution shadow"
                )

    authenticated: list[AuthenticatedDependencyRoot] = []
    for root, module_name, initializer in (
        (canonical_norito, "norito", canonical_norito / "norito/__init__.py"),
        (
            canonical_torii,
            "iroha_torii_client",
            canonical_torii / "__init__.py",
        ),
    ):
        _, initializer_seal = _read_stable_regular_file(
            initializer,
            label=f"authenticated {module_name} initializer",
            max_bytes=MAX_MEMBER_BYTES,
        )
        authenticated.append(
            AuthenticatedDependencyRoot(
                path=root,
                module_name=module_name,
                initializer_path=initializer,
                initializer_seal=initializer_seal,
                tree_state=_capture_dependency_tree(
                    root,
                    module_name,
                ),
            )
        )
    return authenticated[0], authenticated[1]


def _trusted_dependency_spec(
    dependency: AuthenticatedDependencyRoot,
) -> importlib.machinery.ModuleSpec:
    loader = importlib.machinery.SourceFileLoader(
        dependency.module_name,
        str(dependency.initializer_path),
    )
    spec = importlib.util.spec_from_file_location(
        dependency.module_name,
        dependency.initializer_path,
        loader=loader,
        submodule_search_locations=[str(dependency.initializer_path.parent)],
    )
    if (
        spec is None
        or type(spec.loader) is not importlib.machinery.SourceFileLoader
        or spec.loader_state is not None
        or spec.submodule_search_locations is None
        or tuple(spec.submodule_search_locations)
        != (str(dependency.initializer_path.parent),)
        or _spec_origin(spec, dependency.module_name) != dependency.initializer_path
    ):
        _fail(
            f"authenticated dependency {dependency.module_name} "
            "does not have one fixed source-package spec"
        )
    if (
        spec.loader.name != dependency.module_name
        or Path(spec.loader.path) != dependency.initializer_path
    ):
        _fail(
            f"authenticated dependency {dependency.module_name} "
            "loader does not match its fixed origin"
        )
    return spec


def trusted_package_spec(
    layout: InstalledLayout,
) -> importlib.machinery.ModuleSpec:
    """Resolve specs with fixed file finders and authenticate their origins."""

    package_finder = importlib.machinery.FileFinder(
        str(layout.site_root),
        (
            importlib.machinery.SourceFileLoader,
            importlib.machinery.SOURCE_SUFFIXES,
        ),
    )
    package_spec = package_finder.find_spec(layout.owner.package)
    if package_spec is None:
        _fail("trusted FileFinder could not resolve installed iroha_native")
    if type(package_spec.loader) is not importlib.machinery.SourceFileLoader:
        _fail("iroha_native must use SourceFileLoader")
    if package_spec.loader_state is not None:
        _fail("iroha_native import spec has unexpected loader_state")
    if _spec_origin(package_spec, layout.owner.package) != layout.package_path:
        _fail("iroha_native import spec resolved outside the validated wheel path")
    package_locations = package_spec.submodule_search_locations
    if package_locations is None or tuple(package_locations) != (
        str(layout.package_root),
    ):
        _fail("iroha_native import spec has an unexpected package search path")
    if (
        package_spec.loader.name != layout.owner.package
        or Path(package_spec.loader.path) != layout.package_path
    ):
        _fail("iroha_native source loader does not match the trusted origin")

    return package_spec


def trusted_import_specs(
    layout: InstalledLayout,
) -> tuple[importlib.machinery.ModuleSpec, importlib.machinery.ModuleSpec]:
    """Authenticate the sole native owner using standard fixed file finders."""

    if layout.owner != NATIVE_OWNER or layout.native_path is None:
        _fail("native import requires the authenticated native wheel owner")
    package_spec = trusted_package_spec(layout)
    native_finder = importlib.machinery.FileFinder(
        str(layout.package_root),
        (
            importlib.machinery.ExtensionFileLoader,
            importlib.machinery.EXTENSION_SUFFIXES,
        ),
    )
    native_spec = native_finder.find_spec(NATIVE_MODULE_NAME)
    if native_spec is None:
        _fail("trusted FileFinder could not resolve installed iroha_native._crypto")
    if type(native_spec.loader) is not importlib.machinery.ExtensionFileLoader:
        _fail("iroha_native._crypto must use ExtensionFileLoader")
    if native_spec.loader_state is not None:
        _fail("iroha_native._crypto import spec has unexpected loader_state")
    if _spec_origin(native_spec, NATIVE_MODULE_NAME) != layout.native_path:
        _fail(
            "iroha_native._crypto import spec resolved outside the validated wheel path"
        )
    if native_spec.submodule_search_locations is not None:
        _fail("iroha_native._crypto import spec must not describe a package")
    if (
        native_spec.loader.name != NATIVE_MODULE_NAME
        or Path(native_spec.loader.path) != layout.native_path
    ):
        _fail("iroha_native._crypto loader does not match the trusted origin")
    return package_spec, native_spec


def _assert_unique_distribution_origin(
    wheel: WheelPreflight,
    layout: InstalledLayout,
) -> None:
    """Bind importlib.metadata lookups to the authenticated dist-info tree."""

    try:
        distributions = tuple(
            importlib.metadata.distributions(name=wheel.owner.distribution)
        )
    except (OSError, ValueError) as error:
        _fail(f"unable to resolve authenticated distribution metadata: {error}")
    if len(distributions) != 1:
        _fail("package import must resolve exactly one iroha-native distribution")
    distribution = distributions[0]
    if type(distribution) is not importlib.metadata.PathDistribution:
        _fail("iroha-native distribution must use the standard path loader")
    distribution_path = getattr(distribution, "_path", None)
    if not isinstance(distribution_path, Path):
        _fail("iroha-native distribution has no concrete metadata path")
    try:
        canonical_path = distribution_path.resolve(strict=True)
    except OSError as error:
        _fail(f"iroha-native distribution origin is unavailable: {error}")
    if canonical_path != layout.dist_info_root:
        _fail("iroha-native distribution resolved outside authenticated dist-info")
    try:
        names = distribution.metadata.get_all("Name")
        version = distribution.version
    except (OSError, UnicodeError, ValueError) as error:
        _fail(f"unable to read authenticated distribution metadata: {error}")
    if (
        names is None
        or len(names) != 1
        or re.sub(r"[-_.]+", "-", names[0]).casefold() != wheel.owner.distribution
        or version != wheel.metadata_version
    ):
        _fail("iroha-native distribution identity does not match the fresh wheel")


def _assert_loaded_module(
    *,
    module: object,
    spec: importlib.machinery.ModuleSpec,
    expected_name: str,
    expected_path: Path,
) -> None:
    if sys.modules.get(expected_name) is not module:
        _fail(f"{expected_name} replaced its authenticated sys.modules entry")
    if getattr(module, "__spec__", None) is not spec:
        _fail(f"{expected_name} replaced its authenticated import spec")
    if getattr(module, "__loader__", None) is not spec.loader:
        _fail(f"{expected_name} replaced its authenticated loader")
    expected_package = (
        expected_name
        if spec.submodule_search_locations is not None
        else expected_name.rpartition(".")[0]
    )
    if getattr(module, "__package__", None) != expected_package:
        _fail(f"{expected_name} has an invalid package identity")
    if getattr(module, "__name__", None) != expected_name:
        _fail(f"{expected_name} has an invalid module identity")
    module_file = getattr(module, "__file__", None)
    if not isinstance(module_file, str) or Path(module_file) != expected_path:
        _fail(f"{expected_name} replaced its authenticated filesystem origin")
    if spec.loader_state is not None:
        _fail(f"{expected_name} import spec changed loader_state")
    if _spec_origin(spec, expected_name) != expected_path:
        _fail(f"{expected_name} import spec origin changed during import")


def _authenticated_source_directories(
    wheel: WheelPreflight,
    layout: InstalledLayout,
    dependencies: Sequence[AuthenticatedDependencyRoot],
) -> tuple[Path, ...]:
    """Enumerate roots that must use source-only path importers."""

    _package_files, package_directories = _tree_expectations(
        root_name=wheel.owner.package,
        members=wheel.package_members,
        explicit_directories=wheel.package_directories,
    )
    directories: set[Path] = {
        layout.package_root,
        *(
            layout.package_root.joinpath(*PurePosixPath(relative).parts)
            for relative in package_directories
        ),
    }
    for dependency in dependencies:
        # A second, unchecked enumeration could admit a redirected directory
        # or extra source between dependency authentication and importer setup.
        current = _capture_dependency_tree(
            dependency.path, dependency.module_name, directories=directories
        )
        if current != dependency.tree_state:
            _fail(f"authenticated {dependency.module_name} source tree changed before import")
    return tuple(sorted(directories, key=os.fspath))


class _AuthenticatedNativePackageFinder:
    """Expose the one inspected native spec and source-only package siblings."""

    def __init__(
        self, package_root: Path, native_spec: importlib.machinery.ModuleSpec
    ) -> None:
        self._native_spec = native_spec
        self._sources = importlib.machinery.FileFinder(
            str(package_root),
            (importlib.machinery.SourceFileLoader, importlib.machinery.SOURCE_SUFFIXES),
        )

    def find_spec(
        self, fullname: str, target: object = None
    ) -> importlib.machinery.ModuleSpec | None:
        if fullname == NATIVE_MODULE_NAME:
            return self._native_spec
        return self._sources.find_spec(fullname, target)

    def invalidate_caches(self) -> None:
        self._sources.invalidate_caches()


def load_from_trusted_specs(
    *,
    wheel: WheelPreflight,
    layout: InstalledLayout,
    package_spec: importlib.machinery.ModuleSpec,
    native_spec: importlib.machinery.ModuleSpec,
    dependencies: Sequence[AuthenticatedDependencyRoot],
    sdk_wheel: WheelPreflight,
    sdk_layout: InstalledLayout,
    sdk_spec: importlib.machinery.ModuleSpec,
) -> tuple[object, object]:
    """Load fixed dependencies, extension, and package without meta-path hooks."""

    reject_preseeded_modules()
    if (
        wheel.owner != NATIVE_OWNER
        or layout.owner != NATIVE_OWNER
        or sdk_wheel.owner != SDK_OWNER
        or sdk_layout.owner != SDK_OWNER
        or layout.site_root != sdk_layout.site_root
    ):
        _fail(
            "import requires both fixed wheel owners in the same private site-packages"
        )
    if wheel.metadata_version != sdk_wheel.metadata_version:
        _fail("native and SDK wheel versions must match")
    if type(sdk_spec.loader) is not importlib.machinery.SourceFileLoader:
        _fail("trusted SDK spec lost SourceFileLoader")
    if len(dependencies) != 2 or tuple(
        dependency.module_name for dependency in dependencies
    ) != ("norito", "iroha_torii_client"):
        _fail("package initializer requires exactly two authenticated dependencies")
    dependency_specs = tuple(
        _trusted_dependency_spec(dependency) for dependency in dependencies
    )
    dependency_names = tuple(
        name
        for dependency in dependencies
        for name in tuple(sys.modules)
        if name == dependency.module_name
        or name.startswith(f"{dependency.module_name}.")
    )
    if dependency_names:
        _fail(
            "privacy wheel verification rejects preseeded dependency modules: "
            + ", ".join(sorted(dependency_names))
        )
    package_loader = package_spec.loader
    native_loader = native_spec.loader
    if not isinstance(package_loader, importlib.machinery.SourceFileLoader):
        _fail("trusted package spec lost SourceFileLoader")
    if not isinstance(native_loader, importlib.machinery.ExtensionFileLoader):
        _fail("trusted native spec lost ExtensionFileLoader")

    original_path = tuple(sys.path)
    original_meta_path = tuple(sys.meta_path)
    original_path_hooks = tuple(sys.path_hooks)
    original_importer_cache = dict(sys.path_importer_cache)
    original_dont_write_bytecode = sys.dont_write_bytecode
    try:
        sys.dont_write_bytecode = True
        authenticated_paths = [
            *(str(dependency.path) for dependency in dependencies),
            str(layout.site_root),
        ]
        sys.path[:] = authenticated_paths + [
            path for path in original_path if path not in authenticated_paths
        ]
        sys.meta_path[:] = [
            importlib.machinery.BuiltinImporter,
            importlib.machinery.FrozenImporter,
            importlib.machinery.PathFinder,
        ]
        source_loader_details = (
            (
                importlib.machinery.SourceFileLoader,
                importlib.machinery.SOURCE_SUFFIXES,
            ),
        )
        general_loader_details = (
            (
                importlib.machinery.ExtensionFileLoader,
                importlib.machinery.EXTENSION_SUFFIXES,
            ),
            (
                importlib.machinery.SourceFileLoader,
                importlib.machinery.SOURCE_SUFFIXES,
            ),
            (
                importlib.machinery.SourcelessFileLoader,
                importlib.machinery.BYTECODE_SUFFIXES,
            ),
        )
        sys.path_hooks[:] = [
            zipimport.zipimporter,
            importlib.machinery.FileFinder.path_hook(*general_loader_details),
        ]
        sys.path_importer_cache.clear()
        sys.path_importer_cache[str(layout.site_root)] = importlib.machinery.FileFinder(
            str(layout.site_root),
            *general_loader_details,
        )
        for source_directory in (
            *_authenticated_source_directories(
                wheel,
                layout,
                dependencies,
            ),
            *_authenticated_source_directories(sdk_wheel, sdk_layout, ()),
        ):
            sys.path_importer_cache[str(source_directory)] = (
                importlib.machinery.FileFinder(
                    str(source_directory),
                    *source_loader_details,
                )
            )
        # The package's canonical loader discovers its own extension through
        # PathFinder. Return only the already inspected native spec; a general
        # extension finder here could select an uninspected suffix or sibling.
        sys.path_importer_cache[str(layout.package_root)] = (
            _AuthenticatedNativePackageFinder(layout.package_root, native_spec)
        )
        _assert_unique_distribution_origin(wheel, layout)
        _assert_unique_distribution_origin(sdk_wheel, sdk_layout)
        package = importlib.util.module_from_spec(package_spec)
        sys.modules[PACKAGE_NAME] = package
        package_loader.exec_module(package)
        load_native = getattr(package, "load_crypto_extension", None)
        if not callable(load_native):
            _fail("authenticated native owner must provide load_crypto_extension")
        native = load_native()
        owned_native_spec = getattr(native, "__spec__", None)
        if not isinstance(owned_native_spec, importlib.machinery.ModuleSpec):
            _fail("owned native module must retain its authenticated import spec")
        if (
            type(owned_native_spec.loader) is not type(native_loader)
            or not isinstance(
                owned_native_spec.loader, importlib.machinery.ExtensionFileLoader
            )
            or owned_native_spec.name != native_spec.name
            or owned_native_spec.loader.name != native_loader.name
            or not isinstance(owned_native_spec.loader.path, str)
            or Path(owned_native_spec.loader.path) != Path(native_loader.path)
            or owned_native_spec.loader_state is not None
            or owned_native_spec.submodule_search_locations is not None
            or _spec_origin(owned_native_spec, NATIVE_MODULE_NAME) != layout.native_path
        ):
            _fail(
                "owned native module does not match the authenticated extension descriptor"
            )
        _assert_loaded_module(
            module=native,
            spec=owned_native_spec,
            expected_name=NATIVE_MODULE_NAME,
            expected_path=layout.native_path,
        )
        for dependency, dependency_spec in zip(
            dependencies, dependency_specs, strict=True
        ):
            dependency_loader = dependency_spec.loader
            if not isinstance(dependency_loader, importlib.machinery.SourceFileLoader):
                _fail("authenticated dependency spec lost SourceFileLoader")
            module = importlib.util.module_from_spec(dependency_spec)
            sys.modules[dependency.module_name] = module
            dependency_loader.exec_module(module)
            _assert_loaded_module(
                module=module,
                spec=dependency_spec,
                expected_name=dependency.module_name,
                expected_path=dependency.initializer_path,
            )

        sdk = importlib.util.module_from_spec(sdk_spec)
        sys.modules[SDK_OWNER.package] = sdk
        sdk_spec.loader.exec_module(sdk)
        _assert_loaded_module(
            module=sdk,
            spec=sdk_spec,
            expected_name=SDK_OWNER.package,
            expected_path=sdk_layout.package_path,
        )
        if getattr(sdk, "__version__", None) != sdk_wheel.metadata_version:
            _fail("iroha_python observed a version outside authenticated METADATA")
        _assert_unique_distribution_origin(sdk_wheel, sdk_layout)
        _assert_loaded_module(
            module=package,
            spec=package_spec,
            expected_name=PACKAGE_NAME,
            expected_path=layout.package_path,
        )
        _assert_loaded_module(
            module=native,
            spec=owned_native_spec,
            expected_name=NATIVE_MODULE_NAME,
            expected_path=layout.native_path,
        )
        if getattr(package, "__version__", None) != wheel.metadata_version:
            _fail("iroha_native observed a version outside authenticated METADATA")
        _assert_unique_distribution_origin(wheel, layout)
        for dependency in dependencies:
            assert_expected_file_seal(
                dependency.initializer_path,
                dependency.initializer_seal,
                label=f"authenticated {dependency.module_name} initializer",
                max_bytes=MAX_MEMBER_BYTES,
            )
            if (
                _capture_dependency_tree(
                    dependency.path,
                    dependency.module_name,
                )
                != dependency.tree_state
            ):
                _fail(
                    f"authenticated {dependency.module_name} source tree "
                    "changed during package import"
                )
        return package, native
    except BaseException:
        for name in tuple(sys.modules):
            if any(
                name == owner.package or name.startswith(f"{owner.package}.")
                for owner in (NATIVE_OWNER, SDK_OWNER)
            ) or any(
                name == dependency.module_name
                or name.startswith(f"{dependency.module_name}.")
                for dependency in dependencies
            ):
                sys.modules.pop(name, None)
        raise
    finally:
        sys.dont_write_bytecode = original_dont_write_bytecode
        sys.path[:] = original_path
        sys.meta_path[:] = original_meta_path
        sys.path_hooks[:] = original_path_hooks
        sys.path_importer_cache.clear()
        sys.path_importer_cache.update(original_importer_cache)


def assert_no_python_runtime_dependency(dependencies: str) -> None:
    """Reject explicit CPython runtime linkage in a Darwin extension."""

    lowered = dependencies.lower()
    if (
        re.search(r"python(?:[0-9]+(?:\.[0-9]+)*[a-z]*)?\.framework", lowered)
        or "libpython" in lowered
    ):
        _fail("Darwin native wheel must not depend on Python.framework or libpython")


def _darwin_dependency_output(native_path: Path) -> str:
    otool = Path("/usr/bin/otool")
    if not otool.is_file() or not os.access(otool, os.X_OK):
        _fail("Darwin installed-wheel verification requires otool")
    try:
        return subprocess.run(
            [str(otool), "-L", str(native_path)],
            check=True,
            capture_output=True,
            text=True,
            timeout=30,
        ).stdout
    except (OSError, subprocess.SubprocessError) as error:
        _fail(f"otool failed while inspecting the installed native module: {error}")


def verify_current_environment(
    environment_root: Path,
    wheel_path: Path,
    expected_wheel_seal: str | FileSeal,
    norito_root: Path,
    torii_root: Path,
    sdk_wheel_path: Path,
    expected_sdk_wheel_seal: str | FileSeal,
    *,
    site_roots: Iterable[Path] | None = None,
    platform_name: str | None = None,
    dependency_output: str | None = None,
    extension_suffixes: Sequence[str] | None = None,
) -> Path:
    """Preflight the wheel, load its extension, and verify post-load state."""

    environment_root = _canonical_directory(environment_root, "private venv")
    if Path(sys.prefix).resolve(strict=True) != environment_root:
        _fail("installed-wheel verifier is not running in the private venv")
    dependencies = authenticate_dependency_roots(
        environment_root=environment_root,
        norito_root=norito_root,
        torii_root=torii_root,
    )

    # This rejection and every wheel check intentionally precede package import.
    reject_preseeded_modules()
    wheel = preflight_wheel(
        wheel_path,
        expected_wheel_seal,
        extension_suffixes=extension_suffixes,
    )
    sdk_wheel = preflight_wheel(
        sdk_wheel_path, expected_sdk_wheel_seal, owner=SDK_OWNER
    )
    discovered_site_roots = (
        {
            Path(path)
            for path in (
                *site.getsitepackages(),
                sysconfig.get_paths()["purelib"],
                sysconfig.get_paths()["platlib"],
            )
        }
        if site_roots is None
        else set(site_roots)
    )
    layout = derive_installed_layout(
        environment_root=environment_root,
        site_roots=discovered_site_roots,
        wheel=wheel,
    )
    sdk_layout = derive_installed_layout(
        environment_root=environment_root,
        site_roots=discovered_site_roots,
        wheel=sdk_wheel,
    )
    sdk_before = verify_installed_files(sdk_wheel, sdk_layout)
    installed_before = verify_installed_files(wheel, layout)
    selected_platform = sys.platform if platform_name is None else platform_name
    if selected_platform == "darwin":
        if layout.native_path is None or installed_before.native is None:
            _fail("native owner has no installed extension")
        output = (
            _darwin_dependency_output(layout.native_path)
            if dependency_output is None
            else dependency_output
        )
        # A linked CPython framework may crash the interpreter during module
        # initialization. Inspect the sealed extension before executing it.
        assert_no_python_runtime_dependency(output)
        assert_expected_file_seal(
            layout.native_path,
            installed_before.native.seal,
            label=NATIVE_MODULE_NAME,
            max_bytes=MAX_MEMBER_BYTES,
        )
    package_spec, native_spec = trusted_import_specs(layout)
    load_from_trusted_specs(
        wheel=wheel,
        layout=layout,
        package_spec=package_spec,
        native_spec=native_spec,
        dependencies=dependencies,
        sdk_wheel=sdk_wheel,
        sdk_layout=sdk_layout,
        sdk_spec=trusted_package_spec(sdk_layout),
    )
    sdk_after = verify_installed_files(sdk_wheel, sdk_layout)
    if sdk_after.files != sdk_before.files:
        _fail("iroha_python package or dist-info changed while it was imported")
    installed_after = verify_installed_files(wheel, layout)
    if installed_after.files != installed_before.files:
        _fail("iroha_native package or dist-info changed while it was imported")

    if layout.native_path is None or installed_after.native is None:
        _fail("native owner has no installed extension")
    # Re-authenticate the path after all archive-derived and loader operations.
    assert_expected_file_seal(
        wheel.path,
        wheel.seal,
        label="fresh private wheel",
        max_bytes=MAX_WHEEL_BYTES,
    )
    assert_expected_file_seal(
        sdk_wheel.path,
        sdk_wheel.seal,
        label="fresh private SDK wheel",
        max_bytes=MAX_WHEEL_BYTES,
    )
    if layout.native_path is None:
        _fail("native owner has no installed extension")
    return layout.native_path


def dependency_sources(
    root: Path, owner: WheelOwner, destination: Path | None = None,
) -> dict[str, WheelMember]:
    """Project only the maintained build inputs and package modules into a fresh tree."""
    if owner not in DEPENDENCY_OWNERS:
        _fail("unexpected local dependency owner")
    norito = owner == NORITO_OWNER
    project = _canonical_directory(
        root / "python" / ("norito_py" if norito else owner.package), "dependency project"
    )
    package = _canonical_directory(project / "src/norito" if norito else project, "dependency package")
    # Both packages are flat. In particular, the Torii package root also
    # contains tests, caches and local build outputs that are not modules.
    files = [project / "README.md", project / "pyproject.toml"]
    if norito:
        files.append(project / "LICENSE")
    files.extend(sorted(package.glob("*.py")))
    if len(files) > MAX_ARCHIVE_MEMBERS or package / "__init__.py" not in files:
        _fail("dependency source inventory is incomplete or exceeds its file bound")
    if destination is not None:
        destination.mkdir(mode=0o700)
    members = {}
    total = 0
    for path in files:
        raw, seal = _read_stable_regular_file(
            path, label="dependency build input",
            max_bytes=min(MAX_MEMBER_BYTES, MAX_TOTAL_UNCOMPRESSED_BYTES - total),
            allow_empty=True,
        )
        total += len(raw)
        if path.suffix == ".py":
            name = f"{owner.package}/{path.name}"
            members[name] = WheelMember(name, seal.sha256, seal.size)
        if destination is not None:
            target = destination / path.relative_to(project)
            target.parent.mkdir(parents=True, exist_ok=True)
            with target.open("xb") as stream:
                stream.write(raw)
    return members


def check_dependency_members(
    owner: WheelOwner, members: tuple[WheelMember, ...], expected: dict[str, WheelMember],
) -> None:
    """Require an exact one-to-one byte match for the checkout's package modules."""
    if (owner not in DEPENDENCY_OWNERS or owner.initializer not in expected
            or len(members) != len(expected) or {m.name: m for m in members} != expected):
        _fail(f"{owner.package} wheel differs from its source modules")


def _norito_command(layout: InstalledLayout) -> tuple[str, StableFile]:
    """Reproduce only pip's declared launcher and derive its RECORD path from the venv."""
    from pip._internal.operations.install.wheel import PipScriptMaker

    scripts = _canonical_directory(Path(sysconfig.get_path("scripts")), "venv scripts")
    if scripts.parent != Path(sys.prefix) or not layout.site_root.is_relative_to(scripts.parent):
        _fail("Norito command escaped the private environment")
    name = "norito-dump.exe" if os.name == "nt" else "norito-dump"
    path = scripts / name
    raw, seal = _read_stable_regular_file(path, label="Norito command", max_bytes=MAX_MEMBER_BYTES)
    if os.name != "nt" and not seal.mode & stat.S_IXUSR:
        _fail("Norito command is not executable")
    with tempfile.TemporaryDirectory() as tmp:
        maker = PipScriptMaker(None, tmp)
        maker.clobber = maker.set_mode = True
        maker.variants = {""}
        command = Path(tmp) / name
        if maker.make(NORITO_ENTRY) != [str(command)] or command.read_bytes() != raw:
            _fail("Norito command differs from pip's declared launcher")
    return Path(os.path.relpath(path, layout.site_root)).as_posix(), StableFile(path, seal)


def dependency_wheels(
    root: Path, private: Path, *, install: bool,
) -> tuple[str, tuple[WheelPreflight, ...]]:
    """Verify the installation, returning the original file pin and both sealed archives."""
    if not sys.flags.isolated or not sys.dont_write_bytecode or sys.prefix == sys.base_prefix:
        _fail("local dependency verification requires isolated -I -B private Python")
    os.environ["SOURCE_DATE_EPOCH"] = "315532800"  # reproducible pip launchers on Windows
    environment = _canonical_directory(Path(sys.prefix), "private venv")
    _canonical_directory(root, "dependency source root")
    _canonical_directory(private.parent, "private dependency parent")
    if install:
        private.mkdir(mode=0o700)
    _canonical_directory(private, "private dependency directory")
    output = private / "wheels"
    if install:
        output.mkdir(mode=0o700)
    _canonical_directory(output, "dependency wheels")
    pip = [sys.executable, "-I", "-B", "-m", "pip", "--isolated",
           "--disable-pip-version-check", "--no-input", "--no-cache-dir"]
    offline = ["--no-index", "--no-deps"]
    options = dict(cwd=private, env=dict(os.environ, PIP_CONFIG_FILE=os.devnull),
                   stdout=sys.stderr, check=True)
    expected = {
        owner: dependency_sources(root, owner, private / owner.package if install else None)
        for owner in DEPENDENCY_OWNERS
    }
    if install:
        subprocess.run([*pip, "wheel", *offline, "--no-build-isolation", "--wheel-dir", output,
                        *(private / owner.package for owner in DEPENDENCY_OWNERS)], **options)

    names = {NORITO_OWNER: "iroha_norito-0.1.0-py3-none-any.whl",
             TORII_OWNER: "iroha_torii_client-0.0.1-py3-none-any.whl"}
    if {p.name for p in output.iterdir()} != set(names.values()):
        _fail("expected exactly the Norito and Torii dependency wheels")
    wheels = []
    for owner, name in names.items():
        path = output / name
        wheel = preflight_wheel(path, seal_wheel(path), owner=owner)
        if wheel.dist_info_root != name.removesuffix("-py3-none-any.whl") + ".dist-info":
            _fail("dependency wheel identity disagrees with its filename")
        check_dependency_members(owner, wheel.package_members, expected[owner])
        wheels.append(wheel)
    if install:
        subprocess.run([*pip, "install", *offline, "--no-compile", "--force-reinstall",
                        *(wheel.path for wheel in wheels)], **options)

    roots = {Path(p) for p in (*site.getsitepackages(), sysconfig.get_path("purelib"),
                               sysconfig.get_path("platlib"))}
    pin = hashlib.sha256()
    for wheel in wheels:
        layout = derive_installed_layout(environment_root=environment, site_roots=roots, wheel=wheel)
        installed = verify_installed_files(wheel, layout)
        _assert_unique_distribution_origin(wheel, layout)
        trusted_package_spec(layout)
        actual = importlib.machinery.PathFinder.find_spec(wheel.owner.package)
        if actual is None or _spec_origin(actual, wheel.owner.package) != layout.package_path:
            _fail("dependency import is shadowed outside the installed wheel")
        assert_expected_file_seal(wheel.path, wheel.seal, label="dependency wheel", max_bytes=MAX_WHEEL_BYTES)
        for stable in (StableFile(wheel.path, wheel.seal), *installed.files):
            pin.update(os.fsencode(stable.path) + b"\0" + stable.seal.render().encode() + b"\0")
    return pin.hexdigest(), tuple(wheels)


def main() -> int:
    if sys.argv[1:2] in (["--install-dependencies"], ["--check-dependencies"]):
        install = sys.argv[1] == "--install-dependencies"
        if len(sys.argv) != (4 if install else 5):
            raise SystemExit("expected dependency source root, private directory and (for check) pin")
        try:
            pin, _ = dependency_wheels(Path(sys.argv[2]), Path(sys.argv[3]), install=install)
            if install:
                print(pin)
            elif pin != sys.argv[4]:
                _fail("installed dependency pin changed during SDK tests")
        except (OSError, VerificationError, subprocess.CalledProcessError) as error:
            print(f"error: {error}", file=sys.stderr)
            return 1
        return 0
    if len(sys.argv) == 3 and sys.argv[1] == "--seal":
        try:
            seal = seal_wheel(Path(sys.argv[2]))
        except (OSError, VerificationError) as error:
            print(f"error: {error}", file=sys.stderr)
            return 1
        print(seal.render())
        return 0
    if len(sys.argv) == 5 and sys.argv[1] == "--preflight":
        try:
            owner = {"native": NATIVE_OWNER, "sdk": SDK_OWNER}.get(sys.argv[2])
            if owner is None:
                _fail("preflight requires an explicit native or sdk owner")
            wheel = preflight_wheel(Path(sys.argv[3]), sys.argv[4], owner=owner)
        except (OSError, VerificationError) as error:
            print(f"error: {error}", file=sys.stderr)
            return 1
        print(wheel.path)
        return 0
    if len(sys.argv) != 8:
        raise SystemExit(
            "usage: verify_privacy_python_wheel.py "
            "--seal WHEEL | --preflight native|sdk WHEEL SEAL | "
            "VENV NATIVE_WHEEL NATIVE_SEAL NORITO_ROOT TORII_ROOT SDK_WHEEL SDK_SEAL"
        )
    try:
        native_path = verify_current_environment(
            Path(sys.argv[1]),
            Path(sys.argv[2]),
            sys.argv[3],
            Path(sys.argv[4]),
            Path(sys.argv[5]),
            Path(sys.argv[6]),
            sys.argv[7],
        )
    except (OSError, VerificationError) as error:
        print(f"error: {error}", file=sys.stderr)
        return 1
    print(native_path)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
