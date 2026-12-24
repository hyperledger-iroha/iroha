"""Private Kaigi proving over the fixture that every SDK shares."""

from __future__ import annotations

import base64
import json
import os
import pickle
from pathlib import Path
from typing import Any

import pytest

from iroha_python import (
    KaigiBlindingV1,
    KaigiCallStateV1,
    KaigiIdV1,
    KaigiInstructionWireV1,
    KaigiPrivateCallsV1,
    KaigiProofArtifactsV1,
    KaigiProofErrorCodeV1,
    KaigiProofErrorV1,
    KaigiProofOutputsV1,
    KaigiProofsV1,
    KaigiStaleStateV1,
    KaigiStatementV1,
    NetworkId,
)
from iroha_python.kaigi_private import _native

_FIXTURE: dict[str, Any] = json.loads(
    (Path(__file__).parents[3] / "fixtures/kaigi/private_proofs_v1.json").read_text("utf-8")
)
_CASES: dict[str, dict[str, Any]] = {case["name"]: case for case in _FIXTURE["cases"]}
_NETWORK = NetworkId.from_bytes(bytes.fromhex(_FIXTURE["network_id"]))
_CALL = KaigiIdV1(_FIXTURE["domain_id"], _FIXTURE["call_name"])


def _hex(name: str, holder: dict[str, Any] = _FIXTURE) -> bytes:
    return bytes.fromhex(holder[name])


def _outputs(case: dict[str, Any]) -> KaigiProofOutputsV1:
    return KaigiProofOutputsV1(
        _hex("commitment", case), _hex("nullifier", case), _hex("pre_roster_root", case)
    )


def _blinding(case: str) -> KaigiBlindingV1:
    return KaigiBlindingV1(
        _hex("participant_blinding" if case in ("join", "leave") else "host_blinding")
    )


def _key_hash(case: str) -> bytes:
    return _hex("usage_key_hash" if case == "usage" else "authorization_key_hash")


def _member(**changes: Any) -> KaigiCallStateV1:
    values: dict[str, Any] = {
        "network_id": _NETWORK,
        "call_id": _CALL,
        "host_id": _FIXTURE["host_id"],
        "subject_id": _FIXTURE["participant_id"],
        "participation_sequence": _FIXTURE["participation_sequence"],
        "authorization_root": _hex("pre_roster_root", _CASES["end"]),
        "segment_index": _FIXTURE["segment_index"],
    }
    return KaigiCallStateV1(**{**values, **changes})


def _joined() -> KaigiCallStateV1:
    return _member(active_commitment=_hex("commitment", _CASES["join"]))


def _host() -> KaigiCallStateV1:
    return _member(
        subject_id=_FIXTURE["host_id"],
        participation_sequence=0,
        active_commitment=_hex("commitment", _CASES["create"]),
    )


def _statements() -> dict[str, KaigiStatementV1]:
    return {
        "create": KaigiStatementV1.host_create(_NETWORK, _CALL, _FIXTURE["host_id"]),
        "join": KaigiStatementV1.join(_member()),
        "leave": KaigiStatementV1.leave(_joined()),
        "end": KaigiStatementV1.host_end(_host()),
        "usage": KaigiStatementV1.usage(
            _host(), duration_ms=_FIXTURE["duration_ms"], billed_gas=_FIXTURE["billed_gas"]
        ),
    }


def _build(case: str, blinding: KaigiBlindingV1) -> KaigiInstructionWireV1:
    if case == "create":
        return KaigiPrivateCallsV1.create(_NETWORK, _CALL, _FIXTURE["host_id"], blinding)
    if case == "join":
        return KaigiPrivateCallsV1.join(_member(), blinding)
    if case == "leave":
        return KaigiPrivateCallsV1.leave(
            _joined(), blinding, participant=_FIXTURE["successor_id"]
        )
    if case == "end":
        return KaigiPrivateCallsV1.end(_host(), blinding, ended_at_ms=_FIXTURE["ended_at_ms"])
    return KaigiPrivateCallsV1.record_usage(
        _host(),
        blinding,
        duration_ms=_FIXTURE["duration_ms"],
        billed_gas=_FIXTURE["billed_gas"],
    )


