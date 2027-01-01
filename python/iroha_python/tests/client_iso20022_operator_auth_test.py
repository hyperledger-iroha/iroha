"""Focused exact-operator-auth tests for the existing ISO 20022 SDK methods."""

from __future__ import annotations

import base64
import hashlib
import json
from typing import Any

import pytest
import requests
from iroha_torii_client.client import canonical_request_message
from requests.adapters import HTTPAdapter

from iroha_python import IsoSubmissionRecord, NetworkId, OperatorSigningContext, ToriiClient
from iroha_python.crypto import Ed25519KeyPair

NETWORK_BYTES = bytes([0xA5]) * 32
NETWORK_ID = NetworkId.from_bytes(NETWORK_BYTES)
KEY_PAIR = Ed25519KeyPair.from_private_key(bytes([0x0B]) * 32)


def response(status: int, payload: object | None = None) -> requests.Response:
    result = requests.Response()
    result.status_code = status
    result._content = b"" if payload is None else json.dumps(payload).encode("utf-8")
    result._content_consumed = True
    if payload is not None:
        result.headers["Content-Type"] = "application/json"
    return result


class RecordingSession(requests.Session):
    """Requests session with real adapter policy and deterministic responses."""

    def __init__(self, responses: list[requests.Response]) -> None:
        super().__init__()
        self.responses = list(responses)
        self.calls: list[dict[str, Any]] = []

    def request(self, method: str | bytes, url: str | bytes, **kwargs: Any) -> requests.Response:
        self.calls.append({"method": method, "url": url, **kwargs})
        if not self.responses:
            raise AssertionError("unexpected ISO HTTP request")
        return self.responses.pop(0)


def context() -> OperatorSigningContext:
    return OperatorSigningContext(NETWORK_ID, KEY_PAIR)


def test_iso_submission_signs_exact_network_query_and_body_once() -> None:
    session = RecordingSession([response(202, {"message_id": "signed-1", "status": "Accepted"})])
    client = ToriiClient(
        "https://torii.example",
        session=session,
        operator_signing_context=context(),
        max_retries=5,
        retry_on_methods=["POST"],
        retry_on_status=[503],
        chain_discriminant=753,
    )
    body = b"<Document><MsgId>signed-1</MsgId></Document>"

    client.submit_iso_pacs008(body, profile="swift-cbpr-plus")

    assert len(session.calls) == 1
    call = session.calls[0]
    assert call["method"] == "POST"
    assert call["url"] == ("https://torii.example/v1/iso20022/pacs008?profile=swift-cbpr-plus")
    assert call["params"] is None
    assert call["data"] == body
    assert call["allow_redirects"] is False
    headers = call["headers"]
    assert "X-Iroha-Iso-Profile" not in headers
    timestamp = headers["x-iroha-operator-timestamp-ms"]
    nonce = headers["x-iroha-operator-nonce"]
    signature = base64.b64decode(headers["x-iroha-operator-signature"], validate=True)
    request = canonical_request_message(
        "POST",
        "/v1/iso20022/pacs008?profile=swift-cbpr-plus",
        body,
    )
    message = b"".join(
        (
            b"iroha.operator.http-request.network.v1\0",
            NETWORK_BYTES,
            request,
            f"\n{timestamp}\n{nonce}".encode("ascii"),
        )
    )
    assert KEY_PAIR.verify(message, signature)
    foreign_query = message.replace(b"swift-cbpr-plus", b"foreign-profile")
    assert not KEY_PAIR.verify(foreign_query, signature)


def test_iso_operator_auth_is_mandatory_one_shot_and_rejects_retired_shapes() -> None:
    unsigned_session = RecordingSession([])
    unsigned = ToriiClient("https://torii.example", session=unsigned_session, chain_discriminant=753)
    with pytest.raises(ValueError, match="operator_signing_context"):
        unsigned.submit_iso_pacs008(b"<xml/>")
    assert unsigned_session.calls == []

    retry_session = RecordingSession([response(503, {"error": "unavailable"})])
    retrying = ToriiClient(
        "https://torii.example",
        session=retry_session,
        operator_signing_context=context(),
        max_retries=5,
        retry_on_methods=["POST"],
        retry_on_status=[503],
        chain_discriminant=753,
    )
    with pytest.raises(RuntimeError):
        retrying.submit_iso_pacs009(b"<xml/>")
    assert len(retry_session.calls) == 1

    retired_options = (
        {"auth_token": "retired-bearer"},
        {"api_token": "retired-api-token"},
        {"default_headers": {"X-Iroha-Account": "retired-app-auth"}},
        {"default_headers": {"X-Iroha-Iso-Profile": "legacy-profile"}},
        {"default_headers": {"X-Iroha-Operator-Nonce": "precomputed"}},
    )
    for options in retired_options:
        session = RecordingSession([])
        with pytest.raises(
            ValueError,
            match="canonical authentication headers|generated operator signing",
        ):
            client = ToriiClient(
                "https://torii.example",
                session=session,
                operator_signing_context=context(),
                **options,
                chain_discriminant=753,
            )
            client.get_iso_message_status("signed-1")
        assert session.calls == []


