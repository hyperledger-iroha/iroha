"""The Nexus app reads an approved account's signing key through the account-ID owner.

``nexus_app._account_controller`` takes the key and its curve from
``iroha_torii_client._account_id.read_account_controller`` and refuses multisig
accounts (``specs/account_id_commitment.md`` section 6.7). Native admission is
replaced by the canonical bytes so the reads are observed without the native wheel.
"""

from __future__ import annotations

import sys
from pathlib import Path

import pytest

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "iroha_torii_client/tests"))
from account_id_owner_test import CORPUS  # noqa: E402

ALGORITHMS = {
    0x01: "ed25519", 0x04: "secp256k1", 0x03: "bls_normal", 0x05: "bls_small",
    0x02: "ml-dsa", 0x0A: "gost3410-2012-256-paramset-a", 0x0B: "gost3410-2012-256-paramset-b",
    0x0C: "gost3410-2012-256-paramset-c", 0x0D: "gost3410-2012-512-paramset-a",
    0x0E: "gost3410-2012-512-paramset-b", 0x0F: "sm2", 0x10: "ml-dsa-87", 0x11: "aigis-sig2-sm3",
}


@pytest.fixture
def nexus(monkeypatch):
    from iroha_python import address, nexus_app

    monkeypatch.setattr(address, "_admit_canonical_address", lambda canonical: None)
    monkeypatch.setattr(address, "_admit_account_public_key", lambda curve, public_key: None)
    monkeypatch.setattr(
        address.AccountAddress,
        "from_i105",
        classmethod(lambda cls, text, expected_discriminant=None: cls.from_canonical_bytes(CORPUS[text])),
    )
    monkeypatch.setattr(nexus_app, "_exact_account_id_for_chain", lambda literal, *_: literal)
    return nexus_app


@pytest.mark.parametrize("name", sorted(name for name in CORPUS if name.startswith("single")))
def test_single_key_accounts_yield_their_algorithm_and_key(nexus, name):
    canonical = CORPUS[name]
    key = canonical[4:] if canonical[1] == 0 else canonical[5:]
    algorithm, public_key = nexus._account_controller(name, 0x0171)
    assert (algorithm, public_key) == (ALGORITHMS[canonical[2]], key)
    assert nexus._require_account_signing_key(name, 0x0171, ("signing_public_key", key)) == key


@pytest.mark.parametrize("name", sorted(name for name in CORPUS if name.startswith("multisig")))
def test_multisig_accounts_have_no_signing_key(nexus, name):
    with pytest.raises(nexus.NexusAppError) as failure:
        nexus._account_controller(name, 0x0171)
    assert failure.value.code == "missing_signing_public_key"


def test_a_key_that_is_not_the_controller_is_refused(nexus):
    key = bytearray(CORPUS["single-01"][4:])
    key[0] ^= 1
    with pytest.raises(nexus.NexusAppError) as failure:
        nexus._require_account_signing_key("single-01", 0x0171, ("signing_public_key", bytes(key)))
    assert failure.value.code == "approval_account_mismatch"
