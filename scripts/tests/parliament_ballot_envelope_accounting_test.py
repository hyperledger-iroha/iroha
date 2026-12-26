"""Independent byte-level controls for the candidate's V1 wire accounting."""

import hashlib
from pathlib import Path
import struct

import pytest

from norito_fixture_builders import canonical_frame, encode_field
from norito_fixture_frame import compact_length
import parliament_ballot_envelope_accounting as wire

ROOT = Path(__file__).resolve().parents[2]
# Public fixture schemas from the model writer, independently of source-name hashing.
SCHEMAS = {
    "AnonymousBallotEnvelopeV1": "565ee94d8b1a5d74888c3cc6ff575b02",
    "AnonymousBallotAuthorizationV1": "0123f806d7e207810327b24b1e7a06fa",
    "AuthenticatedBallotContextV1": "de378a52dde4a58b36101ac60ccfbe4c",
}


def frame(tag, *fields):
    """Recreate the digest preimage byte-for-byte using the protocol definition."""
    return (struct.pack("<H", len(tag)) + tag + struct.pack("<H", len(fields))
            + b"".join(struct.pack("<I", len(field)) + field for field in fields))


def check_fields(blob, positions):
    """Verify every reported prefix and extract raw payload slices."""
    values = {}
    for name, item in positions.items():
        start = item["offset"]
        prefix = blob[start - item["prefix_bytes"]:start]
        assert prefix == compact_length(item["bytes"])
        values[name] = blob[start:start + item["bytes"]]
        assert len(values[name]) == item["bytes"]
    return values


def scope_digest(context, body_instance_id, data):
    """Recreate the five scope fields from the fixed context prefix and board ID."""
    assert context[40:42] == bytes([118, 32]) and context[74] == 39 and context[159] == 64
    network = canonical_frame(context[42:74], bytes.fromhex("b0354af76ec38413ee36899dd141289c"))
    # A separately encoded NetworkId has no compact prefix in its raw payload.
    network = network[:39] + b"\0" + network[40:]
    attempt = canonical_frame(context[75:114], bytes.fromhex("66db58dbee5f020653ce6d2c72f05caf"))
    body = canonical_frame(bytes.fromhex("02010002200020") + body_instance_id,
                           bytes.fromhex("da4b7d960bf246e8d193f1942fc2b7e0"))
    payload = frame(b"PARL/SCOPE/v1", b"PARL-SHAKE-V1\0\0\0", network, context[160:224], attempt, body)
    assert len(payload) == data["chain_binding"]["scope_digest"]["frame_bytes"] == 347
    return hashlib.sha3_512(payload).digest()


def inspect_fixture(envelope, authorization, context, body_instance_id, data):
    """Recheck frame boundaries and stamp input on fixture bytes only.

    This helper can also walk canonical worker fixtures, including a stamped
    invalid proof. It never accepts a proof or authenticates a context.
    """
    assert len(envelope) == data["envelope_bytes"]
    assert len(authorization) == data["authorization_bytes"]
    assert data["context_min_bytes"] <= len(context) <= data["context_max_bytes"]
    for blob, schema in zip((envelope, authorization, context), SCHEMAS.values(), strict=True):
        assert canonical_frame(blob[40:], bytes.fromhex(schema)) == blob
    fields = check_fields(envelope, data["envelope_fields"])
    authorized = check_fields(authorization, data["authorization_fields"])
    assert fields["network_id"] == context[42:74]
    assert fields["ballot.scope"] == scope_digest(context, body_instance_id, data)
    assert fields["ballot.vote"] in [struct.pack("<I", vote) for vote in (0, 1, 2)]
    assert authorized == {"network_id": fields["network_id"],
                          **{key: fields["ballot." + key] for key in
                             ("scope", "vote", "nullifier", "auth_v", "profile_id", "proof")}}
    assert envelope.endswith(fields["ballot.proof"]) and authorization.endswith(authorized["proof"])
    payload = frame(b"PARL/STAMP-PAYLOAD/v1", authorization, context)
    digest = hashlib.sha3_512(payload).digest()
    work = frame(b"PARL/STAMP-WORK/v1", digest, fields["ballot.stamp.nonce"])
    stamp = data["admission_stamp"]
    duration = data["casting_window"]["context_offset_from_end"]
    difficulty = stamp["difficulty_offset_from_context_end"]
    assert context[duration - 1] == 8 and context[difficulty - 1] == 1
    assert 60_000 <= struct.unpack_from("<Q", context, duration)[0] <= 604_800_000
    assert 28 <= context[difficulty] <= 32
    assert len(payload) + data["context_max_bytes"] - len(context) == stamp["payload_max"]["frame_bytes"]
    assert len(work) == stamp["work"]["frame_bytes"]
    return digest.hex(), 512 - int.from_bytes(hashlib.sha3_512(work).digest(), "big").bit_length()


