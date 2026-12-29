#!/usr/bin/env python3
"""Prepare a byte-authenticated, execution-disabled formal/fuzz PR handoff.

Invoke this entry point as ``python3 -I -S`` so CPython cannot load caller or
site-controlled code before the handoff's own bootstrap checks begin.

The checked qualification remains pending.  This command first validates that
template and a separately transported external Q, then authenticates disjoint
clean control/source commits and publishes a no-clobber canonical receipt.
Cargo, test, workload, artifact-download, credential, and network operations do
not exist in this command.  The receipt remains blocked until independently
reviewed kernel write isolation is available.
"""

from __future__ import annotations

import sys

# This check must precede every non-builtin import and every read of the
# interpreter search path. Importing the module remains available to tests.
if __name__ == "__main__" and (
    sys.implementation.name != "cpython"
    or not sys.flags.isolated
    or not sys.flags.no_site
):
    print(
        "prepare_authenticated_formal_fuzz_handoff requires CPython -I -S",
        file=sys.stderr,
    )
    raise SystemExit(2)

# The pending/Q corridor must not create ignored bytecode state in control C.
sys.dont_write_bytecode = True
# The script directory can contain ignored/untracked files. Keep it and other
# caller-added import roots outside the pre-Q bootstrap path; the interpreter
# installation is an explicit host trust boundary.
_ORIGINAL_SYS_PATH = list(sys.path)
_BASE_PREFIX = sys.base_prefix.replace("\\", "/").rstrip("/")


def _trusted_bootstrap_path(value: object) -> bool:
    if not isinstance(value, str) or not value:
        return False
    normalized = value.replace("\\", "/").rstrip("/")
    if any(part in {".", ".."} for part in normalized.split("/")):
        return False
    if sys.platform in {"darwin", "win32"}:
        normalized = normalized.casefold()
        prefix = _BASE_PREFIX.casefold()
    else:
        prefix = _BASE_PREFIX
    return normalized == prefix or normalized.startswith(prefix + "/")


sys.path[:] = [entry for entry in sys.path if _trusted_bootstrap_path(entry)]

import argparse
from contextlib import ExitStack, contextmanager
from dataclasses import dataclass
import hashlib
import os
from pathlib import Path, PurePosixPath
import re
import secrets
import shutil
import stat
import subprocess
import types
from typing import Any, Dict, Iterator, Optional, Sequence, Tuple

_CONTRACT_PATH = Path(__file__).resolve(strict=True).with_name(
    "authenticated_formal_fuzz_handoff.py"
)
_CONTRACT_FLAGS = os.O_RDONLY | getattr(os, "O_CLOEXEC", 0)
_CONTRACT_FLAGS |= getattr(os, "O_NOFOLLOW", 0)
_CONTRACT_DESCRIPTOR = os.open(_CONTRACT_PATH, _CONTRACT_FLAGS)
try:
    _CONTRACT_BEFORE = os.fstat(_CONTRACT_DESCRIPTOR)
    if (
        not stat.S_ISREG(_CONTRACT_BEFORE.st_mode)
        or _CONTRACT_BEFORE.st_nlink != 1
        or not 0 < _CONTRACT_BEFORE.st_size <= 1024 * 1024
    ):
        raise RuntimeError("authenticated formal/fuzz contract source is unsafe")
    _CONTRACT_BYTES_BUFFER = bytearray()
    while len(_CONTRACT_BYTES_BUFFER) <= 1024 * 1024:
        _CONTRACT_CHUNK = os.read(_CONTRACT_DESCRIPTOR, 64 * 1024)
        if not _CONTRACT_CHUNK:
            break
        _CONTRACT_BYTES_BUFFER.extend(_CONTRACT_CHUNK)
    _BOOTSTRAP_CONTRACT_BYTES = bytes(_CONTRACT_BYTES_BUFFER)
    _CONTRACT_AFTER = os.fstat(_CONTRACT_DESCRIPTOR)
    _CONTRACT_NAMED = os.stat(_CONTRACT_PATH, follow_symlinks=False)
    _CONTRACT_STABLE_FIELDS = (
        "st_dev",
        "st_ino",
        "st_mode",
        "st_nlink",
        "st_uid",
        "st_size",
        "st_mtime_ns",
        "st_ctime_ns",
    )
    _CONTRACT_IDENTITY = tuple(
        int(getattr(_CONTRACT_BEFORE, field))
        for field in _CONTRACT_STABLE_FIELDS
    )
    if (
        len(_BOOTSTRAP_CONTRACT_BYTES) != _CONTRACT_BEFORE.st_size
        or tuple(
            int(getattr(_CONTRACT_AFTER, field))
            for field in _CONTRACT_STABLE_FIELDS
        )
        != _CONTRACT_IDENTITY
        or tuple(
            int(getattr(_CONTRACT_NAMED, field))
            for field in _CONTRACT_STABLE_FIELDS
        )
        != _CONTRACT_IDENTITY
    ):
        raise RuntimeError("authenticated formal/fuzz contract source changed")
finally:
    os.close(_CONTRACT_DESCRIPTOR)

_CONTRACT_MODULE_NAME = "_iroha_authenticated_formal_fuzz_handoff_bootstrap"
contract = types.ModuleType(_CONTRACT_MODULE_NAME)
contract.__file__ = str(_CONTRACT_PATH)
contract.__package__ = ""
contract.__cached__ = None
sys.modules[_CONTRACT_MODULE_NAME] = contract
exec(
    compile(
        _BOOTSTRAP_CONTRACT_BYTES,
        str(_CONTRACT_PATH),
        "exec",
        dont_inherit=True,
    ),
    contract.__dict__,
)
if __name__ != "__main__":
    # An importing test/application owns its interpreter search path. The CLI
    # itself keeps only trusted interpreter roots through the complete run.
    sys.path[:] = _ORIGINAL_SYS_PATH


CONTROL_SCRIPT_ROOT = Path(__file__).resolve().parents[1]
COMMON_CONTROL_TRACKED_FILES = (
    "scripts/authenticated_cargo_target.py",
    "scripts/authenticated_formal_fuzz_handoff.py",
    "scripts/authenticated_source_identity.py",
    "scripts/prepare_authenticated_formal_fuzz_handoff.py",
    "scripts/profile_cargo_build.py",
)


def _control_tracked_files(corridor: str) -> Tuple[str, ...]:
    return (
        contract.PENDING_PATHS[corridor],
        *COMMON_CONTROL_TRACKED_FILES,
    )
