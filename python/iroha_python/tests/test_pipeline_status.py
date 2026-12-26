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


@pytest.mark.parametrize("code", ["route_unavailable", ""])
def test_transaction_status_rejects_conflicting_absence_header(code: str) -> None:
    response = StubResponse(404, _absence())
    response.headers["x-iroha-reject-code"] = code
    response.close = Mock()
    client = ToriiClient("https://torii.example", session=RecordingSession(response), chain_discriminant=753)
    callback = Mock()
    with pytest.raises(RuntimeError, match="x-iroha-reject-code"):
        client.wait_for_transaction_status(TRANSACTION_HASH, max_attempts=1, on_status=callback)
    callback.assert_not_called()
    response.close.assert_called_once()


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
    response.headers["x-iroha-reject-code"] = ABSENCE_CODE
    session = RecordingSession(response)
    client = ToriiClient("http://localhost:8080", session=session, chain_discriminant=753)

    result = client.get_transaction_status(TRANSACTION_HASH, scope=scope)

    assert result is None
    assert session.calls[0]["params"] == {"hash": TRANSACTION_HASH, "scope": scope}
    assert session.calls[0]["headers"]["Accept"] == "application/json"


@pytest.mark.parametrize("code", ["", "route_unavailable"])
def test_wait_rejects_contradictory_applied_before_reading_or_observing(code: str) -> None:
    response = StubResponse(payload=APPLIED_STATUS)
    response.headers = {"Content-Type": "application/json", "X-Iroha-Reject-Code": code}
    response.close = Mock()
    response.iter_content = Mock(wraps=response.iter_content)
    session = RecordingSession(response)
    client = ToriiClient("https://torii.example", session=session, chain_discriminant=753)
    observer = Mock()

    with pytest.raises(RuntimeError, match="x-iroha-reject-code"):
        client.wait_for_transaction_status(TRANSACTION_HASH, max_attempts=1, on_status=observer)
    response.close.assert_called_once()
    response.iter_content.assert_not_called()
    observer.assert_not_called()
    assert len(session.calls) == 1


@pytest.mark.parametrize("status_code", [200, 404])
@pytest.mark.parametrize("misroute", ["redirect", "origin", "query"])
def test_get_transaction_status_closes_misrouted_response_before_reading(
    status_code: int, misroute: str
) -> None:
    response = StubResponse(status_code, _absence() if status_code == 404 else APPLIED_STATUS)
    response.url = (
        f"https://torii.example/v1/pipeline/transactions/status?hash={TRANSACTION_HASH}&scope=global"
    )
    if misroute == "redirect":
        response.history = [StubResponse(307)]
    elif misroute == "origin":
        response.url = response.url.replace("torii.example", "other.example")
    else:
        response.url = response.url.replace("scope=global", "scope=local")
    response.close = Mock()
    response.iter_content = Mock(wraps=response.iter_content)
    session = RecordingSession(response)
    client = ToriiClient("https://torii.example", session=session, chain_discriminant=753)

    with pytest.raises(RuntimeError, match="pipeline endpoint"):
        client.get_transaction_status(TRANSACTION_HASH)
    response.close.assert_called_once()
    response.iter_content.assert_not_called()
    assert len(session.calls) == 1


def test_get_transaction_status_matches_the_prepared_session_url() -> None:
    response = StubResponse(payload=APPLIED_STATUS)
    session = RecordingSession(response)
    session.params = {"scope": "local", "tag": "one + two"}
    client = ToriiClient("https://TORII.EXAMPLE/", session=session, chain_discriminant=753)
    request = requests.Request(
        "GET",
        "https://torii.example/v1/pipeline/transactions/status",
        params={"hash": TRANSACTION_HASH, "scope": "global"},
    )
    response.url = session.prepare_request(request).url
    assert client.get_transaction_status(TRANSACTION_HASH) == APPLIED_STATUS


