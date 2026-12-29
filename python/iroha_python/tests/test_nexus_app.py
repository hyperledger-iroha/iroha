from __future__ import annotations

import json
from asyncio import CancelledError
from dataclasses import replace
from decimal import Decimal
from pathlib import Path

import pytest

from iroha_python import NetworkId, ToriiClient
from iroha_python.address import AccountAddress, CurveId, MultisigMember
from iroha_python.connect import ConnectUri, build_connect_uri, generate_connect_sid
from iroha_python.nexus_app import (
    DefaultNexusTransactionCodec,
    NexusAppClient,
    NexusAppConfig,
    NexusAppError,
    NexusApprovedAccount,
    NexusConnectOptions,
    NexusConnectSession,
    NexusSignableTransaction,
    NexusTransferInput,
    NexusWalletSignature,
)

from .helpers import (
    RecordingSession,
    StubResponse,
    signed_transaction_fixture,
    transaction_receipt_fixture,
)

FIXTURE = json.loads(
    (Path(__file__).parents[3] / "fixtures" / "sdk" / "nexus_connect_transfer_v1.json").read_text(
        encoding="utf-8"
    )
)
FIXTURE_PAYLOAD = bytes.fromhex(FIXTURE["expected"]["payload_bytes_hex"])
FIXTURE_PUBLIC_KEY = bytes.fromhex(FIXTURE["connect"]["approval_frame"]["signing_public_key_hex"])
FIXTURE_SIGNATURE = bytes.fromhex(FIXTURE["expected"]["wallet_signature_hex"])
FIXTURE_ACCOUNT_ID = FIXTURE["connect"]["approval_frame"]["account_id"]
FIXTURE_DESTINATION_ACCOUNT_ID = FIXTURE["transfer_input"]["destination_account_id"]
FIXTURE_SOURCE_ASSET_ID = FIXTURE["transfer_input"]["source_asset_id"]
FIXTURE_CHAIN_DISCRIMINANT = FIXTURE["transfer_input"]["account_chain_discriminant"]
FIXTURE_NETWORK_ID = NetworkId.parse(FIXTURE["transfer_input"]["network_id"])
FEE_PAYMENT = {
    "payer": "authority",
    "value": {"charge_limits": [], "gas_limit": None},
}
CANONICAL_GENESIS_HASH = bytes([0xA5]) * 32
NETWORK_ID = NetworkId.from_bytes(CANONICAL_GENESIS_HASH)
UNSUPPORTED_SIGNATURE_ALGORITHMS = (
    "secp256k1",
    "",
    " ",
    " Ed25519",
    "Ed25519 ",
    "\tEd25519",
    "Ed25519\n",
    "ed25519 ",
    " ed25519",
    "\ted25519",
    "ed25519\u00a0",
    "0 ",
    "0",
    " 0",
    "\t0",
    "00",
    "\uff10",
    "ED25519",
    "Ed25519",
    "ed\t25519",
    "ed\00025519",
    "ed\u001f25519",
    "ed\u007f25519",
    "\u00a0Ed25519",
    "Ed25519\u00a0",
    "ed\u200b25519",
    "\u0435d25519",
    "ed\uff0d25519",
    0,
    False,
    b"ed25519",
    ["ed25519"],
)


def _nexus_connect_session(
    *,
    network_id: NetworkId = NETWORK_ID,
    approved_account: str | None = None,
    signing_public_key: bytes | None = None,
) -> NexusConnectSession:
    app_public_key = bytes([0x41]) * 1184
    nonce = bytes([0x51]) * 16
    sid = generate_connect_sid(
        network_id=network_id,
        app_public_key=app_public_key,
        nonce=nonce,
    )
    wallet_uri = build_connect_uri(
        ConnectUri(
            sid=sid.sid_base64url,
            network_id=network_id,
            app_public_key=app_public_key,
            nonce=nonce,
        )
    )
    return NexusConnectSession(
        sid=sid.sid_base64url,
        network_id=network_id,
        app_public_key=app_public_key,
        nonce=nonce,
        wallet_launch_uri=wallet_uri,
        token_app="app-token",
        approved_account=approved_account,
        signing_public_key=signing_public_key,
    )


class FakeConnect:
    def __init__(
        self,
        signature: bytes,
        approval=None,
        *,
        signing_public_key: bytes = FIXTURE_PUBLIC_KEY,
        account_id: str = FIXTURE_ACCOUNT_ID,
        session_network_id: NetworkId | None = None,
    ):
        self.signature = signature
        self.approval = approval
        self.signing_public_key = signing_public_key
        self.account_id = account_id
        self.session_network_id = session_network_id
        self.requested_payloads: list[bytes] = []

    def start_connect(self, options: NexusConnectOptions, _config: NexusAppConfig) -> NexusConnectSession:
        _ = options
        return _nexus_connect_session(
            network_id=self.session_network_id or _config.network_id
        )

    def await_approval(self, _session: NexusConnectSession, _config: NexusAppConfig):
        if self.approval is not None:
            return self.approval
        return {
            "account_id": self.account_id,
            "signing_public_key": self.signing_public_key,
        }

    def request_signature(self, _session, signable, _config):
        self.requested_payloads.append(signable.payload_bytes)
        return NexusWalletSignature(self.signature, "ed25519")


class FakeCodec:
    def __init__(
        self,
        payload: bytes,
        signed: bytes,
        hash_hex: str,
        *,
        expected_authority: str = FIXTURE_ACCOUNT_ID,
        expected_signature: bytes = bytes([7]) * 64,
        expected_signing_public_key: bytes = FIXTURE_PUBLIC_KEY,
    ):
        self.payload = payload
        self.signed = signed
        self.hash_hex = hash_hex
        self.expected_authority = expected_authority
        self.expected_signature = expected_signature
        self.expected_signing_public_key = expected_signing_public_key
        self.finalized: list[tuple[object, object]] = []
        self.built: list[dict[str, object]] = []

    def build_transfer_payload(self, payload_input):
        assert payload_input["network_id"] == NETWORK_ID
        assert payload_input["authority"] == self.expected_authority
        assert payload_input["destination_account_id"] == FIXTURE_DESTINATION_ACCOUNT_ID
        self.built.append(dict(payload_input))
        return self.payload

    def finalize_signed_transaction(self, signable, signature, signing_public_key):
        assert signable.payload_bytes == self.payload
        assert signature.signature == self.expected_signature
        assert signing_public_key == self.expected_signing_public_key
        self.finalized.append((signable, signature))
        return {"signed_transaction": self.signed, "hash_hex": self.hash_hex}


class FinalizedResultCodec(FakeCodec):
    def __init__(self, result):
        super().__init__(
            FIXTURE_PAYLOAD,
            b"signed",
            "c" * 64,
            expected_authority=FIXTURE_ACCOUNT_ID,
            expected_signature=FIXTURE_SIGNATURE,
            expected_signing_public_key=FIXTURE_PUBLIC_KEY,
        )
        self.result = result

    def finalize_signed_transaction(self, signable, signature, signing_public_key):
        super().finalize_signed_transaction(signable, signature, signing_public_key)
        return self.result


class PayloadResultCodec(FakeCodec):
    def __init__(self, result):
        super().__init__(FIXTURE_PAYLOAD, b"signed", "c" * 64)
        self.result = result

    def build_transfer_payload(self, payload_input):
        assert payload_input["network_id"] == NETWORK_ID
        assert payload_input["authority"] == FIXTURE_ACCOUNT_ID
        assert payload_input["destination_account_id"] == FIXTURE_DESTINATION_ACCOUNT_ID
        return self.result


class FakeTorii:
    def __init__(
        self,
        *,
        submit_result=None,
        submit_error=None,
        wait_error=None,
    ):
        self.submitted = []
        self.waited = []
        self.wait_options = []
        self.submit_result = submit_result
        self.submit_error = submit_error
        self.wait_error = wait_error

    def submit_transaction(self, payload):
        if self.submit_error is not None:
            raise self.submit_error
        self.submitted.append(payload)
        return self.submit_result

    def wait_for_transaction_status(self, hash_hex, **_options):
        if self.wait_error is not None:
            raise self.wait_error
        self.waited.append(hash_hex)
        self.wait_options.append(dict(_options))
        return {
            "hash": hash_hex,
            "status": {"kind": "Applied", "block_height": 7},
            "scope": "global",
            "resolved_from": "state",
        }


