"""Focused private challenge transport tests; fixtures bind only local loopback."""

from __future__ import annotations

import hashlib
import http.client
import importlib.util
import json
import socket
import tempfile
import threading
import time
import unittest
from contextlib import contextmanager
from email.message import Message
from http.server import BaseHTTPRequestHandler, HTTPServer
from pathlib import Path
from unittest.mock import ANY, patch


SCRIPT = Path(__file__).resolve().parents[1] / "taira_challenge_broker.py"
SPEC = importlib.util.spec_from_file_location("taira_challenge_broker", SCRIPT)
broker = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(broker)


def config_fixture():
    """Construct synthetic public expectations, not real release evidence."""
    return {"schema": broker.SCHEMA, "source_sha256": hashlib.sha256(SCRIPT.read_bytes()).hexdigest(),
            "transport_owner": "local-fixture", "network_id": "hash:" + "A" * 64 + "#1234",
            "signed_genesis_sha256": "1" * 64,
            "roles": [{"role": f"taira-validator-{i}", "upstream": f"http://127.0.0.1:{8079+i}",
                       "listen_host": "127.0.0.1", "listen_port": 19000+i,
                       "expected": {"node_id": "ea0130" + f"{i:096X}", "source_commit": "a" * 40,
                                    "node_fingerprint": "2" * 64, "build_fingerprint": "3" * 64,
                                    "effective_config_fingerprint": "4" * 64}}
                      for i in range(1, 5)]}


def request_headers(role, challenge=None):
    """Construct minimal purpose-bound headers."""
    headers = Message()
    headers["Host"] = f"127.0.0.1:{role['listen_port']}"
    if challenge is not None:
        headers[broker.CHALLENGE_HEADER] = challenge
    return headers


@contextmanager
def local_server(handler):
    """Run and close this test's own ephemeral loopback listener."""
    server = HTTPServer(("127.0.0.1", 0), handler)
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    try:
        yield server
    finally:
        server.shutdown()
        server.server_close()
        thread.join(timeout=2)


class ConfigTest(unittest.TestCase):
    """Reject unreviewed, ambiguous and unsafe config custody."""

    def write_config(self, directory, config):
        path = Path(directory) / "broker.json"
        data = json.dumps(config).encode()
        path.write_bytes(data)
        path.chmod(0o600)
        return path, hashlib.sha256(data).hexdigest()

    def test_plan_has_exact_pins_without_binding_or_verified_claims(self):
        with tempfile.TemporaryDirectory(dir=str(SCRIPT.parent)) as directory:
            path, digest = self.write_config(directory, config_fixture())
            config, actual = broker.read_config(path, digest)
            with patch.object(broker, "HTTPServer", side_effect=AssertionError("plan must not bind")):
                catalog = broker.source_catalog(config, actual)
            self.assertEqual(catalog["config_sha256"], digest)
            self.assertEqual(len(catalog["sources"]), 4)
            self.assertFalse(catalog["signature_verified"])
            self.assertFalse(catalog["listeners_started"])
            self.assertTrue(catalog["consumer_adapter_required"])
            self.assertEqual(catalog["sources"][3]["upstream"], "http://127.0.0.1:8083")

    def test_hash_permissions_symlink_and_hardlink_are_rejected(self):
        with tempfile.TemporaryDirectory(dir=str(SCRIPT.parent)) as directory:
            path, digest = self.write_config(directory, config_fixture())
            with self.assertRaises(broker.BrokerError):
                broker.read_config(path, "0" * 64)
            path.chmod(0o644)
            with self.assertRaises(broker.BrokerError):
                broker.read_config(path, digest)
            path.chmod(0o600)
            link = path.with_name("link.json")
            link.symlink_to(path)
            with self.assertRaises(broker.BrokerError):
                broker.read_config(link, digest)
            link.unlink()
            import os
            os.link(path, link)
            with self.assertRaises(broker.BrokerError):
                broker.read_config(path, digest)

    def test_duplicate_unknown_source_role_and_remote_host_are_rejected(self):
        for change in (lambda c: c.update(extra=True),
                       lambda c: c.update(source_sha256="0" * 64),
                       lambda c: c["roles"][0].update(upstream="http://localhost:8080"),
                       lambda c: c["roles"][0].update(listen_host="0.0.0.0"),
                       lambda c: c["roles"][1].update(listen_port=c["roles"][0]["listen_port"]),
                       lambda c: c["roles"][1]["expected"].update(node_id=c["roles"][0]["expected"]["node_id"])):
            with self.subTest(change=change), tempfile.TemporaryDirectory(dir=str(SCRIPT.parent)) as directory:
                config = config_fixture()
                change(config)
                path, digest = self.write_config(directory, config)
                with self.assertRaises(broker.BrokerError):
                    broker.read_config(path, digest)
        for data in (b'{"a":1,"a":2}', b'{"a":NaN}', b'{"a":{"b":1,"b":2}}'):
            with self.subTest(data=data), self.assertRaises(broker.BrokerError):
                broker.strict_json(data)

    def test_partial_listener_failure_closes_owned_sockets_without_starting(self):
        from unittest.mock import Mock
        first = Mock()
        with patch.object(broker, "HTTPServer", side_effect=[first, OSError("busy")]) as create:
            with self.assertRaises(OSError):
                broker.serve(config_fixture())
        self.assertEqual(create.call_args_list[0].args[0], ("127.0.0.1", 19001))
        first.server_close.assert_called_once()
        first.shutdown.assert_not_called()

    def test_worker_start_failure_closes_all_owned_listeners(self):
        from unittest.mock import Mock
        servers = [Mock() for _ in range(4)]
        workers = [Mock(), Mock()]
        workers[1].start.side_effect = RuntimeError("fixture worker failure")
        with patch.object(broker, "HTTPServer", side_effect=servers), \
                patch.object(broker.threading, "Thread", side_effect=workers):
            with self.assertRaises(RuntimeError):
                broker.serve(config_fixture())
        for server in servers:
            server.server_close.assert_called_once()
        servers[0].shutdown.assert_called_once()
        for server in servers[1:]:
            server.shutdown.assert_not_called()