AUTHENTICATED_MODULES = (
    ("authenticated_cargo_target", "scripts/authenticated_cargo_target.py"),
    ("profile_cargo_build", "scripts/profile_cargo_build.py"),
    (
        "authenticated_source_identity",
        "scripts/authenticated_source_identity.py",
    ),
)
READ_CHUNK_BYTES = 1024 * 1024
MAX_CONTROL_FILE_BYTES = 1024 * 1024
MAX_GIT_SCALAR_BYTES = 256
MAX_CONTROL_GIT_INVENTORY_BYTES = 16 * 1024
STABLE_STAT_FIELDS = (
    "st_dev",
    "st_ino",
    "st_mode",
    "st_nlink",
    "st_uid",
    "st_size",
    "st_mtime_ns",
    "st_ctime_ns",
)


@dataclass(frozen=True)
class HeldDirectory:
    """One canonical directory retained by descriptor during preparation."""

    path: Path
    descriptor: int
    identity: Tuple[int, ...]


@dataclass(frozen=True)
class HeldFile:
    """One stable bounded regular file retained by descriptor."""

    path: Path
    descriptor: int
    identity: Tuple[int, ...]
    payload: bytes


@dataclass(frozen=True)
class HeldExternalFile:
    """One external file plus its still-held canonical parent directory."""

    path: Path
    descriptor: int
    identity: Tuple[int, ...]
    payload: bytes
    parent: HeldDirectory


@dataclass(frozen=True)
class PublishedFile:
    """Rollback authority retained until every held input has closed cleanly."""

    name: str
    parent_path: Path
    parent_descriptor: int
    parent_identity: Tuple[int, ...]
    file_descriptor: int
    inode: Tuple[int, int]


def _bounded_child_output(
    command: Sequence[str],
    *,
    cwd: Path,
    environment: Dict[str, str],
    maximum: int,
    label: str,
) -> bytes:
    """Capture one owned child's merged output with a hard in-read cap."""

    if maximum <= 0:
        raise ValueError(label + " output byte limit must be positive")
    process = subprocess.Popen(
        list(command),
        cwd=cwd,
        env=environment,
        stdin=subprocess.DEVNULL,
        stdout=subprocess.PIPE,
        stderr=subprocess.STDOUT,
    )
    stream = process.stdout
    if stream is None:
        if process.poll() is None:
            try:
                process.kill()
            except ProcessLookupError:
                pass
        process.wait()
        raise RuntimeError(label + " child omitted its output pipe")
    waited = False
    try:
        payload = bytearray()
        while len(payload) <= maximum:
            chunk = stream.read(min(64 * 1024, maximum + 1 - len(payload)))
            if not chunk:
                break
            payload.extend(chunk)
        if len(payload) > maximum:
            raise ValueError(label + " output exceeds its byte limit")
        returncode = process.wait()
        waited = True
        if returncode != 0:
            raise subprocess.CalledProcessError(
                returncode, list(command), output=bytes(payload)
            )
        return bytes(payload)
    finally:
        if not waited:
            try:
                if process.poll() is None:
                    try:
                        process.kill()
                    except ProcessLookupError:
                        pass
            finally:
                try:
                    stream.close()
                finally:
                    process.wait()
        else:
            stream.close()


def _bounded_child_text(
    command: Sequence[str],
    *,
    cwd: Path,
    environment: Dict[str, str],
    maximum: int,
    label: str,
) -> str:
    """Capture bounded child output and decode strict UTF-8 after EOF."""

    payload = _bounded_child_output(
        command,
        cwd=cwd,
        environment=environment,
        maximum=maximum,
        label=label,
    )
    try:
        return payload.decode("utf-8", errors="strict").strip()
    except UnicodeDecodeError as error:
        raise ValueError(label + " output is not UTF-8") from error


def _parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--corridor", choices=contract.CORRIDORS, required=True)
    parser.add_argument("--control-root", type=Path, required=True)
    parser.add_argument("--control-commit", required=True)
    parser.add_argument("--source-root", type=Path, required=True)
    parser.add_argument("--source-commit", required=True)
    parser.add_argument("--external-qualification", type=Path, required=True)
    parser.add_argument("--qualification-artifact-id", required=True)
    parser.add_argument("--qualification-bytes", required=True)
    parser.add_argument("--qualification-sha256", required=True)
    parser.add_argument("--out", type=Path, required=True)
    return parser


def _stable(metadata: os.stat_result) -> Tuple[int, ...]:
    return tuple(int(getattr(metadata, field)) for field in STABLE_STAT_FIELDS)


def _inode(metadata: os.stat_result) -> Tuple[int, int]:
    return int(metadata.st_dev), int(metadata.st_ino)


def _identity_document(identity: Tuple[int, ...]) -> Dict[str, int]:
    return {
        field: int(value) for field, value in zip(STABLE_STAT_FIELDS, identity)
    }


def _canonical_directory(path: Path, *, label: str) -> Path:
    absolute = path.absolute()
    resolved = absolute.resolve(strict=True)
    if (
        absolute != resolved
        or absolute.is_symlink()
        or not absolute.is_dir()
        or resolved == Path(resolved.anchor)
    ):
        raise ValueError(label + " must be a canonical non-symlink non-root directory")
    return resolved


def _require_control_modules(control_root: Path) -> None:
    expected = (
        (
            Path(__file__).resolve(strict=True),
            "scripts/prepare_authenticated_formal_fuzz_handoff.py",
        ),
        (
            Path(contract.__file__).resolve(strict=True),
            "scripts/authenticated_formal_fuzz_handoff.py",
        ),
    )
    for observed, relative in expected:
        if observed != control_root.joinpath(*PurePosixPath(relative).parts):
            raise ValueError(
                "authenticated formal/fuzz control module resolved outside "
                "control root"
            )


def _require_late_control_modules(
    control_root: Path, source_helper: Any, profile: Any
) -> None:
    cargo_target = getattr(profile, "cargo_target", None)
    if cargo_target is None or not getattr(cargo_target, "__file__", None):
        raise ValueError("authenticated Cargo target helper did not resolve")
    expected = (
        (
            Path(source_helper.__file__).resolve(strict=True),
            "scripts/authenticated_source_identity.py",
        ),
        (
            Path(profile.__file__).resolve(strict=True),
            "scripts/profile_cargo_build.py",
        ),
        (
            Path(cargo_target.__file__).resolve(strict=True),
            "scripts/authenticated_cargo_target.py",
        ),
    )
    for observed, relative in expected:
        if observed != control_root.joinpath(*PurePosixPath(relative).parts):
            raise ValueError("late formal/fuzz control module resolved outside control root")


