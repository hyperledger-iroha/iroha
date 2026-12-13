"""The identifier receipt encodes every account as the Rust ``AccountId``.

``identifier_receipts._identifier_account_id_payload`` re-encodes the account of a
resolver-signed receipt payload from its canonical ID bytes through the account-ID
owner (``_account_id``): the ``Vec<u8>`` of the 50 ID bytes
(``specs/account_id_commitment.md`` section 2.3). Every account class encodes the
same way, so multisig accounts are no longer refused.
"""

from __future__ import annotations

import json
from pathlib import Path

import pytest

from iroha_torii_client.account_id_commitment import AccountIdBytes
from iroha_torii_client.identifier_receipts import _identifier_account_id_payload

from account_id_owner_test import CORPUS

_REPO = Path(__file__).resolve().parents[3]
ML_DSA_FIXTURE_PATH = _REPO / "fixtures/sdk/nexus_connect_transfer_ml_dsa_v1.json"


@pytest.mark.parametrize("name", sorted(CORPUS))
def test_every_account_class_is_the_counted_id(name):
    encoded = _identifier_account_id_payload(name, lambda _literal: CORPUS[name])
    assert encoded == (50).to_bytes(8, "little") + CORPUS[name]


def test_ml_dsa_account_matches_the_rust_payload():
    fixture = json.loads(ML_DSA_FIXTURE_PATH.read_text(encoding="utf-8"))
    authority = fixture["transfer_input"]["authority"]
    discriminant, account = AccountIdBytes.from_i105(authority)
    approval = fixture["connect"]["approval_frame"]
    assert discriminant == fixture["transfer_input"]["account_chain_discriminant"]
    assert approval["account_id"] == authority
    assert approval["signature_algorithm"] == "ml-dsa"
    public_key = bytes.fromhex(approval["signing_public_key_hex"])
    assert len(public_key) == 1952
    assert account == AccountIdBytes.single_key("ml-dsa", public_key)
    encoded = _identifier_account_id_payload(authority, lambda _literal: account.bytes)
    assert encoded == (50).to_bytes(8, "little") + account.bytes
    payload = bytes.fromhex(fixture["expected"]["payload_bytes_hex"])
    assert encoded in payload
    assert public_key not in payload


@pytest.mark.parametrize(
    "canonical",
    [
        b"",
        CORPUS["single-01"][:-1],
        CORPUS["single-01"] + b"\x00",
        b"\x02\x00\x01\x20" + bytes(32),
        b"\x0a" + CORPUS["multisig-one"][1:],
        b"\x04\x00" + CORPUS["single-01"][2:],
    ],
    ids=["empty", "short", "long", "embedded-key-layout", "retired-multisig-header", "zero-curve"],
)
def test_malformed_ids_are_refused(canonical):
    with pytest.raises(ValueError, match="payload.account_id is not an account ID"):
        _identifier_account_id_payload("account", lambda _literal: canonical)


def test_domain_literals_are_refused_before_decoding():
    with pytest.raises(ValueError, match="canonical I105 account id"):
        _identifier_account_id_payload("alice@wonderland", lambda _literal: CORPUS["single-01"])
