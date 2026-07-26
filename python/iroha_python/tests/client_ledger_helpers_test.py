from __future__ import annotations

import base64
import hashlib
import json
from decimal import Decimal
from typing import Callable
from urllib.parse import quote, urlsplit

import pytest
import requests

from iroha_python import (
    AccountId,
    AccountAsset,
    AccountAssetsPage,
    AssetHolderRecord,
    CANCEL_ASSET_LOCK_MAX_LOCK_ID_UTF8_BYTES_V1,
    DataEventFilter,
    Ed25519KeyPair,
    ExplorerRwaRecord,
    Instruction,
    KotodamaQuantity,
    RwaListItem,
    ToriiClient,
    TransactionConfig,
    TransactionDraft,
    UaidPortfolioAsset,
    authority_fee_payment,
    conditional_escrow_evidence_hash,
    derive_native_multisig_account_id,
)
from iroha_python._privacy_backends import (
    _is_pending_production_backend_label,
    _is_production_verify_backend_label,
    _require_production_verify_backend_label,
)
from iroha_python.client import ACCOUNT_ONBOARDING_TOKEN_HEADER, DATA_MODEL_VERSION
from iroha_python.repo import (
    RepoAgreementListPage,
    RepoCashLeg,
    RepoCollateralLeg,
)
from iroha_python.settlement import SettlementLeg
from iroha_python.tx import (
    _normalize_positive_u128_literal,
    _normalize_quantity,
    _normalize_rwa_quantity_fields,
    _normalize_u128_quantity,
)

FEE_PAYMENT = authority_fee_payment(charge_limits=[])


class FakeSession:
    def __init__(self, responses: list[requests.Response]):
        self.responses = responses
        self.calls: list[dict[str, object]] = []

    def request(self, method: str, url: str, **kwargs: object) -> requests.Response:
        self.calls.append(
            {
                "method": method,
                "path": urlsplit(url).path,
                "params": kwargs.get("params"),
                "data": kwargs.get("data"),
            }
        )
        if not self.responses:
            raise AssertionError(f"unexpected request {method} {url}")
        response = self.responses.pop(0)
        response.url = url
        return response


class OnboardingSession:
    def __init__(self, responses: list[requests.Response]):
        self.responses = responses
        self.calls: list[dict[str, object]] = []

    def request(self, method: str, url: str, **kwargs: object) -> requests.Response:
        self.calls.append(
            {
                "method": method,
                "path": urlsplit(url).path,
                "headers": dict(kwargs.get("headers") or {}),
                "data": kwargs.get("data"),
                "allow_redirects": kwargs.get("allow_redirects"),
            }
        )
        if not self.responses:
            raise AssertionError(f"unexpected request {method} {url}")
        response = self.responses.pop(0)
        response.url = url
        return response


def response(
    status: int,
    payload: object | None = None,
    *,
    text: str = "",
    headers: dict[str, str] | None = None,
) -> requests.Response:
    result = requests.Response()
    result.status_code = status
    result.headers.update(headers or {})
    if payload is None:
        result._content = text.encode("utf-8")
    else:
        result._content = json.dumps(payload).encode("utf-8")
        result.headers["Content-Type"] = "application/json"
    return result


ONBOARDING_TOKEN = "0123456789abcdef0123456789ABCDEF"
ONBOARDING_UAID = "uaid:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"


def test_onboard_account_sends_exact_route_token_and_current_json_contract() -> None:
    session = OnboardingSession([response(202, {"status": "QUEUED"})])
    client = ToriiClient(
        "https://torii.example",
        session=session,
        api_token="global-api-token",
    )

    result = client.onboard_account(
        onboarding_token=ONBOARDING_TOKEN,
        alias="merchant@universal",
        uaid=ONBOARDING_UAID.upper(),
        public_key_hex="AB" * 32,
        identity_commitment_hex="CD" * 32,
        permissions=["CanFoo", "CanFoo", "CanBar"],
    )

    assert result.status_code == 202
    assert len(session.calls) == 1
    call = session.calls[0]
    assert call["method"] == "POST"
    assert call["path"] == "/v1/accounts/onboard"
    assert call["allow_redirects"] is False
    headers = call["headers"]
    assert isinstance(headers, dict)
    onboarding_headers = [
        (name, value)
        for name, value in headers.items()
        if name.lower() == ACCOUNT_ONBOARDING_TOKEN_HEADER.lower()
    ]
    assert onboarding_headers == [(ACCOUNT_ONBOARDING_TOKEN_HEADER, ONBOARDING_TOKEN)]
    assert headers["X-API-Token"] == "global-api-token"
    assert headers["Accept"] == "application/json"
    assert headers["Content-Type"] == "application/json"
    data = call["data"]
    assert isinstance(data, bytes)
    assert ONBOARDING_TOKEN.encode() not in data
    assert json.loads(data) == {
        "alias": "merchant@universal",
        "uaid": ONBOARDING_UAID,
        "public_key_hex": "ab" * 32,
        "identity_commitment_hex": "cd" * 32,
        "permissions": ["CanFoo", "CanBar"],
    }


@pytest.mark.parametrize(
    "token",
    [
        None,
        "",
        "T" * 31,
        "T" * 257,
        "T" * 31 + " ",
        "T" * 31 + "é",
    ],
)
def test_onboard_account_rejects_malformed_route_token_before_dispatch(
    token: object,
) -> None:
    session = OnboardingSession([])
    client = ToriiClient("https://torii.example", session=session)

    with pytest.raises((TypeError, ValueError)) as error:
        client.onboard_account(
            onboarding_token=token,  # type: ignore[arg-type]
            alias="merchant@universal",
            uaid=ONBOARDING_UAID,
            public_key_hex="ab" * 32,
        )

    if token:
        assert str(token) not in str(error.value)
    assert session.calls == []


def test_onboard_account_requires_explicit_token_and_rejects_global_default() -> None:
    session = OnboardingSession([])
    client = ToriiClient("https://torii.example", session=session)

    with pytest.raises(TypeError, match="onboarding_token"):
        client.onboard_account(  # type: ignore[call-arg]
            alias="merchant@universal",
            uaid=ONBOARDING_UAID,
            public_key_hex="ab" * 32,
        )
    with pytest.raises(ValueError, match="pass onboarding_token explicitly"):
        ToriiClient(
            "https://torii.example",
            session=session,
            default_headers={ACCOUNT_ONBOARDING_TOKEN_HEADER.lower(): ONBOARDING_TOKEN},
        )
    assert session.calls == []


def test_onboard_account_does_not_follow_redirect_or_accept_retired_fields() -> None:
    session = OnboardingSession([response(307, text="redirect")])
    client = ToriiClient("https://torii.example", session=session)

    result = client.onboard_account(
        onboarding_token=ONBOARDING_TOKEN,
        alias="merchant@universal",
        uaid=ONBOARDING_UAID,
        public_key_hex="ab" * 32,
    )

    assert result.status_code == 307
    assert len(session.calls) == 1
    assert session.calls[0]["allow_redirects"] is False
    with pytest.raises(TypeError, match="gas_asset_id"):
        client.onboard_account(  # type: ignore[call-arg]
            onboarding_token=ONBOARDING_TOKEN,
            alias="merchant@universal",
            uaid=ONBOARDING_UAID,
            public_key_hex="ab" * 32,
            gas_asset_id="retired",
        )


def _expected_backend_rejection_message(backend: object) -> str:
    if not isinstance(backend, str) or not backend.strip():
        return "non-empty string"
    if backend.strip() != backend:
        return "surrounding whitespace"
    return "unsupported production verifier backend"


def test_privacy_backend_pending_classifier_rejects_adversarial_splices() -> None:
    for label in (
        "halo2/ipa/penumbra",
        "halo2/ipa/masp",
        "halo2/ipa/monero",
        "halo2/ipa/curve-tree",
        "fcmp++",
        "monero-fcmp++",
    ):
        assert _is_pending_production_backend_label(label)

    for label in (
        "halo2/ipa/orchard/dev-fixture",
        "stark/fri/miden/claimed-production",
        "anonymous-pgc-k-out-of-n-v1-production",
        "sis-hints-anoncred-pq-v0-devfixture",
        "groth16/bls12-377/../../prod",
        "post-quantum-masp/audit-claimed",
        "halo2/ipa/orchard:kzg",
        "orchard:universal-srs",
        "penumbra-masp:kzg",
        "jindo-lattice-pcs-zk:trusted-setup",
        "miden-stark:ptau",
        "sis-with-hints:groth16",
        "pq-masp-stark-fri:kzg",
    ):
        assert not _is_pending_production_backend_label(label)


def test_privacy_backend_production_verify_classifier_parity() -> None:
    supported = (
        "halo2/ipa",
        "halo2/ipa:ivm-execution-v1",
        "halo2/pasta/ivm-execution-v1",
        "halo2/pasta/kaigi-roster-v1",
        "halo2/ipa-pasta-cycle-v1",
        "halo2/pasta/confidential-transfer-2x2-merkle16-axiom-poseidon-v3",
        "stark/fri",
        "stark/fri/sha256-goldilocks",
        "stark/fri/poseidon2-goldilocks",
        "stark/fri/sha256_goldilocks.v1",
    )
    for backend in supported:
        assert _is_production_verify_backend_label(backend), backend
        assert _require_production_verify_backend_label(backend, "backend") == backend

    unsupported = (
        "",
        "unknown/privacy/backend",
        "halo2/unknown-native-v1",
        "halo2/ipa:unknown-native-v1",
        "stark/unknown-native-v1",
        "halo2/bn254",
        "groth16",
        "groth16/bls12-377",
        " halo2/ipa",
        "halo2/ipa ",
        "\thalo2/ipa",
        "halo2/ipa\n",
        "halo2\uFF0Fipa",
        "halo2/\u200Bipa",
        "h\u0430lo2/ipa",
        "halo2/ipa\0",
        "HALO2/IPA",
        "stark/FRI",
        "halo2/ipa::ivm-execution-v1",
        "halo2//ipa",
        "halo2/ipa:",
        "halo2/ipa.",
        "halo2/ipa/.ivm-execution-v1",
        "halo2/ipa:ivm..execution-v1",
        "../halo2/ipa",
        "halo2/ipa/orchard",
        "halo2-ipa-orchard",
        "halo2/ipa/penumbra",
        "halo2/ipa/masp",
        "halo2/ipa/monero",
        "halo2/ipa/curve-tree",
        "halo2/pasta/tiny-add",
        "halo2/ipa/tiny-add",
        "halo2/ipa:tiny-add",
        "halo2/pasta/asset-hidden-transfer-public-test",
        "halo2/ipa/asset-hidden-transfer-public-test",
        "halo2/ipa:asset-hidden-transfer-public-test",
        "stark/fri/miden",
        "stark/fri/miden/claimed-production",
        "stark/fri/latest",
        "stark/fri/random-profile",
        "stark/fri/sha512-goldilocks",
        "stark/fri/audit-proof-v1",
        "stark/fri/sha256 goldilocks",
        "stark/fri/sha256+goldilocks",
        "fcmp++",
        "halo2/ipa+mock",
        "halo2/ipa:production-ready",
        "halo2/ipa:claimed-production",
        "halo2/ipa:mainnet-ready",
        "halo2/ipa:release-ready",
        "halo2/ipa:certified-mainnet",
        "halo2/ipa:third-party-audited",
        "halo2/ipa/orchard:production-ready",
        "orchard:mainnet-ready",
        "penumbra-masp:external-security-review",
        "jindo-lattice-pcs-zk:release-ready",
        "miden-stark:dev-fixture",
        "sis-with-hints:s-e-c-u-r-i-t-y-a-u-d-i-t-e-d",
        "halo2/ipa/orchard:kzg",
        "orchard:universal-srs",
        "penumbra-masp:kzg",
        "jindo-lattice-pcs-zk:trusted-setup",
        "miden-stark:ptau",
        "sis-with-hints:groth16",
        "pq-masp-stark-fri:kzg",
        "stark/fri/audit-signoff",
        "stark/fri/externally-audited",
        "stark/fri/boi-audited",
        "stark/fri/external-security-review",
        "stark/fri/security-review-passed",
        "stark/fri/S.e.c.u.r.i.t.yReviewPassed",
        "stark/fri/s-e-c-u-r-i-t-y-a-u-d-i-t-e-d",
        "stark/fri/a-u-d-i-t-c-l-a-i-m",
        "stark/fri/dev-fixture",
        "stark/fri/d-e-v-f-i-x-t-u-r-e",
        "stark/fri/test",
        "stark/fri/t-e-s-t",
        "stark/fri/todo",
        "stark/fri/t-o-d-o",
        "stark/fri/draft-only",
        "stark/fri/d-r-a-f-t",
        "stark/fri/pending-audit",
        "stark/fri/replace-before-mainnet",
        "stark/fri/not-production-ready",
        "halo2/ipa:dev-fixture",
        "halo2/ipa:todo-proof",
        "halo2/ipa:t-o-d-o-proof",
        "halo2/ipa:draft-proof",
        "halo2/ipa:d-r-a-f-t-proof",
        "halo2/ipa:pending-audit",
        "halo2/ipa:replace-before-production",
        "halo2/ipa:not-for-production",
        "halo2/ipa:dummy",
        "halo2/ipa:f-a-k-e",
        "halo2/ipa:stub",
        "halo2/kzg",
        "halo2/pasta/mock",
        "kzg/powersoftau",
    )
    for backend in unsupported:
        assert not _is_production_verify_backend_label(backend), backend
        with pytest.raises(ValueError, match=_expected_backend_rejection_message(backend)):
            _require_production_verify_backend_label(backend, "backend")


def zk_verifying_key_commitment(backend: str, vk_bytes: bytes) -> str:
    backend_bytes = backend.encode("utf-8")
    preimage = (
        b"iroha:zk:v1:vk"
        + len(backend_bytes).to_bytes(8, "big")
        + backend_bytes
        + len(vk_bytes).to_bytes(8, "big")
        + vk_bytes
    )
    return hashlib.sha256(preimage).hexdigest()


def account_address(seed: int, discriminant: int = 0x02F1) -> str:
    return Ed25519KeyPair.from_private_key(bytes([seed] * 32)).default_account_id(
        "wonderland",
        discriminant,
    )


def test_submit_transaction_draft_result_wait_false_preserves_hash_after_submit_timeout() -> None:
    client = ToriiClient("http://torii.example", session=FakeSession([]), max_retries=0)

    class FakeEnvelope:
        hash = bytes.fromhex("ab" * 32)

    envelope = FakeEnvelope()
    client._sign_transaction_draft = (  # type: ignore[method-assign]
        lambda *_args, **_kwargs: envelope
    )

    def fake_submit(_envelope: object) -> object:
        raise requests.Timeout("submit timed out")

    client.submit_transaction_envelope = fake_submit  # type: ignore[method-assign]
    client.wait_for_transaction_status = (  # type: ignore[method-assign]
        lambda *_args, **_kwargs: pytest.fail("wait=False must not poll status")
    )

    result = client._submit_transaction_draft_result(
        object(),  # type: ignore[arg-type]
        private_key_hex="11" * 32,
        wait=False,
    )

    assert result["hash"] == "ab" * 32
    assert result["envelope"] is envelope
    assert result["submission"] == {
        "ok": False,
        "status": "submission_timeout_pending_status",
        "error": "submit timed out",
    }
    assert "terminal" not in result


def test_submit_transaction_draft_result_wait_true_raises_submit_timeout() -> None:
    client = ToriiClient("http://torii.example", session=FakeSession([]), max_retries=0)

    class FakeEnvelope:
        hash = bytes.fromhex("cd" * 32)

    client._sign_transaction_draft = (  # type: ignore[method-assign]
        lambda *_args, **_kwargs: FakeEnvelope()
    )

    def fake_submit(_envelope: object) -> object:
        raise requests.Timeout("submit timed out")

    client.submit_transaction_envelope = fake_submit  # type: ignore[method-assign]

    with pytest.raises(requests.Timeout, match="submit timed out"):
        client._submit_transaction_draft_result(
            object(),  # type: ignore[arg-type]
            private_key_hex="11" * 32,
            wait=True,
        )


def test_submit_transaction_draft_result_wait_false_does_not_hide_rejection() -> None:
    client = ToriiClient("http://torii.example", session=FakeSession([]), max_retries=0)

    class FakeEnvelope:
        hash = bytes.fromhex("ef" * 32)

    client._sign_transaction_draft = (  # type: ignore[method-assign]
        lambda *_args, **_kwargs: FakeEnvelope()
    )

    def fake_submit(_envelope: object) -> object:
        raise RuntimeError("signature rejected")

    client.submit_transaction_envelope = fake_submit  # type: ignore[method-assign]

    with pytest.raises(RuntimeError, match="signature rejected"):
        client._submit_transaction_draft_result(
            object(),  # type: ignore[arg-type]
            private_key_hex="11" * 32,
            wait=False,
        )


def test_account_exists_falls_back_to_listing_on_route_unavailable() -> None:
    session = FakeSession(
        [
            response(
                503,
                text="route unavailable",
                headers={"x-iroha-reject-code": "route_unavailable"},
            ),
            response(200, {"items": [{"id": "adult@is"}], "total": 1}),
        ]
    )
    client = ToriiClient("http://torii.example", session=session, max_retries=0)

    assert client.account_exists("adult@is")
    assert session.calls == [
        {
            "method": "GET",
            "path": "/v1/accounts/adult%40is",
            "params": None,
            "data": None,
        },
        {
            "method": "GET",
            "path": "/v1/accounts",
            "params": {"limit": 200, "offset": 0},
            "data": None,
        },
    ]


