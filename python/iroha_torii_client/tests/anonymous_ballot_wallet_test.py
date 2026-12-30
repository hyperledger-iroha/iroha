"""Native enrollment and disclosure using public Parliament fixtures and temporary local custody."""

import base64
import json
from pathlib import Path
from tempfile import TemporaryDirectory
from unittest.mock import patch

import pytest
from iroha_torii_client import (
    AnonymousBallotJobV1,
    AnonymousBallotWalletV1,
    AnonymousCredentialDraftV1,
    ToriiClient,
)
from iroha_torii_client.anonymous_ballot_wallet import _envelope, _registration
from sumeragi_exact_json_test_support import RecordingSession

_DIR = Path(__file__).resolve().parents[3] / "fixtures/governance/anonymous_ballot_http_v1"


@pytest.fixture()
def enrollment():
    inputs = json.loads((_DIR / "wallet.json").read_text(encoding="utf-8"))
    with TemporaryDirectory() as root:
        directory = Path(root) / "seat"
        network = inputs["network"]
        yield (
            directory,
            network,
            {
                "account": inputs["account"],
                "assignment": inputs["assignment"],
                "body": (_DIR / "body.nrt").read_bytes(),
            },
        )


def test_native_wallet_matches_the_signed_draft_boundary_and_reopens_the_same_seat(enrollment):
    directory, network, request = enrollment
    wallet = AnonymousBallotWalletV1(directory, network=network)
    job = wallet.start_registration(**request)
    assert isinstance(job, AnonymousBallotJobV1)
    draft = job.finish()
    assert isinstance(draft, AnonymousCredentialDraftV1)
    assert draft.expected_frame == (directory / "registration.nrt").read_bytes()
    assert set(draft.instruction) == {
        "governance_attempt_id",
        "election_attempt_id",
        "registration",
    }
    registration = draft.instruction["registration"]
    assert set(registration) == {"proof", "commitment", "authorization"}
    assert len(base64.b64decode(registration["proof"], validate=True)) == 160_148
    assert not job.cancel()
    with pytest.raises(RuntimeError):
        job.finish()

    # Use the actual draft validator and verify both directions of the comparison.
    client = ToriiClient("https://node.test", session=RecordingSession())
    response = {
        "wire_id": "iroha.governance.parliament.credential.register.v1",
        "payload_hex": draft.expected_frame.hex(),
    }
    auth = object()
    with patch.object(client, "_parliament_json", return_value=response) as post:
        result = client.draft_anonymous_parliament_instruction_v1(
            "credentials",
            draft.instruction,
            expected_frame=draft.expected_frame,
            canonical_auth=auth,
        )
        assert result.payload_hex == response["payload_hex"]
        assert post.call_args.args == ("POST", "/v1/gov/anonymous-parliament/credentials/draft")
        assert post.call_args.kwargs["body_payload"] == draft.instruction
        assert post.call_args.kwargs["canonical_auth"] is auth
        post.return_value = {**response, "payload_hex": draft.expected_frame[:-1].hex()}
        with pytest.raises(ValueError, match="differs from local instruction"):
            client.draft_anonymous_parliament_instruction_v1(
                "credentials",
                draft.instruction,
                expected_frame=draft.expected_frame,
                canonical_auth=auth,
            )

    reopened = AnonymousBallotWalletV1(directory, network=network)
    assert reopened.start_registration(**request).finish() == draft
    # Never silently regenerate a draft after persistence damage.
    (directory / "registration.nrt").write_bytes(draft.expected_frame[:-1])
    with pytest.raises(RuntimeError):
        reopened.start_registration(**request).finish()


def test_native_registration_cancellation_suppresses_publication(enrollment):
    directory, network, request = enrollment
    wallet = AnonymousBallotWalletV1(directory, network=network)
    job = wallet.start_registration(**request)
    assert job.cancel()
    with pytest.raises(RuntimeError):
        job.finish()


def test_native_wallet_rejects_unbound_assignments_and_noncanonical_bodies(enrollment):
    directory, network, request = enrollment
    wallet = AnonymousBallotWalletV1(directory, network=network)
    for changes in ({"assignment": "ab" * 32}, {"body": request["body"] + b"\x00"}):
        with pytest.raises(RuntimeError) as refused:
            wallet.start_registration(**{**request, **changes}).finish()
        assert str(directory) not in str(refused.value)
        assert request["account"] not in str(refused.value)
        assert not (directory / "credential").exists()


def test_native_disclosure_requires_the_exact_board_acknowledgement_and_a_local_seat(enrollment):
    directory, network, _ = enrollment
    board = (_DIR / "board.nrt").read_bytes()
    wallet = AnonymousBallotWalletV1(directory, network=network)
    text = wallet.disclosure(seal=board, board=board)
    for statement in (
        "choice and the running counts are public",
        "sealed seats",
        "unanimous result",
        "no anonymity guarantee",
        "Network metadata",
    ):
        assert statement in text
    with pytest.raises(RuntimeError):
        wallet.disclosure(seal=board, board=board[:-1])
    with pytest.raises(RuntimeError):
        wallet.disclosure(seal=board + b"\x00", board=board)
    for choice, acknowledgement, message in (
        ("aye", text[:-1], "disclosure was not acknowledged"),
        ("yes", text, "invalid Parliament wallet input"),
        ("nay", text, "storage unavailable"),
    ):
        with pytest.raises(RuntimeError, match=message):
            wallet.start_ballot(
                seal=board, board=board, choice=choice, acknowledgement=acknowledgement
            ).finish()
        assert not (directory / "ballot-intent.nrt").exists()


def test_no_wallet_fallback_and_different_output_types_are_kept_separate():
    with patch(
        "iroha_torii_client.anonymous_ballot_wallet._native_account_codec", return_value=object()
    ):
        with pytest.raises(RuntimeError, match="matching iroha-native wheel"):
            AnonymousBallotWalletV1("/unused", network="unused")
    envelope = (_DIR / "ballot.nrt").read_bytes()
    assert _envelope(envelope, None) == envelope
    with pytest.raises(RuntimeError):
        _envelope(envelope, b"unexpected registration")
    with pytest.raises(RuntimeError):
        _envelope(b"", None)
    with pytest.raises(RuntimeError):
        _registration(envelope, None)
