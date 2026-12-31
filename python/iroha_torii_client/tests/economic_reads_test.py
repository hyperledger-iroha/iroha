"""Signed economic reads against frames produced by the Rust encoder."""

from __future__ import annotations

import json
from dataclasses import replace
from pathlib import Path
from typing import Any, Callable

import pytest
import requests
from iroha_torii_client._account_id import decode_account_id_norito, encode_i105_account_id
from iroha_torii_client.client import (
    ToriiCanonicalRequestAuth,
    ToriiClient,
    canonical_network_request_signature_message,
)
from iroha_torii_client.economic_reads import ECONOMIC_READ_MAX_BYTES_V1
from iroha_torii_client.errors import ToriiError
from iroha_torii_client.norito_frame import encode_norito_frame

_ROOT = Path(__file__).resolve().parents[3]
_FIXTURE = json.loads((_ROOT / "fixtures/governance/economic_reads_v1.json").read_bytes())
_READS = {row["name"]: row for row in _FIXTURE["reads"]}
_ID, _CASE = _FIXTURE["id"], _FIXTURE["case_id"]
_NORITO = "application/x-norito"
_METHODS: dict[str, tuple[str, tuple[str, ...]]] = {
    "facility": ("get_economic_facility_wire_v1", (_ID,)),
    "mandate": ("get_economic_mandate_wire_v1", (_ID,)),
    "order": ("get_economic_order_wire_v1", (_ID,)),
    "receipt": ("get_economic_receipt_wire_v1", (_ID,)),
    "petition": ("get_economic_petition_wire_v1", (_ID, _CASE)),
    "participation": ("get_economic_participation_wire_v1", (_ID,)),
    "own_participation": ("get_own_economic_participation_wire_v1", (_ID,)),
}


class _Response(requests.Response):
    """A streamed response that counts reads and closes."""

    def __init__(self, body: bytes, *, status: int = 200, headers: Any = None) -> None:
        super().__init__()
        self.status_code = status
        self.headers["Content-Type"] = _NORITO
        self.headers["Content-Length"] = str(len(body))
        for name, value in (headers or {}).items():
            self.headers.pop(name, None)
            if value is not None:
                self.headers[name] = value
        self.body = body
        self.reads = 0
        self.closes = 0

    def iter_content(self, chunk_size: Any = 1, decode_unicode: bool = False) -> Any:
        self.reads += 1
        middle = len(self.body) // 2
        yield self.body[:middle]
        yield self.body[middle:]

    def close(self) -> None:
        self.closes += 1


class _Session(requests.Session):
    """Capture each prepared request in place of the network."""

    def __init__(self, response: _Response) -> None:
        super().__init__()
        self.response = response
        self.calls: list[tuple[requests.PreparedRequest, dict[str, Any]]] = []

    def send(self, request: requests.PreparedRequest, **kwargs: Any) -> requests.Response:
        self.calls.append((request, kwargs))
        return self.response


def _auth(messages: list[bytes] | None = None) -> ToriiCanonicalRequestAuth:
    def sign(message: bytes) -> bytes:
        if messages is not None:
            messages.append(message)
        return bytes([0x44]) * 64

    return ToriiCanonicalRequestAuth(
        network_id=_FIXTURE["network_id"],
        account_id=_FIXTURE["account_id"],
        signer=sign,
        timestamp_ms=4_102_444_801_000,
        nonce="python-economic-read-test",
        public_key=bytes(32),
    )


def _bound(name: str, response: _Response) -> tuple[Callable[..., bytes], tuple[str, ...], _Session]:
    session = _Session(response)
    method, args = _METHODS[name]
    return getattr(ToriiClient("https://node.test", session=session), method), args, session


def _frame(name: str) -> bytes:
    return bytes.fromhex(_READS[name]["frame_hex"])


def test_the_fixture_covers_every_method() -> None:
    assert list(_READS) == list(_METHODS)
    covered = {(row["name"], row["identity"]) for row in _FIXTURE["foreign"]}
    expected = {(name, identity) for name in _METHODS for identity in ("network", "subject")}
    assert covered == expected | {
        ("petition", "case"),
        ("facility", "account"),
        ("own_participation", "account"),
    }


@pytest.mark.parametrize("name", _METHODS)
def test_reads_sign_the_exact_path_and_return_the_original_frame(name: str) -> None:
    response = _Response(_frame(name))
    read, args, session = _bound(name, response)
    messages: list[bytes] = []
    assert read(*args, canonical_auth=_auth(messages)) == _frame(name)
    ((request, options),) = session.calls
    path = _READS[name]["path"]
    assert (request.method, request.url, request.body) == ("GET", f"https://node.test{path}", None)
    assert request.headers["Accept"] == _NORITO
    assert request.headers["Accept-Encoding"] == "identity"
    assert request.headers["Cache-Control"] == "no-store"
    assert (options["stream"], options["allow_redirects"]) == (True, False)
    assert messages == [
        canonical_network_request_signature_message(
            network_id=_FIXTURE["network_id"],
            method="GET",
            path=path,
            body=b"",
            timestamp_ms=4_102_444_801_000,
            nonce="python-economic-read-test",
        )
    ]
    assert response.closes == 1


