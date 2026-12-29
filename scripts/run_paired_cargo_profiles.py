#!/usr/bin/env python3
"""Define the intended authenticated 48-capture Cargo cold/warm corridor.

Unlike ``profile_cargo_build.py --reuse-target``, this runner keeps one exact
private source/cache/toolchain/process-state snapshot and target inode alive
from each cold capture through its warm mate.  An exclusive cold-final receipt
binds that continuation before the intervening opposite-revision capture.

The ``run`` operation currently loads both strict qualification records and
then fails closed before host discovery, session creation, or Cargo execution
with ``profile_evidence.kernel_write_isolation_unavailable``.  The ``recover``
operation remains available for previously abandoned session state.
"""

from __future__ import annotations

import argparse
import fcntl
import hashlib
import json
import os
import platform
import re
import resource
import selectors
import stat
import subprocess
import sys
import time
from dataclasses import dataclass, field
from pathlib import Path
from typing import Any, BinaryIO, Callable, Sequence

import authenticated_cargo_target as cargo_target
import profile_cargo_build as profile
import run_authenticated_cargo as authenticated


SCRIPT_ROOT = Path(__file__).resolve().parents[1]
PAIR_SCHEMA = "iroha-cargo-cold-warm-pair-v1"
RECEIPT_SCHEMA = "iroha-cargo-cold-final-receipt-v1"
SESSION_SCHEMA = "iroha-cargo-paired-profile-session-v1"
REPORT_SCHEMA_VERSION = 4
COMPILE_UNIT_IDENTITY = "iroha-cargo-compiler-unit-v4"
KERNEL_ISOLATION_ERROR = "profile_evidence.kernel_write_isolation_unavailable"
SESSION_CAPTURES = 48
REPETITIONS = 3
JOBS = 1
MAX_MARKER_BYTES = 2 * 1024 * 1024
MAX_RECEIPT_BYTES = 64 * 1024
MAX_REPORT_BYTES = 64 * 1024 * 1024
MAX_MESSAGE_LINE_BYTES = 64 * 1024 * 1024
MAX_MESSAGE_LOG_BYTES = 512 * 1024 * 1024
MAX_MESSAGE_LINES = 1_000_000
MAX_COMPILE_UNITS = 250_000
MAX_STDERR_LOG_BYTES = 512 * 1024 * 1024
LANES: dict[str, tuple[str, ...]] = {
    "iroha_data_model_lib": ("build", "-p", "iroha_data_model", "--lib"),
    "irohad_iroha3d": ("build", "-p", "irohad", "--bin", "iroha3d"),
    "iroha_cli_iroha": ("build", "-p", "iroha_cli", "--bin", "iroha"),
    "workspace_release": ("build", "--workspace", "--release"),
}


@dataclass(frozen=True)
class RevisionSpec:
    """One measured revision and its separately authenticated inputs."""

    role: str
    root: Path
    commit: str
    control_root: Path
    control_commit: str
    qualification_path: Path
    cargo_lock_path: Path
    qualification: authenticated.Qualification
    cargo_lock: profile.AuthenticatedFile
    root_identity: tuple[int, int]
    control_identity: tuple[int, int]
    cargo_home: Path
    cargo_identity: tuple[int, int]
    caller_rustup: profile.TreeFingerprint


@dataclass(frozen=True)
class CaptureSlot:
    """One position in the fixed baseline-first 48-capture schedule."""

    ordinal: int
    role: str
    lane: str
    repetition: int
    mode: str
    pair_id: str
    capture_id: str
    mate_ordinal: int
    mate_capture_id: str


@dataclass
class Lease:
    """A non-blocking advisory lease bound to one regular-file inode."""

    path: Path
    descriptor: int
    identity: tuple[int, int]
    closed: bool = False


@dataclass(frozen=True)
class PairPaths:
    """Pre-created session paths and identities for one retained pair."""

    pair_id: str
    continuation: Path
    continuation_identity: tuple[int, int]
    reports: Path
    reports_identity: tuple[int, int]
    lease: Path
    lease_identity: tuple[int, int]


@dataclass
class Session:
    """Held session lease plus every pre-authenticated pair path."""

    session_id: str
    output_root: Path
    output_identity: tuple[int, int]
    root: Path
    root_identity: tuple[int, int]
    lease: Lease
    pairs: dict[str, PairPaths]
    schedule: tuple[CaptureSlot, ...]
    marker: dict[str, Any]
    reports: list[Path] = field(default_factory=list)


@dataclass
class PreparedPair:
    """Every authenticated object retained between one cold and warm capture."""

    spec: RevisionSpec
    session_id: str
    caller_cargo_home: Path
    caller_rustup_home: Path
    slot: CaptureSlot
    paths: PairPaths
    lease: Lease
    pair: RetainedPairState
    source_paths: list[str]
    source_gitlinks: dict[str, str]
    source: profile.SourceFingerprint
    manifest_tree: profile.SourceFingerprint
    control_paths: list[str]
    control_gitlinks: dict[str, str]
    control_source: profile.SourceFingerprint
    qualification_relative: str
    caller_cargo_identity: tuple[int, int]
    caller_rustup_identity: tuple[int, int]
    cargo_cache_input: profile.TreeFingerprint
    rustup_input: profile.TreeFingerprint
    execution_source: profile.TreeFingerprint
    private_cargo_input: profile.TreeFingerprint
    private_rustup_input: profile.TreeFingerprint
    tools_input: profile.TreeFingerprint
    cargo_tool: dict[str, str]
    rustc_tool: dict[str, str]
    git_tool: dict[str, str]
    cargo_version: str
    rustc_version: str
    search_path: str
    discovery_environment: dict[str, str]
    environment: dict[str, str]
    cargo_args: list[str]
    control_input_identity: dict[str, Any]
    receipt_path: Path
    receipt_reference: dict[str, Any] | None = None
    receipt_document: dict[str, Any] | None = None
    report_identities: dict[str, tuple[int, int]] = field(default_factory=dict)
    cleaned: bool = False


class CaptureFailure(ValueError):
    """A child or post-capture checkpoint invalidated the whole session."""


@dataclass
class RetainedPairState:
    """One state and target held by descriptor from cold through warm."""

    private: profile.PrivateState
    target: Path
    target_identity: tuple[int, int]
    target_parent_fd: int
    target_root_fd: int
    target_name: str
    phase: str = "prepared"
    closed: bool = False


def prepare_pair(state_path: Path, target_path: Path) -> RetainedPairState:
    """Create absent disjoint roots and retain their parent/root descriptors."""

    state_path = state_path.absolute()
    target_path = target_path.absolute()
    if profile.paths_overlap(state_path, target_path):
        raise ValueError("paired private state and target must be disjoint")
    private = profile.create_private_state(state_path)
    parent_fd: int | None = None
    root_fd: int | None = None
    identity: tuple[int, int] | None = None
    name = ""
    try:
        parent_fd, name = profile._open_parent_anchored(target_path)
        os.mkdir(name, 0o700, dir_fd=parent_fd)
        metadata = profile._lstat_at(parent_fd, name)
        identity = profile._identity(metadata)
        root_fd = profile._open_child_directory_at(
            parent_fd, name, metadata, display=target_path
        )
        opened = os.fstat(root_fd)
        if (
            hasattr(os, "geteuid")
            and opened.st_uid != os.geteuid()
            or stat.S_IMODE(opened.st_mode) != 0o700
            or profile._directory_names_fd(root_fd)
        ):
            raise ValueError("paired target root is unsafe or non-empty")
        return RetainedPairState(
            private, target_path, identity, parent_fd, root_fd, name
        )
    except BaseException:
        if root_fd is not None:
            os.close(root_fd)
        if parent_fd is not None:
            if identity is not None:
                profile._remove_owned_entry_at(parent_fd, name, identity)
            os.close(parent_fd)
        profile.remove_private_state(private)
        raise


def assert_pair_paths_held(pair: RetainedPairState) -> None:
    if pair.closed or pair.private.closed:
        raise ValueError("paired state is already closed")
    if profile._identity(os.fstat(pair.private.root_fd)) != pair.private.identity:
        raise ValueError("paired private-state descriptor identity changed")
    if profile._identity(os.fstat(pair.target_root_fd)) != pair.target_identity:
        raise ValueError("paired target descriptor identity changed")
    try:
        state_named = profile._identity(
            profile._lstat_at(pair.private.parent_fd, pair.private.name)
        )
        target_named = profile._identity(
            profile._lstat_at(pair.target_parent_fd, pair.target_name)
        )
    except FileNotFoundError as error:
        raise ValueError("paired retained path disappeared") from error
    if state_named != pair.private.identity:
        raise ValueError("paired private-state path was replaced")
    if target_named != pair.target_identity:
        raise ValueError("paired target path was replaced")


def capture_cold(pair: RetainedPairState, callback: Any) -> Any:
    if pair.phase != "prepared":
        raise ValueError("paired cold capture requires prepared state")
    assert_pair_paths_held(pair)
    if profile._directory_names_fd(pair.target_root_fd):
        raise ValueError("paired cold target must be empty")
    try:
        result = callback(pair)
    except BaseException:
        pair.phase = "failed"
        raise
    assert_pair_paths_held(pair)
    pair.phase = "cold-complete"
    return result


def capture_warm(pair: RetainedPairState, callback: Any) -> Any:
    if pair.phase != "cold-complete":
        raise ValueError("paired warm capture requires a completed cold capture")
    assert_pair_paths_held(pair)
    try:
        result = callback(pair)
    except BaseException:
        pair.phase = "failed"
        raise
    assert_pair_paths_held(pair)
    pair.phase = "warm-complete"
    return result


def cleanup_pair(pair: RetainedPairState) -> None:
    """Remove only retained inodes; preserve any pathname replacement."""

    if pair.closed:
        return
    errors: list[Exception] = []
    try:
        profile.remove_private_state(pair.private)
    except Exception as error:
        errors.append(error)
    try:
        if profile._identity(os.fstat(pair.target_root_fd)) != pair.target_identity:
            raise ValueError("paired target descriptor identity changed")
        os.fchmod(pair.target_root_fd, 0o700)
        profile._remove_directory_contents_fd(pair.target_root_fd)
        if not profile._remove_owned_entry_at(
            pair.target_parent_fd, pair.target_name, pair.target_identity
        ):
            raise ValueError("paired target root was replaced")
    except Exception as error:
        errors.append(error)
    finally:
        os.close(pair.target_root_fd)
        os.close(pair.target_parent_fd)
        pair.closed = True
    if errors:
        raise ValueError(
            "paired-state cleanup failed: "
            + "; ".join(f"{type(error).__name__}: {error}" for error in errors)
        )


def _sha256(payload: bytes) -> str:
    return hashlib.sha256(payload).hexdigest()