def test_get_transaction_status_checks_the_query_specific_adapter() -> None:
    session = RecordingSession(StubResponse(payload=APPLIED_STATUS))
    session.params = {"scope": "local"}
    client = ToriiClient("https://torii.example", session=session, chain_discriminant=753)
    session.mount(
        "https://torii.example/v1/pipeline/transactions/status?scope=global",
        requests.adapters.HTTPAdapter(max_retries=1),
    )
    with pytest.raises(ValueError, match="adapter retries"):
        client.get_transaction_status(TRANSACTION_HASH)
    assert session.calls == []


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


@pytest.mark.parametrize("status_code", [200, 404])
@pytest.mark.parametrize("difference", [-1, 1])
def test_wait_rejects_misframed_status_before_observer(
    monkeypatch: pytest.MonkeyPatch, status_code: int, difference: int
) -> None:
    response = StubResponse(status_code, _absence() if status_code == 404 else APPLIED_STATUS)
    response.headers["Content-Length"] = str(len(response.content) + difference)
    close = Mock()
    monkeypatch.setattr(response, "close", close)
    session = RecordingSession(response)
    client = ToriiClient("https://torii.example", session=session)
    observer = Mock()
    with pytest.raises(RuntimeError, match="Content-Length"):
        client.wait_for_transaction_status(TRANSACTION_HASH, on_status=observer, max_attempts=1)
    close.assert_called_once()
    observer.assert_not_called()
    assert len(session.calls) == 1


def test_get_transaction_status_requires_height_in_the_wire_range() -> None:
    status = {"kind": "Applied", "block_height": (1 << 64) - 1}
    session = RecordingSession(StubResponse(payload={**APPLIED_STATUS, "status": status}))
    client = ToriiClient("https://torii.example", session=session, chain_discriminant=753)
    assert client.get_transaction_status(TRANSACTION_HASH)["status"] == status

    status["block_height"] += 1
    session._response = StubResponse(payload={**APPLIED_STATUS, "status": status})
    with pytest.raises(ValueError, match="block_height"):
        client.wait_for_transaction_status(TRANSACTION_HASH, max_attempts=1)


@pytest.mark.parametrize("mismatch", [{"hash": "cd" * 32}, {"scope": "local"}])
def test_wait_for_transaction_status_checks_custom_reads_before_observation(
    monkeypatch: pytest.MonkeyPatch, mismatch: dict[str, str]
) -> None:
    client = ToriiClient("https://torii.example", chain_discriminant=753)
    reader = Mock(return_value={**APPLIED_STATUS, **mismatch})
    observer = Mock()
    monkeypatch.setattr(client, "get_transaction_status", reader)

    with pytest.raises(ValueError, match="hash|scope"):
        client.wait_for_transaction_status(TRANSACTION_HASH, on_status=observer, max_attempts=1)
    observer.assert_not_called()


