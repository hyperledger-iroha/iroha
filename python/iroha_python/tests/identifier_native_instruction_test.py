"""Native identifier transactions and exact-network Torii owner requests."""

from __future__ import annotations

import base64
import copy
import json
from typing import Any
from urllib.parse import unquote

import pytest
import requests

from iroha_python import (
    Ed25519KeyPair,
    Instruction,
    LocalSigningContext,
    NetworkId,
    ToriiClient,
    TransactionConfig,
    TransactionDraft,
    authority_fee_payment,
    ram_lfe_statement_commitments_v1,
)
from iroha_python.client import ToriiCanonicalRequestAuth

_OWNER = Ed25519KeyPair.from_private_key(b"\x15" * 32)
_ACCOUNT = _OWNER.account_id(discriminant=753)
_BENEFICIARY = Ed25519KeyPair.from_private_key(b"\x16" * 32).account_id(discriminant=753)
_NETWORK = NetworkId.from_bytes(bytes.fromhex("a5" * 32))
_HASH = _NETWORK.to_bytes().hex()
_HKDF = "hkdf-sha3-512-prf-v1"
_INPUT = "recipient@example.com"
_NONCE = "ab" * 32


def _program() -> dict[str, Any]:
    return {
        "program_id": {"name": "email_retail"},
        "owner": _ACCOUNT,
        "backend": _HKDF,
        "verification_mode": {"mode": "signed", "value": None},
        "commitment": {
            "backend": _HKDF,
            "policy_hash": _NETWORK.literal,
            "public_parameters": [],
        },
        "resolver_public_key": _OWNER.public_key_multihash,
        "output_opening_public_key": _OWNER.public_key_multihash,
        "active": False,
    }


def _opening(*, public: bool) -> dict[str, Any]:
    digest = _HASH if public else _NETWORK.literal
    return {
        "payload": {
            "program_id": "email_retail" if public else {"name": "email_retail"},
            "input_ciphertext_hash": digest,
            "output_ciphertext_hash": digest,
            "parameter_digest": digest,
            "evaluation_key_digest": digest,
            "opened_output_hash": digest,
            "opened_at_ms": 100,
            "expires_at_ms": 200,
        },
        "signature": ("ab" if public else "AB") * 64,
    }


def _receipt() -> dict[str, Any]:
    # Structural fixture for construction only. Consensus validates the signed transcript.
    return {
        "payload": {
            "network_id": _HASH,
            "policy_id": "email#retail",
            "account_id": _BENEFICIARY,
            "uaid": "uaid:" + _HASH,
            "opaque_id": "opaque:" + _HASH,
            "receipt_hash": _HASH,
            "execution": {
                "program_id": "email_retail",
                "program_digest": _HASH,
                "backend": _HKDF,
                "verification_mode": "signed",
                "input_ciphertext_hash": _HASH,
                "output_ciphertext_hash": _HASH,
                "parameter_digest": _HASH,
                "evaluation_key_digest": _HASH,
                "output_hash": _HASH,
                "associated_data_hash": _HASH,
                "executed_at_ms": 100,
                "expires_at_ms": 200,
            },
            "opening": _opening(public=True),
        },
        "attestation": {"kind": "signed", "signature": "AC" * 64},
    }


def _draft() -> TransactionDraft:
    return TransactionDraft(
        TransactionConfig(
            network_id=_NETWORK,
            authority=_ACCOUNT,
            chain_discriminant=753,
            fee_payment=authority_fee_payment(charge_limits=[]),
            creation_time_ms=42,
        )
    )


def test_identifier_draft_roundtrips_canonical_instruction_frames() -> None:
    draft = _draft()
    draft.register_ram_lfe_program_policy(_program()).activate_ram_lfe_program_policy(
        "email_retail"
    )
    draft.register_identifier_policy(
        "email#retail", "email_address", "email_retail", note="retail"
    ).activate_identifier_policy("email#retail")
    draft.claim_identifier(_BENEFICIARY, _receipt())
    draft.revoke_identifier("email#retail", "opaque:" + _HASH)
    draft.deactivate_ram_lfe_program_policy("email_retail")
    assert [instruction.wire_id() for instruction in draft.instructions] == [
        "identity::RegisterRamLfeProgramPolicy",
        "identity::ActivateRamLfeProgramPolicy",
        "identity::RegisterIdentifierPolicy",
        "identity::ActivateIdentifierPolicy",
        "identity::ClaimIdentifier",
        "identity::RevokeIdentifier",
        "identity::DeactivateRamLfeProgramPolicy",
    ]
    for instruction in draft.instructions:
        frame = instruction.to_norito_bytes()
        assert Instruction.from_norito_bytes(frame).to_norito_bytes() == frame


