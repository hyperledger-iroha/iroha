"""Win32 containment and private byte pipes for the bounded Requests worker."""
from __future__ import annotations

import _winapi
import ctypes as c
import msvcrt
import subprocess
import sys
import time
from contextlib import contextmanager
from ctypes import wintypes as w
from typing import TYPE_CHECKING

if TYPE_CHECKING and sys.platform != "win32":
    # Non-Windows typeshed omits WinDLL. Its CDLL base exposes the same symbol lookup.
    _kernel: c.CDLL
else:
    _kernel = c.WinDLL("kernel32", use_last_error=True)
_CREATE_SUSPENDED = 0x00000004
_KILL_ON_JOB_CLOSE = 0x00002000
_JOB_BASIC_ACCOUNTING_INFORMATION = 1
_JOB_EXTENDED_LIMIT_INFORMATION = 9
_SNAP_THREADS = 0x00000004
_THREAD_SUSPEND_RESUME = 0x0002
_THREAD_QUERY_LIMITED_INFORMATION = 0x0800
_PIPE_NOWAIT = 1


class _JobLimits(c.Structure):
    # JOBOBJECT_EXTENDED_LIMIT_INFORMATION, including the embedded basic
    # limits, six IO_COUNTERS and the four trailing SIZE_T memory limits.
    _fields_ = [
        ("process_time", c.c_int64), ("job_time", c.c_int64), ("flags", w.DWORD),
        ("minimum", c.c_size_t), ("maximum", c.c_size_t), ("active", w.DWORD),
        ("affinity", c.c_size_t), ("priority", w.DWORD), ("scheduling", w.DWORD),
        ("io", c.c_uint64 * 6), ("memory", c.c_size_t * 4),
    ]


class _ThreadEntry(c.Structure):
    _fields_ = [
        ("size", w.DWORD), ("usage", w.DWORD), ("thread", w.DWORD),
        ("owner", w.DWORD), ("priority", w.LONG), ("delta", w.LONG), ("flags", w.DWORD),
    ]


class _JobAccounting(c.Structure):
    _fields_ = [
        ("times", c.c_int64 * 4), ("page_faults", w.DWORD), ("total", w.DWORD),
        ("active", w.DWORD), ("terminated", w.DWORD),
    ]


def _api(name, result, *arguments):
    function = getattr(_kernel, name)
    function.argtypes = arguments
    function.restype = result
    return function


_create_job = _api("CreateJobObjectW", w.HANDLE, w.LPVOID, w.LPCWSTR)
_set_job = _api("SetInformationJobObject", w.BOOL, w.HANDLE, w.DWORD, w.LPVOID, w.DWORD)
_assign_job = _api("AssignProcessToJobObject", w.BOOL, w.HANDLE, w.HANDLE)
_terminate_job = _api("TerminateJobObject", w.BOOL, w.HANDLE, w.UINT)
_query_job = _api("QueryInformationJobObject", w.BOOL, w.HANDLE, w.DWORD, w.LPVOID,
                  w.DWORD, w.LPVOID)
_snapshot = _api("CreateToolhelp32Snapshot", w.HANDLE, w.DWORD, w.DWORD)
_first = _api("Thread32First", w.BOOL, w.HANDLE, c.POINTER(_ThreadEntry))
_next = _api("Thread32Next", w.BOOL, w.HANDLE, c.POINTER(_ThreadEntry))
_open_thread = _api("OpenThread", w.HANDLE, w.DWORD, w.BOOL, w.DWORD)
_thread_owner = _api("GetProcessIdOfThread", w.DWORD, w.HANDLE)
_resume = _api("ResumeThread", w.DWORD, w.HANDLE)
_get_acp = _api("GetACP", w.UINT)


def ansi_encoding():
    """Return the builtin Windows encoding for redirected standard streams."""
    return f"cp{_get_acp()}"


def _resume_primary(process):
    # Popen closes the initial thread handle. Reopen only the single suspended
    # thread of the still-live original process after assigning its Job.
    snapshot = _snapshot(_SNAP_THREADS, 0)
    if snapshot == c.c_void_p(-1).value:
        raise c.WinError(c.get_last_error())
    try:
        entry = _ThreadEntry(size=c.sizeof(_ThreadEntry))
        found = _first(snapshot, c.byref(entry))
        threads = []
        while found:
            if entry.owner == process.pid:
                threads.append(entry.thread)
            entry.size = c.sizeof(entry)
            found = _next(snapshot, c.byref(entry))
        if c.get_last_error() != 18:  # ERROR_NO_MORE_FILES
            raise c.WinError(c.get_last_error())
    finally:
        _winapi.CloseHandle(snapshot)
    if len(threads) != 1:
        raise RuntimeError("expected one suspended Requests worker thread")
    thread = _open_thread(_THREAD_SUSPEND_RESUME | _THREAD_QUERY_LIMITED_INFORMATION,
                          False, threads[0])
    if not thread:
        raise c.WinError(c.get_last_error())
    try:
        if _thread_owner(thread) != process.pid or process.poll() is not None:
            raise RuntimeError("lost the original suspended Requests worker")
        if _resume(thread) != 1:
            raise RuntimeError("failed to resume the suspended Requests worker")
    finally:
        _winapi.CloseHandle(thread)


