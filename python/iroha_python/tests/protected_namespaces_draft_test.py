"""Drafting the protected contract namespaces through ``POST /v1/gov/protected-namespaces``."""

from __future__ import annotations

import dataclasses
import json
from pathlib import Path
from typing import Any

import pytest

from iroha_python import ProtectedNamespacesDraft
from iroha_python.client import OperatorSigningContext, ToriiClient
from iroha_python.crypto import Ed25519KeyPair, NetworkId

from .helpers import RecordingSession, StubResponse

# The Torii contract test asserts that the real handler answers with exactly this draft.
PROTECTED_DRAFT = json.loads(
    (
        Path(__file__).resolve().parents[3]
        / "fixtures/governance/protected_namespaces_draft_v1.json"
    ).read_text(encoding="utf-8")
)


def _operator_client(session: RecordingSession) -> ToriiClient:
    key_pair = Ed25519KeyPair.from_private_key(bytes([0x0B]) * 32)
    return ToriiClient(
        "https://node.test",
        session=session,
        operator_signing_context=OperatorSigningContext(
            NetworkId.from_bytes(bytes([0xA5]) * 32), key_pair
        ),
    )


def test_draft_protected_namespaces_signs_as_operator_and_returns_the_full_draft() -> None:
    session = RecordingSession(StubResponse(payload=PROTECTED_DRAFT["response"]))
    draft = _operator_client(session).draft_protected_namespaces(["apps", "system"])

    assert isinstance(draft, ProtectedNamespacesDraft)
    assert dataclasses.asdict(draft) == PROTECTED_DRAFT["response"]
    (call,) = session.calls
    assert call["method"] == "POST"
    assert call["url"] == "https://node.test/v1/gov/protected-namespaces"
    assert json.loads(call["data"]) == PROTECTED_DRAFT["request"]
    headers = {name.lower() for name in call["headers"]}
    for part in ("public-key", "timestamp-ms", "nonce", "signature"):
        assert f"x-iroha-operator-{part}" in headers


def test_draft_protected_namespaces_refuses_a_draft_for_another_list() -> None:
    session = RecordingSession(StubResponse(payload=PROTECTED_DRAFT["response"]))
    with pytest.raises(RuntimeError, match="does not match the requested list"):
        _operator_client(session).draft_protected_namespaces(["apps", "systen"])


def test_draft_protected_namespaces_checks_the_signable_payload_for_the_authority() -> None:
    signable = PROTECTED_DRAFT["signable"]
    response = {
        **PROTECTED_DRAFT["response"],
        "signable_transaction_b64": signable["signable_transaction_b64"],
    }
    session = RecordingSession(StubResponse(payload=response))
    draft = _operator_client(session).draft_protected_namespaces(
        ["apps", "system"], authority=signable["authority"]
    )
    assert dataclasses.asdict(draft) == response

    session = RecordingSession(StubResponse(payload=response))
    key_pair = Ed25519KeyPair.from_private_key(bytes([0x0B]) * 32)
    other_network = ToriiClient(
        "https://node.test",
        session=session,
        operator_signing_context=OperatorSigningContext(
            NetworkId.from_bytes(bytes([0x5B]) * 32), key_pair
        ),
    )
    with pytest.raises(RuntimeError, match="does not match the requested domain"):
        other_network.draft_protected_namespaces(
            ["apps", "system"], authority=signable["authority"]
        )


def test_draft_protected_namespaces_rejects_a_response_that_reports_an_applied_change() -> None:
    session = RecordingSession(StubResponse(payload={"ok": True, "applied": 2}))
    with pytest.raises(RuntimeError, match="exactly the draft fields"):
        _operator_client(session).draft_protected_namespaces(["apps", "system"])


@pytest.mark.parametrize("namespace", ["", " system", "system ", "system namespace", "systèm", 7])
def test_protected_namespaces_require_exact_ascii_tokens_before_dispatch(
    namespace: Any,
) -> None:
    session = RecordingSession(StubResponse(payload=PROTECTED_DRAFT["response"]))
    with pytest.raises((TypeError, ValueError), match="namespaces"):
        _operator_client(session).draft_protected_namespaces([namespace])

    assert session.calls == []


def test_draft_protected_namespaces_requires_an_operator_signer_before_dispatch() -> None:
    session = RecordingSession(StubResponse(payload=PROTECTED_DRAFT["response"]))
    with pytest.raises(ValueError, match="operator_signing_context"):
        ToriiClient("https://node.test", session=session).draft_protected_namespaces(["apps"])
    assert session.calls == []
