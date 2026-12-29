#!/usr/bin/env python3
"""Own and fingerprint one reusable authenticated Cargo target directory.

The persistent marker binds a target directory to one caller-supplied session,
source commit, source root, and source/target directory identities.  A separate
exclusive lease rejects concurrent invocations while allowing sequential Cargo
lanes from the same job to reuse ordinary build artifacts.
"""

from __future__ import annotations

import hashlib
import json
import os
import re
import secrets
import stat
import unicodedata
from dataclasses import dataclass
from pathlib import Path
from typing import Any


MARKER_NAME = ".iroha-authenticated-cargo-target.v1.json"
LEASE_NAME = ".iroha-authenticated-cargo-target.active.v1.json"
MARKER_SCHEMA_VERSION = 1
TARGET_SESSION = re.compile(r"[0-9a-f]{64}\Z")
LOWER_COMMIT = re.compile(r"[0-9a-f]{40}\Z")
MAX_CONTROL_FILE_BYTES = 16 * 1024
MAX_TARGET_RECORDS = 500_000
MAX_TARGET_FILE_BYTES = 16 * 1024 * 1024 * 1024
MAX_TARGET_TREE_BYTES = 128 * 1024 * 1024 * 1024
MAX_TARGET_PATH_BYTES = 4096
MAX_TARGET_PATH_DEPTH = 128
_STABLE_STAT_FIELDS = (
    "st_dev",
    "st_ino",
    "st_mode",
    "st_nlink",
    "st_size",
    "st_mtime_ns",
    "st_ctime_ns",
)


@dataclass(frozen=True)
class TargetFingerprint:
    """Portable content identity and hardlink accounting for a target tree."""

    sha256: str
    records: int
    files: int
    bytes: int
    hardlink_sets: int
    hardlinked_files: int


@dataclass
class TargetLease:
    """Held exclusive access and persistent provenance for one target root."""

    root: Path
    root_identity: tuple[int, int]
    source_root: Path
    source_root_identity: tuple[int, int]
    source_commit: str
    session: str
    marker_payload: bytes
    marker_identity: tuple[int, ...]
    lease_payload: bytes
    lease_identity: tuple[int, ...]
    reused: bool
    windows_paths: bool
    created_root: bool
    released: bool = False

    def verify(self) -> None:
        """Reauthenticate the target root, marker, lease, and source root."""

        _require_directory_identity(
            self.root,
            self.root_identity,
            label="Cargo target root",
            private=True,
        )
        _require_directory_identity(
            self.source_root,
            self.source_root_identity,
            label="source root",
            private=False,
        )
        marker = _read_stable_file(
            self.root / MARKER_NAME,
            label="Cargo target provenance marker",
            maximum=MAX_CONTROL_FILE_BYTES,
        )
        if marker[0] != self.marker_payload or marker[1] != self.marker_identity:
            raise ValueError("Cargo target provenance marker changed")
        lease = _read_stable_file(
            self.root / LEASE_NAME,
            label="Cargo target exclusive lease",
            maximum=MAX_CONTROL_FILE_BYTES,
        )
        if lease[0] != self.lease_payload or lease[1] != self.lease_identity:
            raise ValueError("Cargo target exclusive lease changed")

    def fingerprint(self) -> TargetFingerprint:
        """Verify provenance and hash the bounded, link-safe build tree."""

        self.verify()
        result = _target_tree_fingerprint(
            self.root,
            expected_identity=self.root_identity,
            windows_paths=self.windows_paths,
        )
        self.verify()
        return result

    def provenance_json(self) -> dict[str, Any]:
        """Return the stable public provenance carried into lane evidence."""

        marker = json.loads(self.marker_payload.decode("utf-8"))
        return {
            "marker": MARKER_NAME,
            "marker_schema_version": MARKER_SCHEMA_VERSION,
            "marker_sha256": hashlib.sha256(self.marker_payload).hexdigest(),
            "reused": self.reused,
            "root": str(self.root),
            "root_identity": _identity_json(self.root_identity),
            "session": self.session,
            "source_commit": marker["source_commit"],
            "source_root": marker["source_root"],
            "source_root_identity": marker["source_root_identity"],
        }

    def release(self) -> None:
        """Remove only the still-authenticated invocation lease."""

        if self.released:
            return
        self.verify()
        lease = self.root / LEASE_NAME
        before = lease.lstat()
        if _stat_identity(before) != self.lease_identity or before.st_nlink != 1:
            raise ValueError("Cargo target exclusive lease changed before release")
        os.unlink(lease)
        if os.path.lexists(lease):
            raise ValueError("Cargo target exclusive lease survived release")
        _require_directory_identity(
            self.root,
            self.root_identity,
            label="Cargo target root",
            private=True,
        )
        _sync_directory(self.root)
        self.released = True

    def abort_initialization(self) -> None:
        """Best-effort removal of a newly created, otherwise empty target root."""

        if self.released or not self.created_root:
            return
        self.verify()
        if tuple(sorted(os.listdir(self.root))) != (LEASE_NAME, MARKER_NAME):
            raise ValueError("new Cargo target acquired contents before child execution")
        lease_path = self.root / LEASE_NAME
        marker_path = self.root / MARKER_NAME
        os.unlink(lease_path)
        marker = marker_path.lstat()
        if _stat_identity(marker) != self.marker_identity:
            raise ValueError("Cargo target provenance marker changed before rollback")
        os.unlink(marker_path)
        if os.listdir(self.root):
            raise ValueError("new Cargo target changed before rollback")
        os.rmdir(self.root)
        self.released = True


