"""The signed transaction, acknowledgment and optional receipt have one identity."""

from __future__ import annotations

import base64
from asyncio import CancelledError
from concurrent.futures import ThreadPoolExecutor
from threading import Event
from types import SimpleNamespace
from typing import Any
from unittest.mock import Mock

import pytest
import requests
from iroha_torii_client.errors import ToriiError

from iroha_python import ToriiClient
from iroha_python.client import TransactionStatusError, _invoke_transaction_waiter
from iroha_python.nexus_app import NexusAppError, _snapshot_submission

from .helpers import (
    RecordingSession,
    StubResponse,
    signed_transaction_fixture,
    transaction_receipt_fixture,
)

WIRE, HASH = signed_transaction_fixture()
OTHER_HASH = "ab" * 32
OTHER_LITERAL = "hash:" + "AB" * 32 + "#B99E"
IDENTITIES = ("x-iroha-entrypoint-hash", "x-iroha-signed-transaction-hash")


def _response(payload: dict[str, Any] | None = None) -> StubResponse:
    response = StubResponse(202, payload)
    response.headers.update(dict.fromkeys(IDENTITIES, HASH))
    return response


def _client(
    response: StubResponse, monkeypatch: pytest.MonkeyPatch
) -> tuple[ToriiClient, RecordingSession]:
    session = RecordingSession(response)
    client = ToriiClient("https://torii.example", session=session, chain_discriminant=753)
    monkeypatch.setattr(client, "_ensure_data_model_validation", lambda: None)
    return client, session


@pytest.mark.parametrize("norito", [False, True])
def test_transaction_submission_decodes_bound_receipt(monkeypatch, norito):
    fixture = transaction_receipt_fixture()
    assert fixture["signed_transaction_hash_hex"] == HASH
    response = _response(fixture["receipt"])
    if norito:
        response.headers["Content-Type"] = "application/x-norito"
        response._content = base64.b64decode(fixture["receipt_norito_base64"], validate=True)
    client, session = _client(response, monkeypatch)
    envelope = SimpleNamespace(signed_transaction_versioned=WIRE, hash=bytes.fromhex(HASH))
    receipt = client.submit_transaction_envelope(envelope)
    assert receipt == fixture["receipt"]
    assert _snapshot_submission(receipt, HASH) == fixture["receipt"]
    assert [call["data"] for call in session.calls] == [WIRE]


def test_transaction_submission_polls_the_authenticated_hash_after_acceptance(monkeypatch):
    acknowledgment = _response(transaction_receipt_fixture()["receipt"])
    client, session = _client(acknowledgment, monkeypatch)
    applied = {
        "hash": HASH,
        "status": {"kind": "Applied", "block_height": 8},
        "scope": "global",
        "resolved_from": "state",
    }
    request = Mock(side_effect=[acknowledgment, StubResponse(200, applied)])
    monkeypatch.setattr(session, "request", request)
    envelope = SimpleNamespace(signed_transaction_versioned=WIRE, hash=HASH)
    assert client.submit_transaction_envelope_and_wait(envelope, max_attempts=1) == applied
    assert [call.args[0] for call in request.call_args_list] == ["POST", "GET"]
    assert request.call_args.kwargs["params"] == {"hash": HASH, "scope": "global"}


