"""Protocol-v2-only parsing tests for the Torii Sumeragi status model."""

from __future__ import annotations

import copy
import json
from pathlib import Path

import pytest

from iroha_python.client import (
    SumeragiStatusSnapshot,
    SumeragiV2BodyState,
    SumeragiV2GlobalPhase,
    SumeragiV2StatusPhase,
    ToriiClient,
)


def _subject(seed: str = "BLOCK") -> dict[str, str]:
    return {
        "parent_block_hash": f"hash:PARENT#{seed}",
        "block_hash": f"hash:{seed}#0001",
        "payload_hash": f"hash:PAYLOAD#{seed}",
    }


def _prepare_qc(view: int = 3) -> dict[str, object]:
    return {
        "round": {
            "context_id": ["hash:CONTEXT#0001"],
            "height": 15,
            "view": view,
        },
        "phase": {"phase": "prepare", "details": None},
        "subject": _subject(),
        "execution_commitment": {
            "parent_state_root": "hash:PARENT_STATE#0001",
            "post_state_root": "hash:POST_STATE#0001",
            "ordinary_writes_root": "hash:WRITES#0001",
            "topup_anchor_count": 0,
        },
    }


def _healthy_status() -> dict[str, object]:
    prepare_qc = _prepare_qc()
    return {
        "protocol_version": 2,
        "node_fingerprint": "hash:NODE#0001",
        "build_fingerprint": "hash:BUILD#0001",
        "config_fingerprint": "hash:CONFIG#0001",
        "height_context_id": ["hash:CONTEXT#0001"],
        "height": 15,
        "view": 4,
        "phase": {"phase": "prepare", "details": None},
        "leader": 1,
        "locked_prepare_qc": copy.deepcopy(prepare_qc),
        "highest_prepare_qc": copy.deepcopy(prepare_qc),
        "last_timeout_certificate": {
            "round": {
                "context_id": ["hash:CONTEXT#0001"],
                "height": 15,
                "view": 3,
            },
            "highest_prepare_qc": copy.deepcopy(prepare_qc),
            "certificate_hash": "hash:TC#0001",
        },
        "body_state": {"state": "validated", "details": None},
        "pending_persistence_id": 17,
        "last_committed_height": 14,
        "last_committed_subject": _subject("COMMITTED"),
    }


def test_status_parses_authoritative_reducer_state() -> None:
    status = SumeragiStatusSnapshot.from_payload(_healthy_status())

    assert status.protocol_version == 2
    assert status.height_context_id.hash == "hash:CONTEXT#0001"
    assert status.height == 15
    assert status.view == 4
    assert status.phase is SumeragiV2StatusPhase.PREPARE
    assert status.body_state is SumeragiV2BodyState.VALIDATED
    assert status.locked_prepare_qc is not None
    assert status.locked_prepare_qc.phase is SumeragiV2GlobalPhase.PREPARE
    assert status.locked_prepare_qc.round.view == 3
    assert status.last_timeout_certificate is not None
    assert status.last_timeout_certificate.certificate_hash == "hash:TC#0001"
    assert status.pending_persistence_id == 17
    assert status.last_committed_subject is not None
    assert status.last_committed_subject.block_hash == "hash:COMMITTED#0001"


def test_status_parses_rust_generated_canonical_json_fixture() -> None:
    fixture = (
        Path(__file__).resolve().parents[3]
        / "fixtures"
        / "sumeragi_v2"
        / "status_v2.json"
    )
    payload = json.loads(fixture.read_text(encoding="utf-8"))

    status = SumeragiStatusSnapshot.from_payload(payload)

    assert status.protocol_version == 2
    assert status.phase is SumeragiV2StatusPhase.PREPARE
    assert status.body_state is SumeragiV2BodyState.VALIDATED


def test_status_allows_genesis_without_optional_certificates() -> None:
    payload = _healthy_status()
    payload.update(
        {
            "height": 0,
            "view": 0,
            "phase": {"phase": "awaiting_proposal", "details": None},
            "body_state": {"state": "missing", "details": None},
            "last_committed_height": 0,
            "last_committed_subject": None,
            "pending_persistence_id": None,
            "locked_prepare_qc": None,
            "highest_prepare_qc": None,
            "last_timeout_certificate": None,
        }
    )

    status = SumeragiStatusSnapshot.from_payload(payload)

    assert status.phase is SumeragiV2StatusPhase.AWAITING_PROPOSAL
    assert status.body_state is SumeragiV2BodyState.MISSING
    assert status.last_committed_subject is None


@pytest.mark.parametrize(
    ("mutate", "error"),
    [
        (lambda payload: payload.update(protocol_version=1), "expected 2"),
        (
            lambda payload: payload.update(pending_rbc={"sessions": 0}),
            "unsupported fields: pending_rbc",
        ),
        (
            lambda payload: payload.update(lane_relay_envelopes=[]),
            "unsupported fields: lane_relay_envelopes",
        ),
        (
            lambda payload: payload.update(
                phase={"phase": "Prepare", "details": None}
            ),
            "unknown variant",
        ),
        (
            lambda payload: payload.update(
                phase={"phase": "prepare", "details": {}}
            ),
            "null `details`",
        ),
        (
            lambda payload: payload.update(last_committed_height=16),
            "exceeds sumeragi.height",
        ),
        (
            lambda payload: payload.update(pending_persistence_id=0),
            "must be positive",
        ),
        (
            lambda payload: payload["locked_prepare_qc"].update(
                phase={"phase": "commit", "details": None}
            ),
            "must reference a PrepareQC",
        ),
        (
            lambda payload: payload["locked_prepare_qc"][
                "execution_commitment"
            ].update(topup_anchor_count=1),
            "presence must match",
        ),
        (
            lambda payload: payload["highest_prepare_qc"]["round"].update(view=5),
            "comes from a future view",
        ),
        (
            lambda payload: payload["locked_prepare_qc"]["round"].update(view=4),
            "must not be newer than",
        ),
        (
            lambda payload: payload["last_timeout_certificate"]["round"].update(view=4),
            "must certify a preceding view",
        ),
        (
            lambda payload: payload["last_timeout_certificate"][
                "highest_prepare_qc"
            ]["round"].update(view=4),
            "later view than the timeout certificate",
        ),
        (
            lambda payload: payload.update(last_committed_subject=None),
            "required after the first commit",
        ),
    ],
)
def test_status_rejects_malformed_or_legacy_state(mutate, error: str) -> None:
    payload = _healthy_status()
    mutate(payload)

    with pytest.raises((TypeError, ValueError), match=error):
        SumeragiStatusSnapshot.from_payload(payload)


def test_first_release_client_omits_retired_global_rbc_and_collector_routes() -> None:
    for method in (
        "get_sumeragi_collectors",
        "get_sumeragi_collectors_typed",
        "get_sumeragi_rbc",
        "get_sumeragi_rbc_typed",
        "get_sumeragi_rbc_sessions",
        "get_sumeragi_rbc_sessions_typed",
        "get_sumeragi_rbc_delivered",
        "get_sumeragi_rbc_delivered_typed",
        "find_sumeragi_rbc_sampling_candidate",
        "find_sumeragi_rbc_sampling_candidate_typed",
        "request_sumeragi_rbc_sample",
        "request_sumeragi_rbc_sample_typed",
    ):
        assert not hasattr(ToriiClient, method), method
