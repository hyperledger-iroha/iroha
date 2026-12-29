"""Canonical governance request checks used by compiled CLI smoke tests."""

from __future__ import annotations

import base64
import dataclasses
import json
import runpy
from pathlib import Path
from typing import Any

import pytest
import requests
from client_test_support import canonical_hash, torii_package_root
from iroha_torii_client import ProtectedNamespacesDraft, ToriiClient, ToriiOperatorSigningContext
from iroha_torii_client import client as torii_client
from iroha_torii_client.mock import _canonical_hash, _MockState

OWNER = "soraQｺK1ｽevヰhﾄヰKｱCﾀpFﾊsｾW3mヱSPJﾚqｦﾖｾB2ﾉｿWeﾔﾊhpﾒfQqﾓｷScｺｽｶdﾜﾖｽﾇﾂYQFBX1"
CONTRACT_ADDRESS = "irohac1qyqqqqqqqqqqqq95fes93ygegsv5enq9mqsz6x4lv4vp9gg4yxgjw"
# The Torii contract test asserts that the real handler answers with exactly this draft.
PROTECTED_DRAFT = json.loads(
    (
        Path(__file__).resolve().parents[3]
        / "fixtures/governance/protected_namespaces_draft_v1.json"
    ).read_text(encoding="utf-8")
)


@pytest.mark.parametrize(
    ("field", "attribute", "entry"),
    [
        ("gov_contracts", "gov_contracts", "gov_contracts"),
        ("manifests", "contract_manifests", "manifest"),
        ("code_bytes", "contract_code_bytes", "code_bytes"),
        ("proposals", "gov_proposals", "proposal"),
        ("locks", "gov_locks", "locks"),
        ("tallies", "gov_tallies", "tally"),
    ],
)
def test_mock_fixture_maps_validate_before_replacing_state(
    field: str, attribute: str, entry: str
) -> None:
    state = _MockState()
    artifact = field in ("manifests", "code_bytes")
    key = "7/" + "ab" * 32 if artifact else "MixedCase"
    state._gov_config(json.dumps({field: {key: {"value": 1}}}).encode())
    expected = {key.lower() if field == "proposals" else key: {"value": 1}}
    assert getattr(state, attribute) == expected

    for invalid, label in [([], field), ({"bad": 1}, f"{entry} entry")]:
        with pytest.raises(ValueError, match=f"^{label} must be an object$"):
            state._gov_config(json.dumps({field: invalid}).encode())
        assert getattr(state, attribute) == expected
    if artifact:
        with pytest.raises(ValueError, match="artifact fixture key"):
            state._gov_config(json.dumps({field: {"bad": {}}}).encode())
    state._gov_config(json.dumps({field: None}).encode())
    assert getattr(state, attribute) == {}


def test_mock_unlock_stats_coerce_fixture_values_and_restore_defaults() -> None:
    state = _MockState()
    defaults = state._gov_unlock_stats().body
    state._gov_config(
        b'{"unlock_stats":{"height_current":" 7 ","expired_locks_now":2.5,'
        b'"referenda_with_expired":true,"last_sweep_height":" "}}'
    )
    assert json.loads(state._gov_unlock_stats().body) == {
        "height_current": 7,
        "expired_locks_now": 2,
        "referenda_with_expired": 1,
        "last_sweep_height": 0,
    }
    with pytest.raises(ValueError, match="unlock_stats.height_current must be an integer"):
        state._gov_config(b'{"unlock_stats":{"height_current":null}}')
    state._gov_config(b"{}")
    assert state._gov_unlock_stats().body == defaults


def test_proposal_mock_requires_the_canonical_operator_field() -> None:
    state = _MockState()
    payload = {
        "proposal_operator": OWNER,
        "contract_address": CONTRACT_ADDRESS,
        "abi_version": 1,
        "code_hash": "11" * 32,
        "abi_hash": "22" * 32,
    }
    assert state._gov_propose_deploy(json.dumps(payload).encode()).status == 200

    missing = dict(payload)
    del missing["proposal_operator"]
    with pytest.raises(ValueError, match="proposal_operator is required"):
        state._gov_propose_deploy(json.dumps(missing).encode())
    with pytest.raises(ValueError, match="unknown field"):
        state._gov_propose_deploy(json.dumps({**payload, "chain_id": "retired"}).encode())