def test_project_an_actual_candidate_proof_into_both_frame_layouts():
    # The proof exists independently. This packaging exercise makes no claim
    # about the proof under the synthetic fields or the synthetic stamp.
    data = wire.report(ROOT)
    proof = (ROOT / "crates/iroha_parliament_ballot_proof/tests/fixtures/vote_S1000_i500_fast.proof").read_bytes()
    assert hashlib.sha256(proof).hexdigest() == "3d0f89f2eb114af63be6dec7ac93d81c24ab6bffdcf0efe784b7a69f9637c058"
    network = encode_field(b"N" * 31 + b"1")
    # Stamp input of maximal length. Only the fields used by this test are
    # populated. The context size arithmetic is independently checked below.
    prefix = b"\x76" + network + encode_field(bytes.fromhex("02010002200020") + b"G" * 32)
    raw = bytearray((prefix.ljust(119, b"\0") + encode_field(b"D" * 64)).ljust(130_995 - 40, b"\0"))
    struct.pack_into("<BQBB", raw, -147, 8, 60_000, 1, 28)
    context = canonical_frame(raw, bytes.fromhex(SCHEMAS["AuthenticatedBallotContextV1"]))
    body = b"B" * 32
    scope = scope_digest(context, body, data)
    assert scope != scope_digest(context, b"C" * 32, data)
    vote = struct.pack("<I", 2)
    shared = b"".join(map(encode_field, (scope, vote, b"U" * 128, b"A" * 64, b"P" * 64)))
    stamp = encode_field(encode_field(b"Z" * 32))
    ballot = shared + stamp + encode_field(proof)
    envelope = canonical_frame(network + encode_field(ballot), bytes.fromhex(SCHEMAS["AnonymousBallotEnvelopeV1"]))
    authorization = canonical_frame(network + shared + encode_field(proof),
                                    bytes.fromhex(SCHEMAS["AnonymousBallotAuthorizationV1"]))
    inspect_fixture(envelope, authorization, context, body, data)
    carrier = encode_field(struct.pack("<Q", len(envelope)) + envelope)
    entrypoint = struct.pack("<BI", 1, 4) + encode_field(carrier)
    assert len(entrypoint) == data["entrypoint_bytes"] == 233_474
    assert len(envelope) == 233_455 and len(authorization) == 233_418
    assert len(stamp) == data["admission_stamp"]["stamp_field_bytes"] == 34
    assert len(frame(b"PARL/ENVELOPE/v1", envelope)) == data["envelope_digest"]["frame_bytes"]
    assert data["envelope_decode"] == {"sequence_elements": 0, "proof_copy_nominal_bytes": len(proof)}


