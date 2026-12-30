"""Atomic-private-settlement exact-route Python SDK tests."""

from __future__ import annotations

import base64
import copy
import json
from pathlib import Path
from typing import Any

import pytest
import requests
from client_test_support import CANONICAL_OWNER
from iroha_torii_client import (
    AtomicPrivateSettlementIdentifierV1,
    AtomicPrivateSettlementOperationV1,
    AtomicPrivateSettlementPreparedRequestV1,
    AtomicPrivateSettlementToriiErrorV1,
    ToriiCanonicalRequestAuth,
    ToriiClient,
    ToriiOperatorSigningContext,
)

FIXTURE_PATH = (
    Path(__file__).resolve().parents[3]
    / "fixtures"
    / "norito_rpc"
    / "atomic_private_settlement_sdk_v1.json"
)


class _ExactResponse(requests.Response):
    def __init__(self, payload: Any, *, status: int = 200) -> None:
        super().__init__()
        self.status_code = status
        self.was_closed = False
        self.headers["Content-Type"] = "application/json"
        self._content = json.dumps(payload, separators=(",", ":")).encode("utf-8")
        self._content_consumed = True

    def close(self) -> None:
        self.was_closed = True
        super().close()


class _ExactSession(requests.Session):
    def __init__(self, response: _ExactResponse) -> None:
        super().__init__()
        self.response = response
        self.calls: list[dict[str, Any]] = []

    @staticmethod
    def get_adapter(_url: str) -> requests.adapters.HTTPAdapter:
        return requests.adapters.HTTPAdapter(max_retries=0)

    def request(self, method: str, url: str, **kwargs: Any) -> requests.Response:
        self.calls.append({"method": method, "url": url, **kwargs})
        self.response.url = url
        self.response.history = []
        return self.response

    def send(
        self,
        request: requests.PreparedRequest,
        **kwargs: Any,
    ) -> requests.Response:
        self.calls.append(
            {
                "method": request.method,
                "url": request.url,
                "headers": dict(request.headers),
                "data": request.body,
                **kwargs,
            }
        )
        self.response.url = request.url
        self.response.history = []
        self.response.request = request
        return self.response


class _AcceptingNativeVerifier:
    def __init__(self) -> None:
        self.committee_calls: list[tuple[Any, ...]] = []
        self.capsule_calls: list[tuple[Any, ...]] = []
        self.approval_calls: list[tuple[Any, ...]] = []

    @staticmethod
    def private_settlement_audit_approval_signature_domain_v1() -> bytes:
        return b"iroha:nexus:private-settlement:audit-approval-signature:v1\x00"

    def private_settlement_verify_committee_proof_response_v1(
        self, *arguments: Any
    ) -> None:
        self.committee_calls.append(arguments)

    def private_settlement_verify_auditor_capsule_response_with_request_v1(
        self, *arguments: Any
    ) -> None:
        self.capsule_calls.append(arguments)

    def private_settlement_verify_retained_proof_response_v1(self, *arguments: Any) -> None:
        self.committee_calls.append(arguments)

    def private_settlement_verify_retained_capsule_response_v1(self, *arguments: Any) -> None:
        self.capsule_calls.append(arguments)

    def private_settlement_verify_audit_approval_response_v1(
        self, *arguments: Any
    ) -> None:
        self.approval_calls.append(arguments)


class _RejectingNativeVerifier(_AcceptingNativeVerifier):
    @staticmethod
    def _reject(*_arguments: Any) -> None:
        raise ValueError("LEAK_CANARY_NATIVE_RESPONSE")

    private_settlement_verify_committee_proof_response_v1 = _reject
    private_settlement_verify_auditor_capsule_response_with_request_v1 = _reject
    private_settlement_verify_retained_proof_response_v1 = _reject
    private_settlement_verify_retained_capsule_response_v1 = _reject
    private_settlement_verify_audit_approval_response_v1 = _reject


def _restricted_client(
    response: _ExactResponse,
    *,
    verifier: Any = None,
) -> ToriiClient:
    return ToriiClient(
        "https://node.test",
        session=_ExactSession(response),
        private_settlement_native_verifier=(
            _AcceptingNativeVerifier() if verifier is None else verifier
        ),
    )


def _fixture() -> dict[str, Any]:
    return json.loads(FIXTURE_PATH.read_text(encoding="utf-8"))


def _role_context(network_id: str) -> ToriiOperatorSigningContext:
    return ToriiOperatorSigningContext(
        network_id=network_id,
        public_key=f"ed0120{'11' * 32}",
        signer=lambda _message: b"\x77" * 64,
    )


def _approval_request(fixture: dict[str, Any]) -> AtomicPrivateSettlementPreparedRequestV1:
    network_id = fixture["responses"]["audit_approval"]["responder_attestation"][
        "body"
    ]["network_id"]
    body = {
        "audit_policy": fixture["responses"]["auditor_capsule"]["access_audit_policy"],
        "approval": {
            "body": {
                "version": 1,
                "network_id": network_id,
                "bundle_id": fixture["identifiers"]["bundle_json"],
                "leg_ordinal": 0,
                "route": copy.deepcopy(
                    fixture["responses"]["audit_approval"]["committee_authority"][
                        "route"
                    ]
                ),
                "auditor_id": "auditor-test",
                "audit_policy_digest": fixture["identifiers"]["payload_json"],
                "audit_key_epoch": 1,
                "statement_digest": fixture["identifiers"]["payload_json"],
                "proof_digest": fixture["identifiers"]["payload_json"],
                "capsule_digest": fixture["identifiers"]["payload_json"],
                "delta_digest": fixture["identifiers"]["payload_json"],
                "anchor_root": "11" * 32,
                "authority_digest": fixture["responses"]["audit_approval"][
                    "responder_attestation"
                ]["body"]["authority_digest"],
                "authority_context_height": 100,
                "expiry_height": 200,
            },
            "signature": "opaque-native-signature",
        }
    }
    return AtomicPrivateSettlementPreparedRequestV1.from_native_prepared_json(
        AtomicPrivateSettlementOperationV1.AUDIT_APPROVAL,
        json.dumps(body, separators=(",", ":")).encode("utf-8"),
    )