def test_nexus_app_builds_transfer_draft_and_computes_payload_hash():
    payload = b"canonical-transfer-payload"
    client = NexusAppClient(
        NexusAppConfig(
            network_id=NETWORK_ID,
            account_chain_discriminant=FIXTURE_CHAIN_DISCRIMINANT,
            authority=FIXTURE_ACCOUNT_ID,
            signing_public_key=FIXTURE_PUBLIC_KEY,
        ),
        transaction_codec=FakeCodec(payload, b"signed", "a" * 64),
    )

    draft = client.build_transfer_draft(
        NexusTransferInput(
            source_asset_id=f"asset#{FIXTURE_ACCOUNT_ID}",
            quantity="1.25",
            destination_account_id=FIXTURE_DESTINATION_ACCOUNT_ID,
            fee_payment=FEE_PAYMENT,
        )
    )

    assert draft.signable.payload_bytes == payload
    assert len(draft.signable.payload_hash_hex) == 64


def test_nexus_app_normalizes_lossless_quantity_before_custom_codec():
    codec = FakeCodec(
        b"canonical-transfer-payload",
        b"signed",
        "a" * 64,
    )
    client = NexusAppClient(
        NexusAppConfig(
            network_id=NETWORK_ID,
            account_chain_discriminant=FIXTURE_CHAIN_DISCRIMINANT,
            authority=FIXTURE_ACCOUNT_ID,
            signing_public_key=FIXTURE_PUBLIC_KEY,
        ),
        transaction_codec=codec,
    )

    draft = client.build_transfer_draft(
        NexusTransferInput(
            source_asset_id=f"asset#{FIXTURE_ACCOUNT_ID}",
            quantity=Decimal("1.2500"),
            destination_account_id=FIXTURE_DESTINATION_ACCOUNT_ID,
            fee_payment=FEE_PAYMENT,
        )
    )

    assert codec.built[0]["quantity"] == "1.25"
    assert draft.input.quantity == "1.25"


@pytest.mark.parametrize(
    "quantity",
    [1.25, True, "+1", "01", "1.0", "1.2500", "1e0", "-1", " 1"],
)
def test_nexus_app_rejects_lossy_or_noncanonical_quantity_before_codec(quantity):
    codec = FakeCodec(
        b"canonical-transfer-payload",
        b"signed",
        "a" * 64,
    )
    client = NexusAppClient(
        NexusAppConfig(
            network_id=NETWORK_ID,
            account_chain_discriminant=FIXTURE_CHAIN_DISCRIMINANT,
            authority=FIXTURE_ACCOUNT_ID,
            signing_public_key=FIXTURE_PUBLIC_KEY,
        ),
        transaction_codec=codec,
    )

    with pytest.raises(NexusAppError) as excinfo:
        client.build_transfer_draft(
            NexusTransferInput(
                source_asset_id=f"asset#{FIXTURE_ACCOUNT_ID}",
                quantity=quantity,
                destination_account_id=FIXTURE_DESTINATION_ACCOUNT_ID,
                fee_payment=FEE_PAYMENT,
            )
        )

    assert excinfo.value.code == "invalid_quantity"
    assert codec.built == []


@pytest.mark.parametrize("hash_field", ["payload_hash_hex", "payloadHashHex"])
def test_nexus_app_accepts_exact_custom_payload_hash(hash_field):
    expected_hash = FIXTURE["expected"]["payload_hash_hex"]
    client = NexusAppClient(
        NexusAppConfig(
            network_id=NETWORK_ID,
            account_chain_discriminant=FIXTURE_CHAIN_DISCRIMINANT,
            authority=FIXTURE_ACCOUNT_ID,
            signing_public_key=FIXTURE_PUBLIC_KEY,
        ),
        transaction_codec=PayloadResultCodec(
            {"payload_bytes": FIXTURE_PAYLOAD, hash_field: expected_hash}
        ),
    )

    draft = client.build_transfer_draft(
        NexusTransferInput(
            source_asset_id=f"asset#{FIXTURE_ACCOUNT_ID}",
            quantity=1,
            destination_account_id=FIXTURE_DESTINATION_ACCOUNT_ID,
            fee_payment=FEE_PAYMENT,
        )
    )

    assert draft.signable.payload_hash_hex == expected_hash


@pytest.mark.parametrize(
    "hash_hex",
    [
        "a" * 63,
        "a" * 65,
        "g" * 64,
        "A" * 64,
        "0x" + "a" * 64,
        " " + "a" * 64,
        bytes.fromhex("aa" * 32),
    ],
    ids=[
        "short",
        "long",
        "non-hex",
        "uppercase",
        "prefixed",
        "whitespace",
        "raw-bytes",
    ],
)
def test_nexus_app_rejects_noncanonical_custom_payload_hash(hash_hex):
    client = NexusAppClient(
        NexusAppConfig(
            network_id=NETWORK_ID,
            account_chain_discriminant=FIXTURE_CHAIN_DISCRIMINANT,
            authority=FIXTURE_ACCOUNT_ID,
            signing_public_key=FIXTURE_PUBLIC_KEY,
        ),
        transaction_codec=PayloadResultCodec(
            {"payload_bytes": FIXTURE_PAYLOAD, "payload_hash_hex": hash_hex}
        ),
    )

    with pytest.raises(NexusAppError) as excinfo:
        client.build_transfer_draft(
            NexusTransferInput(
                source_asset_id=f"asset#{FIXTURE_ACCOUNT_ID}",
                quantity=1,
                destination_account_id=FIXTURE_DESTINATION_ACCOUNT_ID,
                fee_payment=FEE_PAYMENT,
            )
        )

    assert excinfo.value.code == "invalid_payload_hash"


def test_nexus_app_rejects_mismatched_custom_payload_hash():
    client = NexusAppClient(
        NexusAppConfig(
            network_id=NETWORK_ID,
            account_chain_discriminant=FIXTURE_CHAIN_DISCRIMINANT,
            authority=FIXTURE_ACCOUNT_ID,
            signing_public_key=FIXTURE_PUBLIC_KEY,
        ),
        transaction_codec=PayloadResultCodec(
            {"payload_bytes": FIXTURE_PAYLOAD, "payload_hash_hex": "d" * 64}
        ),
    )

    with pytest.raises(NexusAppError) as excinfo:
        client.build_transfer_draft(
            NexusTransferInput(
                source_asset_id=f"asset#{FIXTURE_ACCOUNT_ID}",
                quantity=1,
                destination_account_id=FIXTURE_DESTINATION_ACCOUNT_ID,
                fee_payment=FEE_PAYMENT,
            )
        )

    assert excinfo.value.code == "payload_hash_mismatch"


def test_nexus_app_rejects_conflicting_custom_payload_hash_aliases():
    expected_hash = FIXTURE["expected"]["payload_hash_hex"]
    client = NexusAppClient(
        NexusAppConfig(
            network_id=NETWORK_ID,
            account_chain_discriminant=FIXTURE_CHAIN_DISCRIMINANT,
            authority=FIXTURE_ACCOUNT_ID,
            signing_public_key=FIXTURE_PUBLIC_KEY,
        ),
        transaction_codec=PayloadResultCodec(
            {
                "payload_bytes": FIXTURE_PAYLOAD,
                "payload_hash_hex": expected_hash,
                "payloadHashHex": "d" * 64,
            }
        ),
    )

    with pytest.raises(NexusAppError) as excinfo:
        client.build_transfer_draft(
            NexusTransferInput(
                source_asset_id=f"asset#{FIXTURE_ACCOUNT_ID}",
                quantity=1,
                destination_account_id=FIXTURE_DESTINATION_ACCOUNT_ID,
                fee_payment=FEE_PAYMENT,
            )
        )

    assert excinfo.value.code == "invalid_payload_hash"


def test_nexus_app_default_codec_matches_shared_fixture():
    transfer = FIXTURE["transfer_input"]
    expected = FIXTURE["expected"]
    approval = FIXTURE["connect"]["approval_frame"]
    for account in (
        transfer["authority"],
        transfer["destination_account_id"],
        transfer["source_asset_id"].split("#")[1],
    ):
        parsed = AccountAddress.from_i105(
            account,
            expected_discriminant=transfer["account_chain_discriminant"],
        )
        assert parsed.to_i105(transfer["account_chain_discriminant"]) == account
    client = NexusAppClient(
        NexusAppConfig(
            network_id=FIXTURE_NETWORK_ID,
            account_chain_discriminant=FIXTURE_CHAIN_DISCRIMINANT,
            authority=transfer["authority"],
            signing_public_key=bytes.fromhex(approval["signing_public_key_hex"]),
        ),
        transaction_codec=DefaultNexusTransactionCodec(),
    )

    draft = client.build_transfer_draft(
        NexusTransferInput(
            source_asset_id=transfer["source_asset_id"],
            quantity=transfer["quantity"],
            destination_account_id=transfer["destination_account_id"],
            fee_payment=FEE_PAYMENT,
            metadata=transfer["metadata"],
            creation_time_ms=transfer["creation_time_ms"],
            ttl_ms=transfer["ttl_ms"],
            nonce=transfer["nonce"],
        )
    )

    assert draft.signable.payload_bytes.hex() == expected["payload_bytes_hex"]
    assert draft.signable.payload_hash_hex == expected["payload_hash_hex"]


