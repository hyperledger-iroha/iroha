from __future__ import annotations

from typing import Any
from unittest.mock import Mock, call

import pytest
import requests
from iroha_torii_client.errors import ToriiUnavailableError

from iroha_python import ToriiClient

from .helpers import RecordingSession, StubResponse, signed_transaction_fixture

TRANSACTION_HASH = "ab" * 32
ABSENCE_CODE = "pipeline_transaction_status_not_found"
APPLIED_STATUS = {
    "hash": TRANSACTION_HASH,
    "status": {"kind": "Applied", "block_height": 2},
    "scope": "global",
    "resolved_from": "state",
}


def _absence(scope: str = "global") -> dict[str, Any]:
    return {
        "code": ABSENCE_CODE,
        "message": "Missing status.",
        "details": {ABSENCE_CODE: {"hash": TRANSACTION_HASH, "scope": scope}},
    }


class TimeoutRecordingSession(requests.Session):
    def __init__(self, response: StubResponse) -> None:
        super().__init__()
        self._response = response
        self.calls: list[dict[str, Any]] = []

    def request(self, method: str, url: str, **kwargs: Any) -> requests.Response:
        self.calls.append(
            {
                "method": method,
                "url": url,
                "timeout": kwargs.get("timeout"),
                "params": kwargs.get("params") or {},
            }
        )
        return self._response


@pytest.mark.parametrize("timeout", [True, False])
def test_transaction_submission_dispatches_once_under_post_retry_policy(
    monkeypatch: pytest.MonkeyPatch, timeout: bool
) -> None:
    session = requests.Session()
    request = Mock(
        side_effect=requests.ReadTimeout("lost response") if timeout else None,
        return_value=StubResponse(status_code=503),
    )
    monkeypatch.setattr(session, "request", request)
    client = ToriiClient(
        "https://torii.example",
        session=session,
        chain_discriminant=753,
        max_retries=2,
        retry_on_methods=["POST"],
        retry_on_status=[503],
        backoff_initial=0,
    )
    monkeypatch.setattr(client, "_ensure_data_model_validation", lambda: None)
    with pytest.raises(requests.ReadTimeout if timeout else ToriiUnavailableError):
        client.submit_transaction(signed_transaction_fixture()[0])

    request.assert_called_once()
    assert request.call_args.args == ("POST", "https://torii.example/v1/pipeline/transactions")
    assert request.call_args.kwargs["allow_redirects"] is False


def test_transaction_submission_rejects_retrying_adapter(monkeypatch: pytest.MonkeyPatch) -> None:
    session = RecordingSession(StubResponse(status_code=202))
    client = ToriiClient("https://torii.example", session=session, chain_discriminant=753)
    monkeypatch.setattr(client, "_ensure_data_model_validation", lambda: None)
    session.mount("https://", requests.adapters.HTTPAdapter(max_retries=1))
    with pytest.raises(ValueError, match="adapter retries"):
        client.submit_transaction(signed_transaction_fixture()[0])
    assert session.calls == []


@pytest.mark.parametrize("scope", ["global", "local"])
def test_get_transaction_status_returns_none_on_exact_scoped_404(scope: str) -> None:
    response = StubResponse(status_code=404, payload=_absence(scope))
    session = RecordingSession(response)
    client = ToriiClient("http://localhost:8080", session=session, chain_discriminant=753)

    result = client.get_transaction_status(TRANSACTION_HASH, scope=scope)

    assert result is None
    assert session.calls[0]["params"] == {"hash": TRANSACTION_HASH, "scope": scope}
    assert session.calls[0]["headers"]["Accept"] == "application/json"


