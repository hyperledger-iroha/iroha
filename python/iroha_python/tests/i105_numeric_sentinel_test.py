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

from iroha_python import address as address_module
from iroha_python import nexus_app, sorafs_replication
from iroha_python.address import AccountAddress, AccountAddressError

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
    """Stand in for the native codec with what Rust decodes each literal to.

    ``literals`` maps a literal to the chain Rust reads from it and the decoded bytes.
    """

    class Codec:
        def _parse_account_address_v1(self, literal, expected):
            if literal not in literals:
                raise ValueError("invalid account address: unsupported account address format")
            found, canonical = literals[literal]
            if expected is not None and expected != found:
                raise ValueError(
                    "invalid account address: unexpected i105 chain discriminant: "
                    f"expected {expected}, found {found}"
                )
            return canonical

        def _render_account_address_v1(self, canonical, discriminant):
            sentinel = address_module.i105_sentinel_for_discriminant(discriminant)
            return sentinel + address_module.i105_payload(bytes(canonical))

        def _validate_account_address_v1(self, canonical):
            return None

        def _admit_account_public_key_v1(self, curve, public_key):
            return None

    monkeypatch.setattr(address_module, "require_account_codec_v1", lambda: Codec())


def _numeric_literals():
    payload = address_module.i105_payload(SECP256K1_ACCOUNT)
    literals = {f"n{d}{payload}": (d, SECP256K1_ACCOUNT) for d in DISCRIMINANTS}
    literals[TWO_READING_LITERAL] = (41, TWO_READING_ACCOUNT)
    return literals


def test_payload_and_sentinel_of_every_rust_literal():
    count = 0
    for literal, canonical, discriminant in _rust_literals():
        sentinel = address_module.i105_sentinel_for_discriminant(discriminant)
        assert address_module.i105_payload(canonical) == literal[len(sentinel) :]
        assert address_module.split_i105_sentinel(literal, canonical) == (sentinel, discriminant)
        count += 1
    assert count == 25


@pytest.mark.parametrize("discriminant", DISCRIMINANTS)
def test_numeric_sentinel_before_a_payload_that_starts_with_a_digit(discriminant):
    protocol = bytes.fromhex(POSITIVE_IDS["V7"]["id_hex"])
    rust_payload = POSITIVE_IDS["V7"]["i105"]["sora"][len("sora") :]
    for canonical, payload in ((protocol, rust_payload), (SECP256K1_ACCOUNT, None)):
        payload = payload or address_module.i105_payload(canonical)
        assert payload[0] == "2"
        literal = f"n{discriminant}{payload}"
        expected = (f"n{discriminant}", discriminant)
        assert address_module.split_i105_sentinel(literal, canonical) == expected


def test_text_with_two_checksum_readings_is_read_from_the_decoded_bytes():
    shifted = b"\x00" + TWO_READING_ACCOUNT
    assert TWO_READING_LITERAL == "n41" + address_module.i105_payload(TWO_READING_ACCOUNT)
    assert TWO_READING_LITERAL == "n4" + address_module.i105_payload(shifted)
    split = address_module.split_i105_sentinel
    assert split(TWO_READING_LITERAL, TWO_READING_ACCOUNT) == ("n41", 41)
    assert split(TWO_READING_LITERAL, shifted) == ("n4", 4)


def test_account_literals_parse_under_the_chain_rust_decoded(monkeypatch):
    literals = _numeric_literals()
    _rust_owner(monkeypatch, literals)
    for literal, (discriminant, canonical) in literals.items():
        assert AccountAddress.from_i105(literal).canonical_bytes() == canonical
        parsed = AccountAddress.parse_encoded(literal, expected_discriminant=discriminant)
        assert parsed.to_i105(discriminant) == literal
        # The chain a greedy reading of the sentinel would report.
        greedy = int(literal[1 : len(str(discriminant)) + 2])
        with pytest.raises(AccountAddressError, match="unexpected i105 chain discriminant"):
            AccountAddress.parse_encoded(literal, expected_discriminant=greedy)
        assert nexus_app._strict_exact_i105_account_id(literal, "authority") == literal
        assert sorafs_replication._canonical_account_id(literal, "owner") == literal


def test_account_literal_from_another_spelling_is_refused(monkeypatch):
    literals = _numeric_literals()
    _rust_owner(monkeypatch, literals)
    respelled = "n05" + address_module.i105_payload(SECP256K1_ACCOUNT)
    with pytest.raises(ValueError, match="exact canonical I105 account id"):
        nexus_app._strict_exact_i105_account_id(respelled, "authority")
    with pytest.raises(ValueError, match="exact canonical I105 account id"):
        sorafs_replication._canonical_account_id(respelled, "owner")


@pytest.mark.parametrize(
    "sentinel",
    ["n05", "n0", "n753", "n369", "n65536", "n123456", "x", "", "sorа", "n٥"],
)
def test_split_refuses_a_sentinel_that_is_not_canonical(sentinel):
    literal = sentinel + address_module.i105_payload(SECP256K1_ACCOUNT)
    with pytest.raises(AccountAddressError, match="missing the expected chain-discriminant"):
        address_module.split_i105_sentinel(literal, SECP256K1_ACCOUNT)


def test_split_refuses_a_literal_that_does_not_spell_the_address():
    literal = "n5" + address_module.i105_payload(SECP256K1_ACCOUNT)
    with pytest.raises(AccountAddressError, match="does not spell"):
        address_module.split_i105_sentinel(literal, TWO_READING_ACCOUNT)