def test_nexus_draft_rebuild_retains_native_timing_and_nested_inputs(monkeypatch):
    from types import SimpleNamespace

    now = 1_700_000_000
    clock = SimpleNamespace(time=lambda: now)
    monkeypatch.setattr("iroha_python.tx.time", clock)
    client = NexusAppClient(
        NexusAppConfig(
            network_id=FIXTURE_NETWORK_ID,
            account_chain_discriminant=FIXTURE_CHAIN_DISCRIMINANT,
            authority=FIXTURE_ACCOUNT_ID,
            signing_public_key=FIXTURE_PUBLIC_KEY,
        ),
        transaction_codec=DefaultNexusTransactionCodec(),
    )
    fee = {"payer": "authority", "value": {"charge_limits": [], "gas_limit": None}}
    metadata = {"details": {"memo": ["invoice"]}}
    transfer = NexusTransferInput(
        source_asset_id=FIXTURE_SOURCE_ASSET_ID,
        quantity="1.25",
        destination_account_id=FIXTURE_DESTINATION_ACCOUNT_ID,
        fee_payment=fee,
        metadata=metadata,
    )
    draft = client.build_transfer_draft(transfer)
    explicit = client.build_transfer_draft(replace(transfer, creation_time_ms=now * 1000, ttl_ms=100_000))
    assert draft.signable.payload_bytes == explicit.signable.payload_bytes
    now += 10
    metadata["details"]["memo"].append("later")
    fee["value"]["gas_limit"] = 17
    rebuilt = client.build_transfer_draft(draft.input)
    assert rebuilt.signable.payload_bytes == draft.signable.payload_bytes
    assert rebuilt.signable.payload_hash_hex == draft.signable.payload_hash_hex
    assert draft.input.creation_time_ms == 1_700_000_000_000
    assert draft.input.ttl_ms == 100_000
    assert transfer.creation_time_ms is None and transfer.ttl_ms is None


def test_nexus_draft_keeps_resolved_input_separate_from_the_custom_codec(monkeypatch):
    client, draft, _ = _client_for_finalized_result({})
    codec = client.transaction_codec
    seen = []

    def record(payload):
        seen.append((payload["creation_time_ms"], payload["ttl_ms"], payload["nonce"]))
        payload["fee_payment"]["value"]["charge_limits"].append("later")
        payload["metadata"]["memo"].clear()
        return FIXTURE_PAYLOAD

    monkeypatch.setattr(codec, "build_transfer_payload", record)
    transfer = replace(
        draft.input, creation_time_ms=0, ttl_ms=None, nonce=7, metadata={"memo": ["invoice"]},
        fee_payment={"payer": "authority", "value": {"charge_limits": [], "gas_limit": None}},
    )
    result = client.build_transfer_draft(transfer)
    assert seen == [(0, 100_000, 7)]
    for value in (transfer, result.input):
        assert not value.fee_payment["value"]["charge_limits"]
        assert list(value.metadata["memo"]) == ["invoice"]


@pytest.mark.parametrize("timing", [{"ttl_ms": 0}, {"nonce": 0}, {"nonce": 1 << 32}, {"creation_time_ms": -1}])
def test_nexus_draft_validates_timing_before_a_custom_codec(timing):
    client, draft, _ = _client_for_finalized_result({})
    with pytest.raises((ValueError, NexusAppError)):
        client.build_transfer_draft(replace(draft.input, **timing))
    assert len(client.transaction_codec.built) == 1


def test_nexus_app_rejects_wrong_chain_transfer_and_approval_accounts():
    transfer = FIXTURE["transfer_input"]
    wrong_chain_destination = AccountAddress.from_i105(
        transfer["destination_account_id"],
        expected_discriminant=FIXTURE_CHAIN_DISCRIMINANT,
    ).to_i105(FIXTURE_CHAIN_DISCRIMINANT + 1)
    client = NexusAppClient(
        NexusAppConfig(
            network_id=FIXTURE_NETWORK_ID,
            account_chain_discriminant=FIXTURE_CHAIN_DISCRIMINANT,
            authority=transfer["authority"],
            signing_public_key=FIXTURE_PUBLIC_KEY,
        ),
        transaction_codec=DefaultNexusTransactionCodec(),
    )

    with pytest.raises(NexusAppError) as excinfo:
        client.build_transfer_draft(
            NexusTransferInput(
                source_asset_id=transfer["source_asset_id"],
                quantity=transfer["quantity"],
                destination_account_id=wrong_chain_destination,
                fee_payment=FEE_PAYMENT,
            )
        )

    assert excinfo.value.code == "invalid_account_id"

    with pytest.raises(NexusAppError) as scope_excinfo:
        client.build_transfer_draft(
            NexusTransferInput(
                source_asset_id=f'{transfer["source_asset_id"]}#dataspace:01',
                quantity=transfer["quantity"],
                destination_account_id=transfer["destination_account_id"],
                fee_payment=FEE_PAYMENT,
            )
        )
    assert scope_excinfo.value.code == "invalid_account_id"

    wrong_chain_authority = AccountAddress.from_i105(
        transfer["authority"],
        expected_discriminant=FIXTURE_CHAIN_DISCRIMINANT,
    ).to_i105(FIXTURE_CHAIN_DISCRIMINANT + 1)
    approval_client = NexusAppClient(
        NexusAppConfig(
            network_id=NETWORK_ID,
            account_chain_discriminant=FIXTURE_CHAIN_DISCRIMINANT,
        ),
        connect_transport=FakeConnect(
            FIXTURE_SIGNATURE,
            account_id=wrong_chain_authority,
            signing_public_key=FIXTURE_PUBLIC_KEY,
        ),
    )
    with pytest.raises(NexusAppError) as approval_excinfo:
        approval_client.await_approval(_nexus_connect_session())
    assert approval_excinfo.value.code == "invalid_account_id"


def test_default_connect_starts_encrypted_traffic_after_rust_approval():
    from iroha_python import connect
    from iroha_python.nexus_app import DefaultNexusConnectTransport, _DefaultConnectState

    directory = Path(__file__).resolve().parents[3] / "fixtures/connect"
    vector = json.loads((directory / "session_vectors.json").read_bytes())
    relay = json.loads((directory / "relay_frames_v1.json").read_bytes())
    network = NetworkId.parse(vector["network_id"])
    pair = connect.ConnectKeyPair(
        private_key=bytes.fromhex(vector["app_sk_hex"]), public_key=bytes.fromhex(vector["app_pk_hex"])
    )
    preview = connect.create_connect_session_preview(
        network_id=network, nonce=bytes.fromhex(vector["nonce_hex"]), app_key_pair=pair
    )

    class Relay:
        def send_binary(self, payload):
            frame = connect.decode_connect_frame(payload)
            assert frame.sid == preview.sid_bytes
            assert frame.sequence == 1
            assert frame.control.app_public_key == pair.public_key

        def recv(self):
            return bytes.fromhex(relay["approve"]["hex"])

    state = _DefaultConnectState(preview=preview, torii_client=None, ws=Relay())
    session = NexusConnectSession(
        sid=preview.sid_base64url, network_id=network, app_public_key=pair.public_key,
        nonce=preview.nonce, wallet_launch_uri=preview.wallet_uri, app_session=state,
        token_relay=vector["tokens"]["relay"],
    )
    transport = DefaultNexusConnectTransport()
    result = transport.await_approval(session, NexusAppConfig(network_id=network, account_chain_discriminant=753))
    assert result["signing_public_key"].hex() == vector["approval"]["account_public_key_hex"]
    payload = connect.ConnectSignRequestTxPayload(tx_bytes=b"transaction")
    sent = state.connect_session.encrypt_app_to_wallet(payload)
    assert sent.sequence == 2
    assert connect.open_connect_payload(bytes.fromhex(vector["k_app_hex"]), sent).payload == payload
    response = connect.ConnectSignResultErrPayload(code="denied", message="denied")
    received = connect.seal_connect_payload(
        bytes.fromhex(vector["k_wallet_hex"]), preview.sid_bytes,
        direction=connect.ConnectDirection.WALLET_TO_APP, sequence=2, payload=response,
    )
    assert state.connect_session.decrypt(received).payload == response
    with pytest.raises(ValueError):
        state.connect_session.decrypt(received)