def test_wait_for_transaction_status_continues_after_scoped_absence(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    session = requests.Session()
    responses = [StubResponse(404, _absence()), StubResponse(payload=APPLIED_STATUS)]
    monkeypatch.setattr(session, "request", Mock(side_effect=responses))
    client = ToriiClient("https://torii.example", session=session, chain_discriminant=753)
    observer = Mock()

    result = client.wait_for_transaction_status(
        TRANSACTION_HASH, interval=0, max_attempts=2, on_status=observer
    )

    assert result == APPLIED_STATUS
    assert observer.call_args_list == [call(None, None, 1), call("Applied", APPLIED_STATUS, 2)]


@pytest.mark.parametrize(("requested", "received"), [("global", "local"), ("local", "global")])
@pytest.mark.parametrize("status_code", [200, 404])
def test_get_transaction_status_rejects_mismatched_scope(
    requested: str, received: str, status_code: int
) -> None:
    payload = _absence(received) if status_code == 404 else {**APPLIED_STATUS, "scope": received}
    session = RecordingSession(StubResponse(status_code=status_code, payload=payload))
    client = ToriiClient("http://localhost:8080", session=session, chain_discriminant=753)

    with pytest.raises(ValueError, match="scope"):
        client.get_transaction_status(TRANSACTION_HASH, scope=requested)


@pytest.mark.parametrize(
    "payload",
    [
        None,
        {},
        {**_absence(), "code": "route_not_found"},
        {**_absence(), "message": None},
        {**_absence(), "unknown": True},
        {**_absence(), "details": None},
        {**_absence(), "details": {"hash": TRANSACTION_HASH, "scope": "global"}},
        {**_absence(), "details": {ABSENCE_CODE: {"hash": "cd" * 32, "scope": "global"}}},
        {**_absence(), "details": {ABSENCE_CODE: {"hash": TRANSACTION_HASH}}},
        {
            **_absence(),
            "details": {ABSENCE_CODE: {"hash": TRANSACTION_HASH, "scope": "global", "extra": 1}},
        },
    ],
)
def test_wait_for_transaction_status_rejects_unbound_404_before_observer(
    payload: dict[str, Any] | None,
) -> None:
    session = RecordingSession(StubResponse(status_code=404, payload=payload))
    client = ToriiClient("http://localhost:8080", session=session, chain_discriminant=753)
    observer = Mock()
    with pytest.raises(ValueError, match="transaction status absence"):
        client.wait_for_transaction_status(
            TRANSACTION_HASH, interval=0, max_attempts=2, on_status=observer
        )
    assert len(session.calls) == 1
    observer.assert_not_called()


@pytest.mark.parametrize("status_code", [200, 404])
@pytest.mark.parametrize(
    "content_type",
    [None, "text/html", "application/problem+json", "application/json, application/json"],
)
def test_get_transaction_status_rejects_invalid_media_type(
    status_code: int, content_type: str | None
) -> None:
    response = StubResponse(status_code, _absence() if status_code == 404 else APPLIED_STATUS)
    if content_type is None:
        del response.headers["Content-Type"]
    else:
        response.headers["Content-Type"] = content_type
    session = RecordingSession(response)
    client = ToriiClient("http://localhost:8080", session=session, chain_discriminant=753)
    with pytest.raises(RuntimeError, match="Content-Type application/json"):
        client.get_transaction_status(TRANSACTION_HASH)


@pytest.mark.parametrize(("status_code", "limit"), [(200, 65536), (404, 4096)])
@pytest.mark.parametrize("extra_byte", [False, True])
def test_get_transaction_status_bounds_streamed_response(
    monkeypatch: pytest.MonkeyPatch, status_code: int, limit: int, extra_byte: bool
) -> None:
    response = StubResponse(status_code, _absence() if status_code == 404 else APPLIED_STATUS)
    body = response.content.ljust(limit, b" ")
    chunks = (body, b" ") if extra_byte else (body,)
    monkeypatch.setattr(response, "iter_content", Mock(return_value=iter(chunks)))
    close = Mock()
    monkeypatch.setattr(response, "close", close)
    session = requests.Session()
    request = Mock(return_value=response)
    monkeypatch.setattr(session, "request", request)
    client = ToriiClient("http://localhost:8080", session=session, chain_discriminant=753)
    if extra_byte:
        with pytest.raises(RuntimeError, match=f"{limit}-byte"):
            client.get_transaction_status(TRANSACTION_HASH)
    else:
        expected = None if status_code == 404 else APPLIED_STATUS
        assert client.get_transaction_status(TRANSACTION_HASH) == expected
    assert request.call_args.kwargs["stream"] is True
    close.assert_called_once()


@pytest.mark.parametrize("prefix", [b"\xff", b'{"code":"wrong",'])
def test_get_transaction_status_rejects_malformed_absence_json(prefix: bytes) -> None:
    response = StubResponse(status_code=404, payload=_absence())
    response._content = prefix + response.content[1:]
    session = RecordingSession(response)
    client = ToriiClient("http://localhost:8080", session=session, chain_discriminant=753)
    with pytest.raises(RuntimeError, match="JSON"):
        client.get_transaction_status(TRANSACTION_HASH)


def test_get_transaction_status_forwards_request_timeout() -> None:
    session = TimeoutRecordingSession(StubResponse(payload=APPLIED_STATUS))
    client = ToriiClient("http://localhost:8080", session=session, chain_discriminant=753)

    result = client.get_transaction_status(TRANSACTION_HASH, timeout=7.5)

    assert result == APPLIED_STATUS
    assert session.calls[0]["timeout"] == 7.5


def test_wait_for_transaction_status_caps_poll_timeout_to_deadline() -> None:
    session = TimeoutRecordingSession(StubResponse(payload=APPLIED_STATUS))
    client = ToriiClient("http://localhost:8080", session=session, timeout=30, chain_discriminant=753)

    result = client.wait_for_transaction_status(
        TRANSACTION_HASH,
        interval=0,
        timeout=2,
    )

    assert result == APPLIED_STATUS
    assert session.calls[0]["timeout"] is not None
    assert 0 < session.calls[0]["timeout"] <= 2


@pytest.mark.parametrize("kind", ["Applied", "Rejected", "Expired"])
@pytest.mark.parametrize("deadline_during", ["read", "callback"])
def test_wait_for_transaction_status_rejects_late_terminal_observation(
    monkeypatch: pytest.MonkeyPatch, kind: str, deadline_during: str
) -> None:
    clock = Mock()
    clock.monotonic.return_value = 10.0
    monkeypatch.setattr("iroha_python.client.time", clock)
    session = requests.Session()
    client = ToriiClient("https://torii.example", session=session, chain_discriminant=753)
    payload = {**APPLIED_STATUS, "status": {"kind": kind, "block_height": 2}}
    observed: list[str | None] = []

    def read(*_args: Any, **_kwargs: Any) -> StubResponse:
        clock.monotonic.return_value = 11.0 if deadline_during == "read" else 10.5
        return StubResponse(payload=payload)

    def observe(status: str | None, _payload: Any, _attempt: int) -> None:
        observed.append(status)
        clock.monotonic.return_value = 11.5

    monkeypatch.setattr(session, "request", read)
    with pytest.raises(TimeoutError, match=r"within 1\.0 seconds"):
        client.wait_for_transaction_status(
            TRANSACTION_HASH, interval=0, timeout=1, max_attempts=1, on_status=observe
        )
    assert observed == ([] if deadline_during == "read" else [kind])