@contextmanager
def _held_directory(
    path: Path, *, label: str, mutable: bool = False
) -> Iterator[HeldDirectory]:
    canonical = _canonical_directory(path, label=label)
    flags = os.O_RDONLY | getattr(os, "O_DIRECTORY", 0)
    flags |= getattr(os, "O_CLOEXEC", 0) | getattr(os, "O_NOFOLLOW", 0)
    descriptor = os.open(canonical, flags)
    try:
        before = os.fstat(descriptor)
        identity = _stable(before)
        if not stat.S_ISDIR(before.st_mode):
            raise ValueError(label + " must be a directory")
        named = os.stat(canonical, follow_symlinks=False)
        if _stable(named) != identity:
            raise ValueError(label + " changed while opened")
        held = HeldDirectory(canonical, descriptor, identity)
        yield held
        after = os.fstat(descriptor)
        named_after = os.stat(canonical, follow_symlinks=False)
        stable_after = _stable(after)
        named_identity = _stable(named_after)
        unchanged = (
            stable_after == identity and named_identity == identity
            if not mutable
            else _inode(after) == _inode(before)
            and _inode(named_after) == _inode(before)
            and after.st_mode == before.st_mode
            and named_after.st_mode == before.st_mode
            and after.st_uid == before.st_uid
            and named_after.st_uid == before.st_uid
        )
        if not unchanged:
            raise ValueError(label + " changed during preparation")
    finally:
        os.close(descriptor)


def _open_relative(root_descriptor: int, relative: str, *, directory: bool) -> int:
    pure = PurePosixPath(relative)
    if (
        not relative
        or "\\" in relative
        or pure.is_absolute()
        or pure.as_posix() != relative
        or any(part in {"", ".", ".."} for part in pure.parts)
        or len(relative.encode("utf-8")) > 4096
        or len(pure.parts) > 128
    ):
        raise ValueError("relative input path is unsafe")
    current = os.dup(root_descriptor)
    try:
        for part in pure.parts[:-1]:
            flags = os.O_RDONLY | getattr(os, "O_DIRECTORY", 0)
            flags |= getattr(os, "O_CLOEXEC", 0) | getattr(os, "O_NOFOLLOW", 0)
            following = os.open(part, flags, dir_fd=current)
            os.close(current)
            current = following
        flags = os.O_RDONLY | getattr(os, "O_CLOEXEC", 0)
        flags |= getattr(os, "O_NOFOLLOW", 0)
        if directory:
            flags |= getattr(os, "O_DIRECTORY", 0)
        result = os.open(pure.parts[-1], flags, dir_fd=current)
        return result
    finally:
        os.close(current)


def _read_descriptor(descriptor: int, *, maximum: int, label: str) -> bytes:
    payload = bytearray()
    os.lseek(descriptor, 0, os.SEEK_SET)
    while len(payload) <= maximum:
        chunk = os.read(
            descriptor, min(READ_CHUNK_BYTES, maximum + 1 - len(payload))
        )
        if not chunk:
            break
        payload.extend(chunk)
    if len(payload) > maximum:
        raise ValueError(label + " exceeds its byte limit")
    return bytes(payload)


def _same_named_relative(
    root: HeldDirectory, relative: str, expected: Tuple[int, ...]
) -> bool:
    descriptor = _open_relative(root.descriptor, relative, directory=False)
    try:
        return _stable(os.fstat(descriptor)) == expected
    finally:
        os.close(descriptor)


@contextmanager
def _held_relative_file(
    root: HeldDirectory, relative: str, *, maximum: int, label: str
) -> Iterator[HeldFile]:
    descriptor = _open_relative(root.descriptor, relative, directory=False)
    try:
        before = os.fstat(descriptor)
        identity = _stable(before)
        if (
            not stat.S_ISREG(before.st_mode)
            or before.st_nlink != 1
            or not 0 < before.st_size <= maximum
            or not _same_named_relative(root, relative, identity)
        ):
            raise ValueError(label + " must be a bounded singly linked regular file")
        payload = _read_descriptor(descriptor, maximum=maximum, label=label)
        if len(payload) != before.st_size or _stable(os.fstat(descriptor)) != identity:
            raise ValueError(label + " changed while read")
        held = HeldFile(
            root.path.joinpath(*PurePosixPath(relative).parts),
            descriptor,
            identity,
            payload,
        )
        yield held
        if (
            _stable(os.fstat(descriptor)) != identity
            or not _same_named_relative(root, relative, identity)
            or _read_descriptor(descriptor, maximum=maximum, label=label) != payload
            or _stable(os.fstat(descriptor)) != identity
        ):
            raise ValueError(label + " changed during preparation")
    finally:
        os.close(descriptor)


def _canonical_file(path: Path, *, label: str) -> Tuple[Path, Path]:
    absolute = path.absolute()
    resolved = absolute.resolve(strict=True)
    parent = absolute.parent.resolve(strict=True)
    if (
        absolute != resolved
        or absolute != parent / absolute.name
        or absolute.name in {"", ".", ".."}
        or absolute.is_symlink()
        or not absolute.is_file()
    ):
        raise ValueError(label + " must be one canonical non-symlink file")
    return absolute, parent


@contextmanager
def _held_external_file(path: Path, *, label: str) -> Iterator[HeldExternalFile]:
    absolute, parent = _canonical_file(path, label=label)
    with _held_directory(parent, label=label + " parent") as held_parent:
        descriptor = os.open(
            absolute.name,
            os.O_RDONLY
            | getattr(os, "O_CLOEXEC", 0)
            | getattr(os, "O_NOFOLLOW", 0),
            dir_fd=held_parent.descriptor,
        )
        try:
            before = os.fstat(descriptor)
            identity = _stable(before)
            if (
                not stat.S_ISREG(before.st_mode)
                or before.st_nlink != 1
                or not 0 < before.st_size <= contract.MAX_RECORD_BYTES
            ):
                raise ValueError(label + " must be a bounded singly linked regular file")
            named = os.stat(
                absolute.name,
                dir_fd=held_parent.descriptor,
                follow_symlinks=False,
            )
            if _stable(named) != identity:
                raise ValueError(label + " changed while opened")
            payload = _read_descriptor(
                descriptor, maximum=contract.MAX_RECORD_BYTES, label=label
            )
            if len(payload) != before.st_size or _stable(os.fstat(descriptor)) != identity:
                raise ValueError(label + " changed while read")
            yield HeldExternalFile(
                absolute,
                descriptor,
                identity,
                payload,
                held_parent,
            )
            named_after = os.stat(
                absolute.name,
                dir_fd=held_parent.descriptor,
                follow_symlinks=False,
            )
            if (
                _stable(named_after) != identity
                or _stable(os.fstat(descriptor)) != identity
                or _read_descriptor(
                    descriptor, maximum=contract.MAX_RECORD_BYTES, label=label
                )
                != payload
                or _stable(os.fstat(descriptor)) != identity
            ):
                raise ValueError(label + " changed during preparation")
        finally:
            os.close(descriptor)


