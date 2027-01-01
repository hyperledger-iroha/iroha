"""Connect WebSocket role-token transport regressions."""

from __future__ import annotations

import base64
import functools
import http.server
import socket
import threading
from contextlib import contextmanager
from types import SimpleNamespace
from typing import Iterator
from urllib.parse import parse_qs, urlparse

import pytest

from iroha_python.connect_transport import open_websocket, prepare_connect_websocket_request


def _canonical(value: int) -> str:
    return base64.urlsafe_b64encode(bytes([value]) * 32).rstrip(b"=").decode("ascii")


def test_connect_websocket_keeps_role_token_out_of_url_and_fallback_headers() -> None:
    sid = _canonical(0x41)
    token = _canonical(0x51)

    target, headers, protocols = prepare_connect_websocket_request(
        "https://torii.example:8443/base",
        sid,
        "app",
        token,
        headers={"X-Trace-Id": "trace-1"},
    )

    parsed = urlparse(target)
    assert parsed.scheme == "wss"
    assert parsed.netloc == "torii.example:8443"
    assert parsed.path == "/v1/connect/ws"
    assert parse_qs(parsed.query, strict_parsing=True) == {
        "sid": [sid],
        "role": ["app"],
    }
    assert token not in target
    assert headers == [
        "X-Trace-Id: trace-1",
        f"Authorization: Bearer {token}",
    ]
    assert protocols is None


@pytest.mark.parametrize(
    "headers",
    [
        {"Authorization": "Bearer substituted"},
        {"X-API-Token": "retired"},
        {"X-Iroha-Operator-Signature": "precomputed"},
        {"X-Iroha-Signature": "account-domain"},
    ],
)
def test_connect_websocket_rejects_fallback_auth_headers(headers: dict[str, str]) -> None:
    with pytest.raises(ValueError, match="rejects fallback or precomputed auth"):
        prepare_connect_websocket_request(
            "https://torii.example",
            _canonical(0x41),
            "wallet",
            _canonical(0x52),
            headers=headers,
        )


def test_connect_websocket_rejects_noncanonical_identity_and_token_protocol_substitution() -> None:
    sid = _canonical(0x41)
    token = _canonical(0x51)
    with pytest.raises(ValueError, match="role must be exactly"):
        prepare_connect_websocket_request(
            "https://torii.example",
            sid,
            "Wallet",
            token,
        )
    with pytest.raises(ValueError, match="padding|canonical base64url"):
        prepare_connect_websocket_request(
            "https://torii.example",
            sid + "=",
            "wallet",
            token,
        )
    with pytest.raises(ValueError, match="must not conflict"):
        prepare_connect_websocket_request(
            "https://torii.example",
            sid,
            "wallet",
            token,
            subprotocols=[f"iroha-connect.token.v1.{_canonical(0x53)}"],
        )


@contextmanager
def _http_server(status: int, location: str | None) -> Iterator[tuple[int, list[dict[str, str]]]]:
    """Answer every GET with one status and record the received headers."""

    seen: list[dict[str, str]] = []

    class Handler(http.server.BaseHTTPRequestHandler):
        def do_GET(self) -> None:
            seen.append({name.lower(): value for name, value in self.headers.items()})
            self.send_response(status)
            if location is not None:
                self.send_header("Location", location)
            self.send_header("Content-Length", "0")
            self.end_headers()

        def log_message(self, *_args: object) -> None:
            return

    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    try:
        yield server.server_port, seen
    finally:
        server.shutdown()
        server.server_close()
        thread.join()


def test_redirected_websocket_handshake_never_reaches_the_new_host() -> None:
    websocket = pytest.importorskip("websocket")
    with _http_server(404, None) as (target_port, target_seen):
        location = f"ws://127.0.0.1:{target_port}/steal"
        # websocket-client 1.6 refuses a 307 itself and reports a 302 as a connected socket.
        with _http_server(302, location) as (origin_port, origin_seen):
            with pytest.raises(ConnectionError, match="HTTP status 302"):
                open_websocket(
                    functools.partial(websocket.create_connection, http_no_proxy=["*"]),
                    f"ws://127.0.0.1:{origin_port}/v1/connect/ws",
                    timeout=10,
                    header=["Authorization: Bearer role-token"],
                    subprotocols=None,
                )
        assert origin_seen[0]["authorization"] == "Bearer role-token"
        assert target_seen == []


def test_open_websocket_returns_only_an_upgraded_connection() -> None:
    class Connection:
        def __init__(self, status: int) -> None:
            self.status = status
            self.stopped = False

        def getstatus(self) -> int:
            return self.status

        def shutdown(self) -> None:
            self.stopped = True

    accepted = Connection(101)
    calls: list[dict[str, object]] = []

    def connect(url: str, **options: object) -> Connection:
        calls.append({"url": url, **options})
        return accepted

    assert open_websocket(connect, "wss://torii.example/ws", timeout=3) is accepted
    assert calls == [{"url": "wss://torii.example/ws", "redirect_limit": 0, "timeout": 3}]
    assert not accepted.stopped

    refused = Connection(302)
    with pytest.raises(ConnectionError, match="HTTP status 302"):
        open_websocket(lambda _url, **_options: refused, "wss://torii.example/ws")
    assert refused.stopped


def test_a_local_websocket_does_not_use_the_proxy_of_the_environment(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    websocket = pytest.importorskip("websocket")
    # Some versions exempt 127.0.0.1 themselves, so the node has a private address here.
    resolve = socket.getaddrinfo

    def getaddrinfo(host: str, *args: object, **options: object) -> object:
        return resolve("127.0.0.1" if host == "192.168.1.20" else host, *args, **options)

    monkeypatch.setattr(socket, "getaddrinfo", getaddrinfo)
    with _http_server(404, None) as (proxy_port, _), _http_server(404, None) as (port, seen):
        for name in ("no_proxy", "NO_PROXY"):
            monkeypatch.delenv(name, raising=False)
        for name in ("http_proxy", "HTTP_PROXY"):
            monkeypatch.setenv(name, f"http://127.0.0.1:{proxy_port}")
        # The client reports the 404 in one of two ways, depending on its version.
        with pytest.raises(
            (ConnectionError, websocket.WebSocketBadStatusException), match="404"
        ):
            open_websocket(
                websocket.create_connection,
                f"ws://192.168.1.20:{port}/v1/connect/ws",
                timeout=10,
                header=["Authorization: Bearer role-token"],
                subprotocols=None,
            )
    assert [headers["authorization"] for headers in seen] == ["Bearer role-token"]


@pytest.mark.parametrize("url", ["ws://torii.example/ws", "wss://127.0.0.1/ws"])
def test_other_websockets_keep_the_proxy_of_the_environment(url: str) -> None:
    opened: list[dict[str, object]] = []

    def create_connection(_url: str, **options: object) -> SimpleNamespace:
        opened.append(options)
        return SimpleNamespace(getstatus=lambda: 101)

    open_websocket(create_connection, url, timeout=1)
    assert opened == [{"redirect_limit": 0, "timeout": 1}]