def _capsule_request(fixture: dict[str, Any]) -> AtomicPrivateSettlementPreparedRequestV1:
    body = {
        "audit_policy": fixture["responses"]["auditor_capsule"]["access_audit_policy"]
    }
    return AtomicPrivateSettlementPreparedRequestV1.from_native_prepared_json(
        AtomicPrivateSettlementOperationV1.AUDITOR_CAPSULE,
        json.dumps(body, separators=(",", ":")).encode("utf-8"),
    )


def _leb128_hex(value: int) -> str:
    out = bytearray()
    while True:
        low = value & 0x7F
        value >>= 7
        out.append(low | 0x80 if value else low)
        if not value:
            return out.hex()


def _ml_dsa65_responder(*, prefix: str = "ml-dsa:", fill: int = 0x5A) -> str:
    """Canonical ML-DSA-65 PeerId: multicodec 0xee and the payload length as
    lowercase LEB128 hex, then the 1952-byte key in uppercase hex."""
    payload = bytes([fill]) * 1952
    return f"{prefix}{_leb128_hex(0xEE)}{_leb128_hex(1952)}{payload.hex().upper()}"


def _member_signature(suite: str, length: int) -> dict[str, Any]:
    return {
        "suite": suite,
        "signature": {"bytes": base64.b64encode(b"\x01" * length).decode("ascii")},
    }


def _with_responder(valid: dict[str, Any], responder: Any, signature: Any) -> dict[str, Any]:
    candidate = copy.deepcopy(valid)
    candidate["responder_attestation"]["body"]["responder"] = responder
    candidate["responder_attestation"]["signature"] = signature
    return candidate


def _malformed_member_signature_candidates(valid: dict[str, Any]) -> list[dict[str, Any]]:
    """Suite-tagged signatures the syntax preflight refuses before native verification."""
    bls_responder = valid["responder_attestation"]["body"]["responder"]
    bls_bytes = valid["responder_attestation"]["signature"]["signature"]["bytes"]
    ml_dsa = _member_signature("ml_dsa65", 3309)
    ml_dsa_bytes = ml_dsa["signature"]["bytes"]
    candidates = [
        _with_responder(valid, bls_responder, signature)
        for signature in (
            # The bare base64 string used before suite tags.
            bls_bytes,
            "AQ==",
            None,
            [],
            {"suite": "ml_dsa87", "signature": {"bytes": bls_bytes}},
            {"suite": "BLS_NORMAL", "signature": {"bytes": bls_bytes}},
            {"suite": 1, "signature": {"bytes": bls_bytes}},
            {"suite": "bls_normal", "signature": {"bytes": bls_bytes}, "extra": 1},
            {"suite": "bls_normal"},
            {"signature": {"bytes": bls_bytes}},
            {"suite": "bls_normal", "signature": {"bytes": bls_bytes, "extra": 1}},
            {"suite": "bls_normal", "signature": {}},
            {"suite": "bls_normal", "signature": bls_bytes},
            _member_signature("bls_normal", 95),
            _member_signature("bls_normal", 97),
            _member_signature("bls_normal", 3309),
            # Non-canonical alphabets and spellings of 96 bytes.
            {"suite": "bls_normal", "signature": {"bytes": bls_bytes[:-1] + "-"}},
            {"suite": "bls_normal", "signature": {"bytes": bls_bytes[:-1] + "_"}},
            {"suite": "bls_normal", "signature": {"bytes": " " + bls_bytes[1:]}},
            {"suite": "bls_normal", "signature": {"bytes": bls_bytes[:-4] + "AQE="}},
        )
    ]
    candidates.extend(
        _with_responder(valid, _ml_dsa65_responder(), signature)
        for signature in (
            _member_signature("ml_dsa65", 3308),
            _member_signature("ml_dsa65", 3310),
            _member_signature("ml_dsa65", 96),
            {"suite": "ml_dsa65", "signature": {"bytes": ml_dsa_bytes[:-1] + "_"}},
            {"suite": "ml_dsa65", "signature": {"bytes": ml_dsa_bytes[:-4] + "AQE="}},
        )
    )
    # The responder key must be in the signature's suite.
    candidates.append(_with_responder(valid, bls_responder, ml_dsa))
    candidates.append(
        _with_responder(valid, _ml_dsa65_responder(), _member_signature("bls_normal", 96))
    )
    candidates.extend(
        _with_responder(valid, responder, ml_dsa)
        for responder in (
            _ml_dsa65_responder(prefix="ml-dsa-87:"),
            _ml_dsa65_responder(prefix="bls_normal:"),
            _ml_dsa65_responder(fill=0),
            _ml_dsa65_responder().lower(),
            _ml_dsa65_responder()[:-2],
            " " + _ml_dsa65_responder(),
        )
    )
    return candidates


def test_shared_route_fixture_matches_python_operation_catalog() -> None:
    fixture = _fixture()
    rows = fixture["request_routes"] + fixture["retained_read_routes"]
    for row in rows:
        operation = AtomicPrivateSettlementOperationV1[row["operation"]]
        assert operation.path == row["path"]
        assert operation.auth.name == row["auth"]
        assert operation.top_level_fields == frozenset(row["top_level_fields"])