def _inside(path: Path, root: Path) -> bool:
    return os.path.commonpath((str(path), str(root))) == str(root)


def _directory_has_ancestor(
    directory: HeldDirectory, ancestor: HeldDirectory
) -> bool:
    target = _inode(os.fstat(ancestor.descriptor))
    current = os.dup(directory.descriptor)
    try:
        for _depth in range(4096):
            current_inode = _inode(os.fstat(current))
            if current_inode == target:
                return True
            flags = os.O_RDONLY | getattr(os, "O_DIRECTORY", 0)
            flags |= getattr(os, "O_CLOEXEC", 0) | getattr(
                os, "O_NOFOLLOW", 0
            )
            parent = os.open("..", flags, dir_fd=current)
            parent_inode = _inode(os.fstat(parent))
            os.close(current)
            current = parent
            if parent_inode == current_inode:
                return False
        raise ValueError("directory ancestry exceeds its bound")
    finally:
        os.close(current)


def _require_disjoint_directories(
    left: HeldDirectory, right: HeldDirectory, *, label: str
) -> None:
    if _directory_has_ancestor(left, right) or _directory_has_ancestor(
        right, left
    ):
        raise ValueError(label + " must be pairwise disjoint")


def _require_private_output_parent(parent: HeldDirectory) -> None:
    metadata = os.fstat(parent.descriptor)
    expected_uid = os.geteuid()
    if (
        metadata.st_uid != expected_uid
        or stat.S_IMODE(metadata.st_mode) != 0o700
    ):
        raise ValueError(
            "handoff output parent must be current-user-owned mode 0700"
        )


def _require_disjoint_roots(control: HeldDirectory, source: HeldDirectory) -> None:
    _require_disjoint_directories(
        control, source, label="control and source roots"
    )


def _require_external(path: Path, roots: Sequence[Path], *, label: str) -> None:
    if any(_inside(path, root) for root in roots):
        raise ValueError(label + " must be external to control and source roots")


def _canonical_output(path: Path, roots: Sequence[Path], qualification: Path) -> Tuple[Path, Path]:
    absolute = path.absolute()
    parent = absolute.parent.resolve(strict=True)
    if (
        absolute != parent / absolute.name
        or absolute.name in {"", ".", ".."}
        or parent == Path(parent.anchor)
    ):
        raise ValueError("--out must be normalized in an existing non-root directory")
    _require_external(absolute, roots, label="--out")
    if absolute == qualification:
        raise ValueError("--out and external qualification must be distinct")
    qualification_parent = qualification.parent
    if _inside(parent, qualification_parent) or _inside(
        qualification_parent, parent
    ):
        raise ValueError(
            "--out and external qualification parents must be disjoint"
        )
    if os.path.lexists(absolute):
        raise FileExistsError("refusing to replace existing handoff output")
    return absolute, parent


def _require_no_root_lock(root: HeldDirectory, *, label: str) -> None:
    try:
        os.stat("Cargo.lock", dir_fd=root.descriptor, follow_symlinks=False)
    except FileNotFoundError:
        return
    raise ValueError(label + " root must not contain Cargo.lock")


def _source_identity(
    root: HeldDirectory,
    commit: str,
    *,
    label: str,
    source_helper: Any,
) -> Dict[str, Any]:
    document = source_helper.source_identity_document(root.path, commit)
    if not isinstance(document, dict) or set(document) != {
        "source_commit",
        "workspace_source_manifest",
    }:
        raise ValueError(label + " source identity is ambiguous")
    if document["source_commit"] != commit:
        raise ValueError(label + " source identity commit differs")
    manifest = contract.source_manifest(
        document["workspace_source_manifest"], label=label
    )
    return {
        "commit": commit,
        "root": str(root.path),
        "root_identity": _identity_document(root.identity),
        "workspace_source_manifest": manifest,
    }


@contextmanager
def _execute_authenticated_control_modules(
    held_files: Dict[str, HeldFile],
) -> Iterator[Any]:
    """Execute the late helper stack only from already authenticated bytes."""

    missing = {
        relative for _name, relative in AUTHENTICATED_MODULES
    }.difference(held_files)
    if missing:
        raise ValueError("authenticated control module bytes are incomplete")
    absent = object()
    previous = {
        name: sys.modules.get(name, absent)
        for name, _relative in AUTHENTICATED_MODULES
    }
    original_path = list(sys.path)
    loaded: Dict[str, Any] = {}
    try:
        for name, relative in AUTHENTICATED_MODULES:
            held = held_files[relative]
            module = types.ModuleType(name)
            module.__file__ = str(held.path)
            module.__package__ = ""
            module.__cached__ = None
            sys.modules[name] = module
            code = compile(held.payload, str(held.path), "exec", dont_inherit=True)
            exec(code, module.__dict__)
            loaded[name] = module
        yield loaded["authenticated_source_identity"]
    finally:
        sys.path[:] = original_path
        for name, _relative in reversed(AUTHENTICATED_MODULES):
            prior = previous.get(name, absent)
            if prior is absent:
                sys.modules.pop(name, None)
            else:
                sys.modules[name] = prior


