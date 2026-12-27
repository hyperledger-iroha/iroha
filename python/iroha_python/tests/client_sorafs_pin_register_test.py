from __future__ import annotations

from types import SimpleNamespace
from unittest.mock import Mock

import pytest
import requests
from iroha_torii_client.errors import ToriiUnavailableError

from iroha_python import SorafsPinRegisterResponse, ToriiClient

from .helpers import RecordingSession, StubResponse, signed_transaction_fixture

WIRE, HASH = signed_transaction_fixture()
ENVELOPE = SimpleNamespace(signed_transaction_versioned=WIRE, hash=bytes.fromhex(HASH))
ADMISSION = {"status": "submitted", "tx_hash_hex": HASH, "manifest_digest_hex": "b" * 64}


def _client(session: requests.Session) -> ToriiClient:
    return ToriiClient(
        "http://torii.example", session=session, chain_discriminant=753,
        max_retries=2, retry_on_methods=["POST"], retry_on_status=[503], backoff_initial=0,
    )


def test_pin_register_posts_only_versioned_signed_transaction() -> None:
    session = RecordingSession(StubResponse(202, ADMISSION))
    client = _client(session)

    admission = client.register_sorafs_pin_manifest(ENVELOPE)

    assert admission == SorafsPinRegisterResponse(**ADMISSION)
    assert len(session.calls) == 1
    call = session.calls[0]
    assert str(call["url"]).endswith("/v1/sorafs/pin/register")
    assert call["data"] == WIRE
    assert call["headers"] == {
        "Content-Type": "application/x-norito",
        "Accept": "application/json",
    }


def test_pin_register_rejects_pre_finality_fee_claim() -> None:
    client = _client(RecordingSession(StubResponse(202, {**ADMISSION, "pin_fee": "1"})))

    with pytest.raises(TypeError, match="must contain only"):
        client.register_sorafs_pin_manifest(ENVELOPE)


def test_pin_register_rejects_transaction_hash_without_iroha_marker() -> None:
    client = _client(RecordingSession(StubResponse(202, {**ADMISSION, "tx_hash_hex": "a" * 64})))

    with pytest.raises(ValueError, match="must match .*canonical Iroha HashOf marker"):
        client.register_sorafs_pin_manifest(ENVELOPE)


@pytest.mark.parametrize("lost", [True, False])
def test_pin_register_never_replays_an_uncertain_post(lost: bool) -> None:
    session = requests.Session()
    request = Mock(return_value=StubResponse(503), side_effect=requests.ReadTimeout() if lost else None)
    session.request = request
    with pytest.raises(requests.ReadTimeout if lost else ToriiUnavailableError) as failure:
        _client(session).register_sorafs_pin_manifest(ENVELOPE)
    request.assert_called_once()
    assert request.call_args.kwargs["stream"]
    assert not request.call_args.kwargs["allow_redirects"]
    assert failure.value.signed_transaction_hash_hex == HASH


@pytest.mark.parametrize("problem", ["wire", "hash", "hook"])
def test_pin_register_rejects_invalid_inputs_before_dispatch(problem: str) -> None:
    session = RecordingSession(StubResponse(202, ADMISSION))
    client = _client(session)
    envelope = SimpleNamespace(**vars(ENVELOPE))
    if problem == "wire":
        envelope.signed_transaction_versioned = WIRE + b"\0"
    elif problem == "hash":
        envelope.hash = bytes.fromhex("cd" * 32)
    else:
        session.hooks["response"].append(lambda response: response)
    with pytest.raises(ValueError):
        client.register_sorafs_pin_manifest(envelope)
    assert not session.calls


@pytest.mark.parametrize("problem", [
    "transaction", "rejection", "location", "history", "media", "duplicate", "oversize",
    "x-iroha-entrypoint-hash", "x-iroha-signed-transaction-hash",
])
def test_pin_register_binds_one_bounded_response_to_the_signed_transaction(problem: str) -> None:
    response = StubResponse(202, {
        **ADMISSION, "tx_hash_hex": "cd" * 32 if problem == "transaction" else HASH,
    })
    response.close = Mock()
    if problem == "rejection":
        response.headers["x-iroha-reject-code"] = ""
    elif problem == "location":
        response.url = "http://torii.example/elsewhere"
    elif problem == "history":
        response.history = [StubResponse(307)]
    elif problem == "media":
        response.headers["Content-Type"] = "text/plain"
    elif problem == "duplicate":
        response._content = b'{"status":"rejected",' + response.content[1:]
    elif problem == "oversize":
        response._content = b" " * (1024 * 1024) + response.content
    elif problem.startswith("x-"):
        response.headers[problem] = "cd" * 32
    session = RecordingSession(response)
    with pytest.raises(RuntimeError) as failure:
        _client(session).register_sorafs_pin_manifest(ENVELOPE)
    assert failure.value.signed_transaction_hash_hex == HASH
    assert len(session.calls) == 1
    response.close.assert_called_once()


def test_generic_signed_transaction_submission_remains_available() -> None:
    signed_transaction, hash_hex = signed_transaction_fixture()
    response = StubResponse(202, None)
    response.headers["x-iroha-entrypoint-hash"] = hash_hex
    response.headers["x-iroha-signed-transaction-hash"] = hash_hex
    session = RecordingSession(response)
    client = ToriiClient("http://torii.example", session=session, max_retries=0, chain_discriminant=753)
    client._ensure_data_model_validation = lambda: None  # type: ignore[method-assign]

    client.submit_transaction(signed_transaction)

    assert len(session.calls) == 1
    call = session.calls[0]
    assert call["method"] == "POST"
    assert str(call["url"]).endswith("/v1/pipeline/transactions")
    assert call["data"] == signed_transaction
    assert call["headers"]["Content-Type"] == "application/x-norito"
