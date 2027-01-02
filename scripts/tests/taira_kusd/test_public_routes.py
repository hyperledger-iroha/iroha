"""Synthetic HTTPS responses only. No real connections, certificates or public sources."""

from copy import deepcopy
import http.client
import json
import socket
import ssl
import unittest
from unittest.mock import MagicMock, patch

import taira_kusd_capacity as c
import taira_kusd_public_routes as public
from .test_capacity import observation


class PublicRoutes(unittest.TestCase):
    def setUp(self):
        tls = patch.object(public.ssl, "SSLContext")
        transport = patch.object(public.http.client, "HTTPSConnection")
        self.addCleanup(tls.stop)
        self.addCleanup(transport.stop)
        self.ctx = tls.start().return_value
        self.ctx.verify_mode = ssl.CERT_REQUIRED
        self.ctx.check_hostname = True
        self.transport = transport.start()
        self.transport.side_effect = self.connect
        self.now, self.pauses = 1000.0, []
        for name, double in (("monotonic", lambda: self.now), ("sleep", self.pause)):
            clock = patch.object(public.time, name, side_effect=double)
            self.addCleanup(clock.stop)
            clock.start()
        self.routes = dict.fromkeys(c.ROUTES, "a" * 40)
        self.routes["443"] = "b" * 40
        self.sample = observation()["sample"]
        self.sample["incumbents"]["routes"] = public.expected_routes(self.routes)
        self.sample["heights"]["iroha3d-taira-validator-1.service"] = 30
        self.sample["heights"]["taira-public-catalog8-validator-3.service"] = 25
        self.bodies = {}
        for port, group in c.ROUTES.items():
            self.bodies[port, "/status"] = {
                "blocks": 22 if port == "443" else 26,
                "build": {"target_triple": "x86_64-unknown-linux-gnu",
                          "git_commit_sha": self.routes[port]},
            }
            self.bodies[port, public.PUZZLE] = {"network_id": c.NETWORKS[group],
                                                "chain_discriminant": 369}
        self.first = {}   # What the next requests for an address find, before its usual answer.
        self.requests = []
        self.connections = []
        self.status = 200
        self.remaining = 0

    def connect(self, host, port, *, context, timeout):
        self.assertEqual(host, "taira.sora.org")
        self.assertIs(context, self.ctx)
        self.assertEqual(timeout, 8)
        conn = MagicMock()
        self.connections.append(conn)

        def response():
            (method, path), kwargs = conn.request.call_args
            self.assertEqual(method, "GET")
            expected = host if port == 443 else f"{host}:{port}"
            self.assertEqual(kwargs, {"headers": {
                "Host": expected, "Accept": "application/json", "Accept-Encoding": "identity",
                "Connection": "close", "Cache-Control": "no-cache",
            }})
            key = str(port), path
            self.requests.append(key)
            obj = self.first[key].pop(0) if self.first.get(key) else self.bodies[key]
            if isinstance(obj, Exception):
                raise obj
            body = obj if type(obj) is bytes else json.dumps(obj).encode()
            raw = MagicMock()
            raw.__enter__.return_value = raw
            raw.status, raw.length = self.status, self.remaining
            raw.read.side_effect = lambda limit: body[:limit]
            return raw

        conn.getresponse.side_effect = response
        return conn

    def pause(self, seconds):
        self.pauses.append(seconds)
        self.now += seconds

    def observe(self):
        return public.observe(self.sample, self.routes)

    def test_public_identity_before_and_after(self):
        sample = deepcopy(self.sample)
        before = self.observe()
        self.assertEqual(self.requests, list(self.bodies))
        self.ctx.load_verify_locations.assert_called_once_with(cafile="/etc/ssl/certs/ca-certificates.crt")
        self.assertEqual(before["routes"], sample["incumbents"]["routes"])
        self.assertEqual(before["heights"], {"443": 22, "9441": 26, "9442": 26, "9443": 26, "9444": 26})
        self.assertEqual(len({row["route_sha256"] for row in before["routes"].values()}), 5)
        for port, group in c.ROUTES.items():
            origin = "https://taira.sora.org" + ("" if port == "443" else ":" + port)
            self.assertEqual(before["routes"][port]["route_sha256"], c.canonical_sha256({
                "schema": "tonswap.taira-dual.public-route.v1", "origin": origin,
                "network_id": c.NETWORKS[group], "chain_discriminant": 369,
                "target_triple": "x86_64-unknown-linux-gnu", "git_commit_sha": self.routes[port]}))
        self.bodies["9442", public.STATUS]["blocks"] += 1
        self.bodies["443", public.PUZZLE]["nonce"] = "changed"
        after = public.recheck(self.sample, self.routes, before)
        self.assertEqual(after["heights"]["9442"], 27)
        self.assertEqual(after["routes"], before["routes"])
        self.assertEqual(self.sample, sample)
        for conn in self.connections:
            conn.close.assert_called_once()

    def test_reject_unapproved_ports_pins_and_baseline_before_connecting(self):
        for overrides in ({"9445": "c" * 40}, {"9442": "d" * 40}, {"443": "0" * 40},
                          {"443": "A" * 40}, {"443": "e" * 40}, {"443": ["/no/file"]},
                          {"443": "https://example.org"}):
            with self.subTest(overrides=overrides), self.assertRaises(ValueError):
                public.observe(self.sample, {**self.routes, **overrides})
        with self.assertRaises(ValueError):
            public.observe(self.sample, {"443": "b" * 40})
        self.sample["incumbents"]["routes"]["9441"]["route_sha256"] = "f" * 64
        with self.assertRaises(ValueError):
            self.observe()
        self.transport.assert_not_called()

    def test_tls_required(self):
        for verify, hostname in ((ssl.CERT_NONE, False), (ssl.CERT_OPTIONAL, True),
                                 (ssl.CERT_REQUIRED, False)):
            self.ctx.verify_mode, self.ctx.check_hostname = verify, hostname
            with self.assertRaisesRegex(ValueError, "TLS"):
                self.observe()
        self.transport.assert_not_called()

    def test_wrong_build_or_height_stops_before_second_request(self):
        key = "443", public.STATUS
        status = self.bodies[key]
        for change in ({"blocks": 21}, {"blocks": True}, {"blocks": 22.0}, {"build": []},
                       {"build": {}}, {"build": {**status["build"], "git_commit_sha": "a" * 40}},
                       {"build": {**status["build"], "target_triple": "aarch64-unknown-linux-gnu"}}):
            self.bodies[key] = {**status, **change}
            with self.subTest(change=change), self.assertRaises(ValueError):
                self.observe()
        self.assertEqual(set(self.requests), {key})

    def test_network_and_discriminant(self):
        key = "9441", public.PUZZLE
        puzzle = self.bodies[key]
        for change in ({"network_id": c.NETWORKS["native"]}, {"chain_discriminant": 368},
                       {"chain_discriminant": 369.0}, {"chain_discriminant": None}):
            self.bodies[key] = {**puzzle, **change}
            with self.subTest(change=change), self.assertRaises(ValueError):
                self.observe()

    def test_seat_and_prior_heights(self):
        key = "9443", public.STATUS
        before = self.observe()
        self.bodies[key]["blocks"] = 25
        with self.assertRaisesRegex(ValueError, "regressed on 9443"):
            public.recheck(self.sample, self.routes, before)
        self.bodies[key]["blocks"] = 24
        with self.assertRaisesRegex(ValueError, "regressed on 9443"):
            self.observe()
        self.transport.reset_mock()
        for prior in (None, {}, {**before, "routes": {}}, {**before, "heights": {}},
                      {**before, "heights": {**before["heights"], "443": True}}):
            with self.assertRaises(ValueError):
                public.recheck(self.sample, self.routes, prior)
        self.transport.assert_not_called()

    def test_duplicate_and_malformed_responses(self):
        key = "443", public.STATUS
        valid = json.dumps(self.bodies[key]).encode()
        for body in (b'{"blocks": 1,' + valid[1:], b'{"unused":{"a":1,"a":2},' + valid[1:],
                     b'{"unused":NaN,' + valid[1:], b"[]", b"\xff", b"{" + valid,
                     valid + b" " * public.MAX_BODY):
            self.bodies[key] = body
            with self.assertRaises(ValueError):
                self.observe()
        self.assertEqual(len(self.requests), 7)

    def test_answers_and_wrong_certificates_are_never_asked_twice(self):
        """Redirects, refusals, a foreign certificate and TLS errors. Another network, program or height: see above."""
        for status in (301, 302, 403, 404):
            self.status = status
            with self.subTest(status), self.assertRaisesRegex(ValueError, "HTTP status"):
                self.observe()
        self.status = 200
        for error in (ssl.SSLCertVerificationError(), ssl.SSLError("wrong version number")):
            self.bodies["443", public.STATUS] = error
            with self.subTest(error=error), self.assertRaises(type(error)):
                self.observe()
        self.assertEqual(len(self.requests), 6)
        self.assertEqual(self.pauses, [])
        for conn in self.connections:
            conn.close.assert_called_once()

    def test_a_request_without_an_answer_is_repeated(self):
        failures = (TimeoutError(), ConnectionRefusedError(), http.client.RemoteDisconnected(), ssl.SSLEOFError(),
                    socket.gaierror(), OSError(101, "Network is unreachable"), http.client.IncompleteRead(b"{"))
        before = self.observe()
        for key in (("443", public.STATUS), ("9444", public.PUZZLE)):
            with self.subTest(key):
                self.requests.clear()
                self.pauses.clear()
                self.first[key] = list(failures)
                self.assertEqual(public.recheck(self.sample, self.routes, before), before)
                self.assertEqual(self.requests.count(key), len(failures) + 1)
                self.assertEqual(len(self.requests), len(failures) + 10)
                self.assertEqual(self.pauses, [public.PAUSE] * len(failures))
        for conn in self.connections:
            conn.close.assert_called_once()

    def test_busy_slow_and_broken_answers_are_repeated(self):
        before = self.observe()
        for name, busy, usual in (*(("status", status, 200) for status in (429, 500, 502, 503, 504)), ("remaining", 1, 0)):
            with self.subTest(name, busy=busy), patch.object(
                    public.time, "sleep", side_effect=lambda _: setattr(self, name, usual)) as pause:
                setattr(self, name, busy)
                self.assertEqual(self.observe(), before)
                pause.assert_called_once()
        waits = iter([public.TIMEOUT])

        def slow(*args, **kw):
            self.now += next(waits, 1)
            return self.connect(*args, **kw)
        self.transport.side_effect = slow
        self.assertEqual(self.observe(), before)
        self.assertEqual(self.pauses, [public.PAUSE])

    def test_what_a_repeated_request_finds_counts_at_once(self):
        """Not a weaker check: after a lost connection, a wrong network, program or height still refuses at once."""
        status, puzzle = self.bodies["443", public.STATUS], self.bodies["443", public.PUZZLE]
        for path, wrong, reason in ((public.STATUS, {**status, "build": {**status["build"], "git_commit_sha": "a" * 40}}, "build"),
                                    (public.STATUS, {**status, "blocks": 21}, "regressed"),
                                    (public.PUZZLE, {**puzzle, "network_id": c.NETWORKS["catalog8"]}, "network")):
            self.requests.clear()
            self.first = {("443", path): [ConnectionResetError(), wrong]}
            with self.subTest(reason), self.assertRaisesRegex(ValueError, reason):
                self.observe()
            self.assertEqual(self.requests.count(("443", path)), 2)

    def test_repeats_end_two_minutes_after_the_observation_began(self):
        """Also when one server after the other stays silent, each for less than that."""
        def no_answer():
            self.now += public.TIMEOUT
            raise TimeoutError
        for silent in ({443: 1000}, {443: 60, 9442: 30, 9444: 1000}):
            start, since = self.now, {}

            def connect(host, port, **kw):
                conn = self.connect(host, port, **kw)
                if self.now - since.setdefault(port, self.now) < silent.get(port, 0):
                    conn.getresponse.side_effect = no_answer
                return conn
            self.transport.side_effect = connect
            with self.subTest(silent), self.assertRaises(TimeoutError):
                self.observe()
            self.assertEqual(max(since), max(silent))
            self.assertTrue(120 - public.PAUSE - public.TIMEOUT < self.now - start <= 120, self.now - start)


if __name__ == "__main__":
    unittest.main()