def test_bundle_admission_uses_shared_fixture_and_rejects_malformed_dto() -> None:
    fixture = _fixture()
    request = AtomicPrivateSettlementPreparedRequestV1.from_native_prepared_json(
        AtomicPrivateSettlementOperationV1.BUNDLE_SUBMIT,
        b'{"transaction":{}}',
    )
    auth = ToriiCanonicalRequestAuth(
        network_id=fixture["identifiers"]["bundle_json"],
        account_id=CANONICAL_OWNER,
        signer=lambda _message: b"\x55" * 64,
        timestamp_ms=1_700_000_000_000,
        nonce="settlement-bundle-submit-1",
        public_key=bytes(32),
    )
    response = _ExactResponse(fixture["responses"]["bundle_submit"], status=202)
    session = _ExactSession(response)

    admitted = ToriiClient(
        "https://node.test", session=session
    ).submit_private_settlement_bundle_v1(request, canonical_auth=auth)

    assert json.loads(admitted.bytes()) == fixture["responses"]["bundle_submit"]
    assert "lifecycle" not in fixture["responses"]["bundle_submit"]
    assert session.calls[0]["method"] == "POST"
    assert session.calls[0]["url"].endswith(
        "/v1/nexus/private-settlements/bundles"
    )

    valid = fixture["responses"]["bundle_submit"]
    maximum_height = dict(valid)
    maximum_height["accepted_at_height"] = (1 << 64) - 1
    admitted_maximum = ToriiClient(
        "https://node.test",
        session=_ExactSession(_ExactResponse(maximum_height, status=202)),
    ).submit_private_settlement_bundle_v1(request, canonical_auth=auth)
    assert json.loads(admitted_maximum.bytes()) == maximum_height

    wrong_status = _ExactResponse(valid, status=200)
    with pytest.raises(
        AtomicPrivateSettlementToriiErrorV1,
        match="response status is invalid",
    ):
        ToriiClient(
            "https://node.test",
            session=_ExactSession(wrong_status),
        ).submit_private_settlement_bundle_v1(request, canonical_auth=auth)
    assert wrong_status.was_closed

    malformed: list[dict[str, Any]] = []
    for field, value in (
        ("bundle_id", fixture["identifiers"]["bundle_hex"]),
        ("carrier_id", valid["carrier_id"].lower()),
        ("bundle_id", 1),
        ("carrier_id", fixture["identifiers"]["payload_json"][:-1] + "0"),
        ("carrier_id", None),
        ("accepted_at_height", True),
        ("accepted_at_height", -1),
        ("accepted_at_height", str(valid["accepted_at_height"])),
        ("accepted_at_height", 105.0),
        ("accepted_at_height", (1 << 64)),
    ):
        candidate = dict(valid)
        candidate[field] = value
        malformed.append(candidate)
    missing = dict(valid)
    missing.pop("carrier_id")
    malformed.append(missing)
    leaked = dict(valid)
    leaked["lifecycle"] = {"status": "finalized", "value": None}
    malformed.append(leaked)

    for candidate in malformed:
        with pytest.raises(
            AtomicPrivateSettlementToriiErrorV1,
            match="response is invalid",
        ):
            ToriiClient(
                "https://node.test",
                session=_ExactSession(_ExactResponse(candidate, status=202)),
            ).submit_private_settlement_bundle_v1(request, canonical_auth=auth)

    negative_zero = _ExactResponse(valid, status=202)
    negative_zero._content = negative_zero.content.replace(
        b'"accepted_at_height":105', b'"accepted_at_height":-0'
    )
    with pytest.raises(
        AtomicPrivateSettlementToriiErrorV1,
        match="response is invalid",
    ):
        ToriiClient(
            "https://node.test",
            session=_ExactSession(negative_zero),
        ).submit_private_settlement_bundle_v1(request, canonical_auth=auth)


def test_prepared_request_rejects_duplicate_fields_and_redacts_body() -> None:
    with pytest.raises(ValueError, match="strict JSON object"):
        AtomicPrivateSettlementPreparedRequestV1.from_native_prepared_json(
            AtomicPrivateSettlementOperationV1.PREPARE_VOTE,
            b'{"manifest":{},"manifest":{},"payload_digest":"x"}',
        )

    request = AtomicPrivateSettlementPreparedRequestV1.from_native_prepared_json(
        AtomicPrivateSettlementOperationV1.PREPARE_VOTE,
        b'{"manifest":{},"payload_digest":"x"}',
    )
    assert "payload_digest" not in repr(request)
    assert "[REDACTED]" in repr(request)
    request.close()
    with pytest.raises(RuntimeError, match="closed"):
        request.bytes()


def test_committee_proof_accepts_the_authoritative_dto_without_a_height() -> None:
    fixture = _fixture()
    payload = AtomicPrivateSettlementIdentifierV1(fixture["identifiers"]["payload_hex"])
    network_id = fixture["responses"]["auditor_capsule"]["responder_attestation"][
        "body"
    ]["network_id"]
    committee_proof = fixture["responses"]["committee_proof"]

    verifier = _AcceptingNativeVerifier()
    received = _restricted_client(
        _ExactResponse(committee_proof), verifier=verifier
    ).private_settlement_committee_proof_v1(
        payload,
        validator_signing_context=_role_context(network_id),
    )

    assert json.loads(received.bytes()) == committee_proof
    assert verifier.committee_calls == [
        (
            json.dumps(committee_proof, separators=(",", ":")).encode("utf-8"),
            AtomicPrivateSettlementIdentifierV1(network_id).bytes,
            payload.bytes,
        )
    ]

    invalid = dict(committee_proof)
    invalid["authoritative_height"] = 105
    with pytest.raises(AtomicPrivateSettlementToriiErrorV1, match="response is invalid"):
        _restricted_client(_ExactResponse(invalid)).private_settlement_committee_proof_v1(
            payload,
            validator_signing_context=_role_context(network_id),
        )