@pytest.mark.parametrize("route", ["envelope", "draft"])
@pytest.mark.parametrize("outcome", ["missing", "replaced", "lost", "failure", "mismatch", "cache", "local", "rejected"])
def test_submission_binds_waiter_and_requires_authoritative_finality(monkeypatch, route, outcome):
    client, session = _client(_response(), monkeypatch)
    envelope = SimpleNamespace(signed_transaction_versioned=WIRE, hash=HASH)
    draft = SimpleNamespace(sign=lambda _key: envelope)
    observed = {
        "hash": OTHER_HASH if outcome == "mismatch" else HASH,
        "status": {"kind": "Rejected" if outcome == "rejected" else "Applied", "block_height": 8},
        "scope": "local" if outcome == "local" else "global",
        "resolved_from": "cache" if outcome == "cache" else "state",
    }
    failed = requests.ReadTimeout("poll interrupted")
    waiter = Mock(return_value=observed, side_effect=failed if outcome == "failure" else None)
    monkeypatch.setattr(client, "wait_for_transaction_status", None if outcome == "missing" else waiter)

    def acknowledge(*_args, **_kwargs):
        if outcome == "lost":
            raise failed
        if outcome == "replaced":
            client.wait_for_transaction_status = None
        return _response()

    request = Mock(side_effect=acknowledge)
    monkeypatch.setattr(session, "request", request)

    def submit():
        if route == "draft":
            return client._submit_transaction_draft_result(draft, private_key=b"test")["terminal"]
        return client.submit_transaction_envelope_and_wait(envelope)

    if outcome == "missing":
        with pytest.raises(TypeError, match="wait_for_transaction_status"):
            submit()
        request.assert_not_called()
        return
    if outcome == "replaced":
        terminal = submit()
        assert terminal == observed
        observed["status"].clear()
        assert terminal["status"]["kind"] == "Applied"
    else:
        expected = {
            "rejected": TransactionStatusError, "failure": requests.ReadTimeout, "lost": requests.ReadTimeout,
        }.get(outcome, ValueError)
        with pytest.raises(expected) as exc:
            submit()
        if outcome in ("failure", "lost"):
            assert exc.value is failed
        assert exc.value.signed_transaction_hash_hex == HASH
    assert [call.args[0] for call in request.call_args_list] == ["POST"]
    if outcome == "lost":
        waiter.assert_not_called()
        return
    waiter.assert_called_once()
    assert waiter.call_args.args == (HASH,)


@pytest.mark.parametrize("route", ["envelope", "draft"])
@pytest.mark.parametrize("outcome", ["Rejected", "Applied", "interrupt"])
def test_delegated_wait_observer_cannot_edit_finality_or_outlive_wait(monkeypatch, route, outcome):
    client, session = _client(_response(), monkeypatch)
    envelope = SimpleNamespace(signed_transaction_versioned=WIRE, hash=HASH)
    draft = SimpleNamespace(sign=lambda _key: envelope)
    observed = []
    retained = []

    def observe(kind, payload, attempt):
        observed.append((kind, attempt))
        if payload is not None:
            payload["status"]["kind"] = "Applied" if kind == "Rejected" else "Rejected"

    def wait(hash_hex, *, on_status, **_opts):
        retained.append(on_status)
        on_status(None, None, 1)
        if outcome == "interrupt":
            raise CancelledError()
        record = {
            "hash": hash_hex, "scope": "global", "resolved_from": "state",
            "status": {"kind": outcome, "block_height": 8},
        }
        on_status(outcome, record, 2)
        return record

    monkeypatch.setattr(client, "wait_for_transaction_status", wait)

    def submit():
        if route == "draft":
            return client._submit_transaction_draft_result(
                draft, private_key=b"test", on_status=observe
            )["terminal"]
        return client.submit_transaction_envelope_and_wait(envelope, on_status=observe)

    if outcome == "Applied":
        assert submit()["status"]["kind"] == "Applied"
    else:
        with pytest.raises(CancelledError if outcome == "interrupt" else TransactionStatusError) as exc:
            submit()
        assert exc.value.signed_transaction_hash_hex == HASH
    retained[0](None, None, 3)
    assert observed == ([(None, 1)] if outcome == "interrupt" else [(None, 1), (outcome, 2)])
    assert [call["data"] for call in session.calls] == [WIRE]


@pytest.mark.parametrize("variation", ["local", "hash", "kind", "missing", "unlabelled"])
def test_delegated_wait_checks_observer_evidence_before_notification(monkeypatch, variation):
    client, session = _client(_response(), monkeypatch)
    envelope = SimpleNamespace(signed_transaction_versioned=WIRE, hash=HASH)
    applied = {
        "hash": HASH, "scope": "global", "resolved_from": "state",
        "status": {"kind": "Applied", "block_height": 8},
    }
    observed = []

    def wait(_hash, *, on_status, **_options):
        record = {
            "local": {**applied, "scope": "local"},
            "hash": {**applied, "hash": OTHER_HASH},
            "kind": {**applied, "status": {"kind": "Rejected"}},
            "missing": None,
            "unlabelled": applied,
        }[variation]
        on_status(None if variation == "unlabelled" else "Applied", record, 1)
        return applied

    monkeypatch.setattr(client, "wait_for_transaction_status", wait)
    with pytest.raises(ValueError, match="status") as exc:
        client.submit_transaction_envelope_and_wait(envelope, on_status=lambda *args: observed.append(args))
    assert exc.value.signed_transaction_hash_hex == HASH
    assert not observed
    assert [call["data"] for call in session.calls] == [WIRE]


