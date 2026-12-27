"""Disposable loopback HTTP owner for exact staking transport qualification."""
import socket
import threading
import time
from contextlib import contextmanager
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from types import SimpleNamespace

from iroha_python import client as client_module
from iroha_python import requests_deadline as owner


@contextmanager
def expire_at_phase(monkeypatch, reached, *, timeout=30):
    """Expire the parent at a known I/O phase with the original deadline in the real worker."""
    start = time.monotonic_ns()
    deadline = start + timeout * 1_000_000_000
    exchange = owner._exchange
    dispatches = []
    expired_at = None

    def checked_exchange(frame, deadline_ns, *args):
        dispatches.append(deadline_ns)
        assert dispatches == [deadline]
        assert owner._unframe(frame, owner._REQUEST, owner._REQUEST_SCHEMA)["deadline_ns"] == deadline
        return exchange(frame, deadline_ns, *args)

    def monotonic_ns():
        nonlocal expired_at
        assert time.monotonic_ns() < deadline, "worker stalled before the expected I/O phase"
        if reached():
            if expired_at is None:
                expired_at = time.monotonic()
            return deadline
        # The parent's real selector polls the phase every 10 ms. The server
        # and isolated child keep their own clocks, including during imports.
        return deadline - 10_000_000

    with monkeypatch.context() as patch:
        patch.setattr(client_module, "time", SimpleNamespace(monotonic_ns=lambda: start))
        patch.setattr(owner, "time", SimpleNamespace(monotonic_ns=monotonic_ns))
        patch.setattr(owner, "_exchange", checked_exchange)
        yield deadline
    assert dispatches == [deadline]
    assert expired_at is not None and time.monotonic() - expired_at < 1


@contextmanager
def observation_server(body=b"ok", *, status=200, headers=None, header_delay=0,
                       chunk_delay=0, chunk_size=8192, probe_before_body=False,
                       disconnect=False, probe_after_first_chunk=False, hold_headers=False):
    state = {"calls": [], "body_writes": 0, "peer_closed": False,
             "request_received": threading.Event(), "release_headers": threading.Event(),
             "finished": threading.Event(), "first_chunk": threading.Event()}
    response_headers = {"Content-Type": "application/x-norito", "Connection": "close"}
    response_headers.update(headers or {})

    class Handler(BaseHTTPRequestHandler):
        protocol_version = "HTTP/1.1"

        def log_message(self, *args):
            pass

        def do_POST(self):
            try:
                size = int(self.headers.get("Content-Length", "0"))
                assert 0 <= size <= 64 * 1024
                state["calls"].append((self.command, self.path, dict(self.headers), self.rfile.read(size)))
                state["request_received"].set()
                if disconnect:
                    return
                if hold_headers and not state["release_headers"].wait(30):
                    return
                time.sleep(header_delay)
                self.send_response(status)
                for key, value in response_headers.items():
                    self.send_header(key, value)
                self.end_headers()
                if probe_before_body:
                    self.connection.settimeout(1)
                    state["peer_closed"] = self.connection.recv(1) == b""
                    return
                for offset in range(0, len(body), chunk_size):
                    time.sleep(chunk_delay)
                    self.wfile.write(body[offset:offset + chunk_size])
                    self.wfile.flush()
                    state["body_writes"] += 1
                    if probe_after_first_chunk:
                        state["first_chunk"].set()
                        self.connection.settimeout(30)
                        state["peer_closed"] = self.connection.recv(1) == b""
                        return
            except (BrokenPipeError, ConnectionResetError):
                state["peer_closed"] = True
            except socket.timeout:
                state["peer_closed"] = False
            finally:
                self.close_connection = True
                state["finished"].set()

    server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
    server.daemon_threads = True
    thread = threading.Thread(target=server.serve_forever, kwargs={"poll_interval": 0.01}, daemon=True)
    thread.start()
    state["url"] = f"http://127.0.0.1:{server.server_port}"
    try:
        yield state
    finally:
        state["release_headers"].set()
        server.shutdown()
        server.server_close()
        thread.join(timeout=1)