def _canonical(value: Any) -> bytes:
    return json.dumps(
        value,
        allow_nan=False,
        ensure_ascii=False,
        sort_keys=True,
        separators=(",", ":"),
    ).encode("utf-8")


def _reject_json_constant(value: str) -> None:
    raise ValueError(f"non-finite JSON number is forbidden: {value}")


def _strict_json_loads(payload: bytes | str) -> Any:
    return json.loads(
        payload,
        object_pairs_hook=_json_object_no_duplicates,
        parse_constant=_reject_json_constant,
    )


def _paired_host_identity() -> dict[str, Any]:
    """Return the closed schema-v4 host domain or fail before Cargo starts."""

    host = profile.host_identity()
    logical_cpus = host.get("logical_cpus")
    if (
        isinstance(logical_cpus, bool)
        or not isinstance(logical_cpus, int)
        or logical_cpus < 1
    ):
        raise ValueError("paired profiling requires a positive logical CPU count")
    for key in (
        "machine",
        "platform",
        "python_implementation",
        "python_version",
        "system",
    ):
        if not isinstance(host.get(key), str) or not host[key]:
            raise ValueError(f"paired profiling host identity lacks {key}")
    processor = host.get("processor")
    if not isinstance(processor, str):
        raise ValueError("paired profiling host processor is not textual")
    if not processor:
        host["processor"] = "unknown"
    return host


def _json_object_no_duplicates(pairs: list[tuple[str, Any]]) -> dict[str, Any]:
    value: dict[str, Any] = {}
    for key, item in pairs:
        if key in value:
            raise ValueError(f"duplicate JSON object key: {key}")
        value[key] = item
    return value


def _identity_json(identity: tuple[int, int]) -> dict[str, int]:
    return {"device": identity[0], "inode": identity[1]}


def _require_hex(value: str, length: int, label: str) -> str:
    if re.fullmatch(rf"[0-9a-f]{{{length}}}", value) is None:
        raise ValueError(f"{label} must be a lowercase {length}-character hex value")
    return value


def _stable_regular(path: Path, *, maximum: int, label: str) -> bytes:
    absolute = path.absolute()
    if absolute.resolve(strict=True) != absolute:
        raise ValueError(f"{label} must be a canonical path")
    flags = os.O_RDONLY | getattr(os, "O_CLOEXEC", 0) | getattr(os, "O_NOFOLLOW", 0)
    descriptor = os.open(absolute, flags)
    try:
        before = os.fstat(descriptor)
        if (
            not stat.S_ISREG(before.st_mode)
            or before.st_nlink != 1
            or before.st_size <= 0
            or before.st_size > maximum
        ):
            raise ValueError(f"{label} must be a bounded singly linked regular file")
        chunks: list[bytes] = []
        remaining = before.st_size
        while remaining:
            chunk = os.read(descriptor, min(1024 * 1024, remaining))
            if not chunk:
                raise ValueError(f"{label} became shorter while read")
            chunks.append(chunk)
            remaining -= len(chunk)
        if os.read(descriptor, 1):
            raise ValueError(f"{label} grew while read")
        after = os.fstat(descriptor)
    finally:
        os.close(descriptor)
    if tuple(getattr(before, key) for key in profile._STABLE_STAT_FIELDS) != tuple(
        getattr(after, key) for key in profile._STABLE_STAT_FIELDS
    ):
        raise ValueError(f"{label} changed while read")
    path_after = absolute.lstat()
    if tuple(getattr(before, key) for key in profile._STABLE_STAT_FIELDS) != tuple(
        getattr(path_after, key) for key in profile._STABLE_STAT_FIELDS
    ):
        raise ValueError(f"{label} path changed while read")
    return b"".join(chunks)


def _write_all(descriptor: int, payload: bytes) -> None:
    view = memoryview(payload)
    while view:
        written = os.write(descriptor, view)
        if written <= 0:
            raise OSError("exclusive evidence write did not make progress")
        view = view[written:]
    os.fsync(descriptor)


def _wait_status_returncode(status: int) -> int:
    if os.WIFEXITED(status):
        return os.WEXITSTATUS(status)
    if os.WIFSIGNALED(status):
        return -os.WTERMSIG(status)
    raise CaptureFailure("Cargo child produced an unsupported wait status")


def _drain_child(
    process: subprocess.Popen[bytes],
    messages: BinaryIO,
    errors: BinaryIO,
    line_callback: Callable[[bytes], None] | None = None,
) -> tuple[int, resource.struct_rusage, str | None]:
    """Bound and drain both child streams, then reap exactly once with wait4."""

    selector = selectors.DefaultSelector()
    stdout_buffer = bytearray()
    stdout_total = 0
    stderr_total = 0
    message_line_count = 0
    error: str | None = None
    reaped = False
    try:
        if process.stdout is None or process.stderr is None:
            raise CaptureFailure("Cargo child pipes are unavailable")
        selector.register(process.stdout, selectors.EVENT_READ, "stdout")
        selector.register(process.stderr, selectors.EVENT_READ, "stderr")
        while selector.get_map():
            for key, _event in selector.select():
                chunk = os.read(key.fileobj.fileno(), 1024 * 1024)
                if not chunk:
                    selector.unregister(key.fileobj)
                    key.fileobj.close()
                    continue
                if key.data == "stderr":
                    if stderr_total + len(chunk) <= MAX_STDERR_LOG_BYTES:
                        errors.write(chunk)
                        stderr_total += len(chunk)
                    elif error is None:
                        error = "Cargo stderr exceeds its byte limit"
                    continue
                stdout_total += len(chunk)
                if stdout_total <= MAX_MESSAGE_LOG_BYTES:
                    messages.write(chunk)
                elif error is None:
                    error = "Cargo message stream exceeds its byte limit"
                stdout_buffer.extend(chunk)
                while True:
                    newline = stdout_buffer.find(b"\n")
                    if newline < 0:
                        break
                    line = bytes(stdout_buffer[: newline + 1])
                    del stdout_buffer[: newline + 1]
                    message_line_count += 1
                    if message_line_count > MAX_MESSAGE_LINES:
                        if error is None:
                            error = "Cargo message stream exceeds its line limit"
                    elif len(line) > MAX_MESSAGE_LINE_BYTES:
                        if error is None:
                            error = "Cargo message stream has an oversized line"
                    elif line_callback is not None and error is None:
                        try:
                            line_callback(line)
                        except (TypeError, ValueError) as callback_error:
                            error = f"Cargo message validation failed: {callback_error}"
                if len(stdout_buffer) > MAX_MESSAGE_LINE_BYTES:
                    if error is None:
                        error = "Cargo message stream has an oversized line"
                    stdout_buffer.clear()
        if stdout_buffer:
            if error is None:
                error = "Cargo message stream contains an unterminated line"
    finally:
        selector.close()
        for stream in (process.stdout, process.stderr):
            if not stream.closed:
                stream.close()
        # Even a local read/write/selector failure must never abandon a live
        # Cargo child. Repository policy forbids signaling it, so reap it
        # naturally before propagating the original exception.
        if not reaped:
            waited_pid, status, usage = os.wait4(process.pid, 0)
            reaped = True
            process.returncode = _wait_status_returncode(status)
    assert reaped
    if waited_pid != process.pid:
        raise CaptureFailure("wait4 reaped an unexpected child")
    return process.returncode, usage, error


def _write_exclusive(path: Path, payload: bytes, *, mode: int = 0o600) -> tuple[int, int]:
    """Publish bytes without following or replacing any existing path."""

    parent_fd, name = profile._open_parent_anchored(path.absolute())
    descriptor = -1
    identity: tuple[int, int] | None = None
    try:
        descriptor = os.open(
            name,
            os.O_WRONLY
            | os.O_CREAT
            | os.O_EXCL
            | getattr(os, "O_CLOEXEC", 0)
            | getattr(os, "O_NOFOLLOW", 0),
            mode,
            dir_fd=parent_fd,
        )
        metadata = os.fstat(descriptor)
        identity = profile._identity(metadata)
        if not stat.S_ISREG(metadata.st_mode) or metadata.st_nlink != 1:
            raise ValueError(f"exclusive evidence is unsafe: {path}")
        _write_all(descriptor, payload)
        os.close(descriptor)
        descriptor = -1
        named = profile._lstat_at(parent_fd, name)
        if profile._identity(named) != identity or named.st_size != len(payload):
            raise ValueError(f"exclusive evidence changed while published: {path}")
        os.fsync(parent_fd)
        return identity
    except BaseException:
        if descriptor >= 0:
            os.close(descriptor)
        if identity is not None:
            profile._remove_owned_entry_at(parent_fd, name, identity)
        raise
    finally:
        os.close(parent_fd)


def _write_json_exclusive(path: Path, value: Any, *, compact: bool = False) -> tuple[int, int]:
    payload = _canonical(value) if compact else (
        json.dumps(value, ensure_ascii=False, indent=2, sort_keys=True) + "\n"
    ).encode("utf-8")
    return _write_exclusive(path, payload)


def _reserve_lease(path: Path) -> Lease:
    identity = _write_exclusive(path, b"iroha-paired-profile-lease-v1\n")
    descriptor = os.open(
        path,
        os.O_RDWR | getattr(os, "O_CLOEXEC", 0) | getattr(os, "O_NOFOLLOW", 0),
    )
    metadata = os.fstat(descriptor)
    if profile._identity(metadata) != identity:
        os.close(descriptor)
        raise ValueError(f"lease path changed before acquisition: {path}")
    try:
        fcntl.flock(descriptor, fcntl.LOCK_EX | fcntl.LOCK_NB)
    except BlockingIOError as error:
        os.close(descriptor)
        raise ValueError(f"lease is already held: {path}") from error
    return Lease(path, descriptor, identity)


def _acquire_existing_lease(path: Path, expected: tuple[int, int]) -> Lease:
    descriptor = os.open(
        path,
        os.O_RDWR | getattr(os, "O_CLOEXEC", 0) | getattr(os, "O_NOFOLLOW", 0),
    )
    metadata = os.fstat(descriptor)
    if (
        not stat.S_ISREG(metadata.st_mode)
        or metadata.st_nlink != 1
        or profile._identity(metadata) != expected
    ):
        os.close(descriptor)
        raise ValueError(f"lease identity changed: {path}")
    try:
        fcntl.flock(descriptor, fcntl.LOCK_EX | fcntl.LOCK_NB)
    except BlockingIOError as error:
        os.close(descriptor)
        raise ValueError(f"lease is held by a live owner: {path}") from error
    return Lease(path, descriptor, expected)


def _close_lease(lease: Lease) -> None:
    if lease.closed:
        return
    try:
        fcntl.flock(lease.descriptor, fcntl.LOCK_UN)
    finally:
        os.close(lease.descriptor)
        lease.closed = True