@contextmanager
def _require_control_files_tracked(
    control: HeldDirectory,
    source: HeldDirectory,
    control_commit: str,
    control_files: Tuple[str, ...],
) -> Iterator[Any]:
    environment = {
        key: os.environ[key]
        for key in ("PATH", "SYSTEMROOT")
        if key in os.environ and os.environ[key]
    }
    environment.setdefault("PATH", os.defpath)
    for entry in environment["PATH"].split(os.pathsep):
        if not entry or not Path(entry).is_absolute():
            raise ValueError("Git PATH entries must be absolute and non-empty")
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
            "HOME": str(control.path.parent),
            "LANG": "C",
            "LC_ALL": "C",
        }
    )
    found = shutil.which("git", path=environment["PATH"])
    if found is None:
        raise ValueError("Git is required after external Q authentication")
    git = Path(found).absolute().resolve(strict=True)
    metadata = git.stat()
    if not stat.S_ISREG(metadata.st_mode) or not os.access(git, os.X_OK):
        raise ValueError("Git must resolve to an executable regular file")
    with _held_directory(git.parent, label="Git tool parent") as git_parent:
        for protected, label in (
            (control, "control root"),
            (source, "source root"),
        ):
            _require_disjoint_directories(
                git_parent,
                protected,
                label="Git tool parent and " + label,
            )
        prefix = [
            str(git),
            "--no-pager",
            "--no-optional-locks",
            "-c",
            "core.fsmonitor=false",
            "-c",
            "core.hooksPath=" + os.devnull,
            "-c",
            "core.untrackedCache=false",
            "-c",
            "core.excludesFile=" + os.devnull,
            "-C",
            str(control.path),
        ]
        revision = _bounded_child_text(
            [*prefix, "rev-parse", "--verify", "HEAD^{commit}"],
            cwd=control.path.parent,
            environment=environment,
            maximum=MAX_GIT_SCALAR_BYTES,
            label="control HEAD revision",
        )
        if revision != control_commit:
            raise ValueError("control HEAD differs before helper import")
        object_format = _bounded_child_text(
            [*prefix, "rev-parse", "--show-object-format"],
            cwd=control.path.parent,
            environment=environment,
            maximum=MAX_GIT_SCALAR_BYTES,
            label="control Git object format",
        )
        oid_length = {"sha1": 40, "sha256": 64}.get(object_format)
        if oid_length is None:
            raise ValueError("control Git object format is unsupported")
        raw = _bounded_child_output(
            [
                *prefix,
                "ls-tree",
                "-z",
                "--full-tree",
                control_commit,
                "--",
                *control_files,
            ],
            cwd=control.path.parent,
            environment=environment,
            maximum=MAX_CONTROL_GIT_INVENTORY_BYTES,
            label="control file Git inventory",
        )
    entries: Dict[str, Tuple[str, str]] = {}
    for record in (row for row in raw.split(b"\0") if row):
        header, separator, encoded_path = record.partition(b"\t")
        fields = header.split(b" ")
        if separator != b"\t" or len(fields) != 3:
            raise ValueError("control file Git inventory is malformed")
        encoded_mode, kind, encoded_oid = fields
        if (
            encoded_mode not in {b"100644", b"100755"}
            or kind != b"blob"
            or len(encoded_oid) != oid_length
            or re.fullmatch(b"[0-9a-f]+", encoded_oid) is None
        ):
            raise ValueError("control file Git entry is not a regular blob")
        relative = encoded_path.decode("utf-8", errors="strict")
        if relative in entries:
            raise ValueError("control file Git inventory contains duplicates")
        entries[relative] = (encoded_mode.decode(), encoded_oid.decode())
    if set(entries) != set(control_files):
        raise ValueError("formal/fuzz control files must all be tracked by the commit")

    with ExitStack() as held_stack:
        held_files = {}
        for relative in control_files:
            held = held_stack.enter_context(
                _held_relative_file(
                    control,
                    relative,
                    maximum=MAX_CONTROL_FILE_BYTES,
                    label="formal/fuzz control file " + relative,
                )
            )
            held_files[relative] = held
            expected_mode, expected_oid = entries[relative]
            metadata = os.fstat(held.descriptor)
            executable = bool(stat.S_IMODE(metadata.st_mode) & 0o111)
            if executable != (expected_mode == "100755"):
                raise ValueError(
                    "formal/fuzz control file mode differs from the control commit: "
                    + relative
                )
            framed = (
                b"blob "
                + str(len(held.payload)).encode("ascii")
                + b"\0"
                + held.payload
            )
            if hashlib.new(object_format, framed).hexdigest() != expected_oid:
                raise ValueError(
                    "formal/fuzz control file bytes differ from the control commit: "
                    + relative
                )
            if (
                relative == "scripts/authenticated_formal_fuzz_handoff.py"
                and held.payload != _BOOTSTRAP_CONTRACT_BYTES
            ):
                raise ValueError(
                    "executed formal/fuzz contract bytes differ from authenticated "
                    "control bytes"
                )

        # Only exact held commit bytes may execute beyond the unavoidable
        # entrypoint/contract bootstrap trust base.
        with _execute_authenticated_control_modules(held_files) as source_helper:
            profile = source_helper._profile_module()
            _require_late_control_modules(control.path, source_helper, profile)
            yield source_helper


def _inspect_selected_sources(
    source: HeldDirectory,
    relative_paths: Sequence[str],
    *,
    source_commit: str,
    source_helper: Any,
    corridor: str,
) -> Dict[str, Dict[str, Any]]:
    expected = set(relative_paths)
    profile = source_helper._profile_module()
    environment = source_helper.closed_git_environment(source.path, profile)
    git_tool = profile.resolve_tool(
        "git", source.path, environment["PATH"], environment
    )
    git = git_tool["resolved_path"]
    safe_cwd = source.path.parent
    profile.validate_git_worktree(source.path, environment, git, safe_cwd)
    prefix = profile._closed_git_command(git, source.path)
    object_format = _bounded_child_text(
        [*prefix, "rev-parse", "--show-object-format"],
        cwd=safe_cwd,
        environment=environment,
        maximum=MAX_GIT_SCALAR_BYTES,
        label="source Git object format",
    )
    oid_length = {"sha1": 40, "sha256": 64}.get(object_format)
    if oid_length is None:
        raise ValueError("source Git object format is unsupported")
    maximum_inventory = len(expected) * (4096 + oid_length + 32)
    raw = _bounded_child_output(
        [
            *prefix,
            "ls-tree",
            "-z",
            "--full-tree",
            source_commit,
            "--",
            *sorted(expected),
        ],
        cwd=safe_cwd,
        environment=environment,
        maximum=maximum_inventory,
        label=corridor + " selected Git inventory",
    )
    entries: Dict[str, Tuple[str, str]] = {}
    for record in (row for row in raw.split(b"\0") if row):
        header, separator, encoded_path = record.partition(b"\t")
        fields = header.split(b" ")
        if separator != b"\t" or len(fields) != 3:
            raise ValueError(corridor + " selected Git inventory is malformed")
        encoded_mode, kind, encoded_oid = fields
        if (
            encoded_mode not in {b"100644", b"100755"}
            or kind != b"blob"
            or len(encoded_oid) != oid_length
            or re.fullmatch(b"[0-9a-f]+", encoded_oid) is None
        ):
            raise ValueError(corridor + " selected source is not a regular blob")
        relative = encoded_path.decode("utf-8", errors="strict")
        if relative in entries:
            raise ValueError(corridor + " selected Git inventory repeats a path")
        entries[relative] = (encoded_mode.decode(), encoded_oid.decode())
    if set(entries) != set(expected):
        raise ValueError(
            corridor + " selected sources must all belong to the source commit"
        )

    selected: Dict[str, Dict[str, Any]] = {}
    for relative in sorted(expected):
        with _held_relative_file(
            source,
            relative,
            maximum=contract.MAX_CONTRACT_SOURCE_BYTES,
            label=corridor + " source " + relative,
        ) as held:
            expected_mode, expected_oid = entries[relative]
            metadata = os.fstat(held.descriptor)
            executable = bool(stat.S_IMODE(metadata.st_mode) & 0o111)
            observed = {
                "bytes": len(held.payload),
                "sha256": hashlib.sha256(held.payload).hexdigest(),
            }
            selected[relative] = observed
            framed = (
                b"blob "
                + str(len(held.payload)).encode("ascii")
                + b"\0"
                + held.payload
            )
            if (
                executable != (expected_mode == "100755")
                or hashlib.new(object_format, framed).hexdigest()
                != expected_oid
            ):
                raise ValueError(
                    corridor
                    + " selected source differs from the source commit: "
                    + relative
                )
    return selected