def test_delegated_wait_can_finish_during_observer_deadline_check():
    # A worker can still be checking its callback budget when the waiter returns.
    checking = Event()
    closed = Event()
    observed = []
    ticks = iter([0.0, 0.5])

    def clock():
        now = next(ticks)
        if now:
            checking.set()
            assert closed.wait(10)
        return now

    def wait(_hash, *, on_status):
        delivery = worker.submit(on_status, None, None, 1)
        assert checking.wait(10)
        return delivery

    with ThreadPoolExecutor(max_workers=1) as worker:
        try:
            delivery = _invoke_transaction_waiter(
                wait, HASH, {"on_status": lambda *args: observed.append(args)}, deadline=1.0, clock=clock
            )
        finally:
            closed.set()
        delivery.result(timeout=10)
    assert not observed


def test_contract_finality_rechecks_each_delegated_transaction(monkeypatch):
    client, _ = _client(_response(), monkeypatch)
    applied = {
        "hash": HASH,
        "status": {"kind": "Applied", "block_height": 8},
        "scope": "global",
        "resolved_from": "state",
    }
    waiter = Mock(return_value=applied)
    monkeypatch.setattr(client, "wait_for_transaction_status", waiter)
    with pytest.raises(ValueError, match="hash") as exc:
        client._wait_for_contract_response(
            {"tx_hash_hex": OTHER_HASH}, timeout_ms=1000, interval=0,
        )
    assert exc.value.signed_transaction_hash_hex == OTHER_HASH
    waiter.assert_called_once_with(OTHER_HASH, timeout=1.0, interval=0)


def test_delegated_contract_waiter_cannot_succeed_after_deadline(monkeypatch):
    client, _ = _client(_response(), monkeypatch)
    now = 0.0
    monkeypatch.setattr("iroha_python.client.time", SimpleNamespace(monotonic=lambda: now))

    def wait(tx_hash, **_options):
        nonlocal now
        now = 1.0
        return {
            "hash": tx_hash, "status": {"kind": "Applied", "block_height": 8},
            "scope": "global", "resolved_from": "state",
        }

    monkeypatch.setattr(client, "wait_for_transaction_status", wait)
    with pytest.raises(TimeoutError) as exc:
        client._wait_for_contract_response({"tx_hash_hex": HASH}, timeout_ms=1000, interval=0)
    assert exc.value.signed_transaction_hash_hex == HASH


@pytest.mark.parametrize("stage", ["wait", "malformed", "snapshot"])
@pytest.mark.parametrize("elapsed", [0.5, 1.0, 1.5])
def test_delegated_wait_deadline_covers_waiter_and_snapshot_errors(monkeypatch, stage, elapsed):
    client, _ = _client(_response(), monkeypatch)
    now = 0.0
    monkeypatch.setattr("iroha_python.client.time", SimpleNamespace(monotonic=lambda: now))
    failure = RuntimeError("failed to read status")
    inspected = False

    class Observation(dict):
        def __iter__(self):
            nonlocal inspected, now
            inspected = True
            if stage == "snapshot":
                now = elapsed
                raise failure
            return super().__iter__()

    def wait(*_args, **_options):
        nonlocal now
        if stage != "snapshot":
            now = elapsed
        if stage == "wait":
            raise failure
        return Observation()

    monkeypatch.setattr(client, "wait_for_transaction_status", wait)
    expected = ValueError if stage == "malformed" else RuntimeError
    with pytest.raises(TimeoutError if elapsed >= 1 else expected) as exc:
        client._wait_for_contract_response({"tx_hash_hex": HASH}, timeout_ms=1000, interval=0)
    assert exc.value.signed_transaction_hash_hex == HASH
    assert inspected == (stage == "snapshot" or (stage == "malformed" and elapsed < 1))
    if stage != "malformed":
        if elapsed >= 1:
            assert exc.value.__cause__ is failure
        else:
            assert exc.value is failure


