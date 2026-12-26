"""Independent byte constructions for registration, signature and seal geometry."""

import importlib.util
from pathlib import Path
import struct

import pytest


ROOT = Path(__file__).resolve().parents[2]
FIXTURES = ROOT / "fixtures/governance/anonymous_ballot_http_v1"
SPEC = importlib.util.spec_from_file_location(
    "registration_accounting", ROOT / "scripts/parliament_ballot_registration_accounting.py",
)
M = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(M)


def record(*parts):
    """Form actual positional bytes independently of the size calculation."""
    out = bytearray()
    for part in parts:
        n = len(part)
        while n >= 128:
            out.append((n & 127) | 128)
            n >>= 7
        out.append(n)
        out.extend(part)
    return bytes(out)


def unpack(payload):
    """Read compact fields from a known canonical fixture payload."""
    result = []
    offset = 0
    while offset < len(payload):
        size = shift = 0
        while True:
            b = payload[offset]
            offset += 1
            size |= (b & 127) << shift
            if b < 128:
                break
            shift += 7
        assert offset + size <= len(payload)
        result.append(payload[offset:offset + size])
        offset += size
    return result


def fixture_payload(name):
    frame = (FIXTURES / name).read_bytes()
    assert frame[:6] == b"NRT0\x00\x00" and frame[39] == 2
    assert struct.unpack_from("<Q", frame, 23)[0] == len(frame) - 40
    return frame[40:]


def test_shipped_body_board_and_registration_records():
    body = fixture_payload("body.nrt")
    assert list(map(len, unpack(body))) == [32, 39, 39, 4]
    context = unpack(fixture_payload("board.nrt"))[1]
    parts = unpack(context)
    assert parts[0] == body
    count, = struct.unpack("<H", parts[4])
    required = unpack(parts[7])[1]
    body_count, = struct.unpack_from("<Q", required)
    assert (count, body_count) == (3, 7)
    seal = M.seal(count, body_count, 2)
    assert seal["context_frame_bytes"] == 40 + len(context)
    assert seal["policy_frame_bytes"] == 40 + len(parts[7])
    assert seal["list_frame_bytes"] == 40 + len(record(parts[6], parts[2], parts[4], parts[5]))
    records = unpack(fixture_payload("registrations.nrt")[8:])
    assert len(records) == count
    for pair in records:
        assignment, credential = unpack(pair)
        assert len(assignment) == 39
        assert M.registration()["stored_credential_frame_bytes"] == 40 + len(credential)
        assert list(map(len, unpack(credential))) == [128, 64, 56]


def test_direct_registration_and_single_authority_wire():
    registration = M.registration()
    digest_id = record(bytes(2), bytes(2), bytes(32))
    credential = record(bytes(128), bytes(64), bytes(160148))
    instruction = bytes(40) + record(digest_id, digest_id, credential)
    assert len(instruction) == registration["instruction_frame_bytes"] == 160469
    arguments = 4 * 40 + len(fixture_payload("body.nrt")) + 58 + len(digest_id) + len(credential)
    assert arguments == registration["sum_of_individually_framed_verifier_arguments_bytes"] == 160721
    assert arguments < registration["proof_envelope_cap"] == 262144
    assert registration["instruction_gas"] == 1_803_145  # bare .encode(), excluding the header
    name = b"iroha.governance.parliament.credential.register.v1"
    boxed = record(record(name), struct.pack("<Q", len(instruction)) + instruction)
    executable = bytes(4) + record(struct.pack("<Q", 1) + record(boxed))
    assert len(boxed) == registration["boxed_instruction_bare_bytes"] == 160532
    assert len(executable) == registration["executable_bare_bytes"] == 160550
    payload = record(bytes(4) + record(bytes(32)), struct.pack("<Q", 50) + bytes(50),
                     bytes(8), executable, b"\x01" + record(bytes(8)), b"\0", bytes(70),
                     bytes(8), b"\0")
    signature = record(struct.pack("<Q", 64) + record(*([b"\0"] * 64)))
    witness = bytes(4) + record(bytes(4), struct.pack("<Q", 32) + bytes(32))
    signed = record(signature, payload, b"\0", witness)
    example = M.transaction()["ed25519_example"]
    assert len(signature) == example["transaction_signature_bytes"] == 138
    assert len(payload) == example["payload_bytes"] == 160754
    assert len(witness) == example["witness_bytes"] == 50
    assert len(signed) + 40 == example["signed_frame_bytes"] == 160990
    assert len(signed) + 1 == example["signed_wire_v1_bytes"] == 160951
    assert 1 + 4 + len(record(signed)) == example["external_entrypoint_wire_v1_bytes"]