@pytest.mark.parametrize("case", _CASES)
def test_statements_outputs_and_proofs_match_the_shared_fixture(case: str) -> None:
    statement = _statements()[case]
    assert statement.frame == base64.b64decode(_CASES[case]["statement"])
    outputs = _outputs(_CASES[case])
    with _blinding(case) as blinding:
        assert KaigiProofsV1.derive(statement, blinding) == outputs
    artifacts = KaigiProofArtifactsV1(outputs, base64.b64decode(_CASES[case]["proof"]))
    KaigiProofsV1.verify(statement, artifacts, _key_hash(case))


@pytest.mark.parametrize("case", _CASES)
def test_builders_encode_the_fixture_instruction_around_a_fresh_proof(
    case: str, monkeypatch: pytest.MonkeyPatch
) -> None:
    statement = _statements()[case]
    outputs = _outputs(_CASES[case])
    with _blinding(case) as blinding:
        built = _build(case, blinding).to_norito_bytes()
    directory = os.environ.get("IROHA_KAIGI_PROOF_OUTPUT_DIR")
    if directory:
        Path(directory, f"python-{case}.norito").write_bytes(built)
    # The proof is randomized; every other byte is fixed, so replace only the proof.
    proof = base64.b64decode(_CASES[case]["proof"])
    fixed = KaigiProofArtifactsV1(outputs, proof)
    fresh: list[KaigiProofArtifactsV1] = []
    prove = KaigiProofsV1.prove

    def replaced(proven: KaigiStatementV1, opening: KaigiBlindingV1) -> KaigiProofArtifactsV1:
        assert proven == statement
        fresh.append(prove(proven, opening))
        return fixed

    monkeypatch.setattr(KaigiProofsV1, "prove", staticmethod(replaced))
    with _blinding(case) as blinding:
        assert _build(case, blinding).to_norito_bytes() == base64.b64decode(
            _CASES[case]["instruction"]
        )
    assert fresh[0].outputs == outputs
    assert fresh[0].proof != proof
    KaigiProofsV1.verify(statement, fresh[0], _key_hash(case))


@pytest.mark.parametrize(
    "negative", _FIXTURE["negatives"], ids=lambda entry: f"{entry['case']}-{entry['name']}"
)
def test_every_fixture_negative_is_refused_with_its_code(negative: dict[str, Any]) -> None:
    case = _CASES[negative["case"]]

    def part(name: str, original: bytes) -> bytes:
        return base64.b64decode(negative[name]) if name in negative else original

    outputs = _outputs(case)
    with pytest.raises(KaigiProofErrorV1) as refused:
        _native(
            "verify_kaigi_artifacts_v1",
            part("statement", base64.b64decode(case["statement"])),
            part("outputs", outputs.commitment + outputs.nullifier + outputs.pre_roster_root)
            + part("proof", base64.b64decode(case["proof"])),
            part("key_hash", _key_hash(negative["case"])),
        )
    assert refused.value.code == negative["code"]
    assert str(refused.value)


def test_key_hashes_name_the_two_fixed_circuits() -> None:
    assert KaigiProofsV1.verifying_key_hashes() == (
        _hex("authorization_key_hash"),
        _hex("usage_key_hash"),
    )


def test_blindings_are_owned_redacted_and_cleared() -> None:
    with KaigiBlindingV1.generate() as first, KaigiBlindingV1.generate() as second:
        copy = first.export_copy()
        assert len(copy) == 32 and copy != second.export_copy()
        assert copy.hex() not in repr(first) and "REDACTED" in repr(first)
        with KaigiBlindingV1(copy) as restored:
            copy[:] = bytes(32)
            assert restored.export_copy() == first.export_copy()
        with pytest.raises(TypeError):
            pickle.dumps(first)
        owned = first._borrow()
    assert owned == bytes(32)
    with pytest.raises(ValueError, match="closed"):
        first.export_copy()
    for size in (0, 31, 33):
        with pytest.raises(KaigiProofErrorV1) as refused:
            KaigiBlindingV1(bytes(size))
        assert refused.value.code is KaigiProofErrorCodeV1.INVALID_INPUT


@pytest.mark.parametrize("value", [bytes(32), b"\xff" * 32], ids=["zero", "non_canonical"])
def test_native_code_refuses_an_unusable_blinding(value: bytes) -> None:
    with KaigiBlindingV1(value) as blinding, pytest.raises(KaigiProofErrorV1) as refused:
        KaigiProofsV1.derive(_statements()["create"], blinding)
    assert refused.value.code is KaigiProofErrorCodeV1.INVALID_INPUT