@pytest.mark.parametrize("failure_type", [TimeoutError, KeyboardInterrupt, CancelledError])
def test_delegated_wait_retains_timeout_diagnostics_and_interruptions(monkeypatch, failure_type):
    client, _ = _client(_response(), monkeypatch)
    now = 0.0
    monkeypatch.setattr("iroha_python.client.time", SimpleNamespace(monotonic=lambda: now))
    failure = failure_type("poll ended after one attempt")

    def wait(*_args, **_options):
        nonlocal now
        now = 1.0
        raise failure

    monkeypatch.setattr(client, "wait_for_transaction_status", wait)
    with pytest.raises(failure_type) as exc:
        client._wait_for_contract_response({"tx_hash_hex": HASH}, timeout_ms=1000, interval=0)
    assert exc.value is failure
    assert exc.value.signed_transaction_hash_hex == HASH


@pytest.mark.parametrize("minimal", [False, True])
def test_transaction_submission_accepts_header_only_acknowledgment(monkeypatch, minimal):
    response = _response()
    del response.headers["Content-Type"]
    if minimal:
        response.headers["Preference-Applied"] = "return=minimal"
    client, _ = _client(response, monkeypatch)
    assert client.submit_transaction(WIRE) is None


@pytest.mark.parametrize("with_receipt", [False, True])
def test_transaction_submission_requires_exact_declared_length(monkeypatch, with_receipt):
    response = _response(transaction_receipt_fixture()["receipt"] if with_receipt else None)
    response.headers["Content-Length"] = str(len(response.content) + 1)
    response.close = Mock()
    client, session = _client(response, monkeypatch)
    with pytest.raises(RuntimeError, match="Content-Length"):
        client.submit_transaction_envelope_and_wait(
            SimpleNamespace(signed_transaction_versioned=WIRE, hash=HASH), max_attempts=1
        )
    response.close.assert_called_once()
    assert [call["method"] for call in session.calls] == ["POST"]


@pytest.mark.parametrize("invalid", ["endpoint", "redirect", "encoding", "identities"])
def test_transaction_submission_checks_acknowledgment_before_reading(monkeypatch, invalid):
    response = _response()
    if invalid == "endpoint":
        response.url = "https://other.example/v1/pipeline/transactions"
    elif invalid == "redirect":
        response.history = [StubResponse(307)]
    elif invalid == "encoding":
        response.headers["Content-Encoding"] = "gzip"
    elif invalid == "identities":
        response.headers[IDENTITIES[0]] = OTHER_HASH
    response.close = Mock()
    response.iter_content = Mock(side_effect=AssertionError("invalid response body was read"))
    client, session = _client(response, monkeypatch)
    with pytest.raises(RuntimeError):
        client.submit_transaction(WIRE)
    response.close.assert_called_once()
    response.iter_content.assert_not_called()
    assert [call["method"] for call in session.calls] == ["POST"]


def test_transaction_submission_matches_prepared_url_and_uncompressed_length(monkeypatch):
    response = _response(transaction_receipt_fixture()["receipt"])
    response.url = "https://torii.example/v1/pipeline/transactions"
    response.headers.update({"Content-Length": str(len(response.content)), "Content-Encoding": "identity"})
    session = RecordingSession(response)
    client = ToriiClient("https://TORII.EXAMPLE/", session=session, chain_discriminant=753)
    monkeypatch.setattr(client, "_ensure_data_model_validation", lambda: None)
    assert client.submit_transaction(WIRE) == transaction_receipt_fixture()["receipt"]
    assert session.calls[0]["headers"]["Accept-Encoding"] == "identity"