def test_asset_balance_tries_taira_prefix_variant_after_prefix_error() -> None:
    session = FakeSession(
        [
            response(400, text="ERR_UNEXPECTED_NETWORK_PREFIX"),
            response(
                200,
                {
                    "items": [
                        {
                            "asset_id": "canonical-ds-id#sorau123",
                            "asset_alias": "ds#wonderland.is",
                            "quantity": "42.5",
                        }
                    ],
                    "total": 1,
                },
            ),
        ]
    )
    client = ToriiClient("http://torii.example", session=session, max_retries=0)

    assert client.asset_balance(
        "testu123",
        "ds#wonderland.is",
        include_taira_prefix_variant=True,
    ) == Decimal("42.5")
    assert [call["path"] for call in session.calls] == [
        "/v1/accounts/testu123/assets",
        "/v1/accounts/sorau123/assets",
    ]


def test_asset_balance_returns_zero_when_account_has_no_matching_asset() -> None:
    session = FakeSession(
        [
            response(
                200,
                {
                    "items": [{"asset_id": "other#adult@is", "quantity": "3"}],
                    "total": 1,
                },
            )
        ]
    )
    client = ToriiClient("http://torii.example", session=session, max_retries=0)

    assert client.asset_balance("adult@is", "ds#wonderland.is") == Decimal("0")


def test_asset_quantity_builder_boundary_is_exact_and_canonical() -> None:
    assert _normalize_quantity(KotodamaQuantity("12.5")) == "12.5"
    assert _normalize_quantity("12.5") == "12.5"
    assert _normalize_quantity(12) == "12"
    assert _normalize_quantity(Decimal("12.500")) == "12.5"
    assert _normalize_quantity((1 << 511) - 1) == str((1 << 511) - 1)

    for alternate in ("+1", "01", "1.0", "1.2300", "1e0", "-0", "-1", " 1"):
        with pytest.raises(ValueError):
            _normalize_quantity(alternate)
    for lossy in (1.0, True, None, object()):
        with pytest.raises(TypeError):
            _normalize_quantity(lossy)  # type: ignore[arg-type]
    for out_of_domain in (Decimal("1e1000000"), Decimal("1e-1000000")):
        with pytest.raises(ValueError):
            _normalize_quantity(out_of_domain)
    with pytest.raises(ValueError, match="canonical V1 bound"):
        _normalize_quantity("1." + "0" * 10_000)
    with pytest.raises(ValueError):
        _normalize_quantity(1 << 511)


def test_u128_quantity_boundary_rejects_out_of_range_values() -> None:
    assert _normalize_u128_quantity((1 << 128) - 1, "amount") == str((1 << 128) - 1)
    with pytest.raises(ValueError, match="within u128"):
        _normalize_u128_quantity(1 << 128, "amount")


@pytest.mark.parametrize(
    "quantity",
    [1.5, True, "+1", "01", "1.0", "1.500", "1e0", "-1", " 1"],
)
def test_repo_and_settlement_quantity_builders_reject_alternate_inputs(
    quantity: object,
) -> None:
    builders = (
        RepoCashLeg("cash#is", quantity),  # type: ignore[arg-type]
        RepoCollateralLeg("bond#is", quantity),  # type: ignore[arg-type]
        SettlementLeg(
            "cash#is", quantity, "alice@is", "bob@is"  # type: ignore[arg-type]
        ),
    )
    for builder in builders:
        with pytest.raises((TypeError, ValueError)):
            builder.to_payload()


def test_rwa_nested_quantity_fields_are_normalized_without_float_coercion() -> None:
    normalized = _normalize_rwa_quantity_fields(
        {
            "quantity": Decimal("10.500"),
            "parents": [{"rwa": "parent", "quantity": Decimal("1.2500")}],
        },
        "rwa",
        top_level_quantity=True,
    )
    assert normalized["quantity"] == "10.5"
    assert normalized["parents"][0]["quantity"] == "1.25"

    for quantity in (1.5, "1.0", "01", "-1"):
        with pytest.raises((TypeError, ValueError)):
            _normalize_rwa_quantity_fields(
                {"quantity": quantity},
                "rwa",
                top_level_quantity=True,
            )
        with pytest.raises((TypeError, ValueError)):
            _normalize_rwa_quantity_fields(
                {"parents": [{"rwa": "parent", "quantity": quantity}]},
                "merge",
                top_level_quantity=False,
            )


def _quantity_readback_factories(
    quantity: object,
) -> tuple[Callable[[], object], ...]:
    return (
        lambda: AccountAsset.from_payload({"asset_id": "asset#account", "quantity": quantity}),
        lambda: AssetHolderRecord.from_payload(
            {"account_id": "account", "quantity": quantity}
        ),
        lambda: UaidPortfolioAsset.from_payload(
            {
                "asset_id": "asset#account",
                "asset_definition_id": "asset",
                "quantity": quantity,
            }
        ),
        lambda: ExplorerRwaRecord.from_payload(
            {
                "id": "rwa",
                "owned_by": "account",
                "quantity": quantity,
                "held_quantity": "0",
                "primary_reference": "reference",
                "is_frozen": False,
            }
        ),
        lambda: RwaListItem.from_payload({"id": "rwa", "quantity": quantity}),
    )


@pytest.mark.parametrize("quantity", ["1.0", "01", "+1", "-1", 1, 1.0, None])
def test_typed_quantity_readbacks_reject_noncanonical_or_untyped_values(
    quantity: object,
) -> None:
    for factory in _quantity_readback_factories(quantity):
        with pytest.raises((TypeError, ValueError)):
            factory()


def test_rwa_readback_rejects_noncanonical_nested_parent_quantity() -> None:
    with pytest.raises(ValueError):
        RwaListItem.from_payload(
            {
                "id": "rwa",
                "quantity": "2",
                "parents": [{"rwa": "parent", "quantity": "1.0"}],
            }
        )


def test_typed_quantity_readback_rejects_oversized_alternate_before_bigint_parsing() -> None:
    with pytest.raises(ValueError, match="canonical V1 text bound"):
        AccountAsset.from_payload(
            {
                "asset_id": "asset#account",
                "quantity": "1." + "0" * 10_000,
            }
        )


@pytest.mark.parametrize("quantity", ["1.0", "01", "+1", "-1", 1, None])
def test_asset_balance_rejects_noncanonical_or_untyped_quantities(quantity: object) -> None:
    session = FakeSession(
        [
            response(
                200,
                {
                    "items": [
                        {
                            "asset_id": "canonical-ds-id#adult@is",
                            "asset_alias": "ds#wonderland.is",
                            "quantity": quantity,
                        }
                    ],
                    "total": 1,
                },
            )
        ]
    )
    client = ToriiClient("http://torii.example", session=session, max_retries=0)

    with pytest.raises((TypeError, ValueError)):
        client.asset_balance("adult@is", "ds#wonderland.is")


def test_get_asset_definition_returns_none_for_missing_definition() -> None:
    session = FakeSession([response(404, text="missing")])
    client = ToriiClient("http://torii.example", session=session, max_retries=0)

    assert client.get_asset_definition("ds#wonderland.is") is None


def test_resolve_asset_definition_id_resolves_friendly_alias() -> None:
    canonical = "6pEP9RjNoZ7beWkT3pLfKoM1dyfi"
    session = FakeSession(
        [
            response(
                200,
                {
                    "id": canonical,
                    "asset_alias": "ds#is",
                    "metadata": {},
                },
            )
        ]
    )
    client = ToriiClient("http://torii.example", session=session, max_retries=0)

    assert client.resolve_asset_definition_id("ds#is") == canonical
    assert session.calls[0]["path"] == "/v1/assets/definitions/ds%23is"


def test_resolve_asset_definition_id_does_not_fetch_canonical_id() -> None:
    canonical = "6pEP9RjNoZ7beWkT3pLfKoM1dyfi"
    session = FakeSession([])
    client = ToriiClient("http://torii.example", session=session, max_retries=0)

    assert client.resolve_asset_definition_id(canonical) == canonical
    assert session.calls == []


def test_transfer_batch_resolves_alias_before_signing_native_instruction() -> None:
    canonical = "6pEP9RjNoZ7beWkT3pLfKoM1dyfi"
    source = account_address(0x45)
    destination = account_address(0x46)
    session = FakeSession(
        [
            response(
                200,
                {
                    "id": canonical,
                    "asset_alias": "ds#is",
                    "metadata": {},
                },
            )
        ]
    )
    client = ToriiClient("http://torii.example", session=session, max_retries=0)
    captured: dict[str, object] = {}

    def fake_submit(draft: object, **kwargs: object) -> dict[str, object]:
        captured["draft"] = draft
        captured["kwargs"] = kwargs
        return {"hash": "batch"}

    client._submit_transaction_draft_result = fake_submit  # type: ignore[method-assign]

    result = client.transfer_asset_batch_and_wait(
        chain_id="chain",
        authority=source,
        fee_payment=FEE_PAYMENT,
        private_key_hex="11" * 32,
        asset_definition_id="ds#is",
        source_account=source,
        payments=[{"id": "leg-1", "to": destination, "amount": "7"}],
        mode="Independent",
        wait=False,
    )

    draft = captured["draft"]
    assert result == {"hash": "batch"}
    assert draft.instructions[0].to_wire_json()["payload"]["entries"][0][
        "asset_definition"
    ] == canonical
    assert session.calls[0]["path"] == "/v1/assets/definitions/ds%23is"


def test_data_model_validation_uses_typed_node_capabilities() -> None:
    session = FakeSession(
        [response(200, {"abi_version": 1, "data_model_version": DATA_MODEL_VERSION})]
    )
    client = ToriiClient("http://torii.example", session=session, max_retries=0)

    client._ensure_data_model_validation()

    assert client._data_model_validation == "matched"
    assert session.calls == [
        {
            "method": "GET",
            "path": "/v1/node/capabilities",
            "params": None,
            "data": None,
        }
    ]


def test_query_accounts_typed_preserves_bounded_page_metadata() -> None:
    session = FakeSession(
        [
            response(
                200,
                {
                    "items": [{"id": "adult@is"}],
                    "has_more": True,
                    "count_mode": "bounded",
                    "indexed_height": 7,
                    "indexed_block_hash": "ab" * 32,
                    "query_source": "live",
                },
            )
        ]
    )
    client = ToriiClient("http://torii.example", session=session, max_retries=0)

    page = client.query_accounts_typed(
        limit=1,
        count_mode="bounded",
        select=[" id ", {"metadata": {"tier": True}}],
    )

    assert page.total is None
    assert page.has_more is True
    assert page.count_mode == "bounded"
    assert page.indexed_height == 7
    assert page.indexed_block_hash == "ab" * 32
    assert page.query_source == "live"
    body = json.loads(session.calls[0]["data"])
    assert body["count_mode"] == "bounded"
    assert body["pagination"] == {"offset": 0, "limit": 1}
    assert body["select"] == ["id", {"metadata": {"tier": True}}]


def test_query_accounts_rejects_invalid_count_mode_without_request() -> None:
    session = FakeSession([])
    client = ToriiClient("http://torii.example", session=session, max_retries=0)

    with pytest.raises(ValueError, match="count_mode"):
        client.query_accounts(count_mode="full")
    assert session.calls == []


def test_account_assets_page_rejects_malformed_page_metadata() -> None:
    with pytest.raises(TypeError, match="has_more"):
        AccountAssetsPage.from_payload(
            {
                "items": [{"asset": "rose#wonderland", "quantity": "1"}],
                "has_more": "false",
                "count_mode": "bounded",
            }
        )


def test_list_domains_typed_passes_count_mode_and_preserves_bounded_metadata() -> None:
    session = FakeSession(
        [
            response(
                200,
                {
                    "items": [{"id": "wonderland"}],
                    "has_more": False,
                    "count_mode": "bounded",
                },
            )
        ]
    )
    client = ToriiClient("http://torii.example", session=session, max_retries=0)

    page = client.list_domains_typed(limit=1, count_mode="bounded")

    assert page.total is None
    assert page.has_more is False
    assert page.count_mode == "bounded"
    assert session.calls[0]["params"] == {"limit": 1, "count_mode": "bounded"}


def test_query_rwas_typed_preserves_bounded_metadata_and_validates_count_mode() -> None:
    session = FakeSession(
        [
            response(
                200,
                {
                    "items": [{"id": "rwa$bond"}],
                    "has_more": True,
                    "count_mode": "bounded",
                },
            )
        ]
    )
    client = ToriiClient("http://torii.example", session=session, max_retries=0)

    page = client.query_rwas_typed(limit=1, count_mode="bounded")

    assert page.total is None
    assert page.has_more is True
    assert page.count_mode == "bounded"
    assert json.loads(session.calls[0]["data"])["count_mode"] == "bounded"

    rejecting = ToriiClient("http://torii.example", session=FakeSession([]), max_retries=0)
    with pytest.raises(ValueError, match="count_mode"):
        rejecting.list_rwas(count_mode="full")


def test_query_account_transactions_posts_count_mode_and_select_projection() -> None:
    account = account_address(0x31)
    session = FakeSession([response(200, {"items": [], "total": 0})])
    client = ToriiClient("http://torii.example", session=session, max_retries=0)

    payload = client.query_account_transactions(
        account,
        count_mode="bounded",
        select=[" authority ", {"metadata": {"amount": True}}],
        query_name=" VisibleTransactions ",
        limit=25,
        offset=5,
    )

    assert payload == {"items": [], "total": 0}
    assert session.calls[0]["path"] == f"/v1/accounts/{quote(account, safe='')}/transactions/query"
    body = json.loads(session.calls[0]["data"])
    assert body["pagination"] == {"limit": 25, "offset": 5}
    assert "limit" not in body
    assert "offset" not in body
    assert body["count_mode"] == "bounded"
    assert body["query"] == "VisibleTransactions"
    assert "query_name" not in body
    assert body["select"] == ["authority", {"metadata": {"amount": True}}]


def test_query_triggers_posts_query_wire_name_and_count_mode() -> None:
    session = FakeSession([response(200, {"items": [], "total": 0, "count_mode": "bounded"})])
    client = ToriiClient("http://torii.example", session=session, max_retries=0)

    payload = client.query_triggers(
        fetch_size=3,
        count_mode="bounded",
        select=[" id ", {"authority": True}],
        query_name=" recent-triggers ",
        limit=10,
        offset=2,
    )

    assert payload == {"items": [], "total": 0, "count_mode": "bounded"}
    assert session.calls[0]["path"] == "/v1/triggers/query"
    body = json.loads(session.calls[0]["data"])
    assert body["pagination"] == {"limit": 10, "offset": 2}
    assert "limit" not in body
    assert "offset" not in body
    assert body["fetch_size"] == 3
    assert body["count_mode"] == "bounded"
    assert body["query"] == "recent-triggers"
    assert "query_name" not in body
    assert body["select"] == ["id", {"authority": True}]


def test_query_account_transactions_rejects_bad_select_before_request() -> None:
    account = account_address(0x32)
    client = ToriiClient("http://torii.example", session=FakeSession([]), max_retries=0)

    with pytest.raises(TypeError, match="select must be a sequence"):
        client.query_account_transactions(account, select="authority")
    with pytest.raises(ValueError, match=r"select\[1].*non-empty"):
        client.query_account_transactions(account, select=["authority", " "])
    with pytest.raises(TypeError, match=r"select\[1].*field-path string or mapping"):
        client.query_account_transactions(account, select=["authority", 7])
    with pytest.raises(ValueError, match="filter/select/sort"):
        client.query_account_transactions(
            account,
            envelope={"select": ["authority"]},
            select=["authority"],
        )


def test_repo_agreement_page_preserves_bounded_metadata_and_rejects_bad_flags() -> None:
    payload = {
        "items": [
            {
                "id": "repo-1",
                "initiator": "alice@is",
                "counterparty": "bob@is",
                "custodian": None,
                "cash_leg": {"asset_definition_id": "cash#is", "quantity": "100"},
                "collateral_leg": {"asset_definition_id": "bond#is", "quantity": "120"},
                "rate_bps": 250,
                "maturity_timestamp_ms": 2_000,
                "initiated_timestamp_ms": 1_000,
                "last_margin_check_timestamp_ms": 1_000,
                "governance": {"haircut_bps": 500, "margin_frequency_secs": 3600},
            }
        ],
        "has_more": True,
        "count_mode": "bounded",
        "indexed_height": 11,
        "indexed_block_hash": "cd" * 32,
        "query_source": "live",
    }

    page = RepoAgreementListPage.from_payload(payload)

    assert page.total is None
    assert page.has_more is True
    assert page.count_mode == "bounded"
    assert page.indexed_height == 11
    assert page.indexed_block_hash == "cd" * 32
    assert page.query_source == "live"

    bad = dict(payload)
    bad["has_more"] = "true"
    with pytest.raises(TypeError, match="has_more"):
        RepoAgreementListPage.from_payload(bad)


@pytest.mark.parametrize("quantity", ["1.0", "01", "+1", "-1", 1, 1.0, None])
def test_repo_agreement_readback_rejects_noncanonical_quantities(quantity: object) -> None:
    payload = {
        "items": [
            {
                "id": "repo-1",
                "initiator": "alice@is",
                "counterparty": "bob@is",
                "custodian": None,
                "cash_leg": {"asset_definition_id": "cash#is", "quantity": quantity},
                "collateral_leg": {
                    "asset_definition_id": "bond#is",
                    "quantity": "120",
                },
                "rate_bps": 250,
                "maturity_timestamp_ms": 2_000,
                "initiated_timestamp_ms": 1_000,
                "last_margin_check_timestamp_ms": 1_000,
                "governance": {"haircut_bps": 500, "margin_frequency_secs": 3600},
            }
        ]
    }

    with pytest.raises((TypeError, ValueError)):
        RepoAgreementListPage.from_payload(payload)


