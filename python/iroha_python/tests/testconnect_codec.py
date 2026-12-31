from __future__ import annotations

import base64
import json
import subprocess
from pathlib import Path
from urllib.parse import quote

import iroha_native._loader as native_loader
import pytest

import iroha_python.connect as connect

_STALE_LIBPYTHON_PATH = (
    "target/kotodama-v1-uv-python/cpython-3.12.11-macos-aarch64-none/"
    "lib/libpython3.12.dylib"
)


class FakeToriiConnectClient:
    def __init__(self, *, response: object | None = None) -> None:
        self.calls: list[dict[str, object]] = []
        self.response = response

    def create_connect_session(self, payload: dict[str, object]) -> object:
        self.calls.append(dict(payload))
        if self.response is not None:
            return self.response
        sid = str(payload["sid"])
        network_id = connect.NetworkId.parse(str(payload["network_id"]))
        app_pk = str(payload["app_pk"])
        nonce = str(payload["nonce"])
        node = quote(str(payload.get("node", "")), safe="")
        app_token = _connect_token(0x61)
        wallet_token = _connect_token(0x62)
        management_token = _connect_token(0x63)
        relay_token = _connect_token(0x64)

        def role_uri(role: str, token: str) -> str:
            return (
                f"iroha://connect?sid={sid}&network_id={quote(network_id.literal, safe='')}"
                f"&app_pk={app_pk}&nonce={nonce}&node={node}&v=1&role={role}"
                f"&token={token}&relay={relay_token}"
            )

        return connect.ConnectSessionInfo(
            sid=sid,
            network_id=network_id,
            app_public_key=connect._decode_canonical_base64url(app_pk, 1184, "app_pk"),
            nonce=connect._decode_canonical_base64url(nonce, 16, "nonce"),
            wallet_uri=role_uri("wallet", wallet_token),
            app_uri=role_uri("app", app_token),
            app_token=app_token,
            wallet_token=wallet_token,
            management_token=management_token,
            relay_token=relay_token,
        )


def _connect_token(fill: int) -> str:
    return base64.urlsafe_b64encode(bytes([fill]) * 32).rstrip(b"=").decode("ascii")


def _network(fill: int = 0xA5) -> connect.NetworkId:
    return connect.NetworkId.from_bytes(bytes([fill]) * 32)


def _key_pair() -> connect.ConnectKeyPair:
    return connect.generate_connect_keypair()


# RFC 8032 section 7.1, TEST 1.
_ED25519_KEY = bytes.fromhex("d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a")
_ED25519_KEY_FRAME = connect.encode_connect_account_public_key("ed25519", _ED25519_KEY)


def test_connect_codec_fails_closed_when_native_unavailable(monkeypatch: pytest.MonkeyPatch) -> None:
    monkeypatch.setattr(connect, "_CODEC_MODULE", None)

    def _raise_native_unavailable() -> object:
        raise RuntimeError("extension missing")

    monkeypatch.setattr(connect, "load_crypto_extension", _raise_native_unavailable)
    with pytest.raises(RuntimeError, match="native Connect codec unavailable"):
        connect._require_codec_module()


def test_connect_codec_caches_native_module(monkeypatch: pytest.MonkeyPatch) -> None:
    module = object()
    monkeypatch.setattr(connect, "_CODEC_MODULE", None)

    def _load_native() -> object:
        return module

    monkeypatch.setattr(connect, "load_crypto_extension", _load_native)
    assert connect._require_codec_module() is module
    assert connect._require_codec_module() is module


def test_generate_connect_sid_matches_deterministic_vector() -> None:
    fixture_path = Path(__file__).resolve().parents[3] / "fixtures/connect/session_vectors.json"
    fixture = json.loads(fixture_path.read_bytes())
    app_public_key = bytes.fromhex(fixture["app_pk_hex"])
    nonce = bytes.fromhex(fixture["nonce_hex"])
    network_id = connect.NetworkId.parse(fixture["network_id"])
    sid = connect.generate_connect_sid(
        network_id=network_id, app_public_key=app_public_key, nonce=nonce
    )
    assert sid.sid_bytes.hex() == fixture["sid_hex"]
    assert sid.sid_base64url == fixture["sid_base64url"]
    approval = fixture["approval"]
    wallet_ciphertext = bytes.fromhex(approval["wallet_ct_hex"])
    keys = connect.decapsulate_connect_keys(
        bytes.fromhex(fixture["app_sk_hex"]), wallet_ciphertext, sid.sid_bytes
    )
    assert [key.hex() for key in keys] == [fixture["k_app_hex"], fixture["k_wallet_hex"]]
    account_public_key = bytes.fromhex(approval["account_public_key_frame_hex"])
    assert account_public_key == connect.encode_connect_account_public_key(
        approval["signature_algorithm"], bytes.fromhex(approval["account_public_key_hex"])
    )
    arguments = dict(
        network_id=network_id,
        sid=sid.sid_bytes,
        app_public_key=app_public_key,
        nonce=nonce,
        wallet_ciphertext=wallet_ciphertext,
        account_id=approval["account_id"],
        account_public_key=account_public_key,
        relay_token=fixture["tokens"]["relay"],
        permissions=None,
        proof=None,
        algorithm=approval["signature_algorithm"],
        signature=bytes.fromhex(approval["signature_hex"]),
    )
    assert connect.verify_connect_approval_signature(**arguments)
    changed = bytearray(wallet_ciphertext)
    changed[0] ^= 1
    assert not connect.verify_connect_approval_signature(**{**arguments, "wallet_ciphertext": changed})


