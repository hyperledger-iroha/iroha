"""Credentials leave the Python clients over TLS, or over HTTP to an admitted local node only."""

from __future__ import annotations

from typing import Any, List

import pytest
import requests
from attachment_canonical_auth_test import ACCOUNT_ID, NETWORK_ID
from iroha_torii_client import ToriiCanonicalRequestAuth, ToriiClient
from iroha_torii_client.canonical_transport import CanonicalRequestHeaderPlan
from iroha_torii_client.transport_security import (
    is_local_development_host,
    require_credential_transport,
)

LOCAL_HOSTS = ("localhost", "node.localhost", "127.0.0.1", "127.9.8.7", "10.1.2.3", "172.16.0.1",
               "172.31.255.254", "192.168.1.20", "[::1]")
REMOTE_HOSTS = ("torii.example", "localhost.example", "notlocalhost", "127.0.0.1.example",
                "172.32.0.1", "192.169.0.1", "169.254.1.1", "0.0.0.0", "8.8.8.8", "[fe80::1]",
                "2130706433")


class RecordingSession(requests.Session):
    """Answer every request with an empty JSON object and record what would be sent."""

    def __init__(self) -> None:
        super().__init__()
        self.trust_env = False
        self.sent: List[Any] = []

    def _answer(self, record: Any) -> requests.Response:
        self.sent.append(record)
        response = requests.Response()
        response.status_code = 200
        response._content = b"{}"
        return response

    def request(self, method: str, url: str, **_kwargs: Any) -> requests.Response:
        return self._answer((method, url))

    def send(self, request: requests.PreparedRequest, **_kwargs: Any) -> requests.Response:
        return self._answer((request.method, request.url))


def _signed_headers(signed: List[bytes]) -> CanonicalRequestHeaderPlan:
    def sign(message: bytes) -> bytes:
        signed.append(message)
        return b"\x5a" * 64

    return CanonicalRequestHeaderPlan(
        {},
        ToriiCanonicalRequestAuth(
            network_id=NETWORK_ID, account_id=ACCOUNT_ID, signer=sign, public_key=bytes(32)
        ),
    )


def _send(client: ToriiClient, kind: str, session: RecordingSession, signed: List[bytes]) -> None:
    headers: Any = None
    data = None
    if kind == "signed":
        headers = _signed_headers(signed)
    elif kind == "session_header":
        session.headers["X-API-Token"] = "secret"
    elif kind == "session_auth":
        session.auth = ("user", "secret")
    elif kind == "private_key":
        data = b'{"authority":"alice","private_key":"secret"}'
    else:
        headers = {kind: "secret"}
    client._request("POST", "/v1/probe", headers=headers, data=data, allow_retry=False)


KINDS = ("signed", "session_header", "session_auth", "private_key", "Authorization", "x-api-token",
         "X-Iroha-Onboarding-Token", "X-Iroha-Signature", "X-Iroha-Operator-Signature")


@pytest.mark.parametrize("kind", KINDS)
@pytest.mark.parametrize(
    "base_url,options",
    [
        ("http://torii.example", {}),
        ("http://127.0.0.1:8080", {}),
        ("http://torii.example", {"allow_local_http": True}),
    ],
)
def test_credentials_are_refused_over_http_before_signing_or_sending(
    base_url: str, options: dict[str, bool], kind: str
) -> None:
    session = RecordingSession()
    signed: List[bytes] = []
    client = ToriiClient(base_url, session=session, **options)

    with pytest.raises(ValueError, match="refuses to send credentials over http") as error:
        _send(client, kind, session, signed)

    assert "secret" not in str(error.value)
    assert session.sent == []
    assert signed == []


@pytest.mark.parametrize("kind", KINDS)
@pytest.mark.parametrize(
    "base_url,options",
    [("https://torii.example", {}), ("http://127.0.0.1:8080", {"allow_local_http": True})],
)
def test_credentials_are_sent_over_https_or_to_an_admitted_local_node(
    base_url: str, options: dict[str, bool], kind: str
) -> None:
    session = RecordingSession()
    _send(ToriiClient(base_url, session=session, **options), kind, session, [])
    assert session.sent == [("POST", f"{base_url}/v1/probe")]


def test_anonymous_http_requests_need_no_option() -> None:
    session = RecordingSession()
    session.cookies.set("route", "a")
    client = ToriiClient("http://torii.example", session=session)
    client._request("GET", "/v1/probe", headers={"Accept": "application/json"})
    client._request("POST", "/v1/probe", data=b'{"filter":"all"}')
    assert [url for _method, url in session.sent] == ["http://torii.example/v1/probe"] * 2