@pytest.mark.parametrize("algorithm", ["ml-dsa", "ml-dsa-87", "ed25519", "sm2", "gost3410-2012-256-paramset-a"])
def test_account_algorithm_drives_wallet_signature_verification(algorithm):
    from iroha_python import crypto
    from iroha_python.nexus_app import (
        _normalize_signature,
        _require_account_signing_key,
        _single_key_account,
        _validate_signature_for_payload,
    )

    key = crypto.derive_keypair_from_seed(bytes([0x68]) * 32, algorithm)
    account = AccountAddress.from_account(public_key=key.public_key, algorithm=algorithm).to_i105(FIXTURE_CHAIN_DISCRIMINANT)
    actual_algorithm, _ = _single_key_account(account, FIXTURE_CHAIN_DISCRIMINANT)
    assert actual_algorithm == algorithm
    public_key = _require_account_signing_key(
        account, FIXTURE_CHAIN_DISCRIMINANT, ("signing_public_key", key.public_key)
    )
    assert public_key == key.public_key
    message = b"wallet transaction payload"
    raw = crypto.sign(algorithm, key.private_key, crypto.hash_blake2b_32(message))
    sig = _normalize_signature({"signature": raw, "algorithm": algorithm}, actual_algorithm)
    _validate_signature_for_payload(public_key, message, sig)
    with pytest.raises(NexusAppError, match="algorithm"):
        _normalize_signature({"signature": raw, "algorithm": "ml-dsa" if algorithm == "ed25519" else "ed25519"}, actual_algorithm)


@pytest.mark.parametrize("key_source", ["session", "config"])
def test_request_signature_uses_the_bound_account_key_when_signable_omits_it(key_source):
    connect = FakeConnect(FIXTURE_SIGNATURE)
    client = NexusAppClient(
        NexusAppConfig(
            network_id=FIXTURE_NETWORK_ID,
            account_chain_discriminant=FIXTURE_CHAIN_DISCRIMINANT,
            authority=FIXTURE_ACCOUNT_ID,
            signing_public_key=FIXTURE_PUBLIC_KEY if key_source == "config" else None,
        ),
        connect_transport=connect,
    )
    session = _nexus_connect_session(
        network_id=FIXTURE_NETWORK_ID,
        approved_account=FIXTURE_ACCOUNT_ID,
        signing_public_key=FIXTURE_PUBLIC_KEY if key_source == "session" else None,
    )
    signable = NexusSignableTransaction(
        payload_bytes=FIXTURE_PAYLOAD,
        payload_hash_hex=FIXTURE["expected"]["payload_hash_hex"],
        authority=FIXTURE_ACCOUNT_ID,
        signature_algorithm="ed25519",
    )
    assert client.request_signature(session, signable) == NexusWalletSignature(
        FIXTURE_SIGNATURE, "ed25519"
    )

    connect.signature = bytes([FIXTURE_SIGNATURE[0] ^ 1]) + FIXTURE_SIGNATURE[1:]
    with pytest.raises(NexusAppError) as invalid:
        client.request_signature(session, signable)
    assert invalid.value.code == "invalid_signature"
    assert connect.requested_payloads == [FIXTURE_PAYLOAD, FIXTURE_PAYLOAD]


def test_nexus_app_runs_wallet_transfer_flow():
    payload = FIXTURE_PAYLOAD
    signed = b"signed-transaction"
    hash_hex = "b" * 64
    connect = FakeConnect(
        FIXTURE_SIGNATURE,
        signing_public_key=FIXTURE_PUBLIC_KEY,
        account_id=FIXTURE_ACCOUNT_ID,
    )
    codec = FakeCodec(
        payload,
        signed,
        hash_hex,
        expected_signature=FIXTURE_SIGNATURE,
        expected_signing_public_key=FIXTURE_PUBLIC_KEY,
        expected_authority=FIXTURE_ACCOUNT_ID,
    )
    torii = FakeTorii()
    client = NexusAppClient(
        NexusAppConfig(
            network_id=NETWORK_ID,
            account_chain_discriminant=FIXTURE_CHAIN_DISCRIMINANT,
            signing_public_key=FIXTURE_PUBLIC_KEY,
        ),
        connect_transport=connect,
        transaction_codec=codec,
        torii_client=torii,
    )

    session = client.start_connect()
    approval = client.await_approval(session)
    assert isinstance(approval, NexusApprovedAccount)
    with pytest.raises(TypeError):
        iter(approval)
    receipt = client.transfer_with_wallet(
        approval.session,
        NexusTransferInput(
            source_asset_id=f"asset#{FIXTURE_ACCOUNT_ID}",
            quantity=1,
            destination_account_id=FIXTURE_DESTINATION_ACCOUNT_ID,
            fee_payment=FEE_PAYMENT,
        ),
    )

    assert receipt.signed_transaction == signed
    assert receipt.signed_transaction_hash_hex == hash_hex
    assert connect.requested_payloads == [payload]
    assert torii.submitted == [signed]
    assert torii.waited == [hash_hex]


def test_nexus_app_rejects_approved_account_key_substitution():
    error_case = next(
        case
        for case in FIXTURE["error_cases"]
        if case["name"] == "approval signing key mismatch"
    )
    approval_frame = error_case["approval_frame"]
    client = NexusAppClient(
        NexusAppConfig(
            network_id=NETWORK_ID,
            account_chain_discriminant=FIXTURE_CHAIN_DISCRIMINANT,
        ),
        connect_transport=FakeConnect(
            FIXTURE_SIGNATURE,
            account_id=approval_frame["account_id"],
            signing_public_key=bytes.fromhex(
                approval_frame["signing_public_key_hex"]
            ),
        ),
    )

    with pytest.raises(NexusAppError) as excinfo:
        client.await_approval(_nexus_connect_session())

    assert excinfo.value.code == error_case["expected_code"]


def test_nexus_app_rejects_approval_session_substitution():
    error_case = next(
        case
        for case in FIXTURE["error_cases"]
        if case["name"] == "approval session substitution"
    )
    approval_frame = error_case["approval_frame"]
    caller_session = _nexus_connect_session()
    client = NexusAppClient(
        NexusAppConfig(
            network_id=NETWORK_ID,
            account_chain_discriminant=FIXTURE_CHAIN_DISCRIMINANT,
        ),
        connect_transport=FakeConnect(
            FIXTURE_SIGNATURE,
            approval={
                "account_id": approval_frame["account_id"],
                "signing_public_key": bytes.fromhex(
                    approval_frame["signing_public_key_hex"]
                ),
                "session": approval_frame["session"],
            },
        ),
    )

    with pytest.raises(NexusAppError) as excinfo:
        client.await_approval(caller_session)

    assert excinfo.value.code == error_case["expected_code"]
    assert caller_session.sid == _nexus_connect_session().sid


def test_nexus_app_rejects_transport_network_substitution():
    other_network = NetworkId.from_bytes(bytes([0xA7]) * 32)
    client = NexusAppClient(
        NexusAppConfig(
            network_id=NETWORK_ID,
            account_chain_discriminant=FIXTURE_CHAIN_DISCRIMINANT,
        ),
        connect_transport=FakeConnect(
            FIXTURE_SIGNATURE,
            session_network_id=other_network,
        ),
    )

    with pytest.raises(NexusAppError) as excinfo:
        client.start_connect()

    assert excinfo.value.code == "connect_identity_substituted"


def test_nexus_connect_session_rejects_sid_substitution():
    exact = _nexus_connect_session()
    substituted_sid = ("A" if exact.sid[0] != "A" else "B") + exact.sid[1:]

    with pytest.raises(ValueError, match="sid does not match"):
        NexusConnectSession(
            sid=substituted_sid,
            network_id=exact.network_id,
            app_public_key=exact.app_public_key,
            nonce=exact.nonce,
            wallet_launch_uri=exact.wallet_launch_uri,
        )


@pytest.mark.parametrize(
    "algorithm",
    UNSUPPORTED_SIGNATURE_ALGORITHMS,
)
def test_nexus_app_rejects_unsupported_signature_algorithm(algorithm):
    client = NexusAppClient(
        NexusAppConfig(
            network_id=NETWORK_ID,
            account_chain_discriminant=FIXTURE_CHAIN_DISCRIMINANT,
            authority=FIXTURE_ACCOUNT_ID,
            signing_public_key=FIXTURE_PUBLIC_KEY,
        ),
        transaction_codec=FakeCodec(
            b"payload", b"signed", "c" * 64, expected_authority=FIXTURE_ACCOUNT_ID
        ),
    )
    draft = client.build_transfer_draft(
        NexusTransferInput(
            source_asset_id=f"asset#{FIXTURE_ACCOUNT_ID}",
            quantity=1,
            destination_account_id=FIXTURE_DESTINATION_ACCOUNT_ID,
            fee_payment=FEE_PAYMENT,
        )
    )

    with pytest.raises(NexusAppError) as excinfo:
        client.finalize_and_submit(
            draft.signable,
            {"algorithm": algorithm, "signature": bytes([0]) * 64},
            wait=False,
        )

    assert excinfo.value.code == "unsupported_signature_algorithm"