def test_transaction_submission_matches_session_query_on_the_wire(monkeypatch):
    with requests.Session() as session:
        session.trust_env = False
        session.params = {"tag": "one + two", "filter": iter(["a", "b"]), "skip": None}
        client = ToriiClient("https://TORII.EXAMPLE", session=session, chain_discriminant=753)
        monkeypatch.setattr(client, "_ensure_data_model_validation", lambda: None)

        def acknowledge(request, **kwargs):
            response = _response()
            response.request = request
            response.url = request.url
            return response

        send = Mock(side_effect=acknowledge)
        monkeypatch.setattr(session.get_adapter("https://torii.example"), "send", send)
        assert client.submit_transaction(WIRE) is None
        send.assert_called_once()
        request = send.call_args.args[0]
        assert request.url == (
            "https://torii.example/v1/pipeline/transactions?tag=one+%2B+two&filter=a&filter=b"
        )
        assert request.body == WIRE


def test_transaction_submission_checks_adapter_for_the_effective_query(monkeypatch):
    client, session = _client(_response(), monkeypatch)
    session.params = {"tag": "one + two"}
    session.mount(
        "https://torii.example/v1/pipeline/transactions?tag=one+%2B+two",
        requests.adapters.HTTPAdapter(max_retries=2),
    )
    with pytest.raises(ValueError, match="adapter retries"):
        client.submit_transaction(WIRE)
    assert session.calls == []


@pytest.mark.parametrize("failure", [requests.ReadTimeout, requests.ConnectionError, TimeoutError])
def test_nonwaiting_draft_propagates_failed_preflight_before_post(monkeypatch, failure):
    client, session = _client(_response(), monkeypatch)
    envelope = SimpleNamespace(signed_transaction_versioned=WIRE, hash=HASH)
    draft = SimpleNamespace(sign=Mock(return_value=envelope))
    preflight = Mock(side_effect=failure("node capabilities unavailable"))
    monkeypatch.setattr(client, "_ensure_data_model_validation", preflight)
    with pytest.raises(failure, match="node capabilities unavailable"):
        client._submit_transaction_draft_result(draft, private_key=b"test", wait=False)
    preflight.assert_called_once()
    assert session.calls == []


@pytest.mark.parametrize("during_body", [False, True])
def test_nonwaiting_draft_retains_identity_after_lost_acknowledgment(monkeypatch, during_body):
    response = _response()
    client, session = _client(response, monkeypatch)
    failure = requests.ConnectionError("lost acknowledgment")
    request = Mock(return_value=response)
    if during_body:
        response.iter_content = Mock(side_effect=failure)
        response.close = Mock()
    else:
        request.side_effect = failure
    monkeypatch.setattr(session, "request", request)
    envelope = SimpleNamespace(signed_transaction_versioned=WIRE, hash=HASH)
    draft = SimpleNamespace(sign=Mock(return_value=envelope))
    result = client._submit_transaction_draft_result(draft, private_key=b"test", wait=False)
    assert result["hash"] == HASH
    assert result["envelope"] is envelope
    assert result["submission"]["status"] == "submission_timeout_pending_status"
    request.assert_called_once()
    assert request.call_args.args[0] == "POST"
    assert request.call_args.kwargs["data"] == WIRE
    if during_body:
        response.close.assert_called_once()


@pytest.mark.parametrize("failure", [requests.ConnectTimeout, requests.exceptions.InvalidHeader])
def test_nonwaiting_draft_propagates_request_setup_failures(monkeypatch, failure):
    client, session = _client(_response(), monkeypatch)
    request = Mock(side_effect=failure("no submission"))
    monkeypatch.setattr(session, "request", request)
    envelope = SimpleNamespace(signed_transaction_versioned=WIRE, hash=HASH)
    draft = SimpleNamespace(sign=Mock(return_value=envelope))
    with pytest.raises(failure, match="no submission"):
        client._submit_transaction_draft_result(draft, private_key=b"test", wait=False)
    request.assert_called_once()