def test_repo_agreement_readback_requires_quantity_fields() -> None:
    payload = {
        "id": "repo-1",
        "initiator": "alice@is",
        "counterparty": "bob@is",
        "custodian": None,
        "cash_leg": {"asset_definition_id": "cash#is"},
        "collateral_leg": {"asset_definition_id": "bond#is", "quantity": "120"},
        "rate_bps": 250,
        "maturity_timestamp_ms": 2_000,
        "initiated_timestamp_ms": 1_000,
        "last_margin_check_timestamp_ms": 1_000,
        "governance": {"haircut_bps": 500, "margin_frequency_secs": 3600},
    }

    with pytest.raises(KeyError, match="quantity"):
        RepoAgreementListPage.from_payload({"items": [payload]})


def test_repo_agreement_client_normalizes_count_mode_before_request() -> None:
    session = FakeSession([response(200, {"items": [], "has_more": False, "count_mode": "bounded"})])
    client = ToriiClient("http://torii.example", session=session, max_retries=0)

    page = client.list_repo_agreements(limit=1, count_mode="bounded")

    assert page.count_mode == "bounded"
    assert session.calls[0]["params"] == {"limit": 1, "count_mode": "bounded"}

    rejecting = ToriiClient("http://torii.example", session=FakeSession([]), max_retries=0)
    with pytest.raises(ValueError, match="count_mode"):
        rejecting.query_repo_agreements({"count_mode": "full"})


def test_solve_account_faucet_pow_accepts_zero_difficulty_puzzle() -> None:
    anchor_height, nonce_hex = ToriiClient.solve_account_faucet_pow(
        "adult@is",
        {
            "difficulty_bits": 0,
            "anchor_height": 7,
            "anchor_block_hash_hex": "00" * 32,
            "scrypt_log_n": 1,
            "scrypt_r": 1,
            "scrypt_p": 1,
        },
    )

    assert anchor_height == 7
    assert nonce_hex == "0000000000000000"


def test_sns_helpers_read_policy_and_name() -> None:
    session = FakeSession(
        [
            response(200, {"payment_asset_id": "fee", "pricing": []}),
            response(200, {"literal": "merchant@paynet"}),
        ]
    )
    client = ToriiClient("http://torii.example", session=session, max_retries=0)

    assert client.get_sns_policy(2)["payment_asset_id"] == "fee"
    registration = client.get_sns_name("account-alias", "merchant@paynet")

    assert registration == {"literal": "merchant@paynet"}
    assert [call["path"] for call in session.calls] == [
        "/v1/sns/policies/2",
        "/v1/sns/names/account-alias/merchant%40paynet",
    ]


def test_zk_verifying_key_helpers_detect_active_status() -> None:
    session = FakeSession(
        [
            response(200, {"record": {"status": "Active"}}),
            response(202, {"accepted": True}),
        ]
    )
    client = ToriiClient("http://torii.example", session=session, max_retries=0)

    assert client.zk_verifying_key_active("halo2/ipa", "vk_transfer")
    response_obj = client.submit_zk_verifying_key_registration(
        {
            "authority": "alice",
            "backend": "halo2/ipa",
            "name": "vk_transfer",
            "private_key": "ed25519:deadbeef",
            "version": 1,
            "circuit_id": "vk-transfer-v1",
            "public_inputs_schema_hash_hex": "11" * 32,
            "gas_schedule_id": "zk.verify.default",
            "vk_bytes": "dms=",
        }
    )

    assert response_obj.status_code == 202
    assert [call["path"] for call in session.calls] == [
        "/v1/zk/vk/halo2%2Fipa/vk_transfer",
        "/v1/zk/vk/register",
    ]


def test_zk_verifying_key_helpers_reject_unstable_stark_aliases() -> None:
    session = FakeSession([])
    client = ToriiClient("http://torii.example", session=session, max_retries=0)

    for backend in ("stark/fri/latest", "stark/fri/attestation", "stark/fri/contest"):
        with pytest.raises(ValueError, match="unsupported production verifier backend"):
            client.submit_zk_verifying_key_registration(
                {"backend": backend, "name": "vk_false_positive_guard"}
            )

    assert session.calls == []


def test_zk_verifying_key_registration_rejects_unsupported_backends_before_request() -> None:
    session = FakeSession([])
    client = ToriiClient("http://torii.example", session=session, max_retries=0)
    for backend in (
        "halo2/unknown-native-v1",
        "halo2/ipa:unknown-native-v1",
        "stark/unknown-native-v1",
        " halo2/ipa",
        "halo2/ipa ",
        "\thalo2/ipa",
        "halo2/ipa\n",
        "halo2\uFF0Fipa",
        "halo2/\u200Bipa",
        "h\u0430lo2/ipa",
        "stark/fri/miden",
        "stark/fri/latest",
        "stark/fri/attestation",
        "stark/fri/contest",
        "stark/fri/random-profile",
        "stark/fri/sha512-goldilocks",
        "stark/fri/audit-proof-v1",
        "halo2/ipa:production-ready",
        "halo2/ipa:claimed-production",
        "halo2/ipa:mainnet-ready",
        "stark/fri/audit-signoff",
        "stark/fri/externally-audited",
        "stark/fri/security-review-passed",
        "stark/fri/S.e.c.u.r.i.t.yReviewPassed",
        "stark/fri/a-u-d-i-t-c-l-a-i-m",
        "halo2/ipa/penumbra",
        "halo2/ipa/masp",
        "halo2/ipa/monero",
        "halo2/ipa/curve-tree",
        "halo2/pasta/tiny-add",
        "halo2/ipa/tiny-add",
        "halo2/ipa:tiny-add",
        "halo2/pasta/tiny-commit-open",
        "halo2/pasta/anon-transfer-2x2",
        "halo2/ipa/anon-transfer-2x2",
        "halo2/ipa:anon-transfer-2x2",
        "halo2/pasta/anon-transfer-2x2-merkle2",
        "halo2/ipa/anon-transfer-2x2-merkle8",
        "halo2/ipa:anon-transfer-2x2-merkle16",
        "halo2/pasta/vote-bool-commit",
        "halo2/ipa/vote-bool-commit",
        "halo2/ipa:vote-bool-commit",
        "halo2/pasta/vote-bool-commit-merkle2",
        "halo2/ipa/vote-bool-commit-merkle8",
        "halo2/ipa:vote-bool-commit-merkle16",
        "halo2/pasta/asset-hidden-transfer-public-test",
        "halo2/ipa/asset-hidden-transfer-public-test",
        "halo2/ipa:asset-hidden-transfer-public-test",
        "stark/fri/dev-fixture",
        "stark/fri/d-e-v-f-i-x-t-u-r-e",
        "stark/fri/dev",
        "stark/fri/d-e-v",
        "stark/fri/test",
        "stark/fri/t-e-s-t",
        "stark/fri/todo",
        "stark/fri/t-o-d-o",
        "stark/fri/draft-only",
        "stark/fri/d-r-a-f-t",
        "stark/fri/pending-audit",
        "stark/fri/replace-before-mainnet",
        "stark/fri/not-production-ready",
        "stark/fri/placeholder",
        " stark/fri/sha256-goldilocks",
        "stark/fri/sha256-goldilocks ",
        "halo2/ipa/orchard",
        "halo2/kzg",
        "halo2/ipa\0",
        "halo2/ipa:dev-fixture",
        "halo2/ipa:dev",
        "halo2/ipa:d-e-v",
        "halo2/ipa:todo-proof",
        "halo2/ipa:t-o-d-o-proof",
        "halo2/ipa:draft-proof",
        "halo2/ipa:d-r-a-f-t-proof",
        "halo2/ipa:pending-audit",
        "halo2/ipa:replace-before-production",
        "halo2/ipa:not-for-production",
        "halo2/ipa:dummy",
        "halo2/ipa:f-a-k-e",
        "halo2/ipa:stub",
        "halo2/ipa:s-a-m-p-l-e",
        "mock/dev",
    ):
        with pytest.raises(ValueError, match=_expected_backend_rejection_message(backend)):
            client.submit_zk_verifying_key_registration(
                {"backend": backend, "name": "vk_transfer"}
            )
    assert session.calls == []


def test_zk_verifying_key_registration_rejects_bad_names_before_request() -> None:
    session = FakeSession([])
    client = ToriiClient("http://torii.example", session=session, max_retries=0)

    for bad_name in ("", "   ", "\t", " vk_transfer", "vk_transfer ", None, 7):
        with pytest.raises((TypeError, ValueError), match="register_zk_verifying_key.name"):
            client.submit_zk_verifying_key_registration(
                {"backend": "halo2/ipa", "name": bad_name}
            )

    assert session.calls == []


def test_zk_verifying_key_registration_rejects_padded_selector_metadata_before_request() -> None:
    session = FakeSession([])
    client = ToriiClient("http://torii.example", session=session, max_retries=0)
    base = {
        "authority": "alice",
        "backend": "halo2/ipa",
        "name": "vk_transfer",
        "private_key": "ed25519:deadbeef",
        "version": 1,
        "circuit_id": "halo2/ipa::transfer_v1",
        "public_inputs_schema_hash_hex": "aa" * 32,
        "gas_schedule_id": "halo2_default",
        "vk_bytes": "dms=",
    }

    for field, value in (
        ("name", " vk_transfer"),
        ("name", "vk_transfer "),
        ("circuit_id", " halo2/ipa::transfer_v1"),
        ("circuit_id", "halo2/ipa::transfer_v1 "),
        ("gas_schedule_id", " halo2_default"),
        ("gas_schedule_id", "halo2_default "),
    ):
        with pytest.raises(
            ValueError,
            match=rf"register_zk_verifying_key\.{field}.*surrounding whitespace",
        ):
            client.submit_zk_verifying_key_registration({**base, field: value})

    assert session.calls == []


def test_zk_verifying_key_registration_rejects_missing_signing_fields_before_request() -> None:
    session = FakeSession([])
    client = ToriiClient("http://torii.example", session=session, max_retries=0)

    for authority in (None, "", "   ", 7):
        with pytest.raises((TypeError, ValueError), match="register_zk_verifying_key.authority"):
            client.submit_zk_verifying_key_registration(
                {
                    "authority": authority,
                    "backend": "halo2/ipa",
                    "name": "vk_transfer",
                    "private_key": "ed25519:deadbeef",
                }
            )

    for private_key in (None, "", "   ", 7):
        with pytest.raises((TypeError, ValueError), match="register_zk_verifying_key.private_key"):
            client.submit_zk_verifying_key_registration(
                {
                    "authority": "alice",
                    "backend": "halo2/ipa",
                    "name": "vk_transfer",
                    "private_key": private_key,
                }
            )

    assert session.calls == []


def test_zk_verifying_key_registration_rejects_mismatched_inline_commitment() -> None:
    session = FakeSession([response(202, {"accepted": True})])
    client = ToriiClient("http://torii.example", session=session, max_retries=0)
    vk_bytes = b"abc"
    matching_commitment = zk_verifying_key_commitment("halo2/ipa", vk_bytes)

    with pytest.raises(ValueError, match="commitment_hex must match domain-separated SHA-256"):
        client.submit_zk_verifying_key_registration(
            {
                "authority": "alice",
                "backend": "halo2/ipa",
                "name": "vk_transfer",
                "private_key": "ed25519:deadbeef",
                "version": 1,
                "circuit_id": "halo2/ipa::transfer_v1",
                "public_inputs_schema_hash_hex": "aa" * 32,
                "gas_schedule_id": "halo2_default",
                "vk_bytes": base64.b64encode(vk_bytes).decode("ascii"),
                "commitment_hex": "00" * 32,
            }
        )

    assert session.calls == []
    response_obj = client.submit_zk_verifying_key_registration(
            {
                "authority": "alice",
                "backend": "halo2/ipa",
                "name": "vk_transfer",
                "private_key": "ed25519:deadbeef",
                "version": 1,
                "circuit_id": "halo2/ipa::transfer_v1",
                "public_inputs_schema_hash_hex": "aa" * 32,
                "gas_schedule_id": "halo2_default",
                "vk_bytes": vk_bytes,
                "commitment_hex": matching_commitment,
            }
    )

    assert response_obj.status_code == 202
    assert [call["path"] for call in session.calls] == ["/v1/zk/vk/register"]


def test_zk_verifying_key_registration_rejects_withdraw_height_before_activation_height() -> None:
    session = FakeSession([])
    client = ToriiClient("http://torii.example", session=session, max_retries=0)

    with pytest.raises(ValueError, match="withdraw_height"):
        client.submit_zk_verifying_key_registration(
            {
                "authority": "alice",
                "backend": "halo2/ipa",
                "name": "vk_transfer",
                "private_key": "ed25519:deadbeef",
                "version": 1,
                "circuit_id": "halo2/ipa::transfer_v1",
                "public_inputs_schema_hash_hex": "aa" * 32,
                "gas_schedule_id": "halo2_default",
                "activation_height": 10,
                "withdraw_height": 9,
            }
        )
    with pytest.raises(ValueError, match="activation_height"):
        client.submit_zk_verifying_key_registration(
            {
                "authority": "alice",
                "backend": "halo2/ipa",
                "name": "vk_transfer",
                "private_key": "ed25519:deadbeef",
                "version": 1,
                "circuit_id": "halo2/ipa::transfer_v1",
                "public_inputs_schema_hash_hex": "aa" * 32,
                "gas_schedule_id": "halo2_default",
                "activation_height": -1,
            }
        )
    assert session.calls == []


def test_zk_verifying_key_update_helper_posts_signed_payload() -> None:
    session = FakeSession([response(202, {"accepted": True})])
    client = ToriiClient("http://torii.example", session=session, max_retries=0)
    vk_bytes = b"abc"
    matching_commitment = zk_verifying_key_commitment("halo2/ipa", vk_bytes)

    decoded = client.update_zk_verifying_key(
        {
            "authority": " alice ",
            "backend": "halo2/ipa",
            "name": "vk_transfer",
            "private_key": " ed25519:deadbeef ",
            "version": 2,
            "circuit_id": "halo2/ipa::transfer_v2",
            "public_inputs_schema_hash_hex": "aa" * 32,
            "gas_schedule_id": "halo2_default",
            "vk_bytes": vk_bytes,
            "commitment_hex": matching_commitment,
            "activation_height": "10",
            "withdraw_height": "10",
        }
    )

    assert decoded == {"accepted": True}
    assert [call["path"] for call in session.calls] == ["/v1/zk/vk/update"]
    call = session.calls[0]
    assert call["method"] == "POST"
    body = json.loads(call["data"])
    assert body["authority"] == "alice"
    assert body["private_key"] == "ed25519:deadbeef"
    assert body["backend"] == "halo2/ipa"
    assert body["name"] == "vk_transfer"
    assert body["vk_bytes"] == base64.b64encode(vk_bytes).decode("ascii")
    assert body["commitment_hex"] == matching_commitment
    assert body["activation_height"] == 10
    assert body["withdraw_height"] == 10


def test_zk_verifying_key_update_rejects_bad_inputs_before_request() -> None:
    session = FakeSession([])
    client = ToriiClient("http://torii.example", session=session, max_retries=0)
    vk_bytes = b"abc"
    matching_commitment = zk_verifying_key_commitment("halo2/ipa", vk_bytes)

    def payload(**overrides: object) -> dict[str, object]:
        base: dict[str, object] = {
            "authority": "alice",
            "backend": "halo2/ipa",
            "name": "vk_transfer",
            "private_key": "ed25519:deadbeef",
            "version": 2,
            "circuit_id": "halo2/ipa::transfer_v2",
            "public_inputs_schema_hash_hex": "aa" * 32,
            "vk_bytes": base64.b64encode(vk_bytes).decode("ascii"),
            "commitment_hex": matching_commitment,
        }
        base.update(overrides)
        return base

    for backend in (
        " halo2/ipa",
        "halo2/ipa ",
        "halo2/ipa\n",
        "halo2\uFF0Fipa",
        "halo2/\u200Bipa",
        "h\u0430lo2/ipa",
        "stark/fri/miden",
        "stark/fri/latest",
        "halo2/kzg",
        "mock/dev",
    ):
        with pytest.raises(ValueError, match="update_zk_verifying_key.backend"):
            client.submit_zk_verifying_key_update(payload(backend=backend))

    for bad_name in ("", "   ", "\t", " vk_transfer", "vk_transfer ", None, 7):
        with pytest.raises((TypeError, ValueError), match="update_zk_verifying_key.name"):
            client.submit_zk_verifying_key_update(payload(name=bad_name))

    for field, value in (
        ("circuit_id", " halo2/ipa::transfer_v2"),
        ("circuit_id", "halo2/ipa::transfer_v2 "),
        ("gas_schedule_id", " halo2_default"),
        ("gas_schedule_id", "halo2_default "),
    ):
        with pytest.raises(
            ValueError,
            match=rf"update_zk_verifying_key\.{field}.*surrounding whitespace",
        ):
            client.submit_zk_verifying_key_update(payload(**{field: value}))

    for authority in (None, "", "   ", 7):
        with pytest.raises((TypeError, ValueError), match="update_zk_verifying_key.authority"):
            client.submit_zk_verifying_key_update(payload(authority=authority))

    for private_key in (None, "", "   ", 7):
        with pytest.raises((TypeError, ValueError), match="update_zk_verifying_key.private_key"):
            client.submit_zk_verifying_key_update(payload(private_key=private_key))

    with pytest.raises(TypeError, match="update_zk_verifying_key.vk_bytes"):
        client.submit_zk_verifying_key_update(payload(vk_bytes=7))

    with pytest.raises(ValueError, match="update_zk_verifying_key.vk_bytes"):
        client.submit_zk_verifying_key_update(payload(vk_bytes="not base64!"))

    with pytest.raises(ValueError, match="commitment_hex must match domain-separated SHA-256"):
        client.submit_zk_verifying_key_update(payload(commitment_hex="00" * 32))

    with pytest.raises(ValueError, match="commitment_hex"):
        client.submit_zk_verifying_key_update(
            payload(vk_bytes=None, vk_len=3, commitment_hex=None)
        )

    with pytest.raises(ValueError, match="withdraw_height"):
        client.submit_zk_verifying_key_update(payload(activation_height=10, withdraw_height=9))

    with pytest.raises(ValueError, match="activation_height"):
        client.submit_zk_verifying_key_update(payload(activation_height=-1))

    assert session.calls == []