def test_header_domains_window_and_fixed_stamp_work():
    data = wire.report(ROOT)
    assert data["header"]["schema_hash_hex"] == SCHEMAS
    assert data["header"]["bytes"] == 40 and data["header"]["flags"] == 2
    assert data["public_vote"]["codes"] == {"Aye": 0, "Nay": 1, "Abstain": 2}
    assert data["chain_binding"]["raw_bytes"] == 32
    assert data["chain_binding"]["account_authority_bytes"] == 0
    assert data["chain_binding"]["scope_digest"]["field_bytes"] == [16, 72, 64, 79, 79]
    window = data["casting_window"]
    assert window["envelope_bytes"] == 0 and window["later_blocks_require_clock"]
    assert window["opening_block_included"] and not window["closure_block_included"]
    assert window["structural_range_ms"] == [60_000, 604_800_000]
    stamp = data["admission_stamp"]
    assert stamp["difficulty_bits_range"] == [28, 32]
    assert stamp["nonce_trials_per_verification"] == 1
    assert stamp["submitted_difficulty_bytes"] == 0
    assert stamp["payload_max"]["frame_bytes"] == 364_446
    assert stamp["work"]["frame_bytes"] == 126
    assert stamp["sha3_512_permutations_max"] == 5_064
    assert data["envelope_digest"]["sha3_512_permutations"] == 3_243
    assert not data["profile_qualified"] and not data["complete_certificate"]


def test_prefix_transitions_context_extrema_and_caps():
    for length in (0, 127, 128, 16_383, 16_384, 233_012, (1 << 64) - 1):
        assert wire._field(length) == length + len(compact_length(length))
    for invalid in (-1, 1 << 64):
        with pytest.raises(ValueError):
            wire._field(invalid)
    for seats in (3, 125, 126, 500, 1_000):
        for bodies in (2, 7, 8, 9, 10):
            for bond in range(1, 18):
                # Closed form from the resource contract, separate from the
                # nested-record derivation. Both vector prefix jumps matter.
                expected = (803 + 130 * seats + 17 * bodies + bond
                            + len(compact_length(8 + 130 * seats))
                            + len(compact_length(8 + 17 * bodies)))
                assert wire.context_bytes(seats, bodies, bond) == expected
    assert wire.context_bytes(1_000, 9, 2) == 130_963
    for args in ((2, 2, 1), (1001, 2, 1), (3, 1, 1), (3, 11, 1), (3, 2, 0), (3, 2, 18)):
        with pytest.raises(ValueError):
            wire.context_bytes(*args)
    data = wire.report(ROOT)
    assert data["context_min_bytes"] == 1_231 and data["context_max_bytes"] == 130_995
    assert data["pair_max_bytes"] == 364_450
    assert data["caps"] == {"entrypoint": 263_168, "envelope": 262_144, "context": 163_840, "pair": 425_984}
    assert data["envelope_nonproof_bytes"] == 443
    assert data["envelope_headroom_bytes"] == 28_689


@pytest.mark.parametrize("before,after", [
    (b"bond.scale() == 0", b"bond.scale() <= 1"),
    (b"*bond <= Quantity::from(u128::MAX)", b"*bond < Quantity::from(u128::MAX)"),
])
def test_shared_sortition_bond_domain_is_bound(monkeypatch, before, after):
    target = ROOT / "crates/iroha_data_model/src/parameter/parliament_lifecycle.rs"
    original = Path.read_bytes
    source = original(target)
    assert source.count(before) == 1
    altered = source.replace(before, after)
    monkeypatch.setattr(Path, "read_bytes", lambda p: altered if p == target else original(p))
    with pytest.raises(ValueError, match="source drift"):
        wire.report(ROOT)


def test_source_change_and_cap_shortfall_fail_closed(monkeypatch):
    original = Path.read_bytes
    for name in ("ballot.rs", "digests.rs", "board.rs", "core.rs", "byte_sequence.rs",
                 "numeric.rs",
                 "encoder.rs", "binary_decode.rs", "encode_frames.rs", "decode_validation.rs",
                 "field_destination.rs", "enum_destination.rs", "slice_decode.rs",
                 "attributes.rs", "enum_index.rs", "rename.rs"):
        with monkeypatch.context() as patch:
            def altered(path):
                return original(path) + (b"\n" if path.name == name else b"")

            patch.setattr(Path, "read_bytes", altered)
            with pytest.raises(ValueError, match="source drift"):
                wire.report(ROOT)
    for cap in ("CONTEXT_CAP", "ENVELOPE_CAP", "ENTRYPOINT_CAP"):
        with monkeypatch.context() as patch:
            patch.setattr(wire, cap, 1)
            with pytest.raises(ValueError, match="committed cap"):
                wire.report(ROOT)