def assert_no_ancestor_cargo_config(start: Path) -> None:
    """Reject Cargo's implicit hierarchical config inputs above a child cwd."""

    start = _canonical_directory(start, label="Cargo child working directory")
    for ancestor in (start, *start.parents):
        cargo_directory = ancestor / ".cargo"
        if os.path.lexists(cargo_directory):
            metadata = cargo_directory.lstat()
            if (
                cargo_directory.is_symlink()
                or _is_reparse_point(metadata)
                or not stat.S_ISDIR(metadata.st_mode)
            ):
                raise ValueError(
                    f"Cargo config ancestor is a link or special entry: {cargo_directory}"
                )
            for name in ("config", "config.toml"):
                candidate = cargo_directory / name
                if os.path.lexists(candidate):
                    raise ValueError(
                        "implicit Cargo ancestor configuration is forbidden: "
                        f"{candidate}"
                    )


def validate_target_session(value: str) -> str:
    """Require the fixed-width digest form used by authenticated adapters."""

    if not isinstance(value, str) or TARGET_SESSION.fullmatch(value) is None:
        raise ValueError("--target-session must be a lowercase 64-character SHA-256")
    return value


def fingerprint_json(value: TargetFingerprint) -> dict[str, Any]:
    """Render a target fingerprint for JSON evidence."""

    return {
        "bytes": value.bytes,
        "files": value.files,
        "hardlink_sets": value.hardlink_sets,
        "hardlinked_files": value.hardlinked_files,
        "records": value.records,
        "sha256": value.sha256,
    }


def normalized_target_path(path: Path) -> Path:
    """Return an absent-or-existing normalized target under a canonical parent."""

    return _normalized_child_path(path, label="--target-dir")


def acquire_target(
    path: Path,
    *,
    source_root: Path,
    source_commit: str,
    session: str,
    windows_paths: bool = False,
) -> TargetLease:
    """Initialize or reopen a target, then acquire its exclusive invocation lease."""

    session = validate_target_session(session)
    if LOWER_COMMIT.fullmatch(source_commit) is None:
        raise ValueError("source commit must be a lowercase 40-character commit")
    source_root = _canonical_directory(source_root, label="source root")
    source_identity = _directory_identity(source_root)
    root = normalized_target_path(path)
    if _same_path(root, Path(root.anchor)):
        raise ValueError("--target-dir must be non-root")

    reused = os.path.lexists(root)
    if not reused:
        try:
            os.mkdir(root, 0o700)
        except FileExistsError as error:
            raise ValueError(
                "Cargo target appeared during exclusive initialization"
            ) from error
    root_identity = _directory_identity(root)
    _require_directory_identity(
        root,
        root_identity,
        label="Cargo target root",
        private=True,
    )
    expected_marker = {
        "schema_version": MARKER_SCHEMA_VERSION,
        "session": session,
        "source_commit": source_commit,
        "source_root": str(source_root),
        "source_root_identity": _identity_json(source_identity),
        "target_root_identity": _identity_json(root_identity),
    }
    expected_payload = _canonical_json_bytes(expected_marker) + b"\n"
    marker_path = root / MARKER_NAME
    if reused:
        try:
            marker_payload, marker_identity = _read_stable_file(
                marker_path,
                label="Cargo target provenance marker",
                maximum=MAX_CONTROL_FILE_BYTES,
            )
        except FileNotFoundError as error:
            raise ValueError(
                "preplanted Cargo target lacks the exclusive provenance marker"
            ) from error
        try:
            marker_document = json.loads(marker_payload.decode("utf-8"))
        except (UnicodeDecodeError, json.JSONDecodeError) as error:
            raise ValueError("Cargo target provenance marker is invalid") from error
        if marker_document != expected_marker or marker_payload != expected_payload:
            raise ValueError(
                "Cargo target provenance marker has the wrong session or root identity"
            )
    else:
        if tuple(os.listdir(root)):
            raise ValueError(
                "new Cargo target was not empty during exclusive initialization"
            )
        marker_identity = _write_exclusive(marker_path, expected_payload)
        if tuple(sorted(os.listdir(root))) != (MARKER_NAME,):
            raise ValueError(
                "new Cargo target was modified during exclusive initialization"
            )
        marker_payload = expected_payload
        _sync_directory(root)

    lease_token = secrets.token_hex(32)
    lease_payload = _canonical_json_bytes(
        {
            "schema_version": MARKER_SCHEMA_VERSION,
            "session": session,
            "target_root_identity": _identity_json(root_identity),
            "token": lease_token,
        }
    ) + b"\n"
    try:
        lease_identity = _write_exclusive(root / LEASE_NAME, lease_payload)
    except FileExistsError as error:
        raise ValueError(
            "Cargo target is preplanted or already in concurrent use"
        ) from error
    _sync_directory(root)
    lease = TargetLease(
        root=root,
        root_identity=root_identity,
        source_root=source_root,
        source_root_identity=source_identity,
        source_commit=source_commit,
        session=session,
        marker_payload=marker_payload,
        marker_identity=marker_identity,
        lease_payload=lease_payload,
        lease_identity=lease_identity,
        reused=reused,
        windows_paths=windows_paths,
        created_root=not reused,
    )
    lease.verify()
    return lease