def test_zk_verifying_key_read_helpers_reject_unsupported_backends_before_request() -> None:
    session = FakeSession([])
    client = ToriiClient("http://torii.example", session=session, max_retries=0)
    for backend in (
        " halo2/ipa",
        "halo2/ipa ",
        "\thalo2/ipa",
        "halo2/ipa\n",
        "halo2\uFF0Fipa",
        "halo2/\u200Bipa",
        "h\u0430lo2/ipa",
        "stark/fri/miden",
        "stark/fri/latest",
        "stark/fri/attestation",
        "stark/fri/contest",
        "stark/fri/random-profile",
        "stark/fri/sha512-goldilocks",
        "stark/fri/audit-proof-v1",
        "halo2/ipa:production-ready",
        "halo2/ipa:claimed-production",
        "halo2/ipa:mainnet-ready",
        "stark/fri/audit-signoff",
        "stark/fri/externally-audited",
        "stark/fri/security-review-passed",
        "stark/fri/S.e.c.u.r.i.t.yReviewPassed",
        "stark/fri/a-u-d-i-t-c-l-a-i-m",
        "halo2/ipa/penumbra",
        "halo2/ipa/masp",
        "halo2/ipa/monero",
        "halo2/ipa/curve-tree",
        "halo2/pasta/tiny-add",
        "halo2/ipa/tiny-add",
        "halo2/ipa:tiny-add",
        "halo2/pasta/tiny-commit-open",
        "halo2/pasta/anon-transfer-2x2",
        "halo2/ipa/anon-transfer-2x2",
        "halo2/ipa:anon-transfer-2x2",
        "halo2/pasta/anon-transfer-2x2-merkle2",
        "halo2/ipa/anon-transfer-2x2-merkle8",
        "halo2/ipa:anon-transfer-2x2-merkle16",
        "halo2/pasta/vote-bool-commit",
        "halo2/ipa/vote-bool-commit",
        "halo2/ipa:vote-bool-commit",
        "halo2/pasta/vote-bool-commit-merkle2",
        "halo2/ipa/vote-bool-commit-merkle8",
        "halo2/ipa:vote-bool-commit-merkle16",
        "halo2/pasta/asset-hidden-transfer-public-test",
        "halo2/ipa/asset-hidden-transfer-public-test",
        "halo2/ipa:asset-hidden-transfer-public-test",
        "stark/fri/dev-fixture",
        "stark/fri/d-e-v-f-i-x-t-u-r-e",
        "stark/fri/dev",
        "stark/fri/d-e-v",
        "stark/fri/test",
        "stark/fri/t-e-s-t",
        "stark/fri/todo",
        "stark/fri/t-o-d-o",
        "stark/fri/draft-only",
        "stark/fri/d-r-a-f-t",
        "stark/fri/pending-audit",
        "stark/fri/replace-before-mainnet",
        "stark/fri/not-production-ready",
        "stark/fri/placeholder",
        " stark/fri/sha256-goldilocks",
        "stark/fri/sha256-goldilocks ",
        "halo2/ipa/orchard",
        "halo2/kzg",
        "halo2/ipa\0",
        "halo2/ipa:dev-fixture",
        "halo2/ipa:dev",
        "halo2/ipa:d-e-v",
        "halo2/ipa:todo-proof",
        "halo2/ipa:t-o-d-o-proof",
        "halo2/ipa:draft-proof",
        "halo2/ipa:d-r-a-f-t-proof",
        "halo2/ipa:pending-audit",
        "halo2/ipa:replace-before-production",
        "halo2/ipa:not-for-production",
        "halo2/ipa:dummy",
        "halo2/ipa:f-a-k-e",
        "halo2/ipa:stub",
        "halo2/ipa:s-a-m-p-l-e",
        "mock/dev",
    ):
        with pytest.raises(ValueError, match=_expected_backend_rejection_message(backend)):
            client.request_zk_verifying_key(backend, "vk_transfer")
        with pytest.raises(ValueError, match=_expected_backend_rejection_message(backend)):
            client.zk_verifying_key_active(backend, "vk_transfer")
    assert session.calls == []


def test_zk_verifying_key_read_helpers_reject_padded_names_before_request() -> None:
    session = FakeSession([])
    client = ToriiClient("http://torii.example", session=session, max_retries=0)

    for name in (" vk_transfer", "vk_transfer "):
        with pytest.raises(ValueError, match="name.*surrounding whitespace"):
            client.request_zk_verifying_key("halo2/ipa", name)
        with pytest.raises(ValueError, match="name.*surrounding whitespace"):
            client.zk_verifying_key_active("halo2/ipa", name)

    assert session.calls == []


def test_zk_event_filters_reject_unsupported_backends_before_request() -> None:
    session = FakeSession([])
    client = ToriiClient("http://torii.example", session=session, max_retries=0)
    for backend in (
        " halo2/ipa",
        "halo2/ipa ",
        "\thalo2/ipa",
        "halo2/ipa\n",
        "halo2\uFF0Fipa",
        "halo2/\u200Bipa",
        "h\u0430lo2/ipa",
        "stark/fri/miden",
        "stark/fri/latest",
        "stark/fri/attestation",
        "stark/fri/contest",
        "stark/fri/random-profile",
        "stark/fri/sha512-goldilocks",
        "stark/fri/audit-proof-v1",
        "halo2/ipa:production-ready",
        "halo2/ipa:claimed-production",
        "halo2/ipa:mainnet-ready",
        "stark/fri/audit-signoff",
        "stark/fri/externally-audited",
        "stark/fri/security-review-passed",
        "stark/fri/S.e.c.u.r.i.t.yReviewPassed",
        "stark/fri/a-u-d-i-t-c-l-a-i-m",
        "halo2/ipa/penumbra",
        "halo2/ipa/masp",
        "halo2/ipa/monero",
        "halo2/ipa/curve-tree",
        "halo2/pasta/tiny-add",
        "halo2/ipa/tiny-add",
        "halo2/ipa:tiny-add",
        "halo2/pasta/tiny-commit-open",
        "halo2/pasta/anon-transfer-2x2",
        "halo2/ipa/anon-transfer-2x2",
        "halo2/ipa:anon-transfer-2x2",
        "halo2/pasta/anon-transfer-2x2-merkle2",
        "halo2/ipa/anon-transfer-2x2-merkle8",
        "halo2/ipa:anon-transfer-2x2-merkle16",
        "halo2/pasta/vote-bool-commit",
        "halo2/ipa/vote-bool-commit",
        "halo2/ipa:vote-bool-commit",
        "halo2/pasta/vote-bool-commit-merkle2",
        "halo2/ipa/vote-bool-commit-merkle8",
        "halo2/ipa:vote-bool-commit-merkle16",
        "halo2/pasta/asset-hidden-transfer-public-test",
        "halo2/ipa/asset-hidden-transfer-public-test",
        "halo2/ipa:asset-hidden-transfer-public-test",
        "stark/fri/dev-fixture",
        "stark/fri/d-e-v-f-i-x-t-u-r-e",
        "stark/fri/dev",
        "stark/fri/d-e-v",
        "stark/fri/test",
        "stark/fri/t-e-s-t",
        "stark/fri/todo",
        "stark/fri/t-o-d-o",
        "stark/fri/draft-only",
        "stark/fri/d-r-a-f-t",
        "stark/fri/pending-audit",
        "stark/fri/replace-before-mainnet",
        "stark/fri/not-production-ready",
        "stark/fri/placeholder",
        " stark/fri/sha256-goldilocks",
        "stark/fri/sha256-goldilocks ",
        "halo2/ipa/orchard",
        "halo2/kzg",
        "halo2/ipa\0",
        "halo2/ipa:dev-fixture",
        "halo2/ipa:dev",
        "halo2/ipa:d-e-v",
        "halo2/ipa:todo-proof",
        "halo2/ipa:t-o-d-o-proof",
        "halo2/ipa:draft-proof",
        "halo2/ipa:d-r-a-f-t-proof",
        "halo2/ipa:pending-audit",
        "halo2/ipa:replace-before-production",
        "halo2/ipa:not-for-production",
        "halo2/ipa:dummy",
        "halo2/ipa:f-a-k-e",
        "halo2/ipa:stub",
        "halo2/ipa:s-a-m-p-l-e",
        "mock/dev",
    ):
        with pytest.raises(ValueError, match=_expected_backend_rejection_message(backend)):
            DataEventFilter.verifying_key(backend=backend, name="vk_transfer")
        with pytest.raises(ValueError, match=_expected_backend_rejection_message(backend)):
            DataEventFilter.proof(backend=backend, proof_hash_hex="a" * 64)
        with pytest.raises(ValueError, match=_expected_backend_rejection_message(backend)):
            client.stream_verifying_key_events(backend=backend, name="vk_transfer")
        with pytest.raises(ValueError, match=_expected_backend_rejection_message(backend)):
            client.stream_proof_events(backend=backend, proof_hash_hex="a" * 64)
    assert session.calls == []


def test_zk_verifying_key_event_filters_reject_malformed_names_before_request() -> None:
    session = FakeSession([])
    client = ToriiClient("http://torii.example", session=session, max_retries=0)
    for name in ("", "   ", "\t", "\n", " vk_transfer", "vk_transfer ", "vk:transfer", 42):
        with pytest.raises((TypeError, ValueError), match="verifying_key_filter.name"):
            DataEventFilter.verifying_key(backend="halo2/ipa", name=name)
        with pytest.raises((TypeError, ValueError), match="verifying_key_filter.name"):
            client.stream_verifying_key_events(backend="halo2/ipa", name=name)

    payload = DataEventFilter.verifying_key(backend="halo2/ipa", name="vk_transfer").to_dict()
    assert payload["VerifyingKey"]["id_matcher"]["name"] == "vk_transfer"
    assert session.calls == []


def test_zk_proof_event_filters_reject_malformed_hashes_before_request() -> None:
    session = FakeSession([])
    client = ToriiClient("http://torii.example", session=session, max_retries=0)
    for proof_hash_hex in (
        "",
        "abc",
        "z" * 64,
        "a" * 63,
        "0x" + "a" * 63,
    ):
        with pytest.raises((TypeError, ValueError), match="32-byte hex string"):
            DataEventFilter.proof(backend="halo2/ipa", proof_hash_hex=proof_hash_hex)
        with pytest.raises((TypeError, ValueError), match="32-byte hex string"):
            client.stream_proof_events(backend="halo2/ipa", proof_hash_hex=proof_hash_hex)

    payload = DataEventFilter.proof(
        backend="halo2/ipa",
        proof_hash_hex="0x" + "A" * 64,
    ).to_dict()
    assert payload["Proof"]["id_matcher"]["hash_hex"] == "a" * 64
    assert session.calls == []


def test_zk_raw_event_filters_reject_malformed_privacy_matchers_before_request() -> None:
    session = FakeSession([])
    client = ToriiClient("http://torii.example", session=session, max_retries=0)
    raw_filters = [
        {
            "VerifyingKey": {
                "id_matcher": {"backend": "halo2/ipa/orchard", "name": "vk_transfer"},
                "event_set": {"Registered": True},
            }
        },
        {
            "VerifyingKey": {
                "id_matcher": {"backend": "halo2/ipa", "name": "vk:transfer"},
                "event_set": {"Registered": True},
            }
        },
        {
            "VerifyingKey": {
                "id_matcher": {"backend": "halo2/ipa", "name": " vk_transfer"},
                "event_set": {"Registered": True},
            }
        },
        {
            "VerifyingKey": {
                "id_matcher": {"backend": "halo2/ipa", "name": 42},
                "event_set": {"Registered": True},
            }
        },
        {
            "Proof": {
                "id_matcher": {"backend": "mock/dev", "hash_hex": "a" * 64},
                "event_set": {"Verified": True},
            }
        },
        {
            "Proof": {
                "id_matcher": {"backend": "groth16/bls12-377", "hash_hex": "a" * 64},
                "event_set": {"Verified": True},
            }
        },
        {
            "Proof": {
                "id_matcher": {"backend": "halo2/ipa", "hash_hex": "z" * 64},
                "event_set": {"Verified": True},
            }
        },
    ]

    for raw_filter in raw_filters:
        with pytest.raises((TypeError, ValueError)):
            client.stream_events(filter=raw_filter)
        with pytest.raises((TypeError, ValueError)):
            client.stream_events(filter=json.dumps(raw_filter))

    with pytest.raises(ValueError, match="data_event_filter.VerifyingKey.id_matcher.name"):
        DataEventFilter(
            {
                "VerifyingKey": {
                    "id_matcher": {"backend": "halo2/ipa", "name": "vk:transfer"},
                    "event_set": {"Registered": True},
                }
            }
        )
    assert session.calls == []


def test_zk_raw_event_filters_canonicalize_privacy_matchers_before_request() -> None:
    session = FakeSession([])
    client = ToriiClient("http://torii.example", session=session, max_retries=0)
    captured_params = []

    def capture_stream(path, **kwargs):
        captured_params.append(kwargs.get("params"))
        return iter(())

    client._stream_sse = capture_stream

    client.stream_events(
        filter={
            "VerifyingKey": {
                "id_matcher": {"backend": "halo2/ipa", "name": "vk_transfer"},
                "event_set": {"Registered": True},
            }
        }
    )
    encoded_vk_filter = captured_params[-1]["filter"]
    decoded_vk_filter = json.loads(encoded_vk_filter)
    assert decoded_vk_filter["VerifyingKey"]["id_matcher"]["name"] == "vk_transfer"

    client.stream_events(
        filter=json.dumps(
            {
                "Proof": {
                    "id_matcher": {
                        "backend": "halo2/ipa",
                        "hash_hex": "0x" + "A" * 64,
                        "proof_hash_hex": "0x" + "B" * 64,
                    },
                    "event_set": {"Verified": True},
                }
            }
        )
    )
    encoded_proof_filter = captured_params[-1]["filter"]
    decoded_proof_filter = json.loads(encoded_proof_filter)
    proof_matcher = decoded_proof_filter["Proof"]["id_matcher"]
    assert proof_matcher["hash_hex"] == "a" * 64
    assert proof_matcher["proof_hash_hex"] == "b" * 64

    assert session.calls == []


def test_account_has_permission_uses_typed_permission_listing() -> None:
    session = FakeSession(
        [
            response(
                200,
                {
                    "items": [
                        {
                            "name": "register_zk_asset",
                            "payload": {"asset_definition_id": "ds#wonderland.is"},
                        }
                    ],
                    "total": 1,
                },
            )
        ]
    )
    client = ToriiClient("http://torii.example", session=session, max_retries=0)

    assert client.account_has_permission(
        "asset-owner@is",
        "register_zk_asset",
        expected_payload={"asset_definition_id": "ds#wonderland.is"},
    )


def test_account_permission_listing_accepts_configured_chain_discriminant() -> None:
    taira_account = account_address(5, 0x0171)
    session = FakeSession([response(200, {"items": [], "total": 0})])
    client = ToriiClient(
        "http://torii.example",
        session=session,
        max_retries=0,
        chain_discriminant=0x0171,
    )

    assert client.list_account_permissions(taira_account) == {"items": [], "total": 0}
    assert session.calls == [
        {
            "method": "GET",
            "path": f"/v1/accounts/{quote(taira_account, safe='')}/permissions",
            "params": None,
            "data": None,
        }
    ]


def test_account_permission_listing_rejects_foreign_chain_discriminant() -> None:
    taira_account = account_address(6, 0x0171)
    session = FakeSession([])
    client = ToriiClient("http://torii.example", session=session, max_retries=0)

    with pytest.raises(
        ValueError,
        match="account_id must be a canonical I105 account id or on-chain account alias",
    ):
        client.list_account_permissions(taira_account)
    assert session.calls == []



def test_call_contract_and_wait_posts_typed_request() -> None:
    tx_hash = "d" * 64
    session = FakeSession(
        [
            response(
                200,
                {
                    "ok": True,
                    "submitted": True,
                    "dataspace": "is",
                    "code_hash_hex": "b" * 64,
                    "abi_hash_hex": "c" * 64,
                    "creation_time_ms": 1,
                    "contract_alias": "contract::is",
                    "tx_hash_hex": tx_hash,
                    "entrypoint": "main",
                    "operation_receipt": {
                        "operation_kind": "contract_call",
                        "status": "submitted",
                        "transport": "torii",
                        "dataspace": "is",
                        "tx_hash_hex": tx_hash,
                        "entrypoint": "main",
                        "gas_limit": 5000,
                        "payload_digest_hex": "a" * 64,
                    },
                },
            ),
            response(200, {"status": {"kind": "Committed"}, "hash": tx_hash}),
        ]
    )
    client = ToriiClient("http://torii.example", session=session, max_retries=0)

    result = client.call_contract_and_wait(
        authority="authority@is",
        private_key="priv",
        contract_alias="contract::is",
        entrypoint="main",
        payload={"amount": 7},
        metadata={
            "boi_request_digest": "d" * 64,
            "scenario_id": "PAYMENT-01",
        },
        fee_payment=authority_fee_payment(charge_limits=[], gas_limit=5000),
        wait=True,
        timeout_ms=1000,
        interval=0,
    )

    assert result["terminal_kind"] == "Committed"
    call_payload = json.loads(session.calls[0]["data"].decode("utf-8"))
    assert call_payload["payload"] == {"amount": 7}
    assert call_payload["metadata"] == {
        "boi_request_digest": "d" * 64,
        "scenario_id": "PAYMENT-01",
    }