def _retire(job, process):
    """Confirm the original process is signalled and its Job has no live members."""
    end = time.monotonic() + 1.2
    process.stdin.close()
    process.stdout.close()
    if job is None:
        # Assignment failed before the primary thread could run.
        process.terminate()
    elif not _terminate_job(job, 1):
        raise c.WinError(c.get_last_error())
    # GetExitCodeProcess can report an exit code before Windows signals the
    # process object. Popen's cached return code alone cannot prove completion.
    wait_ms = max(0, int((end - time.monotonic()) * 1000))
    if _winapi.WaitForSingleObject(int(process._handle), wait_ms) != _winapi.WAIT_OBJECT_0:
        raise subprocess.TimeoutExpired(process.args, 1.2)
    process.wait(timeout=0)
    accounting = _JobAccounting()
    while job is not None:
        if not _query_job(job, _JOB_BASIC_ACCOUNTING_INFORMATION, c.byref(accounting),
                          c.sizeof(accounting), None):
            raise c.WinError(c.get_last_error())
        if not accounting.active:
            return
        if time.monotonic() >= end:
            raise subprocess.TimeoutExpired(process.args, 1.2)
        time.sleep(0.002)


@contextmanager
def worker(command, environment, descriptors):
    """Bind even a venv redirector and its interpreter before either runs."""
    process = None
    assigned = False
    job = _create_job(None, None)
    if not job:
        raise c.WinError(c.get_last_error())
    try:
        limits = _JobLimits(flags=_KILL_ON_JOB_CLOSE)
        if not _set_job(job, _JOB_EXTENDED_LIMIT_INFORMATION, c.byref(limits), c.sizeof(limits)):
            raise c.WinError(c.get_last_error())
        process = subprocess.Popen(
            command, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
            close_fds=True, bufsize=0, env=environment, creationflags=_CREATE_SUSPENDED,
        )
        if not _assign_job(job, int(process._handle)):
            raise c.WinError(c.get_last_error())
        assigned = True
        # Duplicate admitted sinks directly into the contained process. No
        # parent descriptor becomes inheritable. A venv launcher must be able
        # to forward these particular handles to the actual interpreter.
        handles = [
            _winapi.DuplicateHandle(
                _winapi.GetCurrentProcess(), msvcrt.get_osfhandle(fd), int(process._handle),
                0, True, _winapi.DUPLICATE_SAME_ACCESS,
            )
            for fd in descriptors
        ]
        _resume_primary(process)
        yield process, handles
    finally:
        try:
            if process is not None:
                _retire(job if assigned else None, process)
        finally:
            # Kill-on-close also covers an exceptional cleanup.
            _winapi.CloseHandle(job)


def transfer(process, frame, limit, remaining):
    """Send one bounded request and drain one reply without blocking a thread."""
    reader = msvcrt.get_osfhandle(process.stdout.fileno())
    writer = msvcrt.get_osfhandle(process.stdin.fileno())
    for handle in (reader, writer):
        _winapi.SetNamedPipeHandleState(handle, _PIPE_NOWAIT, None, None)
    sent = 0
    output = bytearray()
    while True:
        remaining()
        progressed = False
        if sent < len(frame):
            # PIPE_NOWAIT can return a successful zero-byte write when the
            # pipe has no room. Let the child drain it before trying again.
            written, _ = _winapi.WriteFile(writer, frame[sent:sent + 4096])
            sent += written
            progressed = written > 0
            if sent == len(frame):
                process.stdin.close()
        try:
            chunk, _ = _winapi.ReadFile(reader, min(8192, limit + 1 - len(output)))
        except OSError as error:
            if error.winerror == _winapi.ERROR_BROKEN_PIPE:
                if sent != len(frame):
                    raise BrokenPipeError("Requests worker closed before request completion") from error
                return bytes(output)
            if error.winerror != _winapi.ERROR_NO_DATA:
                raise
        else:
            output.extend(chunk)
            if len(output) > limit:
                raise ValueError("bounded Requests worker output exceeds its byte limit")
            progressed |= bool(chunk)
        if not progressed:
            time.sleep(min(0.002, remaining()))