def _canonical_json_bytes(value: Any) -> bytes:
    return json.dumps(
        value, ensure_ascii=False, sort_keys=True, separators=(",", ":")
    ).encode("utf-8")


def _identity_json(identity: tuple[int, int]) -> dict[str, int]:
    return {"device": identity[0], "inode": identity[1]}


def _stat_identity(value: os.stat_result) -> tuple[int, ...]:
    return tuple(int(getattr(value, field)) for field in _STABLE_STAT_FIELDS)


def _entry_identity(value: os.stat_result) -> tuple[int, int]:
    return int(value.st_dev), int(value.st_ino)


def _directory_identity(path: Path) -> tuple[int, int]:
    metadata = path.lstat()
    if (
        path.is_symlink()
        or _is_reparse_point(metadata)
        or not stat.S_ISDIR(metadata.st_mode)
    ):
        raise ValueError(f"expected a link-free directory: {path}")
    return _entry_identity(metadata)


def _same_path(left: Path, right: Path) -> bool:
    return os.path.normcase(str(left)) == os.path.normcase(str(right))


def _canonical_directory(path: Path, *, label: str) -> Path:
    absolute = path.absolute()
    resolved = absolute.resolve(strict=True)
    if not _same_path(absolute, resolved):
        raise ValueError(f"{label} must be a canonical path")
    _directory_identity(resolved)
    return resolved


def _normalized_child_path(path: Path, *, label: str) -> Path:
    absolute = path.absolute()
    if absolute.name in ("", ".", ".."):
        raise ValueError(f"{label} must name a non-root directory")
    parent = _canonical_directory(absolute.parent, label=f"{label} parent")
    normalized = parent / absolute.name
    if not _same_path(absolute, normalized):
        raise ValueError(f"{label} must be a normalized path")
    return normalized


def _require_directory_identity(
    path: Path,
    expected: tuple[int, int],
    *,
    label: str,
    private: bool,
) -> None:
    metadata = path.lstat()
    if (
        path.is_symlink()
        or _is_reparse_point(metadata)
        or not stat.S_ISDIR(metadata.st_mode)
        or _entry_identity(metadata) != expected
    ):
        raise ValueError(f"{label} changed identity")
    if private and os.name != "nt":
        if hasattr(os, "geteuid") and metadata.st_uid != os.geteuid():
            raise ValueError(f"{label} is not owned by the current user")
        if stat.S_IMODE(metadata.st_mode) != 0o700:
            raise ValueError(f"{label} permissions must be 0700")


def _is_reparse_point(metadata: os.stat_result) -> bool:
    attributes = int(getattr(metadata, "st_file_attributes", 0))
    flag = int(getattr(stat, "FILE_ATTRIBUTE_REPARSE_POINT", 0))
    return bool(flag and attributes & flag)