def test_call_contract_and_wait_uses_embedded_pipeline_status_without_polling() -> None:
    tx_hash = "e" * 64
    session = FakeSession(
        [
            response(
                200,
                {
                    "ok": True,
                    "submitted": True,
                    "dataspace": "is",
                    "code_hash_hex": "b" * 64,
                    "abi_hash_hex": "c" * 64,
                    "creation_time_ms": 1,
                    "contract_alias": "contract::is",
                    "tx_hash_hex": tx_hash,
                    "pipeline_status": {
                        "hash": tx_hash,
                        "status": {"kind": "Committed", "block_height": 42},
                        "summary": None,
                        "diagnostics": [],
                        "scope": "global",
                        "resolved_from": "endpoint",
                    },
                    "entrypoint": "main",
                    "operation_receipt": {
                        "operation_kind": "contract_call",
                        "status": "submitted",
                        "transport": "torii",
                        "dataspace": "is",
                        "tx_hash_hex": tx_hash,
                        "entrypoint": "main",
                        "gas_limit": 5000,
                        "payload_digest_hex": "a" * 64,
                    },
                },
            ),
        ]
    )
    client = ToriiClient("http://torii.example", session=session, max_retries=0)

    result = client.call_contract_and_wait(
        authority="authority@is",
        private_key="priv",
        contract_alias="contract::is",
        entrypoint="main",
        payload={"amount": 7},
        fee_payment=authority_fee_payment(charge_limits=[], gas_limit=5000),
        wait=True,
        timeout_ms=1000,
        interval=0,
    )

    assert result["terminal_kind"] == "Committed"
    assert result["r#final"]["hash"] == tx_hash
    assert [call["path"] for call in session.calls] == ["/v1/contracts/call"]


def test_mint_assets_and_wait_batches_records_in_one_transaction() -> None:
    client = ToriiClient("http://torii.example", session=FakeSession([]), max_retries=0)
    captured: dict[str, object] = {}
    asset_definition_id = "7MBRDd8cGFBZkFGdDMwV7S6FPwbw"
    adult = account_address(0x11)
    business = account_address(0x22)

    def fake_submit(draft: object, **kwargs: object) -> dict[str, object]:
        captured["draft"] = draft
        captured["kwargs"] = kwargs
        return {"hash": "mint-batch"}

    client._submit_transaction_draft_result = fake_submit  # type: ignore[method-assign]

    result = client.mint_assets_and_wait(
        chain_id="chain",
        authority="authority@is",
        fee_payment=FEE_PAYMENT,
        private_key_hex="11" * 32,
        mints=[
            {"asset_id": f"{asset_definition_id}#{adult}", "quantity": "1.25"},
            {"asset_id": f"{asset_definition_id}#{business}", "quantity": 2},
        ],
        transaction_metadata={"purpose": "batch"},
        wait=False,
    )

    draft = captured["draft"]
    assert result == {"hash": "mint-batch"}
    assert len(draft) == 2
    assert draft.config.metadata == {"purpose": "batch"}
    assert captured["kwargs"]["private_key_hex"] == "11" * 32
    assert captured["kwargs"]["wait"] is False


def test_transaction_draft_rejects_padded_chain_and_authority_before_signing() -> None:
    client = ToriiClient("http://torii.example", session=FakeSession([]), max_retries=0)

    with pytest.raises(
        ValueError,
        match="chain_id must not contain surrounding whitespace",
    ):
        client._transaction_draft(
            chain_id=" chain",
            authority="authority@is",
            fee_payment=FEE_PAYMENT,
        )

    with pytest.raises(
        ValueError,
        match="authority must not contain surrounding whitespace",
    ):
        client._transaction_draft(
            chain_id="chain",
            authority=" authority@is ",
            fee_payment=FEE_PAYMENT,
        )


def test_transfer_assets_and_wait_batches_records_in_one_transaction() -> None:
    client = ToriiClient("http://torii.example", session=FakeSession([]), max_retries=0)
    captured: dict[str, object] = {}
    asset_definition_id = "7MBRDd8cGFBZkFGdDMwV7S6FPwbw"
    source = account_address(0x11)
    dest = account_address(0x22)
    fees = account_address(0x33)

    def fake_submit(draft: object, **kwargs: object) -> dict[str, object]:
        captured["draft"] = draft
        captured["kwargs"] = kwargs
        return {"hash": "transfer-batch"}

    client._submit_transaction_draft_result = fake_submit  # type: ignore[method-assign]

    result = client.transfer_assets_and_wait(
        chain_id="chain",
        authority="source@is",
        fee_payment=FEE_PAYMENT,
        private_key_hex="22" * 32,
        transfers=[
            {
                "asset_id": f"{asset_definition_id}#{source}",
                "quantity": Decimal("3"),
                "destination": dest,
            },
            {
                "asset_id": f"{asset_definition_id}#{source}",
                "quantity": "0.1",
                "destination": fees,
            },
        ],
        wait=True,
    )

    draft = captured["draft"]
    assert result == {"hash": "transfer-batch"}
    assert len(draft) == 2
    assert draft.config.authority == "source@is"
    assert captured["kwargs"]["private_key_hex"] == "22" * 32
    assert captured["kwargs"]["wait"] is True


def test_permission_grant_and_revoke_helpers_build_one_instruction() -> None:
    client = ToriiClient("http://torii.example", session=FakeSession([]), max_retries=0)
    captured: list[tuple[object, dict[str, object]]] = []
    account = account_address(0x44)

    def fake_submit(draft: object, **kwargs: object) -> dict[str, object]:
        captured.append((draft, kwargs))
        return {"hash": f"permission-{len(captured)}"}

    client._submit_transaction_draft_result = fake_submit  # type: ignore[method-assign]

    grant = client.grant_account_permission_and_wait(
        chain_id="chain",
        authority="authority@is",
        fee_payment=FEE_PAYMENT,
        private_key_hex="11" * 32,
        account_id=account,
        permission_name="CanEnrollFeeSponsorProgram",
        permission_payload={"program_id": "sponsor@is/retail"},
        transaction_metadata={"purpose": "fee-sponsor-program"},
        wait=False,
    )
    revoke = client.revoke_account_permission_and_wait(
        chain_id="chain",
        authority="authority@is",
        fee_payment=FEE_PAYMENT,
        private_key_hex="22" * 32,
        account_id=account,
        permission_name="CanEnrollFeeSponsorProgram",
        permission_payload={"program_id": "sponsor@is/retail"},
        wait=True,
    )

    assert grant == {"hash": "permission-1"}
    assert revoke == {"hash": "permission-2"}
    grant_draft, grant_kwargs = captured[0]
    revoke_draft, revoke_kwargs = captured[1]
    assert len(grant_draft) == 1
    assert len(revoke_draft) == 1
    assert grant_draft.config.metadata == {"purpose": "fee-sponsor-program"}
    assert grant_kwargs["private_key_hex"] == "11" * 32
    assert grant_kwargs["wait"] is False
    assert revoke_kwargs["private_key_hex"] == "22" * 32
    assert revoke_kwargs["wait"] is True


def test_permission_grant_normalizes_configured_chain_discriminant_for_transaction_draft() -> None:
    client = ToriiClient(
        "http://torii.example",
        session=FakeSession([]),
        max_retries=0,
        chain_discriminant=0x0171,
    )
    captured: dict[str, object] = {}
    account = account_address(0x45, 0x0171)
    fixed_account = account_address(0x45)

    def fake_submit(draft: object, **kwargs: object) -> dict[str, object]:
        captured["draft"] = draft
        captured["kwargs"] = kwargs
        return {"hash": "permission-taira"}

    client._submit_transaction_draft_result = fake_submit  # type: ignore[method-assign]

    assert client.grant_account_permission_and_wait(
        chain_id="chain",
        authority=account,
        fee_payment=FEE_PAYMENT,
        private_key_hex="11" * 32,
        account_id=account,
        permission_name="CanEnrollFeeSponsorProgram",
        permission_payload={"program_id": "sponsor@is/retail"},
        wait=False,
    ) == {"hash": "permission-taira"}

    draft = captured["draft"]
    assert draft.config.authority == fixed_account
    assert len(draft) == 1
    assert captured["kwargs"]["private_key_hex"] == "11" * 32


def test_transfer_helper_normalizes_configured_chain_discriminant_for_transaction_draft() -> None:
    client = ToriiClient(
        "http://torii.example",
        session=FakeSession([]),
        max_retries=0,
        chain_discriminant=0x0171,
    )
    captured: dict[str, object] = {}
    source = account_address(0x46, 0x0171)
    destination = account_address(0x47, 0x0171)
    fixed_source = account_address(0x46)
    asset_definition_id = "7MBRDd8cGFBZkFGdDMwV7S6FPwbw"

    def fake_submit(draft: object, **kwargs: object) -> dict[str, object]:
        captured["draft"] = draft
        captured["kwargs"] = kwargs
        return {"hash": "transfer-taira"}

    client._submit_transaction_draft_result = fake_submit  # type: ignore[method-assign]

    assert client.transfer_asset_and_wait(
        chain_id="chain",
        authority=source,
        fee_payment=FEE_PAYMENT,
        private_key_hex="22" * 32,
        asset_id=f"{asset_definition_id}#{source}",
        destination=destination,
        quantity=Decimal("3"),
        wait=False,
    ) == {"hash": "transfer-taira"}

    draft = captured["draft"]
    assert draft.config.authority == fixed_source
    assert len(draft) == 1
    assert captured["kwargs"]["private_key_hex"] == "22" * 32


def test_transfer_helper_normalizes_scoped_asset_id_account_segment() -> None:
    client = ToriiClient(
        "http://torii.example",
        session=FakeSession([]),
        max_retries=0,
        chain_discriminant=0x0171,
    )
    captured: dict[str, object] = {}
    source = account_address(0x48, 0x0171)
    destination = account_address(0x49, 0x0171)
    fixed_source = account_address(0x48)
    asset_definition_id = "7MBRDd8cGFBZkFGdDMwV7S6FPwbw"
    scope = "dataspace:6647857470246403404"

    def fake_submit(draft: object, **kwargs: object) -> dict[str, object]:
        captured["draft"] = draft
        captured["kwargs"] = kwargs
        return {"hash": "transfer-taira-scoped"}

    client._submit_transaction_draft_result = fake_submit  # type: ignore[method-assign]

    assert client.transfer_asset_and_wait(
        chain_id="chain",
        authority=source,
        fee_payment=FEE_PAYMENT,
        private_key_hex="23" * 32,
        asset_id=f"{asset_definition_id}#{source}#{scope}",
        destination=destination,
        quantity=Decimal("3"),
        wait=False,
    ) == {"hash": "transfer-taira-scoped"}

    draft = captured["draft"]
    assert draft.config.authority == fixed_source
    assert len(draft) == 1
    assert captured["kwargs"]["private_key_hex"] == "23" * 32


