"""Validator-staking accounts are written, read and ordered through the account-ID owner.

``validator_staking._account_encode`` and ``_account_decode`` take the Norito
``AccountId`` from ``iroha_torii_client._account_id``: the counted 50 ID bytes
(``specs/account_id_commitment.md`` section 2.3). ``_account_order`` is the Rust
``AccountId`` order, the order of those bytes. I105 parsing and rendering are
replaced by the canonical bytes themselves so the layout is observed without the
native wheel.
"""

from __future__ import annotations

import sys
from pathlib import Path

import pytest

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "iroha_torii_client/tests"))
from account_id_owner_test import CORPUS  # noqa: E402

BY_LITERAL = {f"acct-{name}": data for name, data in CORPUS.items()}
LITERAL_BY_CANONICAL = {data: literal for literal, data in BY_LITERAL.items()}


@pytest.fixture
def staking(monkeypatch):
    from iroha_python import address
    from iroha_python import validator_staking as staking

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
def test_account_encoder_writes_the_counted_id(staking, literal):
    assert staking._account_encode(literal) == (50).to_bytes(8, "little") + BY_LITERAL[literal]


@pytest.mark.parametrize("literal", sorted(BY_LITERAL))
def test_account_decoder_inverts_the_encoder(staking, literal):
    assert staking._account_decode(staking._account_encode(literal)) == literal


def test_account_decoder_refuses_other_counts_and_trailing_bytes(staking):
    encoded = staking._account_encode("acct-single-01")
    with pytest.raises(ValueError):
        staking._account_decode(encoded + b"\x00")
    with pytest.raises(ValueError):
        staking._account_decode((49).to_bytes(8, "little") + encoded[8:-1])
    with pytest.raises(ValueError):
        staking._account_decode(encoded[:8] + b"\x02" + encoded[9:])


def test_account_order_is_the_id_byte_order(staking):
    literals = sorted(BY_LITERAL)
    ordered = sorted(reversed(literals), key=staking._account_order)
    assert [BY_LITERAL[literal] for literal in ordered] == sorted(BY_LITERAL.values())
    # Single-key IDs (0x04) sort before multisig (0x0C) and protocol (0x14) IDs.
    assert [BY_LITERAL[literal][0] for literal in ordered] == sorted(
        BY_LITERAL[literal][0] for literal in literals
    )