@pytest.mark.parametrize(
    ("case", "stored"),
    [("leave", "activeCommitment"), ("end", "hostCommitment"), ("usage", "hostCommitment")],
)
def test_a_wrong_blinding_fails_before_proving(case: str, stored: str) -> None:
    with KaigiBlindingV1(_hex("wrong_blinding")) as blinding:
        with pytest.raises(KaigiProofErrorV1, match=stored) as refused:
            _build(case, blinding)
    assert refused.value.code is KaigiProofErrorCodeV1.BLINDING_MISMATCH


def test_state_that_cannot_support_the_action_is_refused() -> None:
    attempts = (
        lambda: KaigiStatementV1.join(_joined()),
        lambda: KaigiStatementV1.leave(_member()),
        lambda: KaigiStatementV1.host_end(_joined()),
        lambda: KaigiStatementV1.usage(_joined(), duration_ms=1, billed_gas=0),
        lambda: KaigiStatementV1.host_end(
            _member(subject_id=_FIXTURE["host_id"], participation_sequence=0)
        ),
    )
    for attempt in attempts:
        with pytest.raises(KaigiProofErrorV1) as refused:
            attempt()
        assert refused.value.code is KaigiProofErrorCodeV1.INVALID_STATEMENT


def _participation(**changes: Any) -> dict[str, Any]:
    return {
        "call_id": f"{_FIXTURE['domain_id']}:{_FIXTURE['call_name']}",
        "privacy_mode": "private",
        "status": "active",
        "expires_at_ms": 1,
        "is_host": False,
        "active": True,
        "admission_granted": False,
        "original_account_id": _FIXTURE["participant_id"],
        "host_account_id": _FIXTURE["host_id"],
        "sequence": _FIXTURE["participation_sequence"],
        "active_commitment_hex": _CASES["join"]["commitment"],
        "roster_root_hex": _CASES["end"]["pre_roster_root"],
        "segments_recorded": _FIXTURE["segment_index"],
        **changes,
    }


def test_participation_becomes_call_state() -> None:
    assert KaigiCallStateV1.from_participation(_NETWORK, _participation()) == _joined()
    invited = _participation()
    del invited["host_account_id"], invited["active_commitment_hex"]
    host_id = _FIXTURE["host_id"]
    assert (
        KaigiCallStateV1.from_participation(_NETWORK, invited, host_id=host_id) == _member()
    )
    refused = (
        (invited, None),
        (_participation(), _FIXTURE["successor_id"]),
        (_participation(status="ended"), None),
        (_participation(privacy_mode="transparent"), None),
        ({"call_id": invited["call_id"]}, host_id),
        (_participation(call_id="room"), None),
        (_participation(sequence="1"), None),
        (_participation(sequence=None), None),
        (_participation(segments_recorded=1 << 32), None),
        (_participation(roster_root_hex="00"), None),
        (_participation(roster_root_hex="AB" * 32), None),
        (_participation(active_commitment_hex="zz"), None),
        (_participation(host_account_id="host"), None),
    )
    for participation, supplied in refused:
        with pytest.raises(KaigiProofErrorV1) as error:
            KaigiCallStateV1.from_participation(_NETWORK, participation, host_id=supplied)
        assert error.value.code is KaigiProofErrorCodeV1.INVALID_STATEMENT


def test_stale_rejections_are_a_retry_signal() -> None:
    root = _FIXTURE["stale_roster_root_error"]
    usage = _FIXTURE["stale_usage_context_error"]
    assert KaigiStaleStateV1.from_rejection(f"Invalid: {root}.") is KaigiStaleStateV1.ROSTER_ROOT
    assert (
        KaigiStaleStateV1.from_rejection(RuntimeError(usage)) is KaigiStaleStateV1.USAGE_CONTEXT
    )
    failure = RuntimeError("submission failed")
    failure.__cause__ = ValueError(root)
    assert KaigiStaleStateV1.from_rejection(failure) is KaigiStaleStateV1.ROSTER_ROOT
    failure.__cause__ = None
    assert KaigiStaleStateV1.from_rejection(failure) is None
    assert KaigiStaleStateV1.from_rejection("proof verification failed") is None
