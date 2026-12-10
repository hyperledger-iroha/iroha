"""Validation-fee reference providers are checked by account class, as Rust does.

Rust admits a provider whose account is single-key (``AccountClass::SingleKey``,
``crates/iroha_data_model/src/validation_fee.rs``) whatever its curve. Single-key
accounts whose key is longer than 255 bytes (ML-DSA, the default signing algorithm,
ML-DSA-87, AIGIS-sig2-SM3 and long SM2 keys) carry the extended controller tag 2;
the reader used to treat any tag other than 0 as "not single-signature" and refused
them.
"""

from __future__ import annotations

import pytest

from account_id_owner_test import CORPUS
from iroha_torii_client.governance_proposals import _require_distinct_single_key_providers

COMPACT = ["single-01", "single-03", "single-05", "single-0a", "single-0d"]
EXTENDED = ["single-02", "single-10", "single-11", "single-0f-long", "single-01"]


@pytest.mark.parametrize("names", [COMPACT, EXTENDED], ids=["compact", "extended-tag"])
def test_every_single_key_provider_is_admitted(names):
    _require_distinct_single_key_providers([CORPUS[name] for name in names], "binding")


@pytest.mark.parametrize(
    "names",
    [
        COMPACT[:4] + ["multisig-one"],
        COMPACT[:4] + ["single-01"],
        COMPACT[:4],
    ],
    ids=["multisig", "repeated", "four"],
)
def test_multisig_repeated_or_missing_providers_are_refused(names):
    with pytest.raises(TypeError, match="five distinct single-signature provider controllers"):
        _require_distinct_single_key_providers([CORPUS[name] for name in names], "binding")


def test_malformed_header_is_refused():
    with pytest.raises(TypeError, match="five distinct single-signature provider controllers"):
        _require_distinct_single_key_providers(
            [CORPUS[name] for name in COMPACT[:4]] + [b"\x04" + bytes(49)], "binding"
        )
