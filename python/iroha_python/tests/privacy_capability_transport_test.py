"""Fail-closed Python SDK tests for capability transport and X509 inspection."""

from __future__ import annotations

from types import SimpleNamespace

import pytest

import iroha_python
import iroha_python.client as client_module
import iroha_python.crypto as crypto_module
from iroha_python import (
    AccountAddress,
    Ed25519KeyPair,
    NetworkId,
    SorafsAliasPolicy,
    ToriiCanonicalRequestAuth,
)
from iroha_python.client import LocalSigningContext, ToriiClient

X509_PROTOCOL = "iroha-zk-x509-stark-p256-v1"
SIGNED_X509_WIRE = b"canonical-signed-x509-wire"
CANONICAL_GENESIS_HASH = bytes([0xA5]) * 32
NETWORK_ID = NetworkId.from_bytes(CANONICAL_GENESIS_HASH)
FOREIGN_NETWORK_ID = NetworkId.from_bytes(bytes([0xA7]) * 32)
CANONICAL_AUTH_PUBLIC_KEY = Ed25519KeyPair.from_private_key(bytes([0x11]) * 32).public_key
CANONICAL_AUTH = ToriiCanonicalRequestAuth(
    network_id=NETWORK_ID.literal,
    account_id=AccountAddress.from_account(algorithm="ed25519", public_key=CANONICAL_AUTH_PUBLIC_KEY).to_i105(0x02F1),
    signer=lambda _message: bytes([0x44]) * 64,
    timestamp_ms=4_102_444_801_000,
    nonce="privacy-capability-test",
    public_key=CANONICAL_AUTH_PUBLIC_KEY,
)


class _FakeCrypto:
    PRIVACY_EXACT12_CAPABILITY_MANIFEST_ARCHIVE_MAX_BYTES_V1 = 256 * 1024
    NetworkId = NetworkId

    def __init__(self, events: list[str]) -> None:
        self.events = events

    def privacy_exact12_capability_manifest_v1(
        self,
        archive: object,
    ) -> "_FakeManifest":
        self.events.append("decode-capabilities")
        if archive != b"canonical-exact12-manifest":
            raise ValueError("wrong manifest bytes")
        return _FakeManifest()

    def _fetch_privacy_exact12_capability_manifest_v1(
        self, client: ToriiClient, canonical_auth: ToriiCanonicalRequestAuth
    ) -> "_FakeManifest":
        # Transport control-flow test double; cryptographic acceptance is covered by Rust tests.
        archive = client_module._fetch_authenticated_privacy_capabilities_archive_v1(
            client, canonical_auth
        )
        return self.privacy_exact12_capability_manifest_v1(archive)


class _FakeManifest:
    """Opaque stand-in for the native manifest owner."""


def _client_with_crypto(
    monkeypatch: pytest.MonkeyPatch,
) -> tuple[ToriiClient, list[str]]:
    events: list[str] = []
    monkeypatch.setattr(client_module, "_CRYPTO_MODULE", _FakeCrypto(events))
    alias_policy = SorafsAliasPolicy(
        positive_ttl_secs=1,
        refresh_window_secs=1,
        hard_expiry_secs=1,
        negative_ttl_secs=1,
        revocation_ttl_secs=1,
        rotation_max_age_secs=1,
        successor_grace_secs=0,
        governance_grace_secs=0,
    )
    return (
        ToriiClient(
            "https://torii.invalid",
            sorafs_alias_policy=alias_policy,
            local_signing_context=LocalSigningContext(NETWORK_ID),
            chain_discriminant=753,
        ),
        events,
    )