@pytest.mark.parametrize("capsule", [False, True], ids=["retained-proof", "retained-capsule"])
def test_retained_reads_sign_the_exact_request_and_verify_before_return(capsule: bool) -> None:
    vectors = _fixture()["retained_vectors"]
    identifier = AtomicPrivateSettlementIdentifierV1(vectors["payload_hex"])
    network = AtomicPrivateSettlementIdentifierV1(vectors["network_hex"]).json_literal
    role = _role_context(network)
    operations = AtomicPrivateSettlementOperationV1
    if capsule:
        operation = operations.RETAINED_CAPSULE
        method = "private_settlement_retained_capsule_v1"
        signing = {"auditor_signing_context": role}
        kind = "capsule"
    else:
        operation = operations.RETAINED_PROOF
        method = "private_settlement_retained_proof_v1"
        signing = {"validator_signing_context": role}
        kind = "proof"
    view = vectors[kind + "_response"]
    body = json.dumps(vectors[kind + "_request"], indent=2).encode("utf-8")
    request = AtomicPrivateSettlementPreparedRequestV1.from_native_prepared_json(operation, body)
    verifier = _AcceptingNativeVerifier()
    response = _ExactResponse(view)
    raw = b"  " + response.content + b"\n"
    response._content = raw
    session = _ExactSession(response)
    client = ToriiClient("https://node.test", session=session, private_settlement_native_verifier=verifier)
    received = getattr(client, method)(identifier, request, **signing)
    assert received.bytes() == raw
    calls = verifier.capsule_calls if capsule else verifier.committee_calls
    assert calls == [(
        raw, body,
        AtomicPrivateSettlementIdentifierV1(network).bytes, identifier.bytes,
    )]
    assert len(session.calls) == 1
    sent = session.calls[0]
    assert sent["method"] == "POST"
    assert sent["url"] == "https://node.test" + operation.path.replace(
        "{payload_digest}", identifier.path_component
    )
    assert sent["data"] == body
    assert sent["headers"]["X-Iroha-Operator-Public-Key"] == role.public_key
    assert "X-Iroha-Operator-Signature" in sent["headers"]

    denied = _restricted_client(_ExactResponse(view), verifier=_RejectingNativeVerifier())
    with pytest.raises(AtomicPrivateSettlementToriiErrorV1, match="response is invalid"):
        getattr(denied, method)(identifier, request, **signing)

    # A wheel lacking this route's validator must fail before sending restricted data.
    setattr(verifier, f"private_settlement_verify_{operation.name.lower()}_response_v1", None)
    with pytest.raises(RuntimeError, match="native verifier is missing"):
        getattr(client, method)(identifier, request, **signing)
    assert len(session.calls) == 1


@pytest.mark.parametrize("retained", [False, True], ids=["committee-proof", "retained-proof"])
@pytest.mark.parametrize(
    "fields_or_size, valid",
    [
        pytest.param({"proof": "AQ=="}, True, id="one-byte"),
        pytest.param({"proof": "+///"}, True, id="standard-alphabet"),
        pytest.param(8 * 1024 * 1024, True, id="full-size"),
        # Both sizes occupy the same number of Base64 characters.
        pytest.param(8 * 1024 * 1024 + 1, False, id="one-byte-over"),
        pytest.param({}, False, id="missing-field"),
        pytest.param({"proof_b64": "AQ=="}, False, id="field-alias"),
        pytest.param({"proof": "AQ==", "proof_b64": "AQ=="}, False, id="extra-field"),
        pytest.param({"proof": [1]}, False, id="numeric-array"),
        pytest.param({"proof": [-1, 256, True, [], {}]}, False, id="malformed-array"),
        pytest.param({"proof": {}}, False, id="object"),
        pytest.param({"proof": None}, False, id="null"),
        pytest.param({"proof": ""}, False, id="empty"),
        pytest.param({"proof": "AQ"}, False, id="missing-padding"),
        pytest.param({"proof": "AQ==="}, False, id="excess-padding"),
        pytest.param({"proof": "AQ==AAAA"}, False, id="interior-padding"),
        pytest.param({"proof": "AR=="}, False, id="nonzero-four-pad-bits"),
        pytest.param({"proof": "AQJ="}, False, id="nonzero-two-pad-bits"),
        pytest.param({"proof": "-___AAAA"}, False, id="url-alphabet"),
        pytest.param({"proof": "AAAA\nAAA"}, False, id="whitespace"),
        pytest.param({"proof": "AAé="}, False, id="non-ascii"),
        pytest.param({"proof": "LEAK_CANARY!"}, False, id="invalid-symbol"),
    ],
)
def test_restricted_proof_requires_bounded_canonical_base64(
    retained: bool, fields_or_size: dict[str, Any] | int, valid: bool,
) -> None:
    fixture = _fixture()
    vectors = fixture["retained_vectors"]
    view = vectors["proof_response"] if retained else fixture["responses"]["committee_proof"]
    if isinstance(fields_or_size, int):
        # Three-digit byte values exercise the former worst case for JSON size.
        view["proof"] = base64.b64encode(b"\xff" * fields_or_size).decode("ascii")
    else:
        del view["proof"]
        view.update(fields_or_size)
    response = _ExactResponse(view)
    assert len(response.content) <= 32 * 1024 * 1024
    verifier = _AcceptingNativeVerifier()
    client = _restricted_client(response, verifier=verifier)
    args: tuple[Any, ...]
    if retained:
        network = AtomicPrivateSettlementIdentifierV1(vectors["network_hex"])
        role = _role_context(network.json_literal)
        request = AtomicPrivateSettlementPreparedRequestV1.from_native_prepared_json(
            AtomicPrivateSettlementOperationV1.RETAINED_PROOF,
            json.dumps(vectors["proof_request"]).encode("utf-8"),
        )
        read = client.private_settlement_retained_proof_v1
        args = (vectors["payload_hex"], request)
    else:
        role = _role_context(
            fixture["responses"]["auditor_capsule"]["responder_attestation"]["body"]["network_id"]
        )
        read = client.private_settlement_committee_proof_v1
        args = (fixture["identifiers"]["payload_hex"],)
    if valid:
        received = read(*args, validator_signing_context=role)
        assert received.bytes() == response.content
        assert len(verifier.committee_calls) == 1
        assert verifier.committee_calls[0][0] == response.content
    else:
        with pytest.raises(
            AtomicPrivateSettlementToriiErrorV1, match="response is invalid"
        ) as caught:
            read(*args, validator_signing_context=role)
        assert verifier.committee_calls == []
        assert "LEAK_CANARY" not in str(caught.value)
        assert caught.value.__context__ is None
    assert response.was_closed


