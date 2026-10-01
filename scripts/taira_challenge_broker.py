#!/usr/bin/env python3
"""Plan or explicitly serve four private, GET-only Taira observation origins.

Requires Python 3.11+, an owner-only JSON configuration and its independently
reviewed SHA-256. No environment variables, credentials, SSH, signing or public
listeners are used. `plan` reads metadata only; `serve` binds the four exact
configured loopback ports after validating the config and this source hash.
"""

from __future__ import annotations

import argparse
import hashlib
import http.client
import json
import os
import re
import socket
import stat
import threading
import time
from http.server import BaseHTTPRequestHandler, HTTPServer
from pathlib import Path


SCHEMA = "iroha.taira.private-challenge-broker-config.v1"
CATALOG_SCHEMA = "iroha.taira.private-challenge-source-catalog.v1"
CHALLENGE_HEADER = "x-iroha-finality-challenge"
MAX_RESPONSE_BYTES = 8 * 1024 * 1024
MAX_CONFIG_BYTES = 64 * 1024
MAX_REQUEST_LINE_BYTES = 2048
MAX_HEADER_LINE_BYTES = 2048
MAX_HEADER_BYTES = 16 * 1024
MAX_HEADER_LINES = 32
REQUEST_SECONDS = 10
PATH_RE = re.compile(r"/v1/bridge/finality/(attestation/)?([1-9][0-9]{0,19})\Z")
SHA_RE = re.compile(r"[0-9a-f]{64}\Z")


class BrokerError(ValueError):
    """Invalid configuration, request or bounded upstream response."""


class TransportUnavailable(BrokerError):
    """The pinned socket could not connect, timed out or returned no response."""


class ReceivedInvalid(BrokerError):
    """The pinned upstream returned bytes that violate the closed response contract."""


def need(condition: bool, message: str) -> None:
    """Reject a failed transport invariant without exposing input contents."""
    if not condition:
        raise BrokerError(message)


def strict_json(data: bytes):
    """Decode UTF-8 JSON without duplicate names or non-finite numbers."""
    def pairs(rows):
        result = {}
        for key, value in rows:
            need(key not in result, "duplicate JSON member")
            result[key] = value
        return result

    def constant(_value):
        raise BrokerError("non-finite JSON number")

    try:
        return json.loads(data.decode("utf-8"), object_pairs_hook=pairs,
                          parse_constant=constant)
    except (UnicodeError, json.JSONDecodeError, RecursionError):
        raise BrokerError("invalid JSON") from None


def exact_keys(value, names: set[str]) -> None:
    """Reject unknown, missing or non-object configuration members."""
    need(type(value) is dict and set(value) == names, "configuration members differ")


def sha(value) -> bool:
    """Recognize a canonical lowercase SHA-256 digest."""
    return isinstance(value, str) and SHA_RE.fullmatch(value) is not None


