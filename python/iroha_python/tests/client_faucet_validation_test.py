"""Prepared faucet recovery authenticates original signed wire without dispatch."""

from __future__ import annotations

import copy
import hashlib
import json
from pathlib import Path

import pytest
import requests

import iroha_python.client as client_module
from iroha_python import AccountAddress, NetworkId, ToriiClient, authority_fee_payment
from iroha_python import crypto


class NoDispatchSession(requests.Session):
    def __init__(self) -> None:
        super().__init__()
        self.calls = 0

    def request(self, *args: object, **kwargs: object) -> requests.Response:
        self.calls += 1
        raise AssertionError("faucet validation must not dispatch HTTP")


@pytest.fixture(params=["shared-ed25519-vector", "ml-dsa", "ed25519"])
def faucet_case(request):
    path = (
        Path(__file__).resolve().parents[3]
        / "fixtures/prepared_transactions/prepared_transaction_signature_v1.json"
    )
    vector = next(
        item for item in json.loads(path.read_text(encoding="utf-8"))["vectors"]
        if item["name"] == "faucet_prepared"
    )
    prepared = copy.deepcopy(vector["response"])
    pins = {
        "expected_fee_payment": copy.deepcopy(prepared["fee_payment"]),
        "expected_asset_definition_id": prepared["asset_definition_id"],
        "expected_amount": prepared["amount"],
        "expected_authority": vector["signer_account_id"],
        "network_id": NetworkId.parse(vector["network_id"]),
    }
    if request.param != "shared-ed25519-vector":
        # Synthetic current-protocol fixtures use the real native constructors and
        # signer. Keep the shared Rust vector unchanged as an independent oracle.
        # The omitted algorithm exercises the SDK/network default, ML-DSA.
        signer = (
            crypto.CryptoKeyPair.from_seed(bytes([0x71]) * 32)
            if request.param == "ml-dsa"
            else crypto.CryptoKeyPair.from_seed(bytes([0x71]) * 32, "ed25519")
        )
        assert signer.algorithm == request.param
        authority = AccountAddress.from_account(
            public_key=signer.public_key, algorithm=signer.algorithm
        ).to_i105(753)
        builder = crypto.TransactionBuilder(
            pins["network_id"], authority, json.dumps(prepared["fee_payment"]),
            chain_discriminant=753,
        )
        builder.set_creation_time_ms(4_000_000_000_000)
        builder.set_ttl_ms(3_600_000)
        builder.set_nonce(2)
        builder.set_metadata({
            "prepared_operation_binding": prepared["binding"],
            "prepared_operation": "faucet",
            "prepared_semantic_hash": prepared["semantic_hash_hex"],
            "taira_faucet_claim_marker_version": 1,
        })
        builder.add_instruction(crypto.Instruction.register_account(prepared["account_id"], None))
        builder.add_instruction(crypto.Instruction.transfer_asset_quantity(
            f"{prepared['asset_definition_id']}#{authority}",
            prepared["amount"], prepared["account_id"],
        ))
        envelope = builder.build_with_signature(
            signer.sign(bytes(builder.payload_hash())), signer.public_key,
        )
        wire = bytes(envelope.signed_transaction_versioned)
        prepared["signed_transaction_wire_hex"] = wire.hex()
        prepared["signed_transaction_wire_sha256"] = hashlib.sha256(wire).hexdigest()
        prepared["transaction_hash_hex"] = envelope.hash_hex()
        digest = crypto.hash_blake2b_32(client_module._prepared_signature_transcript(
            prepared, "synthetic native faucet fixture",
        ))
        prepared["server_signature"] = signer.sign(digest).hex().upper()
        pins["expected_authority"] = authority
    session = NoDispatchSession()
    return ToriiClient("https://torii.example", session=session, chain_discriminant=753), session, prepared, pins


def test_faucet_validation_authenticates_without_dispatch(
    faucet_case, monkeypatch: pytest.MonkeyPatch,
) -> None:
    client, session, prepared, pins = faucet_case
    expiry = prepared["binding"]["execution_expires_at_unix_ms"]
    monkeypatch.setattr(client_module.time, "time_ns", lambda: (expiry - 1) * 1_000_000)
    original = copy.deepcopy(prepared)

    authenticated = client.validate_prepared_account_faucet(prepared, **pins)

    assert authenticated == original
    assert authenticated is not prepared
    assert authenticated["binding"] is not prepared["binding"]
    assert authenticated["claim"] is not prepared["claim"]
    assert json.dumps(authenticated, allow_nan=False, separators=(",", ":")).encode() == (
        json.dumps(original, allow_nan=False, separators=(",", ":")).encode()
    )
    authenticated["binding"]["request_id"] = "00" * 32
    assert prepared == original
    assert session.calls == 0


