"""Local-only transport checks. Cryptographic verification stays in Sumeragi."""

import asyncio
import os
from pathlib import Path
import shutil
import ssl
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import AsyncMock

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "scripts"))
import sumeragi_pq_relay as relay


NETWORK = "ab" * 32


def put(directory, name, data):
    path = directory / name
    path.write_bytes(data)
    path.chmod(0o600)
    return path


class Relay(unittest.IsolatedAsyncioTestCase):
    def setUp(self):
        temp = self.enterContext(tempfile.TemporaryDirectory())
        self.root = Path(temp).resolve()
        self.local = self.root / "export/archive"
        self.remote = self.root / "peer/archive"
        self.replica = self.root / "replicas/0"
        for path in [self.local, self.remote, self.replica]:
            path.mkdir(parents=True, mode=0o700)
        self.archive = self.enterContext(relay.directory(self.local))
        self.target = self.enterContext(relay.directory(self.replica, replica=True))
        self.peer = self.enterContext(relay.directory(self.remote))

    async def serve(self):
        server = await self.enterAsyncContext(await relay.listen(self.peer, NETWORK, 0))
        return relay.Origin(f"http://127.0.0.1:{server.sockets[0].getsockname()[1]}", NETWORK)

    def test_taira_transport_starts_at_the_first_execution_vote(self):
        self.assertEqual(relay.first_vote(NETWORK, None), 2)
        self.assertEqual(relay.first_vote(relay.TAIRA_NETWORK, None), 2)
        self.assertEqual(relay.first_vote(relay.TAIRA_NETWORK, 127), 128)
        for network, cut in [(NETWORK, 127), (relay.TAIRA_NETWORK, 1),
                             (relay.TAIRA_NETWORK, relay.MAX_HEIGHT - 2)]:
            with self.subTest(network=network, cut=cut), self.assertRaises(ValueError):
                relay.first_vote(network, cut)

    def test_paths_and_source_selection(self):
        for source in ["http://example.org", "http://localhost:10", "https://node/path",
                       "http://127.0.0.1:123/?a", "https://node#fragment", "https://u@node",
                       "http://127.1:5", "https://node:0", "https://node:65536"]:
            with self.subTest(source=source), self.assertRaises(ValueError):
                relay.Origin(source, NETWORK)
        for network in [NETWORK.upper(), "aa" * 32, "../" + NETWORK, NETWORK + "\n"]:
            with self.assertRaises(ValueError):
                relay.prefix(network)
        link = self.root / "archive"
        link.symlink_to(self.local)
        with self.assertRaises(ValueError), relay.directory(link):
            self.fail("linked root")
        with self.assertRaises(ValueError), relay.directory(self.local, replica=True):
            self.fail("local archive is never writable by the follower")
        with self.assertRaises(BlockingIOError), relay.directory(self.replica, replica=True):
            self.fail("two writers")
        self.local.chmod(0o755)
        with self.assertRaises(ValueError), relay.directory(self.local):
            self.fail("loose permissions")

    def test_bounded_atomic_candidates_refuse_links_and_share_no_inodes(self):
        name = relay.vote(2)
        for bad in [b"", bytes(4097)]:
            with self.assertRaises(ValueError):
                relay.stage(self.target, 2, bad)
        self.assertTrue(relay.stage(self.target, 2, b"corrupt"))
        self.assertFalse(relay.stage(self.target, 2, b"corrupt"))
        with (self.replica / name).open("rb") as reader:
            self.assertTrue(relay.stage(self.target, 2, b"repaired"))
            self.assertEqual(reader.read(), b"corrupt")
        self.assertEqual(relay.read_vote(self.target, 2), b"repaired")
        self.assertEqual(list(self.replica.iterdir()), [self.replica / name])
        os.link(self.replica / name, self.root / "other")
        with self.assertRaises(ValueError):
            relay.stage(self.target, 2, b"changed")
        self.assertEqual((self.root / "other").read_bytes(), b"repaired")
        (self.replica / relay.vote(3)).symlink_to(self.root / "other")
        with self.assertRaises(ValueError):
            relay.stage(self.target, 3, b"changed")

    async def test_only_exact_vote_route_is_public(self):
        origin = await self.serve()
        body = bytes(range(256)) * 16
        put(self.remote, relay.vote(2), body)
        put(self.remote, "enrollment.norito", b"never serve")
        self.assertEqual(await origin.fetch(2), body)
        (self.remote / relay.vote(3)).symlink_to(self.remote / "enrollment.norito")
        put(self.remote, relay.vote(4), bytes(4097))
        for height in (3, 4, 5):
            with self.assertRaises(ValueError):
                await origin.fetch(height)
        route = relay.prefix(NETWORK)
        for path in (route + b"02.norito", route + b"2.norito?x", b"/enrollment.norito",
                     route + b"../enrollment.norito", relay.prefix("cd" * 32) + b"2.norito"):
            reader, writer = await asyncio.open_connection(origin.host, origin.port)
            writer.write(b"GET " + path + b" HTTP/1.1\r\nHost: " + origin.authority + b"\r\n\r\n")
            self.assertTrue((await reader.read()).startswith(b"HTTP/1.1 404"))
            writer.close()

    @unittest.skipUnless(shutil.which("openssl"), "local TLS fixture requires openssl")
    async def test_gateway_requires_a_trusted_matching_certificate(self):
        # A disposable local CA is added only to this test's follower.
        # No changes to the system trust store or the deployed TLS policy.
        key = self.root / "server.key"
        cert = self.root / "server.pem"
        subprocess.run([
            shutil.which("openssl"), "req", "-x509", "-nodes", "-newkey", "ec",
            "-pkeyopt", "ec_paramgen_curve:prime256v1", "-days", "1",
            "-subj", "/CN=localhost", "-addext", "subjectAltName=DNS:localhost",
            "-keyout", str(key), "-out", str(cert),
        ], check=True, capture_output=True, timeout=30)
        context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        context.load_cert_chain(cert, key)
        backend = await self.serve()
        put(self.remote, relay.vote(2), b"original")
        forwarded = []

        async def proxy(reader, writer):
            try:
                line, fields = await relay.headers(reader)
                forwarded.append((line, fields[b"host"]))
                upstream, transport = await asyncio.open_connection(backend.host, backend.port)
                try:
                    transport.write(line + b"\r\nHost: " + backend.authority + b"\r\n\r\n")
                    await transport.drain()
                    writer.write(await upstream.read())
                    await writer.drain()
                finally:
                    transport.close()
            finally:
                writer.close()

        async with await asyncio.start_server(proxy, "127.0.0.1", 0, ssl=context) as gateway:
            port = gateway.sockets[0].getsockname()[1]
            peer = relay.Origin(f"https://localhost:{port}", NETWORK)
            wrong = relay.Origin(f"https://127.0.0.1:{port}", NETWORK)
            wrong.context.load_verify_locations(cafile=cert)
            # IsolatedAsyncioTestCase enables asyncio debugging. Failed
            # handshakes also report a reset on the server in that mode.
            loop = asyncio.get_running_loop()
            debug = loop.get_debug()
            loop.set_debug(False)
            try:
                for source in [peer, wrong]:
                    with self.assertRaises(ssl.SSLCertVerificationError):
                        await source.fetch(2)
                self.assertFalse(forwarded)
                peer.context.load_verify_locations(cafile=cert)
                self.assertEqual(await peer.fetch(2), b"original")
            finally:
                loop.set_debug(debug)
            self.assertEqual(forwarded, [
                (b"GET " + relay.prefix(NETWORK) + b"2.norito HTTP/1.1", peer.authority)
            ])

    async def test_ambiguous_redirected_and_incomplete_replies(self):
        base = b"HTTP/1.1 200 OK\r\nContent-Type: application/x-norito\r\n"
        for raw in [b"HTTP/1.1 302 Found\r\nLocation: /other\r\n", base,
                    base + b"Content-Length: 4097\r\n", base + b"Content-Length: 1\r\nContent-Length: 2\r\n",
                    base + b"Transfer-Encoding: chunked\r\nContent-Length: 1\r\n",
                    base + b"Content-Encoding: gzip\r\nContent-Length: 1\r\n",
                    base + b"Content-Length: 3\r\n", base + b"X: " + b"x" * 8193 + b"\r\n"]:
            async def reply(reader, writer):
                await reader.readuntil(b"\r\n\r\n")
                writer.write(raw + b"\r\nx")
                writer.close()

            async with await asyncio.start_server(reply, "127.0.0.1", 0) as server:
                origin = relay.Origin(f"http://127.0.0.1:{server.sockets[0].getsockname()[1]}", NETWORK)
                with self.assertRaises((ValueError, asyncio.IncompleteReadError, asyncio.LimitOverrunError)):
                    await origin.fetch(2)

    async def test_observer_without_signing_duty_fetches_only_the_next_slot(self):
        put(self.remote, relay.vote(2), b"first")
        put(self.remote, relay.vote(3), b"second")
        origin = await self.serve()
        async with asyncio.timeout(30), asyncio.TaskGroup() as tasks:
            tasks.create_task(relay.follow(self.archive, self.target, origin, 2, 3))
            while relay.read_vote(self.target, 2) != b"first":
                await asyncio.sleep(0.05)
            await asyncio.sleep(0.4)
            self.assertIsNone(relay.read_vote(self.target, 3))
            put(self.local, "decision-00000000000000000002.norito", b"local")
            while relay.read_vote(self.target, 3) != b"second":
                await asyncio.sleep(0.05)
            put(self.local, "decision-00000000000000000003.norito", b"local")
        self.assertIsNone(relay.read_vote(self.archive, 2))
        self.assertIsNone(relay.read_vote(self.archive, 3))

    async def test_quorum_only_seat_follows_three_heights_and_restarts_at_first_gap(self):
        def mark(height):
            put(self.local, f"quorum-{height:020}.norito", b"local quorum")

        origin = AsyncMock(spec=relay.Origin)
        origin.fetch.side_effect = lambda h: str(h).encode()
        async with asyncio.timeout(10), asyncio.TaskGroup() as tasks:
            tasks.create_task(relay.follow(self.archive, self.target, origin, through=4))
            for height in (2, 3, 4):
                while relay.read_vote(self.target, height) != str(height).encode():
                    await asyncio.sleep(0.01)
                self.assertIsNone(relay.read_vote(self.target, height + 1))
                mark(height)

        # Fresh follower, no in-memory cursor. A later local quorum cannot
        # cover a gap. Height five completes while its fetch is in flight.
        mark(6)

        def finish(height):
            self.assertEqual(height, 5)
            mark(height)
            return b"late"

        restarted = AsyncMock(spec=relay.Origin)
        restarted.fetch.side_effect = finish
        async with asyncio.timeout(5):
            await relay.follow(self.archive, self.target, restarted, through=6)
        restarted.fetch.assert_awaited_once_with(5)
        self.assertIsNone(relay.read_vote(self.target, 5))
        self.assertFalse(list(self.local.glob("decision-*")))

    async def test_unsafe_local_cursors_are_refused_even_with_another_marker(self):
        quorum = "quorum-00000000000000000002.norito"
        decision = "decision-00000000000000000002.norito"
        put(self.local, decision, b"local")
        origin = AsyncMock(spec=relay.Origin)
        for data in (b"", bytes(relay.MAX_QUORUM + 1)):
            put(self.local, quorum, data)
            with self.assertRaisesRegex(ValueError, "unsafe public file"):
                await relay.follow(self.archive, self.target, origin, through=2)
        put(self.local, quorum, b"local")
        (self.local / decision).unlink()
        (self.local / decision).symlink_to(self.local / quorum)
        with self.assertRaisesRegex(ValueError, "unsafe public file"):
            await relay.follow(self.archive, self.target, origin, through=2)
        origin.fetch.assert_not_awaited()

    async def test_follows_local_progress_and_replaces_invalid_peer_input(self):
        # A local decision from before restart is sufficient to skip the old URL.
        put(self.local, "decision-00000000000000000002.norito", b"local")
        put(self.local, relay.vote(3), b"local vote")
        put(self.remote, relay.vote(3), b"unverified")
        put(self.remote, relay.vote(4), b"premature")
        origin = await self.serve()
        async with asyncio.timeout(20), asyncio.TaskGroup() as tasks:
            tasks.create_task(relay.follow(self.archive, self.target, origin, 2, 4))
            while relay.read_vote(self.target, 3) != b"unverified":
                await asyncio.sleep(0.05)
            put(self.remote, relay.vote(3), b"replacement")
            while relay.read_vote(self.target, 3) != b"replacement":
                await asyncio.sleep(0.05)
            self.assertIsNone(relay.read_vote(self.target, 4))
            put(self.local, "decision-00000000000000000003.norito", b"local")
            put(self.local, "decision-00000000000000000004.norito", b"local")
        self.assertEqual(list(self.replica.iterdir()), [self.replica / relay.vote(3)])


if __name__ == "__main__":
    unittest.main()