@pytest.mark.parametrize("name", _METHODS)
def test_reads_need_a_signer_and_exact_ids(name: str) -> None:
    read, args, session = _bound(name, _Response(_frame(name)))
    with pytest.raises(TypeError):
        read(*args)
    with pytest.raises(ValueError, match="canonical_auth is required"):
        read(*args, canonical_auth=None)
    bad_ids: tuple[Any, ...] = (
        _ID.upper(), "0x" + _ID, _ID + " ", _ID[2:], _ID + "/me", "", bytes(32), None,
    )
    for position in range(len(args)):
        for bad in bad_ids:
            changed = [*args]
            changed[position] = bad
            with pytest.raises(ValueError, match="64 lowercase hexadecimal"):
                read(*changed, canonical_auth=_auth())
    assert session.calls == []


@pytest.mark.parametrize(
    "row", _FIXTURE["foreign"], ids=lambda row: f"{row['name']}-{row['identity']}"
)
def test_reads_refuse_a_foreign_identity(row: dict[str, str]) -> None:
    read, args, _ = _bound(row["name"], _Response(bytes.fromhex(row["frame_hex"])))
    expected = "another network" if row["identity"] == "network" else "another record"
    with pytest.raises(ValueError, match=expected):
        read(*args, canonical_auth=_auth())


@pytest.mark.parametrize("name, padding", [("facility", 8), ("own_participation", 0)])
def test_private_reads_bind_the_signer_of_the_request(name: str, padding: int) -> None:
    other = next(
        row for row in _FIXTURE["foreign"] if (row["name"], row["identity"]) == (name, "account")
    )
    read, args, _ = _bound(name, _Response(bytes.fromhex(other["frame_hex"])))
    # The account field follows network, height and facility in the payload.
    start = 40 + padding + 33 + 9 + 65
    account = decode_account_id_norito(bytes.fromhex(other["frame_hex"])[start + 1 : start + 59])
    literal = encode_i105_account_id(account, _FIXTURE["chain_discriminant"])
    assert literal != _FIXTURE["account_id"]
    frame = read(*args, canonical_auth=replace(_auth(), account_id=literal))
    assert frame == bytes.fromhex(other["frame_hex"])


@pytest.mark.parametrize("name", _METHODS)
def test_reads_refuse_every_other_record_type(name: str) -> None:
    for other in _METHODS:
        if other == name:
            continue
        read, args, _ = _bound(name, _Response(_frame(other)))
        with pytest.raises(ValueError, match="schema hash"):
            read(*args, canonical_auth=_auth())


def test_reads_refuse_damaged_frames() -> None:
    frame = _frame("order")
    flipped = frame[:-1] + bytes((frame[-1] ^ 1,))
    record = _READS["order"]["record"]
    short = encode_norito_frame(frame[40:70], type_name=record, flags=0x02)
    no_height = bytearray(frame[40:])
    no_height[33] = 7
    wrong_height = encode_norito_frame(bytes(no_height), type_name=record, flags=0x02)
    for body, expected in (
        (flipped, "CRC64"),
        (frame + b"\0", "trailing bytes|padding"),
        (frame[:-1], "exceeds the available"),
        (frame[:20], "shorter than"),
        (frame[:40] + bytes(8) + frame[40:], "alignment padding"),
        (frame[:39] + b"\0" + frame[40:], "layout flags"),
        (short, "another network|no block height"),
        (wrong_height, "no block height"),
    ):
        read, args, _ = _bound("order", _Response(body))
        with pytest.raises(ValueError, match=expected):
            read(*args, canonical_auth=_auth())


@pytest.mark.parametrize(
    ("headers", "expected"),
    [
        ({"Content-Type": "application/json"}, "Content-Type"),
        ({"Content-Type": f"{_NORITO}; version=1"}, "Content-Type"),
        ({"Content-Type": None}, "Content-Type"),
        ({"Content-Encoding": "gzip"}, "Content-Encoding"),
        ({"Content-Length": "3"}, "Content-Length"),
        ({"Content-Length": str(ECONOMIC_READ_MAX_BYTES_V1 + 1)}, "byte limit"),
    ],
)
def test_reads_refuse_transformed_responses(headers: dict[str, Any], expected: str) -> None:
    response = _Response(_frame("order"), headers=headers)
    read, args, _ = _bound("order", response)
    with pytest.raises(ValueError, match=expected):
        read(*args, canonical_auth=_auth())
    assert response.closes == 1


def test_reads_stop_at_the_byte_limit_without_a_declared_length() -> None:
    body = bytes(ECONOMIC_READ_MAX_BYTES_V1 + 1)
    read, args, _ = _bound("order", _Response(body, headers={"Content-Length": None}))
    with pytest.raises(ValueError, match="byte limit"):
        read(*args, canonical_auth=_auth())
    read, args, _ = _bound("order", _Response(b""))
    with pytest.raises(ValueError, match="shorter than"):
        read(*args, canonical_auth=_auth())


@pytest.mark.parametrize("status", [307, 403, 404, 503])
def test_reads_report_refusals_once(status: int) -> None:
    body = b'{"code":"refused","message":"signer cannot read this record"}'
    response = _Response(body, status=status, headers={"Content-Type": "application/json"})
    read, args, session = _bound("receipt", response)
    with pytest.raises(ToriiError) as caught:
        read(*args, canonical_auth=_auth())
    assert (caught.value.status, caught.value.code) == (status, "refused")
    assert len(session.calls) == 1