def test_auditor_capsule_requires_exact_nonzero_authoritative_height() -> None:
    fixture = _fixture()
    valid = fixture["responses"]["auditor_capsule"]
    network_id = valid["responder_attestation"]["body"]["network_id"]
    role = _role_context(network_id)
    assert network_id != fixture["identifiers"]["payload_json"]

    verifier = _AcceptingNativeVerifier()
    received = _restricted_client(
        _ExactResponse(valid), verifier=verifier
    ).private_settlement_auditor_capsule_v1(
        fixture["identifiers"]["payload_hex"],
        _capsule_request(fixture),
        auditor_signing_context=role,
    )
    assert json.loads(received.bytes()) == valid
    assert verifier.capsule_calls == [
        (
            json.dumps(valid, separators=(",", ":")).encode("utf-8"),
            _capsule_request(fixture).bytes(),
            AtomicPrivateSettlementIdentifierV1(network_id).bytes,
            AtomicPrivateSettlementIdentifierV1(
                fixture["identifiers"]["payload_hex"]
            ).bytes,
            role.public_key,
        )
    ]

    invalid_heights: tuple[Any, ...] = (True, 0, -1, 1.5, "105", 2**64)
    for authoritative_height in invalid_heights:
        invalid = dict(valid)
        invalid["authoritative_height"] = authoritative_height
        with pytest.raises(
            AtomicPrivateSettlementToriiErrorV1,
            match="atomic private settlement response is invalid",
        ):
            _restricted_client(
                _ExactResponse(invalid)
            ).private_settlement_auditor_capsule_v1(
                fixture["identifiers"]["payload_hex"],
                _capsule_request(fixture),
                auditor_signing_context=role,
            )


def test_auditor_capsule_attestation_rejects_substitution_and_type_confusion() -> None:
    fixture = _fixture()
    valid = fixture["responses"]["auditor_capsule"]
    network_id = valid["responder_attestation"]["body"]["network_id"]
    role = _role_context(network_id)

    candidates: list[dict[str, Any]] = []
    mutations = (
        ("network_id", fixture["identifiers"]["payload_json"]),
        ("payload_digest", fixture["identifiers"]["bundle_json"]),
        ("view_digest", fixture["identifiers"]["payload_hex"]),
        ("authority_digest", fixture["identifiers"]["payload_hex"]),
        ("responder", ""),
        ("version", True),
        ("lifecycle_code", True),
    )
    for field, replacement in mutations:
        candidate = copy.deepcopy(valid)
        candidate["responder_attestation"]["body"][field] = replacement
        candidates.append(candidate)

    for status in (None, [], {}, True, "unknown"):
        candidate = copy.deepcopy(valid)
        candidate["lifecycle"] = {"status": status, "value": None}
        candidates.append(candidate)

    candidates.extend(_malformed_member_signature_candidates(valid))

    boolean_height = copy.deepcopy(valid)
    boolean_height["authoritative_height"] = 1
    boolean_height["responder_attestation"]["body"]["authoritative_height"] = True
    candidates.append(boolean_height)

    manifest_network = copy.deepcopy(valid)
    manifest_network["manifest"]["network_id"] = fixture["identifiers"][
        "payload_json"
    ]
    candidates.append(manifest_network)

    for candidate in candidates:
        with pytest.raises(
            AtomicPrivateSettlementToriiErrorV1,
            match="atomic private settlement response is invalid",
        ):
            _restricted_client(
                _ExactResponse(candidate)
            ).private_settlement_auditor_capsule_v1(
                fixture["identifiers"]["payload_hex"],
                _capsule_request(fixture),
                auditor_signing_context=role,
            )

    wrong_context = _role_context(fixture["identifiers"]["payload_json"])
    with pytest.raises(AtomicPrivateSettlementToriiErrorV1, match="response is invalid"):
        _restricted_client(_ExactResponse(valid)).private_settlement_auditor_capsule_v1(
            fixture["identifiers"]["payload_hex"],
            _capsule_request(fixture),
            auditor_signing_context=wrong_context,
        )


