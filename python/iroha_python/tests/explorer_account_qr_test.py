"""The Python client and lower-level Torii SDK share the exact account QR response."""

import json
from pathlib import Path
from urllib.parse import quote

import pytest

from iroha_python import ExplorerAccountQr, ToriiClient
from iroha_torii_client.client import ExplorerAccountQr as ToriiQr

from .client_expensive_query_test_support import authenticated_query_client
from .helpers import RecordingSession, StubResponse


def _sample() -> dict:
    path = Path(__file__).resolve().parents[3] / "fixtures/account/id_commitment_qr_vectors.json"
    vectors = json.loads(path.read_text(encoding="utf-8"))
    sample = vectors["svg_sample"]
    symbol = next(
        row for row in vectors["symbols"]
        if row["case_id"] == sample["case_id"] and row["sentinel"] == sample["sentinel"]
    )
    return {
        "canonical_id": symbol["literal"], "literal": symbol["literal"],
        "network_prefix": 753, "error_correction": "M", "modules": 192,
        "qr_version": symbol["version"], "svg": sample["svg"],
    }


def test_account_qr_clients_bind_the_same_wire_contract() -> None:
    payload = _sample()
    account = payload["canonical_id"]
    session = RecordingSession(StubResponse(payload=payload))
    client = ToriiClient("https://torii.example", session=session, chain_discriminant=753)
    assert ExplorerAccountQr is ToriiQr
    assert client.get_explorer_account_qr(account) == payload
    assert client.get_explorer_account_qr_typed(account) == ExplorerAccountQr(**payload)
    assert len(session.calls) == 2
    assert all(call["url"].endswith(f"/accounts/{quote(account, safe='')}/qr") for call in session.calls)


def test_account_qr_uses_configured_account_auth() -> None:
    payload = _sample()
    session = RecordingSession(StubResponse(payload=payload))
    client = authenticated_query_client(session)
    assert client.get_explorer_account_qr_typed(payload["canonical_id"]) == ExplorerAccountQr(**payload)
    assert len(session.calls) == 1
    assert "X-Iroha-Signature" in session.calls[0]["headers"]


def test_account_qr_rejects_alias_network_and_response_mismatch() -> None:
    payload = _sample()
    account = payload["canonical_id"]
    session = RecordingSession(StubResponse(payload={**payload, "literal": account + " "}))
    client = ToriiClient("https://torii.example", session=session, chain_discriminant=753)
    for selector in ("operator@public", "test" + account[4:]):
        with pytest.raises(ValueError):
            client.get_explorer_account_qr(selector)
    assert not session.calls
    with pytest.raises(ValueError, match="requested account"):
        client.get_explorer_account_qr(account)
    with pytest.raises(ValueError, match="requested account"):
        client.get_explorer_account_qr_typed(account)