def test_netrc_credentials_are_refused_over_http(
    monkeypatch: pytest.MonkeyPatch, tmp_path: Any
) -> None:
    netrc = tmp_path / "netrc"
    netrc.write_text("machine torii.example login user password secret\n", encoding="utf-8")
    monkeypatch.setenv("NETRC", str(netrc))
    session = RecordingSession()
    session.trust_env = True

    with pytest.raises(ValueError, match="refuses to send credentials"):
        ToriiClient("http://torii.example", session=session)._request("GET", "/v1/probe")
    assert session.sent == []

    ToriiClient("http://other.example", session=session)._request("GET", "/v1/probe")
    assert len(session.sent) == 1


def test_credentials_in_the_base_url_are_refused_over_http() -> None:
    session = RecordingSession()
    with pytest.raises(ValueError, match="refuses to send credentials over http") as error:
        ToriiClient("http://user:secret@torii.example", session=session)._request(
            "GET", "/v1/probe"
        )
    assert "secret" not in str(error.value)
    assert session.sent == []

    ToriiClient("https://user:secret@torii.example", session=session)._request("GET", "/v1/probe")
    assert len(session.sent) == 1


@pytest.mark.parametrize("source", ["session", "environment"])
@pytest.mark.parametrize(
    "proxy,admitted",
    [
        ("http://proxy.example:3128", False),
        ("proxy.example:3128", False),
        ("http://127.0.0.1:3128", True),
        ("127.0.0.1:3128", True),
    ],
)
def test_credentials_for_a_local_node_never_pass_a_remote_proxy(
    monkeypatch: pytest.MonkeyPatch, source: str, proxy: str, admitted: bool
) -> None:
    session = RecordingSession()
    monkeypatch.setattr(
        requests.utils, "get_environ_proxies", lambda _url, **_kwargs: {"http": proxy}
    )
    if source == "session":
        session.proxies["http"] = proxy
    else:
        session.trust_env = True
        monkeypatch.setattr(requests.utils, "get_netrc_auth", lambda _url, **_kwargs: None)
    client = ToriiClient("http://127.0.0.1:8080", session=session, allow_local_http=True)

    client._request("GET", "/v1/probe")
    assert len(session.sent) == 1, "an anonymous request may use any proxy"
    if admitted:
        client._request("GET", "/v1/probe", headers={"Authorization": "secret"})
        assert len(session.sent) == 2
    else:
        with pytest.raises(ValueError, match="proxy on another machine"):
            client._request("GET", "/v1/probe", headers={"Authorization": "secret"})
        assert len(session.sent) == 1


@pytest.mark.parametrize("host", LOCAL_HOSTS)
@pytest.mark.parametrize("scheme", ["http", "ws"])
def test_the_option_admits_each_local_host_class(scheme: str, host: str) -> None:
    url = f"{scheme}://{host}:8080/v1/probe"
    require_credential_transport(url, "probe", allow_local_http=True)
    with pytest.raises(ValueError, match="refuses to send credentials"):
        require_credential_transport(url, "probe", allow_local_http=False)


@pytest.mark.parametrize("host", REMOTE_HOSTS)
def test_the_option_never_admits_another_host(host: str) -> None:
    with pytest.raises(ValueError, match="refuses to send credentials"):
        require_credential_transport(f"http://{host}/v1/probe", "probe", allow_local_http=True)


@pytest.mark.parametrize(
    "url",
    [
        "http://attacker.example\\@127.0.0.1/",
        "http://127.0.0.1@attacker.example/",
        "ftp://127.0.0.1/",
        "//127.0.0.1/",
    ],
)
def test_the_option_does_not_admit_a_disguised_target(url: str) -> None:
    with pytest.raises(ValueError, match="refuses to send credentials"):
        require_credential_transport(url, "probe", allow_local_http=True)


@pytest.mark.parametrize("host", [None, "", "::ffff:127.0.0.1", "::1%lo0"])
def test_unlisted_host_spellings_are_not_local(host: Any) -> None:
    assert is_local_development_host(host) is False


@pytest.mark.parametrize("value", [1, "true", None])
def test_the_option_must_be_a_boolean(value: Any) -> None:
    with pytest.raises(TypeError, match="allow_local_http must be a boolean"):
        ToriiClient("http://127.0.0.1:8080", session=RecordingSession(), allow_local_http=value)
