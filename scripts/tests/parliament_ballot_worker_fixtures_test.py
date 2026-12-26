"""Reconstruct admission bytes independently of the mining CLI and any native worker."""

from dataclasses import replace
import hashlib

import pytest

import parliament_ballot_worker_fixtures as mining
from parliament_ballot_envelope_accounting_test import frame
from parliament_ballot_worker_shapes_test import structure

wire = mining.wire


def test_admission_frames_have_no_implicit_proof_domain():
    for tag, first, second in ((b"PARL/STAMP-PAYLOAD/v1", b"a" * 233_418, b"c" * 130_995),
                               (b"PARL/STAMP-WORK/v1", bytes(range(64)), bytes(range(32)))):
        expected = hashlib.sha3_512(frame(tag, first, second)).digest()
        assert mining.frame_digest(tag, first, second) == expected
        assert mining.frame_digest(tag, second, first) != expected


def test_stamp_replay_checks_full_authorization_context_and_exact_work(monkeypatch):
    network, scope, profile, nonce = b"N" * 32, b"S" * 64, b"P" * 64, b"Z" * 32
    fields = [scope, bytes(4), b"U" * 128, b"A" * 64, profile]
    proof = bytes(233_012)
    ballot = wire.join([*fields, wire.join([nonce]), proof])
    envelope = wire.frame("AnonymousBallotEnvelopeV1", wire.join([network, ballot]))
    authorization = wire.frame("AnonymousBallotAuthorizationV1", wire.join([network, *fields, proof]))
    base = wire.synthesize(structure(), (3, 9, 2, 1))
    policy = list(base.policy)
    policy[4] = wire.join([profile, bytes(8), bytes(8), bytes([28]), bytes(40)])
    body = wire.join([network, bytes(39), bytes(39), bytes(4)])
    value = replace(base, policy=tuple(policy), body=body, profile=profile)
    context = value.write()
    payload = hashlib.sha3_512(frame(b"PARL/STAMP-PAYLOAD/v1", authorization, context)).digest()
    manifest = dict(scope_hex=scope.hex(), profile_id_hex=profile.hex(), seats=3, stamp_difficulty_bits=28,
                    stamp_work_bits=28, stamp_payload_digest_hex=payload.hex(), stamp_nonce_hex=nonce.hex())
    with pytest.raises(ValueError, match="stamp work"):
        mining.check_stamp(manifest, envelope, context, authorization)

    # Simulate only the final digest. Keep exact frame, CRC, policy,
    # authorization and input bytes in the test. No nonce search here.
    digest = mining.frame_digest

    def work(tag, first, second):
        if tag == b"PARL/STAMP-WORK/v1":
            assert (first, second) == (payload, nonce)
            return bytes(3) + bytes([8]) + bytes(60)
        return digest(tag, first, second)

    monkeypatch.setattr(mining, "frame_digest", work)
    mining.check_stamp(manifest, envelope, context, authorization)
    for key, wrong in (("scope_hex", ""), ("profile_id_hex", ""), ("stamp_nonce_hex", ""),
                       ("stamp_work_bits", 29), ("stamp_payload_digest_hex", ""), ("stamp_difficulty_bits", 27)):
        with pytest.raises(ValueError, match="mining"):
            mining.check_stamp({**manifest, key: wrong}, envelope, context, authorization)
    altered = wire.frame("AnonymousBallotAuthorizationV1", wire.join([network, bytes(64), *fields[1:], proof]))
    with pytest.raises(ValueError, match="authorization"):
        mining.check_stamp(manifest, envelope, context, altered)
    with pytest.raises(ValueError, match="envelope"):
        mining.check_stamp(manifest, b"!" + envelope[1:], context, authorization)
    with pytest.raises(ValueError, match="context structure"):
        mining.check_stamp(manifest, envelope, replace(value, policy=()).write(), authorization)