def test_iso_rejects_retrying_adapter_before_signing_or_dispatch() -> None:
    session = RecordingSession([])
    session.mount("https://", HTTPAdapter(max_retries=1))
    client = ToriiClient(
        "https://torii.example",
        session=session,
        operator_signing_context=context(),
        chain_discriminant=753,
    )

    with pytest.raises(ValueError, match="transport retries to be disabled"):
        client.get_iso_message_status("signed-1")
    assert session.calls == []


def test_iso_status_polls_use_fresh_operator_nonces() -> None:
    accepted = {"message_id": "poll-1", "status": "Accepted", "payload_hash": "ab" * 32}
    session = RecordingSession(
        [
            response(200, {"message_id": "poll-1", "status": "Pending", "pacs002_code": "PDNG"}),
            response(200, {**accepted, "transaction_hash": "11" * 32, "pacs002_code": "ACSP"}),
            response(200, {**accepted, "transaction_hash": "33" * 32, "pacs002_code": "ACSC"}),
        ]
    )
    client = ToriiClient(
        "https://torii.example",
        session=session,
        operator_signing_context=context(),
        chain_discriminant=753,
    )

    result = client.wait_for_iso_message_status(
        "poll-1",
        poll_interval=0.0,
        max_attempts=3,
    )

    assert result.status == "Accepted"
    assert result.pacs002_code == "ACSC"
    assert result.transaction_hash == "33" * 32
    assert len(session.calls) == 3
    nonces = [call["headers"]["x-iroha-operator-nonce"] for call in session.calls]
    assert len(set(nonces)) == 3
    assert all(call["allow_redirects"] is False for call in session.calls)


@pytest.mark.parametrize(
    ("submit", "status", "code", "resolve_on_accepted"),
    [
        (ToriiClient.submit_iso_pacs008_and_wait, "Accepted", "ACSP", True),
        (ToriiClient.submit_iso_pacs009_and_wait, "Rejected", "RJCT", False),
    ],
)
def test_iso_submit_and_wait_handles_early_acceptance_and_rejection(
    submit: Any, status: str, code: str, resolve_on_accepted: bool
) -> None:
    session = RecordingSession(
        [
            response(202, {"message_id": "poll-1", "status": "Pending"}),
            response(200, {"message_id": "poll-1", "status": status, "pacs002_code": code}),
        ]
    )
    client = ToriiClient(
        "https://torii.example",
        session=session,
        operator_signing_context=context(),
        chain_discriminant=753,
    )
    result = submit(
        client,
        b"<Document/>",
        wait={"max_attempts": 1, "resolve_on_accepted": resolve_on_accepted},
    )
    assert result.pacs002_code == code
    assert [call["method"] for call in session.calls] == ["POST", "GET"]


def test_iso_wait_rejects_another_message_before_notifying_the_caller() -> None:
    session = RecordingSession(
        [response(200, {"message_id": "other", "status": "Rejected", "pacs002_code": "RJCT"})]
    )
    client = ToriiClient(
        "https://torii.example",
        session=session,
        operator_signing_context=context(),
        chain_discriminant=753,
    )
    observed: list[Any] = []
    with pytest.raises(RuntimeError, match="message_id"):
        client.wait_for_iso_message_status(
            "poll-1", max_attempts=1, on_poll=lambda record, _: observed.append(record)
        )
    assert observed == []
    assert len(session.calls) == 1