def _validate_claims(args: argparse.Namespace) -> Tuple[int, str, str, str]:
    if contract.COMMIT.fullmatch(args.control_commit) is None:
        raise ValueError("--control-commit must be a lowercase 40-character commit")
    if contract.COMMIT.fullmatch(args.source_commit) is None:
        raise ValueError("--source-commit must be a lowercase 40-character commit")
    artifact_id = contract.validate_artifact_id(
        args.qualification_artifact_id, label="external qualification artifact"
    )
    if (
        not isinstance(args.qualification_bytes, str)
        or len(args.qualification_bytes) > len(str(contract.MAX_RECORD_BYTES))
        or re_full_decimal(args.qualification_bytes) is None
    ):
        raise ValueError("--qualification-bytes must be a canonical positive decimal")
    byte_count = int(args.qualification_bytes)
    if not 0 < byte_count <= contract.MAX_QUALIFICATION_BYTES[args.corridor]:
        raise ValueError("--qualification-bytes exceeds its bound")
    if contract.SHA256.fullmatch(args.qualification_sha256) is None:
        raise ValueError("--qualification-sha256 must be a lowercase SHA-256")
    return byte_count, artifact_id, args.control_commit, args.source_commit


def re_full_decimal(value: str) -> Optional[str]:
    """Return a canonical positive decimal match without accepting booleans."""

    match = re.fullmatch(r"[1-9][0-9]*", value)
    return match.group(0) if match is not None else None


def _same_root_identity(root: HeldDirectory) -> bool:
    try:
        return (
            _stable(os.fstat(root.descriptor)) == root.identity
            and _stable(os.stat(root.path, follow_symlinks=False)) == root.identity
        )
    except FileNotFoundError:
        return False


def _unlink_owned(parent: HeldDirectory, name: str, expected: Tuple[int, int]) -> bool:
    try:
        metadata = os.stat(name, dir_fd=parent.descriptor, follow_symlinks=False)
        if _inode(metadata) == expected:
            os.unlink(name, dir_fd=parent.descriptor)
            return True
    except FileNotFoundError:
        return False
    return False


def _unlink_owned_fd(parent: int, name: str, expected: Tuple[int, int]) -> bool:
    try:
        metadata = os.stat(name, dir_fd=parent, follow_symlinks=False)
        if _inode(metadata) == expected:
            os.unlink(name, dir_fd=parent)
            return True
    except FileNotFoundError:
        return False
    return False


def _rollback_published(published: PublishedFile) -> None:
    if _inode(os.fstat(published.file_descriptor)) != published.inode:
        raise ValueError("published handoff descriptor authority changed")
    removed = _unlink_owned_fd(
        published.parent_descriptor, published.name, published.inode
    )
    if removed:
        os.fsync(published.parent_descriptor)


def _close_accepted_published(published: PublishedFile) -> None:
    """Close retained custody, rolling back through a spare parent FD on error."""

    try:
        rollback_parent = os.dup(published.parent_descriptor)
    except BaseException:
        try:
            _rollback_published(published)
        finally:
            try:
                os.close(published.file_descriptor)
            finally:
                os.close(published.parent_descriptor)
        raise
    first_error: Optional[BaseException] = None
    for descriptor in (
        published.file_descriptor,
        published.parent_descriptor,
    ):
        try:
            os.close(descriptor)
        except BaseException as error:
            if first_error is None:
                first_error = error
    try:
        if first_error is not None:
            if _unlink_owned_fd(
                rollback_parent, published.name, published.inode
            ):
                os.fsync(rollback_parent)
    finally:
        try:
            os.close(rollback_parent)
        except BaseException:
            # Both retained custody descriptors are already closed on the
            # success path. A spare-FD close error cannot invalidate the
            # authenticated published bytes and the CLI process now exits.
            pass
    if first_error is not None:
        raise first_error