def read_config(path: Path, expected_hash: str) -> tuple[dict, str]:
    """Read one stable owner-only nonsymlink config and validate all four roles."""
    need(sha(expected_hash), "expected config SHA-256 is required")
    need(path.is_absolute(), "config path must be absolute")
    for component in (path, *path.parents):
        need(not stat.S_ISLNK(component.lstat().st_mode), "config path contains a symlink")
    descriptor = os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK)
    try:
        before = os.fstat(descriptor)
        need(stat.S_ISREG(before.st_mode) and before.st_uid == os.getuid()
             and stat.S_IMODE(before.st_mode) == 0o600 and before.st_nlink == 1,
             "config must be a single-link owner-only regular file (0600)")
        need(0 < before.st_size <= MAX_CONFIG_BYTES, "config size exceeds bound")
        with os.fdopen(descriptor, "rb", closefd=False) as handle:
            data = handle.read(MAX_CONFIG_BYTES + 1)
        after = os.fstat(descriptor)
        need((before.st_dev, before.st_ino, before.st_size, before.st_mtime_ns, before.st_ctime_ns)
             == (after.st_dev, after.st_ino, after.st_size, after.st_mtime_ns, after.st_ctime_ns)
             and len(data) == before.st_size, "config changed during read")
    finally:
        os.close(descriptor)
    digest = hashlib.sha256(data).hexdigest()
    need(digest == expected_hash, "config SHA-256 differs")
    config = strict_json(data)
    exact_keys(config, {"schema", "source_sha256", "transport_owner", "network_id",
                        "signed_genesis_sha256", "roles"})
    need(config["schema"] == SCHEMA, "config schema differs")
    source_digest = hashlib.sha256(Path(__file__).read_bytes()).hexdigest()
    need(config["source_sha256"] == source_digest, "broker source SHA-256 differs")
    need(isinstance(config["transport_owner"], str)
         and re.fullmatch(r"[a-zA-Z0-9_.-]{1,128}", config["transport_owner"]),
         "transport owner must be a bounded public identifier")
    need(isinstance(config["network_id"], str)
         and re.fullmatch(r"hash:[0-9A-F]{64}#[0-9A-F]{4}", config["network_id"]),
         "network identity must be canonical")
    need(sha(config["signed_genesis_sha256"]), "signed genesis SHA-256 differs")
    need(type(config["roles"]) is list and len(config["roles"]) == 4,
         "exactly four ordered roles are required")
    ports, identities = set(), set()
    for index, role in enumerate(config["roles"], 1):
        exact_keys(role, {"role", "upstream", "listen_host", "listen_port", "expected"})
        name = f"taira-validator-{index}"
        need(role["role"] == name and role["upstream"] == f"http://127.0.0.1:{8079 + index}"
             and role["listen_host"] == "127.0.0.1", "fixed role route differs")
        port = role["listen_port"]
        need(type(port) is int and 1024 <= port <= 65535 and port not in ports
             and port not in range(8080, 8084), "listener port is unsafe or duplicated")
        ports.add(port)
        expected = role["expected"]
        exact_keys(expected, {"node_id", "source_commit", "node_fingerprint",
                              "build_fingerprint", "effective_config_fingerprint"})
        need(isinstance(expected["node_id"], str)
             and re.fullmatch(r"ea0130[0-9A-F]{96}", expected["node_id"]),
             "expected node must be a canonical BLS identity")
        need(expected["node_id"] not in identities, "node identity is duplicated")
        identities.add(expected["node_id"])
        need(isinstance(expected["source_commit"], str)
             and re.fullmatch(r"[0-9a-f]{40}", expected["source_commit"]),
             "source commit differs")
        need(all(sha(expected[key]) for key in
                 ("node_fingerprint", "build_fingerprint", "effective_config_fingerprint")),
             "expected fingerprint differs")
    return config, digest


def source_catalog(config: dict, config_hash: str) -> dict:
    """Return a planned catalog; pins are expectations, never observed attestations."""
    return {"schema": CATALOG_SCHEMA, "state": "planned", "config_sha256": config_hash,
            "source_sha256": config["source_sha256"], "transport_owner": config["transport_owner"],
            "network_id": config["network_id"],
            "signed_genesis_sha256": config["signed_genesis_sha256"],
            "allowed_paths": ["/status", "/v1/bridge/finality/{positive_height}",
                              "/v1/bridge/finality/attestation/{positive_height}"],
            "upstream_redirect_hops": 0, "max_response_bytes": MAX_RESPONSE_BYTES,
            "received_invalid_status": 500, "transport_unavailable_status": 502,
            "broker_errors_signed": False, "native_http500_json_preserved": True,
            "signature_verified": False, "listeners_started": False,
            "consumer_adapter_required": True,
            "sources": [{**role, "origin": f"http://127.0.0.1:{role['listen_port']}",
                         "request_host": f"127.0.0.1:{role['listen_port']}"}
                        for role in config["roles"]]}