@pytest.mark.parametrize(
    "algorithm",
    UNSUPPORTED_SIGNATURE_ALGORITHMS,
)
def test_nexus_app_rejects_unsupported_signable_signature_algorithm(algorithm):
    client = NexusAppClient(
        NexusAppConfig(
            network_id=NETWORK_ID,
            account_chain_discriminant=FIXTURE_CHAIN_DISCRIMINANT,
            authority=FIXTURE_ACCOUNT_ID,
            signing_public_key=FIXTURE_PUBLIC_KEY,
        ),
        transaction_codec=FakeCodec(
            b"payload", b"signed", "c" * 64, expected_authority=FIXTURE_ACCOUNT_ID
        ),
    )
    draft = client.build_transfer_draft(
        NexusTransferInput(
            source_asset_id=f"asset#{FIXTURE_ACCOUNT_ID}",
            quantity=1,
            destination_account_id=FIXTURE_DESTINATION_ACCOUNT_ID,
            fee_payment=FEE_PAYMENT,
        )
    )
    signable = replace(draft.signable, signature_algorithm=algorithm)

    with pytest.raises(NexusAppError) as excinfo:
        client.finalize_and_submit(
            signable,
            {"algorithm": "ed25519", "signature": bytes([7]) * 64},
            wait=False,
        )

    assert excinfo.value.code == "unsupported_signature_algorithm"


def _client_for_finalized_result(result, *, submit_result=None):
    torii = FakeTorii(submit_result=submit_result)
    client = NexusAppClient(
        NexusAppConfig(
            network_id=NETWORK_ID,
            account_chain_discriminant=FIXTURE_CHAIN_DISCRIMINANT,
            authority=FIXTURE_ACCOUNT_ID,
            signing_public_key=FIXTURE_PUBLIC_KEY,
        ),
        transaction_codec=FinalizedResultCodec(result),
        torii_client=torii,
    )
    draft = client.build_transfer_draft(
        NexusTransferInput(
            source_asset_id=f"asset#{FIXTURE_ACCOUNT_ID}",
            quantity=1,
            destination_account_id=FIXTURE_DESTINATION_ACCOUNT_ID,
            fee_payment=FEE_PAYMENT,
        )
    )
    return client, draft, torii


@pytest.mark.parametrize(
    "options",
    [
        {"scope": "local"},
        {"success_statuses": "local"},
        {"additional_failure_statuses": "local"},
        {"max_attempts": 0},
        {"timeout": 0},
        {"on_status": False},
    ],
)
def test_nexus_app_rejects_invalid_transaction_wait_options_before_submission(options):
    client, draft, torii = _client_for_finalized_result(
        {"signed_transaction": b"signed", "hash_hex": "d" * 64}
    )

    with pytest.raises(NexusAppError) as excinfo:
        client.finalize_and_submit(
            draft.signable,
            NexusWalletSignature(FIXTURE_SIGNATURE, "ed25519"),
            wait_options=options,
        )

    assert excinfo.value.code == "invalid_wait_options"
    assert torii.submitted == []
    assert torii.waited == []


def test_wallet_transfer_rejects_impossible_wait_before_requesting_a_signature(monkeypatch):
    client, draft, torii = _client_for_finalized_result(
        {"signed_transaction": b"signed", "hash_hex": "d" * 64}
    )
    session = _nexus_connect_session(
        approved_account=FIXTURE_ACCOUNT_ID, signing_public_key=FIXTURE_PUBLIC_KEY,
    )
    monkeypatch.setattr(
        client, "request_signature", lambda *_: pytest.fail("invalid wait must not reach the wallet")
    )
    with pytest.raises(NexusAppError) as excinfo:
        client.transfer_with_wallet(session, draft.input, wait_options={"timeout": 0})
    assert excinfo.value.code == "invalid_wait_options"
    assert torii.submitted == []


@pytest.mark.parametrize("options", [
    {"wait": "false"}, {"wait": None}, {"wait": 0},
    {"wait": False, "wait_options": {"timeout": 10}},
])
def test_nexus_rejects_ambiguous_wait_mode_before_submission(options):
    client, draft, torii = _client_for_finalized_result(
        {"signed_transaction": b"signed", "hash_hex": "d" * 64}
    )
    with pytest.raises(NexusAppError) as exc:
        client.finalize_and_submit(
            draft.signable, NexusWalletSignature(FIXTURE_SIGNATURE, "ed25519"), **options,
        )
    assert exc.value.code == "invalid_wait_options"
    assert torii.submitted == []
    assert torii.waited == []


@pytest.mark.parametrize("interrupt", [CancelledError, KeyboardInterrupt])
@pytest.mark.parametrize("stage", ["dispatch", "receipt", "wait"])
def test_nexus_interruption_preserves_local_hash_and_original_exception(monkeypatch, interrupt, stage):
    wire, hash_hex = signed_transaction_fixture()
    client, draft, torii = _client_for_finalized_result(
        {"signed_transaction": wire, "hash_hex": hash_hex}
    )
    interrupted = interrupt("interrupted")

    class Receipt(dict):
        def keys(self):
            raise interrupted

        def __iter__(self):
            raise interrupted

    def submit(payload):
        torii.submitted.append(payload)
        if stage == "dispatch":
            raise interrupted
        if stage == "receipt":
            return Receipt(transaction_receipt_fixture()["receipt"])
        return None

    def wait(transaction_hash):
        torii.waited.append(transaction_hash)
        raise interrupted

    monkeypatch.setattr(torii, "submit_transaction", submit)
    monkeypatch.setattr(torii, "wait_for_transaction_status", wait)
    with pytest.raises(interrupt) as exc:
        client.finalize_and_submit(draft.signable, NexusWalletSignature(FIXTURE_SIGNATURE, "ed25519"))
    assert exc.value is interrupted
    assert exc.value.signed_transaction_hash_hex == hash_hex
    assert torii.submitted == [wire]
    assert torii.waited == ([hash_hex] if stage == "wait" else [])


def test_nexus_app_forwards_only_current_transaction_wait_options():
    client, draft, torii = _client_for_finalized_result(
        {"signed_transaction": b"signed", "hash_hex": "d" * 64}
    )
    def callback(*_args):
        return None

    options = {
        "interval": 0.25,
        "timeout": 5.0,
        "max_attempts": 4,
        "on_status": callback,
    }

    client.finalize_and_submit(
        draft.signable,
        NexusWalletSignature(FIXTURE_SIGNATURE, "ed25519"),
        wait_options=options,
    )

    forwarded, = torii.wait_options
    assert callable(forwarded["on_status"])
    assert forwarded == {**options, "on_status": forwarded["on_status"]}
    assert options["on_status"] is callback


@pytest.mark.parametrize("missing", [True, False])
def test_nexus_app_requires_a_transaction_status_waiter_before_submission(monkeypatch, missing):
    wire, hash_hex = signed_transaction_fixture()
    client, draft, torii = _client_for_finalized_result(
        {"signed_transaction": wire, "hash_hex": hash_hex}
    )
    if missing:
        monkeypatch.delattr(type(torii), "wait_for_transaction_status")
    else:
        monkeypatch.setattr(torii, "wait_for_transaction_status", None)
    signature = NexusWalletSignature(FIXTURE_SIGNATURE, "ed25519")
    with pytest.raises(NexusAppError) as error:
        client.finalize_and_submit(draft.signable, signature)
    assert error.value.code == "status_wait_unavailable"
    assert torii.submitted == []

    receipt = client.finalize_and_submit(draft.signable, signature, wait=False)
    assert receipt.status is None
    assert torii.submitted == [wire]


@pytest.mark.parametrize(
    "overrides",
    [
        {"hash": "ab" * 32},
        {"scope": "local"},
        {"resolved_from": "cache"},
        {"resolved_from": "queue"},
        {"status": {"kind": "Committed", "block_height": 7}},
        {"status": {"kind": "Rejected", "block_height": 7}},
        {"status": {"kind": "Applied"}},
        {"status": {"kind": "Applied", "block_height": 1 << 64}},
        {"status": "Applied"},
        {"details": "unsupported"},
    ],
)
def test_nexus_app_checks_delegated_transaction_status_before_return(monkeypatch, overrides):
    wire, hash_hex = signed_transaction_fixture()
    client, draft, torii = _client_for_finalized_result(
        {"signed_transaction": wire, "hash_hex": hash_hex}
    )
    wait = torii.wait_for_transaction_status
    monkeypatch.setattr(torii, "wait_for_transaction_status", lambda h: {**wait(h), **overrides})
    with pytest.raises(NexusAppError) as error:
        client.finalize_and_submit(
            draft.signable, NexusWalletSignature(FIXTURE_SIGNATURE, "ed25519")
        )
    assert error.value.code == "status_wait_non_applied"
    assert torii.submitted == [wire]
    assert torii.waited == [hash_hex]


