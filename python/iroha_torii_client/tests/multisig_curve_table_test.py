"""The multisig authority archive writes every account through the account-ID owner.

``client._multisig_account_id_archive`` encodes the authority and sponsor accounts of
a multisig proposal as Norito ``AccountId`` values. It takes them from the owner
module, whose curve table translates each account curve identifier into the
``Algorithm`` wire tag of the shared commitment vectors.
"""

from __future__ import annotations

import hashlib
import json
from pathlib import Path

import pytest

from account_id_owner_test import CORPUS, OLD_SITE_DIGESTS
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
def test_multisig_archive_keeps_its_pre_owner_bytes(monkeypatch, name):
    monkeypatch.setattr(
        client_module._account_id_codec,
        "decode_canonical_i105_account_id",
        lambda literal, **_: CORPUS[literal],
    )
    archive = client_module._multisig_account_id_archive(name)
    assert hashlib.sha256(archive).hexdigest() == OLD_SITE_DIGESTS[name]


def test_multisig_archive_refuses_a_malformed_controller(monkeypatch):
    monkeypatch.setattr(
        client_module._account_id_codec,
        "decode_canonical_i105_account_id",
        lambda literal, **_: CORPUS["multisig-one"][:-1],
    )
    with pytest.raises(RuntimeError, match="invalid canonical account controller"):
        client_module._multisig_account_id_archive("truncated")