def validate_request(method: str, path: str, headers, role: dict) -> str | None:
    """Accept only exact origin-form GETs and a minimal unambiguous header set."""
    need(method == "GET", "only GET is permitted")
    attestation = False
    if path != "/status":
        match = PATH_RE.fullmatch(path)
        need(match is not None and int(match.group(2)) <= (1 << 64) - 1, "path is not permitted")
        attestation = match.group(1) is not None
    allowed = {"host", "accept", "accept-encoding", "connection", "user-agent", CHALLENGE_HEADER}
    for name in headers.keys():
        need(name.lower() in allowed, "request header is not permitted")
        need(len(headers.get_all(name, [])) == 1, "duplicate request header")
    need(headers.get_all("Host", []) == [f"127.0.0.1:{role['listen_port']}"],
         "purpose host differs")
    need(headers.get("Accept", "application/json") == "application/json", "JSON accept required")
    need(headers.get("Connection", "close").lower() == "close", "connection must close")
    need(headers.get("Accept-Encoding", "identity") == "identity", "identity encoding required")
    challenge = headers.get(CHALLENGE_HEADER)
    if attestation:
        need(isinstance(challenge, str) and re.fullmatch(r"[0-9a-f]{64}", challenge)
             and challenge != "0" * 64, "one nonzero canonical challenge is required")
    else:
        need(challenge is None, "challenge is only valid for attestations")
    return challenge


class BoundedHeaderReader:
    """Read only bounded canonical ASCII headers without folded/control lines."""

    def __init__(self, stream):
        self.stream = stream
        self.total = 0
        self.lines = 0

    def readline(self, _limit=-1):
        line = self.stream.readline(MAX_HEADER_LINE_BYTES + 1)
        self.total += len(line)
        self.lines += 1
        need(len(line) <= MAX_HEADER_LINE_BYTES and self.total <= MAX_HEADER_BYTES
             and self.lines <= MAX_HEADER_LINES, "request headers exceed bound")
        need(line.endswith(b"\r\n"), "noncanonical header ending")
        if line != b"\r\n":
            content = line[:-2]
            need(all(0x20 <= byte <= 0x7e for byte in content)
                 and re.fullmatch(rb"[!#$%&'*+.^_`|~0-9A-Za-z-]+:.*", content),
                 "folded, control or malformed request header")
        return line


class SocketDeadline:
    """Close only this request's socket at an absolute monotonic deadline."""

    def __init__(self, owned_socket, deadline: float):
        self.socket = owned_socket
        self.deadline = deadline
        self.cancelled = threading.Event()
        self.timer = threading.Timer(max(0, deadline - time.monotonic()), self.expire)
        self.timer.daemon = True
        self.timer.start()

    def expire(self) -> None:
        """Interrupt blocked reads/writes on this exact owned socket, without signals."""
        if self.cancelled.is_set():
            return
        try:
            self.socket.shutdown(socket.SHUT_RDWR)
        except OSError:
            pass
        finally:
            self.socket.close()

    def cancel_and_join(self) -> None:
        """Leave no outstanding watchdog callback after the request returns."""
        self.cancelled.set()
        self.timer.cancel()
        self.timer.join()


class StrictFramingResponse(http.client.HTTPResponse):
    """Use stdlib chunk decoding while rejecting incomplete/noncanonical delimiters."""

    def _get_chunk_left(self):
        if self.chunk_left == 0:
            need(self._safe_read(2) == b"\r\n", "invalid chunk delimiter")
            # The parent decoder now reads the next size without discarding twice.
            self.chunk_left = None
        return super()._get_chunk_left()

    def _read_next_chunk_size(self):
        line = self.fp.readline(MAX_HEADER_LINE_BYTES + 1)
        need(re.fullmatch(rb"[0-9A-Fa-f]{1,16}\r\n", line) is not None,
             "invalid chunk size framing")
        size = int(line[:-2], 16)
        need(size <= MAX_RESPONSE_BYTES, "declared chunk exceeds response bound")
        return size

    def _read_and_discard_trailer(self):
        # Native JSON has no trailer metadata. EOF cannot substitute for final CRLF.
        need(self.fp.readline(MAX_HEADER_LINE_BYTES + 1) == b"\r\n",
             "unexpected or incomplete chunk trailer")


