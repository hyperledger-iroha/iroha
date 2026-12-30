"""Native file custody for unsigned release package staging on local NTFS.

Retain the whole name chain and the original security descriptors. Archive
modes are portable metadata. Actual Windows authority comes from the token,
access checks and DACL, never from the writable flag reported by Python.
"""

from __future__ import annotations

import ctypes as c
from ctypes import wintypes as w
from contextlib import ExitStack, contextmanager
import hashlib
import msvcrt
import os
from pathlib import Path, PurePosixPath
import struct

if __package__:
    from . import release_artifact_contract as contract, workspace_source_keeper_windows as native
else:
    import release_artifact_contract as contract
    import workspace_source_keeper_windows as native


class _Attributes(c.Structure):
    _fields_ = [("length", w.DWORD), ("descriptor", c.c_void_p), ("inherit", w.BOOL)]


class _RenameInfo(c.Structure):
    _fields_ = [("replace", w.BOOL), ("root", w.HANDLE), ("length", w.DWORD),
                ("name", w.WCHAR * 1)]


_open_token = native._function(native.security, "OpenProcessToken",
                               [w.HANDLE, w.DWORD, c.POINTER(w.HANDLE)], w.BOOL)
_token_info = native._function(native.security, "GetTokenInformation",
                               [w.HANDLE, c.c_int, c.c_void_p, w.DWORD, c.POINTER(w.DWORD)], w.BOOL)
_sid_text = native._function(native.security, "ConvertSidToStringSidW",
                             [c.c_void_p, c.POINTER(w.LPWSTR)], w.BOOL)
_descriptor = native._function(native.security, "ConvertStringSecurityDescriptorToSecurityDescriptorW",
                               [w.LPCWSTR, w.DWORD, c.POINTER(c.c_void_p), c.c_void_p], w.BOOL)
_free = native._function(native.kernel, "LocalFree", [c.c_void_p], c.c_void_p)
_set_info = native._function(native.kernel, "SetFileInformationByHandle",
                             [w.HANDLE, c.c_int, c.c_void_p, w.DWORD], w.BOOL)

_FILE_READ_ATTRIBUTES = 0x80
_FILE_WRITE_ATTRIBUTES = 0x100
_FILE_EXECUTE = 0x20
_EXECUTE_RIGHTS = 0x30000000 | _FILE_EXECUTE  # GENERIC_ALL, GENERIC_EXECUTE
_DELETE = 0x10000
_WRITE_THROUGH = 0x80000000
_GENERIC_WRITE = 0x40000000
_FILE_SHARE_WRITE = 2
# Generic all/write, write owner/DACL, delete, write attributes/EA, delete
# child, append/create subdirectory and write data/create file.
_MUTATION_RIGHTS = 0x500D0156
_SYSTEM_SIDS = {
    "S-1-5-18", "S-1-5-32-544",
    "S-1-5-80-956008885-3418522649-1831038044-1853292631-2271478464",
}


def _sid(pointer: int) -> str:
    text = w.LPWSTR()
    if not _sid_text(pointer, c.byref(text)):
        raise native._error()
    try:
        return text.value
    finally:
        _free(text)


def _current_user() -> str:
    token = w.HANDLE()
    if not _open_token(native._current_process(), 8, c.byref(token)):  # TOKEN_QUERY
        raise native._error()
    try:
        data = c.create_string_buffer(256)  # TOKEN_USER + SECURITY_MAX_SID_SIZE
        length = w.DWORD()
        if not _token_info(token, 1, data, len(data), c.byref(length)):
            raise native._error()
        return _sid(c.c_void_p.from_buffer(data).value)
    finally:
        native._close(token)