@pytest.mark.parametrize("mode", ["plain", "zk"])
def test_ballot_mock_binds_every_expected_request_field(mode: str) -> None:
    payload = {
        "authority": OWNER,
        "network_id": _canonical_hash(0xA5),
        "owner": OWNER,
        "amount": "700",
        "duration_blocks": 256,
        "direction": "Nay",
    }
    if mode == "zk":
        payload.update(election_id="ref-test", backend="halo2/ipa", envelope_b64="AAA=")
    else:
        payload["referendum_id"] = "ref-test"
    state = _MockState()
    state._gov_config(json.dumps({
        "referenda": [{
            "id": "ref-test",
            "referendum": {"id": "ref-test", "mode": mode},
            f"ballot_{mode}_request": payload,
            f"ballot_{mode}_response": {"ok": True},
        }],
    }).encode())
    endpoint = state._gov_ballot_zk_v1 if mode == "zk" else state._gov_ballot_plain
    assert endpoint(json.dumps(payload).encode()).status == 200
    for changed in [
        {**payload, "network_id": _canonical_hash(0xA7)},
        {**payload, "authority": "another-authority"},
        {**payload, "amount": "701"},
        {**payload, "chain_id": "retired"},
    ]:
        with pytest.raises(ValueError, match="exact configured request|unknown field"):
            endpoint(json.dumps(changed).encode())
    missing_network = dict(payload)
    del missing_network["network_id"]
    with pytest.raises(ValueError, match="exact configured request|network_id"):
        endpoint(json.dumps(missing_network).encode())


class _DraftAdapter(requests.adapters.HTTPAdapter):
    def __init__(self, payload: Any) -> None:
        super().__init__()
        self.payload = payload
        self.sent: list[requests.PreparedRequest] = []

    def send(self, request: requests.PreparedRequest, **_kwargs: Any) -> requests.Response:
        self.sent.append(request)
        response = requests.Response()
        response.status_code = 200
        response.url = str(request.url)
        response.request = request
        response._content = json.dumps(self.payload).encode("utf-8")
        response.headers["Content-Type"] = "application/json"
        return response


def _operator_client(payload: Any) -> tuple[ToriiClient, _DraftAdapter]:
    adapter = _DraftAdapter(payload)
    session = requests.Session()
    session.trust_env = False
    session.mount("https://", adapter)
    context = ToriiOperatorSigningContext(
        network_id=canonical_hash(0xA5),
        public_key="ed0120" + "66" * 32,
        signer=lambda _message: bytes([0x55]) * 64,
    )
    client = ToriiClient("https://node.test", session=session, operator_signing_context=context)
    return client, adapter


def test_protected_namespaces_mock_drafts_like_torii_without_changing_the_policy() -> None:
    state = _MockState()
    before = state._gov_protected_get().body
    response = state._gov_protected_set(json.dumps(PROTECTED_DRAFT["request"]).encode())
    assert json.loads(response.body) == PROTECTED_DRAFT["response"]
    assert state._gov_protected_get().body == before
    for invalid in ([""], [" apps"], ["apps", "apps"], ["syst\u00e8m"]):
        with pytest.raises(ValueError, match="namespace"):
            state._gov_protected_set(json.dumps({"namespaces": invalid}).encode())


def test_draft_protected_namespaces_signs_as_operator_and_returns_the_full_draft() -> None:
    client, adapter = _operator_client(PROTECTED_DRAFT["response"])
    draft = client.draft_protected_namespaces(["apps", "system"])
    assert isinstance(draft, ProtectedNamespacesDraft)
    assert dataclasses.asdict(draft) == PROTECTED_DRAFT["response"]
    (request,) = adapter.sent
    assert request.method == "POST"
    assert request.url == "https://node.test/v1/gov/protected-namespaces"
    assert json.loads(request.body or b"") == PROTECTED_DRAFT["request"]
    for part in ("public-key", "timestamp-ms", "nonce", "signature"):
        assert request.headers[f"x-iroha-operator-{part}"]


def test_mock_drafts_without_the_sdk_package() -> None:
    # The CLI smoke tests start the file itself, and the pipeline tests load it by path.
    path = torii_package_root() / "mock.py"
    standalone = runpy.run_path(str(path), run_name="standalone_torii_mock")
    response = standalone["_MockState"]()._gov_protected_set(
        json.dumps(PROTECTED_DRAFT["request"]).encode()
    )
    assert json.loads(response.body) == PROTECTED_DRAFT["response"]


def test_draft_protected_namespaces_refuses_a_draft_for_another_list() -> None:
    client, _adapter = _operator_client(PROTECTED_DRAFT["response"])
    for other in (["apps", "systen"], ["system", "apps"], ["*", "system"]):
        with pytest.raises(RuntimeError, match="does not match the requested list"):
            client.draft_protected_namespaces(other)