def test_all_signer_shapes_and_mixed_policy_upper_bound():
    # Maximal n-of-n cases pinned by account/controller/policy_bound_tests.rs.
    # Each policy member has a separate framing from its raw witness key.
    expected = {(32, 64): 3318, (33, 64): 3236, (48, 96): 2361, (96, 48): 1254,
                (64, 64): 1807, (128, 128): 960, (1312, 2445): 99,
                (1952, 3309): 66, (2592, 4627): 50}
    assert set(M.FIXED) == set(expected)
    tx = M.transaction()
    assert tx["key_signature_width_pairs_checked"] == 8201
    assert tx["max_witness_member_plus_signature_entry_bytes"] == 11881
    assert tx["single_signed_fields_max_bytes"] == 11881
    for (k, s), n in expected.items():
        tagged_key = bytes(8) + record(*([b"\0"] * (k + 1)))
        policy_member = record(record(tagged_key, bytes(2)))
        assert (262144 - 16) // len(policy_member) == n
        member = record(record(bytes(4), bytes(8 + k), bytes(2)))
        signature = bytes(8) + record(*([b"\0"] * s))
        entry = record(record(bytes(2), signature))
        policy = record(bytes(1), bytes(2), bytes(8) + n * member)
        bundle = b"\x01" + record(record(bytes(8) + n * entry))
        overhead = record(record(signature), bundle, bytes(4) + record(policy))
        assert len(overhead) <= tx["multisig_signed_fields_upper_bytes"]
        if n == 50:
            example = 40 + len(overhead) + len(record(bytes(160754)))
            assert example == tx["same_payload_width_mldsa87_50_of_50_signed_frame_bytes"] == 764157
            assert M.PROOF_ENVELOPE_CAP < example < tx["transaction_limit_floor_bytes"]
    assert tx["multisig_signed_fields_upper_bytes"] == 664670
    free = tx["guaranteed_space_at_floor_for_prefixed_nonce_fee_metadata_attachments"]
    payload = bytes(tx["fixed_payload_fields_bytes"] + free)
    assert 40 + len(record(payload)) + 664670 == 1048576
    assert 40 + len(record(payload + b"\0")) + 664670 > 1048576


def test_seal_frame_transitions_and_maximum():
    for seats in range(3, 1001):
        for bodies, bond in [(2, 1), (7, 2), (8, 16), (10, 17)]:
            # Independent closed form in context_wire_size_tests.rs.
            expected = 803 + 130 * seats + 17 * bodies + bond
            expected += 2 + int(seats >= 126) + 1 + int(bodies >= 8)
            assert M.seal(seats, bodies, bond)["context_frame_bytes"] == expected
    largest = M.seal(1000, 10, 17)
    assert largest["context_frame_bytes"] == 130995
    assert largest["pairs_frame_bytes"] == 172048  # excluded from context copy-in
    assert largest["registration_mapping_hash_input_bytes"] == 172280
    assert largest["roster_hash_input_bytes"] == 100251
    # Reconstruct full output, including both enum tags and nested list frame.
    commitments = struct.pack("<Q", 1000) + record(bytes(128)) * 1000
    sealed = bytes(40) + record(bytes(64), bytes(64), bytes(2), commitments)
    published = record(bytes(118), bytes(39), bytes(64), bytes(64), bytes(64),
                       record(struct.pack("<Q", len(sealed)) + sealed))
    anchor = bytes(4) + record(record(bytes(8), bytes(4), bytes(8)))
    assert len(sealed) == largest["list_frame_bytes"] == 130184
    assert 40 + len(record(anchor, bytes(4) + record(published))) == largest["positioned_row_frame_bytes"] == 130631


def test_out_of_range_lengths_and_cap_refusals(monkeypatch):
    for values in ((2, 2, 1), (1001, 2, 1), (3, 1, 1), (3, 11, 1), (3, 2, 0), (3, 2, 18)):
        with pytest.raises(ValueError):
            M.seal(*values)
    for invalid in (-1, 1 << 64, True):
        with pytest.raises(ValueError):
            M.fields(invalid)
    with pytest.raises(ValueError):
        M.frame(b"tag", 1 << 32)
    monkeypatch.setattr(M, "CONTEXT_CAP", 130994)
    with pytest.raises(ValueError, match="seal exceeds"):
        M.seal(1000, 10, 17)
    monkeypatch.setattr(M, "PROOF_ENVELOPE_CAP", 160720)
    with pytest.raises(ValueError, match="design cap"):
        M.registration()
    monkeypatch.setattr(M, "PROOF", 164 * 1024)
    with pytest.raises(ValueError, match="registration exceeds"):
        M.registration()


def test_changed_registration_byte_charge_invalidates_the_review(monkeypatch):
    gas = ROOT / "crates/iroha_core/src/gas.rs"
    original = Path.read_bytes
    before = original(gas)
    rate = b"const PER_BYTE_PARLIAMENT: u64 = 5;"
    assert before.count(rate) == 1
    changed = before.replace(rate, b"const PER_BYTE_PARLIAMENT: u64 = 6;")
    monkeypatch.setattr(Path, "read_bytes", lambda path: changed if path == gas else original(path))
    with pytest.raises(ValueError, match="registration or seal sources changed"):
        M.report(ROOT)


def test_report_is_diagnostic_and_rejects_source_drift(monkeypatch, tmp_path):
    report = M.report(ROOT)
    assert report["profile_qualified"] is False
    assert report["context_max_bytes"] == 130995
    assert report["registration"]["authority_hash_input_bytes"] == 123
    assert report["registration"]["authorization_hash_input_bytes"] == 958
    assert report["registration"]["proof_message_frame_bytes"] == 929
    with pytest.raises(ValueError, match="source missing"):
        M.report(tmp_path)
    original = Path.read_bytes
    for relative in (M.BALLOT + "registration_input.rs", M.MODEL + "isi/mod.rs",
                     M.MODEL + "account/witness.rs", M.MODEL + "parameter/parliament_lifecycle.rs",
                     "crates/iroha_primitives/src/numeric.rs",
                     M.MODEL + "isi/registry/wire_ids.rs", "crates/iroha_core/src/tx.rs",
                     "crates/norito/src/core/byte_sequence.rs", "crates/norito/src/core/encoder.rs",
                     "crates/norito_derive/src/binary_decode.rs", "crates/norito/src/core/encode_frames.rs",
                     "crates/norito_derive/src/decode_validation.rs", "crates/norito_derive_syntax/src/lib.rs"):
        target = ROOT / relative
        with monkeypatch.context() as patch:
            patch.setattr(Path, "read_bytes", lambda p: original(p) + (b" " if p == target else b""))
            with pytest.raises(ValueError, match="sources changed"):
                M.report(ROOT)