def test_wait_for_transaction_status_cannot_promote_a_reused_cache_record(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    client = ToriiClient("https://torii.example", chain_discriminant=753)
    shared = {**APPLIED_STATUS, "resolved_from": "cache"}
    monkeypatch.setattr(client, "get_transaction_status", Mock(return_value=shared))

    def update_cache(*_args: Any) -> None:
        shared["resolved_from"] = "state"

    with pytest.raises(TimeoutError, match="after 1 attempts"):
        client.wait_for_transaction_status(TRANSACTION_HASH, on_status=update_cache, max_attempts=1)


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


@pytest.fixture
def poll_clock(monkeypatch: pytest.MonkeyPatch) -> Mock:
    """Advance the monotonic clock whenever transport backoff sleeps."""
    clock = Mock()
    clock.monotonic.return_value = 10.0
    clock.sleep.side_effect = lambda delay: setattr(
        clock.monotonic, "return_value", clock.monotonic.return_value + delay
    )
    monkeypatch.setattr("iroha_python.client.time", clock)
    return clock


@pytest.mark.parametrize("status_code", [200, 404])
def test_wait_stops_draining_stream_at_deadline(
    monkeypatch: pytest.MonkeyPatch, poll_clock: Mock, status_code: int
) -> None:
    response = StubResponse(status_code, _absence() if status_code == 404 else APPLIED_STATUS)
    next_read = Mock()

    def chunks(**kwargs: Any):
        poll_clock.monotonic.return_value += 1
        yield response.content
        next_read()
        yield b" "

    close = Mock()
    monkeypatch.setattr(response, "close", close)
    monkeypatch.setattr(response, "iter_content", chunks)
    session = RecordingSession(response)
    client = ToriiClient("https://torii.example", session=session)
    observer = Mock()
    with pytest.raises(TimeoutError, match=TRANSACTION_HASH):
        client.wait_for_transaction_status(TRANSACTION_HASH, timeout=1, on_status=observer)
    next_read.assert_not_called()
    close.assert_called_once()
    observer.assert_not_called()
    assert len(session.calls) == 1


@pytest.mark.parametrize("failure", ["http", "transport"])
@pytest.mark.parametrize("elapsed", [0.4, 1.0])
def test_poll_retry_cannot_outlive_wait_deadline(
    monkeypatch: pytest.MonkeyPatch, poll_clock: Mock, failure: str, elapsed: float
) -> None:
    session = requests.Session()
    client = ToriiClient("https://torii.example", session=session, max_retries=1, backoff_initial=2)
    unavailable = StubResponse(status_code=503)
    close = Mock()
    monkeypatch.setattr(unavailable, "close", close)

    def attempt(*_args: Any, **_kwargs: Any) -> StubResponse:
        poll_clock.monotonic.return_value += elapsed
        if failure == "transport":
            raise requests.ReadTimeout("status unavailable")
        return unavailable

    request = Mock(side_effect=attempt)
    monkeypatch.setattr(session, "request", request)
    observer = Mock()
    with pytest.raises(TimeoutError, match=TRANSACTION_HASH):
        client.wait_for_transaction_status(TRANSACTION_HASH, timeout=1, on_status=observer)
    request.assert_called_once()
    observer.assert_not_called()
    assert poll_clock.monotonic() <= 11.0
    if failure == "http":
        close.assert_called_once()


def test_late_http_error_closes_without_masking_the_wait_deadline(
    monkeypatch: pytest.MonkeyPatch, poll_clock: Mock,
) -> None:
    session = requests.Session()
    client = ToriiClient("https://torii.example", session=session, max_retries=0)
    error = StubResponse(status_code=503)
    close = Mock()
    monkeypatch.setattr(error, "close", close)

    def read(*_args: Any, **_kwargs: Any) -> StubResponse:
        poll_clock.monotonic.return_value = 11.0
        return error

    monkeypatch.setattr(session, "request", read)
    with pytest.raises(TimeoutError, match=TRANSACTION_HASH):
        client.wait_for_transaction_status(TRANSACTION_HASH, timeout=1)
    close.assert_called_once()
    monkeypatch.setattr(session, "request", Mock(return_value=StubResponse(payload=APPLIED_STATUS)))
    assert client.get_transaction_status(TRANSACTION_HASH) == APPLIED_STATUS


def test_poll_retries_use_only_remaining_time_and_leave_standalone_reads_unchanged(
    monkeypatch: pytest.MonkeyPatch, poll_clock: Mock,
) -> None:
    session = requests.Session()
    client = ToriiClient("https://torii.example", session=session, timeout=0.75, backoff_initial=0.25)
    timeouts: list[float] = []

    def read(*_args: Any, **kwargs: Any) -> StubResponse:
        timeouts.append(kwargs["timeout"])
        if len(timeouts) == 1:
            poll_clock.monotonic.return_value += 0.5
            return StubResponse(status_code=503)
        return StubResponse(payload=APPLIED_STATUS)

    monkeypatch.setattr(session, "request", read)
    assert client.wait_for_transaction_status(TRANSACTION_HASH, timeout=1) == APPLIED_STATUS
    poll_clock.monotonic.return_value += 1
    assert client.get_transaction_status(TRANSACTION_HASH) == APPLIED_STATUS
    assert timeouts == [0.75, 0.25, 0.75]


def test_zero_standalone_timeout_does_not_read_status() -> None:
    session = TimeoutRecordingSession(StubResponse(payload=APPLIED_STATUS))
    client = ToriiClient("https://torii.example", session=session)
    with pytest.raises(TimeoutError, match=TRANSACTION_HASH):
        client.wait_for_transaction_status(TRANSACTION_HASH, timeout=0)
    assert session.calls == []


@pytest.mark.parametrize("source", ["state", "cache", "queue"])
def test_only_state_applied_requires_a_block_height(source: str) -> None:
    status = {**APPLIED_STATUS, "status": {"kind": "Applied"}, "resolved_from": source}
    session = TimeoutRecordingSession(StubResponse(payload=status))
    client = ToriiClient("https://torii.example", session=session)
    observer = Mock()
    if source == "state":
        with pytest.raises(ValueError, match="block_height"):
            client.wait_for_transaction_status(TRANSACTION_HASH, max_attempts=1, on_status=observer)
        observer.assert_not_called()
    else:
        with pytest.raises(TimeoutError, match="after 1 attempts"):
            client.wait_for_transaction_status(TRANSACTION_HASH, max_attempts=1, on_status=observer)
        observer.assert_called_once_with("Applied", status, 1)


@pytest.mark.parametrize("kind", ["Applied", "Rejected", "Expired"])
@pytest.mark.parametrize("deadline_during", ["read", "callback"])
def test_wait_for_transaction_status_rejects_late_terminal_observation(
    monkeypatch: pytest.MonkeyPatch, poll_clock: Mock, kind: str, deadline_during: str
) -> None:
    session = requests.Session()
    client = ToriiClient("https://torii.example", session=session, chain_discriminant=753)
    payload = {**APPLIED_STATUS, "status": {"kind": kind, "block_height": 2}}
    observed: list[str | None] = []

    def read(*_args: Any, **_kwargs: Any) -> StubResponse:
        poll_clock.monotonic.return_value = 11.0 if deadline_during == "read" else 10.5
        return StubResponse(payload=payload)

    def observe(status: str | None, _payload: Any, _attempt: int) -> None:
        observed.append(status)
        poll_clock.monotonic.return_value = 11.5

    monkeypatch.setattr(session, "request", read)
    with pytest.raises(TimeoutError, match=r"within 1\.0 seconds"):
        client.wait_for_transaction_status(
            TRANSACTION_HASH, interval=0, timeout=1, max_attempts=1, on_status=observe
        )
    assert observed == ([] if deadline_during == "read" else [kind])


@pytest.mark.parametrize("source", ["read", "snapshot", "callback"])
@pytest.mark.parametrize("elapsed", [0.5, 1.0, 1.5])
def test_wait_deadline_takes_precedence_over_late_read_and_callback_errors(
    monkeypatch: pytest.MonkeyPatch, poll_clock: Mock, source: str, elapsed: float
) -> None:
    client = ToriiClient("https://torii.example")
    failure = RuntimeError("status integration failed")

    def fail(*_args: Any, **_kwargs: Any) -> None:
        poll_clock.monotonic.return_value += elapsed
        raise failure

    class DelayedStatus(dict):
        def get(self, key, default=None):
            fail()

    observation = DelayedStatus(APPLIED_STATUS) if source == "snapshot" else APPLIED_STATUS
    reader = Mock(side_effect=fail) if source == "read" else Mock(return_value=observation)
    monkeypatch.setattr(client, "get_transaction_status", reader)
    observer = Mock(side_effect=fail)
    with pytest.raises(TimeoutError if elapsed >= 1 else RuntimeError) as exc:
        client.wait_for_transaction_status(TRANSACTION_HASH, timeout=1, on_status=observer)
    if elapsed >= 1:
        assert TRANSACTION_HASH in str(exc.value)
        assert exc.value.__context__ is failure
    else:
        assert exc.value is failure
    reader.assert_called_once()
    assert observer.call_count == int(source == "callback")