@pytest.mark.parametrize(
    ("submit", "pin_at_submit"),
    [
        (ToriiClient.submit_iso_pacs008_and_wait, True),
        (ToriiClient.submit_iso_pacs009_and_wait, True),
        (ToriiClient.submit_iso_pacs008_and_wait, False),
        (None, False),
    ],
)
@pytest.mark.parametrize("replacement", [{"payload_hash": "cd" * 32}, {}, {"payload_hash": None}])
def test_iso_wait_rejects_changed_or_missing_payload_hash_before_callback(
    submit: Any, pin_at_submit: bool, replacement: dict[str, Any]
) -> None:
    pending = {"message_id": "reused", "status": "Pending"}
    original = {**pending, "payload_hash": hashlib.sha256(b"<Document/>").hexdigest()}
    responses = []
    if submit:
        responses.append(response(202, original if pin_at_submit else pending))
    if not pin_at_submit:
        responses.append(response(200, original))
    settled = {"message_id": "reused", "status": "Accepted", "pacs002_code": "ACSC"}
    responses.append(response(200, {**settled, **replacement}))
    session = RecordingSession(responses)
    client = ToriiClient(
        "https://torii.example",
        session=session,
        operator_signing_context=context(),
        chain_discriminant=753,
    )
    observed: list[str] = []
    wait: dict[str, Any] = {
        "max_attempts": 2,
        "poll_interval": 0,
        "on_poll": lambda record, _: observed.append(record.status),
    }
    with pytest.raises(RuntimeError, match="payload_hash"):
        if submit:
            submit(client, b"<Document/>", wait=wait)
        else:
            client.wait_for_iso_message_status("reused", **wait)
    assert observed == ([] if pin_at_submit else ["Pending"])
    assert not session.responses


@pytest.mark.parametrize("submit", [ToriiClient.submit_iso_pacs008, ToriiClient.submit_iso_pacs009])
def test_iso_submit_preserves_xml_and_checks_acknowledgement_hash(submit: Any) -> None:
    xml = "<Document>決済</Document>\n"
    digest = hashlib.sha256(xml.encode("utf-8")).hexdigest()
    receipt = {"message_id": "transfer", "status": "Pending", "payload_hash": digest}
    session = RecordingSession(
        [
            response(202, receipt),
            response(202, {**receipt, "payload_hash": "cd" * 32}),
        ]
    )
    client = ToriiClient(
        "https://torii.example",
        session=session,
        operator_signing_context=context(),
        chain_discriminant=753,
    )
    assert submit(client, xml) == receipt
    assert session.calls[0]["data"] == xml.encode("utf-8")
    with pytest.raises(RuntimeError, match="payload_hash"):
        submit(client, xml.encode("utf-8"))
    assert len(session.calls) == 2


@pytest.mark.parametrize(
    "submit", [ToriiClient.submit_iso_pacs008_and_wait, ToriiClient.submit_iso_pacs009_and_wait]
)
@pytest.mark.parametrize("valid", [False, True])
def test_iso_first_poll_hash_must_match_original_xml(submit: Any, valid: bool) -> None:
    xml = bytearray(b"<Document/>")
    digest = hashlib.sha256(xml).hexdigest()
    pending = {"message_id": "transfer", "status": "Pending"}
    settled = {
        "message_id": "transfer",
        "status": "Accepted",
        "pacs002_code": "ACSC",
        "payload_hash": digest if valid else "cd" * 32,
    }
    session = RecordingSession(
        [response(202, pending), response(200, pending), response(200, settled)]
    )
    client = ToriiClient(
        "https://torii.example",
        session=session,
        operator_signing_context=context(),
        chain_discriminant=753,
    )
    observed: list[str] = []

    def observe(record: IsoSubmissionRecord, _attempt: int) -> None:
        observed.append(record.status)
        xml.clear()

    wait = {"max_attempts": 2, "poll_interval": 0, "on_poll": observe}
    if valid:
        assert submit(client, xml, wait=wait).payload_hash == digest
        assert observed == ["Pending", "Accepted"]
    else:
        with pytest.raises(RuntimeError, match="payload_hash"):
            submit(client, xml, wait=wait)
        assert observed == ["Pending"]
    assert len(session.calls) == 3