class RequestTest(unittest.TestCase):
    """Exercise closed route/method/header admission before any upstream call."""

    def setUp(self):
        self.role = config_fixture()["roles"][0]

    def test_numeric_paths_and_challenge_canonical_form(self):
        for path in ("/status", "/v1/bridge/finality/1", "/v1/bridge/finality/18446744073709551615"):
            self.assertIsNone(broker.validate_request("GET", path, request_headers(self.role), self.role))
        challenge = "ab" * 32
        self.assertEqual(broker.validate_request("GET", "/v1/bridge/finality/attestation/8",
                                                request_headers(self.role, challenge), self.role), challenge)
        for path in ("/status?x=1", "/status#x", "//status", "http://127.0.0.1:8080/status",
                     "/v1/bridge/finality/0", "/v1/bridge/finality/01", "/v1/bridge/finality/+1",
                     "/v1/bridge/finality/18446744073709551616", "/v1/bridge/finality/%31",
                     "/v1/bridge/finality/1/../2", "/v1/bridge/finality/attestation/latest", "/v1/mcp"):
            with self.subTest(path=path), self.assertRaises(broker.BrokerError):
                broker.validate_request("GET", path, request_headers(self.role), self.role)
        for challenge in (None, "0" * 64, "AB" * 32, "a" * 63, "ab" * 32 + "," + "ab" * 32):
            with self.subTest(challenge=challenge), self.assertRaises(broker.BrokerError):
                broker.validate_request("GET", "/v1/bridge/finality/attestation/8",
                                        request_headers(self.role, challenge), self.role)

    def test_credentials_overrides_duplicate_headers_and_bodies_rejected(self):
        for name, value in (("Authorization", "Bearer secret"), ("Cookie", "secret"),
                            ("Forwarded", "host=other"), ("X-Forwarded-Host", "other"),
                            ("Content-Length", "0"), ("Transfer-Encoding", "chunked"),
                            ("Accept", "text/html"), ("Connection", "keep-alive"),
                            ("Accept-Encoding", "gzip")):
            headers = request_headers(self.role)
            headers[name] = value
            with self.subTest(name=name), self.assertRaises(broker.BrokerError):
                broker.validate_request("GET", "/status", headers, self.role)
        for name, value in (("Host", f"127.0.0.1:{self.role['listen_port']}"),
                            (broker.CHALLENGE_HEADER, "ab" * 32)):
            headers = request_headers(self.role, "ab" * 32)
            headers[name] = value
            with self.assertRaises(broker.BrokerError):
                broker.validate_request("GET", "/v1/bridge/finality/attestation/8", headers, self.role)

    def test_every_non_get_method_and_raw_double_slash_are_denied(self):
        with local_server(broker.handler_for(self.role)) as server:
            self.role["listen_port"] = server.server_port
            with patch.object(broker, "fetch_upstream", side_effect=AssertionError("must not forward")):
                for method in ("POST", "PUT", "CONNECT", "HEAD", "DELETE", "OPTIONS", "PATCH", "OTHER"):
                    with self.subTest(method=method), socket.create_connection(server.server_address) as client:
                        client.sendall(f"{method} /status HTTP/1.0\r\nHost: 127.0.0.1:{server.server_port}\r\n\r\n".encode())
                        self.assertIn(b" 405 ", client.recv(512))
                with socket.create_connection(server.server_address) as client:
                    client.sendall(f"GET //status HTTP/1.0\r\nHost: 127.0.0.1:{server.server_port}\r\n\r\n".encode())
                    self.assertIn(b" 400 ", client.recv(512))

    def test_successful_handler_preserves_exact_native_body(self):
        body = b'{ "original" : "bytes", "signed-body": [1,2,3] }\n'
        with local_server(broker.handler_for(self.role)) as server:
            self.role["listen_port"] = server.server_port
            with patch.object(broker, "fetch_upstream", return_value=(200, body)) as upstream:
                with socket.create_connection(server.server_address) as client:
                    client.sendall(f"GET /status HTTP/1.0\r\nHost: 127.0.0.1:{server.server_port}\r\n\r\n".encode())
                    received = b""
                    while chunk := client.recv(4096):
                        received += chunk
            self.assertIn(b" 200 ", received.split(b"\r\n", 1)[0])
            self.assertEqual(received.split(b"\r\n\r\n", 1)[1], body)
            upstream.assert_called_once_with(self.role, "/status", None, deadline=ANY)

    def test_standard_http_client_reads_contiguous_native_proof_prefix(self):
        with local_server(broker.handler_for(self.role)) as server:
            self.role["listen_port"] = server.server_port
            for height in range(1, 4):
                path = f"/v1/bridge/finality/{height}"
                body = f'{{ "block_header": {{"height": {height}}}, "block_wire": [1,2] }}\n'.encode()
                with patch.object(broker, "fetch_upstream", return_value=(200, body)) as upstream:
                    client = http.client.HTTPConnection("127.0.0.1", server.server_port)
                    try:
                        # HTTPConnection generates Host:127.0.0.1:port and Accept-Encoding:identity.
                        client.request("GET", path, headers={"Connection": "close", "Accept": "application/json"})
                        response = client.getresponse()
                        self.assertEqual(response.status, 200)
                        self.assertEqual(response.read(), body)
                    finally:
                        client.close()
                    upstream.assert_called_once_with(self.role, path, None, deadline=ANY)

    def test_received_invalid_maps_to_unsigned500_and_absent_transport_to502(self):
        cases = [(broker.ReceivedInvalid("private rejected response must not leak"), 500, "received_invalid"),
                 (broker.TransportUnavailable("private socket details must not leak"), 502, "transport_unavailable")]
        with local_server(broker.handler_for(self.role)) as server:
            self.role["listen_port"] = server.server_port
            for error, expected_status, expected_reason in cases:
                with self.subTest(status=expected_status), \
                        patch.object(broker, "fetch_upstream", side_effect=error):
                    client = http.client.HTTPConnection("127.0.0.1", server.server_port)
                    try:
                        client.request("GET", "/status", headers={"Connection": "close"})
                        response = client.getresponse()
                        body = response.read()
                        self.assertEqual(response.status, expected_status)
                        self.assertEqual(response.headers["Content-Type"], "application/json")
                        parsed = json.loads(body)
                        self.assertEqual(parsed["error"], expected_reason)
                        self.assertFalse(parsed["native_response"])
                        self.assertFalse(parsed["signature_verified"])
                        self.assertNotIn(str(error).encode(), body)
                    finally:
                        client.close()

    def test_folded_control_and_oversized_request_headers_are_rejected(self):
        with local_server(broker.handler_for(self.role)) as server:
            self.role["listen_port"] = server.server_port
            variants = [b"User-Agent: safe\r\n folded\r\n", b"User-Agent: nul\x00byte\r\n",
                        b"User-Agent: " + b"a" * 2048 + b"\r\n",
                        b"User-Agent : malformed\r\n", b"User-Agent: tab\tvalue\r\n",
                        (b"User-Agent: " + b"x" * 1800 + b"\r\n") * 10,
                        b"User-Agent: x\r\n" * 33]
            with patch.object(broker, "fetch_upstream", side_effect=AssertionError("must not forward")):
                for extra in variants:
                    with self.subTest(extra=extra[:20]), socket.create_connection(server.server_address) as client:
                        client.sendall(f"GET /status HTTP/1.0\r\nHost: 127.0.0.1:{server.server_port}\r\n".encode() + extra + b"\r\n")
                        self.assertIn(b" 400 ", client.recv(512))
                with socket.create_connection(server.server_address) as client:
                    client.sendall(b"GET /" + b"a" * 2048 + f" HTTP/1.0\r\nHost: 127.0.0.1:{server.server_port}\r\n\r\n".encode())
                    self.assertIn(b" 400 ", client.recv(512))

    def test_downstream_header_drip_is_closed_at_total_deadline_and_watchdog_joined(self):
        watches = []
        actual_watchdog = broker.SocketDeadline
        def tracked_watchdog(owned_socket, deadline):
            watch = actual_watchdog(owned_socket, deadline)
            watches.append(watch)
            return watch
        with patch.object(broker, "REQUEST_SECONDS", 0.16), \
                patch.object(broker, "SocketDeadline", side_effect=tracked_watchdog), \
                local_server(broker.handler_for(self.role)) as server:
            self.role["listen_port"] = server.server_port
            with socket.create_connection(server.server_address) as client:
                client.settimeout(1)
                client.sendall(b"GET /status HTTP/1.0\r\nHost: ")
                stopped = threading.Event()
                def drip():
                    while not stopped.wait(0.02):
                        try:
                            client.sendall(b"x")
                        except OSError:
                            break
                sender = threading.Thread(target=drip)
                sender.start()
                started = time.monotonic()
                try:
                    try:
                        received = client.recv(512)
                    except ConnectionResetError:
                        received = b""
                    self.assertEqual(received, b"")
                    self.assertLess(time.monotonic() - started, 0.8)
                finally:
                    stopped.set()
                    sender.join(timeout=1)
        self.assertEqual(len(watches), 1)
        self.assertTrue(watches[0].cancelled.is_set())
        self.assertFalse(watches[0].timer.is_alive())