def test_privacy_capabilities_fetches_and_preserves_exact_norito_manifest(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    client, events = _client_with_crypto(monkeypatch)
    response = SimpleNamespace(
        status_code=200,
        headers={"Content-Type": "application/x-norito"},
        content=b"canonical-exact12-manifest",
        text="",
        url="https://torii.invalid/v1/privacy/capabilities",
        history=[],
        close=lambda: None,
        iter_content=lambda **_kwargs: [b"canonical-exact12-manifest"],
    )
    requests: list[tuple[str, str, object, object, object]] = []

    def request(method: str, path: str, **kwargs: object) -> object:
        requests.append(
            (
                method,
                path,
                kwargs.get("headers"),
                kwargs.get("allow_retry"),
                kwargs.get("allow_redirects"),
            )
        )
        return response

    monkeypatch.setattr(client, "_request", request)
    manifest = client.privacy_capabilities_v1(canonical_auth=CANONICAL_AUTH)

    assert isinstance(manifest, _FakeManifest)
    assert requests[0][:2] == ("GET", "/v1/privacy/capabilities")
    header_plan = requests[0][2]
    assert header_plan["Accept"] == "application/x-norito"
    assert header_plan["Accept-Encoding"] == "identity"
    assert header_plan["Cache-Control"] == "no-store"
    assert header_plan.canonical_auth is CANONICAL_AUTH
    assert "X-Iroha-Account" not in header_plan
    assert requests[0][3:] == (False, False)
    assert events == ["decode-capabilities"]


def test_privacy_capabilities_rejects_json_and_never_invokes_native_decoder(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    client, events = _client_with_crypto(monkeypatch)
    response = SimpleNamespace(
        status_code=200,
        headers={"Content-Type": "application/json"},
        content=b"{}",
        text="",
        url="https://torii.invalid/v1/privacy/capabilities",
        history=[],
        close=lambda: None,
    )
    monkeypatch.setattr(client, "_request", lambda *_args, **_kwargs: response)

    with pytest.raises(ValueError, match="application/x-norito"):
        client.privacy_capabilities_v1(canonical_auth=CANONICAL_AUTH)
    assert events == []


@pytest.mark.parametrize("change", ["origin", "redirect", "encoding", "empty", "oversized", "length", "media-parameters"])
def test_capability_fetch_rejects_response_provenance_and_body_drift(
    monkeypatch: pytest.MonkeyPatch, change: str
) -> None:
    client, events = _client_with_crypto(monkeypatch)
    body = b"canonical-exact12-manifest"
    headers = {"Content-Type": "application/x-norito"}
    url = "https://torii.invalid/v1/privacy/capabilities"
    history: list[object] = []
    if change == "origin":
        url = "https://other.invalid/v1/privacy/capabilities"
    elif change == "redirect":
        history = [object()]
    elif change == "encoding":
        headers["Content-Encoding"] = "gzip"
    elif change == "empty":
        body = b""
    elif change == "oversized":
        body = b"x" * (256 * 1024 + 1)
    elif change == "length":
        headers["Content-Length"] = str(len(body) + 1)
    elif change == "media-parameters":
        headers["Content-Type"] = "application/x-norito; charset=utf-8"
    closed: list[bool] = []
    response = SimpleNamespace(
        status_code=200, headers=headers, url=url, history=history,
        close=lambda: closed.append(True),
        iter_content=lambda **_kwargs: [body],
    )
    monkeypatch.setattr(client, "_request", lambda *_args, **_kwargs: response)
    with pytest.raises(ValueError):
        client.privacy_capabilities_v1(canonical_auth=CANONICAL_AUTH)
    assert closed
    assert events == []


def test_capability_fetch_rejects_wrong_network_and_http_before_dispatch(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    client, events = _client_with_crypto(monkeypatch)
    monkeypatch.setattr(client, "_request", lambda *_args, **_kwargs: pytest.fail("must not dispatch"))
    auth = ToriiCanonicalRequestAuth(
        network_id=FOREIGN_NETWORK_ID.literal,
        account_id=CANONICAL_AUTH.account_id,
        signer=CANONICAL_AUTH.signer,
        timestamp_ms=CANONICAL_AUTH.timestamp_ms,
        nonce=CANONICAL_AUTH.nonce,
        public_key=CANONICAL_AUTH.public_key,
    )
    with pytest.raises(ValueError, match="different network"):
        client.privacy_capabilities_v1(canonical_auth=auth)
    client._base_url = "http://torii.invalid"
    with pytest.raises(ValueError, match="HTTPS"):
        client.privacy_capabilities_v1(canonical_auth=CANONICAL_AUTH)
    assert events == []


def test_capability_fetch_rejects_duck_typed_archive_owners() -> None:
    with pytest.raises(TypeError, match="configured SDK ToriiClient"):
        client_module._fetch_authenticated_privacy_capabilities_archive_v1(
            SimpleNamespace(canonical_archive=b"replayed"), CANONICAL_AUTH
        )


def test_crypto_x509_inspector_is_public_and_forwards_exact_network_id(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    calls: list[tuple[bytes, object]] = []

    def inspect(wire: bytes, network_id: object) -> dict[str, object]:
        calls.append((wire, network_id))
        return {"protocol_id": X509_PROTOCOL}

    monkeypatch.setattr(
        crypto_module,
        "_crypto",
        SimpleNamespace(
            inspect_signed_privacy_zk_x509_identity_presentation_action_v1=inspect
        ),
    )
    result = crypto_module.inspect_signed_privacy_zk_x509_identity_presentation_action_v1(
        bytearray(SIGNED_X509_WIRE),
        NETWORK_ID,
    )

    assert result == {"protocol_id": X509_PROTOCOL}
    assert calls == [(SIGNED_X509_WIRE, NETWORK_ID)]
    assert (
        iroha_python.inspect_signed_privacy_zk_x509_identity_presentation_action_v1
        is crypto_module.inspect_signed_privacy_zk_x509_identity_presentation_action_v1
    )
    assert "inspect_signed_privacy_zk_x509_identity_presentation_action_v1" in (
        iroha_python.__all__
    )


def test_crypto_x509_inspector_rejects_bad_inputs_and_native_contract_drift(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    inspect = crypto_module.inspect_signed_privacy_zk_x509_identity_presentation_action_v1
    with pytest.raises(TypeError, match="signed_transaction_versioned"):
        inspect("not-bytes", NETWORK_ID)  # type: ignore[arg-type]
    with pytest.raises(TypeError, match="network_id must be a NetworkId"):
        inspect(SIGNED_X509_WIRE, CANONICAL_GENESIS_HASH)  # type: ignore[arg-type]
    with pytest.raises(TypeError, match="network_id must be a NetworkId"):
        inspect(SIGNED_X509_WIRE, "chain/dev")  # type: ignore[arg-type]

    monkeypatch.setattr(crypto_module, "_crypto", SimpleNamespace())
    with pytest.raises(RuntimeError, match="rebuild the extension"):
        inspect(SIGNED_X509_WIRE, NETWORK_ID)

    monkeypatch.setattr(
        crypto_module,
        "_crypto",
        SimpleNamespace(
            inspect_signed_privacy_zk_x509_identity_presentation_action_v1=lambda *_: []
        ),
    )
    with pytest.raises(RuntimeError, match="invalid result"):
        inspect(SIGNED_X509_WIRE, NETWORK_ID)

    def reject(*_: object) -> None:
        raise RuntimeError("native detail must not escape")

    monkeypatch.setattr(
        crypto_module,
        "_crypto",
        SimpleNamespace(
            inspect_signed_privacy_zk_x509_identity_presentation_action_v1=reject
        ),
    )
    with pytest.raises(ValueError, match="invalid canonical signed ZK-X509"):
        inspect(SIGNED_X509_WIRE, NETWORK_ID)