@pytest.mark.parametrize("kind", ["open", "approve", "close"])
def test_connect_frame_matches_rust_relay_wire(kind: str) -> None:
    fixture_path = Path(__file__).resolve().parents[3] / "fixtures/connect/relay_frames_v1.json"
    vector = json.loads(fixture_path.read_bytes())[kind]
    encoded = bytes.fromhex(vector["hex"])
    frame = connect.decode_connect_frame(encoded)
    assert connect.encode_connect_frame(frame) == encoded
    if kind == "approve":
        assert isinstance(frame.control, connect.ConnectControlApprove)
        assert frame.control.wallet_ciphertext.hex() == vector["wallet_ct_hex"]
        assert frame.control.algorithm == vector["signature_algorithm"]
        session = json.loads(fixture_path.with_name("session_vectors.json").read_bytes())
        assert frame.control.account_public_key.hex() == session["approval"]["account_public_key_frame_hex"]
        assert connect.decode_connect_account_public_key(frame.control.account_public_key) == (
            vector["signature_algorithm"],
            bytes.fromhex(session["approval"]["account_public_key_hex"]),
        )
        assert frame.control.signature.hex() == vector["signature_hex"]
    with pytest.raises(ValueError):
        connect.decode_connect_frame(encoded + b"\x00")


def test_generate_connect_sid_binds_network_app_key_and_nonce() -> None:
    app_pk = _key_pair().public_key
    nonce = bytes(range(0xA0, 0xB0))
    expected = connect.generate_connect_sid(
        network_id=_network(), app_public_key=app_pk, nonce=nonce
    ).sid_bytes

    changed_app = bytearray(app_pk)
    changed_app[0] ^= 1
    changed_nonce = bytearray(nonce)
    changed_nonce[0] ^= 1
    assert connect.generate_connect_sid(
        network_id=_network(0xB5), app_public_key=app_pk, nonce=nonce
    ).sid_bytes != expected
    assert connect.generate_connect_sid(
        network_id=_network(), app_public_key=changed_app, nonce=nonce
    ).sid_bytes != expected
    assert connect.generate_connect_sid(
        network_id=_network(), app_public_key=app_pk, nonce=changed_nonce
    ).sid_bytes != expected


@pytest.mark.parametrize(
    ("kwargs", "match"),
    [
        (
            {"app_public_key": bytes(31), "nonce": bytes(16)},
            "app_public_key must be 1184 bytes",
        ),
        (
            {"app_public_key": bytes([1]) * 1184, "nonce": bytes(15)},
            "nonce must be 16 bytes",
        ),
        (
            {"app_public_key": bytes(1184), "nonce": bytes([1]) * 16},
            "app_public_key must not be all zero",
        ),
        (
            {"app_public_key": bytes([1]) * 1184, "nonce": bytes(16)},
            "nonce must not be all zero",
        ),
    ],
)
def test_generate_connect_sid_rejects_malformed_inputs(
    kwargs: dict[str, object],
    match: str,
) -> None:
    with pytest.raises((TypeError, ValueError), match=match):
        connect.generate_connect_sid(network_id=_network(), **kwargs)  # type: ignore[arg-type]


def test_generate_connect_sid_has_no_chain_id_compatibility_shim() -> None:
    with pytest.raises(TypeError, match="chain_id"):
        connect.generate_connect_sid(  # type: ignore[call-arg]
            chain_id="legacy",
            app_public_key=bytes([1]) * 32,
            nonce=bytes([2]) * 16,
        )


def test_create_connect_session_preview_builds_canonical_uris() -> None:
    key_pair = _key_pair()

    preview = connect.create_connect_session_preview(
        network_id=_network(),
        node=" torii.devnet.example ",
        nonce=bytes(range(0xA0, 0xB0)),
        app_key_pair=key_pair,
    )

    assert preview.network_id == _network()
    assert preview.node == "torii.devnet.example"
    assert preview.app_key_pair is key_pair
    parsed = connect.parse_connect_uri(preview.wallet_uri)
    assert parsed.sid == preview.sid_base64url
    assert parsed.network_id == preview.network_id
    assert parsed.app_public_key == key_pair.public_key
    assert parsed.nonce == preview.nonce


def test_connect_uri_rejects_duplicate_and_substituted_identity() -> None:
    preview = connect.create_connect_session_preview(
        network_id=_network(),
        nonce=bytes(range(0xA0, 0xB0)),
        app_key_pair=_key_pair(),
    )
    with pytest.raises(ValueError, match="exactly once"):
        connect.parse_connect_uri(f"{preview.wallet_uri}&sid={preview.sid_base64url}")
    with pytest.raises(ValueError, match="sid does not match"):
        connect.parse_connect_uri(
            preview.wallet_uri.replace(
                quote(_network().literal, safe=""),
                quote(_network(0xB5).literal, safe=""),
            )
        )
    with pytest.raises(ValueError, match="retired"):
        connect.parse_connect_uri(f"{preview.wallet_uri}&chain_id=legacy")


