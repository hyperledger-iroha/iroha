"""Check field boundaries and signed transaction hashing for SDK fixture tools."""

import pytest

from norito_fixture_builders import encode_field, signed_transaction
from norito_fixture_frame import (
    compact_length,
    iroha_hash_hex,
    read_norito_field,
    signed_transaction_entrypoint_hash_hex,
    transaction_domain_network_id,
)


@pytest.mark.parametrize(
    ("size", "prefix"),
    [(0, b"\x00"), (127, b"\x7f"), (128, b"\x80\x01"), (16384, b"\x80\x80\x01")],
)
def test_compact_field_advances_by_exact_encoded_size(size: int, prefix: bytes) -> None:
    assert compact_length(size) == prefix
    data = b"first" + prefix + b"x" * size + b"last"
    assert read_norito_field(data, 5, "payload") == (b"x" * size, len(data) - 4)


@pytest.mark.parametrize(
    ("data", "error"),
    [
        (b"\x80\x00", "non-canonical compact field length"),
        (b"\x80", "truncated or overflowing compact field length"),
        (b"\x80" * 10 + b"\x01", "truncated or overflowing compact field length"),
        (b"\x02x", "truncated payload"),
    ],
)
def test_invalid_compact_fields_fail_in_context(data: bytes, error: str) -> None:
    with pytest.raises(ValueError, match=error):
        read_norito_field(data, 0, "payload")


def test_network_domain_requires_an_exact_tag_and_identity() -> None:
    identity = bytes(range(32))
    domain = b"\x00" * 4 + b"\x20" + identity
    assert transaction_domain_network_id(domain, "payload") == identity
    with pytest.raises(ValueError, match="truncated transaction domain"):
        transaction_domain_network_id(domain[:3], "payload")
    with pytest.raises(ValueError, match="unknown transaction domain tag 2"):
        transaction_domain_network_id(b"\x02" + domain[1:], "payload")
    with pytest.raises(ValueError, match="malformed transaction network_id"):
        transaction_domain_network_id(domain + b"\x00", "payload")


def test_signed_hash_uses_compact_external_entrypoint_domain() -> None:
    payload = b"x" * 128
    signed = signed_transaction(payload, b"first-signature")
    differently_signed = signed_transaction(payload, b"second-signature")
    expected_prefix = b"\x00\x00\x00\x00\x80\x01"
    assert compact_length(len(payload)) == b"\x80\x01"
    assert signed_transaction_entrypoint_hash_hex(signed) == iroha_hash_hex(
        expected_prefix + payload
    )
    assert signed_transaction_entrypoint_hash_hex(
        signed
    ) == signed_transaction_entrypoint_hash_hex(differently_signed)
    assert signed_transaction_entrypoint_hash_hex(signed) != iroha_hash_hex(signed)
    with pytest.raises(ValueError, match="trailing or legacy"):
        signed_transaction_entrypoint_hash_hex(signed + encode_field(b"\x00"))