def _canonical_directory(path: Path, *, label: str) -> tuple[Path, tuple[int, int]]:
    absolute = path.absolute()
    resolved = absolute.resolve(strict=True)
    if resolved != absolute or not resolved.is_dir() or resolved.is_symlink():
        raise ValueError(f"{label} must be a canonical non-symlink directory")
    metadata = resolved.stat()
    return resolved, profile._identity(metadata)


def _mkdir_owned(path: Path) -> tuple[int, int]:
    parent_fd, name = profile._open_parent_anchored(path.absolute())
    identity: tuple[int, int] | None = None
    try:
        os.mkdir(name, 0o700, dir_fd=parent_fd)
        metadata = profile._lstat_at(parent_fd, name)
        identity = profile._identity(metadata)
        if not stat.S_ISDIR(metadata.st_mode) or stat.S_ISLNK(metadata.st_mode):
            raise ValueError(f"created path is not a directory: {path}")
        descriptor = profile._open_child_directory_at(
            parent_fd, name, metadata, display=path
        )
        try:
            os.fsync(descriptor)
        finally:
            os.close(descriptor)
        os.fsync(parent_fd)
        return identity
    except BaseException:
        if identity is not None:
            profile._remove_owned_entry_at(parent_fd, name, identity)
        raise
    finally:
        os.close(parent_fd)


def parse_args(argv: Sequence[str] | None = None) -> argparse.Namespace:
    """Parse the only two paired-corridor operations: run and recover."""

    parser = argparse.ArgumentParser(description=__doc__)
    subparsers = parser.add_subparsers(dest="operation", required=True)
    run = subparsers.add_parser(
        "run",
        help="preflight the intended session, which currently fails closed",
        description=(
            "Load both strict qualification records, then fail closed before "
            "host discovery, session creation, or Cargo execution with "
            f"{KERNEL_ISOLATION_ERROR}."
        ),
    )
    run.add_argument("--session-id", required=True)
    run.add_argument("--output-root", type=Path, required=True)
    run.add_argument("--rustup-home", type=Path, required=True)
    for role in ("baseline", "candidate"):
        run.add_argument(f"--{role}-cargo-home", type=Path, required=True)
        run.add_argument(f"--{role}-root", type=Path, required=True)
        run.add_argument(f"--{role}-commit", required=True)
        run.add_argument(f"--{role}-control-root", type=Path, required=True)
        run.add_argument(f"--{role}-control-commit", required=True)
        run.add_argument(f"--{role}-qualification", type=Path, required=True)
        run.add_argument(f"--{role}-cargo-lock", type=Path, required=True)
    recover = subparsers.add_parser(
        "recover",
        help="invalidate an abandoned session without deleting retained data",
    )
    recover.add_argument("--session-id", required=True)
    recover.add_argument("--output-root", type=Path, required=True)
    args = parser.parse_args(argv)
    _require_hex(args.session_id, 64, "--session-id")
    if args.operation == "run":
        for role in ("baseline", "candidate"):
            _require_hex(getattr(args, f"{role}_commit"), 40, f"--{role}-commit")
            _require_hex(
                getattr(args, f"{role}_control_commit"),
                40,
                f"--{role}-control-commit",
            )
        if args.baseline_commit == args.candidate_commit:
            parser.error("baseline and candidate commits must differ")
    return args


def _schedule(session_id: str) -> tuple[CaptureSlot, ...]:
    """Return the immutable baseline-cold/candidate-cold/warm/warm sequence."""

    raw: list[tuple[str, str, int, str]] = []
    for lane in LANES:
        for repetition in range(1, REPETITIONS + 1):
            raw.extend(
                (
                    ("baseline", lane, repetition, "cold"),
                    ("candidate", lane, repetition, "cold"),
                    ("baseline", lane, repetition, "warm"),
                    ("candidate", lane, repetition, "warm"),
                )
            )
    pair_ids: dict[tuple[str, str, int], str] = {}
    captures: dict[tuple[str, str, int, str], tuple[int, str]] = {}
    for ordinal, (role, lane, repetition, mode) in enumerate(raw, start=1):
        pair_key = (role, lane, repetition)
        pair_id = pair_ids.setdefault(
            pair_key,
            _sha256(
                _canonical(
                    {
                        "lane": lane,
                        "repetition": repetition,
                        "revision_role": role,
                        "schema": PAIR_SCHEMA,
                        "session_id": session_id,
                    }
                )
            ),
        )
        capture_id = _sha256(
            _canonical(
                {
                    "mode": mode,
                    "ordinal": ordinal,
                    "pair_id": pair_id,
                    "session_id": session_id,
                }
            )
        )
        captures[(role, lane, repetition, mode)] = (ordinal, capture_id)
    slots: list[CaptureSlot] = []
    for ordinal, (role, lane, repetition, mode) in enumerate(raw, start=1):
        pair_id = pair_ids[(role, lane, repetition)]
        capture_id = captures[(role, lane, repetition, mode)][1]
        mate_mode = "warm" if mode == "cold" else "cold"
        mate_ordinal, mate_capture_id = captures[
            (role, lane, repetition, mate_mode)
        ]
        slots.append(
            CaptureSlot(
                ordinal,
                role,
                lane,
                repetition,
                mode,
                pair_id,
                capture_id,
                mate_ordinal,
                mate_capture_id,
            )
        )
    if len(slots) != SESSION_CAPTURES:
        raise AssertionError("paired schedule does not contain 48 captures")
    return tuple(slots)


def _path_record(path: Path, identity: tuple[int, int]) -> dict[str, Any]:
    return {"identity": _identity_json(identity), "path": str(path)}


def _load_revision_spec(
    args: argparse.Namespace,
    role: str,
    *,
    cargo_home: Path,
    rustup_home: Path,
) -> RevisionSpec:
    root, root_identity = _canonical_directory(
        getattr(args, f"{role}_root"), label=f"--{role}-root"
    )
    control_root, control_identity = _canonical_directory(
        getattr(args, f"{role}_control_root"),
        label=f"--{role}-control-root",
    )
    if control_root != SCRIPT_ROOT:
        raise ValueError(
            f"--{role}-control-root must be the checkout containing this audited runner"
        )
    commit = getattr(args, f"{role}_commit")
    control_commit = getattr(args, f"{role}_control_commit")
    if root == control_root and commit != control_commit:
        raise ValueError(
            f"{role} source and control share a checkout but claim different commits"
        )
    qualification_path = getattr(args, f"{role}_qualification").absolute()
    qualification = authenticated.load_qualification(qualification_path)
    if qualification.file is None:
        raise ValueError(f"{role} qualification has no authenticated file identity")
    qualification_path = qualification.file.path
    if not profile.resolve_inside(qualification_path, control_root):
        raise ValueError(f"--{role}-qualification must be inside its control root")
    cargo_lock_path = getattr(args, f"{role}_cargo_lock").absolute()
    cargo_lock = profile.read_authenticated_lock(
        cargo_lock_path,
        expected_sha256=qualification.cargo_lock_sha256,
        expected_bytes=qualification.cargo_lock_bytes,
    )
    forbidden = (root, control_root, cargo_home, rustup_home)
    if any(profile.paths_overlap(cargo_lock.path, item) for item in forbidden):
        raise ValueError(f"--{role}-cargo-lock must be external to all input roots")
    if profile.paths_overlap(cargo_lock.path, qualification_path):
        raise ValueError(f"{role} qualification and lock must be disjoint")
    if os.path.lexists(root / "Cargo.lock"):
        raise ValueError(f"{role} workspace Cargo.lock must be absent")
    authenticated.assert_qualification_unchanged(qualification)
    caller_rustup = profile.bounded_tree_fingerprint(
        rustup_home,
        expected_identity=profile._directory_identity(rustup_home),
        reject_hardlinks=True,
    )
    return RevisionSpec(
        role,
        root,
        commit,
        control_root,
        control_commit,
        qualification_path,
        cargo_lock.path,
        qualification,
        cargo_lock,
        root_identity,
        control_identity,
        cargo_home,
        profile._directory_identity(cargo_home),
        caller_rustup,
    )


def _validate_run_inputs(
    args: argparse.Namespace,
) -> tuple[
    dict[str, RevisionSpec],
    Path,
    tuple[int, int],
    Path,
    tuple[int, int],
]:
    # Qualifications are the trust roots for every expensive or child-capable
    # validation below.  Load both first so a pending candidate cannot trigger
    # baseline cache traversal, host discovery, Git, or tool execution.
    qualifications = {
        role: authenticated.load_qualification(
            getattr(args, f"{role}_qualification").absolute()
        )
        for role in ("baseline", "candidate")
    }
    if set(qualifications) != {"baseline", "candidate"}:
        raise AssertionError("paired qualification preflight is incomplete")
    # TODO: Replace this blocker only with a separately reviewed Linux helper
    # that combines subreaping, parent dumpability protection, Landlock ABI 6+
    # write/signal/abstract-UNIX isolation, and an architecture-closed seccomp
    # network/deputy policy.  Without that kernel boundary, a same-uid build
    # descendant can transiently mutate authenticated inputs and restore them
    # before post-capture fingerprints, so schema-v4 evidence is not sound.
    raise ValueError(KERNEL_ISOLATION_ERROR)
    _paired_host_identity()
    cargo_homes = {
        role: _canonical_directory(
            getattr(args, f"{role}_cargo_home"),
            label=f"--{role}-cargo-home",
        )
        for role in ("baseline", "candidate")
    }
    rustup_home, rustup_identity = _canonical_directory(
        args.rustup_home, label="--rustup-home"
    )
    private_inputs = [
        (f"--{role}-cargo-home", cargo_homes[role][0])
        for role in ("baseline", "candidate")
    ] + [("--rustup-home", rustup_home)]
    for label, path in private_inputs:
        metadata = path.stat()
        if stat.S_IMODE(metadata.st_mode) & 0o077:
            raise ValueError(f"{label} must be caller-private (mode 0700)")
        if hasattr(os, "geteuid") and metadata.st_uid != os.geteuid():
            raise ValueError(f"{label} must be owned by the current user")
    for index, (left_label, left) in enumerate(private_inputs):
        for right_label, right in private_inputs[index + 1 :]:
            if profile.paths_overlap(left, right):
                raise ValueError(f"{left_label} and {right_label} must be disjoint")
    output_root, output_identity = _canonical_directory(
        args.output_root, label="--output-root"
    )
    output_metadata = output_root.stat()
    if stat.S_IMODE(output_metadata.st_mode) & 0o077:
        raise ValueError("--output-root must be caller-private (mode 0700)")
    specs = {
        role: _load_revision_spec(
            args,
            role,
            cargo_home=cargo_homes[role][0],
            rustup_home=rustup_home,
        )
        for role in ("baseline", "candidate")
    }
    if any(spec.qualification != qualifications[role] for role, spec in specs.items()):
        raise ValueError("qualification changed during paired input validation")
    roots = [
        *(item[0] for item in cargo_homes.values()),
        rustup_home,
        *(spec.root for spec in specs.values()),
        *(spec.control_root for spec in specs.values()),
        *(spec.cargo_lock_path for spec in specs.values()),
        *(spec.qualification_path for spec in specs.values()),
    ]
    if any(profile.paths_overlap(output_root, root) for root in roots):
        raise ValueError("--output-root must be disjoint from every caller input")
    if profile.paths_overlap(specs["baseline"].root, specs["candidate"].root):
        raise ValueError("baseline and candidate source roots must be disjoint")
    for role, (cargo_home, _identity) in cargo_homes.items():
        forbidden = [
            rustup_home,
            *(spec.root for spec in specs.values()),
            *(spec.control_root for spec in specs.values()),
            *(spec.cargo_lock_path for spec in specs.values()),
            *(spec.qualification_path for spec in specs.values()),
        ]
        if any(profile.paths_overlap(cargo_home, path) for path in forbidden):
            raise ValueError(f"--{role}-cargo-home overlaps another session input")
    baseline_q = specs["baseline"].qualification
    candidate_q = specs["candidate"].qualification
    if baseline_q.rust_release != candidate_q.rust_release:
        raise ValueError("baseline/candidate qualifications require different Rust releases")
    for role, spec in specs.items():
        observed_cache = profile.cargo_cache_tree_fingerprint(
            spec.cargo_home,
            expected_identity=spec.cargo_identity,
            reject_hardlinks=False,
        )
        if observed_cache != spec.qualification.cargo_cache_tree:
            raise ValueError(f"prepared {role} Cargo cache differs from qualification")
    return (
        specs,
        rustup_home,
        rustup_identity,
        output_root,
        output_identity,
    )