def test_identifier_registration_keeps_exact_keyword_only_chain_context() -> None:
    args = ("email#retail", _ACCOUNT, "email_address", "email_retail")
    direct = Instruction.register_identifier_policy(*args, chain_discriminant=753, note="retail")
    draft = _draft().register_identifier_policy(
        "email#retail", "email_address", "email_retail", note="retail"
    )
    assert direct.wire_id() == "identity::RegisterIdentifierPolicy"
    assert direct.to_norito_bytes() == draft.instructions[0].to_norito_bytes()
    bound = direct.register_identifier_policy(*args, chain_discriminant=753, note="retail")
    assert bound.to_norito_bytes() == direct.to_norito_bytes()
    with pytest.raises(TypeError):
        Instruction.register_identifier_policy(*args, 753)
    with pytest.raises(TypeError, match="exact integer"):
        Instruction.register_identifier_policy(*args, chain_discriminant=True)


def test_statement_commitments_reject_owner_json_and_wrong_input_types() -> None:
    args: dict[str, Any] = {
        "policy_frame": json.dumps(_program()).encode(),
        "context_frame": b"context",
        "receipt_frame": json.dumps(_receipt()).encode(),
        "opening_frame": json.dumps(_opening(public=True)).encode(),
        "beneficiary": _BENEFICIARY,
        "requester": _BENEFICIARY,
        "associated_data": b"request",
        "input_ciphertext": b"ciphertext",
        "expires_at_ms": 200,
        "now_ms": 100,
        "chain_discriminant": 753,
        "max_payload_bytes": 16384,
    }
    with pytest.raises(ValueError):
        ram_lfe_statement_commitments_v1(**args)
    with pytest.raises(ValueError, match="max_payload_bytes"):
        ram_lfe_statement_commitments_v1(**{**args, "max_payload_bytes": 1})
    for field in ("chain_discriminant", "now_ms", "expires_at_ms", "max_payload_bytes"):
        with pytest.raises(TypeError):
            ram_lfe_statement_commitments_v1(**{**args, field: True})


def test_invalid_policy_or_receipt_leaves_draft_unchanged() -> None:
    draft = _draft()
    for fields in (
        {"active": True},
        {"owner": _BENEFICIARY},
        {"unexpected": True},
        {"backend": "bfv-programmed-v1"},
        {"verification_mode": {"mode": "proof", "value": None}},
    ):
        with pytest.raises(ValueError):
            draft.register_ram_lfe_program_policy({**_program(), **fields})
    with pytest.raises(ValueError, match="phone#retail"):
        draft.register_identifier_policy("phone#retail", "phone_e164", "phone_retail")
    with pytest.raises(ValueError):
        draft.activate_ram_lfe_program_policy(" padded")
    with pytest.raises(ValueError):
        draft.revoke_identifier("email#retail", _HASH)
    for fields in (
        {"network_id": "a7" * 32},
        {"account_id": _ACCOUNT},
        {"extension": 1},
        {"policy_id": "phone#retail"},
        {"receipt_hash": "ff" * 31},
    ):
        receipt = _receipt()
        receipt["payload"].update(fields)
        with pytest.raises(ValueError):
            draft.claim_identifier(_BENEFICIARY, receipt)
    receipt = _receipt()
    receipt["payload"]["opening"]["payload"]["opened_at_ms"] += 1
    with pytest.raises(ValueError, match="original opening"):
        draft.claim_identifier(_BENEFICIARY, receipt)
    assert len(draft) == 0
    draft.register_identifier_policy(
        "phone#retail",
        "phone_e164",
        "phone_retail",
        phone_retail_attestor_public_key=_OWNER.public_key_multihash,
    )
    assert len(draft) == 1


class _Session(requests.Session):
    def __init__(self) -> None:
        super().__init__()
        self.result: dict[str, Any] = {}
        self.calls: list[requests.PreparedRequest] = []

    def send(self, request: requests.PreparedRequest, **kwargs: Any) -> requests.Response:
        assert kwargs["allow_redirects"] is False
        self.calls.append(request)
        response = requests.Response()
        response.status_code = 200
        response.headers["Content-Type"] = "application/json"
        response._content = json.dumps(self.result).encode()
        response._content_consumed = True
        return response


