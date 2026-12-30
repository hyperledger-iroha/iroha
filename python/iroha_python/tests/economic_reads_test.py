"""Economic reads through the full client, whose refusals may arrive as Norito."""

from __future__ import annotations

import io
import json
from pathlib import Path

import pytest
import requests
from iroha_torii_client.client import ToriiCanonicalRequestAuth
from iroha_torii_client.errors import ToriiError

from iroha_python.client import ToriiClient

from .helpers import RecordingSession

_FIXTURES = Path(__file__).resolve().parents[3] / "fixtures"
_READS = json.loads((_FIXTURES / "governance/economic_reads_v1.json").read_bytes())
_ERRORS = json.loads((_FIXTURES / "torii/error_envelope_details_v1.json").read_bytes())
_NORITO = "application/x-norito"


def _read_order(status: int, body: bytes) -> tuple[RecordingSession, bytes]:
    response = requests.Response()
    response.status_code = status
    response.headers.update({"Content-Type": _NORITO, "Content-Length": str(len(body))})
    response.raw = io.BytesIO(body)
    session = RecordingSession(response)
    client = ToriiClient("https://torii.example", session=session, chain_discriminant=753)
    auth = ToriiCanonicalRequestAuth(
        network_id=_READS["network_id"],
        account_id=_READS["account_id"],
        signer=lambda _message: bytes([0x44]) * 64,
        timestamp_ms=4_102_444_801_000,
        nonce="python-economic-read-test",
        public_key=bytes(32),
    )
    return session, client.get_economic_order_wire_v1(_READS["id"], canonical_auth=auth)


def test_an_economic_read_returns_the_original_frame() -> None:
    frame = bytes.fromhex(next(row["frame_hex"] for row in _READS["reads"] if row["name"] == "order"))
    session, body = _read_order(200, frame)
    assert body == frame
    assert len(session.calls) == 1


def test_a_norito_refusal_keeps_its_code_and_details() -> None:
    row = next(row for row in _ERRORS["decoded"] if row["name"] == "proof_rate_limited")
    with pytest.raises(ToriiError) as raised:
        _read_order(429, bytes.fromhex(row["norito_hex"]))
    error = raised.value
    assert (error.status, error.code, error.message) == (429, row["code"], row["message"])
    assert error.details == row["details"]