def fetch_upstream(role: dict, path: str, challenge: str | None,
                   *, max_bytes: int = MAX_RESPONSE_BYTES,
                   deadline: float | None = None) -> tuple[int, bytes]:
    """GET the pinned loopback upstream with zero redirects and bounded JSON bytes."""
    index = int(role["role"].rsplit("-", 1)[1])
    headers = {"Accept": "application/json", "Connection": "close", "Accept-Encoding": "identity"}
    if challenge is not None:
        headers[CHALLENGE_HEADER] = challenge
    deadline = min(deadline if deadline is not None else float("inf"),
                   time.monotonic() + REQUEST_SECONDS)
    remaining = deadline - time.monotonic()
    if remaining <= 0:
        raise TransportUnavailable("upstream deadline exceeded")
    connection = http.client.HTTPConnection("127.0.0.1", 8079 + index, timeout=remaining)
    connection.response_class = StrictFramingResponse
    watchdog, response = None, None
    try:
        connection.connect()
        watchdog = SocketDeadline(connection.sock, deadline)
        connection.request("GET", path, headers=headers)
        response = connection.getresponse()
        need(response.status in (200, 400, 404, 409, 422, 500, 503), "upstream status is not permitted")
        lengths = response.headers.get_all("Content-Length", [])
        encodings = response.headers.get_all("Transfer-Encoding", [])
        need((len(lengths) == 1 and not encodings)
             or (not lengths and encodings == ["chunked"]), "ambiguous upstream framing")
        need(len(response.headers.get_all("Content-Length", [])) <= 1
             and len(response.headers.get_all("Content-Type", [])) == 1
             and not response.headers.get_all("Content-Encoding", []), "ambiguous upstream framing")
        need(response.headers["Content-Type"].split(";", 1)[0].strip() == "application/json",
             "upstream JSON required")
        length = response.headers.get("Content-Length")
        if length is not None:
            need(re.fullmatch(r"0|[1-9][0-9]*", length) is not None
                 and int(length) <= max_bytes, "upstream response exceeds bound")
        chunks, count = [], 0
        while True:
            if response.isclosed():
                break
            remaining = deadline - time.monotonic()
            if remaining <= 0:
                raise TransportUnavailable("upstream deadline exceeded")
            # read1 performs one underlying buffered read, preserving the total deadline.
            sock = connection.sock or getattr(getattr(response.fp, "raw", None), "_sock", None)
            need(sock is not None, "upstream socket unavailable")
            sock.settimeout(remaining)
            chunk = response.read1(min(65536, max_bytes + 1 - count))
            if not chunk:
                break
            count += len(chunk)
            need(count <= max_bytes, "upstream response exceeds bound")
            chunks.append(chunk)
        body = b"".join(chunks)
        need(length is None or len(body) == int(length), "upstream body is incomplete")
        need(not encodings or response.isclosed(), "chunk stream did not finish")
        decoded = strict_json(body)
        if challenge is not None and response.status == 200:
            exact_keys(decoded, {"body", "signature"})
            need(type(decoded["body"]) is dict
                 and decoded["body"].get("challenge") == challenge.upper(),
                 "upstream challenge differs")
        return response.status, body
    except TransportUnavailable:
        raise
    except BrokerError:
        raise ReceivedInvalid("upstream response rejected") from None
    except (OSError, http.client.RemoteDisconnected):
        raise TransportUnavailable("upstream transport unavailable") from None
    except http.client.HTTPException:
        raise ReceivedInvalid("upstream HTTP response rejected") from None
    finally:
        if watchdog is not None:
            watchdog.cancel_and_join()
        if response is not None:
            response.close()
        connection.close()