def test_nonwaiting_draft_does_not_treat_failed_error_read_as_pending(monkeypatch):
    response = StubResponse(400)
    response._content = False
    response.iter_content = Mock(side_effect=requests.ReadTimeout("lost error body"))
    client, session = _client(response, monkeypatch)
    envelope = SimpleNamespace(signed_transaction_versioned=WIRE, hash=HASH)
    draft = SimpleNamespace(sign=Mock(return_value=envelope))
    with pytest.raises(requests.ReadTimeout, match="lost error body"):
        client._submit_transaction_draft_result(draft, private_key=b"test", wait=False)
    assert [call["method"] for call in session.calls] == ["POST"]


@pytest.mark.parametrize("source", ["auth", "hook", "cookies", "headers"])
def test_transaction_submission_rechecks_session_after_preflight(monkeypatch, source):
    client, session = _client(_response(), monkeypatch)

    def change_session():
        if source == "auth":
            session.auth = requests.auth.HTTPDigestAuth("test", "test")
        elif source == "hook":
            session.hooks["response"].append(Mock())
        elif source == "cookies":
            session.cookies.set("session", "test")
        else:
            session.headers["Authorization"] = "Bearer test"

    monkeypatch.setattr(client, "_ensure_data_model_validation", change_session)
    with pytest.raises(ValueError, match=r"session\.(auth|cookies|headers)|response hooks"):
        client.submit_transaction(WIRE)
    assert session.calls == []


@pytest.mark.parametrize("code", [202, 400])
def test_transaction_submission_checks_query_before_decoding_any_outcome(monkeypatch, code):
    response = _response()
    response.status_code = code
    response.url = "https://torii.example/v1/pipeline/transactions?tag=other"
    response.close = Mock()
    response.iter_content = Mock(side_effect=AssertionError("misrouted body was read"))
    client, session = _client(response, monkeypatch)
    session.params = {"tag": "expected"}
    with pytest.raises(RuntimeError, match="pipeline endpoint"):
        client.submit_transaction(WIRE)
    response.close.assert_called_once()
    response.iter_content.assert_not_called()
    assert len(session.calls) == 1


@pytest.mark.parametrize("wait", [False, True])
def test_transaction_submission_checks_envelope_before_dispatch(monkeypatch, wait):
    client, session = _client(_response(), monkeypatch)
    preflight = Mock()
    monkeypatch.setattr(client, "_ensure_data_model_validation", preflight)
    envelope = SimpleNamespace(signed_transaction_versioned=WIRE, hash=OTHER_HASH)
    submit = client.submit_transaction_envelope_and_wait if wait else client.submit_transaction_envelope
    with pytest.raises(ValueError, match="envelope hash"):
        submit(envelope)
    with pytest.raises(ValueError, match="invalid canonical signed transaction"):
        client.submit_transaction(WIRE[:-1])
    with pytest.raises(TypeError, match="immutable bytes"):
        client.submit_transaction(bytearray(WIRE))
    preflight.assert_not_called()
    assert session.calls == []


@pytest.mark.parametrize("via_draft", [False, True])
def test_transaction_submission_binds_the_same_hash_used_for_polling(monkeypatch, via_draft):
    class ChangingEnvelope:
        signed_transaction_versioned = WIRE
        reads = 0

        @property
        def hash(self):
            self.reads += 1
            return OTHER_HASH if self.reads == 1 else HASH

    envelope = ChangingEnvelope()
    client, session = _client(_response(), monkeypatch)
    draft = SimpleNamespace(sign=lambda _key: envelope)
    with pytest.raises(ValueError, match="envelope hash"):
        if via_draft:
            client._submit_transaction_draft_result(draft, private_key=b"test", max_attempts=1)
        else:
            client.submit_transaction_envelope_and_wait(envelope, max_attempts=1)
    assert envelope.reads == 1
    assert session.calls == []


@pytest.mark.parametrize("code", [200, 201, 204])
def test_transaction_submission_requires_accepted(monkeypatch, code):
    response = _response()
    response.status_code = code
    client, _ = _client(response, monkeypatch)
    with pytest.raises(ToriiError, match=f"unexpected status {code}"):
        client.submit_transaction(WIRE)


