"""The multisig authority archive writes every account through the account-ID owner.

``client._multisig_account_id_archive`` encodes the authority and sponsor accounts of
a multisig proposal as Norito ``AccountId`` values: the counted 50 ID bytes of any
account class. The owner's curve table translates each account curve identifier
into the ``Algorithm`` wire tag of the shared commitment vectors.
"""

from __future__ import annotations

import json
from pathlib import Path

import pytest

from account_id_owner_test import CORPUS
from iroha_torii_client import client as client_module
from iroha_torii_client._account_id import ACCOUNT_CURVE_WIRE_TAGS

FIXTURE_PATH = Path(__file__).resolve().parents[3] / "fixtures/account/id_commitment_vectors.json"


def test_owner_curve_table_matches_the_shared_commitment_vectors():
    algorithms = json.loads(FIXTURE_PATH.read_text(encoding="utf-8"))["algorithms"]
    expected = {entry["curve_id"]: entry["public_key_wire_tag"] for entry in algorithms}
    assert len(expected) == 13
    assert ACCOUNT_CURVE_WIRE_TAGS == expected
    assert ACCOUNT_CURVE_WIRE_TAGS[0x10] == 11  # ML-DSA-87
    assert ACCOUNT_CURVE_WIRE_TAGS[0x11] == 12  # AIGIS-sig2-SM3


@pytest.mark.parametrize("name", sorted(CORPUS))
def test_multisig_archive_writes_the_counted_id(monkeypatch, name):
    monkeypatch.setattr(
        client_module._account_id_codec,
        "decode_canonical_i105_account_id",
        lambda literal, **_: CORPUS[literal],
    )
    archive = client_module._multisig_account_id_archive(name)
    assert archive == (50).to_bytes(8, "little") + CORPUS[name]


def test_multisig_archive_refuses_a_malformed_id(monkeypatch):
    monkeypatch.setattr(
        client_module._account_id_codec,
        "decode_canonical_i105_account_id",
        lambda literal, **_: CORPUS["multisig-one"][:-1],
    )
    with pytest.raises(RuntimeError, match="invalid canonical account ID"):
        client_module._multisig_account_id_archive("truncated")