def _check_access(snapshot, user: str, *, private: bool = False,
                  require_execute: bool = False) -> bool:
    """Reject unsafe grants and report whether any other principal can read."""
    # GetKernelObjectSecurity returns a validated self-relative descriptor.
    descriptor = snapshot[9]
    _, _, control, owner, _, _, acl = struct.unpack_from("<BBHIIII", descriptor)
    data = c.create_string_buffer(descriptor)
    if not owner or not acl or control & 0x8004 != 0x8004:
        raise OSError("release object requires an owner and a non-null DACL")
    trusted = {user} if private else _SYSTEM_SIDS | {user}
    if _sid(c.addressof(data) + owner) not in trusted or (private and not control & 0x1000):
        raise OSError("release object has untrusted ownership or inherited private access")
    # CPython's temporary directories grant OWNER RIGHTS to the verified owner.
    trusted.add("S-1-3-4")
    count, = struct.unpack_from("<H", descriptor, acl + 4)
    offset = acl + 8
    shared_read = False
    grants_execute = False
    for _ in range(count):
        kind, flags, size, mask = struct.unpack_from("<BBHI", descriptor, offset)
        if not flags & 8 and kind != 1:  # ignore inherit-only and deny entries
            if kind != 0 or size < 16:
                raise OSError("unsupported release access-control entry")
            principal = _sid(c.addressof(data) + offset + 8)
            if (private or mask & _MUTATION_RIGHTS) and principal not in trusted:
                raise OSError("release object gives another principal unsafe access")
            # The same bit means FILE_TRAVERSE on a directory.
            if not snapshot[7] and mask & _EXECUTE_RIGHTS:
                if private:
                    raise PermissionError("private release file grants execution")
                grants_execute = True
            if principal not in (user, "S-1-3-4") and mask & 0x90000001:
                shared_read = True
        offset += size
    if require_execute and not grants_execute:
        raise PermissionError("release file lacks an execute grant")
    return shared_read


def _local(path: Path) -> Path:
    if ".." in path.parts or (path.drive and not path.is_absolute()):
        raise OSError("release paths must exclude parent and drive-relative components")
    path = path.absolute()
    if len(path.drive) != 2 or path.drive[1] != ":" or not path.drive[0].isascii() or not path.drive[0].isalpha():
        raise OSError("release paths require a local drive")
    for name in path.parts[1:]:
        if name.endswith((" ", ".")) or ":" in name or Path(name).is_reserved() or "\0" in name:
            raise OSError("unsafe Windows release path component")
    return path


@contextmanager
def publication_directory(directory: Path):
    """Keep the original directory pinned while allowing NTFS rename operations."""
    original = native.WindowsOriginal(directory, ancestor=True)
    try:
        native.require_local_ntfs(directory, original)
        # A rename needs write sharing on the immediate parent. Open and
        # compare the replacement handle before releasing the stricter handle.
        handle = native._create(
            str(directory), native.GENERIC_READ | native.READ_CONTROL,
            native.SHARE_READ | _FILE_SHARE_WRITE, None, native.OPEN_EXISTING,
            native.OPEN_REPARSE_POINT | native.BACKUP_SEMANTICS, None,
        )
        if handle == native.INVALID_HANDLE:
            raise native._error()
        try:
            if native._snapshot(handle) != original.before:
                raise OSError("release publication directory changed while opening")
        except BaseException:
            native._close(handle)
            raise
        native._close(original.handle)
        original.handle = handle
        yield original
        original.revalidate()
    finally:
        original.close()


@contextmanager
def _parents(directory: Path, *, root: Path, publication: bool = False):
    user = _current_user()
    with ExitStack() as stack:
        chain = []
        for entry in (*reversed(directory.parents), directory):
            if publication and entry == directory:
                original = stack.enter_context(publication_directory(entry))
            else:
                original = native.WindowsOriginal(entry, ancestor=True)
                stack.callback(original.close)
            if not chain:
                native.require_local_ntfs(entry, original)
            if entry.is_relative_to(root):
                _check_access(original.before, user)
            chain.append(original)
        yield chain[-1]
        for original in reversed(chain):
            original.revalidate()


@contextmanager
def _metadata(path: Path, access: int, flags: int = 0):
    # Only directory opens need backup semantics. A privileged backup open
    # cannot establish the caller's ordinary file execution rights.
    handle = native._create(str(path), native.READ_CONTROL | _FILE_READ_ATTRIBUTES | access,
                            7, None, native.OPEN_EXISTING,
                            native.OPEN_REPARSE_POINT | flags, None)
    if handle == native.INVALID_HANDLE:
        raise native._error()
    try:
        if access & _FILE_EXECUTE:
            _check_access(native._snapshot(handle), _current_user(), require_execute=True)
        yield handle
    finally:
        native._close(handle)