def _initialize_session(
    session_id: str,
    output_root: Path,
    output_identity: tuple[int, int],
    specs: dict[str, RevisionSpec],
    rustup_home: Path,
    rustup_identity: tuple[int, int],
) -> Session:
    schedule = _schedule(session_id)
    root = output_root / f"paired-{session_id}"
    root_identity = _mkdir_owned(root)
    lease: Lease | None = None
    pairs: dict[str, PairPaths] = {}
    try:
        for name in ("continuations", "reports", "pairs"):
            _mkdir_owned(root / name)
        lease = _reserve_lease(root / "session.lock")
        unique_slots = {
            slot.pair_id: slot for slot in schedule if slot.mode == "cold"
        }
        for pair_id in sorted(unique_slots):
            continuation = root / "continuations" / pair_id
            reports = root / "reports" / pair_id
            pair_lease = root / "pairs" / f"{pair_id}.lock"
            continuation_identity = _mkdir_owned(continuation)
            reports_identity = _mkdir_owned(reports)
            lease_identity = _write_exclusive(
                pair_lease, b"iroha-paired-profile-pair-lease-v1\n"
            )
            pairs[pair_id] = PairPaths(
                pair_id,
                continuation,
                continuation_identity,
                reports,
                reports_identity,
                pair_lease,
                lease_identity,
            )
        revision_records: dict[str, Any] = {}
        for role, spec in specs.items():
            assert spec.qualification.file is not None
            revision_records[role] = {
                "cargo_home": _path_record(spec.cargo_home, spec.cargo_identity),
                "cargo_lock": _path_record(
                    spec.cargo_lock_path, spec.cargo_lock.identity[:2]
                ),
                "commit": spec.commit,
                "control_commit": spec.control_commit,
                "control_root": _path_record(
                    spec.control_root, spec.control_identity
                ),
                "qualification": _path_record(
                    spec.qualification_path, spec.qualification.file.identity[:2]
                ),
                "root": _path_record(spec.root, spec.root_identity),
            }
        pair_records = []
        for slot in schedule:
            if slot.mode != "cold":
                continue
            paths = pairs[slot.pair_id]
            pair_records.append(
                {
                    "continuation": _path_record(
                        paths.continuation, paths.continuation_identity
                    ),
                    "lane": slot.lane,
                    "lease": _path_record(paths.lease, paths.lease_identity),
                    "pair_id": slot.pair_id,
                    "repetition": slot.repetition,
                    "reports": _path_record(paths.reports, paths.reports_identity),
                    "revision_role": slot.role,
                }
            )
        marker = {
            "output_root": _path_record(output_root, output_identity),
            "pairs": pair_records,
            "revisions": revision_records,
            "schedule": [
                {
                    "capture_id": slot.capture_id,
                    "lane": slot.lane,
                    "mate_capture_id": slot.mate_capture_id,
                    "mate_ordinal": slot.mate_ordinal,
                    "mode": slot.mode,
                    "ordinal": slot.ordinal,
                    "pair_id": slot.pair_id,
                    "repetition": slot.repetition,
                    "revision_role": slot.role,
                }
                for slot in schedule
            ],
            "schema": SESSION_SCHEMA,
            "session_lease": _path_record(lease.path, lease.identity),
            "session_id": session_id,
            "session_root": _path_record(root, root_identity),
            "rustup_home": _path_record(rustup_home, rustup_identity),
        }
        if len(_canonical(marker)) > MAX_MARKER_BYTES:
            raise ValueError("session marker exceeds its byte limit")
        _write_json_exclusive(root / "session.marker.json", marker, compact=True)
        return Session(
            session_id,
            output_root,
            output_identity,
            root,
            root_identity,
            lease,
            pairs,
            schedule,
            marker,
        )
    except BaseException:
        if lease is not None:
            _close_lease(lease)
        profile._remove_owned_path(root, root_identity)
        raise


def _assert_named_directory(path: Path, expected: tuple[int, int], label: str) -> None:
    try:
        observed = profile._directory_identity(path)
    except OSError as error:
        raise ValueError(f"{label} disappeared") from error
    if observed != expected:
        raise ValueError(f"{label} identity changed")


