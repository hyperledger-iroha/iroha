"""An I105 literal's sentinel is read as Rust reads it.

The payload alphabet starts with the digits 1 to 9, so the text alone does not say where
a numeric sentinel (``n<decimal>``) ends: ``n52…`` may be chain 5 with a payload that
starts with ``2``. Rust (``account/address/decode.rs``) tries each canonical reading of one
to five digits and keeps the one that decodes to an address spelling the literal, so the
sentinel is the text before the decoded address's payload.
"""

from __future__ import annotations

import json
from pathlib import Path

import pytest

from iroha_torii_client import _account_id
from iroha_torii_client.client import inspect_i105_network_prefix

_REPO = Path(__file__).resolve().parents[3]
ADDRESS_VECTORS = json.loads(
    (_REPO / "fixtures/account/address_vectors.json").read_text(encoding="utf-8")
)
COMMITMENT_VECTORS = json.loads(
    (_REPO / "fixtures/account/id_commitment_vectors.json").read_text(encoding="utf-8")
)
POSITIVE_IDS = {vector["case_id"]: vector for vector in COMMITMENT_VECTORS["positive"]}

# An embedded-controller secp256k1 account (account/address.rs): header 0x02, single-key tag,
# curve 0x04, key length, then the key of id_commitment_vectors.json V2. Its payload starts
# with the digit symbol "2".
SECP256K1_ACCOUNT = bytes((0x02, 0x00, 0x04, 0x21)) + bytes.fromhex(
    POSITIVE_IDS["V2"]["controller"]["public_key_hex"]
)
# Two readings of this literal decode to bytes whose checksum and rendering match: under n4,
# 0x00 followed by the account below, and under n41 the account itself. Its key was chosen so
# that the two byte strings share their Bech32m checksum. Rust's parser refuses the n4 bytes
# (header 0x00, normalization version 0), so Rust reads chain 41.
TWO_READING_ACCOUNT = bytes((0x02, 0x00, 0x04, 0x21)) + bytes.fromhex(
    "02c540b8a4eeaa3c32a3240bf42617e5befbf2be970929823b65b72864062fde88"
)
TWO_READING_LITERAL = "n412QHHｴﾐeUVGﾎQBXﾃ8cｼiﾉﾏｳｸﾊabvｷﾈJﾀ2ﾀxﾙﾆVNDﾂ6ｹtM28FD3Q"
DISCRIMINANTS = (5, 42, 421, 4242)


def _rust_literals():
    for case in ADDRESS_VECTORS["cases"]["positive"]:
        encodings = case["encodings"]
        yield (
            encodings["i105"]["string"],
            bytes.fromhex(encodings["canonical_hex"][2:]),
            encodings["i105"]["prefix"],
        )
    for vector in COMMITMENT_VECTORS["positive"]:
        for name, discriminant in COMMITMENT_VECTORS["layout"]["chain_discriminants"].items():
            yield vector["i105"][name], bytes.fromhex(vector["id_hex"]), discriminant


def _rust_owner(monkeypatch, literals):
    """Stand in for the native codec: return what Rust decodes each literal to."""

    class Codec:
        def _parse_account_address_v1(self, literal, expected_discriminant):
            assert expected_discriminant is None
            try:
                return literals[literal]
            except KeyError:
                raise ValueError("invalid account address: unsupported account address format")

    monkeypatch.setattr(_account_id, "_native_account_codec", lambda: Codec())


def test_payload_and_sentinel_of_every_rust_literal():
    count = 0
    for literal, canonical, discriminant in _rust_literals():
        sentinel = _account_id.i105_sentinel(discriminant)
        assert _account_id.i105_payload(canonical) == literal[len(sentinel) :]
        assert _account_id.split_i105_sentinel(literal, canonical) == (sentinel, discriminant)
        count += 1
    assert count == 25
    # Address-vector negative case: the first account under chain 754.
    n754 = next(
        case["input"]
        for case in ADDRESS_VECTORS["cases"]["negative"]
        if case["case_id"] == "i105-prefix-mismatch"
    )
    first = ADDRESS_VECTORS["cases"]["positive"][0]["encodings"]["canonical_hex"][2:]
    assert _account_id.split_i105_sentinel(n754, bytes.fromhex(first)) == ("n754", 754)