@pytest.mark.parametrize(
    ("status", "code"), [("Accepted", "RJCT"), ("Rejected", "ACSC"), ("Pending", "ACSC")]
)
def test_iso_status_rejects_contradictory_codes_before_callback(status: str, code: str) -> None:
    record = {"message_id": "transfer", "status": status, "pacs002_code": code}
    session = RecordingSession([response(200, record)])
    client = ToriiClient(
        "https://torii.example",
        session=session,
        operator_signing_context=context(),
        chain_discriminant=753,
    )
    with pytest.raises(ValueError, match="pacs002_code"):
        client.wait_for_iso_message_status(
            "transfer",
            max_attempts=1,
            resolve_on_accepted=True,
            on_poll=lambda *_: pytest.fail("observed contradictory status"),
        )
    with pytest.raises(ValueError, match="pacs002_code"):
        IsoSubmissionRecord.from_payload(
            {"message_id": "transfer", "status": "Pending", "status_history": [record]},
            context="history",
        )


@pytest.mark.parametrize("message_id", ["other", " transfer "])
def test_iso_raw_status_rejects_another_message(message_id: str) -> None:
    session = RecordingSession([response(200, {"message_id": message_id, "status": "Accepted"})])
    client = ToriiClient(
        "https://torii.example",
        session=session,
        operator_signing_context=context(),
        chain_discriminant=753,
    )
    with pytest.raises(RuntimeError, match="message_id"):
        client.get_iso_message_status("transfer")


def test_iso_raw_reads_reject_duplicate_fields_and_oversized_replies() -> None:
    duplicate = response(200, {})
    duplicate._content = b'{"message_id":"transfer","status":"Rejected","status":"Accepted"}'
    oversized = response(202, {})
    oversized.headers["Content-Length"] = str(64 * 1024 * 1024 + 1)
    session = RecordingSession([duplicate, oversized])
    client = ToriiClient(
        "https://torii.example",
        session=session,
        operator_signing_context=context(),
        chain_discriminant=753,
    )
    with pytest.raises(RuntimeError, match="duplicate"):
        client.get_iso_message_status("transfer")
    with pytest.raises(RuntimeError, match="size bound"):
        client.submit_iso_pacs008(b"<Document/>")
    assert [call["stream"] for call in session.calls] == [True, True]


@pytest.mark.parametrize(
    ("field", "value"),
    [
        ("unexpected", True),
        ("max_attempts", 0),
        ("max_attempts", True),
        ("max_attempts", 1.5),
        ("poll_interval", -1),
        ("poll_interval", float("nan")),
        ("resolve_on_accepted", "false"),
        ("timeout", 0),
        ("timeout", float("inf")),
        ("on_poll", 1),
    ],
)
def test_invalid_iso_wait_options_fail_before_any_request(field: str, value: Any) -> None:
    session = RecordingSession([])
    client = ToriiClient(
        "https://torii.example",
        session=session,
        operator_signing_context=context(),
        chain_discriminant=753,
    )
    options = {field: value}
    for submit in (client.submit_iso_pacs008_and_wait, client.submit_iso_pacs009_and_wait):
        with pytest.raises((TypeError, ValueError), match=field):
            submit(b"<Document/>", wait=options)
    with pytest.raises((TypeError, ValueError), match=field):
        client.wait_for_iso_message_status("poll-1", **options)
    assert session.calls == []


def test_iso_change_reason_codes_are_whole_codes() -> None:
    status = {"message_id": "changes", "status": "Pending", "pacs002_code": "ACWC"}
    record = IsoSubmissionRecord.from_payload(
        {**status, "change_reason_codes": ["AC01", "AC02"]}, context="status"
    )
    assert record.change_reason_codes == ("AC01", "AC02")
    with pytest.raises(TypeError, match="change_reason_codes"):
        IsoSubmissionRecord.from_payload(
            {**status, "change_reason_codes": "AC01"}, context="status"
        )


def test_iso_status_exposes_pinned_participant_provenance() -> None:
    session = RecordingSession(
        [
            response(
                200,
                {
                    "message_id": "provenance-1",
                    "status": "Accepted",
                    "originator_participant_id": "originator-bank",
                    "counterparty_participant_id": "counterparty-bank",
                    "admitting_participant_id": "originator-bank",
                    "admitting_operator_key": "ed0120operator",
                    "pinned_profile_id": "generic-pacs008",
                    "pinned_signature_policy": "operator-request-v1",
                },
            )
        ]
    )
    client = ToriiClient(
        "https://torii.example",
        session=session,
        operator_signing_context=context(),
        chain_discriminant=753,
    )

    record = client.get_iso_message_status_typed("provenance-1")

    assert record is not None
    assert record.originator_participant_id == "originator-bank"
    assert record.counterparty_participant_id == "counterparty-bank"
    assert record.admitting_participant_id == "originator-bank"
    assert record.admitting_operator_key == "ed0120operator"
    assert record.pinned_profile_id == "generic-pacs008"
    assert record.pinned_signature_policy == "operator-request-v1"


