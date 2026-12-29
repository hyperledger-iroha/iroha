"""The two reads of a Kaigi call: the public view and an account's own standing."""

from __future__ import annotations

import json
from typing import Any

import pytest
import requests
from iroha_torii_client.client import canonical_network_request_signature_message
from iroha_torii_client.errors import (
    ToriiError,
    ToriiForbiddenError,
    ToriiNotFoundError,
    ToriiUnauthorizedError,
)

from iroha_python import (
    KaigiCallInstanceV1,
    KaigiCallStateV1,
    KaigiCallViewV1,
    KaigiIdV1,
    KaigiParticipationV1,
    KaigiProofErrorCodeV1,
    KaigiProofErrorV1,
    NetworkId,
    ToriiClient,
)
from iroha_python.client import LocalSigningContext, ToriiCanonicalRequestAuth

NETWORK = NetworkId.parse(
    "hash:32C903E5B3497E34C2B844EBFE8A39C19E6CF8F95D44C1FFB8BA9DCB42F91149#A2F0"
)
MEMBER = "soraQｺK1ｽevヰhﾄヰKｱCﾀpFﾊsｾW3mヱSPJﾚqｦﾖｾB2ﾉｿWeﾔﾊhpﾒfQqﾓｷScｺｽｶdﾜﾖｽﾇﾂYQFBX1"
HOST = "soraQﾌﾛﾇ5ﾊ1r8LﾋNyZﾎtヰEﾈﾀﾜヰﾍﾚﾜｹｸ3kDNBﾏﾊ3wﾘﾘpﾄﾈﾆBAﾜEbtﾔﾐDTﾗpnｳ3ｴDSWJ6B3"
CALL_ID = KaigiIdV1("wonderland.universal", "朝会:team/1")
CALL_URL = (
    "https://torii.example/v1/kaigi/calls/wonderland.universal%3A%E6%9C%9D%E4%BC%9A%3Ateam%2F1"
)
URL = f"{CALL_URL}/participation"
TIMESTAMP_MS = 4_102_444_801_000
NONCE = "python-kaigi-participation"
ROOT = bytes([0xAB]) * 32
COMMITMENT = bytes([5]) + bytes(31)


class StreamedResponse(requests.Response):
    """A response whose body is still unread."""

    def __init__(self, status: int, body: bytes) -> None:
        super().__init__()
        self.status_code = status
        self.headers["Content-Type"] = "application/json"
        self.body = body
        self.closed = False

    def iter_content(self, chunk_size: int | None = 1, decode_unicode: bool = False) -> Any:
        yield self.body

    def close(self) -> None:
        self.closed = True


class RecordingSession(requests.Session):
    def __init__(self, response: StreamedResponse) -> None:
        super().__init__()
        self.response = response
        self.requests: list[requests.PreparedRequest] = []

    def send(self, request: requests.PreparedRequest, **kwargs: Any) -> requests.Response:
        self.requests.append(request)
        self.response.url = str(request.url)
        return self.response


def typed(**changes: Any) -> dict[str, Any]:
    return {
        "call_id": str(CALL_ID),
        "privacy_mode": "transparent",
        "status": "active",
        "expires_at_ms": 1_700_000_600_000,
        "is_host": False,
        "active": True,
        "admission_granted": False,
        "original_account_id": MEMBER,
        "host_account_id": HOST,
        "roster_root_hex": ROOT.hex(),
        "instance_hex": ROOT.hex(),
        "segments_recorded": 0,
        **changes,
    }


def baseline(**changes: Any) -> dict[str, Any]:
    body = typed(
        **{
            "privacy_mode": "private",
            "sequence": 3,
            "active_commitment_hex": COMMITMENT.hex(),
            "segments_recorded": 2,
            **changes,
        }
    )
    del body["instance_hex"]
    return body


def client(session: RecordingSession) -> ToriiClient:
    return ToriiClient(
        "https://torii.example",
        session=session,
        local_signing_context=LocalSigningContext(NETWORK),
        chain_discriminant=753,
    )


def read(
    body: dict[str, Any] | bytes, *, status: int = 200, signed: list[bytes] | None = None,
    requested: list[requests.PreparedRequest] | None = None, **options: Any,
) -> KaigiParticipationV1:
    raw = body if isinstance(body, bytes) else json.dumps(body).encode("utf-8")
    session = RecordingSession(StreamedResponse(status, raw))

    def sign(message: bytes) -> bytes:
        if signed is not None:
            signed.append(message)
        return bytes([0x44]) * 64

    auth = ToriiCanonicalRequestAuth(
        network_id=NETWORK.literal,
        account_id=MEMBER,
        signer=sign,
        timestamp_ms=TIMESTAMP_MS,
        nonce=NONCE,
        public_key=bytes(32),
    )
    try:
        return client(session).get_kaigi_call_participation(CALL_ID, canonical_auth=auth, **options)
    finally:
        assert session.response.closed == bool(session.requests)
        if requested is not None:
            requested.extend(session.requests)


def read_call(
    body: dict[str, Any], *, status: int = 200,
    requested: list[requests.PreparedRequest] | None = None,
) -> KaigiCallViewV1:
    session = RecordingSession(StreamedResponse(status, json.dumps(body).encode("utf-8")))
    try:
        return client(session).get_kaigi_call(CALL_ID)
    finally:
        assert session.response.closed
        if requested is not None:
            requested.extend(session.requests)


def assert_invalid(action: Any) -> None:
    with pytest.raises(KaigiProofErrorV1) as refused:
        action()
    assert refused.value.code is KaigiProofErrorCodeV1.INVALID_STATEMENT