def handler_for(role: dict):
    """Construct a purpose-bound handler with no alternate method dispatch."""
    class Handler(BaseHTTPRequestHandler):
        protocol_version = "HTTP/1.0"
        server_version = "TairaPrivateChallengeBroker/1"

        def setup(self):
            self.request.settimeout(REQUEST_SECONDS)
            self.watchdog = SocketDeadline(self.request, time.monotonic() + REQUEST_SECONDS)
            try:
                super().setup()
            except BaseException:
                self.watchdog.cancel_and_join()
                raise

        def finish(self):
            try:
                super().finish()
            finally:
                self.watchdog.cancel_and_join()

        def handle(self):
            try:
                super().handle()
            except OSError:
                # A request-owned watchdog or disconnected client can close the stream.
                self.close_connection = True

        def parse_request(self):
            original = self.rfile
            self.rfile = BoundedHeaderReader(original)
            try:
                valid = super().parse_request()
                need(len(self.raw_requestline) <= MAX_REQUEST_LINE_BYTES
                     and self.raw_requestline.endswith(b"\r\n")
                     and all(0x20 <= byte <= 0x7e for byte in self.raw_requestline[:-2]),
                     "request line is not canonical or exceeds bound")
            except BrokerError:
                self.send_error(400, "request framing rejected")
                self.close_connection = True
                return False
            finally:
                self.rfile = original
            if valid and self.command != "GET":
                self.send_error(405, "only GET is permitted")
                self.close_connection = True
                return False
            if valid and (self.request_version not in ("HTTP/1.0", "HTTP/1.1")
                          or self.requestline != f"GET {self.path} {self.request_version}"):
                # BaseHTTPRequestHandler normalizes // targets; reject the original too.
                self.send_error(400, "noncanonical request line")
                self.close_connection = True
                return False
            return valid

        def do_GET(self):
            self.close_connection = True
            try:
                challenge = validate_request(self.command, self.path, self.headers, role)
            except BrokerError:
                self.send_error(400, "request rejected")
                return
            try:
                status_code, body = fetch_upstream(role, self.path, challenge,
                                                  deadline=self.watchdog.deadline)
            except TransportUnavailable:
                self.broker_error(502, "transport_unavailable")
                return
            except BrokerError:
                self.broker_error(500, "received_invalid")
                return
            self.send_response(status_code)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(body)))
            self.send_header("Cache-Control", "no-store")
            self.send_header("X-Content-Type-Options", "nosniff")
            self.send_header("Connection", "close")
            self.end_headers()
            self.wfile.write(body)

        def broker_error(self, status_code: int, reason: str):
            # No rejected native body, header value or underlying exception is reflected.
            body = json.dumps({"schema": "iroha.taira.private-challenge-broker-error.v1",
                               "error": reason, "native_response": False,
                               "signature_verified": False}, separators=(",", ":")).encode("ascii")
            self.send_response(status_code)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(body)))
            self.send_header("Cache-Control", "no-store")
            self.send_header("X-Content-Type-Options", "nosniff")
            self.send_header("Connection", "close")
            self.end_headers()
            self.wfile.write(body)

        def log_message(self, _format, *_args):
            # Challenges, response bodies and client headers are never logged.
            pass

    return Handler


def serve(config: dict) -> None:
    """Bind all exact loopback origins before accepting requests; close on exit."""
    servers, running = [], []
    try:
        for role in config["roles"]:
            servers.append(HTTPServer(("127.0.0.1", role["listen_port"]), handler_for(role)))
        threads = []
        for server in servers:
            thread = threading.Thread(target=server.serve_forever, daemon=True)
            thread.start()
            threads.append(thread)
            running.append(server)
        while all(thread.is_alive() for thread in threads):
            threads[0].join(timeout=0.5)
    finally:
        for server in servers:
            # shutdown requires a running serve_forever thread.
            if server in running:
                server.shutdown()
            server.server_close()


def main(argv=None) -> int:
    """Validate review pins, then emit a plan or explicitly start private listeners."""
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("action", choices=("plan", "serve"))
    parser.add_argument("--config", required=True, type=Path)
    parser.add_argument("--expected-config-sha256", required=True)
    args = parser.parse_args(argv)
    try:
        config, digest = read_config(args.config, args.expected_config_sha256)
        if args.action == "plan":
            print(json.dumps(source_catalog(config, digest), sort_keys=True, indent=2))
        else:
            serve(config)
    except (BrokerError, OSError) as error:
        parser.exit(2, f"broker rejected: {error}\n")
    except KeyboardInterrupt:
        return 0
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
