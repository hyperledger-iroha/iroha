"""The signed transaction, acknowledgment and optional receipt have one identity."""

from __future__ import annotations

import base64
from types import SimpleNamespace
from typing import Any
from unittest.mock import Mock

import pytest
from iroha_torii_client.errors import ToriiError

from iroha_python import ToriiClient
from iroha_python.nexus_app import NexusAppError, _submission_hash_hex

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
    assert _submission_hash_hex(receipt) == HASH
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


@pytest.mark.parametrize("minimal", [False, True])
def test_transaction_submission_accepts_header_only_acknowledgment(monkeypatch, minimal):
    response = _response()
    del response.headers["Content-Type"]
    if minimal:
        response.headers["Preference-Applied"] = "return=minimal"
    client, _ = _client(response, monkeypatch)
    assert client.submit_transaction(WIRE) is None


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
        _submission_hash_hex(receipt)


def test_transaction_submission_rejects_zero_signature(monkeypatch):
    receipt = transaction_receipt_fixture()["receipt"]
    receipt["signature"] = "00" * 64
    client, _ = _client(_response(receipt), monkeypatch)
    with pytest.raises(ValueError, match="signature must not be all zero"):
        client.submit_transaction(WIRE)
    with pytest.raises(NexusAppError, match="signature must not be all zero"):
        _submission_hash_hex(receipt)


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
