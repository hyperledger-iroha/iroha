"""Move public Sumeragi PQ votes between independently operated validators.

Requires Python 3.11+ on POSIX. No environment variables or credentials.
Serve a read-only archive on loopback behind an HTTPS gateway. Run one
follower per peer with a read-only local archive and a writable, dedicated
replicas/N directory. Remote bytes are replaceable hints until Core verifies
the original signed execution. Never mount signing custody in this service.
"""

from __future__ import annotations

import argparse
import asyncio
import contextlib
import fcntl
import os
from pathlib import Path
import re
import secrets
import ssl
import stat
import sys
from urllib.parse import urlsplit

MAX_FRAME = 4096
MAX_QUORUM = 128 * 1024  # QUORUM_BYTES in finality/pq/archive.rs
MAX_DECISION = 33 * 1024 * 1024
MAX_HEIGHT = (1 << 64) - 1
TAIRA_NETWORK = "4978d0bd15fc32b834672b27bbd8a03653b1df060a1eee7e9374d29af3886d91"
MAX_HEADERS = 8192
DEADLINE = 5
MEDIA = b"application/x-norito"
HEADER = re.compile(rb"([!#$%&'*+.^_\x60|~0-9a-zA-Z-]+):[ \t]*([\x20-\x7e]*)")


def require(ok: bool, message: str) -> None:
    if not ok:
        raise ValueError(message)


def prefix(network: str) -> bytes:
    require(bool(re.fullmatch(r"[0-9a-f]{63}[13579bdf]", network)), "expected marked network hex")
    return f"/v1/sumeragi/pq/{network}/votes/".encode()


def vote(height: int) -> str:
    require(2 <= height <= MAX_HEIGHT, "invalid vote height")
    return f"vote-{height:020}.norito"


def first_vote(network: str, activation: int | None) -> int:
    """Choose only a local transport cursor. Core authenticates every block."""
    if activation is None:
        return 2
    require(network == TAIRA_NETWORK and 2 <= activation <= MAX_HEIGHT - 3,
            "expected the original Taira network and its pinned final BLS height")
    return activation + 1


@contextlib.contextmanager
def directory(path: Path, *, replica: bool = False):
    """Retain an owner-only directory, including across atomic file replacement."""
    require(path.is_absolute() and path.resolve(strict=True) == path, "expected canonical directory")
    if replica:
        require(path.parent.name == "replicas" and path.name in map(str, range(31)),
                "use a dedicated replicas/N directory")
    else:
        require(path.name == "archive", "expected public archive")
    fd = os.open(path, os.O_DIRECTORY | os.O_NOFOLLOW | os.O_RDONLY)
    try:
        info = os.fstat(fd)
        require(info.st_uid == os.geteuid() and stat.S_IMODE(info.st_mode) == 0o700,
                "use an owner-only directory")
        if replica:
            fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
        yield fd
    finally:
        os.close(fd)


def _regular(info: os.stat_result, maximum: int) -> bool:
    return (stat.S_ISREG(info.st_mode) and info.st_nlink == 1 and info.st_uid == os.geteuid()
            and not info.st_mode & 0o077 and 0 < info.st_size <= maximum)


def _info(fd: int, name: str, maximum: int):
    try:
        info = os.stat(name, dir_fd=fd, follow_symlinks=False)
    except FileNotFoundError:
        return None
    require(_regular(info, maximum), "unsafe public file")
    return info


def read_vote(fd: int, height: int) -> bytes | None:
    name = vote(height)
    before = _info(fd, name, MAX_FRAME)
    if before is None:
        return None
    handle = os.open(name, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK, dir_fd=fd)
    try:
        current = os.fstat(handle)
        require(os.path.samestat(current, before) and _regular(current, MAX_FRAME), "changed vote")
        frame = os.read(handle, MAX_FRAME + 1)
        after = os.fstat(handle)
        require(_regular(after, MAX_FRAME) and len(frame) == current.st_size == after.st_size
                and current.st_ctime_ns == after.st_ctime_ns, "changed vote")
        return frame
    finally:
        os.close(handle)


