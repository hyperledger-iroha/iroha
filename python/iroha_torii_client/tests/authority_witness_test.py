"""The transaction authority witness codec and step W3.

``specs/account_id_commitment.md`` sections 5.2 and 5.3. The vectors are the ones
``crates/iroha_data_model/src/account/witness/codec_tests.rs`` pins byte for byte
(V1, V2, V5). Rust-produced transaction frames are added at regeneration.
"""

from __future__ import annotations

import sys
from pathlib import Path

import pytest

PACKAGE_ROOT = Path(__file__).resolve().parents[2]
if str(PACKAGE_ROOT) not in sys.path:
    sys.path.insert(0, str(PACKAGE_ROOT))

from iroha_torii_client._authority_witness import (  # noqa: E402
    MALFORMED,
    MALFORMED_KEY,
    MAX_SINGLE_AUTHORITY_WITNESS_FIELD_BYTES,
    MAX_WITNESS_PUBLIC_KEY_BYTES,
    POLICY,
    AuthorityWitnessError,
    AuthorityWitnessMember,
    check_authority_witness_structure,
    decode_authority_witness,
    encode_authority_witness,
    is_structurally_valid_public_key,
    multisig_authority_witness,
    single_authority_witness,
)

# RFC 8032 section 7.1 TEST 1 to TEST 3 public keys and vector V2's secp256k1 key.
TEST1 = "d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a"
TEST2 = "3d4017c3e843895a92b70aa74d1b7ebc9c982ccf2ec4968cc0cd55f12af4660c"
TEST3 = "fc51cd8e6218a1a38da47ed00230f0580816ed13ba3303ac5deb911548908025"
SECP = "0312273e8810581e58948d3fb8f9e8ad53aaa21492ebb8703915bbb565a21b7fcc"


def _ed(text: str, weight: int = 1) -> AuthorityWitnessMember:
    return AuthorityWitnessMember("ed25519", bytes.fromhex(text), weight)


def _v5(**fields):
    policy = {"version": 1, "threshold": 2, "members": [_ed(TEST2), _ed(TEST1), _ed(TEST3)]}
    policy.update(fields)
    return multisig_authority_witness(policy["version"], policy["threshold"], policy["members"])


class _refused:  # noqa: N801 - used as a context manager like ``pytest.raises``
    """Expect an :class:`AuthorityWitnessError` with exactly this ``code``."""

    def __init__(self, code: str) -> None:
        self.code = code

    def __enter__(self):
        return self

    def __exit__(self, kind, error, _traceback):
        assert isinstance(error, AuthorityWitnessError), f"expected {self.code}, got {error!r}"
        assert error.code == self.code
        return True


def test_single_key_witnesses_are_the_pinned_v1_and_v2_payloads():
    v1 = single_authority_witness("ed25519", bytes.fromhex(TEST1))
    v1_bytes = encode_authority_witness(v1)
    assert v1_bytes.hex() == "00000000040000000028" + "2000000000000000" + TEST1
    assert len(v1_bytes) == 50
    assert decode_authority_witness(v1_bytes) == v1
    v2 = single_authority_witness("secp256k1", bytes.fromhex(SECP))
    v2_bytes = encode_authority_witness(v2)
    assert v2_bytes.hex() == "00000000040100000029" + "2100000000000000" + SECP
    assert len(v2_bytes) == 51
    assert decode_authority_witness(v2_bytes) == v2


def test_the_v5_multisig_witness_is_the_pinned_171_byte_payload():
    member = lambda text: "31040000000028" + "2000000000000000" + text + "020100"  # noqa: E731
    sequence = "0300000000000000" + "".join(member(text) for text in (TEST2, TEST1, TEST3))
    expected = "01000000a5010101020200" + "9e01" + sequence
    encoded = encode_authority_witness(_v5())
    assert encoded.hex() == expected
    assert len(encoded) == 171
    assert decode_authority_witness(encoded) == _v5()


def test_every_algorithm_round_trips():
    keys = {
        "ed25519": bytes.fromhex(TEST1),
        "secp256k1": bytes.fromhex(SECP),
        "bls_normal": bytes([1]) * 48,
        "bls_small": bytes([2]) * 96,
        "ml-dsa": bytes([3]) * 1952,
        "ml-dsa-87": bytes([4]) * 2592,
        "gost3410-2012-256-paramset-a": bytes([5]) * 64,
        "gost3410-2012-256-paramset-b": bytes([6]) * 64,
        "gost3410-2012-256-paramset-c": bytes([7]) * 64,
        "gost3410-2012-512-paramset-a": bytes([8]) * 128,
        "gost3410-2012-512-paramset-b": bytes([9]) * 128,
        "sm2": bytes((0, 3)) + b"abc" + bytes((4,)) + bytes([1]) * 64,
        "aigis-sig2-sm3": bytes(32) + bytes([236]) * 1280,
    }
    for algorithm, key in keys.items():
        witness = single_authority_witness(algorithm, key)
        assert decode_authority_witness(encode_authority_witness(witness)) == witness, algorithm