def test_approval_acknowledgement_binds_request_and_rejects_attestation_substitution() -> None:
    fixture = _fixture()
    valid = fixture["responses"]["audit_approval"]
    network_id = valid["responder_attestation"]["body"]["network_id"]
    role = _role_context(network_id)

    verifier = _AcceptingNativeVerifier()
    approval_request = _approval_request(fixture)
    received = _restricted_client(
        _ExactResponse(valid), verifier=verifier
    ).submit_private_settlement_audit_approval_v1(
        fixture["identifiers"]["payload_hex"],
        approval_request,
        auditor_signing_context=role,
    )
    assert json.loads(received.bytes()) == valid
    assert verifier.approval_calls == [
        (
            json.dumps(valid, separators=(",", ":")).encode("utf-8"),
            approval_request.bytes(),
            AtomicPrivateSettlementIdentifierV1(network_id).bytes,
            AtomicPrivateSettlementIdentifierV1(
                fixture["identifiers"]["payload_hex"]
            ).bytes,
            role.public_key,
        )
    ]

    candidates: list[dict[str, Any]] = []
    body_mutations = (
        ("network_id", fixture["identifiers"]["payload_json"]),
        ("payload_digest", fixture["identifiers"]["bundle_json"]),
        ("approval_digest", fixture["identifiers"]["payload_hex"]),
        ("acknowledgement_digest", fixture["identifiers"]["payload_hex"]),
        ("authority_digest", fixture["identifiers"]["payload_hex"]),
        ("responder", ""),
        ("version", True),
        ("lifecycle_code", True),
    )
    for field, replacement in body_mutations:
        candidate = copy.deepcopy(valid)
        candidate["responder_attestation"]["body"][field] = replacement
        candidates.append(candidate)

    for status in (None, [], {}, True, "unknown"):
        candidate = copy.deepcopy(valid)
        candidate["lifecycle"] = {"status": status, "value": None}
        candidates.append(candidate)

    candidates.extend(_malformed_member_signature_candidates(valid))

    boolean_height = copy.deepcopy(valid)
    boolean_height["authoritative_height"] = 1
    boolean_height["responder_attestation"]["body"]["authoritative_height"] = True
    candidates.append(boolean_height)

    for field, replacement in (
        ("bundle_id", fixture["identifiers"]["payload_json"]),
        ("payload_digest", fixture["identifiers"]["bundle_json"]),
        ("leg_ordinal", True),
        ("leg_ordinal", 255),
        ("collected", True),
        ("required", True),
        ("newly_recorded", 1),
    ):
        candidate = copy.deepcopy(valid)
        candidate[field] = replacement
        candidates.append(candidate)

    wrong_dataspace = copy.deepcopy(valid)
    wrong_dataspace["committee_authority"]["route"]["dataspace_id"] = 8
    candidates.append(wrong_dataspace)

    for field, replacement in (
        ("lane_id", 4),
        ("lane_incarnation", fixture["identifiers"]["bundle_json"]),
    ):
        wrong_route = copy.deepcopy(valid)
        wrong_route["committee_authority"]["route"][field] = replacement
        candidates.append(wrong_route)

    wrong_authority = copy.deepcopy(valid)
    wrong_authority["responder_attestation"]["body"]["authority_digest"] = fixture[
        "identifiers"
    ]["bundle_json"]
    candidates.append(wrong_authority)

    expired = copy.deepcopy(valid)
    expired["authoritative_height"] = 201
    expired["responder_attestation"]["body"]["authoritative_height"] = 201
    candidates.append(expired)

    for candidate in candidates:
        with pytest.raises(
            AtomicPrivateSettlementToriiErrorV1,
            match="atomic private settlement response is invalid",
        ):
            _restricted_client(
                _ExactResponse(candidate)
            ).submit_private_settlement_audit_approval_v1(
                fixture["identifiers"]["payload_hex"],
                _approval_request(fixture),
                auditor_signing_context=role,
            )

    mismatched_request_body = {
        "audit_policy": fixture["responses"]["auditor_capsule"]["access_audit_policy"],
        "approval": {
            "body": {
                "version": 1,
                "network_id": fixture["identifiers"]["payload_json"],
                "bundle_id": fixture["identifiers"]["bundle_json"],
                "leg_ordinal": 0,
                "route": copy.deepcopy(
                    fixture["responses"]["audit_approval"]["committee_authority"][
                        "route"
                    ]
                ),
                "auditor_id": "auditor-test",
                "audit_policy_digest": fixture["identifiers"]["payload_json"],
                "audit_key_epoch": 1,
                "statement_digest": fixture["identifiers"]["payload_json"],
                "proof_digest": fixture["identifiers"]["payload_json"],
                "capsule_digest": fixture["identifiers"]["payload_json"],
                "delta_digest": fixture["identifiers"]["payload_json"],
                "anchor_root": "11" * 32,
                "authority_digest": fixture["responses"]["audit_approval"][
                    "responder_attestation"
                ]["body"]["authority_digest"],
                "authority_context_height": 100,
                "expiry_height": 200,
            },
            "signature": "opaque-native-signature",
        }
    }
    mismatched_request = AtomicPrivateSettlementPreparedRequestV1.from_native_prepared_json(
        AtomicPrivateSettlementOperationV1.AUDIT_APPROVAL,
        json.dumps(mismatched_request_body, separators=(",", ":")).encode("utf-8"),
    )
    with pytest.raises(ValueError, match="differs from the signing context"):
        _restricted_client(_ExactResponse(valid)).submit_private_settlement_audit_approval_v1(
            fixture["identifiers"]["payload_hex"],
            mismatched_request,
            auditor_signing_context=role,
        )


@pytest.mark.parametrize("prefix", ["ml-dsa:", ""], ids=["prefixed", "bare"])
def test_responder_attestations_admit_ml_dsa65_member_signatures(prefix: str) -> None:
    fixture = _fixture()
    signature = _member_signature("ml_dsa65", 3309)
    assert len(signature["signature"]["bytes"]) == 4412
    responder = _ml_dsa65_responder(prefix=prefix)
    capsule = _with_responder(
        fixture["responses"]["auditor_capsule"], responder, signature
    )
    approval = _with_responder(
        fixture["responses"]["audit_approval"], responder, signature
    )
    role = _role_context(capsule["responder_attestation"]["body"]["network_id"])

    verifier = _AcceptingNativeVerifier()
    received = _restricted_client(
        _ExactResponse(capsule), verifier=verifier
    ).private_settlement_auditor_capsule_v1(
        fixture["identifiers"]["payload_hex"],
        _capsule_request(fixture),
        auditor_signing_context=role,
    )
    assert json.loads(received.bytes()) == capsule
    assert len(verifier.capsule_calls) == 1

    received = _restricted_client(
        _ExactResponse(approval), verifier=verifier
    ).submit_private_settlement_audit_approval_v1(
        fixture["identifiers"]["payload_hex"],
        _approval_request(fixture),
        auditor_signing_context=role,
    )
    assert json.loads(received.bytes()) == approval
    assert len(verifier.approval_calls) == 1