@pytest.mark.parametrize("signature_algorithm", ["ml-dsa", "ed25519"])
def test_faucet_rejects_another_signer_even_with_a_valid_outer_signature(
    faucet_case, signature_algorithm: str,
) -> None:
    client, session, prepared, pins = faucet_case
    other_signer = crypto.CryptoKeyPair.from_seed(bytes([0x72]) * 32, signature_algorithm)
    digest = crypto.hash_blake2b_32(client_module._prepared_signature_transcript(
        prepared, "mismatched faucet signer",
    ))
    signature = other_signer.sign(digest)
    assert other_signer.verify(digest, signature)
    prepared["server_signature"] = signature.hex().upper()

    # The inner transaction and its pinned authority remain unchanged. This
    # exercises both a different key and a different declared authority algorithm.
    with pytest.raises(ValueError):
        client.validate_prepared_account_faucet(
            prepared, **pins, allow_expired_for_recovery=True,
        )
    assert session.calls == 0


@pytest.mark.parametrize("signature", [
    None, "", "A", "ab", "00" * 64, "GG", "01" * 4628,
])
def test_prepared_signature_encoding_is_bounded_before_verification(faucet_case, signature) -> None:
    client, session, prepared, pins = faucet_case
    prepared["server_signature"] = signature
    with pytest.raises(ValueError, match="server_signature must be nonzero uppercase hex"):
        client.validate_prepared_account_faucet(
            prepared, **pins, allow_expired_for_recovery=True,
        )
    assert session.calls == 0


def test_expired_faucet_can_only_be_authenticated_for_recovery(
    faucet_case, monkeypatch: pytest.MonkeyPatch,
) -> None:
    client, session, prepared, pins = faucet_case
    expiry = prepared["binding"]["execution_expires_at_unix_ms"]
    monkeypatch.setattr(client_module.time, "time_ns", lambda: expiry * 1_000_000)

    with pytest.raises(ValueError, match="expired"):
        client.validate_prepared_account_faucet(prepared, **pins)
    recovered = client.validate_prepared_account_faucet(
        prepared, **pins, allow_expired_for_recovery=True,
    )
    assert recovered == prepared
    with pytest.raises(ValueError, match="expired"):
        client.submit_prepared_account_faucet(recovered, **pins)
    assert session.calls == 0


@pytest.mark.parametrize("invalid", [None, 1, 0, "true"])
def test_faucet_recovery_requires_explicit_boolean(faucet_case, invalid: object) -> None:
    client, session, prepared, pins = faucet_case
    with pytest.raises(TypeError, match="must be a bool"):
        client.validate_prepared_account_faucet(
            prepared, **pins, allow_expired_for_recovery=invalid,
        )
    assert session.calls == 0


@pytest.mark.parametrize("mutation", [
    "network", "authority", "wire", "wire_sha256", "transaction_hash", "signature",
    "fee", "asset", "amount", "binding", "claim", "account", "extra_field",
])
def test_faucet_recovery_preserves_all_authentication_checks(faucet_case, mutation: str) -> None:
    client, session, prepared, pins = faucet_case
    if mutation == "network":
        pins["network_id"] = NetworkId.from_bytes(bytes([0x77]) * 32)
    elif mutation == "authority":
        assert pins["expected_authority"] != prepared["account_id"]
        pins["expected_authority"] = prepared["account_id"]
    elif mutation == "wire":
        wire = bytearray.fromhex(prepared["signed_transaction_wire_hex"])
        wire[-1] ^= 1
        prepared["signed_transaction_wire_hex"] = wire.hex()
    elif mutation == "wire_sha256":
        prepared["signed_transaction_wire_sha256"] = "00" * 32
    elif mutation == "transaction_hash":
        prepared["transaction_hash_hex"] = "67" * 32
    elif mutation == "signature":
        signature = bytearray.fromhex(prepared["server_signature"])
        signature[0] ^= 1
        prepared["server_signature"] = signature.hex().upper()
    elif mutation == "fee":
        pins["expected_fee_payment"] = authority_fee_payment(charge_limits=[], gas_limit=1)
    elif mutation == "asset":
        pins["expected_asset_definition_id"] = "61CtjvNd9T3THAR65GsMVHr82Bjc"
    elif mutation == "amount":
        pins["expected_amount"] = "999"
    elif mutation == "binding":
        prepared["binding"]["request_id"] = "00" * 32
    elif mutation == "claim":
        prepared["claim"]["pow_nonce_hex"] = "0001"
    elif mutation == "account":
        prepared["account_id"] = pins["expected_authority"]
    elif mutation == "extra_field":
        prepared["untrusted"] = True

    with pytest.raises((TypeError, ValueError)):
        client.validate_prepared_account_faucet(
            prepared, **pins, allow_expired_for_recovery=True,
        )
    assert session.calls == 0


def test_submit_still_authenticates_before_dispatch(
    faucet_case, monkeypatch: pytest.MonkeyPatch,
) -> None:
    client, session, prepared, pins = faucet_case
    expiry = prepared["binding"]["execution_expires_at_unix_ms"]
    monkeypatch.setattr(client_module.time, "time_ns", lambda: (expiry - 1) * 1_000_000)
    signature = bytearray.fromhex(prepared["server_signature"])
    signature[0] ^= 1
    prepared["server_signature"] = signature.hex().upper()
    with pytest.raises(ValueError, match="server signature is invalid"):
        client.submit_prepared_account_faucet(prepared, **pins)
    assert session.calls == 0
