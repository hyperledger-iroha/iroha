"""Validator-staking accounts are written, read and ordered through the account-ID owner.

``validator_staking._account_encode``, ``_account_decode`` and ``_account_order`` take
the Norito ``AccountId`` and the controller of an account from
``iroha_torii_client._account_id`` (``specs/account_id_commitment.md`` section 6.7).
The digests are what the staking encoder wrote over the owner corpus before it moved
onto the owner. Native admission and I105 rendering are replaced by the canonical
bytes themselves so the layout is observed without the native wheel.
"""

from __future__ import annotations

import hashlib
import sys
from pathlib import Path

import pytest

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "iroha_torii_client/tests"))
from account_id_owner_test import CORPUS, OLD_SITE_DIGESTS  # noqa: E402

BY_LITERAL = {f"acct-{name}": data for name, data in CORPUS.items()}
LITERAL_BY_CANONICAL = {data: literal for literal, data in BY_LITERAL.items()}


@pytest.fixture
def staking(monkeypatch):
    from iroha_python import address
    from iroha_python import validator_staking as staking

    monkeypatch.setattr(address, "_admit_canonical_address", lambda canonical: None)
    monkeypatch.setattr(address, "_admit_account_public_key", lambda curve, public_key: None)
    monkeypatch.setattr(
        staking.AccountAddress,
        "from_i105",
        classmethod(lambda cls, text, expected=None: cls.from_canonical_bytes(BY_LITERAL[text])),
    )
    monkeypatch.setattr(
        staking.AccountAddress,
        "to_i105",
        lambda self, discriminant=None: LITERAL_BY_CANONICAL[self.canonical_bytes()],
    )
    monkeypatch.setattr(staking, "public_key_multihash", lambda algorithm, key: (algorithm, bytes(key)))
    monkeypatch.setattr(staking, "parse_public_key_multihash", lambda literal: literal)
    return staking


@pytest.mark.parametrize("literal", sorted(BY_LITERAL))
def test_account_encoder_keeps_its_pre_owner_bytes(staking, literal):
    encoded = staking._account_encode(literal)
    assert hashlib.sha256(encoded).hexdigest() == OLD_SITE_DIGESTS[literal[len("acct-"):]]


@pytest.mark.parametrize("literal", sorted(BY_LITERAL))
def test_account_decoder_inverts_the_encoder(staking, literal):
    assert staking._account_decode(staking._account_encode(literal)) == literal


def test_account_decoder_refuses_unknown_variants_and_trailing_bytes(staking):
    encoded = staking._account_encode("acct-single-01")
    with pytest.raises(ValueError):
        staking._account_decode(encoded + b"\x00")
    with pytest.raises(ValueError):
        staking._account_decode((2).to_bytes(4, "little") + encoded[4:])


def test_account_order_puts_single_keys_first_by_wire_tag_then_key(staking):
    literals = sorted(BY_LITERAL)
    ordered = sorted(reversed(literals), key=staking._account_order)
    singles = [literal for literal in ordered if "single" in literal]
    assert ordered[: len(singles)] == singles
    tags = {0x01: 0, 0x04: 1, 0x03: 2, 0x05: 3, 0x02: 4, 0x0A: 5, 0x0B: 6, 0x0C: 7,
            0x0D: 8, 0x0E: 9, 0x0F: 10, 0x10: 11, 0x11: 12}
    keys = [(tags[BY_LITERAL[literal][2]], BY_LITERAL[literal]) for literal in singles]
    assert [tag for tag, _ in keys] == sorted(tag for tag, _ in keys)
    # The two SM2 accounts are ordered by key payload; the shorter key is a prefix.
    assert singles.index("acct-single-0f") + 1 == singles.index("acct-single-0f-long")
