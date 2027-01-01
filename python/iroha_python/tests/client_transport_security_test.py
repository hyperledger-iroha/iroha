"""Every entry point of the Python SDK keeps credentials off cleartext transports."""

from __future__ import annotations

import base64
import logging
import time
from types import SimpleNamespace
from typing import Any

import pytest
import requests

import iroha_python.client as client_module
import iroha_python.nexus_app as nexus_app_module
from iroha_python import ToriiClient, create_torii_client
from iroha_python.connect_transport import prepare_connect_websocket_request
from iroha_python.norito_rpc import NoritoRpcClient, NoritoRpcConfig

LOCAL = "http://127.0.0.1:8080"
REMOTE = "http://torii.example"
REFUSED = "refuses to send credentials over"
SID = base64.urlsafe_b64encode(b"\x41" * 32).rstrip(b"=").decode("ascii")
TOKEN = base64.urlsafe_b64encode(b"\x51" * 32).rstrip(b"=").decode("ascii")

# Base URL and options of each client that must keep its credentials back.
CLEARTEXT = [
    pytest.param(REMOTE, {}, id="remote"),
    pytest.param(LOCAL, {}, id="local-without-option"),
    pytest.param(REMOTE, {"allow_local_http": True}, id="remote-with-option"),
]


class RecordingSession(requests.Session):
    """Answer every request with an empty JSON object and record it."""

    def __init__(self) -> None:
        super().__init__()
        self.trust_env = False
        self.sent: list[tuple[str, dict[str, str]]] = []

    def request(self, method: str, url: str, **kwargs: Any) -> requests.Response:
        self.sent.append((url, dict(kwargs.get("headers") or {})))
        response = requests.Response()
        response.status_code = 200
        response._content = b"{}"
        response.url = url
        return response


@pytest.mark.parametrize("base_url,options", CLEARTEXT)
@pytest.mark.parametrize("credential", ["auth_token", "api_token"])
def test_constructors_refuse_tokens_for_a_cleartext_base_url(
    credential: str, base_url: str, options: dict[str, bool]
) -> None:
    tokens = {credential: "secret"}
    with pytest.raises(ValueError, match=REFUSED):
        ToriiClient(base_url, session=RecordingSession(), **tokens, **options)
    with pytest.raises(ValueError, match=REFUSED):
        create_torii_client(base_url, session=RecordingSession(), **tokens, **options)
    with pytest.raises(ValueError, match=REFUSED):
        NoritoRpcClient(
            NoritoRpcConfig(base_url, **tokens, **options), session=RecordingSession()
        )


@pytest.mark.parametrize("base_url,options", CLEARTEXT)
@pytest.mark.parametrize("setter", ["set_auth_token", "set_api_token"])
def test_tokens_set_later_are_refused_before_dispatch(
    setter: str, base_url: str, options: dict[str, bool]
) -> None:
    session = RecordingSession()
    client = ToriiClient(base_url, session=session, **options)
    client._request("GET", "/v1/probe")
    assert [url for url, _headers in session.sent] == [f"{base_url}/v1/probe"]

    getattr(client, setter)("secret")
    with pytest.raises(ValueError, match=REFUSED):
        client._request("GET", "/v1/probe")
    with pytest.raises(ValueError, match=REFUSED):
        client._request("GET", "/v1/probe", stream=True)
    assert len(session.sent) == 1


@pytest.mark.parametrize("base_url,options", CLEARTEXT)
def test_private_keys_in_json_bodies_are_refused_before_dispatch(
    base_url: str, options: dict[str, bool]
) -> None:
    session = RecordingSession()
    client = ToriiClient(base_url, session=session, **options)
    with pytest.raises(ValueError, match=REFUSED):
        client._request("POST", "/v1/probe", json_body={"private_key": "secret"})
    assert session.sent == []


