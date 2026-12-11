"""The identifier receipt encodes every single-key account as the Rust ``AccountId``.

``identifier_receipts._identifier_account_id_payload`` re-encodes the account of a
resolver-signed receipt payload from its canonical address bytes through the account-ID
owner (``_account_id``). Keys longer than 255 bytes (ML-DSA, ML-DSA-87, AIGIS-sig2-SM3)
use the extended single-key controller tag, and each account curve identifier maps to
its ``iroha_crypto::Algorithm`` wire tag (checked against Rust in
``account_id_owner_test.py``). Multisig accounts are refused by this verifier.
"""

from __future__ import annotations

import hashlib
import json
from pathlib import Path

import pytest

from iroha_torii_client.identifier_receipts import (
    _identifier_account_id_payload,
    _identifier_byte_vec,
    _identifier_sized_field,
    _identifier_u32,
)

from account_id_owner_test import CORPUS, OLD_SITE_DIGESTS

_REPO = Path(__file__).resolve().parents[3]
ML_DSA_FIXTURE_PATH = _REPO / "fixtures/sdk/nexus_connect_transfer_ml_dsa_v1.json"


def _account_payload(algorithm_tag: int, key: bytes) -> bytes:
    key_vec = _identifier_byte_vec(bytes((algorithm_tag,)) + key)
    return _identifier_u32(0, "controller") + _identifier_sized_field(key_vec)


@pytest.mark.parametrize("name", sorted(name for name in CORPUS if name.startswith("single")))
def test_every_single_key_curve_keeps_its_pre_owner_bytes(name):
    encoded = _identifier_account_id_payload(name, lambda _literal: CORPUS[name])
    assert hashlib.sha256(encoded).hexdigest() == OLD_SITE_DIGESTS[name]


def test_extended_ml_dsa_account_matches_the_rust_payload():
    fixture = json.loads(ML_DSA_FIXTURE_PATH.read_text(encoding="utf-8"))
    key = bytes.fromhex(fixture["connect"]["approval_frame"]["signing_public_key_hex"])
    canonical = bytes((0x02, 0x02, 0x02)) + len(key).to_bytes(2, "big") + key
    encoded = _identifier_account_id_payload(
        fixture["transfer_input"]["authority"], lambda _literal: canonical
    )
    assert encoded == _account_payload(4, key)
    assert encoded in bytes.fromhex(fixture["expected"]["payload_bytes_hex"])


def test_extended_aigis_account_uses_wire_tag_twelve():
    key = bytes(range(256)) * 5 + bytes(range(32))
    canonical = bytes((0x02, 0x02, 0x11)) + len(key).to_bytes(2, "big") + key
    assert _identifier_account_id_payload("aigis", lambda _literal: canonical) == _account_payload(
        12, key
    )


def test_compact_single_key_account_is_unchanged():
    key = bytes(range(32))
    canonical = bytes((0x02, 0x00, 0x01, 0x20)) + key
    assert _identifier_account_id_payload("ed25519", lambda _literal: canonical) == (
        _account_payload(0, key)
    )


@pytest.mark.parametrize(
    ("canonical", "message"),
    [
        (bytes((0x02, 0x02, 0x01, 0x00, 0x20)) + bytes(32), "invalid single-key controller"),
        (bytes((0x02, 0x02, 0x02, 0x07, 0xA0)) + bytes(1951), "invalid single-key controller"),
        (bytes((0x02, 0x02, 0x02, 0x07)), "invalid account address payload"),
        (CORPUS["multisig-one"], "multisig controllers are not supported"),
        (bytes((0x02, 0x03, 0x01, 0x00)), "invalid account address payload"),
    ],
    ids=["extended-short-key", "extended-truncated-key", "extended-no-length", "multisig",
         "unknown-tag"],
)
def test_malformed_or_multisig_controllers_are_refused(canonical, message):
    with pytest.raises(ValueError, match=message):
        _identifier_account_id_payload("account", lambda _literal: canonical)