def test_zk_ace_transfer_helper_normalizes_configured_chain_discriminant_for_transaction_draft(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    client = ToriiClient(
        "http://torii.example",
        session=FakeSession([]),
        max_retries=0,
        chain_discriminant=0x0171,
    )
    captured: dict[str, object] = {}
    source = account_address(0x50, 0x0171)
    destination = account_address(0x51, 0x0171)
    fixed_source = account_address(0x50)
    fixed_destination = account_address(0x51)
    asset_definition_id = "7MBRDd8cGFBZkFGdDMwV7S6FPwbw"

    def fake_submit(draft: object, **kwargs: object) -> dict[str, object]:
        captured["draft"] = draft
        captured["kwargs"] = kwargs
        return {
            "hash": "zk-ace-transfer-taira",
            "status": {"kind": "Committed"},
        }

    def fake_zk_ace_authorized_transfer(
        draft: TransactionDraft,
        **kwargs: object,
    ) -> TransactionDraft:
        captured["zk_ace_kwargs"] = kwargs
        return draft

    client._submit_transaction_draft_result = fake_submit  # type: ignore[method-assign]
    monkeypatch.setattr(
        TransactionDraft,
        "zk_ace_authorized_transfer",
        fake_zk_ace_authorized_transfer,
    )

    assert client.zk_ace_authorized_transfer_and_wait(
        chain_id="chain",
        authority=source,
        fee_payment=FEE_PAYMENT,
        private_key_hex="24" * 32,
        from_account_id=source,
        to_account_id=destination,
        asset_definition_id=asset_definition_id,
        amount="123",
        identity_commitment="11" * 32,
        tx_digest="22" * 32,
        domain_tag="iroha:zk-ace:pq-authorization:v0",
        action_class="transparent_asset_transfer",
        replay_nullifier="33" * 32,
        policy_hash="44" * 32,
        proof={
            "backend": "stark/fri/sha256-goldilocks",
            "proof_b64": base64.b64encode(b"proof").decode("ascii"),
            "verifying_key_ref": "stark/fri/sha256-goldilocks:zk_ace_pq_authorization_v0",
        },
        wait=False,
    ) == {
        "hash": "zk-ace-transfer-taira",
        "status": {"kind": "Committed"},
    }

    draft = captured["draft"]
    assert draft.config.authority == fixed_source
    assert captured["zk_ace_kwargs"]["from_account_id"] == fixed_source
    assert captured["zk_ace_kwargs"]["to_account_id"] == fixed_destination
    assert captured["kwargs"]["private_key_hex"] == "24" * 32


def test_zk_instruction_helpers_serialize_full_surface() -> None:
    asset_definition_id = "7MBRDd8cGFBZkFGdDMwV7S6FPwbw"
    source = account_address(0x61)
    destination = account_address(0x62)
    zk_ace_verifier = "stark/fri/sha256-goldilocks:zk_ace_pq_authorization_v0"
    proof = {
        "backend": "halo2/ipa",
        "proof_bytes": b"proof-bytes",
        "verifying_key_ref": "halo2/ipa:vk_transfer",
        "verifying_key_commitment": "44" * 32,
        "envelope_hash": "55" * 32,
    }

    instructions = [
        Instruction.register_zk_asset(
            asset_definition_id,
            vk_transfer="halo2/ipa:vk_transfer",
            vk_unshield={"backend": "halo2/ipa", "name": "vk_unshield"},
        ),
        Instruction.shield_asset(
            asset_definition_id,
            source,
            "340282366920938463463374607431768211456.25",
            "11" * 32,
            "22" * 32,
            "33" * 24,
            b"ciphertext",
        ),
        Instruction.zk_transfer_prepared(
            asset_definition_id,
            ["aa" * 32],
            ["bb" * 32],
            proof,
            root_hint="cc" * 32,
        ),
        Instruction.unshield_prepared(
            asset_definition_id,
            destination,
            "18446744073709551616.25",
            ["dd" * 32],
            proof,
            outputs=["ee" * 32],
            root_hint="ff" * 32,
        ),
        Instruction.register_zk_ace_identity_commitment(
            asset_definition_id,
            "11" * 32,
            "22" * 32,
            [source],
            zk_ace_verifier,
        ),
        Instruction.rotate_zk_ace_identity_commitment(
            asset_definition_id,
            "11" * 32,
            "12" * 32,
            "22" * 32,
            [source],
            zk_ace_verifier,
        ),
        Instruction.verify_proof(proof),
    ]

    encoded = [instruction.to_json() for instruction in instructions]
    assert all(payload for payload in encoded)
    json_roundtrip_indexes = [0, 1, 4, 5]
    assert [
        Instruction.from_json(encoded[index]).to_json()
        for index in json_roundtrip_indexes
    ] == [encoded[index] for index in json_roundtrip_indexes]

    alternate_source = account_address(0x63)
    alternate_register = Instruction.register_zk_ace_identity_commitment(
        asset_definition_id,
        "11" * 32,
        "22" * 32,
        [alternate_source],
        zk_ace_verifier,
    )
    alternate_rotate = Instruction.rotate_zk_ace_identity_commitment(
        asset_definition_id,
        "11" * 32,
        "12" * 32,
        "22" * 32,
        [alternate_source],
        zk_ace_verifier,
    )
    assert alternate_register.to_json() != instructions[-2].to_json()
    assert alternate_rotate.to_json() != instructions[-1].to_json()


def test_zk_instruction_helpers_accept_tuple_inputs() -> None:
    asset_definition_id = "7MBRDd8cGFBZkFGdDMwV7S6FPwbw"
    proof = {
        "backend": "halo2/ipa",
        "proof_bytes": b"proof-bytes",
        "verifying_key_ref": "halo2/ipa:vk_transfer",
    }

    instruction = Instruction.zk_transfer_prepared(
        asset_definition_id,
        ("aa" * 32,),
        ("bb" * 32,),
        proof,
        root_hint="cc" * 32,
    )

    assert Instruction.from_json(instruction.to_json()).to_json() == instruction.to_json()


def test_asset_lock_instruction_helpers_serialize_full_surface() -> None:
    asset_definition_id = "7MBRDd8cGFBZkFGdDMwV7S6FPwbw"
    source = account_address(0x70)
    destination = account_address(0x71)
    release_authority = account_address(0x72)

    instructions = [
        Instruction.open_asset_lock(
            "lock-sdk-1",
            asset_definition_id,
            destination,
            "12.5",
            release_authority=release_authority,
            expires_at_ms=1_234_567,
            evidence_hashes=["11" * 32],
        ),
        Instruction.drawdown_asset_lock("lock-sdk-1", "2.5", "12.5"),
        Instruction.cancel_asset_lock("lock-sdk-1", "10"),
        Instruction.expire_asset_lock("lock-sdk-1"),
    ]
    encoded = [instruction.to_json() for instruction in instructions]
    assert [Instruction.from_json(payload).to_json() for payload in encoded] == encoded

    draft = TransactionDraft(
        TransactionConfig(
            chain_id="chain",
            authority=source,
            fee_payment=authority_fee_payment(charge_limits=[]),
        )
    )
    draft.open_asset_lock(
        "lock-sdk-2",
        asset_definition_id,
        destination,
        Decimal("12.500"),
        release_authority=release_authority,
        expires_at_ms=1_234_567,
        evidence_hashes=("22" * 32,),
    )
    draft.drawdown_asset_lock("lock-sdk-2", Decimal("2.500"), Decimal("12.500"))
    draft.cancel_asset_lock("lock-sdk-2", Decimal("10.000"))
    draft.expire_asset_lock("lock-sdk-2")

    draft_encoded = [instruction.to_json() for instruction in draft.instructions]
    assert len(draft_encoded) == 4
    assert [Instruction.from_json(payload).to_json() for payload in draft_encoded] == draft_encoded


def test_conditional_escrow_sdk_domain_separates_external_evidence_digests() -> None:
    asset_definition_id = "7MBRDd8cGFBZkFGdDMwV7S6FPwbw"
    source = account_address(0x73)
    beneficiary = account_address(0x74)
    oracle = account_address(0x75)
    even_lsb = bytes.fromhex("11" * 31 + "10")
    odd_lsb = bytes.fromhex("11" * 31 + "11")
    even_hash = conditional_escrow_evidence_hash(even_lsb)
    odd_hash = conditional_escrow_evidence_hash(odd_lsb.hex())

    assert even_hash == "0afe2cfb1c72f6a1047cbef6aa96664a3b7398f2e10d1fcd6ae1a387fa4a3c13"
    assert odd_hash == "fe4bba8076beddbfb0edbae6cbfcb65b53bca24e794bc16428438fd924ffe0e1"
    assert even_hash != odd_hash
    assert len(even_hash) == len(odd_hash) == 64
    assert int(even_hash[-1], 16) & 1 == 1
    assert int(odd_hash[-1], 16) & 1 == 1

    conditions = [
        {
            "kind": "Oracle",
            "value": {
                "id": "delivery",
                "attestor": oracle,
                "predicate": {
                    "kind": "Equals",
                    "value": {"kind": "Bool", "value": True},
                },
                "sequence": 1,
            },
        },
        {
            "kind": "Within",
            "value": {"id": "window", "duration_ms": 60_000},
        },
    ]
    instructions = [
        Instruction.open_conditional_escrow(
            "conditional-sdk-1",
            asset_definition_id,
            beneficiary,
            "12.5",
            conditions,
            1_234_567,
            evidence_digests=[even_lsb],
        ),
        Instruction.attest_escrow_condition(
            "conditional-sdk-1",
            "delivery",
            {"kind": "Bool", "value": True},
            evidence_digest=odd_lsb,
        ),
        Instruction.expire_conditional_escrow("conditional-sdk-1"),
    ]
    encoded = [instruction.to_json() for instruction in instructions]
    assert [Instruction.from_json(payload).to_json() for payload in encoded] == encoded
    open_wire = base64.b64decode(json.loads(encoded[0]), validate=True)
    attestation_wire = base64.b64decode(json.loads(encoded[1]), validate=True)
    assert bytes.fromhex(even_hash) in open_wire
    assert bytes.fromhex(odd_hash) in attestation_wire

    draft = TransactionDraft(
        TransactionConfig(
            chain_id="chain",
            authority=source,
            fee_payment=authority_fee_payment(charge_limits=[]),
        )
    )
    draft.open_conditional_escrow(
        "conditional-sdk-2",
        asset_definition_id,
        beneficiary,
        Decimal("12.500"),
        tuple(conditions),
        1_234_567,
        evidence_digests=(even_lsb.hex(),),
    )
    draft.attest_escrow_condition(
        "conditional-sdk-2",
        "delivery",
        {"kind": "Bool", "value": True},
        evidence_digest=odd_lsb.hex(),
    )
    draft.expire_conditional_escrow("conditional-sdk-2")
    assert len(draft.instructions) == 3


def test_native_multisig_sdk_derives_and_roundtrips_exact_controller_instructions() -> None:
    signer1 = account_address(0x31, 0x0171)
    signer2 = account_address(0x32, 0x0171)
    signatories = [(signer1, 1), (signer2, 1)]
    expected_account = (
        "testmYXkｿuDｦMﾆHJﾚｱMﾏz5tｼｼMhｺMuｼﾘｵLZuｴv5YｽﾅｼﾊﾉﾗLﾋｵt8"
        "GhｺtｽpnuhzH8o9cｻﾔﾉﾀqﾖﾜTbﾒPﾌPﾗh8ﾎSﾑTXxｵpﾌｦCCﾎｴKﾄﾏﾉE12YP8"
    )
    account = derive_native_multisig_account_id(
        signatories,
        2,
        60_000,
        chain_discriminant=0x0171,
    )

    assert account == expected_account
    assert (
        derive_native_multisig_account_id(
            reversed(signatories),
            2,
            60_000,
            chain_discriminant=0x0171,
        )
        == account
    )
    parsed = AccountId(account)
    assert parsed.is_multisig
    assert parsed.to_i105_for_discriminant(0x0171) == account

    proposed = [Instruction.expire_conditional_escrow("proposal-escrow")]
    instructions_hash = Instruction.multisig_instructions_hash(proposed)
    assert instructions_hash == (
        "bbc02f80d497220545e9d0b6f99fc10aeeb6004f3950d5687abf46f54b8f99ef"
    )
    instructions = [
        Instruction.multisig_register(
            signatories,
            2,
            60_000,
            chain_discriminant=0x0171,
            home_domain=None,
        ),
        Instruction.multisig_propose(
            account,
            proposed,
            transaction_ttl_ms=30_000,
        ),
        Instruction.multisig_approve(account, instructions_hash),
    ]
    encoded = [instruction.to_json() for instruction in instructions]
    assert [instruction.wire_id() for instruction in instructions] == [
        "iroha.custom",
        "iroha.custom",
        "iroha.custom",
    ]
    assert [Instruction.from_json(payload).to_json() for payload in encoded] == encoded


def test_native_multisig_sdk_rejects_ambiguous_or_noncanonical_inputs() -> None:
    signer1 = account_address(0x31, 0x0171)
    signer2 = account_address(0x32, 0x0171)
    single_key = account_address(0x33, 0x0171)
    signatories = [(signer1, 1), (signer2, 1)]
    account = derive_native_multisig_account_id(
        signatories,
        2,
        60_000,
        chain_discriminant=0x0171,
    )
    proposed = [Instruction.expire_conditional_escrow("proposal-escrow")]
    instructions_hash = Instruction.multisig_instructions_hash(proposed)

    for invalid_signatories, quorum, ttl_ms in (
        ([], 1, 60_000),
        ([(signer1, 1), (signer1, 1)], 1, 60_000),
        ([(signer1, 0)], 1, 60_000),
        (signatories, 0, 60_000),
        (signatories, 3, 60_000),
        (signatories, 2, 0),
    ):
        with pytest.raises((TypeError, ValueError)):
            derive_native_multisig_account_id(
                invalid_signatories,
                quorum,
                ttl_ms,
                chain_discriminant=0x0171,
            )
    with pytest.raises(ValueError):
        derive_native_multisig_account_id(
            signatories,
            2,
            60_000,
            chain_discriminant=0x02F1,
        )
    with pytest.raises(ValueError):
        Instruction.multisig_propose(single_key, proposed)
    with pytest.raises(ValueError):
        Instruction.multisig_propose(account, [])
    with pytest.raises(ValueError):
        Instruction.multisig_propose(account, proposed, transaction_ttl_ms=0)
    with pytest.raises(ValueError):
        Instruction.multisig_approve(single_key, instructions_hash)
    for invalid_hash in (
        "",
        f" {instructions_hash}",
        instructions_hash.upper(),
        instructions_hash[:-1] + "e",
    ):
        with pytest.raises(ValueError):
            Instruction.multisig_approve(account, invalid_hash)


@pytest.mark.parametrize("digest", [b"", b"1" * 31, "11" * 31, "gg" * 32])
def test_conditional_escrow_sdk_rejects_malformed_evidence_digest(
    digest: object,
) -> None:
    with pytest.raises((TypeError, ValueError)):
        conditional_escrow_evidence_hash(digest)  # type: ignore[arg-type]


def test_cancel_asset_lock_and_wait_builds_compare_and_cancel_instruction() -> None:
    client = ToriiClient("http://torii.example", session=FakeSession([]), max_retries=0)
    captured: dict[str, object] = {}

    def fake_submit(draft: object, **kwargs: object) -> dict[str, object]:
        captured["draft"] = draft
        captured["kwargs"] = kwargs
        return {"hash": "cancel-lock"}

    client._submit_transaction_draft_result = fake_submit  # type: ignore[method-assign]

    result = client.cancel_asset_lock_and_wait(
        chain_id="chain",
        authority=account_address(0x72),
        fee_payment=FEE_PAYMENT,
        private_key_hex="11" * 32,
        escrow_id="lock-sdk-client-cancel",
        expected_remaining_amount=Decimal("10.000"),
        transaction_metadata={"purpose": "stale-cancel-guard"},
        wait=False,
    )

    draft = captured["draft"]
    instruction_json = draft.instructions[0].to_json().replace(" ", "")
    assert result == {"hash": "cancel-lock"}
    assert len(draft) == 1
    assert draft.config.metadata == {"purpose": "stale-cancel-guard"}
    assert '"expected_remaining_amount":"10"' in instruction_json
    assert captured["kwargs"]["wait"] is False


def test_cancel_asset_lock_and_wait_requires_expected_remaining_amount() -> None:
    client = ToriiClient("http://torii.example", session=FakeSession([]), max_retries=0)

    with pytest.raises(TypeError, match="expected_remaining_amount"):
        client.cancel_asset_lock_and_wait(  # type: ignore[call-arg]
            chain_id="chain",
            authority=account_address(0x72),
            fee_payment=FEE_PAYMENT,
            private_key_hex="11" * 32,
            escrow_id="lock-sdk-client-cancel",
            wait=False,
        )


def test_cancel_asset_lock_and_wait_rejects_non_positive_remaining_amount() -> None:
    client = ToriiClient("http://torii.example", session=FakeSession([]), max_retries=0)

    with pytest.raises(ValueError, match="expected_remaining_amount must be positive"):
        client.cancel_asset_lock_and_wait(
            chain_id="chain",
            authority=account_address(0x72),
            fee_payment=FEE_PAYMENT,
            private_key_hex="11" * 32,
            escrow_id="lock-sdk-client-cancel",
            expected_remaining_amount=0,
            wait=False,
        )


@pytest.mark.parametrize(
    "amount",
    [
        "0." + "0" * 27 + "1",
        str((1 << 128) - 1),
    ],
    ids=["scale-28", "u128-max"],
)
def test_native_asset_lock_accepts_exact_quantity_boundaries(amount: str) -> None:
    instruction = Instruction.open_asset_lock(
        "lock-sdk-quantity-boundary",
        "7MBRDd8cGFBZkFGdDMwV7S6FPwbw",
        account_address(0x73),
        amount,
    )

    encoded = instruction.to_json()
    assert Instruction.from_json(encoded).to_json() == encoded


@pytest.mark.parametrize(
    "amount",
    [
        "-1",
        "0." + "0" * 28 + "1",
        str(1 << 512),
    ],
    ids=["negative", "scale-29", "over-512-bits"],
)
def test_native_asset_lock_rejects_out_of_domain_quantities(amount: str) -> None:
    with pytest.raises(ValueError):
        Instruction.open_asset_lock(
            "lock-sdk-invalid-quantity",
            "7MBRDd8cGFBZkFGdDMwV7S6FPwbw",
            account_address(0x73),
            amount,
        )


@pytest.mark.parametrize(
    "expected_remaining_amount",
    ["0", "-1", "01", "1.0"],
    ids=["zero", "negative", "leading-zero", "noncanonical-scale"],
)
def test_cancel_asset_lock_instruction_rejects_non_positive_or_noncanonical_remaining_amount(
    expected_remaining_amount: str,
) -> None:
    with pytest.raises(ValueError):
        Instruction.cancel_asset_lock(
            "lock-sdk-invalid-cancel-remaining",
            expected_remaining_amount,
        )


def test_cancel_asset_lock_bounds_exact_utf8_lock_id_preimage() -> None:
    exact_bound = "🔒" * 1_024
    assert len(exact_bound.encode("utf-8")) == 4_096
    assert CANCEL_ASSET_LOCK_MAX_LOCK_ID_UTF8_BYTES_V1 == 4_096
    Instruction.cancel_asset_lock(exact_bound, "1")
    draft = TransactionDraft(
        TransactionConfig(
            chain_id="chain",
            authority=account_address(0x75),
            fee_payment=authority_fee_payment(charge_limits=[]),
        )
    )
    draft.cancel_asset_lock(exact_bound, "1")

    over_bound = exact_bound + "a"
    assert len(over_bound.encode("utf-8")) == 4_097
    with pytest.raises(ValueError, match="at most 4096 UTF-8 bytes"):
        Instruction.cancel_asset_lock(over_bound, "1")
    with pytest.raises(ValueError, match="at most 4096 UTF-8 bytes"):
        draft.cancel_asset_lock(over_bound, "1")


@pytest.mark.parametrize(
    "lock_id",
    ["", " ", " lock", "lock ", "\ufefflock", "lock\ufeff"],
)
def test_cancel_asset_lock_rejects_unclean_lock_id_preimage(lock_id: str) -> None:
    with pytest.raises(ValueError, match="lock-ID preimage"):
        Instruction.cancel_asset_lock(lock_id, "1")

    draft = TransactionDraft(
        TransactionConfig(
            chain_id="chain",
            authority=account_address(0x75),
            fee_payment=authority_fee_payment(charge_limits=[]),
        )
    )
    with pytest.raises(ValueError):
        draft.cancel_asset_lock(lock_id, "1")


@pytest.mark.parametrize(
    ("method_name", "args"),
    [
        (
            "open_asset_lock",
            ("lock-sdk-bad", "7MBRDd8cGFBZkFGdDMwV7S6FPwbw", account_address(0x73)),
        ),
        ("drawdown_asset_lock", ("lock-sdk-bad",)),
    ],
)
@pytest.mark.parametrize("amount", [0, "0", "-1", Decimal("-0.1"), "NaN", "Infinity"])
def test_asset_lock_transaction_draft_rejects_non_positive_amounts(
    method_name: str,
    args: tuple[object, ...],
    amount: object,
) -> None:
    account = account_address(0x74)
    draft = TransactionDraft(
        TransactionConfig(
            chain_id="chain",
            authority=account,
            fee_payment=authority_fee_payment(charge_limits=[]),
        )
    )
    method = getattr(draft, method_name)

    with pytest.raises(
        ValueError,
        match=(
            "amount must be positive|expected_remaining_amount must be positive|"
            "quantity must be a finite"
        ),
    ):
        if method_name == "drawdown_asset_lock":
            method(*args, amount, 1)
        else:
            method(*args, amount)


@pytest.mark.parametrize("method_name", ["drawdown_asset_lock", "cancel_asset_lock"])
@pytest.mark.parametrize(
    "expected_remaining_amount",
    [0, "0", "-1", Decimal("-0.1"), "NaN", "Infinity"],
)
def test_asset_lock_transaction_draft_rejects_non_positive_expected_remaining_amount(
    method_name: str,
    expected_remaining_amount: object,
) -> None:
    account = account_address(0x75)
    draft = TransactionDraft(
        TransactionConfig(
            chain_id="chain",
            authority=account,
            fee_payment=authority_fee_payment(charge_limits=[]),
        )
    )
    method = getattr(draft, method_name)

    with pytest.raises(
        (TypeError, ValueError),
        match=(
            "expected_remaining_amount must be positive|"
            "expected_remaining_amount must be positive and use a finite canonical quantity"
        ),
    ):
        if method_name == "drawdown_asset_lock":
            method("lock-sdk-bad-remaining", 1, expected_remaining_amount)
        else:
            method("lock-sdk-bad-remaining", expected_remaining_amount)


def test_asset_lock_transaction_draft_rejects_empty_identifiers() -> None:
    account = account_address(0x75)
    draft = TransactionDraft(
        TransactionConfig(
            chain_id="chain",
            authority=account,
            fee_payment=authority_fee_payment(charge_limits=[]),
        )
    )

    with pytest.raises(ValueError, match="escrow_id"):
        draft.cancel_asset_lock("", 1)
    with pytest.raises(ValueError, match="release_authority"):
        draft.open_asset_lock(
            "lock-sdk-empty-authority",
            "7MBRDd8cGFBZkFGdDMwV7S6FPwbw",
            account_address(0x76),
            1,
            release_authority="",
        )


def test_transaction_draft_shield_accepts_raw_text_ciphertext() -> None:
    draft = TransactionDraft(
        TransactionConfig(
            chain_id="chain",
            authority=account_address(0x65),
            fee_payment=authority_fee_payment(charge_limits=[]),
        )
    )

    draft.shield_asset(
        "7MBRDd8cGFBZkFGdDMwV7S6FPwbw",
        account_address(0x65),
        Decimal("340282366920938463463374607431768211456.25"),
        note_commitment="11" * 32,
        ephemeral_public_key="22" * 32,
        nonce="33" * 24,
        ciphertext="raw ciphertext payload",
    )

    assert len(draft) == 1


def test_zk_instruction_helpers_reject_invalid_prepared_proof() -> None:
    with pytest.raises(ValueError, match="vk_ref.backend"):
        Instruction.zk_transfer_prepared(
            "7MBRDd8cGFBZkFGdDMwV7S6FPwbw",
            ["aa" * 32],
            ["bb" * 32],
            {
                "backend": "halo2/ipa",
                "proof_bytes": b"proof-bytes",
                "verifying_key_ref": "other:vk_transfer",
            },
        )


@pytest.mark.parametrize(
    ("factory", "error_type", "match"),
    [
        pytest.param(
            lambda asset, source, _destination, _proof: Instruction.register_zk_asset(
                asset,
                mode="../../Hybrid",
            ),
            ValueError,
            "invalid ZK asset mode",
            id="register-invalid-mode",
        ),
        pytest.param(
            lambda asset, source, _destination, _proof: Instruction.register_zk_asset(
                asset,
                vk_transfer="halo2/ipa",
            ),
            ValueError,
            "backend:name",
            id="register-invalid-vk-format",
        ),
        pytest.param(
            lambda asset, source, _destination, _proof: Instruction.shield_asset(
                asset,
                source,
                "-1",
                "11" * 32,
                "22" * 32,
                "33" * 24,
                b"ciphertext",
            ),
            ValueError,
            "amount",
            id="shield-negative-amount",
        ),
        pytest.param(
            lambda asset, source, _destination, _proof: Instruction.shield_asset(
                asset,
                source,
                "1.0",
                "11" * 32,
                "22" * 32,
                "33" * 24,
                b"ciphertext",
            ),
            ValueError,
            "amount",
            id="shield-noncanonical-amount",
        ),
        pytest.param(
            lambda asset, source, _destination, _proof: Instruction.shield_asset(
                asset,
                source,
                str(2**511),
                "11" * 32,
                "22" * 32,
                "33" * 24,
                b"ciphertext",
            ),
            ValueError,
            "amount",
            id="shield-numeric-v1-overflow",
        ),
        pytest.param(
            lambda asset, source, _destination, _proof: Instruction.shield_asset(
                asset,
                source,
                "1",
                "11" * 31,
                "22" * 32,
                "33" * 24,
                b"ciphertext",
            ),
            ValueError,
            "note_commitment",
            id="shield-short-commitment",
        ),
        pytest.param(
            lambda asset, source, _destination, _proof: Instruction.shield_asset(
                asset,
                source,
                "1",
                "11" * 32,
                "22" * 32,
                "33" * 23,
                b"ciphertext",
            ),
            ValueError,
            "nonce",
            id="shield-short-nonce",
        ),
        pytest.param(
            lambda asset, source, _destination, _proof: Instruction.shield_asset(
                asset,
                source,
                "1",
                "11" * 32,
                "22" * 32,
                "33" * 24,
                b"",
            ),
            ValueError,
            "ciphertext",
            id="shield-empty-ciphertext",
        ),
        pytest.param(
            lambda asset, _source, _destination, proof: Instruction.zk_transfer_prepared(
                asset,
                [],
                ["bb" * 32],
                proof,
            ),
            ValueError,
            "inputs",
            id="transfer-empty-inputs",
        ),
        pytest.param(
            lambda asset, _source, _destination, proof: Instruction.zk_transfer_prepared(
                asset,
                ["aa" * 32],
                [],
                proof,
            ),
            ValueError,
            "outputs",
            id="transfer-empty-outputs",
        ),
        pytest.param(
            lambda asset, _source, _destination, proof: Instruction.zk_transfer_prepared(
                asset,
                "not-a-list",
                ["bb" * 32],
                proof,
            ),
            TypeError,
            "list or tuple",
            id="transfer-inputs-not-sequence",
        ),
        pytest.param(
            lambda asset, _source, _destination, proof: Instruction.zk_transfer_prepared(
                asset,
                ["aa" * 32, "aa" * 32],
                ["bb" * 32],
                proof,
            ),
            ValueError,
            "duplicates",
            id="transfer-duplicate-nullifier",
        ),
        pytest.param(
            lambda asset, _source, _destination, proof: Instruction.zk_transfer_prepared(
                asset,
                ["aa" * 32],
                ["bb" * 32, "bb" * 32],
                proof,
            ),
            ValueError,
            "duplicates",
            id="transfer-duplicate-commitment",
        ),
        pytest.param(
            lambda asset, _source, _destination, proof: Instruction.zk_transfer_prepared(
                asset,
                ["aa" * 32],
                ["bb" * 32],
                proof,
                root_hint="cc" * 31,
            ),
            ValueError,
            "root_hint",
            id="transfer-short-root",
        ),
        pytest.param(
            lambda asset, _source, _destination, proof: Instruction.zk_transfer_prepared(
                asset,
                ["aa" * 32],
                ["bb" * 32],
                {key: value for key, value in proof.items() if key != "backend"},
            ),
            ValueError,
            "backend",
            id="transfer-missing-proof-backend",
        ),
        pytest.param(
            lambda asset, _source, _destination, proof: Instruction.zk_transfer_prepared(
                asset,
                ["aa" * 32],
                ["bb" * 32],
                {key: value for key, value in proof.items() if key != "proof_bytes"},
            ),
            ValueError,
            "proof_bytes",
            id="transfer-missing-proof-bytes",
        ),
        pytest.param(
            lambda asset, _source, _destination, proof: Instruction.zk_transfer_prepared(
                asset,
                ["aa" * 32],
                ["bb" * 32],
                {**proof, "proof_bytes": b""},
            ),
            ValueError,
            "proof_bytes",
            id="transfer-empty-proof",
        ),
        pytest.param(
            lambda asset, _source, _destination, proof: Instruction.zk_transfer_prepared(
                asset,
                ["aa" * 32],
                ["bb" * 32],
                {**proof, "proof_b64": "not base64!", "proof_bytes": None},
            ),
            ValueError,
            "base64",
            id="transfer-invalid-base64-proof",
        ),
        pytest.param(
            lambda asset, _source, destination, proof: Instruction.unshield_prepared(
                asset,
                destination,
                "-1",
                ["aa" * 32],
                {**proof, "verifying_key_ref": "halo2/ipa:vk_unshield"},
            ),
            ValueError,
            "public_amount",
            id="unshield-negative-public-amount",
        ),
        pytest.param(
            lambda asset, _source, destination, proof: Instruction.unshield_prepared(
                asset,
                destination,
                "1",
                ["aa" * 32],
                {**proof, "verifying_key_ref": "halo2/ipa:vk_unshield"},
                outputs=["bb" * 32, "bb" * 32],
            ),
            ValueError,
            "duplicates",
            id="unshield-duplicate-output",
        ),
        pytest.param(
            lambda asset, source, destination, _proof: Instruction.zk_ace_authorized_transfer(
                source,
                destination,
                asset,
                "1",
                "11" * 32,
                "22" * 32,
                "chain",
                "iroha:zk-ace:pq-authorization:v0",
                "transparent_asset_transfer",
                "33" * 32,
                "44" * 32,
                {
                    "backend": "halo2/ipa",
                    "proof_bytes": b"proof-bytes",
                    "verifying_key_ref": "halo2/ipa:vk_wrong",
                },
            ),
            ValueError,
            "stark/fri/sha256-goldilocks",
            id="zk-ace-transfer-wrong-proof-backend",
        ),
        pytest.param(
            lambda asset, source, _destination, _proof: Instruction.register_zk_ace_identity_commitment(
                asset,
                "00" * 32,
                "22" * 32,
                [source],
                "stark/fri/sha256-goldilocks:zk_ace_pq_authorization_v0",
            ),
            ValueError,
            "identity_commitment",
            id="zk-ace-register-zero-identity",
        ),
        pytest.param(
            lambda asset, source, _destination, _proof: Instruction.rotate_zk_ace_identity_commitment(
                asset,
                "11" * 32,
                "11" * 32,
                "22" * 32,
                [source],
                "stark/fri/sha256-goldilocks:zk_ace_pq_authorization_v0",
            ),
            ValueError,
            "must differ",
            id="zk-ace-rotate-same-identity",
        ),
        pytest.param(
            lambda asset, source, _destination, _proof: Instruction.register_zk_ace_identity_commitment(
                asset,
                "11" * 32,
                "22" * 32,
                [source],
                "halo2/ipa:zk_ace_pq_authorization_v0",
            ),
            ValueError,
            "stark/fri/sha256-goldilocks",
            id="zk-ace-register-wrong-verifier-backend",
        ),
        pytest.param(
            lambda asset, _source, _destination, _proof: Instruction.register_zk_ace_identity_commitment(
                asset,
                "11" * 32,
                "22" * 32,
                [],
                "stark/fri/sha256-goldilocks:zk_ace_pq_authorization_v0",
            ),
            ValueError,
            "allowed_accounts.*non-empty",
            id="zk-ace-register-empty-allowlist",
        ),
        pytest.param(
            lambda asset, _source, _destination, _proof: Instruction.register_zk_ace_identity_commitment(
                asset,
                "11" * 32,
                "22" * 32,
                "stark/fri/sha256-goldilocks:zk_ace_pq_authorization_v0",
            ),
            TypeError,
            "allowed_accounts",
            id="zk-ace-register-requires-allowlist",
        ),
        pytest.param(
            lambda asset, source, _destination, _proof: Instruction.register_zk_ace_identity_commitment(
                asset,
                "11" * 32,
                "22" * 32,
                [source, source],
                "stark/fri/sha256-goldilocks:zk_ace_pq_authorization_v0",
            ),
            ValueError,
            "duplicates",
            id="zk-ace-register-duplicate-allowlist",
        ),
        pytest.param(
            lambda asset, source, _destination, _proof: Instruction.register_zk_ace_identity_commitment(
                asset,
                "11" * 32,
                "22" * 32,
                [source] * 17,
                "stark/fri/sha256-goldilocks:zk_ace_pq_authorization_v0",
            ),
            ValueError,
            "at most 16",
            id="zk-ace-register-oversized-allowlist",
        ),
        pytest.param(
            lambda asset, source, _destination, _proof: Instruction.rotate_zk_ace_identity_commitment(
                asset,
                "11" * 32,
                "12" * 32,
                "22" * 32,
                [source] * 17,
                "stark/fri/sha256-goldilocks:zk_ace_pq_authorization_v0",
            ),
            ValueError,
            "at most 16",
            id="zk-ace-rotate-oversized-allowlist",
        ),
    ],
)
def test_zk_instruction_helpers_reject_adversarial_inputs(
    factory,
    error_type: type[Exception],
    match: str,
) -> None:
    asset_definition_id = "7MBRDd8cGFBZkFGdDMwV7S6FPwbw"
    source = account_address(0x66)
    destination = account_address(0x67)
    proof = {
        "backend": "halo2/ipa",
        "proof_bytes": b"proof-bytes",
        "verifying_key_ref": "halo2/ipa:vk_transfer",
    }

    with pytest.raises(error_type, match=match):
        factory(asset_definition_id, source, destination, proof)


@pytest.mark.parametrize(
    ("call", "error_type", "match"),
    [
        pytest.param(
            lambda draft, asset, account, proof: draft.shield_asset(
                asset,
                account,
                1,
                note_commitment="11" * 32,
                ephemeral_public_key="22" * 32,
                nonce="33" * 24,
            ),
            ValueError,
            "ciphertext",
            id="shield-missing-ciphertext",
        ),
        pytest.param(
            lambda draft, asset, account, proof: draft.shield_asset(
                asset,
                account,
                1,
                note_commitment="11" * 32,
                ephemeral_public_key="22" * 32,
                nonce="33" * 24,
                ciphertext=b"raw",
                ciphertext_b64="cmF3",
            ),
            ValueError,
            "only one",
            id="shield-conflicting-ciphertext",
        ),
        pytest.param(
            lambda draft, asset, account, proof: draft.shield_asset(
                asset,
                account,
                "01",
                note_commitment="11" * 32,
                ephemeral_public_key="22" * 32,
                nonce="33" * 24,
                ciphertext=b"raw",
            ),
            ValueError,
            "canonical",
            id="shield-noncanonical-amount",
        ),
        pytest.param(
            lambda draft, asset, account, proof: draft.zk_transfer_prepared(
                asset,
                inputs=["aa" * 32],
                outputs=["bb" * 32],
                proof=["not", "a", "mapping"],
            ),
            TypeError,
            "proof must be a mapping",
            id="transfer-proof-not-mapping",
        ),
        pytest.param(
            lambda draft, asset, account, proof: draft.unshield_prepared(
                asset,
                account,
                -1,
                inputs=["aa" * 32],
                proof={**proof, "verifying_key_ref": "halo2/ipa:vk_unshield"},
            ),
            ValueError,
            "public_amount",
            id="unshield-negative-public-amount",
        ),
        pytest.param(
            lambda draft, asset, account, proof: draft.register_zk_ace_identity_commitment(
                asset,
                identity_commitment="00" * 32,
                policy_hash="22" * 32,
                allowed_accounts=[account],
                verifier_key="stark/fri/sha256-goldilocks:zk_ace_pq_authorization_v0",
            ),
            ValueError,
            "identity_commitment",
            id="zk-ace-register-zero-identity",
        ),
        pytest.param(
            lambda draft, asset, account, proof: draft.zk_ace_authorized_transfer(
                from_account_id=account,
                to_account_id=account_address(0x6C),
                asset_definition_id=asset,
                amount=1,
                identity_commitment="11" * 32,
                tx_digest="22" * 32,
                chain_id="chain",
                domain_tag="iroha:zk-ace:pq-authorization:v0",
                action_class="wrong-action",
                replay_nullifier="33" * 32,
                policy_hash="44" * 32,
                proof={
                    "backend": "stark/fri/sha256-goldilocks",
                    "proof_bytes": b"proof-bytes",
                    "verifying_key_ref": "stark/fri/sha256-goldilocks:zk_ace_pq_authorization_v0",
                },
            ),
            ValueError,
            "transparent_asset_transfer",
            id="zk-ace-transfer-wrong-action",
        ),
    ],
)
def test_zk_transaction_draft_rejects_invalid_inputs(
    call,
    error_type: type[Exception],
    match: str,
) -> None:
    account = account_address(0x68)
    draft = TransactionDraft(
        TransactionConfig(
            chain_id="chain",
            authority=account,
            fee_payment=authority_fee_payment(charge_limits=[]),
        )
    )
    proof = {
        "backend": "halo2/ipa",
        "proof_bytes": b"proof-bytes",
        "verifying_key_ref": "halo2/ipa:vk_transfer",
    }

    with pytest.raises(error_type, match=match):
        call(draft, "7MBRDd8cGFBZkFGdDMwV7S6FPwbw", account, proof)


def test_zk_client_helpers_build_transaction_drafts() -> None:
    client = ToriiClient("http://torii.example", session=FakeSession([]), max_retries=0)
    captured: list[tuple[object, dict[str, object]]] = []
    asset_definition_id = "7MBRDd8cGFBZkFGdDMwV7S6FPwbw"
    source = account_address(0x63)
    destination = account_address(0x64)
    proof = {
        "backend": "halo2/ipa",
        "proof_bytes": b"proof-bytes",
        "verifying_key_ref": "halo2/ipa:vk_transfer",
    }
    zk_ace_proof = {
        "backend": "stark/fri/sha256-goldilocks",
        "proof_bytes": b"zk-ace-proof",
        "verifying_key_ref": "stark/fri/sha256-goldilocks:zk_ace_pq_authorization_v0",
    }
    zk_ace_verifier = "stark/fri/sha256-goldilocks:zk_ace_pq_authorization_v0"

    def fake_submit(draft: object, **kwargs: object) -> dict[str, object]:
        captured.append((draft, kwargs))
        return {"hash": f"zk-{len(captured)}"}

    client._submit_transaction_draft_result = fake_submit  # type: ignore[method-assign]

    assert client.register_zk_asset_and_wait(
        chain_id="chain",
        authority="authority@is",
        fee_payment=FEE_PAYMENT,
        private_key_hex="11" * 32,
        asset_definition_id=asset_definition_id,
        vk_transfer="halo2/ipa:vk_transfer",
        vk_unshield="halo2/ipa:vk_unshield",
        transaction_metadata={"purpose": "zk-register"},
        wait=False,
    ) == {"hash": "zk-1"}
    assert client.shield_asset_and_wait(
        chain_id="chain",
        authority=source,
        fee_payment=FEE_PAYMENT,
        private_key_hex="22" * 32,
        asset_definition_id=asset_definition_id,
        from_account_id=source,
        amount="7",
        note_commitment="11" * 32,
        ephemeral_public_key="22" * 32,
        nonce="33" * 24,
        ciphertext_b64="Y2lwaGVydGV4dA==",
    ) == {"hash": "zk-2"}
    assert client.zk_transfer_prepared_and_wait(
        chain_id="chain",
        authority=source,
        fee_payment=FEE_PAYMENT,
        private_key_hex="33" * 32,
        asset_definition_id=asset_definition_id,
        inputs=["aa" * 32],
        outputs=["bb" * 32],
        proof=proof,
        root_hint="cc" * 32,
    ) == {"hash": "zk-3"}
    assert client.unshield_prepared_and_wait(
        chain_id="chain",
        authority=source,
        fee_payment=FEE_PAYMENT,
        private_key_hex="44" * 32,
        asset_definition_id=asset_definition_id,
        to_account_id=destination,
        public_amount="3",
        inputs=["dd" * 32],
        outputs=["ee" * 32],
        proof=proof,
        root_hint="ff" * 32,
    ) == {"hash": "zk-4"}
    assert client.register_zk_ace_identity_commitment_and_wait(
        chain_id="chain",
        authority=source,
        fee_payment=FEE_PAYMENT,
        private_key_hex="55" * 32,
        asset_definition_id=asset_definition_id,
        identity_commitment="11" * 32,
        policy_hash="22" * 32,
        allowed_accounts=[source],
        verifier_key=zk_ace_verifier,
        wait=False,
    ) == {"hash": "zk-5"}
    assert client.rotate_zk_ace_identity_commitment_and_wait(
        chain_id="chain",
        authority=source,
        fee_payment=FEE_PAYMENT,
        private_key_hex="66" * 32,
        asset_definition_id=asset_definition_id,
        old_identity_commitment="11" * 32,
        new_identity_commitment="12" * 32,
        policy_hash="22" * 32,
        allowed_accounts=[source],
        verifier_key=zk_ace_verifier,
        wait=False,
    ) == {"hash": "zk-6"}
    assert client.revoke_zk_ace_identity_commitment_and_wait(
        chain_id="chain",
        authority=source,
        fee_payment=FEE_PAYMENT,
        private_key_hex="77" * 32,
        asset_definition_id=asset_definition_id,
        identity_commitment="12" * 32,
        reason_hash="55" * 32,
        wait=False,
    ) == {"hash": "zk-7"}
    assert client.zk_ace_authorized_transfer_and_wait(
        chain_id="chain",
        authority=source,
        fee_payment=FEE_PAYMENT,
        private_key_hex="88" * 32,
        from_account_id=source,
        to_account_id=destination,
        asset_definition_id=asset_definition_id,
        amount="7",
        identity_commitment="11" * 32,
        tx_digest="22" * 32,
        domain_tag="iroha:zk-ace:pq-authorization:v0",
        action_class="transparent_asset_transfer",
        replay_nullifier="33" * 32,
        policy_hash="44" * 32,
        proof=zk_ace_proof,
        wait=False,
    ) == {"hash": "zk-8"}
    assert client.register_asset_hidden_zk_pool_and_wait(
        chain_id="chain",
        authority=source,
        fee_payment=FEE_PAYMENT,
        private_key_hex="99" * 32,
        pool_id="boi-masp-pool-v1",
        storage_asset=asset_definition_id,
        asset_set_root="55" * 32,
        vk_transfer="halo2/ipa:asset_hidden_transfer_v1",
        wait=False,
    ) == {"hash": "zk-9"}
    assert client.asset_hidden_zk_transfer_prepared_and_wait(
        chain_id="chain",
        authority=source,
        fee_payment=FEE_PAYMENT,
        private_key_hex="aa" * 32,
        pool_id="boi-masp-pool-v1",
        inputs=["66" * 32],
        outputs=["77" * 32],
        proof=proof,
        root_hint="88" * 32,
        wait=False,
    ) == {"hash": "zk-10"}
    assert client.verify_proof_and_wait(
        chain_id="chain",
        authority=source,
        fee_payment=FEE_PAYMENT,
        private_key_hex="bb" * 32,
        proof=proof,
        wait=False,
    ) == {"hash": "zk-11"}

    assert [len(draft) for draft, _kwargs in captured] == [1] * 11
    assert captured[0][0].config.metadata == {"purpose": "zk-register"}
    assert captured[0][1]["wait"] is False
    assert captured[1][1]["private_key_hex"] == "22" * 32
    assert captured[10][1]["private_key_hex"] == "bb" * 32


def test_zk_ace_waited_helpers_enrich_receipts_from_asset_metadata() -> None:
    client = ToriiClient("http://torii.example", session=FakeSession([]), max_retries=0)
    asset_definition_id = "7MBRDd8cGFBZkFGdDMwV7S6FPwbw"
    source = account_address(0x63)
    destination = account_address(0x64)
    verifier_key = "stark/fri/sha256-goldilocks:zk_ace_pq_authorization_v0"
    submit_calls: list[dict[str, object]] = []
    metadata_payloads = [
        {
            "metadata": {
                "zk.ace.identity.last": {
                    "identity_commitment": "11" * 32,
                    "policy_hash": "22" * 32,
                }
            }
        },
        {
            "metadata": {
                "zk.ace.transfer.last": {
                    "identity_commitment": "11" * 32,
                    "tx_digest": "33" * 32,
                    "replay_nullifier": "44" * 32,
                    "policy_hash": "55" * 32,
                }
            }
        },
    ]

    def fake_submit(_draft: object, **kwargs: object) -> dict[str, object]:
        submit_calls.append(kwargs)
        return {"hash": f"{len(submit_calls):02x}" * 32}

    client._submit_transaction_draft_result = fake_submit  # type: ignore[method-assign]
    client.get_asset_definition = (  # type: ignore[method-assign]
        lambda _asset_definition_id: metadata_payloads.pop(0)
    )

    registration = client.register_zk_ace_identity_commitment_and_wait(
        chain_id="chain",
        authority=source,
        fee_payment=FEE_PAYMENT,
        private_key_hex="55" * 32,
        asset_definition_id=asset_definition_id,
        identity_commitment="11" * 32,
        policy_hash="22" * 32,
        allowed_accounts=[source],
        verifier_key=verifier_key,
        action_class="transparent_asset_transfer",
        domain_tag="iroha:zk-ace:pq-authorization:v0",
        wait=True,
    )
    assert registration["identity_commitment_state"] == {
        "identity_commitment": "11" * 32,
        "policy_hash": "22" * 32,
        "chain_id": "chain",
        "domain_tag": "iroha:zk-ace:pq-authorization:v0",
        "action_class": "transparent_asset_transfer",
        "verifier_key_id": {
            "backend": "stark/fri/sha256-goldilocks",
            "name": "zk_ace_pq_authorization_v0",
        },
        "allowed_accounts": [source],
        "commitment_status": "active",
        "revoked": False,
        "revocation_status": "not_revoked",
        "rotation_state": "current",
    }

    transfer = client.zk_ace_authorized_transfer_and_wait(
        chain_id="chain",
        authority=source,
        fee_payment=FEE_PAYMENT,
        private_key_hex="88" * 32,
        from_account_id=source,
        to_account_id=destination,
        asset_definition_id=asset_definition_id,
        amount="7",
        identity_commitment="11" * 32,
        tx_digest="33" * 32,
        domain_tag="iroha:zk-ace:pq-authorization:v0",
        action_class="transparent_asset_transfer",
        replay_nullifier="44" * 32,
        policy_hash="55" * 32,
        proof={
            "backend": "stark/fri/sha256-goldilocks",
            "proof_bytes": b"zk-ace-proof",
            "verifying_key_ref": verifier_key,
        },
        wait=True,
    )
    assert transfer["replay_state"] == {
        "identity_commitment": "11" * 32,
        "tx_digest": "33" * 32,
        "replay_nullifier": "44" * 32,
        "policy_hash": "55" * 32,
        "chain_id": "chain",
        "domain_tag": "iroha:zk-ace:pq-authorization:v0",
        "action_class": "transparent_asset_transfer",
        "verifier_key_id": {
            "backend": "stark/fri/sha256-goldilocks",
            "name": "zk_ace_pq_authorization_v0",
        },
        "source_account": source,
        "source_account_allowed": True,
        "replay_status": "fresh",
        "duplicate": False,
        "already_seen": False,
    }
    assert [call["wait"] for call in submit_calls] == [True, True]


def test_zk_ace_transaction_amount_normalizer_matches_proof_builder_boundary() -> None:
    u128_max = str((1 << 128) - 1)
    assert _normalize_positive_u128_literal("00017", "amount") == "17"
    assert _normalize_positive_u128_literal(23, "amount") == "23"
    assert _normalize_positive_u128_literal(u128_max, "amount") == u128_max

    for amount in [
        None,
        True,
        False,
        0,
        -1,
        1.5,
        Decimal("1"),
        "",
        " ",
        "0",
        "-1",
        "+1",
        "1.0",
        "1e3",
        1 << 128,
        str(1 << 128),
        [],
        object(),
    ]:
        with pytest.raises(
            (TypeError, ValueError),
            match="amount must be a positive decimal u128 string",
        ):
            _normalize_positive_u128_literal(amount, "amount")


@pytest.mark.parametrize(
    ("method_name", "kwargs", "error_type", "match"),
    [
        pytest.param(
            "shield_asset_and_wait",
            {
                "asset_definition_id": "7MBRDd8cGFBZkFGdDMwV7S6FPwbw",
                "from_account_id": account_address(0x69),
                "amount": 1,
                "note_commitment": "11" * 32,
                "ephemeral_public_key": "22" * 32,
                "nonce": "33" * 24,
            },
            ValueError,
            "ciphertext",
            id="shield-missing-ciphertext",
        ),
        pytest.param(
            "zk_transfer_prepared_and_wait",
            {
                "asset_definition_id": "7MBRDd8cGFBZkFGdDMwV7S6FPwbw",
                "inputs": ["aa" * 32, "aa" * 32],
                "outputs": ["bb" * 32],
                "proof": {
                    "backend": "halo2/ipa",
                    "proof_bytes": b"proof-bytes",
                    "verifying_key_ref": "halo2/ipa:vk_transfer",
                },
            },
            ValueError,
            "duplicates",
            id="transfer-duplicate-input",
        ),
        pytest.param(
            "zk_transfer_prepared_and_wait",
            {
                "asset_definition_id": "7MBRDd8cGFBZkFGdDMwV7S6FPwbw",
                "inputs": ["aa" * 32],
                "outputs": ["bb" * 32],
                "proof": object(),
            },
            TypeError,
            "proof must be a mapping",
            id="transfer-proof-not-mapping",
        ),
        pytest.param(
            "verify_proof_and_wait",
            {"proof": object()},
            TypeError,
            "proof must be a mapping",
            id="verify-proof-not-mapping",
        ),
        pytest.param(
            "unshield_prepared_and_wait",
            {
                "asset_definition_id": "7MBRDd8cGFBZkFGdDMwV7S6FPwbw",
                "to_account_id": account_address(0x6A),
                "public_amount": 1,
                "inputs": ["aa" * 32],
                "proof": {
                    "proof_bytes": b"proof-bytes",
                    "verifying_key_ref": "halo2/ipa:vk_unshield",
                },
            },
            ValueError,
            "backend",
            id="unshield-missing-proof-backend",
        ),
        pytest.param(
            "register_asset_hidden_zk_pool_and_wait",
            {
                "pool_id": "boi-masp-pool-v1",
                "storage_asset": "7MBRDd8cGFBZkFGdDMwV7S6FPwbw",
                "asset_set_root": "00" * 32,
                "vk_transfer": "halo2/ipa:asset_hidden_transfer_v1",
            },
            ValueError,
            "asset_set_root",
            id="asset-hidden-zero-asset-set-root",
        ),
        pytest.param(
            "asset_hidden_zk_transfer_prepared_and_wait",
            {
                "pool_id": "boi-masp-pool-v1",
                "inputs": ["aa" * 32, "aa" * 32],
                "outputs": ["bb" * 32],
                "proof": {
                    "backend": "halo2/ipa",
                    "proof_bytes": b"proof-bytes",
                    "verifying_key_ref": "halo2/ipa:asset_hidden_transfer_v1",
                },
            },
            ValueError,
            "duplicates",
            id="asset-hidden-duplicate-nullifier",
        ),
        pytest.param(
            "asset_hidden_zk_transfer_prepared_and_wait",
            {
                "pool_id": "boi-masp-pool-v1",
                "inputs": ["aa" * 32],
                "outputs": ["bb" * 32],
                "proof": object(),
            },
            TypeError,
            "proof must be a mapping",
            id="asset-hidden-proof-not-mapping",
        ),
        pytest.param(
            "register_zk_ace_identity_commitment_and_wait",
            {
                "asset_definition_id": "7MBRDd8cGFBZkFGdDMwV7S6FPwbw",
                "identity_commitment": "11" * 32,
                "policy_hash": "22" * 32,
                "allowed_accounts": [account_address(0x6D)],
                "verifier_key": "halo2/ipa:zk_ace_pq_authorization_v0",
            },
            ValueError,
            "stark/fri/sha256-goldilocks",
            id="zk-ace-register-wrong-verifier-backend",
        ),
        pytest.param(
            "zk_ace_authorized_transfer_and_wait",
            {
                "from_account_id": account_address(0x6D),
                "to_account_id": account_address(0x6E),
                "asset_definition_id": "7MBRDd8cGFBZkFGdDMwV7S6FPwbw",
                "amount": 1,
                "identity_commitment": "11" * 32,
                "tx_digest": "22" * 32,
                "domain_tag": "iroha:zk-ace:pq-authorization:v0",
                "action_class": "transparent_asset_transfer",
                "replay_nullifier": "33" * 32,
                "policy_hash": "44" * 32,
                "proof": {
                    "backend": "halo2/ipa",
                    "proof_bytes": b"proof-bytes",
                    "verifying_key_ref": "halo2/ipa:vk_wrong",
                },
            },
            ValueError,
            "stark/fri/sha256-goldilocks",
            id="zk-ace-transfer-wrong-proof-backend",
        ),
        pytest.param(
            "zk_ace_authorized_transfer_and_wait",
            {
                "from_account_id": account_address(0x6D),
                "to_account_id": account_address(0x6E),
                "asset_definition_id": "7MBRDd8cGFBZkFGdDMwV7S6FPwbw",
                "amount": 0,
                "identity_commitment": "11" * 32,
                "tx_digest": "22" * 32,
                "domain_tag": "iroha:zk-ace:pq-authorization:v0",
                "action_class": "transparent_asset_transfer",
                "replay_nullifier": "33" * 32,
                "policy_hash": "44" * 32,
                "proof": {
                    "backend": "stark/fri/sha256-goldilocks",
                    "proof_bytes": b"proof-bytes",
                    "verifying_key_ref": "stark/fri/sha256-goldilocks:zk_ace_pq_authorization_v0",
                },
            },
            ValueError,
            "positive decimal u128",
            id="zk-ace-transfer-zero-amount",
        ),
    ],
)
def test_zk_client_helpers_reject_invalid_inputs_before_submission(
    method_name: str,
    kwargs: dict[str, object],
    error_type: type[Exception],
    match: str,
) -> None:
    client = ToriiClient("http://torii.example", session=FakeSession([]), max_retries=0)
    client._submit_transaction_draft_result = (  # type: ignore[method-assign]
        lambda *_args, **_kwargs: pytest.fail("invalid ZK helper should not submit")
    )

    with pytest.raises(error_type, match=match):
        getattr(client, method_name)(
            chain_id="chain",
            authority=account_address(0x6B),
            fee_payment=FEE_PAYMENT,
            private_key_hex="11" * 32,
            **kwargs,
        )


@pytest.mark.parametrize(
    ("method_name", "kwargs", "error_type", "match"),
    [
        (
            "mint_assets_and_wait",
            {"mints": []},
            ValueError,
            "at least one mint record",
        ),
        (
            "mint_assets_and_wait",
            {"mints": [object()]},
            TypeError,
            r"mints\[0\] must be a mapping",
        ),
        (
            "mint_assets_and_wait",
            {"mints": [{"quantity": "1"}]},
            TypeError,
            r"mints\[0\]\.asset_id",
        ),
        (
            "mint_assets_and_wait",
            {"mints": [{"asset_id": "asset#account"}]},
            TypeError,
            r"mints\[0\]\.quantity is required",
        ),
        (
            "transfer_assets_and_wait",
            {"transfers": []},
            ValueError,
            "at least one transfer record",
        ),
        (
            "transfer_assets_and_wait",
            {"transfers": [object()]},
            TypeError,
            r"transfers\[0\] must be a mapping",
        ),
        (
            "transfer_assets_and_wait",
            {"transfers": [{"quantity": "1", "destination": account_address(0x45)}]},
            TypeError,
            r"transfers\[0\]\.asset_id",
        ),
        (
            "transfer_assets_and_wait",
            {"transfers": [{"asset_id": f'asset#{account_address(0x46)}', "quantity": "1"}]},
            TypeError,
            r"transfers\[0\]\.destination",
        ),
        (
            "transfer_assets_and_wait",
            {
                "transfers": [
                    {
                        "asset_id": f"asset#{account_address(0x47)}",
                        "destination": account_address(0x48),
                    }
                ]
            },
            TypeError,
            r"transfers\[0\]\.quantity is required",
        ),
    ],
)
def test_batch_helpers_reject_invalid_records(
    method_name: str,
    kwargs: dict[str, object],
    error_type: type[Exception],
    match: str,
) -> None:
    client = ToriiClient("http://torii.example", session=FakeSession([]), max_retries=0)
    client._submit_transaction_draft_result = (  # type: ignore[method-assign]
        lambda *_args, **_kwargs: pytest.fail("invalid batch should not submit")
    )
    method = getattr(client, method_name)

    with pytest.raises(error_type, match=match):
        method(
            chain_id="chain",
            authority="authority@is",
            fee_payment=FEE_PAYMENT,
            private_key_hex="11" * 32,
            **kwargs,
        )


@pytest.mark.parametrize(
    ("kwargs", "match"),
    [
        (
            {
                "account_id": "adult@is",
                "permission_name": "CanEnrollFeeSponsorProgram",
            },
            "invalid account id",
        ),
        (
            {"account_id": account_address(0x49), "permission_name": ""},
            "permission name",
        ),
        (
            {
                "account_id": account_address(0x4A),
                "permission_name": "CanEnrollFeeSponsorProgram",
                "permission_payload": object(),
            },
            "JSON",
        ),
    ],
)
def test_permission_helpers_reject_invalid_inputs(
    kwargs: dict[str, object],
    match: str,
) -> None:
    client = ToriiClient("http://torii.example", session=FakeSession([]), max_retries=0)
    client._submit_transaction_draft_result = (  # type: ignore[method-assign]
        lambda *_args, **_kwargs: pytest.fail("invalid permission should not submit")
    )

    with pytest.raises(ValueError, match=match):
        client.grant_account_permission_and_wait(
            chain_id="chain",
            authority="authority@is",
            fee_payment=FEE_PAYMENT,
            private_key_hex="11" * 32,
            **kwargs,
        )