@pytest.mark.parametrize("stage", ["reused", "expired", "snapshot"])
def test_nexus_wait_observer_is_independent_and_scoped_to_wait(monkeypatch, stage):
    from types import SimpleNamespace

    wire, hash_hex = signed_transaction_fixture()
    client, draft, torii = _client_for_finalized_result(
        {"signed_transaction": wire, "hash_hex": hash_hex}
    )
    clock = SimpleNamespace(now=5.0, monotonic=lambda: clock.now)
    monkeypatch.setattr("iroha_python.nexus_app.time", clock)
    observed = []
    retained = []
    original = torii.wait_for_transaction_status

    class Record(dict):
        def get(self, *args, **kwargs):
            if stage == "snapshot":
                clock.now = 6.0
            return super().get(*args, **kwargs)

    def wait(h, *, on_status, **options):
        record = Record(original(h, **options))
        record["status"]["kind"] = "Rejected"
        retained.append(on_status)
        if stage == "expired":
            clock.now = 6.0
        on_status("Rejected", record, 1)
        return record

    def observe(kind, payload, attempt):
        observed.append((kind, attempt))
        if payload is not None:
            payload["status"]["kind"] = "Applied"

    monkeypatch.setattr(torii, "wait_for_transaction_status", wait)
    with pytest.raises(NexusAppError) as exc:
        client.finalize_and_submit(
            draft.signable, NexusWalletSignature(FIXTURE_SIGNATURE, "ed25519"),
            wait_options={"on_status": observe, "timeout": 1},
        )
    retained[0](None, None, 2)
    if stage == "reused":
        assert exc.value.code == "status_wait_non_applied"
        assert observed == [("Rejected", 1)]
    else:
        assert isinstance(exc.value.__cause__, TimeoutError)
        assert not observed
    assert exc.value.signed_transaction_hash_hex == hash_hex
    assert torii.submitted == [wire]
    assert torii.waited == [hash_hex]


@pytest.mark.parametrize("stage", ["return", "raise", "decode"])
@pytest.mark.parametrize("elapsed", [0.5, 1.0, 1.5])
def test_nexus_wait_deadline_preserves_submitted_identity(monkeypatch, stage, elapsed):
    from types import SimpleNamespace

    wire, hash_hex = signed_transaction_fixture()
    client, draft, torii = _client_for_finalized_result(
        {"signed_transaction": wire, "hash_hex": hash_hex}
    )
    now = 10.0
    clock = SimpleNamespace(monotonic=lambda: now)
    monkeypatch.setattr("iroha_python.nexus_app.time", clock)
    original = torii.wait_for_transaction_status
    failure = RuntimeError("custom status failure")

    class SlowResponse(dict):
        def get(self, *args, **kwargs):
            nonlocal now
            now = 10.0 + elapsed
            return super().get(*args, **kwargs)

    def wait(h, **options):
        nonlocal now
        response = original(h, **options)
        if stage == "decode":
            return SlowResponse(response)
        now += elapsed
        if stage == "raise":
            raise failure
        return response

    monkeypatch.setattr(torii, "wait_for_transaction_status", wait)

    def submit():
        return client.finalize_and_submit(
            draft.signable,
            NexusWalletSignature(FIXTURE_SIGNATURE, "ed25519"),
            wait_options={"timeout": 1},
        )

    if elapsed < 1 and stage != "raise":
        assert submit().status["hash"] == hash_hex
    else:
        with pytest.raises(NexusAppError) as exc:
            submit()
        assert exc.value.code == "status_wait_failed"
        assert exc.value.signed_transaction_hash_hex == hash_hex
        if elapsed >= 1:
            assert isinstance(exc.value.__cause__, TimeoutError)
            assert hash_hex in str(exc.value)
            if stage == "raise":
                assert exc.value.__context__ is failure
        else:
            assert exc.value.__cause__ is failure
    assert torii.submitted == [wire]
    assert torii.waited == [hash_hex]


def test_nexus_app_snapshots_the_waiter_and_returned_transaction_status(monkeypatch):
    wire, hash_hex = signed_transaction_fixture()
    client, draft, torii = _client_for_finalized_result(
        {"signed_transaction": wire, "hash_hex": hash_hex}
    )
    response = torii.wait_for_transaction_status(hash_hex)
    monkeypatch.setattr(torii, "wait_for_transaction_status", lambda h: response)
    submit = torii.submit_transaction

    def replace_waiter(payload):
        torii.wait_for_transaction_status = None
        return submit(payload)

    monkeypatch.setattr(torii, "submit_transaction", replace_waiter)
    receipt = client.finalize_and_submit(
        draft.signable, NexusWalletSignature(FIXTURE_SIGNATURE, "ed25519")
    )
    response["hash"] = "ab" * 32
    response["status"]["kind"] = "Rejected"
    assert receipt.status["hash"] == hash_hex
    assert receipt.status["status"]["kind"] == "Applied"
    assert torii.submitted == [wire]


@pytest.mark.parametrize(
    "finalized",
    [
        b"signed",
        {"signed_transaction": b"signed"},
        {"signedTransaction": b"signed", "hashHex": None},
    ],
    ids=["bytes-only", "missing-hash", "null-hash"],
)
def test_nexus_app_requires_custom_finalizer_transaction_hash(finalized):
    client, draft, torii = _client_for_finalized_result(finalized)

    with pytest.raises(NexusAppError) as excinfo:
        client.finalize_and_submit(
            draft.signable,
            NexusWalletSignature(FIXTURE_SIGNATURE, "ed25519"),
            wait=False,
        )

    assert excinfo.value.code == "invalid_transaction_hash"
    assert torii.submitted == []


@pytest.mark.parametrize(
    "hash_hex",
    [
        "a" * 63,
        "a" * 65,
        "a" * 64,
        "g" * 64,
        "A" * 64,
        "0x" + "a" * 64,
        " " + "a" * 64,
        bytes.fromhex("aa" * 32),
    ],
    ids=[
        "short",
        "long",
        "missing-marker",
        "non-hex",
        "uppercase",
        "prefixed",
        "whitespace",
        "raw-bytes",
    ],
)
def test_nexus_app_rejects_noncanonical_custom_finalizer_hash(hash_hex):
    client, draft, torii = _client_for_finalized_result(
        {"signed_transaction": b"signed", "hash_hex": hash_hex}
    )

    with pytest.raises(NexusAppError) as excinfo:
        client.finalize_and_submit(
            draft.signable,
            NexusWalletSignature(FIXTURE_SIGNATURE, "ed25519"),
            wait=False,
        )

    assert excinfo.value.code == "invalid_transaction_hash"
    assert torii.submitted == []


def test_nexus_app_rejects_retired_custom_finalizer_camel_case_fields():
    hash_hex = "d" * 64
    client, draft, torii = _client_for_finalized_result(
        {"signedTransaction": b"signed", "hashHex": hash_hex}
    )

    with pytest.raises(NexusAppError) as excinfo:
        client.finalize_and_submit(
            draft.signable,
            NexusWalletSignature(FIXTURE_SIGNATURE, "ed25519"),
            wait=False,
        )

    assert excinfo.value.code == "invalid_transaction_hash"
    assert torii.submitted == []


def test_nexus_app_accepts_the_checked_transaction_receipt():
    wire, hash_hex = signed_transaction_fixture()
    submission = transaction_receipt_fixture()["receipt"]
    client, draft, torii = _client_for_finalized_result(
        {"signed_transaction": wire, "hash_hex": hash_hex}, submit_result=submission
    )

    receipt = client.finalize_and_submit(
        draft.signable,
        NexusWalletSignature(FIXTURE_SIGNATURE, "ed25519"),
    )

    assert receipt.submission == submission
    assert receipt.submission is not submission
    assert receipt.submission["payload"] is not submission["payload"]
    submission["payload"].clear()
    submission.clear()
    assert receipt.submission == transaction_receipt_fixture()["receipt"]
    assert receipt.signed_transaction_hash_hex == hash_hex
    assert torii.submitted == [wire]
    assert torii.waited == [hash_hex]


def test_nexus_app_rejects_finalizer_hash_mismatch_before_signed_submission():
    wire, hash_hex = signed_transaction_fixture()
    client, draft, _ = _client_for_finalized_result(
        {"signed_transaction": wire, "hash_hex": "ab" * 32}
    )
    response = StubResponse(202)
    response.headers["x-iroha-entrypoint-hash"] = hash_hex
    response.headers["x-iroha-signed-transaction-hash"] = hash_hex
    session = RecordingSession(response)
    client.torii_client = ToriiClient("https://torii.example", session=session, chain_discriminant=753)
    with pytest.raises(NexusAppError, match="envelope hash"):
        client.finalize_and_submit(
            draft.signable, NexusWalletSignature(FIXTURE_SIGNATURE, "ed25519")
        )
    assert session.calls == []