def stage(replica: int, height: int, frame: bytes) -> bool:
    """One bounded candidate per peer and height. A bad first reply cannot squat."""
    require(0 < len(frame) <= MAX_FRAME, "invalid vote size")
    if read_vote(replica, height) == frame:
        return False
    name = vote(height)
    temporary = ".incoming-" + secrets.token_hex(16)
    fd = os.open(temporary, os.O_CREAT | os.O_EXCL | os.O_WRONLY | os.O_NOFOLLOW, 0o600, dir_fd=replica)
    try:
        with os.fdopen(fd, "wb") as stream:
            stream.write(frame)
            stream.flush()
            os.fsync(stream.fileno())
        os.replace(temporary, name, src_dir_fd=replica, dst_dir_fd=replica)
        os.fsync(replica)
    finally:
        with contextlib.suppress(FileNotFoundError):
            os.unlink(temporary, dir_fd=replica)
    return True


async def headers(reader):
    # Only one bodyless request or length-delimited response per connection.
    data = await reader.readuntil(b"\r\n\r\n")
    lines = data[:-4].split(b"\r\n")
    require(len(data) <= MAX_HEADERS and 1 <= len(lines) <= 48, "oversized headers")
    fields = {}
    for line in lines[1:]:
        parsed = HEADER.fullmatch(line)
        require(parsed is not None, "invalid field")
        name = parsed[1].lower()
        require(name not in fields, "duplicate field")
        fields[name] = parsed[2].strip()
    require(not fields.keys() & {b"transfer-encoding", b"content-encoding", b"content-range",
                                b"upgrade", b"trailer"}, "unsupported framing")
    return lines[0], fields


async def listen(archive: int, network: str, port: int):
    route = re.compile(b"GET " + re.escape(prefix(network)) + rb"([1-9][0-9]{0,19})\.norito HTTP/1\.1")
    active = 0

    async def serve(reader, writer):
        nonlocal active
        if active >= 16:
            writer.close()
            return
        active += 1
        try:
            async with asyncio.timeout(DEADLINE):
                status, body = b"400 Bad Request", b""
                try:
                    request, fields = await headers(reader)
                    host = "127.0.0.1:" + str(writer.get_extra_info("sockname")[1])
                    require(fields.get(b"host") == host.encode(), "unexpected host")
                    require(fields.get(b"content-length", b"0") == b"0"
                            and not fields.keys() & {b"authorization", b"proxy-authorization",
                                                     b"expect", b"cookie", b"range"}, "invalid request")
                    match = route.fullmatch(request)
                    if match and 2 <= int(match[1]) <= MAX_HEIGHT:
                        status = b"503 Service Unavailable"
                        body = read_vote(archive, int(match[1])) or b""
                        status = b"200 OK" if body else b"404 Not Found"
                    else:
                        status = b"404 Not Found"
                except (ValueError, OSError, asyncio.LimitOverrunError):
                    pass
                writer.write(b"HTTP/1.1 " + status + b"\r\nConnection: close\r\n"
                             b"Cache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\n"
                             b"Content-Type: " + MEDIA + b"\r\nContent-Length: "
                             + str(len(body)).encode() + b"\r\n\r\n" + body)
                await writer.drain()
        except (TimeoutError, OSError, asyncio.IncompleteReadError):
            pass
        finally:
            active -= 1
            writer.close()

    return await asyncio.start_server(serve, "127.0.0.1", port, limit=MAX_HEADERS, backlog=32)