def _prepare_pair(
    session: Session,
    slot: CaptureSlot,
    spec: RevisionSpec,
    *,
    rustup_home: Path,
    rustup_identity: tuple[int, int],
) -> PreparedPair:
    """Authenticate and snapshot one revision into state retained for its warm mate."""

    if slot.mode != "cold":
        raise ValueError("pair preparation requires its cold schedule slot")
    paths = session.pairs[slot.pair_id]
    _assert_named_directory(
        paths.continuation, paths.continuation_identity, "pair continuation root"
    )
    _assert_named_directory(paths.reports, paths.reports_identity, "pair report root")
    lease = _acquire_existing_lease(paths.lease, paths.lease_identity)
    retained: RetainedPairState | None = None
    cargo_home = spec.cargo_home
    cargo_identity = spec.cargo_identity
    try:
        retained = prepare_pair(
            paths.continuation / "state", paths.continuation / "target"
        )
        private = retained.private
        cargo_target.assert_no_ancestor_cargo_config(private.root)
        reviewed_cache = profile.cargo_cache_tree_fingerprint(
            cargo_home,
            expected_identity=cargo_identity,
            reject_hardlinks=False,
        )
        if reviewed_cache != spec.qualification.cargo_cache_tree:
            raise ValueError("prepared Cargo cache changed before pair preparation")
        cargo_cache_input = profile.copy_bounded_tree(
            cargo_home,
            private.cargo_home,
            roots=("git", "registry"),
            expected_source_identity=cargo_identity,
            reject_source_hardlinks=False,
        )
        if profile.cargo_cache_tree_fingerprint(
            private.cargo_home, reject_hardlinks=True
        ) != spec.qualification.cargo_cache_tree:
            raise ValueError("private Cargo cache differs from the qualification")
        rustup_input = profile.copy_bounded_tree(
            rustup_home,
            private.rustup_home,
            expected_source_identity=rustup_identity,
            reject_source_hardlinks=True,
        )
        if rustup_input != spec.caller_rustup:
            raise ValueError("private Rustup copy differs from its caller input")
        discovery_environment = profile.base_environment(
            spec.root, private.cargo_home, private.rustup_home, private.root
        )
        discovery_environment["RUSTUP_TOOLCHAIN"] = spec.qualification.rust_release
        discovery_environment["RUSTUP_AUTO_INSTALL"] = "0"
        search_path = discovery_environment["PATH"]
        profile.validate_search_path_disjoint(
            search_path,
            (
                spec.root,
                spec.control_root,
                cargo_home,
                rustup_home,
                session.root,
                private.root,
                retained.target,
            ),
        )
        forbidden_tools = (
            spec.control_root,
            cargo_home,
            rustup_home,
            retained.target,
            private.root,
            session.root,
        )
        git_tool = profile.resolve_isolated_tool(
            "git",
            spec.root,
            search_path,
            discovery_environment,
            private,
            rustup_home,
            private.home,
            forbidden_tools,
        )
        git = profile.tool_invocation_path(git_tool)
        profile.validate_git_worktree(
            spec.root, discovery_environment, git, private.home
        )
        if spec.control_root != spec.root:
            profile.validate_git_worktree(
                spec.control_root, discovery_environment, git, private.home
            )
        source_paths = profile.require_clean_source_at_commit(
            spec.root,
            discovery_environment,
            git,
            private.home,
            spec.commit,
        )
        source_gitlinks = profile.gitlinks_at_commit(
            spec.root,
            discovery_environment,
            git,
            private.home,
            spec.commit,
        )
        if spec.control_root == spec.root:
            control_paths = source_paths
            control_gitlinks = source_gitlinks
        else:
            control_paths = profile.require_clean_source_at_commit(
                spec.control_root,
                discovery_environment,
                git,
                private.home,
                spec.control_commit,
            )
            control_gitlinks = profile.gitlinks_at_commit(
                spec.control_root,
                discovery_environment,
                git,
                private.home,
                spec.control_commit,
            )
        qualification_relative = str(
            spec.qualification_path.relative_to(spec.control_root)
        ).replace(os.sep, "/")
        if qualification_relative not in control_paths:
            raise ValueError("qualification is not tracked by its control commit")
        manifest_tree = profile.cargo_manifest_tree_fingerprint(
            spec.root,
            source_paths,
            expected_identity=spec.root_identity,
        )
        if manifest_tree.sha256 != spec.qualification.manifest_tree_sha256:
            raise ValueError("source manifest tree differs from qualification")
        source = profile.capture_source_snapshot(
            spec.root,
            source_paths,
            private.source,
            expected_root_identity=spec.root_identity,
            reject_source_hardlinks=True,
            gitlinks=source_gitlinks,
        )
        control_source = (
            source
            if spec.control_root == spec.root
            else profile.source_fingerprint(
                spec.control_root,
                control_paths,
                expected_identity=spec.control_identity,
                reject_hardlinks=True,
                gitlinks=control_gitlinks,
            )
        )
        profile.build_minimal_git_database(
            caller_root=spec.root,
            snapshot=private.source,
            git=git,
            environment=discovery_environment,
            safe_cwd=private.home,
            expected_commit=spec.commit,
        )
        if profile.cargo_manifest_tree_fingerprint(
            private.source, source_paths
        ) != manifest_tree:
            raise ValueError("source snapshot manifest tree changed")
        profile.install_authenticated_lock(private.source, spec.cargo_lock)
        if profile.closed_git_revision(
            spec.root, discovery_environment, git, private.home
        ) != spec.commit:
            raise ValueError("source revision changed during pair preparation")
        cargo_tool = profile.resolve_isolated_tool(
            "cargo",
            spec.root,
            search_path,
            discovery_environment,
            private,
            rustup_home,
            private.source,
            forbidden_tools,
        )
        rustc_tool = profile.resolve_isolated_tool(
            "rustc",
            spec.root,
            search_path,
            discovery_environment,
            private,
            rustup_home,
            private.source,
            forbidden_tools,
        )
        cargo_version = profile.command_output(
            [profile.tool_invocation_path(cargo_tool), "-Vv"],
            private.home,
            discovery_environment,
        )
        rustc_version = profile.command_output(
            [profile.tool_invocation_path(rustc_tool), "-Vv"],
            private.home,
            discovery_environment,
        )
        if profile.cargo_release(cargo_version) != spec.qualification.rust_release:
            raise ValueError("Cargo release differs from qualification")
        if profile.rustc_release(rustc_version) != spec.qualification.rust_release:
            raise ValueError("rustc release differs from qualification")
        environment = profile.minimal_environment(
            spec.root,
            private.source,
            retained.target,
            JOBS,
            private.cargo_home,
            private.rustup_home,
            private.root,
            Path(profile.tool_invocation_path(rustc_tool)),
            spec.commit,
        )
        environment["RUSTUP_TOOLCHAIN"] = spec.qualification.rust_release
        environment["RUSTUP_AUTO_INSTALL"] = "0"
        profile.expose_private_tools(
            private,
            {"cargo": cargo_tool, "git": git_tool, "rustc": rustc_tool},
            environment,
        )
        cargo_args = profile.normalized_cargo_args(LANES[slot.lane], JOBS)
        profile.validate_cargo_controls(
            cargo_args, spec.root, (cargo_home, rustup_home)
        )
        private_cargo_input = profile.validate_writable_tree(
            private.cargo_home, label="private Cargo cache"
        )
        private_rustup_input = profile.validate_writable_tree(
            private.rustup_home, label="private Rustup tree"
        )
        execution_source = profile.bounded_tree_fingerprint(
            private.source, reject_hardlinks=True
        )
        tools_input = profile.validate_writable_tree(
            private.tools, label="private tool tree"
        )
        profile.make_source_read_only(private.source)
        control_input_identity = {
            "git_revision": spec.control_commit,
            "qualification_path": qualification_relative,
            "source": {
                "bytes": control_source.bytes,
                "deleted": control_source.deleted,
                "files": control_source.files,
                "sha256": control_source.sha256,
            },
        }
        prepared = PreparedPair(
            spec=spec,
            session_id=session.session_id,
            caller_cargo_home=cargo_home,
            caller_rustup_home=rustup_home,
            slot=slot,
            paths=paths,
            lease=lease,
            pair=retained,
            source_paths=source_paths,
            source_gitlinks=source_gitlinks,
            source=source,
            manifest_tree=manifest_tree,
            control_paths=control_paths,
            control_gitlinks=control_gitlinks,
            control_source=control_source,
            qualification_relative=qualification_relative,
            caller_cargo_identity=cargo_identity,
            caller_rustup_identity=rustup_identity,
            cargo_cache_input=cargo_cache_input,
            rustup_input=rustup_input,
            execution_source=execution_source,
            private_cargo_input=private_cargo_input,
            private_rustup_input=private_rustup_input,
            tools_input=tools_input,
            cargo_tool=cargo_tool,
            rustc_tool=rustc_tool,
            git_tool=git_tool,
            cargo_version=cargo_version,
            rustc_version=rustc_version,
            search_path=search_path,
            discovery_environment=discovery_environment,
            environment=environment,
            cargo_args=cargo_args,
            control_input_identity=control_input_identity,
            receipt_path=paths.reports / "cold-final-receipt.json",
        )
        marker = {
            "cargo_home": _path_record(cargo_home, cargo_identity),
            "cargo_lock": _path_record(
                spec.cargo_lock_path, spec.cargo_lock.identity[:2]
            ),
            "cold_capture_id": slot.capture_id,
            "cold_ordinal": slot.ordinal,
            "continuation": _path_record(
                paths.continuation, paths.continuation_identity
            ),
            "control_commit": spec.control_commit,
            "control_root": _path_record(spec.control_root, spec.control_identity),
            "lane": slot.lane,
            "pair_id": slot.pair_id,
            "package_id_source_root": str(private.source),
            "qualification": _path_record(
                spec.qualification_path, spec.qualification.file.identity[:2]
            ),
            "repetition": slot.repetition,
            "revision_role": slot.role,
            "root": _path_record(spec.root, spec.root_identity),
            "rustup_home": _path_record(rustup_home, rustup_identity),
            "schema": PAIR_SCHEMA,
            "session_id": session.session_id,
            "state_root_identity": _identity_json(retained.private.identity),
            "target_root_identity": _identity_json(retained.target_identity),
            "warm_capture_id": slot.mate_capture_id,
            "warm_ordinal": slot.mate_ordinal,
        }
        _write_json_exclusive(paths.reports / "pair.marker.json", marker, compact=True)
        return prepared
    except BaseException:
        cleanup_error: Exception | None = None
        if retained is not None:
            try:
                cleanup_pair(retained)
            except Exception as error:
                cleanup_error = error
        _close_lease(lease)
        if cleanup_error is not None:
            raise ValueError(f"pair preparation and cleanup failed: {cleanup_error}")
        raise


def _checkpoint_callers(prepared: PreparedPair) -> None:
    """Reauthenticate all caller-owned source, qualification, lock, and cache inputs."""

    spec = prepared.spec
    private = prepared.pair.private
    git = profile.tool_invocation_path(prepared.git_tool)
    assert_pair_paths_held(prepared.pair)
    _assert_named_directory(spec.root, spec.root_identity, "caller source root")
    _assert_named_directory(
        spec.control_root, spec.control_identity, "caller control root"
    )
    source_paths = profile.require_clean_source_at_commit(
        spec.root,
        prepared.discovery_environment,
        git,
        private.home,
        spec.commit,
    )
    source = profile.source_fingerprint(
        spec.root,
        source_paths,
        expected_identity=spec.root_identity,
        reject_hardlinks=True,
        gitlinks=prepared.source_gitlinks,
    )
    if source_paths != prepared.source_paths or source != prepared.source:
        raise ValueError("caller source changed during paired profiling")
    if profile.cargo_manifest_tree_fingerprint(
        spec.root,
        source_paths,
        expected_identity=spec.root_identity,
    ) != prepared.manifest_tree:
        raise ValueError("caller manifest tree changed during paired profiling")
    control_paths = profile.require_clean_source_at_commit(
        spec.control_root,
        prepared.discovery_environment,
        git,
        private.home,
        spec.control_commit,
    )
    control_source = profile.source_fingerprint(
        spec.control_root,
        control_paths,
        expected_identity=spec.control_identity,
        reject_hardlinks=True,
        gitlinks=prepared.control_gitlinks,
    )
    if (
        control_paths != prepared.control_paths
        or control_source != prepared.control_source
    ):
        raise ValueError("caller control source changed during paired profiling")
    profile.assert_authenticated_lock_unchanged(spec.cargo_lock)
    authenticated.assert_qualification_unchanged(spec.qualification)
    if profile.cargo_cache_tree_fingerprint(
        prepared.caller_cargo_home,
        expected_identity=prepared.caller_cargo_identity,
        reject_hardlinks=False,
    ) != spec.qualification.cargo_cache_tree:
        raise ValueError(
            "caller Cargo cache changed during paired profiling: "
            f"{prepared.caller_cargo_home}"
        )
    if profile.bounded_tree_fingerprint(
        prepared.caller_rustup_home,
        expected_identity=prepared.caller_rustup_identity,
        reject_hardlinks=True,
    ) != spec.caller_rustup:
        raise ValueError("caller Rustup tree changed during paired profiling")
    profile.assert_snapshot_git_unchanged(
        snapshot=private.source,
        git=git,
        expected_commit=spec.commit,
        safe_cwd=private.home,
        environment=prepared.environment,
    )
    snapshot_lock = private.source / "Cargo.lock"
    if _sha256(profile._read_regular_stable(snapshot_lock, snapshot_lock.lstat())) != (
        spec.qualification.cargo_lock_sha256
    ):
        raise ValueError("private snapshot Cargo.lock changed")
    profile.verify_isolated_tool("cargo", prepared.cargo_tool, prepared.search_path)
    profile.verify_isolated_tool("rustc", prepared.rustc_tool, prepared.search_path)
    profile.verify_isolated_tool("git", prepared.git_tool, prepared.search_path)
    if profile.command_output(
        [profile.tool_invocation_path(prepared.cargo_tool), "-Vv"],
        private.home,
        prepared.discovery_environment,
    ) != prepared.cargo_version:
        raise ValueError("Cargo identity output changed")
    if profile.command_output(
        [profile.tool_invocation_path(prepared.rustc_tool), "-Vv"],
        private.home,
        prepared.discovery_environment,
    ) != prepared.rustc_version:
        raise ValueError("rustc identity output changed")


def _fingerprint_continuation(prepared: PreparedPair) -> dict[str, dict[str, Any]]:
    """Fingerprint all seven trees that must survive cold-to-warm unchanged."""

    assert_pair_paths_held(prepared.pair)
    private = prepared.pair.private
    return {
        "execution_source": profile.tree_fingerprint_json(
            profile.bounded_tree_fingerprint(private.source, reject_hardlinks=True)
        ),
        "cargo_cache": profile.tree_fingerprint_json(
            profile.validate_writable_tree(
                private.cargo_home, label="retained private Cargo cache"
            )
        ),
        "rustup": profile.tree_fingerprint_json(
            profile.validate_writable_tree(
                private.rustup_home, label="retained private Rustup tree"
            )
        ),
        "tools": profile.tree_fingerprint_json(
            profile.validate_writable_tree(
                private.tools, label="retained private tool tree"
            )
        ),
        "home": profile.tree_fingerprint_json(
            profile.validate_writable_tree(private.home, label="retained HOME")
        ),
        "tmp": profile.tree_fingerprint_json(
            profile.validate_writable_tree(
                private.temporary, label="retained temporary tree"
            )
        ),
        "target": profile.tree_fingerprint_json(
            profile.validate_writable_tree(
                prepared.pair.target, label="retained target tree"
            )
        ),
    }