def test_decoding_checks_framing_and_the_algorithm_tag_not_keys():
    # Thirty-one bytes are no Ed25519 key, and decoding does not care (step W3 does).
    short = bytes.fromhex("00000000040000000027" + "1f00000000000000" + "11" * 31)
    decoded = decode_authority_witness(short)
    assert len(decoded.public_key) == 31
    with _refused(MALFORMED_KEY):
        check_authority_witness_structure(decoded)
    valid = encode_authority_witness(single_authority_witness("ed25519", bytes.fromhex(TEST1)))
    for wire_tag in (13, 0x7F, 0xFF, 0x100, 0xFFFF_FFFF):
        mutated = bytearray(valid)
        mutated[5:9] = wire_tag.to_bytes(4, "little")
        with _refused(MALFORMED):
            decode_authority_witness(bytes(mutated))
    variant = bytearray(valid)
    variant[0] = 2
    count = bytearray(valid)
    count[10] = 33
    padded = valid[:4] + bytes((0x84, 0x00)) + valid[5:]
    for malformed in (bytes(variant), bytes(count), valid[:-1], valid + b"\x00", padded):
        with _refused(MALFORMED):
            decode_authority_witness(malformed)
    # A member count the bytes cannot hold is refused before any member is read.
    members = bytearray(encode_authority_witness(_v5()))
    members[13:21] = (1 << 40).to_bytes(8, "little")
    with _refused(MALFORMED):
        decode_authority_witness(bytes(members))


def test_step_w3_checks_every_algorithms_structural_envelope():
    assert is_structurally_valid_public_key("ed25519", bytes.fromhex(TEST1))
    assert not is_structurally_valid_public_key("ed25519", bytes(32))
    assert not is_structurally_valid_public_key("ed25519", bytes.fromhex(TEST1)[1:])
    secp = bytes.fromhex(SECP)
    assert is_structurally_valid_public_key("secp256k1", secp)
    assert not is_structurally_valid_public_key("secp256k1", bytes((4,)) + secp[1:])

    def sm2(distid: bytes, tag: int = 4) -> bytes:
        return len(distid).to_bytes(2, "big") + distid + bytes((tag,)) + bytes([1]) * 64

    assert is_structurally_valid_public_key("sm2", sm2(b"1234567812345678"))
    assert is_structurally_valid_public_key("sm2", sm2(b""))
    assert not is_structurally_valid_public_key("sm2", sm2(b"\xff"))
    assert not is_structurally_valid_public_key("sm2", sm2(b"id", 2))
    assert not is_structurally_valid_public_key("sm2", bytes((0x20, 0x00)))
    aigis = lambda fill: bytes([9]) * 32 + bytes([fill]) * 1280  # noqa: E731
    assert is_structurally_valid_public_key("aigis-sig2-sm3", aigis(236))
    assert not is_structurally_valid_public_key("aigis-sig2-sm3", aigis(237))
    assert not is_structurally_valid_public_key("aigis-sig2-sm3", aigis(0))
    assert not is_structurally_valid_public_key("ml-dsa", bytes(1952))
    assert not is_structurally_valid_public_key("unknown", bytes.fromhex(TEST1))
    assert MAX_WITNESS_PUBLIC_KEY_BYTES == 8258
    largest = single_authority_witness("sm2", sm2(b"a" * 8191))
    assert len(largest.public_key) == MAX_WITNESS_PUBLIC_KEY_BYTES
    assert len(encode_authority_witness(largest)) + 3 <= MAX_SINGLE_AUTHORITY_WITNESS_FIELD_BYTES


def test_step_w3_applies_the_commitment_multisig_shape_rules_then_each_key():
    check_authority_witness_structure(_v5())
    for witness in (
        _v5(version=2),
        _v5(threshold=0),
        _v5(threshold=4),
        _v5(members=[]),
        _v5(members=[_ed(TEST1), _ed(TEST2)]),
        _v5(members=[_ed(TEST2), _ed(TEST2)]),
        _v5(members=[_ed(TEST2), _ed(TEST1, weight=0)]),
    ):
        with _refused(POLICY):
            check_authority_witness_structure(witness)
        with _refused(POLICY):
            encode_authority_witness(witness)
    bad_key = _v5(members=[AuthorityWitnessMember("ed25519", bytes(32), 1), _ed(TEST2)])
    with _refused(MALFORMED_KEY):
        check_authority_witness_structure(bad_key)
    with _refused(MALFORMED_KEY):
        encode_authority_witness(single_authority_witness("ed25519", bytes.fromhex(TEST1)[1:]))
    with pytest.raises(TypeError):
        single_authority_witness("unknown", bytes.fromhex(TEST1))