def test_approval_body_names_the_anchor_and_refuses_retired_root_fields() -> None:
    fixture = _fixture()
    valid = fixture["responses"]["audit_approval"]
    role = _role_context(valid["responder_attestation"]["body"]["network_id"])
    retired = json.loads(_approval_request(fixture).bytes())
    body = retired["approval"]["body"]
    body["old_root"] = body.pop("anchor_root")
    body["new_root"] = "22" * 32
    retired_request = AtomicPrivateSettlementPreparedRequestV1.from_native_prepared_json(
        AtomicPrivateSettlementOperationV1.AUDIT_APPROVAL,
        json.dumps(retired, separators=(",", ":")).encode("utf-8"),
    )
    with pytest.raises(ValueError, match="approval body is invalid"):
        _restricted_client(_ExactResponse(valid)).submit_private_settlement_audit_approval_v1(
            fixture["identifiers"]["payload_hex"],
            retired_request,
            auditor_signing_context=role,
        )


def test_restricted_routes_require_and_redact_native_verification() -> None:
    fixture = _fixture()
    payload = AtomicPrivateSettlementIdentifierV1(
        fixture["identifiers"]["payload_hex"]
    )
    valid = fixture["responses"]["auditor_capsule"]
    network_id = valid["responder_attestation"]["body"]["network_id"]
    role = _role_context(network_id)

    missing_session = _ExactSession(_ExactResponse(valid))
    with pytest.raises(RuntimeError, match="injected native verifier"):
        ToriiClient(
            "https://node.test", session=missing_session
        ).private_settlement_auditor_capsule_v1(
            payload,
            _capsule_request(fixture),
            auditor_signing_context=role,
        )
    assert missing_session.calls == []

    with pytest.raises(AtomicPrivateSettlementToriiErrorV1) as rejected:
        _restricted_client(
            _ExactResponse(valid), verifier=_RejectingNativeVerifier()
        ).private_settlement_auditor_capsule_v1(
            payload,
            _capsule_request(fixture),
            auditor_signing_context=role,
        )
    assert str(rejected.value) == "atomic private settlement response is invalid"
    assert rejected.value.__cause__ is None
    assert rejected.value.__context__ is None
    assert "LEAK_CANARY_NATIVE_RESPONSE" not in repr(rejected.value)


class _RetiredDomainNativeVerifier(_AcceptingNativeVerifier):
    """A module built before approvals carried their signature domain."""

    private_settlement_audit_approval_signature_domain_v1 = None


class _OtherDomainNativeVerifier(_AcceptingNativeVerifier):
    @staticmethod
    def private_settlement_audit_approval_signature_domain_v1() -> bytes:
        return b"iroha:nexus:private-settlement:audit-approval-signature:v0\x00"


def test_native_verifier_without_the_current_approval_domain_is_refused() -> None:
    fixture = _fixture()
    valid = fixture["responses"]["auditor_capsule"]
    for verifier, message in (
        (_RetiredDomainNativeVerifier(), "missing private_settlement_audit_approval"),
        (_OtherDomainNativeVerifier(), "another approval signature domain"),
    ):
        session = _ExactSession(_ExactResponse(valid))
        with pytest.raises(RuntimeError, match=message):
            ToriiClient(
                "https://node.test",
                session=session,
                private_settlement_native_verifier=verifier,
            )
        assert session.calls == []


def test_http_errors_redact_bodies_and_untrusted_reject_codes() -> None:
    fixture = _fixture()
    bundle = AtomicPrivateSettlementIdentifierV1(fixture["identifiers"]["bundle_hex"])
    response = _ExactResponse({"memo": "LEAK_CANARY", "amount": 987654}, status=400)
    response.headers["X-Iroha-Reject-Code"] = "memo=LEAK_CANARY_987654"
    client = ToriiClient("https://node.test", session=_ExactSession(response))

    with pytest.raises(AtomicPrivateSettlementToriiErrorV1) as failure:
        client.private_settlement_bundle_status_v1(bundle)
    rendered = str(failure.value)
    assert "LEAK_CANARY" not in rendered
    assert "987654" not in rendered
    assert response.was_closed

    valid_code = _ExactResponse({"memo": "LEAK_CANARY"}, status=409)
    valid_code.headers["X-Iroha-Reject-Code"] = "APS_POLICY_DENIED"
    with pytest.raises(AtomicPrivateSettlementToriiErrorV1) as valid_failure:
        ToriiClient(
            "https://node.test",
            session=_ExactSession(valid_code),
        ).private_settlement_bundle_status_v1(bundle)
    assert "reject_code=APS_POLICY_DENIED" in str(valid_failure.value)


def test_invalid_response_drops_secret_bearing_parser_context() -> None:
    fixture = _fixture()
    bundle = AtomicPrivateSettlementIdentifierV1(fixture["identifiers"]["bundle_hex"])
    response = _ExactResponse({})
    response._content = b'{"LEAK_CANARY_ACCOUNT_AMOUNT":1,"LEAK_CANARY_ACCOUNT_AMOUNT":2}'
    client = ToriiClient("https://node.test", session=_ExactSession(response))

    with pytest.raises(AtomicPrivateSettlementToriiErrorV1) as failure:
        client.private_settlement_bundle_status_v1(bundle)

    assert str(failure.value) == "atomic private settlement response is invalid"
    assert failure.value.__cause__ is None
    assert failure.value.__context__ is None
    assert "LEAK_CANARY_ACCOUNT_AMOUNT" not in repr(failure.value)
    assert response.was_closed