@contextmanager
def _file(root: Path, relative: str):
    root = _local(root)
    path = _local(root / relative)
    with _parents(path.parent, root=root), ExitStack() as stack:
        original = native.WindowsOriginal(path)
        stack.callback(original.close)
        if original.kind != "file" or not any(original.identity[1]):
            raise OSError("release input requires a direct, single-link file")
        shared_read = _check_access(original.before, _current_user())
        mode = 0o644 if shared_read else 0o600
        if path.suffix.lower() == ".exe":
            with _metadata(path, _FILE_EXECUTE) as executable:
                if native._snapshot(executable) != original.before:
                    raise OSError("release executable identity changed")
            mode = 0o755
        fd = original.duplicate_reader()
        stack.callback(os.close, fd)
        yield fd, original.before, mode
        original.revalidate()


def _read(fd, snapshot, mode, *, return_payload: bool):
    size = snapshot[5]
    digest = hashlib.sha256()
    payload = bytearray() if return_payload else None
    os.lseek(fd, 0, os.SEEK_SET)
    remaining = size
    while remaining:
        chunk = os.read(fd, min(remaining, 1024 * 1024))
        if not chunk:
            raise OSError("short release input")
        remaining -= len(chunk)
        digest.update(chunk)
        if payload is not None:
            payload.extend(chunk)
    if os.read(fd, 1):
        raise OSError("release input grew during capture")
    volume, file_id = snapshot[0]
    # NTFS reports 100 ns ticks since 1601. StableFile uses Unix nanoseconds.
    epoch = 116_444_736_000_000_000
    info = contract.StableFile(
        digest.hexdigest(), size, mode, volume, int.from_bytes(file_id, "little"),
        (snapshot[2] - epoch) * 100, (snapshot[3] - epoch) * 100, snapshot[6],
    )
    return info, bytes(payload) if payload is not None else None


def read(root: Path, relative: str, *, max_size: int | None, return_payload: bool, allow_empty: bool):
    with _file(root, relative) as (fd, snapshot, mode):
        if not snapshot[5] and not allow_empty:
            raise OSError("release input must not be empty")
        if max_size is not None and snapshot[5] > max_size:
            raise OSError("release input exceeds the configured byte limit")
        return _read(fd, snapshot, mode, return_payload=return_payload)


@contextmanager
def stream(root: Path, relative: str, expected):
    with _file(root, relative) as (fd, snapshot, mode):
        if snapshot[5] != expected.size or _read(fd, snapshot, mode, return_payload=False)[0] != expected:
            raise OSError("release input changed before streaming")
        os.lseek(fd, 0, os.SEEK_SET)
        yield fd
        if _read(fd, snapshot, mode, return_payload=False)[0] != expected:
            raise OSError("release input changed while streaming")


def inventory(root: Path, ignored: set[str]) -> list[str]:
    paths = []
    user = _current_user()

    def visit(path: Path, prefix: PurePosixPath) -> None:
        original = native.WindowsOriginal(_local(path))
        try:
            if original.kind == "link":
                raise OSError("release inventory refuses reparse points")
            _check_access(original.before, user)
            if original.kind == "directory":
                for name in sorted(os.listdir(path)):
                    child = prefix / name
                    contract.canonical_relative_path(child.as_posix())
                    visit(path / name, child)
            elif prefix.as_posix() not in ignored:
                paths.append(prefix.as_posix())
            original.revalidate()
        finally:
            original.close()

    root = _local(root)
    with _parents(root, root=root):
        visit(root, PurePosixPath())
    return paths


def _discard(handle: int) -> None:
    # Delete through the original CREATE_NEW handle, even if conversion into
    # a CRT descriptor failed. A name lookup could delete a different file.
    remove = w.BOOL(True)
    if not _set_info(handle, 4, c.byref(remove), c.sizeof(remove)):
        raise native._error()