def test_iso_status_preserves_schema_v3_replay_settlement_and_plan_fields() -> None:
    session = RecordingSession(
        [
            response(
                200,
                {
                    "message_id": "schema-v3",
                    "status": "Accepted",
                    "pacs002_code": "ACSC",
                    "profile_id": "generic-pacs008",
                    "message_type": "pacs.008",
                    "business_service": "swift.cbprplus.02",
                    "business_message_id": "BIZ-42",
                    "uetr": "123e4567-e89b-12d3-a456-426614174000",
                    "payload_hash": "11" * 32,
                    "reference_snapshot_id": "snapshot-7",
                    "embedded_signature_detected": True,
                    "status_history": [
                        {
                            "status": "Accepted",
                            "pacs002_code": "ACSP",
                            "updated_at_ms": 42,
                            "detail": "admitted",
                            "reason_code": None,
                        }
                    ],
                    "settlement_amount": "1250.00",
                    "settlement_currency": "USD",
                    "settlement_date": "2026-09-02",
                    "settlement_quantity": "25",
                    "settlement_movement_type": "DELIVERY",
                    "settlement_payment_type": "AGAINST_PAYMENT",
                    "security_instrument_id": "US0378331005",
                    "collateral_obligation_id": "COLL-42",
                    "collateral_original_amount": "1000",
                    "collateral_original_currency": "USD",
                    "collateral_original_instrument_id": "US0000000001",
                    "collateral_substitute_amount": "990",
                    "collateral_substitute_currency": "EUR",
                    "collateral_substitute_instrument_id": "EU0000000002",
                    "collateral_effective_date": "2026-09-03",
                    "collateral_substitution_type": "FULL",
                    "collateral_haircut": "0.01",
                    "collateral_reason_code": "SUBS",
                    "plan_execution_order": "1",
                    "plan_atomicity": "atomic",
                },
            )
        ]
    )
    client = ToriiClient(
        "https://torii.example",
        session=session,
        operator_signing_context=context(),
        chain_discriminant=753,
    )

    record = client.get_iso_message_status_typed("schema-v3")

    assert record is not None
    assert record.status == "Accepted"
    assert record.profile_id == "generic-pacs008"
    assert record.business_message_id == "BIZ-42"
    assert record.embedded_signature_detected is True
    assert record.status_history[0].status == "Accepted"
    assert record.status_history[0].pacs002_code == "ACSP"
    assert record.settlement_amount == "1250.00"
    assert record.security_instrument_id == "US0378331005"
    assert record.collateral_substitute_currency == "EUR"
    assert record.plan_execution_order == "1"
    assert record.plan_atomicity == "atomic"


@pytest.mark.parametrize(
    "profile",
    [" Swift-CBPR-Plus", "swift_cbpr_plus", "swift-"],
)
def test_iso_profiles_require_exact_catalog_identifiers(profile: str) -> None:
    session = RecordingSession([])
    client = ToriiClient(
        "https://torii.example",
        session=session,
        operator_signing_context=context(),
        chain_discriminant=753,
    )

    with pytest.raises(ValueError, match="canonical lowercase profile id"):
        client.submit_iso_pacs008(b"<xml/>", profile=profile)
    assert session.calls == []


@pytest.mark.parametrize("issue", ["params", "hooks", "normalized_adapter"])
@pytest.mark.parametrize("during_signing", [False, True])
def test_iso_submissions_recheck_one_shot_session_before_dispatch(
    issue: str, during_signing: bool
) -> None:
    session = RecordingSession([response(202, {"message_id": "pay", "status": "Accepted"})])
    signed = []

    def change_session() -> None:
        if issue == "params":
            session.params["profile"] = "different"
        elif issue == "hooks":
            session.hooks["response"].append(lambda reply, **_: reply)
        else:
            session.mount("https://torii.example:443/v1/", HTTPAdapter(max_retries=2))

    class Signer:
        public_key_multihash = KEY_PAIR.public_key_multihash

        def sign(self, message: bytes) -> bytes:
            signed.append(message)
            if during_signing:
                change_session()
            return KEY_PAIR.sign(message)

    client = ToriiClient(
        "https://torii.example:00443",
        session=session,
        operator_signing_context=OperatorSigningContext(NETWORK_ID, Signer()),
        chain_discriminant=753,
    )
    if not during_signing:
        change_session()
    with pytest.raises(ValueError, match="params|hooks|retries"):
        client.submit_iso_pacs008(b"<Document/>", profile="swift-cbpr-plus")
    assert len(signed) == int(during_signing)
    assert session.calls == []