def _write_exclusive(path: Path, payload: bytes) -> tuple[int, ...]:
    flags = os.O_WRONLY | os.O_CREAT | os.O_EXCL | getattr(os, "O_CLOEXEC", 0)
    flags |= getattr(os, "O_NOFOLLOW", 0)
    descriptor = os.open(path, flags, 0o600)
    try:
        opened = os.fstat(descriptor)
        if not stat.S_ISREG(opened.st_mode) or opened.st_nlink != 1:
            raise ValueError(f"exclusive control file is unsafe: {path}")
        view = memoryview(payload)
        while view:
            written = os.write(descriptor, view)
            if written <= 0:
                raise OSError("control-file write did not make progress")
            view = view[written:]
        os.fsync(descriptor)
        after = os.fstat(descriptor)
    finally:
        os.close(descriptor)
    named = path.lstat()
    if _stat_identity(after) != _stat_identity(named):
        raise ValueError(f"exclusive control file changed while created: {path}")
    return _stat_identity(after)


def _read_stable_file(
    path: Path, *, label: str, maximum: int
) -> tuple[bytes, tuple[int, ...]]:
    before = path.lstat()
    if (
        path.is_symlink()
        or _is_reparse_point(before)
        or not stat.S_ISREG(before.st_mode)
        or before.st_nlink != 1
        or before.st_size <= 0
        or before.st_size > maximum
    ):
        raise ValueError(f"{label} must be a bounded singly linked regular file")
    flags = os.O_RDONLY | getattr(os, "O_CLOEXEC", 0) | getattr(os, "O_NOFOLLOW", 0)
    descriptor = os.open(path, flags)
    try:
        opened = os.fstat(descriptor)
        if _stat_identity(opened) != _stat_identity(before):
            raise ValueError(f"{label} changed while opened")
        chunks: list[bytes] = []
        observed = 0
        while True:
            chunk = os.read(descriptor, min(1024 * 1024, maximum + 1 - observed))
            if not chunk:
                break
            observed += len(chunk)
            if observed > maximum:
                raise ValueError(f"{label} exceeds its byte limit")
            chunks.append(chunk)
        after = os.fstat(descriptor)
    finally:
        os.close(descriptor)
    named = path.lstat()
    identity = _stat_identity(before)
    if identity != _stat_identity(after) or identity != _stat_identity(named):
        raise ValueError(f"{label} changed while read")
    payload = b"".join(chunks)
    if len(payload) != before.st_size:
        raise ValueError(f"{label} changed length while read")
    return payload, identity


def _bounded_relative_path(relative: str) -> None:
    try:
        encoded = relative.encode("utf-8", errors="strict")
    except UnicodeEncodeError as error:
        raise ValueError("Cargo target path is not canonical UTF-8") from error
    parts = relative.split("/")
    if (
        not relative
        or relative.startswith("/")
        or len(encoded) > MAX_TARGET_PATH_BYTES
        or len(parts) > MAX_TARGET_PATH_DEPTH
        or any(part in ("", ".", "..") for part in parts)
    ):
        raise ValueError(f"Cargo target path is invalid or unbounded: {relative!r}")