@pytest.mark.parametrize("wait", [False, True])
@pytest.mark.parametrize("failure", ["lost", "invalid", "mismatch"])
def test_submission_failures_keep_local_hash_without_replaying(monkeypatch, wait, failure):
    wire, hash_hex = signed_transaction_fixture()
    client, draft, torii = _client_for_finalized_result(
        {"signed_transaction": wire, "hash_hex": hash_hex}
    )
    transport_error = TimeoutError("response lost after dispatch")

    def submit(payload):
        torii.submitted.append(payload)
        if failure == "lost":
            raise transport_error
        if failure == "invalid":
            return {"payload": {}}
        receipt = transaction_receipt_fixture()["receipt"]
        other = "hash:" + "AB" * 32 + "#B99E"
        receipt["payload"].update(entrypoint_hash=other, signed_transaction_hash=other)
        return receipt

    monkeypatch.setattr(torii, "submit_transaction", submit)
    with pytest.raises(NexusAppError) as exc:
        client.finalize_and_submit(
            draft.signable, NexusWalletSignature(FIXTURE_SIGNATURE, "ed25519"), wait=wait
        )
    assert exc.value.code == {
        "lost": "submit_failed",
        "invalid": "invalid_transaction_hash",
        "mismatch": "transaction_hash_mismatch",
    }[failure]
    assert exc.value.signed_transaction_hash_hex == hash_hex
    if failure == "lost":
        assert exc.value.__cause__ is transport_error
    assert torii.submitted == [wire]
    assert torii.waited == []


@pytest.mark.parametrize("stage", ["receipt", "status"])
def test_unreadable_submission_evidence_keeps_local_hash(stage, monkeypatch):
    from collections import UserDict

    wire, hash_hex = signed_transaction_fixture()
    failure = RuntimeError("response unavailable")

    class Unreadable(UserDict):
        def __iter__(self):
            raise failure

    client, draft, torii = _client_for_finalized_result(
        {"signed_transaction": wire, "hash_hex": hash_hex},
        submit_result=Unreadable({"payload": {}}) if stage == "receipt" else None,
    )
    if stage == "status":
        wait = torii.wait_for_transaction_status
        monkeypatch.setattr(torii, "wait_for_transaction_status", lambda h: Unreadable(wait(h)))
    with pytest.raises(NexusAppError) as exc:
        client.finalize_and_submit(
            draft.signable, NexusWalletSignature(FIXTURE_SIGNATURE, "ed25519")
        )
    assert exc.value.code == (
        "invalid_transaction_hash" if stage == "receipt" else "status_wait_non_applied"
    )
    assert exc.value.signed_transaction_hash_hex == hash_hex
    assert exc.value.__cause__ is failure
    assert torii.submitted == [wire]
    assert torii.waited == ([] if stage == "receipt" else [hash_hex])


def test_submission_snapshot_requires_an_exact_signed_hash():
    class HashLookalike:
        def __eq__(self, other):
            return True

    wire, hash_hex = signed_transaction_fixture()
    submission = transaction_receipt_fixture()["receipt"]
    submission["payload"]["signed_transaction_hash"] = HashLookalike()
    client, draft, torii = _client_for_finalized_result(
        {"signed_transaction": wire, "hash_hex": hash_hex}, submit_result=submission
    )
    with pytest.raises(NexusAppError) as exc:
        client.finalize_and_submit(
            draft.signable, NexusWalletSignature(FIXTURE_SIGNATURE, "ed25519")
        )
    assert exc.value.code == "invalid_transaction_hash"
    assert exc.value.signed_transaction_hash_hex == hash_hex
    assert torii.submitted == [wire]
    assert torii.waited == []


def test_submission_snapshot_survives_handler_mutations(monkeypatch):
    wire, hash_hex = signed_transaction_fixture()
    submission = transaction_receipt_fixture()["receipt"]
    client, draft, torii = _client_for_finalized_result(
        {"signed_transaction": wire, "hash_hex": hash_hex}, submit_result=submission
    )
    wait = torii.wait_for_transaction_status

    def observe(hash_hex):
        submission["payload"]["entrypoint_hash"] = "changed"
        submission["signature"] = "00"
        return wait(hash_hex)

    monkeypatch.setattr(torii, "wait_for_transaction_status", observe)
    receipt = client.finalize_and_submit(
        draft.signable, NexusWalletSignature(FIXTURE_SIGNATURE, "ed25519")
    )
    assert receipt.submission == transaction_receipt_fixture()["receipt"]
    assert torii.submitted == [wire]
    assert torii.waited == [hash_hex]


@pytest.mark.parametrize(
    "entrypoint_alias",
    ("entrypoint_hash_hex", "entrypointHashHex", "entrypointHash"),
)
def test_nexus_app_rejects_retired_submission_hash_aliases(entrypoint_alias):
    canonical_hash = "b" * 64
    submission = {"payload": {entrypoint_alias: canonical_hash}}
    client, draft, torii = _client_for_finalized_result(
        {"signed_transaction": b"signed", "hash_hex": canonical_hash},
        submit_result=submission,
    )

    with pytest.raises(NexusAppError) as excinfo:
        client.finalize_and_submit(
            draft.signable,
            NexusWalletSignature(FIXTURE_SIGNATURE, "ed25519"),
        )

    assert excinfo.value.code == "invalid_transaction_hash"
    assert torii.waited == []


@pytest.mark.parametrize("invalid", ["signed_only", "different_hash", "bare_hash"])
def test_nexus_app_rejects_unbound_signed_receipt_hash(invalid):
    wire, hash_hex = signed_transaction_fixture()
    submission = transaction_receipt_fixture()["receipt"]
    if invalid == "signed_only":
        del submission["payload"]["entrypoint_hash"]
    elif invalid == "different_hash":
        submission["payload"]["signed_transaction_hash"] = "hash:" + "AB" * 32 + "#B99E"
    else:
        submission["payload"]["signed_transaction_hash"] = hash_hex
    client, draft, torii = _client_for_finalized_result(
        {"signed_transaction": wire, "hash_hex": hash_hex}, submit_result=submission
    )

    with pytest.raises(NexusAppError) as excinfo:
        client.finalize_and_submit(
            draft.signable,
            NexusWalletSignature(FIXTURE_SIGNATURE, "ed25519"),
        )

    assert excinfo.value.code == "invalid_transaction_hash"
    assert torii.waited == []


def test_nexus_app_rejects_conflicting_custom_finalizer_hash_aliases():
    client, draft, torii = _client_for_finalized_result(
        {
            "signed_transaction": b"signed",
            "hash_hex": "c" * 64,
            "hashHex": "d" * 64,
        }
    )

    with pytest.raises(NexusAppError) as excinfo:
        client.finalize_and_submit(
            draft.signable,
            NexusWalletSignature(FIXTURE_SIGNATURE, "ed25519"),
            wait=False,
        )

    assert excinfo.value.code == "invalid_transaction_hash"
    assert torii.submitted == []


def test_nexus_app_rejects_missing_approval_fields():
    missing_account = NexusAppClient(
        NexusAppConfig(
            network_id=NETWORK_ID,
            account_chain_discriminant=FIXTURE_CHAIN_DISCRIMINANT,
        ),
        connect_transport=FakeConnect(bytes([7]) * 64, approval={}),
        transaction_codec=FakeCodec(b"payload", b"signed", "a" * 64),
    )

    with pytest.raises(NexusAppError) as account_exc:
        missing_account.await_approval(_nexus_connect_session())
    assert account_exc.value.code == "approval_missing_account"

    missing_key = NexusAppClient(
        NexusAppConfig(
            network_id=NETWORK_ID,
            account_chain_discriminant=FIXTURE_CHAIN_DISCRIMINANT,
        ),
        connect_transport=FakeConnect(bytes([7]) * 64, approval={"account_id": "not-an-i105-account"}),
        transaction_codec=FakeCodec(b"payload", b"signed", "a" * 64),
    )

    with pytest.raises(NexusAppError) as key_exc:
        missing_key.await_approval(_nexus_connect_session())
    assert key_exc.value.code == "invalid_account_id"


def test_nexus_app_rejects_authority_mismatch_before_wallet_signature():
    connect = FakeConnect(bytes([7]) * 64)
    client = NexusAppClient(
        NexusAppConfig(
            network_id=NETWORK_ID,
            account_chain_discriminant=FIXTURE_CHAIN_DISCRIMINANT,
            signing_public_key=FIXTURE_PUBLIC_KEY,
        ),
        connect_transport=connect,
        transaction_codec=FakeCodec(b"payload", b"signed", "a" * 64),
        torii_client=FakeTorii(),
    )
    session = _nexus_connect_session(
        approved_account=FIXTURE_ACCOUNT_ID,
        signing_public_key=FIXTURE_PUBLIC_KEY,
    )

    with pytest.raises(NexusAppError) as excinfo:
        client.transfer_with_wallet(
            session,
            NexusTransferInput(
                source_asset_id=f"asset#{FIXTURE_DESTINATION_ACCOUNT_ID}",
                quantity=1,
                destination_account_id=FIXTURE_DESTINATION_ACCOUNT_ID,
                fee_payment=FEE_PAYMENT,
                authority=FIXTURE_DESTINATION_ACCOUNT_ID,
            ),
        )

    assert excinfo.value.code == "approval_account_mismatch"
    assert connect.requested_payloads == []