class Origin:
    """Independently configured origin. No proxy, redirect, URL path or credentials."""

    def __init__(self, origin: str, network: str):
        require(bool(re.fullmatch(r"(https?://)[a-z0-9.-]+(?::[1-9][0-9]{0,4})?", origin)),
                "expected a canonical HTTPS origin or IPv4 loopback")
        parsed = urlsplit(origin)
        self.host = parsed.hostname
        self.authority = parsed.netloc.encode()
        self.port = parsed.port or 443
        self.route = prefix(network)
        require(self.host and not self.host.startswith(".") and not self.host.endswith(".")
                and ".." not in self.host, "invalid host")
        if parsed.scheme == "http":
            require(self.host == "127.0.0.1" and parsed.port, "cleartext requires exact loopback")
            self.context = None
        else:
            self.context = ssl.create_default_context()

    async def fetch(self, height: int) -> bytes:
        vote(height)
        async with asyncio.timeout(DEADLINE):
            reader, writer = await asyncio.open_connection(
                self.host, self.port, ssl=self.context, limit=MAX_HEADERS)
            try:
                writer.write(b"GET " + self.route + str(height).encode() +
                             b".norito HTTP/1.1\r\nHost: " + self.authority +
                             b"\r\nAccept: " + MEDIA +
                             b"\r\nAccept-Encoding: identity\r\nConnection: close\r\n\r\n")
                await writer.drain()
                status, fields = await headers(reader)
                require(re.fullmatch(rb"HTTP/1\.[01] 200(?: [\x20-\x7e]*)?", status)
                        and fields.get(b"content-type") == MEDIA, "public vote unavailable")
                length = fields.get(b"content-length", b"")
                require(re.fullmatch(rb"[1-9][0-9]{0,3}", length) and int(length) <= MAX_FRAME,
                        "invalid response length")
                return await reader.readexactly(int(length))
            finally:
                writer.close()


def local_progress(archive: int, height: int) -> bool:
    """Local transport cursor only. Core authenticates and recovers the quorum."""
    # Core writes the replay quorum on every seat before the optional decision.
    # Check both paths even when the first exists, still refusing unsafe files.
    quorum = _info(archive, f"quorum-{height:020}.norito", MAX_QUORUM)
    decision = _info(archive, f"decision-{height:020}.norito", MAX_DECISION)
    return quorum is not None or decision is not None


async def follow(archive: int, replica: int, origin: Origin, first=2, through=MAX_HEIGHT):
    """Follow only local progress. The remote cannot allocate arbitrary heights."""
    require(2 <= first <= through <= MAX_HEIGHT, "invalid interval")
    require(not os.path.samestat(os.fstat(archive), os.fstat(replica)), "aliased replica")
    for height in range(first, through + 1):
        failures = 0
        while not local_progress(archive, height):
            # An incoming validator may be an observer for this entire
            # epoch. Prefetch this single slot even without a local vote.
            # Only local progress unlocks another slot, never a remote status.
            try:
                frame = await origin.fetch(height)
            except (TimeoutError, OSError, asyncio.IncompleteReadError, asyncio.LimitOverrunError, ValueError):
                failures += 1
                if failures in (1, 10) or failures % 100 == 0:
                    print(f"Vote unavailable at height {height}, retry {failures}", file=sys.stderr)
                await asyncio.sleep(min(2, 0.2 * failures))
                continue
            if not local_progress(archive, height):
                stage(replica, height, frame)
            failures = 0
            await asyncio.sleep(0.2)
        if height % 128 == 0:
            await asyncio.sleep(0)


async def run(args):
    with directory(args.archive) as archive:
        if args.role == "serve":
            require(1 <= args.port <= 65535, "invalid port")
            server = await listen(archive, args.network, args.port)
            async with server:
                await server.serve_forever()
        else:
            with directory(args.replica, replica=True) as replica:
                start = first_vote(args.network, args.taira_activation_height)
                await follow(archive, replica, Origin(args.origin, args.network), first=start)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--network", required=True, help="64 lowercase network hex digits")
    parser.add_argument("--archive", type=Path, required=True, help="read-only local export/archive")
    commands = parser.add_subparsers(dest="role", required=True)
    serve = commands.add_parser("serve", help="serve votes on IPv4 loopback only")
    serve.add_argument("--port", required=True, type=int)
    pull = commands.add_parser("follow", help="copy one independent source into a dedicated replica")
    pull.add_argument("--replica", type=Path, required=True, help="owner-only replicas/N directory")
    pull.add_argument("--origin", required=True, help="independently provisioned HTTPS origin")
    pull.add_argument("--taira-activation-height", type=int,
                      help="original Taira only, start after this pinned final BLS height")
    asyncio.run(run(parser.parse_args()))


if __name__ == "__main__":
    try:
        main()
    except KeyboardInterrupt:
        pass