def _target_tree_fingerprint(
    root: Path,
    *,
    expected_identity: tuple[int, int],
    windows_paths: bool,
) -> TargetFingerprint:
    """Hash target contents while proving all hardlinks remain inside the tree."""

    _require_directory_identity(
        root, expected_identity, label="Cargo target root", private=True
    )
    digest = hashlib.sha256()
    records = 0
    files = 0
    byte_count = 0
    inode_paths: dict[tuple[int, int], list[str]] = {}
    inode_links: dict[tuple[int, int], int] = {}
    inode_hashes: dict[tuple[int, int], tuple[tuple[int, ...], str]] = {}
    windows_keys: set[str] = set()

    def add_record(record: dict[str, Any]) -> None:
        nonlocal records
        records += 1
        if records > MAX_TARGET_RECORDS:
            raise ValueError("Cargo target contains too many entries")
        digest.update(_canonical_json_bytes(record))
        digest.update(b"\n")

    def register_path(relative: str) -> None:
        _bounded_relative_path(relative)
        if windows_paths:
            key = "/".join(
                unicodedata.normalize("NFC", part).casefold()
                for part in relative.split("/")
            )
            if key in windows_keys:
                raise ValueError(f"Cargo target has a Windows path collision: {relative}")
            windows_keys.add(key)

    def visit(path: Path, relative: str) -> None:
        nonlocal files, byte_count
        register_path(relative)
        before = path.lstat()
        if path.is_symlink() or _is_reparse_point(before):
            raise ValueError(f"Cargo target contains a link or reparse point: {relative}")
        if stat.S_ISDIR(before.st_mode):
            names = tuple(sorted(os.listdir(path)))
            add_record({"kind": "directory", "path": relative})
            for name in names:
                visit(path / name, f"{relative}/{name}")
            after = path.lstat()
            if _stat_identity(before) != _stat_identity(after) or names != tuple(
                sorted(os.listdir(path))
            ):
                raise ValueError(f"Cargo target directory changed while read: {relative}")
            return
        if not stat.S_ISREG(before.st_mode):
            raise ValueError(f"Cargo target contains a special file: {relative}")
        if before.st_size > MAX_TARGET_FILE_BYTES:
            raise ValueError(f"Cargo target file exceeds its byte limit: {relative}")
        identity = _entry_identity(before)
        stable_identity = _stat_identity(before)
        cached = inode_hashes.get(identity)
        if cached is None:
            file_digest = hashlib.sha256()
            flags = os.O_RDONLY | getattr(os, "O_CLOEXEC", 0) | getattr(os, "O_NOFOLLOW", 0)
            descriptor = os.open(path, flags)
            try:
                opened = os.fstat(descriptor)
                if _stat_identity(opened) != stable_identity:
                    raise ValueError(f"Cargo target file changed while opened: {relative}")
                observed = 0
                while True:
                    chunk = os.read(descriptor, 1024 * 1024)
                    if not chunk:
                        break
                    observed += len(chunk)
                    if observed > MAX_TARGET_FILE_BYTES:
                        raise ValueError(
                            f"Cargo target file exceeds its byte limit: {relative}"
                        )
                    file_digest.update(chunk)
                after = os.fstat(descriptor)
            finally:
                os.close(descriptor)
            if observed != before.st_size or _stat_identity(after) != stable_identity:
                raise ValueError(f"Cargo target file changed while read: {relative}")
            if _stat_identity(path.lstat()) != stable_identity:
                raise ValueError(f"Cargo target file was replaced while read: {relative}")
            content_sha256 = file_digest.hexdigest()
            inode_hashes[identity] = (stable_identity, content_sha256)
        else:
            if cached[0] != stable_identity:
                raise ValueError(f"Cargo target hardlink changed while read: {relative}")
            content_sha256 = cached[1]
        inode_paths.setdefault(identity, []).append(relative)
        inode_links.setdefault(identity, int(before.st_nlink))
        if inode_links[identity] != int(before.st_nlink):
            raise ValueError(f"Cargo target hardlink count changed: {relative}")
        files += 1
        byte_count += int(before.st_size)
        if byte_count > MAX_TARGET_TREE_BYTES:
            raise ValueError("Cargo target exceeds its total byte limit")
        add_record(
            {
                "bytes": int(before.st_size),
                "executable": bool(before.st_mode & 0o111),
                "kind": "file",
                "path": relative,
                "sha256": content_sha256,
            }
        )

    root_before = root.lstat()
    root_names = tuple(sorted(os.listdir(root)))
    for name in root_names:
        if name in (MARKER_NAME, LEASE_NAME):
            continue
        visit(root / name, name)
    root_after = root.lstat()
    if (
        _stat_identity(root_before) != _stat_identity(root_after)
        or root_names != tuple(sorted(os.listdir(root)))
        or _entry_identity(root_after) != expected_identity
    ):
        raise ValueError("Cargo target root changed while fingerprinted")

    hardlink_sets = 0
    hardlinked_files = 0
    for identity, paths in inode_paths.items():
        for relative in paths:
            if _stat_identity((root / relative).lstat()) != inode_hashes[identity][0]:
                raise ValueError(
                    f"Cargo target hardlink changed after traversal: {relative}"
                )
        link_count = inode_links[identity]
        if link_count != len(paths):
            raise ValueError(
                "Cargo target hardlink escapes the authenticated target tree: "
                f"{paths[0]}"
            )
        if link_count > 1:
            hardlink_sets += 1
            hardlinked_files += link_count
    return TargetFingerprint(
        sha256=digest.hexdigest(),
        records=records,
        files=files,
        bytes=byte_count,
        hardlink_sets=hardlink_sets,
        hardlinked_files=hardlinked_files,
    )


def _sync_directory(path: Path) -> None:
    if os.name == "nt":
        return
    flags = os.O_RDONLY | getattr(os, "O_CLOEXEC", 0)
    flags |= getattr(os, "O_DIRECTORY", 0)
    descriptor = os.open(path, flags)
    try:
        os.fsync(descriptor)
    finally:
        os.close(descriptor)
