"""The Nexus app binds an account's signing key by recomputing the account ID.

The 50-byte ID carries no key (``specs/account_id_commitment.md`` sections 6.4 and
6.7). ``nexus_app._single_key_account`` reads only the signing algorithm, the ID's
clear curve byte, and refuses multisig and protocol accounts;
``_require_account_signing_key`` takes the key from the configuration or the
Connect approval and admits it only if ``AccountId::new(key)`` is the account.
I105 parsing is replaced by the canonical bytes so the reads are observed without
the native wheel.
"""

from __future__ import annotations

import sys
from pathlib import Path

import pytest

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "iroha_torii_client/tests"))
from account_id_owner_test import CORPUS, CURVE_KEY_LENGTHS, _key  # noqa: E402

ALGORITHMS = {
    0x01: "ed25519", 0x04: "secp256k1", 0x03: "bls_normal", 0x05: "bls_small",
    0x02: "ml-dsa", 0x0A: "gost3410-2012-256-paramset-a", 0x0B: "gost3410-2012-256-paramset-b",
    0x0C: "gost3410-2012-256-paramset-c", 0x0D: "gost3410-2012-512-paramset-a",
    0x0E: "gost3410-2012-512-paramset-b", 0x0F: "sm2", 0x10: "ml-dsa-87", 0x11: "aigis-sig2-sm3",
}
KEYS = {f"single-{curve:02x}": _key(curve, length) for curve, length in CURVE_KEY_LENGTHS.items()}


@pytest.fixture
def nexus(monkeypatch):
    from iroha_python import address, crypto, nexus_app

    monkeypatch.setattr(
        address.AccountAddress,
        "from_i105",
        classmethod(lambda cls, text, expected_discriminant=None: cls.from_canonical_bytes(CORPUS[text])),
    )
    monkeypatch.setattr(nexus_app, "_exact_account_id_for_chain", lambda literal, *_: literal)
    monkeypatch.setattr(crypto, "SUPPORTED_CRYPTO_ALGORITHMS", tuple(ALGORITHMS.values()))
    return nexus_app


@pytest.mark.parametrize("name", sorted(KEYS))
def test_single_key_accounts_yield_their_algorithm_and_bind_their_key(nexus, name):
    key = KEYS[name]
    algorithm, address = nexus._single_key_account(name, 0x0171)
    assert algorithm == ALGORITHMS[CORPUS[name][1]]
    assert address.canonical_bytes() == CORPUS[name]
    assert nexus._require_account_signing_key(name, 0x0171, ("signing_public_key", key)) == key


@pytest.mark.parametrize("name", ["multisig-one", "multisig-mixed", "protocol"])
def test_multisig_and_protocol_accounts_have_no_signing_key(nexus, name):
    with pytest.raises(nexus.NexusAppError) as failure:
        nexus._single_key_account(name, 0x0171)
    assert failure.value.code == "missing_signing_public_key"


def test_a_key_that_does_not_derive_the_account_is_refused(nexus):
    key = bytearray(KEYS["single-01"])
    key[0] ^= 1
    with pytest.raises(nexus.NexusAppError) as failure:
        nexus._require_account_signing_key("single-01", 0x0171, ("signing_public_key", bytes(key)))
    assert failure.value.code == "approval_account_mismatch"
    with pytest.raises(nexus.NexusAppError) as failure:
        nexus._require_account_signing_key(
            "single-01",
            0x0171,
            ("config.signing_public_key", KEYS["single-01"]),
            ("Connect approval account_public_key", KEYS["single-04"]),
        )
    assert failure.value.code == "approval_account_mismatch"
    assert "Connect approval account_public_key" in str(failure.value)


def test_some_source_must_name_the_key(nexus):
    with pytest.raises(nexus.NexusAppError) as failure:
        nexus._require_account_signing_key("single-01", 0x0171, ("config.signing_public_key", None))
    assert failure.value.code == "missing_signing_public_key"
    assert nexus._resolve_signing_public_key("single-01", KEYS["single-01"], 0x0171) == KEYS["single-01"]
    with pytest.raises(nexus.NexusAppError) as failure:
        nexus._resolve_signing_public_key("single-01", None, 0x0171)
    assert failure.value.code == "missing_signing_public_key"