def _new_output(path: Path, user: str, mode: int, *, readback: bool = False) -> int:
    if (mode == 0o755) != (path.suffix.lower() == ".exe"):
        raise OSError("executable release outputs require both mode 0755 and the .exe suffix")
    # Unlike chmod on Windows, the protected descriptor enforces the requested
    # read and execute access at creation. Only the owner can modify the file.
    # Deny only FILE_EXECUTE on data, preserving the owner's read/write rights.
    deny = "" if mode == 0o755 else f"(D;;0x{_FILE_EXECUTE:08x};;;WD)"
    owner = "FA" if mode == 0o755 else "FRFWSDWDWO"
    readers = {0o600: "", 0o644: "(A;;FR;;;WD)", 0o755: "(A;;FRFX;;;WD)"}[mode]
    descriptor = c.c_void_p()
    if not _descriptor(f"O:{user}D:P{deny}(A;;{owner};;;{user}){readers}", 1, c.byref(descriptor), None):
        raise native._error()
    try:
        attributes = _Attributes(c.sizeof(_Attributes), descriptor, False)
        access = _GENERIC_WRITE | _FILE_READ_ATTRIBUTES | _DELETE
        if readback:
            access |= native.GENERIC_READ
        handle = native._create(str(path), access,
                                0, c.byref(attributes), 1, native.OPEN_REPARSE_POINT | _WRITE_THROUGH, None)
        if handle == native.INVALID_HANDLE:
            raise native._error()
    finally:
        _free(descriptor)
    try:
        mode_flags = os.O_RDWR if readback else os.O_WRONLY
        return msvcrt.open_osfhandle(handle, mode_flags | os.O_BINARY | os.O_NOINHERIT)
    except BaseException:
        try:
            _discard(handle)
        finally:
            native._close(handle)
        raise


def _sync_parent(parent) -> None:
    # Use the same write-through NTFS metadata operation as iroha_fs.
    with _metadata(parent.path, _FILE_WRITE_ATTRIBUTES, native.BACKUP_SEMANTICS | _WRITE_THROUGH) as handle:
        if native._snapshot(handle)[0] != parent.identity:
            raise OSError("release output directory was replaced")
        basic = native._query(handle, 0, native.BasicInfo)
        if basic.write == 2**63 - 1:
            raise OSError("release directory write timestamp exhausted")
        basic.write += 1
        basic.change = 0
        if not _set_info(handle, 0, c.byref(basic), c.sizeof(basic)):
            raise native._error()


def _publish_original(handle: int, path: Path) -> None:
    """Install the retained creator in its own directory without replacing a name."""
    name = str(path).encode("utf-16-le")
    # FILE_RENAME_INFO has a variable-length WCHAR array. Its offset excludes
    # trailing structure padding. The zeroed ReplaceIfExists field stays false.
    data = c.create_string_buffer(c.sizeof(_RenameInfo) + len(name))
    _RenameInfo.from_buffer(data).length = len(name)
    c.memmove(c.addressof(data) + _RenameInfo.name.offset, name, len(name))
    if not _set_info(handle, 3, data, c.sizeof(data)):  # FileRenameInfo
        raise native._error()


@contextmanager
def output(path: Path, mode: int, *, staging: Path | None = None):
    """Optionally verify a staged archive on its original descriptor before publication."""
    path = _local(path)
    if staging is not None:
        staging = _local(staging)
        if (mode != 0o644 or path.suffix.lower() == ".exe" or
                str(staging.parent) != str(path.parent) or staging == path):
            raise OSError("archive staging requires distinct non-executable sibling paths")
    user = _current_user()
    with ExitStack() as stack:
        parent = stack.enter_context(_parents(
            path.parent, root=path.parent, publication=staging is not None
        ))
        fd = _new_output(staging or path, user, mode, readback=staging is not None)
        handle = msvcrt.get_osfhandle(fd)
        try:
            before = native._snapshot(handle)
            if _check_access(before, user, private=mode == 0o600) != (mode != 0o600):
                raise OSError("release output has unexpected read permissions")
            if before[7] or before[6] != 1 or before[8] or not any(before[0][1]):
                raise OSError("expected a new regular release output")
            yield fd
            os.fsync(fd)
            if staging is not None:
                _publish_original(handle, path)
            _sync_parent(parent)
            after = native._snapshot(handle)
            with _metadata(path, 0) as named:
                if (native._snapshot(named) != after or after[0] != before[0] or
                        after[6] != 1 or after[7] or after[8] or after[9] != before[9]):
                    raise OSError("release output identity or security changed")
            stack.close()  # validate every ancestor before accepting the result
        except BaseException:
            try:
                os.ftruncate(fd, 0)
                os.fsync(fd)
            finally:
                _discard(handle)
            raise
        finally:
            os.close(fd)