def test_connect_uri_accepts_only_the_exact_v1_preview_schema() -> None:
    preview = connect.create_connect_session_preview(
        network_id=_network(),
        nonce=bytes(range(0xA0, 0xB0)),
        app_key_pair=_key_pair(),
    )

    with pytest.raises(ValueError, match="exactly 1"):
        connect.parse_connect_uri(preview.wallet_uri.replace("v=1", "v=2"))
    with pytest.raises(ValueError, match="unsupported"):
        connect.parse_connect_uri(f"{preview.wallet_uri}&token=discarded")
    with pytest.raises(ValueError, match="fragment"):
        connect.parse_connect_uri(f"{preview.wallet_uri}#ignored")
    with pytest.raises(ValueError, match="exactly 1"):
        connect.build_connect_uri(
            connect.ConnectUri(
                sid=preview.sid_base64url,
                network_id=preview.network_id,
                app_public_key=preview.app_key_pair.public_key,
                nonce=preview.nonce,
                version=2,
            )
        )


def test_connect_secret_containers_redact_and_validate_at_construction() -> None:
    key_pair = _key_pair()
    assert key_pair.private_key.hex() not in repr(key_pair)
    assert key_pair.public_key.hex() in repr(key_pair)
    with pytest.raises(ValueError, match="does not match"):
        connect.ConnectKeyPair(
            private_key=key_pair.private_key,
            public_key=bytes([0x99]) * 1184,
        )
    with pytest.raises(TypeError, match="bytes-like"):
        connect.ConnectKeyPair(  # type: ignore[arg-type]
            private_key=32,
            public_key=key_pair.public_key,
        )
    with pytest.raises(TypeError, match="ConnectKeyPair"):
        connect.create_connect_session_preview(
            network_id=_network(),
            app_key_pair=object(),  # type: ignore[arg-type]
        )

    keys = connect.ConnectSessionKeys(
        app_to_wallet=bytes([0x81]) * 32,
        wallet_to_app=bytes([0x91]) * 32,
    )
    assert "81" * 32 not in repr(keys)
    assert "91" * 32 not in repr(keys)
    with pytest.raises(ValueError, match="distinct"):
        connect.ConnectSessionKeys(
            app_to_wallet=bytes([0x81]) * 32,
            wallet_to_app=bytes([0x81]) * 32,
        )

    tokens = connect.ConnectPreviewTokens(
        wallet=_connect_token(0x62),
        app=_connect_token(0x61),
        management=_connect_token(0x63),
        relay=_connect_token(0x64),
    )
    for token in (tokens.wallet, tokens.app, tokens.management, tokens.relay):
        assert token not in repr(tokens)