def test_draft_protected_namespaces_returns_a_signable_payload_for_the_named_authority() -> None:
    signable = PROTECTED_DRAFT["signable"]
    payload = signable["signable_transaction_b64"]
    assert signable["authority"] == OWNER
    client, adapter = _operator_client(
        {**PROTECTED_DRAFT["response"], "signable_transaction_b64": payload}
    )
    draft = client.draft_protected_namespaces(["apps", "system"], authority=OWNER)
    assert draft.signable_transaction_b64 == payload
    assert json.loads(adapter.sent[0].body or b"")["authority"] == OWNER


def _signable_draft(payload: bytes, monkeypatch: pytest.MonkeyPatch) -> ProtectedNamespacesDraft:
    """Check ``payload`` as the answer to a request that names ``OWNER``.

    The archive of ``OWNER`` comes from the fixture, which the Rust client test
    pins, because parsing the address needs the native wheel.
    """

    pinned = base64.b64decode(PROTECTED_DRAFT["signable"]["signable_transaction_b64"])
    owner = torii_client._transaction_payload_bindings(pinned).authority
    monkeypatch.setattr(torii_client, "_multisig_account_id_archive", lambda _account: owner)
    return ProtectedNamespacesDraft.from_payload(
        {
            **PROTECTED_DRAFT["response"],
            "signable_transaction_b64": base64.b64encode(payload).decode("ascii"),
        },
        {**PROTECTED_DRAFT["request"], "authority": OWNER},
        network_id=bytes([0xA5]) * 32,
    )


def test_signable_payload_is_accepted_when_it_carries_exactly_the_request(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    pinned = base64.b64decode(PROTECTED_DRAFT["signable"]["signable_transaction_b64"])
    draft = _signable_draft(pinned, monkeypatch)
    assert base64.b64decode(draft.signable_transaction_b64 or "") == pinned


@pytest.mark.parametrize(
    ("changed", "value"),
    [
        ("domain", (0).to_bytes(4, "little") + b"\x20" + bytes([0x5B]) * 32),
        ("authority", (50).to_bytes(8, "little") + bytes(50)),
        ("executable", (0).to_bytes(4, "little") + b"\x08" + bytes(8)),
        ("fee_payment", (1).to_bytes(4, "little") + b"\x00"),
        ("metadata", (1).to_bytes(8, "little")),
        ("attachments", b"\x01"),
    ],
    ids=lambda value: value if isinstance(value, str) else "",
)
def test_signable_payload_is_refused_when_any_checked_part_differs(
    changed: str, value: bytes, monkeypatch: pytest.MonkeyPatch
) -> None:
    pinned = base64.b64decode(PROTECTED_DRAFT["signable"]["signable_transaction_b64"])
    parts = dataclasses.asdict(torii_client._transaction_payload_bindings(pinned))
    parts["creation_time_ms"] = parts["creation_time_ms"].to_bytes(8, "little")
    assert torii_client._multisig_norito_struct(parts.values()) == pinned
    assert parts[changed] != value
    payload = torii_client._multisig_norito_struct({**parts, changed: value}.values())
    with pytest.raises(RuntimeError, match=f"does not match the requested {changed}"):
        _signable_draft(payload, monkeypatch)


def test_draft_protected_namespaces_checks_the_request_before_dispatch() -> None:
    client, adapter = _operator_client(PROTECTED_DRAFT["response"])
    for invalid in ("apps", [""], [" apps"], ["app space"], ["apps", "apps"], ["syst\u00e8m"], [7]):
        with pytest.raises((TypeError, ValueError), match="namespaces"):
            client.draft_protected_namespaces(invalid)
    unsigned = ToriiClient("https://node.test")
    with pytest.raises(ValueError, match="ToriiOperatorSigningContext"):
        unsigned.draft_protected_namespaces(["apps"])
    assert adapter.sent == []


@pytest.mark.parametrize(
    "change",
    [
        {"applied": 2},
        {"submitted": True},
        {"namespace_count": 1},
        {"tx_instructions": []},
        {"tx_instructions": PROTECTED_DRAFT["response"]["tx_instructions"] * 2},
        {"tx_instructions": [{"wire_id": "iroha.mint", "payload_hex": "00"}]},
        {"signable_transaction_b64": "AA=="},
    ],
)
def test_draft_protected_namespaces_rejects_any_other_response(change: dict[str, Any]) -> None:
    client, _adapter = _operator_client({**PROTECTED_DRAFT["response"], **change})
    with pytest.raises(RuntimeError, match="protected namespaces draft response"):
        client.draft_protected_namespaces(["apps", "system"])