def test_nexus_app_rejects_invalid_signature_length():
    client = NexusAppClient(
        NexusAppConfig(
            network_id=NETWORK_ID,
            account_chain_discriminant=FIXTURE_CHAIN_DISCRIMINANT,
            authority=FIXTURE_ACCOUNT_ID,
            signing_public_key=FIXTURE_PUBLIC_KEY,
        ),
        transaction_codec=FakeCodec(
            FIXTURE_PAYLOAD,
            b"signed",
            "c" * 64,
            expected_authority=FIXTURE_ACCOUNT_ID,
            expected_signature=FIXTURE_SIGNATURE,
            expected_signing_public_key=FIXTURE_PUBLIC_KEY,
        ),
        torii_client=FakeTorii(),
    )
    draft = client.build_transfer_draft(
        NexusTransferInput(
            source_asset_id=f"asset#{FIXTURE_ACCOUNT_ID}",
            quantity=1,
            destination_account_id=FIXTURE_DESTINATION_ACCOUNT_ID,
            fee_payment=FEE_PAYMENT,
        )
    )

    with pytest.raises(NexusAppError) as excinfo:
        client.finalize_and_submit(draft.signable, bytes([0]) * 63, wait=False)

    assert excinfo.value.code == "invalid_signature"

    with pytest.raises(NexusAppError) as bad_signature:
        client.finalize_and_submit(draft.signable, bytes([7]) * 64, wait=False)

    assert bad_signature.value.code == "invalid_signature"


def test_nexus_app_rejects_torii_hash_mismatch_and_maps_failures():
    hash_hex = "d" * 64
    client = NexusAppClient(
        NexusAppConfig(
            network_id=NETWORK_ID,
            account_chain_discriminant=FIXTURE_CHAIN_DISCRIMINANT,
            authority=FIXTURE_ACCOUNT_ID,
            signing_public_key=FIXTURE_PUBLIC_KEY,
        ),
        transaction_codec=FakeCodec(
            FIXTURE_PAYLOAD,
            b"signed",
            hash_hex,
            expected_authority=FIXTURE_ACCOUNT_ID,
            expected_signature=FIXTURE_SIGNATURE,
            expected_signing_public_key=FIXTURE_PUBLIC_KEY,
        ),
        torii_client=FakeTorii(submit_result=transaction_receipt_fixture()["receipt"]),
    )
    draft = client.build_transfer_draft(
        NexusTransferInput(
            source_asset_id=f"asset#{FIXTURE_ACCOUNT_ID}",
            quantity=1,
            destination_account_id=FIXTURE_DESTINATION_ACCOUNT_ID,
            fee_payment=FEE_PAYMENT,
        )
    )

    with pytest.raises(NexusAppError) as mismatch_exc:
        client.finalize_and_submit(draft.signable, NexusWalletSignature(FIXTURE_SIGNATURE, "ed25519"), wait=False)
    assert mismatch_exc.value.code == "transaction_hash_mismatch"

    submit_failure = NexusAppClient(
        NexusAppConfig(
            network_id=NETWORK_ID,
            account_chain_discriminant=FIXTURE_CHAIN_DISCRIMINANT,
            authority=FIXTURE_ACCOUNT_ID,
            signing_public_key=FIXTURE_PUBLIC_KEY,
        ),
        transaction_codec=FakeCodec(
            FIXTURE_PAYLOAD,
            b"signed",
            hash_hex,
            expected_authority=FIXTURE_ACCOUNT_ID,
            expected_signature=FIXTURE_SIGNATURE,
            expected_signing_public_key=FIXTURE_PUBLIC_KEY,
        ),
        torii_client=FakeTorii(submit_error=RuntimeError("down")),
    )
    draft = submit_failure.build_transfer_draft(
        NexusTransferInput(
            source_asset_id=f"asset#{FIXTURE_ACCOUNT_ID}",
            quantity=1,
            destination_account_id=FIXTURE_DESTINATION_ACCOUNT_ID,
            fee_payment=FEE_PAYMENT,
        )
    )
    with pytest.raises(NexusAppError) as submit_exc:
        submit_failure.finalize_and_submit(draft.signable, NexusWalletSignature(FIXTURE_SIGNATURE, "ed25519"), wait=False)
    assert submit_exc.value.code == "submit_failed"

    status_failure = NexusAppClient(
        NexusAppConfig(
            network_id=NETWORK_ID,
            account_chain_discriminant=FIXTURE_CHAIN_DISCRIMINANT,
            authority=FIXTURE_ACCOUNT_ID,
            signing_public_key=FIXTURE_PUBLIC_KEY,
        ),
        transaction_codec=FakeCodec(
            FIXTURE_PAYLOAD,
            b"signed",
            hash_hex,
            expected_authority=FIXTURE_ACCOUNT_ID,
            expected_signature=FIXTURE_SIGNATURE,
            expected_signing_public_key=FIXTURE_PUBLIC_KEY,
        ),
        torii_client=FakeTorii(wait_error=RuntimeError("timeout")),
    )
    draft = status_failure.build_transfer_draft(
        NexusTransferInput(
            source_asset_id=f"asset#{FIXTURE_ACCOUNT_ID}",
            quantity=1,
            destination_account_id=FIXTURE_DESTINATION_ACCOUNT_ID,
            fee_payment=FEE_PAYMENT,
        )
    )
    with pytest.raises(NexusAppError) as status_exc:
        status_failure.finalize_and_submit(draft.signable, NexusWalletSignature(FIXTURE_SIGNATURE, "ed25519"))
    assert status_exc.value.code == "status_wait_failed"


def test_nexus_app_fixture_error_codes_are_stable():
    expected_codes = {case["name"]: case["expected_code"] for case in FIXTURE["error_cases"]}
    assert expected_codes["unsupported signature algorithm"] == "unsupported_signature_algorithm"
    assert expected_codes["approval without signing key"] == "missing_signing_public_key"
    assert expected_codes["authority mismatch"] == "approval_account_mismatch"
    assert expected_codes["approval signing key mismatch"] == "approval_account_mismatch"
    assert expected_codes["approval session substitution"] == "approval_session_mismatch"


def test_nexus_app_multisig_approval_requires_a_supported_signing_controller():
    account = AccountAddress.from_multisig_policy(
        threshold=1,
        members=(MultisigMember(CurveId.ED25519, FIXTURE_PUBLIC_KEY, 1),),
    ).to_i105(FIXTURE_CHAIN_DISCRIMINANT)
    client = NexusAppClient(
        NexusAppConfig(
            network_id=NETWORK_ID,
            account_chain_discriminant=FIXTURE_CHAIN_DISCRIMINANT,
        ),
        connect_transport=FakeConnect(
            FIXTURE_SIGNATURE,
            account_id=account,
            signing_public_key=FIXTURE_PUBLIC_KEY,
        ),
    )
    with pytest.raises(NexusAppError) as failure:
        client.await_approval(_nexus_connect_session())
    assert failure.value.code == "missing_signing_public_key"


def test_default_codec_finalizer_gives_the_native_builder_the_signing_key():
    """The native builder carries the key as the transaction's witness and refuses a key
    that does not control the authority (``try_build_with_signature``)."""

    class Envelope:
        signed_transaction_versioned = b"signed"

        def hash_hex(self):
            return "d" * 64

    class RecordingBuilder:
        def __init__(self):
            self.calls = []

        def build_with_signature(self, signature, public_key):
            self.calls.append((signature, public_key))
            return Envelope()

    builder = RecordingBuilder()
    signable = NexusSignableTransaction(
        payload_bytes=FIXTURE_PAYLOAD,
        payload_hash_hex="c" * 64,
        authority=FIXTURE_ACCOUNT_ID,
        signature_algorithm="ed25519",
        native=builder,
    )
    finalized = DefaultNexusTransactionCodec().finalize_signed_transaction(
        signable,
        NexusWalletSignature(signature=FIXTURE_SIGNATURE, algorithm="ed25519"),
        bytearray(FIXTURE_PUBLIC_KEY),
    )
    assert builder.calls == [(FIXTURE_SIGNATURE, FIXTURE_PUBLIC_KEY)]
    assert type(builder.calls[0][1]) is bytes
    assert finalized["signed_transaction"] == b"signed"
    assert finalized["hash_hex"] == "d" * 64