def _input_manifest(
    prepared: PreparedPair,
    *,
    mode: str,
    target_initial: profile.TreeFingerprint,
    private_cargo_input: profile.TreeFingerprint,
    private_rustup_input: profile.TreeFingerprint,
) -> dict[str, Any]:
    spec = prepared.spec
    manifest = profile.capture_input_manifest(
        spec.root,
        prepared.cargo_args,
        JOBS,
        prepared.slot.lane,
        mode == "warm",
        prepared.environment,
        prepared.cargo_tool,
        prepared.rustc_tool,
        prepared.git_tool,
        cargo_lock_sha256=spec.cargo_lock.sha256,
        cargo_lock_bytes=spec.cargo_lock.size,
        qualification_sha256=spec.qualification.file.sha256,
        qualification_bytes=spec.qualification.file.size,
        qualification_artifact_id=spec.qualification.artifact_id,
        qualification_reviewed_by=spec.qualification.reviewed_by,
        cargo_cache_bundle_sha256=spec.qualification.cargo_cache_bundle_sha256,
        cargo_cache_bundle_bytes=spec.qualification.cargo_cache_bundle_bytes,
        cargo_cache_tree=spec.qualification.cargo_cache_tree,
        manifest_tree=prepared.manifest_tree,
        safe_cwd=prepared.pair.private.source,
        source_paths=prepared.source_paths,
        source=prepared.source,
        git_revision=spec.commit,
        cargo_cache=prepared.cargo_cache_input,
        rustup_tree=prepared.rustup_input,
        target_initial=target_initial,
        path_identity=prepared.search_path,
        cargo_version=prepared.cargo_version,
        rustc_version=prepared.rustc_version,
        control_identity=prepared.control_input_identity,
    )
    manifest["required_rust_release"] = spec.qualification.rust_release
    manifest["host"] = _paired_host_identity()
    manifest["package_id_source_root"] = str(prepared.pair.private.source)
    manifest["execution_source"] = profile.tree_fingerprint_json(
        prepared.execution_source
    )
    manifest["private_cargo_input"] = profile.tree_fingerprint_json(
        private_cargo_input
    )
    manifest["private_rustup_input"] = profile.tree_fingerprint_json(
        private_rustup_input
    )
    return manifest


def _capture_report_path(prepared: PreparedPair, slot: CaptureSlot) -> Path:
    return prepared.paths.reports / f"{slot.ordinal:02d}-{slot.mode}.json"


def _receipt_reference(prepared: PreparedPair) -> dict[str, Any]:
    payload = _stable_regular(
        prepared.receipt_path,
        maximum=MAX_RECEIPT_BYTES,
        label="cold-final receipt",
    )
    try:
        document = json.loads(payload)
    except json.JSONDecodeError as error:
        raise ValueError("cold-final receipt is invalid JSON") from error
    if _canonical(document) != payload:
        raise ValueError("cold-final receipt is not canonical compact JSON")
    return {
        "bytes": len(payload),
        "file": prepared.receipt_path.name,
        "sha256": _sha256(payload),
    }


def _pair_metadata(
    prepared: PreparedPair,
    slot: CaptureSlot,
    *,
    warm_initial: dict[str, dict[str, Any]] | None,
) -> dict[str, Any]:
    if prepared.receipt_reference is None:
        raise ValueError("cold-final receipt is unavailable")
    value: dict[str, Any] = {
        "capture_id": slot.capture_id,
        "cold_final_receipt": prepared.receipt_reference,
        "lane": slot.lane,
        "mate_capture_id": slot.mate_capture_id,
        "mate_ordinal": slot.mate_ordinal,
        "mode": slot.mode,
        "pair_id": slot.pair_id,
        "repetition": slot.repetition,
        "revision_role": slot.role,
        "schema": PAIR_SCHEMA,
        "session_id": prepared.session_id,
        "session_ordinal": slot.ordinal,
        "state_root_identity": _identity_json(prepared.pair.private.identity),
        "target_root_identity": _identity_json(prepared.pair.target_identity),
    }
    if warm_initial is not None:
        value["warm_initial"] = warm_initial
    return value


def _run_child(
    prepared: PreparedPair,
    slot: CaptureSlot,
    report_path: Path,
    input_manifest: dict[str, Any],
    *,
    warm_initial: dict[str, dict[str, Any]] | None,
    caller_prechecked: bool = False,
) -> dict[str, Any]:
    """Run and reap one Cargo child; no signal/kill path exists by design."""

    descriptors = profile.reserve_report_paths(report_path)
    identities = profile.reserved_report_identities(descriptors)
    report_fd, messages_fd, stderr_fd = descriptors
    message_log = profile.report_paths(report_path)[1]
    stderr_log = profile.report_paths(report_path)[2]
    messages: BinaryIO | None = None
    errors: BinaryIO | None = None
    try:
        messages = os.fdopen(messages_fd, "wb")
        messages_fd = -1
        errors = os.fdopen(stderr_fd, "wb")
        stderr_fd = -1
        if not caller_prechecked:
            _checkpoint_callers(prepared)
        profile.cargo_target.assert_no_ancestor_cargo_config(
            prepared.pair.private.source
        )
        execution_args = profile.cargo_execution_args(
            prepared.cargo_args, prepared.spec.root, prepared.pair.private.source
        )
        command = [profile.tool_invocation_path(prepared.cargo_tool), *execution_args]
        started_at_unix_ns = time.time_ns()
        started_ns = time.monotonic_ns()
        units_by_key: dict[bytes, dict[str, Any]] = {}
        unit_freshness: dict[bytes, bool] = {}

        def accumulate_message(line: bytes) -> None:
            if not line.strip():
                return
            try:
                message = _strict_json_loads(line)
            except (UnicodeDecodeError, json.JSONDecodeError, ValueError) as error:
                raise ValueError(f"Cargo emitted invalid JSON: {error}") from error
            if not isinstance(message, dict):
                raise ValueError("Cargo emitted a non-object JSON message")
            try:
                unit = profile.artifact_unit(
                    message, prepared.pair.private.source
                )
            except (TypeError, ValueError) as error:
                raise ValueError(f"Cargo emitted an invalid artifact: {error}") from error
            if unit is None:
                return
            if not isinstance(message.get("fresh"), bool):
                raise ValueError("Cargo artifact fresh field is not boolean")
            unit_key = _canonical(unit)
            units_by_key[unit_key] = unit
            if len(units_by_key) > MAX_COMPILE_UNITS:
                raise ValueError("Cargo compiler-unit inventory exceeds its limit")
            unit_freshness[unit_key] = unit_freshness.get(
                unit_key, True
            ) and message["fresh"]

        with messages, errors:
            process = subprocess.Popen(
                command,
                cwd=prepared.pair.private.source,
                env=prepared.environment,
                stdout=subprocess.PIPE,
                stderr=subprocess.PIPE,
            )
            # Repository policy forbids signaling Cargo/rustc.  Always finish
            # draining and reap the child, then handle any validation error.
            returncode, child_usage, message_error = _drain_child(
                process, messages, errors, accumulate_message
            )
        elapsed_ns = time.monotonic_ns() - started_ns
        ended_at_unix_ns = time.time_ns()
        if message_error is not None:
            raise CaptureFailure(message_error)
        _checkpoint_callers(prepared)
        if returncode != 0:
            raise CaptureFailure(f"Cargo capture {slot.ordinal} returned {returncode}")
        target_final = profile.validate_writable_tree(
            prepared.pair.target, label="retained target"
        )
        profile.validate_reserved_report_paths(report_path, identities)
        message_bytes, message_sha = profile._hash_regular_stable(
            message_log, message_log.lstat()
        )
        unit_keys = sorted(units_by_key)
        units = [units_by_key[key] for key in unit_keys]
        fresh_units = sum(unit_freshness[key] for key in unit_keys)
        compiled_units = len(units) - fresh_units
        if not units:
            raise CaptureFailure("Cargo capture produced no compiler units")
        if slot.mode == "cold" and (fresh_units != 0 or compiled_units != len(units)):
            raise CaptureFailure("cold Cargo capture contained fresh compiler units")
        if slot.mode == "warm" and (compiled_units != 0 or fresh_units != len(units)):
            raise CaptureFailure("warm Cargo capture recompiled compiler units")
        input_sha = _sha256(_canonical(input_manifest))
        result = {
            "compiled_units": compiled_units,
            "ended_at_unix_ns": ended_at_unix_ns,
            "elapsed_ns": elapsed_ns,
            "fresh_units": fresh_units,
            "max_rss_raw_before": 0,
            "max_rss_raw": child_usage.ru_maxrss,
            "max_rss_unit": "bytes" if sys.platform == "darwin" else "KiB",
            "message_log": message_log.name,
            "message_log_bytes": message_bytes,
            "message_log_sha256": message_sha,
            "platform": platform.platform(),
            "returncode": returncode,
            "stderr_log": stderr_log.name,
            "started_at_unix_ns": started_at_unix_ns,
            "system_cpu_seconds": child_usage.ru_stime,
            "target_final": profile.tree_fingerprint_json(target_final),
            "timings_html": None,
            "unit_identity": COMPILE_UNIT_IDENTITY,
            "unit_inventory": units,
            "unit_inventory_sha256": _sha256(_canonical(units)),
            "user_cpu_seconds": child_usage.ru_utime,
        }
        report = {
            "input": input_manifest,
            "input_sha256": input_sha,
            "input_validation": {
                "changed_fields": [],
                "error": None,
                "post_input": input_manifest,
                "post_input_sha256": input_sha,
                "private_state_cleanup_error": None,
                "stable": True,
            },
            "pair": _pair_metadata(
                prepared, slot, warm_initial=warm_initial
            ),
            "result": result,
            "schema_version": REPORT_SCHEMA_VERSION,
            "valid": True,
        }
        with os.fdopen(report_fd, "w", encoding="utf-8") as output:
            report_fd = -1
            profile.write_json_stream(output, report)
        profile.validate_reserved_report_paths(report_path, identities)
        prepared.report_identities[slot.capture_id] = identities[0]
        return report
    except BaseException:
        if report_fd >= 0:
            os.close(report_fd)
        for descriptor in (messages_fd, stderr_fd):
            if descriptor >= 0:
                os.close(descriptor)
        try:
            profile.remove_reserved_report_paths(report_path, identities)
        except (OSError, ValueError):
            pass
        raise


