"""Exercise the OVH edge's direct four-validator admission and read-only probes."""
import importlib.util
from http.server import BaseHTTPRequestHandler, HTTPServer
import json
from pathlib import Path
import threading
import unittest
from unittest.mock import patch

SOURCE = Path(__file__).resolve().parents[1] / "taira_native_validator_routes.py"
SPEC = importlib.util.spec_from_file_location("taira_native_validator_routes", SOURCE)
routes = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(routes)
COMMIT = "a" * 40
ORIGINS = [f"http://127.0.0.1:{i}/" for i in range(8080, 8084)]
BUILD = {"git_commit_sha": COMMIT, "target_triple": "x86_64-unknown-linux-gnu"}


class RouteTests(unittest.TestCase):
    def test_all_inputs_are_admitted_before_io(self):
        with patch.object(routes.http.client, "HTTPConnection") as connection:
            for bad in ["http://127.0.0.1:0/", "http://127.0.0.1:08083/",
                        "https://127.0.0.1:8083/", "http://localhost:8083/",
                        "http://127.0.0.1:65536/", "http://127.0.0.1:8083/?x",
                        "http://127.0.0.1:8083@evil.test/", ORIGINS[0], None]:
                with self.assertRaises(ValueError):
                    routes.check_routes(dict(origins=ORIGINS[:3] + [bad], commit=COMMIT))
            for request in [None, {}, dict(origins=ORIGINS, commit=""),
                            dict(origins=ORIGINS[:3], commit=COMMIT),
                            dict(origins=ORIGINS, commit=COMMIT, proxy="other")]:
                with self.assertRaises(ValueError):
                    routes.check_routes(request)
            connection.assert_not_called()

    def test_refuses_redirects_wrong_build_and_unbounded_response(self):
        with patch.object(routes.http.client, "HTTPConnection") as connection:
            response = connection.return_value.getresponse.return_value
            for status, data in [(302,b""), (503,b"{}"), (200,b"x" * 1048577),
                                 (200,b"null"), (200,b"{}"), (200,b"{"),
                                 (200,json.dumps(dict(build=dict(BUILD, git_commit_sha="b"*40)))),
                                 (200,json.dumps(dict(build=dict(BUILD, target_triple="aarch64-unknown-linux-gnu"))))]:
                response.status, response.read.return_value = status, data
                with self.assertRaises(ValueError):
                    routes.check_routes(dict(origins=ORIGINS, commit=COMMIT))
                connection.return_value.close.assert_called_once()
                connection.reset_mock()

    def test_four_real_loopback_sockets(self):
        seen = []

        class Validator(BaseHTTPRequestHandler):
            def do_GET(self):
                seen.append((self.server.server_port, self.path, self.headers["Host"]))
                self.send_response(200)
                self.end_headers()
                self.wfile.write(json.dumps(dict(build=BUILD)).encode())

            def log_message(self, *_args):
                pass

        origins = []
        ports = []
        for _ in range(4):
            server = HTTPServer(("127.0.0.1", 0), Validator)
            self.addCleanup(server.server_close)
            worker = threading.Thread(target=server.serve_forever, args=(0.02,), daemon=True)
            worker.start()
            self.addCleanup(worker.join, 3)
            self.addCleanup(server.shutdown)
            ports.append(server.server_port)
            origins.append(f"http://127.0.0.1:{server.server_port}/")
        self.assertEqual(routes.check_routes(dict(origins=origins, commit=COMMIT)), origins)
        self.assertEqual(seen, [(port, "/status", "taira.sora.org") for port in ports])