@pytest.mark.parametrize("discriminant", DISCRIMINANTS)
def test_numeric_sentinel_before_a_payload_that_starts_with_a_digit(discriminant):
    protocol = bytes.fromhex(POSITIVE_IDS["V7"]["id_hex"])
    rust_payload = POSITIVE_IDS["V7"]["i105"]["sora"][len("sora") :]
    for canonical, payload in ((protocol, rust_payload), (SECP256K1_ACCOUNT, None)):
        payload = payload or _account_id.i105_payload(canonical)
        assert payload[0] == "2"
        literal = f"n{discriminant}{payload}"
        expected = (f"n{discriminant}", discriminant)
        assert _account_id.split_i105_sentinel(literal, canonical) == expected


def test_text_with_two_checksum_readings_is_read_from_the_decoded_bytes():
    shifted = b"\x00" + TWO_READING_ACCOUNT
    assert TWO_READING_LITERAL == "n41" + _account_id.i105_payload(TWO_READING_ACCOUNT)
    assert TWO_READING_LITERAL == "n4" + _account_id.i105_payload(shifted)
    assert _account_id.split_i105_sentinel(TWO_READING_LITERAL, TWO_READING_ACCOUNT) == (
        "n41",
        41,
    )
    assert _account_id.split_i105_sentinel(TWO_READING_LITERAL, shifted) == ("n4", 4)


def test_inspect_reports_the_chain_rust_decoded(monkeypatch):
    payload = _account_id.i105_payload(SECP256K1_ACCOUNT)
    literals = {f"n{d}{payload}": SECP256K1_ACCOUNT for d in DISCRIMINANTS}
    literals[TWO_READING_LITERAL] = TWO_READING_ACCOUNT
    first = ADDRESS_VECTORS["cases"]["positive"][0]["encodings"]
    literals[first["i105"]["string"]] = bytes.fromhex(first["canonical_hex"][2:])
    _rust_owner(monkeypatch, literals)

    for discriminant in DISCRIMINANTS:
        literal = f"n{discriminant}{payload}"
        prefix = inspect_i105_network_prefix(literal)
        assert (prefix.sentinel, prefix.chain_discriminant, prefix.profile) == (
            f"n{discriminant}",
            discriminant,
            None,
        )
        same = inspect_i105_network_prefix(literal, expected_chain_discriminant=discriminant)
        assert same == prefix
        # The chain a greedy reading of the sentinel would report.
        greedy = int(f"{discriminant}2")
        with pytest.raises(ValueError, match="discriminant mismatch"):
            inspect_i105_network_prefix(literal, expected_chain_discriminant=greedy)
    assert inspect_i105_network_prefix(TWO_READING_LITERAL).chain_discriminant == 41
    sora = inspect_i105_network_prefix(first["i105"]["string"], expected_chain_discriminant=0x02F1)
    assert (sora.sentinel, sora.profile) == ("sora", "minamoto")


@pytest.mark.parametrize(
    "sentinel",
    ["n05", "n0", "n753", "n369", "n65536", "n123456", "x", "", "sor\u0430", "n\u0665"],
)
def test_split_refuses_a_sentinel_that_is_not_canonical(sentinel):
    literal = sentinel + _account_id.i105_payload(SECP256K1_ACCOUNT)
    with pytest.raises(ValueError, match="missing the expected chain-discriminant sentinel"):
        _account_id.split_i105_sentinel(literal, SECP256K1_ACCOUNT)


def test_split_refuses_a_literal_that_does_not_spell_the_address():
    literal = "n5" + _account_id.i105_payload(SECP256K1_ACCOUNT)
    with pytest.raises(ValueError, match="does not spell"):
        _account_id.split_i105_sentinel(literal, TWO_READING_ACCOUNT)
    with pytest.raises(TypeError):
        _account_id.split_i105_sentinel(literal, bytearray(SECP256K1_ACCOUNT))