def _publish_receipt(
    prepared: PreparedPair,
    cold_slot: CaptureSlot,
    cold_input_sha256: str,
    cold_final: dict[str, dict[str, Any]],
) -> None:
    """Exclusively publish and reauthenticate one canonical cold-final receipt."""

    receipt = {
        "cold_capture_id": cold_slot.capture_id,
        "cold_final": cold_final,
        "cold_input_sha256": cold_input_sha256,
        "cold_ordinal": cold_slot.ordinal,
        "lane": cold_slot.lane,
        "pair_id": cold_slot.pair_id,
        "repetition": cold_slot.repetition,
        "revision_role": cold_slot.role,
        "schema": RECEIPT_SCHEMA,
        "session_id": prepared.session_id,
        "state_root_identity": _identity_json(prepared.pair.private.identity),
        "target_root_identity": _identity_json(prepared.pair.target_identity),
        "warm_capture_id": cold_slot.mate_capture_id,
        "warm_ordinal": cold_slot.mate_ordinal,
    }
    payload = _canonical(receipt)
    if len(payload) > MAX_RECEIPT_BYTES:
        raise ValueError("cold-final receipt exceeds its byte limit")
    _write_exclusive(prepared.receipt_path, payload)
    prepared.receipt_document = receipt
    prepared.receipt_reference = _receipt_reference(prepared)


def _rewrite_cold_pair_envelope(
    prepared: PreparedPair,
    cold_slot: CaptureSlot,
    report: dict[str, Any],
) -> None:
    """Fill the receipt reference into the reserved cold report inode in place."""

    report_path = _capture_report_path(prepared, cold_slot)
    expected_identity = prepared.report_identities.get(cold_slot.capture_id)
    if expected_identity is None:
        raise ValueError("cold report reserved identity is unavailable")
    report["pair"] = _pair_metadata(prepared, cold_slot, warm_initial=None)
    payload = (
        json.dumps(report, ensure_ascii=False, indent=2, sort_keys=True) + "\n"
    ).encode("utf-8")
    descriptor = os.open(
        report_path,
        os.O_WRONLY | getattr(os, "O_CLOEXEC", 0) | getattr(os, "O_NOFOLLOW", 0),
    )
    try:
        opened = os.fstat(descriptor)
        if (
            not stat.S_ISREG(opened.st_mode)
            or opened.st_nlink != 1
            or profile._identity(opened) != expected_identity
        ):
            raise ValueError("cold report path changed before receipt binding")
        os.ftruncate(descriptor, 0)
        _write_all(descriptor, payload)
    finally:
        os.close(descriptor)
    after = report_path.lstat()
    if (
        profile._identity(after) != expected_identity
        or after.st_nlink != 1
        or after.st_size != len(payload)
    ):
        raise ValueError("cold report changed while receipt was bound")


def _capture_cold(
    session: Session,
    prepared: PreparedPair,
    slot: CaptureSlot,
) -> None:
    target_initial = profile.validate_writable_tree(
        prepared.pair.target, label="cold target"
    )
    empty = profile.TreeFingerprint(_sha256(b""), 0, 0, 0)
    if target_initial != empty:
        raise ValueError("paired cold target is not empty")
    input_manifest = _input_manifest(
        prepared,
        mode="cold",
        target_initial=target_initial,
        private_cargo_input=prepared.private_cargo_input,
        private_rustup_input=prepared.private_rustup_input,
    )

    def callback(_pair: RetainedPairState) -> dict[str, Any]:
        # The receipt is published only after the child and every caller check;
        # use a temporary in-memory placeholder while reserving report paths.
        prepared.receipt_reference = {
            "bytes": 1,
            "file": prepared.receipt_path.name,
            "sha256": "0" * 64,
        }
        return _run_child(
            prepared,
            slot,
            _capture_report_path(prepared, slot),
            input_manifest,
            warm_initial=None,
        )

    report = capture_cold(prepared.pair, callback)
    cold_final = _fingerprint_continuation(prepared)
    if cold_final["execution_source"] != input_manifest["execution_source"]:
        raise ValueError("cold execution source changed")
    if cold_final["target"] != report["result"]["target_final"]:
        raise ValueError("cold-final receipt target differs from cold report")
    _publish_receipt(prepared, slot, report["input_sha256"], cold_final)
    _rewrite_cold_pair_envelope(prepared, slot, report)
    session.reports.append(_capture_report_path(prepared, slot))


def _authenticate_receipt_and_continuation(
    prepared: PreparedPair,
    warm_slot: CaptureSlot,
) -> dict[str, dict[str, Any]]:
    reference = _receipt_reference(prepared)
    if reference != prepared.receipt_reference:
        raise ValueError("cold-final receipt identity changed before warm capture")
    payload = _stable_regular(
        prepared.receipt_path,
        maximum=MAX_RECEIPT_BYTES,
        label="cold-final receipt",
    )
    document = json.loads(payload)
    if document != prepared.receipt_document:
        raise ValueError("cold-final receipt document changed before warm capture")
    expected = {
        "session_id": prepared.session_id,
        "pair_id": warm_slot.pair_id,
        "revision_role": warm_slot.role,
        "lane": warm_slot.lane,
        "repetition": warm_slot.repetition,
        "cold_capture_id": warm_slot.mate_capture_id,
        "warm_capture_id": warm_slot.capture_id,
        "cold_ordinal": warm_slot.mate_ordinal,
        "warm_ordinal": warm_slot.ordinal,
        "state_root_identity": _identity_json(prepared.pair.private.identity),
        "target_root_identity": _identity_json(prepared.pair.target_identity),
    }
    if any(document.get(key) != value for key, value in expected.items()):
        raise ValueError("cold-final receipt does not bind this warm capture")
    observed = _fingerprint_continuation(prepared)
    if observed != document.get("cold_final"):
        raise ValueError("retained cold state changed before warm capture")
    return observed


def _capture_warm(
    session: Session,
    prepared: PreparedPair,
    slot: CaptureSlot,
) -> None:
    # Git/tool identity checks may touch HOME or temporary metadata.  Finish
    # them first, then authenticate the seven retained trees immediately
    # before the warm Cargo child starts.
    _checkpoint_callers(prepared)
    warm_initial = _authenticate_receipt_and_continuation(prepared, slot)
    private = prepared.pair.private
    input_manifest = _input_manifest(
        prepared,
        mode="warm",
        target_initial=profile.validate_writable_tree(
            prepared.pair.target, label="warm target"
        ),
        private_cargo_input=profile.validate_writable_tree(
            private.cargo_home, label="warm private Cargo cache"
        ),
        private_rustup_input=profile.validate_writable_tree(
            private.rustup_home, label="warm private Rustup tree"
        ),
    )
    if input_manifest["target_initial"] != warm_initial["target"]:
        raise ValueError("warm target input differs from cold-final receipt")
    if input_manifest["private_cargo_input"] != warm_initial["cargo_cache"]:
        raise ValueError("warm Cargo-cache input differs from cold-final receipt")
    if input_manifest["private_rustup_input"] != warm_initial["rustup"]:
        raise ValueError("warm Rustup input differs from cold-final receipt")

    def callback(_pair: RetainedPairState) -> dict[str, Any]:
        return _run_child(
            prepared,
            slot,
            _capture_report_path(prepared, slot),
            input_manifest,
            warm_initial=warm_initial,
            caller_prechecked=True,
        )

    report = capture_warm(prepared.pair, callback)
    if report["pair"]["cold_final_receipt"] != prepared.receipt_reference:
        raise ValueError("warm report carries the wrong cold-final receipt")
    session.reports.append(_capture_report_path(prepared, slot))


def _cleanup_prepared(prepared: PreparedPair) -> None:
    if prepared.cleaned:
        return
    error: Exception | None = None
    try:
        cleanup_pair(prepared.pair)
    except Exception as observed:
        error = observed
    finally:
        _close_lease(prepared.lease)
        prepared.cleaned = True
    if error is not None:
        raise error


def _report_manifest(session: Session) -> dict[str, Any]:
    rows = []
    for path in session.reports:
        payload = _stable_regular(
            path, maximum=MAX_REPORT_BYTES, label=f"profile report {path}"
        )
        rows.append(
            {
                "bytes": len(payload),
                "path": str(path.relative_to(session.root)),
                "sha256": _sha256(payload),
            }
        )
    return {
        "reports": rows,
        "schema": "iroha-cargo-paired-profile-report-set-v1",
        "session_id": session.session_id,
    }


def run_session(args: argparse.Namespace) -> int:
    (
        specs,
        rustup_home,
        rustup_identity,
        output_root,
        output_identity,
    ) = _validate_run_inputs(args)
    session = _initialize_session(
        args.session_id,
        output_root,
        output_identity,
        specs,
        rustup_home,
        rustup_identity,
    )
    active: dict[str, PreparedPair] = {}
    try:
        for slot in session.schedule:
            if slot.mode == "cold":
                prepared = _prepare_pair(
                    session,
                    slot,
                    specs[slot.role],
                    rustup_home=rustup_home,
                    rustup_identity=rustup_identity,
                )
                active[slot.pair_id] = prepared
                if len(active) > 2:
                    raise AssertionError("paired scheduler retained more than two pairs")
                _capture_cold(session, prepared, slot)
            else:
                prepared = active[slot.pair_id]
                _capture_warm(session, prepared, slot)
                _cleanup_prepared(prepared)
                del active[slot.pair_id]
        if active:
            raise AssertionError("paired scheduler left unfinished pairs")
        if len(session.reports) != SESSION_CAPTURES:
            raise AssertionError("paired scheduler did not publish 48 reports")
        manifest = _report_manifest(session)
        _write_json_exclusive(session.root / "reports.manifest.json", manifest)
        _write_json_exclusive(
            session.root / "session.complete.json",
            {
                "reports": SESSION_CAPTURES,
                "schema": "iroha-cargo-paired-profile-complete-v1",
                "session_id": session.session_id,
            },
            compact=True,
        )
        return 0
    except BaseException as error:
        cleanup_errors = []
        for prepared in tuple(active.values()):
            try:
                _cleanup_prepared(prepared)
            except Exception as cleanup:
                cleanup_errors.append(str(cleanup))
        try:
            _write_json_exclusive(
                session.root / "session.failed.json",
                {
                    "error": f"{type(error).__name__}: {error}",
                    "schema": "iroha-cargo-paired-profile-failure-v1",
                    "session_id": session.session_id,
                },
                compact=True,
            )
        except Exception as marker_error:
            cleanup_errors.append(str(marker_error))
        details = f"; cleanup: {'; '.join(cleanup_errors)}" if cleanup_errors else ""
        raise CaptureFailure(f"paired session failed: {error}{details}") from error
    finally:
        _close_lease(session.lease)