def test_read_is_one_signed_get_of_one_path_segment() -> None:
    signed: list[bytes] = []
    requested: list[requests.PreparedRequest] = []
    participation = read(baseline(), signed=signed, requested=requested)

    assert participation.call_id == CALL_ID
    assert len(requested) == len(signed) == 1
    request = requested[0]
    assert (request.method, request.url, request.body) == ("GET", URL, None)
    assert request.headers["X-Iroha-Timestamp-Ms"] == str(TIMESTAMP_MS)
    assert request.headers["X-Iroha-Nonce"] == NONCE
    for name in ("X-Iroha-Account", "X-Iroha-Signature", "X-Iroha-Public-Key"):
        assert request.headers[name]
    assert signed[0] == canonical_network_request_signature_message(
        NETWORK.literal, "GET", URL.removeprefix("https://torii.example"), b"",
        timestamp_ms=TIMESTAMP_MS, nonce=NONCE,
    )


def test_baseline_private_call_yields_its_proof_state() -> None:
    joined = read(baseline())
    assert (joined.original_account_id, joined.status) == (MEMBER, "active")
    assert (joined.is_active, joined.is_host, joined.admission_granted) == (True, False, False)
    assert joined.call_state() == KaigiCallStateV1(
        network_id=NETWORK, call_id=CALL_ID, host_id=HOST, subject_id=MEMBER,
        participation_sequence=3, authorization_root=ROOT, segment_index=2,
        active_commitment=COMMITMENT,
    )

    body = baseline(active=False, admission_granted=True, sequence=1)
    del body["host_account_id"], body["active_commitment_hex"]
    invited = read(body)
    assert invited.admission_granted
    assert invited.call_state(host_id=HOST).active_commitment is None
    assert_invalid(invited.call_state)


def test_private_call_state_requires_a_sequence() -> None:
    body = baseline(sequence=None)
    assert_invalid(read(body).call_state)
    del body["sequence"]
    assert_invalid(read(body).call_state)


def test_typed_call_yields_its_instance() -> None:
    for privacy in ("transparent", "private"):
        participation = read(typed(privacy_mode=privacy))
        assert participation.call_instance() == KaigiCallInstanceV1(NETWORK, CALL_ID, ROOT)
        assert participation.deposit is None
    assert_invalid(read(baseline()).call_instance)
    ended = read(typed(status="ended", active=False))
    assert ended.status == "ended"
    assert_invalid(ended.call_state)


@pytest.mark.parametrize(
    "changes",
    [
        {"call_id": "wonderland.universal:other"},
        {"original_account_id": HOST},
        {"original_account_id": "alice@universal"},
        {"original_account_id": None},
        {"status": "paused"},
        {"is_host": "false"},
    ],
)
def test_answer_for_another_call_or_account_is_refused(changes: dict[str, Any]) -> None:
    assert_invalid(lambda: read(baseline(**changes)))


def test_refusal_names_the_account_that_the_answer_named() -> None:
    with pytest.raises(KaigiProofErrorV1) as refused:
        read(baseline(original_account_id=HOST))
    assert refused.value.code is KaigiProofErrorCodeV1.INVALID_STATEMENT
    assert refused.value.named_account_id == HOST
    assert str(refused.value) == (
        f"the call knows this member as {HOST}; "
        "pass it as the original account if it is a former ID of yours"
    )

    with pytest.raises(KaigiProofErrorV1) as refused:
        read(baseline(call_id="wonderland.universal:other", original_account_id=HOST))
    assert refused.value.named_account_id is None


def test_rekeyed_account_names_the_identity_it_was_created_with() -> None:
    body = baseline(original_account_id=HOST, is_host=True, sequence=0)
    participation = read(body, original_account_id=HOST)
    assert participation.original_account_id == HOST
    assert participation.call_state().is_host

    requested: list[requests.PreparedRequest] = []
    with pytest.raises(ValueError):
        read(body, original_account_id="alice@universal", requested=requested)
    assert requested == []


@pytest.mark.parametrize(
    ("status", "expected"),
    [(401, ToriiUnauthorizedError), (403, ToriiForbiddenError), (404, ToriiNotFoundError)],
)
def test_missing_call_and_refused_signature_differ(status: int, expected: type[ToriiError]) -> None:
    with pytest.raises(expected) as refused:
        read({}, status=status)
    assert refused.value.status == status


def test_oversized_answer_is_refused() -> None:
    with pytest.raises(ValueError, match="exceeds its byte limit"):
        read(baseline(padding="x" * 65_536))


def test_call_view_is_one_unsigned_get_of_the_requested_call() -> None:
    body = {
        "call_id": str(CALL_ID),
        "status": "active",
        "metadata": {"weight": 0.5},
        "roster_root_hex": bytes(31).hex() + "01",
        "instance_hex": ROOT.hex(),
    }
    requested: list[requests.PreparedRequest] = []
    call = read_call(body, requested=requested)
    assert (call.call_id, call.status, call.tariff) == (CALL_ID, "active", None)
    assert call.call_instance() == KaigiCallInstanceV1(NETWORK, CALL_ID, ROOT)
    (request,) = requested
    assert (request.method, request.url, request.body) == ("GET", CALL_URL, None)
    assert not [name for name in request.headers if name.startswith("X-Iroha-")]

    for changes in (
        {"call_id": "wonderland.universal:other"},
        {"status": "paused"},
        {"status": None},
        {"tariff": None},
        {"instance_hex": None},
    ):
        assert_invalid(lambda changes=changes: read_call({**body, **changes}))
    assert_invalid(lambda: read_call({}))
    with pytest.raises(ToriiNotFoundError):
        read_call({}, status=404)


def test_call_id_text_round_trips() -> None:
    assert KaigiIdV1.parse(str(CALL_ID)) == CALL_ID
    with pytest.raises(ValueError):
        KaigiIdV1.parse("wonderland.universal")