def _validate_published(published: PublishedFile, payload: bytes) -> None:
    parent_before = os.fstat(published.parent_descriptor)
    try:
        named_parent = os.stat(published.parent_path, follow_symlinks=False)
    except FileNotFoundError as error:
        raise ValueError("published handoff parent disappeared") from error
    before = os.fstat(published.file_descriptor)
    identity = _stable(before)
    try:
        named = os.stat(
            published.name,
            dir_fd=published.parent_descriptor,
            follow_symlinks=False,
        )
    except FileNotFoundError as error:
        raise ValueError("published handoff path disappeared") from error
    observed = _read_descriptor(
        published.file_descriptor,
        maximum=contract.MAX_RECORD_BYTES,
        label="published handoff",
    )
    after = os.fstat(published.file_descriptor)
    parent_after = os.fstat(published.parent_descriptor)
    try:
        named_after = os.stat(
            published.name,
            dir_fd=published.parent_descriptor,
            follow_symlinks=False,
        )
    except FileNotFoundError as error:
        raise ValueError("published handoff path disappeared") from error
    try:
        named_parent_after = os.stat(
            published.parent_path, follow_symlinks=False
        )
    except FileNotFoundError as error:
        raise ValueError("published handoff parent disappeared") from error
    if (
        _stable(parent_before) != published.parent_identity
        or _stable(named_parent) != published.parent_identity
        or _inode(before) != published.inode
        or _inode(named) != published.inode
        or not stat.S_ISREG(before.st_mode)
        or stat.S_IMODE(before.st_mode) != 0o600
        or before.st_nlink != 1
        or before.st_size != len(payload)
        or _stable(named) != identity
        or observed != payload
        or _stable(after) != identity
        or _stable(named_after) != identity
        or _stable(parent_after) != published.parent_identity
        or _stable(named_parent_after) != published.parent_identity
    ):
        raise ValueError("published handoff changed before final acceptance")


def _publish_handoff(
    path: Path, parent: HeldDirectory, payload: bytes
) -> PublishedFile:
    rollback_parent = -1
    retained_descriptor = -1
    expected_inode: Optional[Tuple[int, int]] = None
    try:
        if path.parent != parent.path:
            raise ValueError("handoff output parent descriptor differs")
        rollback_parent = os.dup(parent.descriptor)
        try:
            os.stat(path.name, dir_fd=parent.descriptor, follow_symlinks=False)
        except FileNotFoundError:
            pass
        else:
            raise FileExistsError("refusing to replace existing handoff output")
        temporary_name = (
            "."
            + path.name
            + ".tmp."
            + str(os.getpid())
            + "."
            + secrets.token_hex(16)
        )
        flags = os.O_RDWR | os.O_CREAT | os.O_EXCL
        flags |= getattr(os, "O_CLOEXEC", 0) | getattr(os, "O_NOFOLLOW", 0)
        descriptor = os.open(
            temporary_name, flags, 0o600, dir_fd=parent.descriptor
        )
        published = False
        try:
            opening = os.fstat(descriptor)
            expected_inode = _inode(opening)
            opening_name = os.stat(
                temporary_name,
                dir_fd=parent.descriptor,
                follow_symlinks=False,
            )
            if (
                not stat.S_ISREG(opening.st_mode)
                or opening.st_nlink != 1
                or opening.st_size != 0
                or _inode(opening_name) != expected_inode
            ):
                raise ValueError("handoff temporary opening identity differs")
            view = memoryview(payload)
            while view:
                written = os.write(descriptor, view)
                if written <= 0:
                    raise OSError("handoff write made no progress")
                view = view[written:]
            os.fchmod(descriptor, 0o600)
            os.fsync(descriptor)
            before = os.fstat(descriptor)
            if (
                not stat.S_ISREG(before.st_mode)
                or _inode(before) != expected_inode
                or before.st_nlink != 1
                or before.st_size != len(payload)
            ):
                raise ValueError("handoff temporary identity differs")
            named = os.stat(
                temporary_name,
                dir_fd=parent.descriptor,
                follow_symlinks=False,
            )
            if _inode(named) != expected_inode:
                raise ValueError("handoff temporary path changed")

            os.link(
                temporary_name,
                path.name,
                src_dir_fd=parent.descriptor,
                dst_dir_fd=parent.descriptor,
                follow_symlinks=False,
            )
            published = True
            destination = os.stat(
                path.name,
                dir_fd=parent.descriptor,
                follow_symlinks=False,
            )
            after_link = os.fstat(descriptor)
            if (
                _inode(destination) != expected_inode
                or _inode(after_link) != expected_inode
                or after_link.st_nlink != 2
                or _read_descriptor(
                    descriptor,
                    maximum=contract.MAX_RECORD_BYTES,
                    label="handoff output",
                )
                != payload
            ):
                raise ValueError("published handoff differs from its temporary")
            os.fsync(parent.descriptor)
            if not _unlink_owned(parent, temporary_name, expected_inode):
                raise ValueError("handoff temporary changed before cleanup")
            final = os.stat(
                path.name,
                dir_fd=parent.descriptor,
                follow_symlinks=False,
            )
            if (
                _inode(final) != expected_inode
                or os.fstat(descriptor).st_nlink != 1
            ):
                raise ValueError("published handoff changed while finalized")
            os.fsync(parent.descriptor)
            retained_descriptor = os.dup(descriptor)
        except BaseException:
            if published and expected_inode is not None:
                if _unlink_owned(parent, path.name, expected_inode):
                    os.fsync(parent.descriptor)
            raise
        finally:
            try:
                os.close(descriptor)
            finally:
                if expected_inode is not None:
                    _unlink_owned(parent, temporary_name, expected_inode)
        assert (
            expected_inode is not None
            and rollback_parent >= 0
            and retained_descriptor >= 0
        )
        parent_identity = _stable(os.fstat(rollback_parent))
        if (
            _stable(os.stat(parent.path, follow_symlinks=False))
            != parent_identity
        ):
            raise ValueError("handoff output parent changed after publication")
        return PublishedFile(
            path.name,
            parent.path,
            rollback_parent,
            parent_identity,
            retained_descriptor,
            expected_inode,
        )
    except BaseException:
        if rollback_parent >= 0 and expected_inode is not None:
            if _unlink_owned_fd(
                rollback_parent, path.name, expected_inode
            ):
                os.fsync(rollback_parent)
        try:
            if retained_descriptor >= 0:
                os.close(retained_descriptor)
        finally:
            if rollback_parent >= 0:
                os.close(rollback_parent)
        raise