def _parse_identity(value: Any, label: str) -> tuple[int, int]:
    if not isinstance(value, dict) or set(value) != {"device", "inode"}:
        raise ValueError(f"{label} has invalid identity fields")
    device = value.get("device")
    inode = value.get("inode")
    if (
        isinstance(device, bool)
        or not isinstance(device, int)
        or device < 0
        or isinstance(inode, bool)
        or not isinstance(inode, int)
        or inode <= 0
    ):
        raise ValueError(f"{label} has an invalid device/inode")
    return device, inode


def _parse_path_record(value: Any, expected: Path, label: str) -> tuple[int, int]:
    if not isinstance(value, dict) or set(value) != {"identity", "path"}:
        raise ValueError(f"{label} has invalid path-record fields")
    if value.get("path") != str(expected):
        raise ValueError(f"{label} names an unexpected path")
    return _parse_identity(value.get("identity"), f"{label}.identity")


def _stable_json(path: Path, *, maximum: int, label: str) -> dict[str, Any]:
    payload = _stable_regular(path, maximum=maximum, label=label)
    try:
        value = json.loads(payload)
    except json.JSONDecodeError as error:
        raise ValueError(f"{label} is invalid JSON") from error
    if not isinstance(value, dict) or _canonical(value) != payload:
        raise ValueError(f"{label} must be a canonical compact JSON object")
    return value


def _recovery_root_evidence(
    path: Path, expected: tuple[int, int], label: str
) -> dict[str, Any]:
    """Describe a retained root without modifying it.

    After a process crash no open descriptor authenticates an activation
    marker.  A same-uid build child could therefore replace both the marker and
    the named directory.  Recovery may validate evidence, but only an active
    process holding the original descriptors may delete retained state.
    """

    if not os.path.lexists(path):
        return {
            "declared_identity": _identity_json(expected),
            "path": str(path),
            "present": False,
        }
    observed = path.lstat()
    if profile._identity(observed) != expected:
        raise ValueError(f"{label} identity differs from its activation marker")
    if not stat.S_ISDIR(observed.st_mode) or stat.S_ISLNK(observed.st_mode):
        raise ValueError(f"{label} is not a retained directory")
    return {
        "declared_identity": _identity_json(expected),
        "path": str(path),
        "present": True,
    }


def _directory_has_entries(path: Path) -> bool:
    """Check for opaque unmarked evidence without retaining its names."""

    with os.scandir(path) as entries:
        return next(entries, None) is not None


def recover_session(args: argparse.Namespace) -> int:
    """Invalidate an abandoned session while preserving every retained byte."""

    output_root, output_identity = _canonical_directory(
        args.output_root, label="--output-root"
    )
    session_root = output_root / f"paired-{args.session_id}"
    marker_path = session_root / "session.marker.json"
    marker = _stable_json(
        marker_path, maximum=MAX_MARKER_BYTES, label="session marker"
    )
    if marker.get("schema") != SESSION_SCHEMA or marker.get("session_id") != args.session_id:
        raise ValueError("session marker does not bind the requested session")
    _parse_path_record(
        marker.get("output_root"), output_root, "session marker output_root"
    )
    session_identity = _parse_path_record(
        marker.get("session_root"), session_root, "session marker session_root"
    )
    if session_identity != profile._directory_identity(session_root):
        raise ValueError("session root identity changed")
    lease_path = session_root / "session.lock"
    lease_identity = _parse_path_record(
        marker.get("session_lease"), lease_path, "session marker session_lease"
    )
    if _parse_path_record(
        marker.get("output_root"), output_root, "session marker output_root"
    ) != output_identity:
        raise ValueError("output root identity changed")
    session_lease = _acquire_existing_lease(lease_path, lease_identity)
    pair_leases: list[Lease] = []
    try:
        if os.path.lexists(session_root / "session.complete.json"):
            raise ValueError("completed paired sessions cannot be recovered")
        if os.path.lexists(session_root / "session.unusable.json"):
            raise ValueError("paired session is already marked unusable")
        schedule = _schedule(args.session_id)
        expected_pairs = {
            slot.pair_id: slot for slot in schedule if slot.mode == "cold"
        }
        rows = marker.get("pairs")
        if not isinstance(rows, list) or len(rows) != len(expected_pairs):
            raise ValueError("session marker has an invalid pair inventory")
        # Acquire every pair lease before interpreting any continuation
        # evidence.  A later live owner must leave the entire abandoned session
        # untouched, including the unusable marker.
        lease_seen: set[str] = set()
        for row in rows:
            if not isinstance(row, dict):
                raise ValueError("session marker pair row is not an object")
            pair_id = row.get("pair_id")
            if pair_id not in expected_pairs or pair_id in lease_seen:
                raise ValueError("session marker has an unknown or duplicate pair")
            lease_seen.add(pair_id)
            slot = expected_pairs[pair_id]
            if any(
                row.get(key) != expected
                for key, expected in (
                    ("revision_role", slot.role),
                    ("lane", slot.lane),
                    ("repetition", slot.repetition),
                )
            ):
                raise ValueError("session marker pair metadata differs from schedule")
            continuation = session_root / "continuations" / pair_id
            reports = session_root / "reports" / pair_id
            pair_lease_path = session_root / "pairs" / f"{pair_id}.lock"
            continuation_identity = _parse_path_record(
                row.get("continuation"), continuation, "pair continuation"
            )
            reports_identity = _parse_path_record(
                row.get("reports"), reports, "pair reports"
            )
            pair_lease_identity = _parse_path_record(
                row.get("lease"), pair_lease_path, "pair lease"
            )
            _assert_named_directory(continuation, continuation_identity, "continuation")
            _assert_named_directory(reports, reports_identity, "reports")
            pair_leases.append(
                _acquire_existing_lease(pair_lease_path, pair_lease_identity)
            )
        if lease_seen != set(expected_pairs):
            raise ValueError("session marker omitted a scheduled pair")
        seen: set[str] = set()
        recovered: list[dict[str, Any]] = []
        for row in rows:
            if not isinstance(row, dict):
                raise ValueError("session marker pair row is not an object")
            pair_id = row.get("pair_id")
            if pair_id not in expected_pairs or pair_id in seen:
                raise ValueError("session marker has an unknown or duplicate pair")
            seen.add(pair_id)
            slot = expected_pairs[pair_id]
            if any(
                row.get(key) != expected
                for key, expected in (
                    ("revision_role", slot.role),
                    ("lane", slot.lane),
                    ("repetition", slot.repetition),
                )
            ):
                raise ValueError("session marker pair metadata differs from schedule")
            continuation = session_root / "continuations" / pair_id
            reports = session_root / "reports" / pair_id
            pair_lease_path = session_root / "pairs" / f"{pair_id}.lock"
            continuation_identity = _parse_path_record(
                row.get("continuation"), continuation, "pair continuation"
            )
            reports_identity = _parse_path_record(
                row.get("reports"), reports, "pair reports"
            )
            pair_lease_identity = _parse_path_record(
                row.get("lease"), pair_lease_path, "pair lease"
            )
            _assert_named_directory(continuation, continuation_identity, "continuation")
            _assert_named_directory(reports, reports_identity, "reports")
            pair_marker_path = reports / "pair.marker.json"
            retained: list[dict[str, Any]] = []
            marker_present = os.path.lexists(pair_marker_path)
            if marker_present:
                pair_marker = _stable_json(
                    pair_marker_path,
                    maximum=MAX_RECEIPT_BYTES,
                    label="pair marker",
                )
                if any(
                    pair_marker.get(key) != expected
                    for key, expected in (
                        ("schema", PAIR_SCHEMA),
                        ("session_id", args.session_id),
                        ("pair_id", pair_id),
                        ("revision_role", slot.role),
                        ("lane", slot.lane),
                        ("repetition", slot.repetition),
                        ("cold_capture_id", slot.capture_id),
                        ("cold_ordinal", slot.ordinal),
                        ("warm_capture_id", slot.mate_capture_id),
                        ("warm_ordinal", slot.mate_ordinal),
                    )
                ):
                    raise ValueError("pair marker does not match the fixed schedule")
                state_identity = _parse_identity(
                    pair_marker.get("state_root_identity"), "pair state identity"
                )
                target_identity = _parse_identity(
                    pair_marker.get("target_root_identity"), "pair target identity"
                )
                receipt_path = reports / "cold-final-receipt.json"
                if receipt_path.exists():
                    receipt = _stable_json(
                        receipt_path,
                        maximum=MAX_RECEIPT_BYTES,
                        label="cold-final receipt",
                    )
                    if any(
                        receipt.get(key) != pair_marker.get(key)
                        for key in (
                            "session_id",
                            "pair_id",
                            "revision_role",
                            "lane",
                            "repetition",
                            "cold_capture_id",
                            "cold_ordinal",
                            "warm_capture_id",
                            "warm_ordinal",
                            "state_root_identity",
                            "target_root_identity",
                        )
                    ) or receipt.get("schema") != RECEIPT_SCHEMA:
                        raise ValueError("cold-final receipt does not match pair marker")
                retained.extend(
                    (
                        _recovery_root_evidence(
                            continuation / "state",
                            state_identity,
                            "retained pair state",
                        ),
                        _recovery_root_evidence(
                            continuation / "target",
                            target_identity,
                            "retained pair target",
                        ),
                    )
                )
            else:
                # A crash can occur after a retained root is created and before
                # its activation marker is published.  Such state is opaque and
                # deliberately left for manual operator disposition.
                retained.append(
                    {
                        "path": str(continuation),
                        "present": _directory_has_entries(continuation),
                    }
                )
            recovered.append(
                {
                    "pair_id": pair_id,
                    "pair_marker_present": marker_present,
                    "retained": retained,
                }
            )
        if seen != set(expected_pairs):
            raise ValueError("session marker omitted a scheduled pair")
        _write_json_exclusive(
            session_root / "session.unusable.json",
            {
                "pairs": recovered,
                "schema": "iroha-cargo-paired-profile-unusable-v1",
                "session_id": args.session_id,
            },
            compact=True,
        )
        return 0
    finally:
        for lease in reversed(pair_leases):
            _close_lease(lease)
        _close_lease(session_lease)


def main(argv: Sequence[str] | None = None) -> int:
    args = parse_args(argv)
    try:
        if args.operation == "recover":
            return recover_session(args)
        return run_session(args)
    except (OSError, ValueError, subprocess.SubprocessError) as error:
        print(f"run_paired_cargo_profiles: {error}", file=sys.stderr)
        return 2


if __name__ == "__main__":
    raise SystemExit(main())
