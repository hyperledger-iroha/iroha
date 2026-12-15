"""Synthetic compact envelopes for the SDK fixture validation tests."""

from norito_fixture_frame import compact_length

# AuthorityWitness::Single from account/witness/codec_tests.rs, RFC 8032 test 1.
ED25519_WITNESS = bytes.fromhex(
    "000000000400000000282000000000000000"
    "d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a"
)


def field(value: bytes) -> bytes:
    return compact_length(len(value)) + value


def signed_transaction(payload: bytes, signature: bytes = b"signature") -> bytes:
    """Wrap opaque signature and payload bytes in the current fixture layout."""
    return field(signature) + field(payload) + field(b"\x00") + field(ED25519_WITNESS)
