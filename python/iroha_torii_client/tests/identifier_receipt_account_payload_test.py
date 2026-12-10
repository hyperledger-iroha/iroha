"""The identifier receipt encodes every single-key account as the Rust ``AccountId``.

``identifier_receipts._identifier_account_id_payload`` re-encodes the account of a
resolver-signed receipt payload from its canonical address bytes. Keys longer than 255
bytes (ML-DSA, ML-DSA-87, AIGIS-sig2-SM3) use the extended single-key controller tag,
and each account curve identifier maps to its ``iroha_crypto::Algorithm`` wire tag.
"""

from __future__ import annotations

import ast
import json
import re
from pathlib import Path

import pytest

from iroha_torii_client.identifier_receipts import (
    _identifier_account_id_payload,
    _identifier_byte_vec,
    _identifier_sized_field,
    _identifier_u32,
)

_REPO = Path(__file__).resolve().parents[3]
RECEIPTS_PATH = _REPO / "python/iroha_torii_client/identifier_receipts.py"
CURVE_PATH = _REPO / "crates/iroha_data_model/src/account/curve.rs"
ALGORITHM_PATH = _REPO / "crates/iroha_crypto/src/algorithm.rs"
ML_DSA_FIXTURE_PATH = _REPO / "fixtures/sdk/nexus_connect_transfer_ml_dsa_v1.json"


def _rust_curve_wire_tags():
    algorithm_source = ALGORITHM_PATH.read_text(encoding="utf-8")
    enum = re.search(r"pub enum Algorithm \{(.*?)\n\}", algorithm_source, re.S)
    assert enum, "algorithm.rs no longer defines `pub enum Algorithm`"
    tags = {
        name: int(tag) for name, tag in re.findall(r"^\s*(\w+) = (\d+),", enum.group(1), re.M)
    }
    curve_source = CURVE_PATH.read_text(encoding="utf-8")
    curve_ids = {
        name: int(value)
        for name, value in re.findall(r"pub const (\w+): Self = Self\((\d+)\);", curve_source)
    }
    body = re.search(
        r"pub const fn from_algorithm\(algorithm: Algorithm\) -> Self \{(.*?)\n    \}",
        curve_source,
        re.S,
    )
    assert body, "curve.rs no longer defines `CurveId::from_algorithm`"
    arms = re.findall(r"Algorithm::(\w+) => Self::(\w+),", body.group(1))
    assert {variant for variant, _ in arms} == set(tags)
    return {curve_ids[constant]: tags[variant] for variant, constant in arms}


def _receipt_curve_wire_tags():
    tree = ast.parse(RECEIPTS_PATH.read_text(encoding="utf-8"))
    for node in tree.body:
        if isinstance(node, ast.Assign) and any(
            isinstance(target, ast.Name) and target.id == "_IDENTIFIER_COMPACT_ALGORITHM_TAGS"
            for target in node.targets
        ):
            return ast.literal_eval(node.value)
    raise AssertionError("identifier_receipts.py no longer defines its curve tag table")


def _account_payload(algorithm_tag: int, key: bytes) -> bytes:
    key_vec = _identifier_byte_vec(bytes((algorithm_tag,)) + key)
    return _identifier_u32(0, "controller") + _identifier_sized_field(key_vec)


def test_curve_table_maps_every_rust_account_curve_to_its_wire_tag():
    expected = _rust_curve_wire_tags()
    assert len(expected) == 13
    assert _receipt_curve_wire_tags() == expected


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
        (bytes((0x02, 0x01, 0x01, 0x00)), "multisig controllers are not supported"),
        (bytes((0x02, 0x03, 0x01, 0x00)), "invalid account address payload"),
    ],
    ids=["extended-short-key", "extended-truncated-key", "extended-no-length", "multisig",
         "unknown-tag"],
)
def test_malformed_controllers_are_refused(canonical, message):
    with pytest.raises(ValueError, match=message):
        _identifier_account_id_payload("account", lambda _literal: canonical)