def run(argv: Optional[Sequence[str]] = None) -> int:
    """Prepare one handoff or fail before publishing any partial record."""

    # TODO: Preparation must remain execution-free until kernel write isolation
    # is independently reviewed and represented by a successor handoff schema.
    args = _parser().parse_args(argv)
    published: Optional[PublishedFile] = None
    try:
        with ExitStack() as stack:
            control_root = stack.enter_context(
                _held_directory(args.control_root, label="control root")
            )
            if control_root.path != CONTROL_SCRIPT_ROOT:
                raise ValueError(
                    "--control-root must be the checkout containing this "
                    "audited command"
                )
            _require_control_modules(control_root.path)
            pending_path = contract.PENDING_PATHS[args.corridor]
            control_files = _control_tracked_files(args.corridor)

            # The checked pending template is intentionally the first input loaded.
            pending_file = stack.enter_context(
                _held_relative_file(
                    control_root,
                    pending_path,
                    maximum=contract.MAX_QUALIFICATION_BYTES[args.corridor],
                    label="pending formal/fuzz template",
                )
            )
            pending = contract.validate_pending_template(
                contract.strict_json(
                    pending_file.payload, label="pending formal/fuzz template"
                ),
                corridor=args.corridor,
            )
            pending_identity = {
                **contract.sha256_identity(pending_file.payload),
                "file_identity": _identity_document(pending_file.identity),
                "relative_path": pending_path,
            }

            byte_claim, q_artifact_id, control_commit, source_commit = (
                _validate_claims(args)
            )

            q_absolute, _q_parent = _canonical_file(
                args.external_qualification, label="external qualification"
            )
            _require_external(
                q_absolute,
                (control_root.path,),
                label="external qualification",
            )
            qualification_file = stack.enter_context(
                _held_external_file(q_absolute, label="external qualification")
            )
            _require_disjoint_directories(
                qualification_file.parent,
                control_root,
                label="external qualification parent and control root",
            )
            observed_q = contract.sha256_identity(qualification_file.payload)
            if observed_q != {
                "bytes": byte_claim,
                "sha256": args.qualification_sha256,
            }:
                raise ValueError(
                    "external qualification artifact byte identity differs"
                )
            if _inode(os.fstat(qualification_file.descriptor)) == _inode(
                os.fstat(pending_file.descriptor)
            ):
                raise ValueError(
                    "external qualification must not alias the pending template"
                )
            qualified = contract.validate_qualified_overlay(
                contract.strict_json(
                    qualification_file.payload, label="external qualification"
                ),
                pending,
                corridor=args.corridor,
            )
            if qualified["required_source_commit"] != source_commit:
                raise ValueError(
                    "external qualification source commit differs from "
                    "--source-commit"
                )
            payload_artifact_id = str(
                qualified["input_bundle"]["artifact_id"]
            )
            if q_artifact_id == payload_artifact_id:
                raise ValueError(
                    "qualification artifact must be distinct from the input bundle"
                )

            source_root = stack.enter_context(
                _held_directory(args.source_root, label="source root")
            )
            _require_disjoint_roots(control_root, source_root)
            _require_disjoint_directories(
                qualification_file.parent,
                source_root,
                label="external qualification parent and source root",
            )
            _require_external(
                q_absolute,
                (control_root.path, source_root.path),
                label="external qualification",
            )
            output, output_parent = _canonical_output(
                args.out,
                (control_root.path, source_root.path),
                q_absolute,
            )
            held_output_parent = stack.enter_context(
                _held_directory(
                    output_parent,
                    label="handoff output parent",
                    mutable=True,
                )
            )
            _require_private_output_parent(held_output_parent)
            for protected, label in (
                (control_root, "control root"),
                (source_root, "source root"),
                (qualification_file.parent, "external qualification parent"),
            ):
                _require_disjoint_directories(
                    held_output_parent,
                    protected,
                    label="handoff output parent and " + label,
                )

            _require_no_root_lock(control_root, label="control")
            _require_no_root_lock(source_root, label="source")
            source_helper = stack.enter_context(
                _require_control_files_tracked(
                    control_root,
                    source_root,
                    control_commit,
                    control_files,
                )
            )
            control_identity = _source_identity(
                control_root,
                control_commit,
                label="control",
                source_helper=source_helper,
            )
            source_identity = _source_identity(
                source_root,
                source_commit,
                label="source",
                source_helper=source_helper,
            )
            expected_manifest = qualified[
                "workspace_source_manifest_sha256"
            ]
            if (
                source_identity["workspace_source_manifest"]["sha256"]
                != expected_manifest
            ):
                raise ValueError(
                    "external qualification source manifest differs from "
                    "source root"
                )
            selected_source_files = _inspect_selected_sources(
                source_root,
                contract.SOURCE_PATHS[args.corridor],
                source_commit=source_commit,
                source_helper=source_helper,
                corridor=args.corridor,
            )

            # Re-authenticate both complete roots immediately before publication.
            if (
                _source_identity(
                    control_root,
                    control_commit,
                    label="control",
                    source_helper=source_helper,
                )
                != control_identity
            ):
                raise ValueError(
                    "control source identity changed during preparation"
                )
            if (
                _source_identity(
                    source_root,
                    source_commit,
                    label="source",
                    source_helper=source_helper,
                )
                != source_identity
            ):
                raise ValueError("source identity changed during preparation")
            _require_no_root_lock(control_root, label="control")
            _require_no_root_lock(source_root, label="source")
            if not _same_root_identity(
                control_root
            ) or not _same_root_identity(source_root):
                raise ValueError("control or source root changed during preparation")

            qualification_identity = {
                "artifact_id": q_artifact_id,
                "bytes": observed_q["bytes"],
                "file_identity": _identity_document(
                    qualification_file.identity
                ),
                "path": str(q_absolute),
                "sha256": observed_q["sha256"],
            }
            handoff = contract.build_handoff(
                corridor=args.corridor,
                control=control_identity,
                source=source_identity,
                pending_identity=pending_identity,
                qualification_identity=qualification_identity,
                qualified=qualified,
                selected_source_files=selected_source_files,
            )
            payload = contract.canonical_json_bytes(handoff)
            # Recheck held Q/template/root identity before state creation.
            if (
                _stable(os.fstat(pending_file.descriptor))
                != pending_file.identity
                or _stable(os.fstat(qualification_file.descriptor))
                != qualification_file.identity
                or not _same_root_identity(control_root)
                or not _same_root_identity(source_root)
            ):
                raise ValueError(
                    "authenticated formal/fuzz inputs changed before publication"
                )
            published = _publish_handoff(output, held_output_parent, payload)
        _validate_published(published, payload)
        try:
            _close_accepted_published(published)
        except BaseException:
            published = None
            raise
        published = None
        return 0
    except BaseException:
        if published is not None:
            try:
                _rollback_published(published)
            finally:
                try:
                    os.close(published.file_descriptor)
                finally:
                    os.close(published.parent_descriptor)
        raise


def main(argv: Optional[Sequence[str]] = None) -> int:
    try:
        return run(argv)
    except (OSError, ValueError, subprocess.SubprocessError) as error:
        print("prepare_authenticated_formal_fuzz_handoff: " + str(error), file=sys.stderr)
        return 2


if __name__ == "__main__":
    raise SystemExit(main())