def test_a_bounded_request_with_a_token_is_refused_before_a_worker_starts(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    from iroha_python import requests_deadline

    def no_worker(*_args: Any, **_kwargs: Any) -> Any:
        raise AssertionError("a refused request must not start a worker")

    monkeypatch.setattr(requests_deadline, "_exchange", no_worker)
    # The bounded path refuses custom log handlers, and pytest adds its own to the root logger.
    logger = logging.Logger("transport.security.tests")
    logger.propagate = False
    logger.addHandler(logging.NullHandler())
    client = ToriiClient(LOCAL, sorafs_alias_logger=logger)
    try:
        client.set_auth_token("secret")
        with pytest.raises(ValueError, match=REFUSED):
            client._request(
                "POST",
                "/v1/nexus/staking/prepare",
                headers={},
                data=b"request",
                stream=True,
                allow_retry=False,
                timeout=5,
                _operation_deadline_ns=time.monotonic_ns() + 5_000_000_000,
                _maximum_body_bytes=1024,
                _response_media_type="application/x-norito",
            )
    finally:
        client.close()


def test_the_option_sends_tokens_to_a_local_node() -> None:
    session = RecordingSession()
    client = create_torii_client(
        LOCAL, session=session, auth_token="bearer", api_token="api", allow_local_http=True
    )
    client._request("GET", "/v1/probe")
    ((url, headers),) = session.sent
    assert url == f"{LOCAL}/v1/probe"
    assert headers["Authorization"] == "Bearer bearer"
    assert headers["X-API-Token"] == "api"

    rpc_session = RecordingSession()
    NoritoRpcClient(
        NoritoRpcConfig(LOCAL, auth_token="bearer", allow_local_http=True), session=rpc_session
    )


@pytest.mark.parametrize(
    "base_url,options",
    [
        ("http://torii.example", {}),
        ("http://127.0.0.1:8080", {}),
        ("http://torii.example", {"allow_local_http": True}),
    ],
)
def test_connect_websocket_role_token_is_refused_over_ws(
    monkeypatch: pytest.MonkeyPatch, base_url: str, options: dict[str, bool]
) -> None:
    with pytest.raises(ValueError, match=REFUSED) as error:
        prepare_connect_websocket_request(base_url, SID, "app", TOKEN, **options)
    assert TOKEN not in str(error.value)

    opened: list[str] = []
    monkeypatch.setattr(
        client_module,
        "websocket",
        SimpleNamespace(create_connection=lambda url, **_kwargs: opened.append(url)),
    )
    client = ToriiClient(base_url, session=RecordingSession(), **options)
    with pytest.raises(ValueError, match=REFUSED):
        client.connect_websocket(SID, "app", TOKEN)
    assert opened == []


@pytest.mark.parametrize(
    "base_url,options,target",
    [
        ("https://torii.example", {}, "wss://torii.example/v1/connect/ws"),
        (LOCAL, {"allow_local_http": True}, "ws://127.0.0.1:8080/v1/connect/ws"),
    ],
)
def test_connect_websocket_opens_over_wss_or_to_an_admitted_local_node(
    monkeypatch: pytest.MonkeyPatch, base_url: str, options: dict[str, bool], target: str
) -> None:
    opened: list[tuple[str, Any]] = []

    def create_connection(url: str, **kwargs: Any) -> Any:
        opened.append((url, kwargs["header"]))
        return SimpleNamespace(getstatus=lambda: 101)

    monkeypatch.setattr(
        client_module, "websocket", SimpleNamespace(create_connection=create_connection)
    )
    ToriiClient(base_url, session=RecordingSession(), **options).connect_websocket(
        SID, "app", TOKEN
    )
    ((url, headers),) = opened
    assert url.split("?")[0] == target
    assert headers == [f"Authorization: Bearer {TOKEN}"]


@pytest.mark.parametrize("base_url,options", CLEARTEXT)
def test_orderbook_websocket_credentials_never_reach_a_factory_over_ws(
    base_url: str, options: dict[str, bool]
) -> None:
    opened: list[str] = []

    def factory(url: str, **_kwargs: Any) -> None:
        opened.append(url)

    client = ToriiClient(base_url, session=RecordingSession(), **options)
    client.connect_sorafs_orderbook_events_websocket(websocket_factory=factory)
    assert len(opened) == 1

    with pytest.raises(ValueError, match=REFUSED):
        client.connect_sorafs_orderbook_events_websocket(
            headers={"authorization": "Bearer secret"}, websocket_factory=factory
        )
    client.set_api_token("secret")
    with pytest.raises(ValueError, match=REFUSED):
        client.connect_sorafs_orderbook_events_websocket(websocket_factory=factory)
    assert len(opened) == 1


@pytest.mark.parametrize("allowed", [False, True])
def test_nexus_app_passes_the_option_to_its_client(
    monkeypatch: pytest.MonkeyPatch, allowed: bool
) -> None:
    created: list[tuple[str, dict[str, Any]]] = []
    monkeypatch.setattr(
        client_module, "ToriiClient", lambda url, **kwargs: created.append((url, kwargs))
    )
    config = SimpleNamespace(base_url=LOCAL, allow_local_http=allowed)
    nexus_app_module.NexusAppClient(config, transaction_codec=object())
    assert created == [(LOCAL, {"allow_local_http": allowed})]
    fields = nexus_app_module.NexusAppConfig.__dataclass_fields__
    assert fields["allow_local_http"].default is False
