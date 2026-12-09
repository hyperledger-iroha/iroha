"""Exact canonical public-key multihash literals shared by status and governance decoders."""

import pytest
from iroha_torii_client._public_key_multihash import decode_canonical_public_key_multihash

ED25519 = "ed012066BE7E332C7A453332BD9D0A7F7DB055F5C5EF1A06ADA66D98B39FB6810C473A"
BLS_NORMAL = (
    "ea013097F1D3A73197D7942695638C4FA9AC0FC3688C4F9774B905A14E3A3F171BAC586C55E83FF97A1AEFFB3AF00ADB22C6BB"
)


def test_canonical_literals_return_their_ordering_key():
    literal, (ordinal, payload) = decode_canonical_public_key_multihash(ED25519, "key")
    assert literal == ED25519
    assert ordinal == 0
    assert payload == bytes.fromhex(ED25519[6:])
    _, (bls_ordinal, bls_payload) = decode_canonical_public_key_multihash(BLS_NORMAL, "key")
    assert bls_ordinal == 2
    assert len(bls_payload) == 48


@pytest.mark.parametrize(
    "literal",
    [
        ED25519[:6] + ED25519[6:].lower(),  # noncanonical payload spelling
        ED25519.upper(),  # noncanonical header spelling
        ED25519[:-2],  # payload shorter than its declared length
        "ed80012066BE7E332C7A453332BD9D0A7F7DB055F5C5EF1A06ADA66D98B39FB6810C473A",  # overlong varint
        "ff0120" + ED25519[6:],  # unsupported algorithm code
        "ed0120" + "00" * 32,  # not a prime-order Ed25519 point
        " " + ED25519,
        "",
        b"ed0120",
    ],
)
def test_noncanonical_literals_are_rejected_with_context(literal):
    with pytest.raises(TypeError, match="signer"):
        decode_canonical_public_key_multihash(literal, "signer")


def test_mldsa_public_multicodecs_bind_the_suite_and_length():
    for code, length, ordinal in [("ee01", 1952, 4), ("9224", 2592, 11)]:
        header = code + bytes([128 | (length & 127), length >> 7]).hex()
        literal = header + "A5" * length
        assert decode_canonical_public_key_multihash(literal, "signer") == (
            literal, (ordinal, bytes([0xA5]) * length)
        )
        other_code = "9224" if ordinal == 4 else "ee01"
        for malformed in (other_code + literal[len(code):], header + "00" * length):
            with pytest.raises(TypeError, match="signer"):
                decode_canonical_public_key_multihash(malformed, "signer")


def test_aigis_public_multicodec_checks_rounded_polynomial_coefficients():
    header = "9180c001a00a"
    seed = bytes([255]) * 32
    rounded = bytes([236]) + bytes(1279)
    literal = header + (seed + rounded).hex().upper()
    assert decode_canonical_public_key_multihash(literal, "signer") == (literal, (12, seed + rounded))
    for invalid in (bytes(1280), bytes([237]) + rounded[1:], rounded[:-1]):
        with pytest.raises(TypeError, match="signer"):
            decode_canonical_public_key_multihash(header + (seed + invalid).hex().upper(), "signer")
