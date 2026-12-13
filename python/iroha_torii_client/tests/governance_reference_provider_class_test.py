"""Validation-fee reference providers are checked by account class, as Rust does.

Rust admits a provider whose account is single-key (``AccountClass::SingleKey``,
``crates/iroha_data_model/src/validation_fee.rs``) whatever its curve: header byte
``0x04`` of the 50-byte ID. Multisig (``0x0C``) and protocol (``0x14``) accounts are
refused.
"""

from __future__ import annotations

import pytest

from account_id_owner_test import CORPUS
from iroha_torii_client.governance_proposals import _require_distinct_single_key_providers

COMPACT = ["single-01", "single-03", "single-05", "single-0a", "single-0d"]
LONG_KEYS = ["single-02", "single-10", "single-11", "single-0f-long", "single-01"]


@pytest.mark.parametrize("names", [COMPACT, LONG_KEYS], ids=["short-keys", "long-keys"])
def test_every_single_key_provider_is_admitted(names):
    _require_distinct_single_key_providers([CORPUS[name] for name in names], "binding")


@pytest.mark.parametrize(
    "names",
    [
        COMPACT[:4] + ["multisig-one"],
        COMPACT[:4] + ["protocol"],
        COMPACT[:4] + ["single-01"],
        COMPACT[:4],
    ],
    ids=["multisig", "protocol", "repeated", "four"],
)
def test_multisig_repeated_or_missing_providers_are_refused(names):
    with pytest.raises(TypeError, match="five distinct single-signature provider controllers"):
        _require_distinct_single_key_providers([CORPUS[name] for name in names], "binding")


def test_malformed_header_is_refused():
    with pytest.raises(TypeError, match="five distinct single-signature provider controllers"):
        _require_distinct_single_key_providers(
            [CORPUS[name] for name in COMPACT[:4]] + [b"\x04" + bytes(49)], "binding"
        )