def _client(session: _Session) -> ToriiClient:
    return ToriiClient(
        "https://torii.example",
        session=session,
        chain_discriminant=753,
        local_signing_context=LocalSigningContext(_NETWORK),
        canonical_request_auth=ToriiCanonicalRequestAuth(
            network_id=_NETWORK.literal,
            account_id=_ACCOUNT,
            signer=_OWNER.sign,
            public_key=_OWNER.public_key,
        ),
    )


def test_owner_uses_signed_prepare_then_claim_and_resolve() -> None:
    session = _Session()
    client = _client(session)
    session.result = {
        "network_id": _HASH,
        "policy_id": "email#retail",
        "account_id": _BENEFICIARY,
        "uaid": "uaid:" + _HASH,
        "output_opening": _opening(public=False),
    }
    args = (_BENEFICIARY, "email#retail", _INPUT, _NONCE)
    prepared = client.prepare_identifier_claim(*args)
    opening = prepared["output_opening"]
    session.result = _receipt()
    assert client.issue_identifier_claim_receipt(*args, opening) == session.result
    assert client.resolve_identifier(*args[1:], opening) == session.result
    path = f"/v1/accounts/{_BENEFICIARY}/identifiers/claim-receipt"
    assert [unquote(call.path_url) for call in session.calls] == [
        path,
        path,
        "/v1/identifiers/resolve",
    ]
    expected_public_key = base64.b64encode(_OWNER.public_key).decode("ascii")
    for index, call in enumerate(session.calls):
        assert call.method == "POST"
        assert "X-Iroha-Account" in call.headers
        assert call.headers["X-Iroha-Public-Key"] == expected_public_key
        assert json.loads(call.body) == {
            "phase": "prepare" if index == 0 else "claim",
            "policy_id": "email#retail",
            "normalized_input": _INPUT,
            "input_nonce": _NONCE,
            **({"output_opening": opening} if index else {}),
        }
    with pytest.raises(ValueError):
        client.prepare_identifier_claim(*args[:3], "00" * 32)
    with pytest.raises(ValueError):
        client.issue_identifier_claim_receipt(
            _BENEFICIARY, "phone#retail", "+6771234567", _NONCE, opening
        )
    assert len(session.calls) == 3
    session.result["payload"]["opening"]["signature"] = "ac" * 64
    with pytest.raises(ValueError, match="opening"):
        client.issue_identifier_claim_receipt(*args, opening)


def test_public_policy_and_receipt_reads_reject_rebinding_and_extensions() -> None:
    session = _Session()
    client = _client(session)
    row = {
        "program_id": "email_retail",
        "owner": _ACCOUNT,
        "active": True,
        "resolver_public_key": _OWNER.public_key_multihash,
        "output_opening_public_key": _OWNER.public_key_multihash,
        "backend": _HKDF,
    }
    session.result = {"items": [dict(row, verification_mode="signed")], "total": 1}
    assert client.get_ram_lfe_program_policy("email_retail") == session.result["items"][0]
    assert session.calls[-1].path_url == "/v1/ram-lfe/program-policies"
    row.update(policy_id="email#retail", normalization="email_address")
    session.result = {"items": [row], "total": 1}
    assert client.get_identifier_policy("email#retail") == row
    assert session.calls[-1].path_url == "/v1/identifier-policies"
    session.result = {"items": [row, copy.copy(row)], "total": 2}
    with pytest.raises(ValueError, match="duplicate"):
        client.list_identifier_policies()
    session.result = {"items": [dict(row, extension=1)], "total": 1}
    with pytest.raises(ValueError, match="fields"):
        client.list_identifier_policies()
    session.result = {
        "policy_id": "email#retail",
        "account_id": _BENEFICIARY,
        "receipt_hash": _HASH,
        "opaque_id": "opaque:" + _HASH,
        "uaid": "uaid:" + _HASH,
        "verified_at_ms": 100,
    }
    assert client.get_identifier_claim_by_receipt(_HASH) == session.result
    assert session.calls[-1].path_url == f"/v1/identifiers/receipts/{_HASH}"
    with pytest.raises(ValueError, match="mismatch"):
        client.get_identifier_claim_by_receipt("a7" * 32)