@pytest.mark.parametrize("header", IDENTITIES)
@pytest.mark.parametrize("invalid", ["missing", "wrong", "uppercase", "coalesced", "duplicate"])
def test_transaction_submission_rejects_unbound_headers_before_poll(monkeypatch, header, invalid):
    response = _response()
    if invalid == "missing":
        del response.headers[header]
    elif invalid == "duplicate":
        def getlist(name):
            return [HASH, HASH] if name == header else []

        response.raw = SimpleNamespace(headers=SimpleNamespace(getlist=getlist))
    else:
        response.headers[header] = {
            "wrong": OTHER_HASH, "uppercase": HASH.upper(), "coalesced": f"{HASH}, {HASH}"
        }[invalid]
    client, session = _client(response, monkeypatch)
    envelope = SimpleNamespace(signed_transaction_versioned=WIRE, hash=HASH)
    with pytest.raises(RuntimeError, match=header):
        client.submit_transaction_envelope_and_wait(envelope, interval=0, max_attempts=1)
    assert [call["method"] for call in session.calls] == ["POST"]


@pytest.mark.parametrize(
    "field,value",
    [
        ("entrypoint_hash", OTHER_LITERAL),
        ("signed_transaction_hash", None),
        ("signed_transaction_hash", HASH),
        ("signed_transaction_hash", OTHER_LITERAL),
        ("submitted_at_ms", True),
        ("submitted_at_height", 2**64),
        ("signer", "invalid"),
        ("signer", "ea0130" + "00" * 48),
        ("signer", "e70121" + "02" + "FF" * 32),
        ("tx_hash", HASH),
    ],
)
def test_transaction_submission_rejects_malformed_receipt(monkeypatch, field, value):
    receipt = transaction_receipt_fixture()["receipt"]
    receipt["payload"][field] = value
    client, _ = _client(_response(receipt), monkeypatch)
    with pytest.raises((TypeError, ValueError, RuntimeError)):
        client.submit_transaction(WIRE)
    with pytest.raises(NexusAppError):
        _snapshot_submission(receipt, HASH)


def test_transaction_submission_rejects_zero_signature(monkeypatch):
    receipt = transaction_receipt_fixture()["receipt"]
    receipt["signature"] = "00" * 64
    client, _ = _client(_response(receipt), monkeypatch)
    with pytest.raises(ValueError, match="signature must not be all zero"):
        client.submit_transaction(WIRE)
    with pytest.raises(NexusAppError, match="signature must not be all zero"):
        _snapshot_submission(receipt, HASH)


@pytest.mark.parametrize("literal", [OTHER_LITERAL, OTHER_LITERAL.lower(), OTHER_LITERAL[:-1] + "0"])
def test_transaction_submission_rejects_substituted_or_invalid_literals(monkeypatch, literal):
    receipt = transaction_receipt_fixture()["receipt"]
    receipt["payload"].update(dict.fromkeys(("entrypoint_hash", "signed_transaction_hash"), literal))
    client, _ = _client(_response(receipt), monkeypatch)
    with pytest.raises(RuntimeError, match="transaction receipt"):
        client.submit_transaction(WIRE)


@pytest.mark.parametrize(
    "invalid", ["norito", "html", "duplicate", "reject_code", "signature", "root_alias", "oversize"]
)
def test_transaction_submission_rejects_contradictory_or_malformed_202(monkeypatch, invalid):
    receipt = transaction_receipt_fixture()["receipt"]
    if invalid == "signature":
        receipt["signature"] = "01ff"
    elif invalid == "root_alias":
        receipt["hash"] = HASH
    response = _response(receipt)
    if invalid == "norito":
        response.headers["Content-Type"] = "application/x-norito"
    elif invalid == "html":
        response.headers["Content-Type"] = "text/html"
    elif invalid == "duplicate":
        response._content = b'{"payload":{},' + response.content[1:]
    elif invalid == "reject_code":
        response.headers["x-iroha-reject-code"] = "PRTRY:QUEUE_FULL"
    elif invalid == "oversize":
        response.headers["Content-Length"] = str(1024 * 1024 + 1)
    client, _ = _client(response, monkeypatch)
    with pytest.raises((ValueError, RuntimeError)):
        client.submit_transaction(WIRE)