def test_native_connect_key_generation_does_not_derive_the_public_key_twice(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    class CountingCodec:
        generated = 0

        def generate_connect_keypair(self):
            self.generated += 1
            return bytes([0x41]) * 2400, bytes([0x51]) * 1184

    codec = CountingCodec()
    monkeypatch.setattr(connect, "_require_codec_module", lambda: codec)

    pair = connect.generate_connect_keypair()

    assert pair.private_key == bytes([0x41]) * 2400
    assert pair.public_key == bytes([0x51]) * 1184
    assert codec.generated == 1


def test_bootstrap_connect_preview_session_registers_and_extracts_tokens() -> None:
    client = FakeToriiConnectClient()

    result = connect.bootstrap_connect_preview_session(
        client,
        network_id=_network(),
        node="torii.devnet.example",
        nonce=bytes(range(0xA0, 0xB0)),
        app_key_pair=_key_pair(),
    )

    assert client.calls == [
        {
            "sid": result.preview.sid_base64url,
            "network_id": _network().literal,
            "app_pk": connect._to_base64url(result.preview.app_key_pair.public_key),
            "nonce": connect._to_base64url(result.preview.nonce),
            "node": "torii.devnet.example",
        }
    ]
    assert result.session is not None
    assert result.session.sid == result.preview.sid_base64url
    assert result.tokens is not None
    assert result.tokens.wallet == _connect_token(0x62)
    assert result.tokens.app == _connect_token(0x61)
    assert result.tokens.management == _connect_token(0x63)
    assert result.tokens.relay == _connect_token(0x64)


def test_bootstrap_connect_preview_session_can_skip_registration() -> None:
    client = FakeToriiConnectClient()

    result = connect.bootstrap_connect_preview_session(
        client,
        network_id=_network(),
        register=False,
        nonce=bytes(range(0xA0, 0xB0)),
        app_key_pair=_key_pair(),
    )

    assert client.calls == []
    assert result.session is None
    assert result.tokens is None
    assert result.preview.sid_base64url


def test_bootstrap_connect_preview_session_rejects_bad_options_before_registration() -> None:
    client = FakeToriiConnectClient()

    with pytest.raises(ValueError, match="unsupported session option"):
        connect.bootstrap_connect_preview_session(
            client,
            network_id=_network(),
            session_options={"ttl_ms": 1000},
            nonce=bytes(range(0xA0, 0xB0)),
            app_key_pair=_key_pair(),
        )

    assert client.calls == []


def test_bootstrap_connect_preview_session_rejects_identity_substitution() -> None:
    alternate = connect.create_connect_session_preview(
        network_id=_network(0xB5),
        nonce=bytes(range(0xA0, 0xB0)),
        app_key_pair=_key_pair(),
    )
    client = FakeToriiConnectClient()
    alternate_payload = {
        "sid": alternate.sid_base64url,
        "network_id": alternate.network_id.literal,
        "app_pk": connect._to_base64url(alternate.app_key_pair.public_key),
        "nonce": connect._to_base64url(alternate.nonce),
    }
    client.response = FakeToriiConnectClient().create_connect_session(alternate_payload)

    with pytest.raises(ValueError, match="substituted"):
        connect.bootstrap_connect_preview_session(
            client,
            network_id=_network(),
            nonce=bytes(range(0xA0, 0xB0)),
            app_key_pair=_key_pair(),
        )

    assert len(client.calls) == 1


def test_connect_session_response_rejects_extensions_and_wallet_substitution() -> None:
    preview = connect.create_connect_session_preview(
        network_id=_network(),
        nonce=bytes(range(0xA0, 0xB0)),
        app_key_pair=_key_pair(),
    )
    payload = {
        "sid": preview.sid_base64url,
        "network_id": preview.network_id.literal,
        "app_pk": connect._to_base64url(preview.app_key_pair.public_key),
        "nonce": connect._to_base64url(preview.nonce),
    }
    info = FakeToriiConnectClient().create_connect_session(payload)
    assert isinstance(info, connect.ConnectSessionInfo)
    rendered = repr(info)
    for secret in (
        info.wallet_uri,
        info.app_uri,
        info.app_token,
        info.wallet_token,
        info.management_token,
        info.relay_token,
    ):
        assert secret not in rendered
    response = info.as_dict()
    response["ttl"] = "30"
    with pytest.raises(ValueError, match="inexact field set"):
        connect.ConnectSessionInfo.from_mapping(response)

    response.pop("ttl")
    response["wallet_uri"] = response["wallet_uri"].replace(
        "role=wallet", "role=app"
    )
    with pytest.raises(ValueError, match="substituted"):
        connect.ConnectSessionInfo.from_mapping(response)


def test_connect_session_rejects_sid_substitution_gaps_and_replay(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    sid = bytes([0x71]) * 32
    session = connect.ConnectSession(
        sid=sid,
        keys=connect.ConnectSessionKeys(
            app_to_wallet=bytes([0x81]) * 32,
            wallet_to_app=bytes([0x91]) * 32,
        ),
    )
    opened: list[int] = []

    def _open(_key: bytes, frame: connect.ConnectFrame) -> connect.ConnectEnvelope:
        opened.append(frame.sequence)
        return connect.ConnectEnvelope(
            sequence=frame.sequence,
            payload=connect.ConnectSignResultErrPayload(code="denied", message="denied"),
        )

    monkeypatch.setattr(connect, "open_connect_payload", _open)

    def _frame(frame_sid: bytes, sequence: int) -> connect.ConnectFrame:
        return connect.ConnectFrame(
            sid=frame_sid,
            direction=connect.ConnectDirection.WALLET_TO_APP,
            sequence=sequence,
            ciphertext=connect.ConnectCiphertext(
                direction=connect.ConnectDirection.WALLET_TO_APP,
                aead=b"ciphertext",
            ),
        )

    with pytest.raises(ValueError, match="sid"):
        session.decrypt(_frame(bytes([0x72]) * 32, 1))
    with pytest.raises(ValueError, match="exactly 1"):
        session.decrypt(_frame(sid, 2))
    assert session.decrypt(_frame(sid, 1)).sequence == 1
    with pytest.raises(ValueError, match="exactly 2"):
        session.decrypt(_frame(sid, 1))
    assert opened == [1]


def test_connect_frame_rejects_direction_substitution_and_zero_sequence() -> None:
    with pytest.raises(ValueError, match="direction must match"):
        connect.ConnectFrame(
            sid=bytes([1]) * 32,
            direction=connect.ConnectDirection.APP_TO_WALLET,
            sequence=1,
            ciphertext=connect.ConnectCiphertext(
                direction=connect.ConnectDirection.WALLET_TO_APP,
                aead=b"ciphertext",
            ),
        )
    with pytest.raises(ValueError, match="positive integer"):
        connect.ConnectFrame(
            sid=bytes([1]) * 32,
            direction=connect.ConnectDirection.APP_TO_WALLET,
            sequence=0,
            control=connect.ConnectControlPing(nonce=1),
        )


@pytest.mark.parametrize("value", [True, 1.5, "1", 0, 1 << 64])
def test_connect_replay_counters_reject_coercion_and_out_of_range_values(
    value: object,
) -> None:
    sid = bytes([1]) * 32
    payload = connect.ConnectSignResultErrPayload(code="denied", message="denied")
    keys = connect.ConnectSessionKeys(
        app_to_wallet=bytes([0x81]) * 32,
        wallet_to_app=bytes([0x91]) * 32,
    )
    constructors = (
        lambda: connect.ConnectFrame(
            sid=sid,
            direction=connect.ConnectDirection.APP_TO_WALLET,
            sequence=value,  # type: ignore[arg-type]
            control=connect.ConnectControlPing(nonce=1),
        ),
        lambda: connect.ConnectEnvelope(sequence=value, payload=payload),  # type: ignore[arg-type]
        lambda: connect.ConnectSessionState(
            sid=sid,
            next_sequence_app_to_wallet=value,  # type: ignore[arg-type]
        ),
        lambda: connect.ConnectSession(
            sid=sid,
            keys=keys,
            app_initial_sequence=value,  # type: ignore[arg-type]
        ),
        lambda: connect.seal_connect_payload(
            bytes([2]) * 32,
            sid,
            direction=connect.ConnectDirection.APP_TO_WALLET,
            sequence=value,  # type: ignore[arg-type]
            payload=payload,
        ),
    )

    for constructor in constructors:
        with pytest.raises((TypeError, ValueError), match="integer"):
            constructor()


def test_connect_session_state_from_dict_rejects_boolean_counters() -> None:
    payload = connect.ConnectSessionState(sid=bytes([1]) * 32).to_dict()
    payload["next_sequence"]["app_to_wallet"] = True

    with pytest.raises(TypeError, match="integer"):
        connect.ConnectSessionState.from_dict(payload)


@pytest.mark.parametrize("value", [True, 1.5, "1", -1, 1 << 16])
def test_connect_control_codes_are_exact_u16_values(value: object) -> None:
    with pytest.raises((TypeError, ValueError), match="integer"):
        connect.ConnectControlReject(
            code=value,  # type: ignore[arg-type]
            code_id="REJECTED",
            reason="denied",
        )
    with pytest.raises((TypeError, ValueError), match="integer"):
        connect.ConnectControlClose(
            role=connect.ConnectRole.APP,
            code=value,  # type: ignore[arg-type]
            reason="closed",
            retryable=False,
        )


@pytest.mark.parametrize("value", [True, 1.5, "1", -1, 1 << 64])
def test_connect_control_nonces_are_exact_u64_values(value: object) -> None:
    with pytest.raises((TypeError, ValueError), match="integer"):
        connect.ConnectControlPing(nonce=value)  # type: ignore[arg-type]
    with pytest.raises((TypeError, ValueError), match="integer"):
        connect.ConnectControlPong(nonce=value)  # type: ignore[arg-type]


def test_connect_control_nonce_zero_is_canonical() -> None:
    assert connect.ConnectControlPing(nonce=0).nonce == 0
    assert connect.ConnectControlPong(nonce=0).nonce == 0


def test_connect_close_retryable_requires_an_exact_boolean() -> None:
    with pytest.raises(TypeError, match="boolean"):
        connect.ConnectControlClose(
            role=connect.ConnectRole.APP,
            code=1,
            reason="closed",
            retryable=1,  # type: ignore[arg-type]
        )


def test_ml_dsa_sign_result_matches_rust_frame_after_approval() -> None:
    from iroha_python import crypto

    fixtures = Path(__file__).resolve().parents[3] / "fixtures/connect"
    result = json.loads((fixtures / "sign_result_ok_v1.json").read_bytes())
    session = json.loads((fixtures / "session_vectors.json").read_bytes())
    signature = bytes.fromhex(result["signature_hex"])
    wallet_key = bytes.fromhex(session["k_wallet_hex"])
    sid = bytes.fromhex(session["sid_hex"])
    seq = result["seq"]
    expected = connect.ConnectSignResultOkPayload(signature=signature, algorithm=result["algorithm"])
    frame = base64.b64decode(result["frame_base64"], validate=True)
    decoded = connect.decode_connect_frame(frame)
    assert decoded.sequence == seq
    assert decoded.sid == sid
    assert decoded.direction == connect.ConnectDirection.WALLET_TO_APP
    envelope = connect.open_connect_payload(wallet_key, frame)
    assert envelope.sequence == seq
    assert envelope.payload == expected
    regenerated = connect.seal_connect_payload(
        wallet_key, sid, direction=connect.ConnectDirection.WALLET_TO_APP, sequence=seq, payload=expected
    )
    assert regenerated.to_bytes() == frame
    public_key = bytes.fromhex(session["approval"]["account_public_key_hex"])
    assert crypto.verify(result["algorithm"], public_key, bytes.fromhex(result["message_hex"]), signature)


def test_connect_sign_result_ok_normalizes_exact_ed25519_algorithm() -> None:
    payload = connect.ConnectSignResultOkPayload(
        signature=bytes([0x11]) * 64,
        algorithm="ed25519",
    )

    assert payload.algorithm == "ed25519"
    assert payload.to_wire_dict()["signature"]["algorithm"] == "ed25519"


@pytest.mark.parametrize(
    "algorithm",
    [
        "Secp256k1",
        "",
        " ",
        " Ed25519",
        "Ed25519 ",
        "\tEd25519",
        "Ed25519\n",
        "ed\t25519",
        "\u00a0Ed25519",
        "Ed25519\u00a0",
        "ed\u200b25519",
        "\u0435d25519",
        "ed\uff0d25519",
    ],
)
def test_connect_sign_result_ok_rejects_confusable_algorithms(algorithm: str) -> None:
    with pytest.raises(ValueError, match="unsupported wallet signature algorithm"):
        connect.ConnectSignResultOkPayload(
            signature=bytes([0x11]) * 64,
            algorithm=algorithm,
        )


@pytest.mark.parametrize(
    "algorithm",
    [
        "",
        " ",
        " Ed25519",
        "Ed25519 ",
        "\tEd25519",
        "Ed25519\n",
        "\u00a0Ed25519",
        "Ed25519\u00a0",
    ],
)
def test_connect_sign_result_ok_from_dict_rejects_padded_algorithm(
    algorithm: str,
) -> None:
    with pytest.raises(ValueError, match="unsupported wallet signature algorithm"):
        connect.ConnectSignResultOkPayload.from_dict(
            {
                "signature": {
                    "algorithm": algorithm,
                    "signature": bytes([0x11]) * 64,
                }
            }
        )


@pytest.mark.parametrize(
    "algorithm",
    [
        "Secp256k1",
        "",
        " ",
        " Ed25519",
        "Ed25519 ",
        "\tEd25519",
        "Ed25519\n",
        "ed\t25519",
        "\u00a0Ed25519",
        "Ed25519\u00a0",
        "ed\u200b25519",
        "\u0435d25519",
        "ed\uff0d25519",
    ],
)
def test_connect_control_approve_rejects_confusable_algorithms(algorithm: str) -> None:
    with pytest.raises(ValueError, match="unsupported wallet signature algorithm"):
        connect.ConnectControlApprove(
            wallet_ciphertext=bytes([0x22]) * 1088,
            account_id="account-i105",
            account_public_key=_ED25519_KEY_FRAME,
            signature=bytes([0x33]) * 64,
            algorithm=algorithm,
        )


@pytest.mark.parametrize(
    "algorithm",
    [
        "",
        " ",
        " Ed25519",
        "Ed25519 ",
        "\tEd25519",
        "Ed25519\n",
        "\u00a0Ed25519",
        "Ed25519\u00a0",
    ],
)
def test_connect_control_approve_from_dict_rejects_padded_algorithm(
    algorithm: str,
) -> None:
    with pytest.raises(ValueError, match="unsupported wallet signature algorithm"):
        connect.ConnectControlApprove.from_dict(
            {
                "wallet_ciphertext": bytes([0x22]) * 1088,
                "account_id": "account-i105",
                "account_public_key": _ED25519_KEY_FRAME,
                "signature": bytes([0x33]) * 64,
                "algorithm": algorithm,
            }
        )


def test_connect_account_public_key_frame_is_the_canonical_norito_public_key() -> None:
    # Spec 6.4: `norito::encode_canonical(&PublicKey)`, the 40-byte header
    # (schema `iroha_crypto::PublicKey`, compact-length flag) and a u64 element
    # count, then (compact length 1, byte) for the wire tag and each key byte.
    frame = _ED25519_KEY_FRAME
    assert len(frame) == 40 + 8 + 2 * 33
    assert frame[:6] == b"NRT0\x00\x00"
    assert frame[6:22].hex() == "b6b01d0a3d2b9cfe06ff97af6ba0f622"
    assert frame[39] == 0x02
    assert frame[40:48] == (33).to_bytes(8, "little")
    assert frame[48:52] == bytes((1, 0x00, 1, _ED25519_KEY[0]))
    assert connect.decode_connect_account_public_key(frame) == ("ed25519", _ED25519_KEY)
    assert connect.decode_connect_account_public_key(bytearray(frame)) == ("ed25519", _ED25519_KEY)
    secp = bytes([0x02]) + bytes(range(1, 33))
    assert connect.decode_connect_account_public_key(
        connect.encode_connect_account_public_key("secp256k1", secp)
    ) == ("secp256k1", secp)


def _reframed(payload: bytes, *, flags: int = 0x02, type_name: str = "iroha_crypto::PublicKey") -> bytes:
    from iroha_torii_client.norito_frame import encode_norito_frame

    return encode_norito_frame(payload, type_name=type_name, flags=flags)


def test_connect_account_public_key_frame_refuses_every_non_canonical_form() -> None:
    payload = _ED25519_KEY_FRAME[40:]
    elements = bytes([0x00]) + _ED25519_KEY
    def framed(values: bytes, count: int | None = None) -> bytes:
        return (len(values) if count is None else count).to_bytes(8, "little") + b"".join(
            bytes((1, value)) for value in values
        )
    refused = {
        "zero flags": _reframed(payload, flags=0),
        "another schema": _reframed(payload, type_name="iroha_crypto::Signature"),
        "trailing byte": _ED25519_KEY_FRAME + b"\x00",
        "corrupted crc": _ED25519_KEY_FRAME[:31] + bytes([_ED25519_KEY_FRAME[31] ^ 1]) + _ED25519_KEY_FRAME[32:],
        "count over elements": _reframed(framed(elements, count=34)),
        "tag only": _reframed(framed(bytes([0x00]))),
        "two-byte element": _reframed(payload[:8] + bytes((2,)) + payload[9:]),
        "unknown wire tag": _reframed(framed(bytes([0x0D]) + _ED25519_KEY)),
        "short key": _reframed(framed(elements[:-1])),
        "zero key": _reframed(framed(bytes([0x00]) + bytes(32))),
        "secp256k1 tag on an Ed25519 key": _reframed(framed(bytes([0x01]) + _ED25519_KEY)),
    }
    for _name, frame in refused.items():
        with pytest.raises(ValueError):
            connect.decode_connect_account_public_key(frame)
        with pytest.raises(ValueError):
            connect.ConnectControlApprove(
                wallet_ciphertext=bytes([0x22]) * 1088,
                account_id="account-i105",
                account_public_key=frame,
                signature=bytes([0x33]) * 64,
                algorithm="ed25519",
            )
    with pytest.raises(TypeError):
        connect.decode_connect_account_public_key(_ED25519_KEY_FRAME.hex())  # type: ignore[arg-type]
    for algorithm, key in (("ed25519", bytes(32)), ("ed25519", _ED25519_KEY[:31]), ("rsa", _ED25519_KEY)):
        with pytest.raises(ValueError):
            connect.encode_connect_account_public_key(algorithm, key)


def test_connect_approve_carries_its_account_key_both_ways() -> None:
    approve = connect.ConnectControlApprove(
        wallet_ciphertext=bytes([0x22]) * 1088,
        account_id="account-i105",
        account_public_key=bytearray(_ED25519_KEY_FRAME),
        signature=bytes([0x33]) * 64,
        algorithm="ed25519",
    )
    assert type(approve.account_public_key) is bytes
    fields = approve.to_dict()
    assert list(fields)[:3] == ["wallet_ciphertext", "account_id", "account_public_key"]
    assert fields["account_public_key"] == _ED25519_KEY_FRAME
    assert connect.ConnectControlApprove.from_dict(fields).account_public_key == _ED25519_KEY_FRAME
    with pytest.raises(KeyError, match="account_public_key"):
        connect.ConnectControlApprove.from_dict(
            {name: value for name, value in fields.items() if name != "account_public_key"}
        )
    with pytest.raises(TypeError, match="account_public_key"):
        connect.ConnectControlApprove(  # type: ignore[call-arg]
            wallet_ciphertext=bytes([0x22]) * 1088,
            account_id="account-i105",
            signature=bytes([0x33]) * 64,
            algorithm="ed25519",
        )


class _RecordingCodec:
    def __init__(self) -> None:
        self.calls: list[tuple[str, tuple[object, ...]]] = []

    def connect_relay_auth_hash(self, sid: bytes, token: str) -> bytes:
        return bytes([0x77]) * 32

    def build_connect_approve_preimage(self, *arguments: object) -> bytes:
        self.calls.append(("build", arguments))
        return b"preimage"

    def verify_connect_approval_signature(self, *arguments: object) -> bool:
        self.calls.append(("verify", arguments))
        return True


def test_approval_preimage_and_verifier_pass_the_key_right_after_the_account(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    codec = _RecordingCodec()
    monkeypatch.setattr(connect, "_CODEC_MODULE", codec)
    monkeypatch.setattr(connect, "_validate_connect_identity", lambda **_kwargs: None)
    common = dict(
        network_id=_network(),
        sid=bytes([0x11]) * 32,
        app_public_key=bytes([0x12]) * 1184,
        nonce=bytes([0x13]) * 16,
        wallet_ciphertext=bytes([0x22]) * 1088,
        account_id="account-i105",
        account_public_key=bytearray(_ED25519_KEY_FRAME),
        permissions=None,
        proof=None,
        relay_token=_connect_token(0x64),
    )
    assert connect.build_connect_approve_preimage(**common) == b"preimage"
    assert connect.verify_connect_approval_signature(
        **common, algorithm="ed25519", signature=bytes([0x33]) * 64
    )
    (_, built), (_, verified) = codec.calls
    for arguments in (built, verified):
        assert arguments[5] == "account-i105"
        assert arguments[6] == _ED25519_KEY_FRAME and type(arguments[6]) is bytes
    assert built[7:] == (None, None, bytes([0x77]) * 32)
    assert verified[7:] == (None, None, _connect_token(0x64), "ed25519", bytes([0x33]) * 64)
    with pytest.raises(TypeError, match="account_public_key"):
        connect.verify_connect_approval_signature(  # type: ignore[call-arg]
            **{name: value for name, value in common.items() if name != "account_public_key"},
            algorithm="ed25519",
            signature=bytes([0x33]) * 64,
        )


def _mock_otool(
    monkeypatch: pytest.MonkeyPatch,
    output: str,
) -> None:
    monkeypatch.setattr(native_loader.sys, "platform", "darwin")
    monkeypatch.setattr(
        native_loader.subprocess,
        "run",
        lambda *_args, **_kwargs: subprocess.CompletedProcess(
            args=["otool", "-L"],
            returncode=0,
            stdout=output,
            stderr="",
        ),
    )


def _otool_output(candidate, *dependencies: str) -> str:
    linked = "\n".join(
        f"\t{dependency} (compatibility version 3.12.0, current version 3.12.0)"
        for dependency in dependencies
    )
    return f"{candidate}:\n{linked}\n"


def test_native_loader_accepts_current_python_framework(
    monkeypatch: pytest.MonkeyPatch,
    tmp_path,
) -> None:
    candidate = tmp_path / "_crypto.abi3.so"
    candidate.write_bytes(b"")
    current = (
        f"{native_loader.sys.version_info.major}."
        f"{native_loader.sys.version_info.minor}"
    )
    _mock_otool(
        monkeypatch,
        _otool_output(
            candidate,
            f"/Library/Frameworks/Python.framework/Versions/{current}/Python",
        ),
    )

    native_loader._assert_extension_compatible(candidate)


def test_native_loader_rejects_wrong_python_framework(
    monkeypatch: pytest.MonkeyPatch,
    tmp_path,
) -> None:
    candidate = tmp_path / "_crypto.abi3.so"
    candidate.write_bytes(b"")
    current = (
        f"{native_loader.sys.version_info.major}."
        f"{native_loader.sys.version_info.minor}"
    )
    wrong = "3.14" if current != "3.14" else "3.13"
    _mock_otool(
        monkeypatch,
        _otool_output(
            candidate,
            f"/Library/Frameworks/Python.framework/Versions/{wrong}/Python",
        ),
    )

    with pytest.raises(RuntimeError, match="links Python"):
        native_loader._assert_extension_compatible(candidate)


def test_native_loader_rejects_current_stale_direct_libpython_path(
    monkeypatch: pytest.MonkeyPatch,
    tmp_path,
) -> None:
    candidate = tmp_path / "_crypto.abi3.so"
    candidate.write_bytes(b"")
    _mock_otool(
        monkeypatch,
        _otool_output(
            candidate,
            _STALE_LIBPYTHON_PATH,
        ),
    )

    with pytest.raises(RuntimeError, match="links directly to an alternate Python runtime"):
        native_loader._assert_extension_compatible(candidate)


def test_native_loader_rejects_direct_versioned_libpython_so(
    monkeypatch: pytest.MonkeyPatch,
    tmp_path,
) -> None:
    candidate = tmp_path / "_crypto.abi3.so"
    candidate.write_bytes(b"")
    _mock_otool(
        monkeypatch,
        _otool_output(candidate, "@rpath/libpython3.12.so.1.0"),
    )

    with pytest.raises(RuntimeError, match="links directly to an alternate Python runtime"):
        native_loader._assert_extension_compatible(candidate)


def test_native_loader_rejects_direct_runtime_before_import(
    monkeypatch: pytest.MonkeyPatch,
    tmp_path,
) -> None:
    candidate = tmp_path / "_crypto.abi3.so"
    candidate.write_bytes(b"")
    _mock_otool(monkeypatch, _otool_output(candidate, _STALE_LIBPYTHON_PATH))
    spec = native_loader.importlib.machinery.ModuleSpec(
        "iroha_native._crypto",
        loader=native_loader.importlib.machinery.ExtensionFileLoader("iroha_native._crypto", str(candidate)),
        origin=str(candidate),
    )
    loader_source = tmp_path / "_loader.py"
    loader_source.write_text("# canonical test loader location\n")
    monkeypatch.setattr(native_loader, "__file__", str(loader_source))
    monkeypatch.delitem(native_loader.sys.modules, "iroha_native._crypto", raising=False)
    monkeypatch.setattr(native_loader, "_verified_native_module", None)
    monkeypatch.setattr(native_loader.importlib.machinery.PathFinder, "find_spec", lambda _name, _path: spec)

    def fail_import(_spec) -> None:
        pytest.fail("stale extension reached importlib before linkage rejection")

    monkeypatch.setattr(native_loader.importlib.util, "module_from_spec", fail_import)

    with pytest.raises(RuntimeError, match="links directly to an alternate Python runtime"):
        native_loader.load_crypto_extension()


def test_native_loader_rejects_malformed_python_dependency(
    monkeypatch: pytest.MonkeyPatch,
    tmp_path,
) -> None:
    candidate = tmp_path / "_crypto.abi3.so"
    candidate.write_bytes(b"")
    _mock_otool(
        monkeypatch,
        _otool_output(candidate, "@rpath/libpython.dylib"),
    )

    with pytest.raises(RuntimeError, match="unrecognized Python runtime dependency"):
        native_loader._assert_extension_compatible(candidate)


def test_native_loader_rejects_multiple_python_dependencies(
    monkeypatch: pytest.MonkeyPatch,
    tmp_path,
) -> None:
    candidate = tmp_path / "_crypto.abi3.so"
    candidate.write_bytes(b"")
    current = (
        f"{native_loader.sys.version_info.major}."
        f"{native_loader.sys.version_info.minor}"
    )
    _mock_otool(
        monkeypatch,
        _otool_output(
            candidate,
            f"/Library/Frameworks/Python.framework/Versions/{current}/Python",
            f"@rpath/libpython{current}.dylib",
        ),
    )

    with pytest.raises(RuntimeError, match="links multiple Python runtimes"):
        native_loader._assert_extension_compatible(candidate)


def test_native_loader_accepts_extension_without_python_runtime_dependency(
    monkeypatch: pytest.MonkeyPatch,
    tmp_path,
) -> None:
    candidate = tmp_path / "_crypto.abi3.so"
    candidate.write_bytes(b"")
    _mock_otool(
        monkeypatch,
        _otool_output(
            candidate,
            "/System/Library/Frameworks/CoreFoundation.framework/Versions/A/CoreFoundation",
            "/usr/lib/libSystem.B.dylib",
        ),
    )

    native_loader._assert_extension_compatible(candidate)


def test_native_loader_rejects_unrecognized_python_framework_path(
    monkeypatch: pytest.MonkeyPatch,
    tmp_path,
) -> None:
    candidate = tmp_path / "_crypto.abi3.so"
    candidate.write_bytes(b"")
    _mock_otool(
        monkeypatch,
        _otool_output(
            candidate,
            "/Library/Frameworks/Python.framework/Versions/Current/Python",
        ),
    )

    with pytest.raises(RuntimeError, match="unrecognized Python runtime dependency"):
        native_loader._assert_extension_compatible(candidate)


def test_native_loader_rejects_failed_otool_inspection(
    monkeypatch: pytest.MonkeyPatch,
    tmp_path,
) -> None:
    candidate = tmp_path / "_crypto.abi3.so"
    candidate.write_bytes(b"")
    monkeypatch.setattr(native_loader.sys, "platform", "darwin")
    monkeypatch.setattr(
        native_loader.subprocess,
        "run",
        lambda *_args, **_kwargs: subprocess.CompletedProcess(
            args=["otool", "-L"],
            returncode=1,
            stdout="",
            stderr="malformed object",
        ),
    )

    with pytest.raises(RuntimeError, match="otool exited with status 1"):
        native_loader._assert_extension_compatible(candidate)


def test_native_loader_rejects_unavailable_otool(
    monkeypatch: pytest.MonkeyPatch,
    tmp_path,
) -> None:
    candidate = tmp_path / "_crypto.abi3.so"
    candidate.write_bytes(b"")
    monkeypatch.setattr(native_loader.sys, "platform", "darwin")

    def fail_otool(*_args, **_kwargs):
        raise OSError("otool unavailable")

    monkeypatch.setattr(native_loader.subprocess, "run", fail_otool)

    with pytest.raises(RuntimeError, match="could not inspect Python linkage"):
        native_loader._assert_extension_compatible(candidate)