@pytest.mark.parametrize("message_id", [".", ".."])
def test_iso_status_refuses_a_message_id_that_requests_rewrites(message_id: str) -> None:
    session = RecordingSession([response(200, {"message_id": message_id, "status": "Accepted"})])
    client = ToriiClient(
        "https://torii.example",
        session=session,
        operator_signing_context=context(),
        chain_discriminant=753,
    )
    with pytest.raises(ValueError, match="request (target|path)"):
        client.get_iso_message_status(message_id)
    assert session.calls == []


@pytest.mark.parametrize("route", ["pacs008", "pacs009", "messages/pay"])
@pytest.mark.parametrize("issue", ["redirect", "endpoint", "refusal", "misrouted_error"])
def test_iso_rejects_ambiguous_replies_before_polling_or_observation(
    route: str, issue: str
) -> None:
    read = route == "messages/pay"
    payload = {"message_id": "pay", "status": "Accepted", "pacs002_code": "ACSC"}
    reply = response(200 if read else 202, payload)
    reply.url = "https://torii.example/v1/iso20022/" + route
    if not read:
        reply.url += "?profile=swift-cbpr-plus"
    if issue == "redirect":
        reply.history = [response(302)]
    elif issue == "refusal":
        reply.headers["x-iroha-reject-code"] = "refused"
    else:
        reply.url += "&other=1" if not read else "?other=1"
        if issue == "misrouted_error":
            reply.status_code = 503
    closed = []
    reply.close = lambda: closed.append(True)
    session = RecordingSession([reply, response(200, payload)])
    client = ToriiClient(
        "https://torii.example",
        session=session,
        operator_signing_context=context(),
        chain_discriminant=753,
    )
    observed = []
    wait = {"max_attempts": 1, "on_poll": lambda value, _: observed.append(value)}
    with pytest.raises(RuntimeError, match="endpoint|reject-code"):
        if read:
            client.wait_for_iso_message_status("pay", **wait)
        else:
            submit = getattr(client, f"submit_iso_{route}_and_wait")
            submit(b"<Document/>", profile="swift-cbpr-plus", wait=wait)
    assert len(session.calls) == 1
    assert observed == []
    assert closed == [True]


def test_iso_compares_the_prepared_endpoint_with_encoded_message_id() -> None:
    message_id = "A/B #1"
    reply = response(200, {"message_id": message_id, "status": "Rejected", "pacs002_code": "RJCT"})
    reply.url = "https://torii.example:443/v1/iso20022/messages/A%2FB%20%231"
    session = RecordingSession([reply])
    client = ToriiClient(
        "https://TORII.EXAMPLE:00443",
        session=session,
        operator_signing_context=context(),
        chain_discriminant=753,
    )
    assert client.wait_for_iso_message_status(message_id, max_attempts=1).status == "Rejected"
    assert len(session.calls) == 1


def test_iso_status_names_the_sender_of_a_shared_message_id() -> None:
    def reply(sender: str) -> Any:
        return response(
            200,
            {
                "message_id": "PAY-1",
                "status": "Rejected",
                "pacs002_code": "RJCT",
                "admitting_participant_id": sender,
            },
        )

    session = RecordingSession(
        [reply("other-bank"), reply("originator-bank"), reply("other-bank")]
    )
    client = ToriiClient(
        "https://torii.example",
        session=session,
        operator_signing_context=context(),
        chain_discriminant=753,
    )
    status = client.get_iso_message_status_typed("PAY-1", sender="other-bank")
    assert status is not None
    assert status.admitting_participant_id == "other-bank"
    with pytest.raises(RuntimeError, match="does not match the requested sender"):
        client.get_iso_message_status("PAY-1", sender="other-bank")
    with pytest.raises(ValueError, match="sender"):
        client.get_iso_message_status("PAY-1", sender=" ")
    waited = client.wait_for_iso_message_status("PAY-1", sender="other-bank", max_attempts=1)
    assert waited.admitting_participant_id == "other-bank"
    assert len(session.calls) == 3
    for call in session.calls:
        assert "/v1/iso20022/messages/PAY-1?sender=other-bank" in repr(call)