def test_public_receipt_is_path_bound_bounded_and_allowlisted() -> None:
    fixture = _fixture()
    bundle = AtomicPrivateSettlementIdentifierV1(fixture["identifiers"]["bundle_hex"])
    response = _ExactResponse(fixture["responses"]["receipt_pending"])
    session = _ExactSession(response)
    client = ToriiClient("https://node.test", session=session)

    result = client.private_settlement_bundle_receipt_v1(bundle)
    assert json.loads(result.bytes()) == fixture["responses"]["receipt_pending"]
    assert session.calls[0]["allow_redirects"] is False
    assert session.calls[0]["stream"] is True
    assert response.was_closed
    result.close()
    with pytest.raises(RuntimeError, match="closed"):
        result.bytes()

    expected_length = len(response.content)
    for declared_length in (expected_length - 1, expected_length + 1):
        mismatched = _ExactResponse(fixture["responses"]["receipt_pending"])
        mismatched.headers["Content-Length"] = str(declared_length)
        with pytest.raises(
            AtomicPrivateSettlementToriiErrorV1,
            match="response is invalid",
        ):
            ToriiClient(
                "https://node.test",
                session=_ExactSession(mismatched),
            ).private_settlement_bundle_receipt_v1(bundle)
        assert mismatched.was_closed

    wrong_status = _ExactResponse(fixture["responses"]["receipt_pending"], status=201)
    with pytest.raises(
        AtomicPrivateSettlementToriiErrorV1,
        match="response status is invalid",
    ):
        ToriiClient(
            "https://node.test",
            session=_ExactSession(wrong_status),
        ).private_settlement_bundle_receipt_v1(bundle)
    assert wrong_status.was_closed


def test_sponsor_phase_certificate_recovery_is_bound_and_strictly_allowlisted() -> None:
    fixture = _fixture()
    payload = AtomicPrivateSettlementIdentifierV1(fixture["identifiers"]["payload_hex"])
    response = _ExactResponse(fixture["responses"]["phase_certificates"])
    session = _ExactSession(response)
    client = ToriiClient("https://node.test", session=session)
    signed_messages: list[bytes] = []
    auth = ToriiCanonicalRequestAuth(
        network_id=fixture["identifiers"]["bundle_json"],
        account_id=CANONICAL_OWNER,
        signer=lambda message: signed_messages.append(message) or b"\x55" * 64,
        timestamp_ms=1_700_000_000_000,
        nonce="settlement-phase-certificate-recovery-1",
        public_key=bytes(32),
    )

    result = client.private_settlement_phase_certificates_v1(
        payload,
        canonical_auth=auth,
    )

    assert json.loads(result.bytes()) == fixture["responses"]["phase_certificates"]
    assert len(signed_messages) == 1
    assert session.calls[0]["method"] == "GET"
    assert session.calls[0]["url"].endswith(
        f"/v1/nexus/private-settlements/legs/{payload.path_component}/phase-certificates"
    )
    assert "X-Iroha-Signature" in session.calls[0]["headers"]
    assert "X-Iroha-Operator-Signature" not in session.calls[0]["headers"]
    assert "[REDACTED]" in repr(result)

    missing = dict(fixture["responses"]["phase_certificates"])
    missing.pop("commit_certificate")
    with pytest.raises(AtomicPrivateSettlementToriiErrorV1, match="response is invalid"):
        ToriiClient(
            "https://node.test",
            session=_ExactSession(_ExactResponse(missing)),
        ).private_settlement_phase_certificates_v1(payload, canonical_auth=auth)

    non_object = dict(fixture["responses"]["phase_certificates"])
    non_object["prepare_certificate"] = []
    with pytest.raises(AtomicPrivateSettlementToriiErrorV1, match="response is invalid"):
        ToriiClient(
            "https://node.test",
            session=_ExactSession(_ExactResponse(non_object)),
        ).private_settlement_phase_certificates_v1(payload, canonical_auth=auth)

    leaked = dict(fixture["responses"]["phase_certificates"])
    leaked["plaintext"] = "LEAK_CANARY"
    with pytest.raises(AtomicPrivateSettlementToriiErrorV1) as caught:
        ToriiClient(
            "https://node.test",
            session=_ExactSession(_ExactResponse(leaked)),
        ).private_settlement_phase_certificates_v1(payload, canonical_auth=auth)
    assert "LEAK_CANARY" not in str(caught.value)


def test_response_from_substituted_url_fails_without_leaking_body() -> None:
    fixture = _fixture()
    bundle = AtomicPrivateSettlementIdentifierV1(fixture["identifiers"]["bundle_hex"])
    response = _ExactResponse(fixture["responses"]["receipt_pending"])
    session = _ExactSession(response)

    def substituted_request(method: str, url: str, **kwargs: Any) -> requests.Response:
        session.calls.append({"method": method, "url": url, **kwargs})
        response.url = "https://attacker.invalid/substituted"
        response.history = []
        return response

    session.request = substituted_request  # type: ignore[method-assign]
    client = ToriiClient("https://node.test", session=session)
    with pytest.raises(
        AtomicPrivateSettlementToriiErrorV1,
        match="provenance is invalid",
    ) as caught:
        client.private_settlement_bundle_receipt_v1(bundle)
    assert fixture["identifiers"]["bundle_json"] not in str(caught.value)