class SocketDeadlineTest(unittest.TestCase):
    """Watchdogs only affect their socket and are cancelled/joined on completion."""

    def test_expiry_closes_owned_socket_and_cancel_preserves_completed_connection(self):
        owned, peer = socket.socketpair()
        other, other_peer = socket.socketpair()
        with owned, peer, other, other_peer:
            peer.settimeout(1)
            watch = broker.SocketDeadline(owned, time.monotonic() + 0.05)
            try:
                self.assertEqual(peer.recv(1), b"")
            finally:
                watch.cancel_and_join()
            self.assertEqual(owned.fileno(), -1)
            self.assertFalse(watch.timer.is_alive())
            other.sendall(b"unrelated")
            self.assertEqual(other_peer.recv(9), b"unrelated")
        completed, completed_peer = socket.socketpair()
        with completed, completed_peer:
            watch = broker.SocketDeadline(completed, time.monotonic() + 0.05)
            watch.cancel_and_join()
            time.sleep(0.07)
            completed.sendall(b"kept")
            self.assertEqual(completed_peer.recv(4), b"kept")
            self.assertFalse(watch.timer.is_alive())


class UpstreamTest(unittest.TestCase):
    """Bound loopback upstreams and preserve native JSON bytes, never sign them."""

    def fetch_chunk_fixture(self, wire, *, headers=None, challenge=None, bound=1024):
        class Fixture(BaseHTTPRequestHandler):
            protocol_version = "HTTP/1.1"
            def do_GET(self):
                self.send_response(200)
                self.send_header("Content-Type", "application/json;charset=utf-8")
                for name, value in headers if headers is not None else [("Transfer-Encoding", "chunked")]:
                    self.send_header(name, value)
                self.send_header("Connection", "close")
                self.end_headers()
                self.wfile.write(wire)
                self.close_connection = True
            def log_message(self, *_args):
                pass
        with local_server(Fixture) as server:
            real_connection = broker.http.client.HTTPConnection
            def fixture_connection(host, port, **kwargs):
                self.assertEqual((host, port), ("127.0.0.1", 8080))
                return real_connection("127.0.0.1", server.server_port, **kwargs)
            with patch.object(broker.http.client, "HTTPConnection", side_effect=fixture_connection):
                return broker.fetch_upstream(config_fixture()["roles"][0],
                                             "/v1/bridge/finality/attestation/8" if challenge else "/status",
                                             challenge, max_bytes=bound)

    def fetch_fixture(self, body, *, status=200, headers=None, challenge=None, bound=1024):
        class Fixture(BaseHTTPRequestHandler):
            seen = []
            def do_GET(self):
                self.seen.append((self.path, dict(self.headers)))
                self.send_response(status)
                self.send_header("Content-Type", "application/json")
                self.send_header("Content-Length", str(len(body)))
                for name, value in headers or []:
                    self.send_header(name, value)
                self.end_headers()
                self.wfile.write(body)
            def log_message(self, *_args):
                pass
        with local_server(Fixture) as server:
            real_connection = broker.http.client.HTTPConnection
            def fixture_connection(host, port, **kwargs):
                self.assertEqual((host, port), ("127.0.0.1", 8080))
                return real_connection("127.0.0.1", server.server_port, **kwargs)
            with patch.object(broker.http.client, "HTTPConnection", side_effect=fixture_connection):
                result = broker.fetch_upstream(config_fixture()["roles"][0],
                                               "/v1/bridge/finality/attestation/8" if challenge else "/status",
                                               challenge, max_bytes=bound)
        return result, Fixture.seen

    def test_native_attestation_bytes_remain_exact_and_headers_minimal(self):
        challenge = "ab" * 32
        body = ('{ "signature": "fixture-unverified",\n "body": {"challenge":"' +
                challenge.upper() + '"} }\n').encode()
        (status, actual), seen = self.fetch_fixture(body, challenge=challenge)
        self.assertEqual((status, actual), (200, body))
        self.assertEqual(seen[0][1][broker.CHALLENGE_HEADER], challenge)
        self.assertEqual(set(name.lower() for name in seen[0][1]),
                         {"host", "accept", "connection", "accept-encoding", broker.CHALLENGE_HEADER})

    def test_native_chunked_json_bytes_remain_exact(self):
        challenge = "ab" * 32
        body = ('{ "body": {"challenge":"' + challenge.upper() +
                '"},\n "signature": "fixture-unverified" }\n').encode()
        parts = [body[:9], body[9:37], body[37:]]
        wire = b"".join(f"{len(part):x}\r\n".encode() + part + b"\r\n" for part in parts) + b"0\r\n\r\n"
        status, actual = self.fetch_chunk_fixture(wire, challenge=challenge)
        self.assertEqual((status, actual), (200, body))

    def test_malformed_truncated_chunks_mixed_and_duplicate_framing_are_invalid(self):
        valid_wire = b"2\r\n{}\r\n0\r\n\r\n"
        cases = [(b"9\r\n{}\r\n", None), (b"Z\r\n{}\r\n0\r\n\r\n", None),
                 (b"2\r\n{}xx0\r\n\r\n", None), (b"2\r\n{}\r\n0\r\n", None),
                 (valid_wire, [("Transfer-Encoding", "chunked"), ("Content-Length", "2")]),
                 (valid_wire, [("Transfer-Encoding", "chunked"), ("Transfer-Encoding", "chunked")]),
                 (valid_wire, [("Transfer-Encoding", "gzip, chunked")]),
                 (valid_wire, [("Transfer-Encoding", "gzip")]),
                 (valid_wire, [("Transfer-Encoding", "chunked"), ("Content-Encoding", "gzip")]),
                 (b"{}", [])]
        for wire, headers in cases:
            with self.subTest(wire=wire, headers=headers), self.assertRaises(broker.ReceivedInvalid):
                self.fetch_chunk_fixture(wire, headers=headers)

    def test_decoded_chunked_body_limit_is_enforced(self):
        body = b'{"long":"' + b"a" * 100 + b'"}'
        wire = f"{len(body):x}\r\n".encode() + body + b"\r\n0\r\n\r\n"
        with self.assertRaises(broker.ReceivedInvalid):
            self.fetch_chunk_fixture(wire, bound=16)

    def test_native500_json_preserved_and_received_non_json_is_invalid(self):
        body = b'{ "native-error": "fixture", "details": [1, 2] }\n'
        (status, actual), _seen = self.fetch_fixture(body, status=500)
        self.assertEqual((status, actual), (500, body))
        with self.assertRaises(broker.ReceivedInvalid):
            self.fetch_fixture(b"native private error text", status=500)
        with self.assertRaises(broker.ReceivedInvalid):
            self.fetch_fixture(b'{}', status=500, headers=[("Content-Type", "text/plain")])

    def test_failed_connect_is_unavailable_and_owned_connection_is_closed(self):
        from unittest.mock import Mock
        connection = Mock()
        connection.connect.side_effect = ConnectionRefusedError("fixture absence")
        with patch.object(broker.http.client, "HTTPConnection", return_value=connection):
            with self.assertRaises(broker.TransportUnavailable):
                broker.fetch_upstream(config_fixture()["roles"][0], "/status", None)
        connection.close.assert_called_once()
        connection.request.assert_not_called()

    def test_redirect_oversize_ambiguous_framing_and_challenge_mismatch_are_rejected(self):
        cases = [(b'{}', {"status": 302, "headers": [("Location", "http://other/")]}),
                 (b'{"x":"' + b'a' * 100 + b'"}', {"bound": 16}),
                 (b'{}', {"headers": [("Content-Length", "2")]}),
                 (b'{}', {"headers": [("Transfer-Encoding", "chunked")]}),
                 (b'{}', {"headers": [("Content-Encoding", "gzip")]}),
                 (b'{"body":{"challenge":"' + b'CD' * 32 + b'"},"signature":"x"}',
                  {"challenge": "ab" * 32}),
                 (b'{"a":1,"a":2}', {})]
        for body, kwargs in cases:
            with self.subTest(kwargs=kwargs), self.assertRaises(broker.ReceivedInvalid):
                self.fetch_fixture(body, **kwargs)

    def test_upstream_header_drip_is_bounded_and_watchdog_cancelled_and_joined(self):
        class DripFixture(BaseHTTPRequestHandler):
            def do_GET(self):
                try:
                    self.connection.sendall(b"HTTP/1.0 200 OK\r\nContent-Type: application/json\r\nContent-Length: 2\r\nX-Drip: ")
                    for _ in range(100):
                        time.sleep(0.02)
                        self.connection.sendall(b"x")
                except OSError:
                    return
            def log_message(self, *_args):
                pass
        watches = []
        actual_watchdog = broker.SocketDeadline
        def tracked_watchdog(owned_socket, deadline):
            watch = actual_watchdog(owned_socket, deadline)
            watches.append(watch)
            return watch
        with local_server(DripFixture) as server:
            real_connection = broker.http.client.HTTPConnection
            def fixture_connection(host, port, **kwargs):
                self.assertEqual((host, port), ("127.0.0.1", 8080))
                return real_connection("127.0.0.1", server.server_port, **kwargs)
            with patch.object(broker, "REQUEST_SECONDS", 0.16), \
                    patch.object(broker, "SocketDeadline", side_effect=tracked_watchdog), \
                    patch.object(broker.http.client, "HTTPConnection", side_effect=fixture_connection):
                started = time.monotonic()
                with self.assertRaises(broker.BrokerError):
                    broker.fetch_upstream(config_fixture()["roles"][0], "/status", None)
                self.assertLess(time.monotonic() - started, 0.8)
        self.assertEqual(len(watches), 1)
        self.assertTrue(watches[0].cancelled.is_set())
        self.assertFalse(watches[0].timer.is_alive())


if __name__ == "__main__":
    unittest.main()
