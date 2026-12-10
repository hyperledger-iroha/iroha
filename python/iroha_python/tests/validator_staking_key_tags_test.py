"""Validator-staking ``PublicKey`` wire tags are the Rust ``Algorithm`` discriminants.

``validator_staking._key_encode`` writes and ``_key_decode`` reads the position of an
algorithm in ``_ALGORITHMS``, so that position must be the ``iroha_crypto::Algorithm``
discriminant (``crates/iroha_crypto/src/algorithm.rs``). Accounts are ordered by the
account-ID owner's wire-tag table, checked in ``account_id_owner_test.py``.
Read statically: importing ``validator_staking`` needs the native extension.
"""

from __future__ import annotations

import ast
import re
from pathlib import Path

_REPO = Path(__file__).resolve().parents[3]
STAKING_PATH = _REPO / "python/iroha_python/src/iroha_python/validator_staking.py"
ALGORITHM_PATH = _REPO / "crates/iroha_crypto/src/algorithm.rs"

# `iroha_crypto::Algorithm` wire tags (its `#[repr(u8)]` discriminants).
EXPECTED_WIRE_TAGS = {
    "ed25519": 0,
    "secp256k1": 1,
    "bls_normal": 2,
    "bls_small": 3,
    "ml-dsa": 4,
    "gost3410-2012-256-paramset-a": 5,
    "gost3410-2012-256-paramset-b": 6,
    "gost3410-2012-256-paramset-c": 7,
    "gost3410-2012-512-paramset-a": 8,
    "gost3410-2012-512-paramset-b": 9,
    "sm2": 10,
    "ml-dsa-87": 11,
    "aigis-sig2-sm3": 12,
}


def _rust_wire_tags():
    source = ALGORITHM_PATH.read_text(encoding="utf-8")
    names = dict(re.findall(r'pub const ([A-Z0-9_]+): &str = "([^"]+)";', source))
    enum = re.search(r"pub enum Algorithm \{(.*?)\n\}", source, re.S)
    assert enum, "algorithm.rs no longer defines `pub enum Algorithm`"
    discriminants = {
        variant: int(tag) for variant, tag in re.findall(r"^\s*(\w+) = (\d+),", enum.group(1), re.M)
    }
    body = re.search(
        r"pub const fn as_static_str\(self\) -> &'static str \{(.*?)\n    \}", source, re.S
    )
    assert body, "algorithm.rs no longer defines `Algorithm::as_static_str`"
    arms = dict(re.findall(r"Self::(\w+) => ([A-Z0-9_]+),", body.group(1)))
    assert set(arms) == set(discriminants)
    return {names[arms[variant]]: tag for variant, tag in discriminants.items()}


def _staking_algorithms():
    tree = ast.parse(STAKING_PATH.read_text(encoding="utf-8"))
    for node in tree.body:
        if isinstance(node, ast.Assign) and any(
            isinstance(target, ast.Name) and target.id == "_ALGORITHMS" for target in node.targets
        ):
            return ast.literal_eval(node.value)
    raise AssertionError("validator_staking.py no longer defines _ALGORITHMS")


def test_pinned_wire_tags_are_the_rust_algorithm_discriminants():
    assert _rust_wire_tags() == EXPECTED_WIRE_TAGS


def test_staking_algorithm_position_is_the_rust_wire_tag():
    algorithms = _staking_algorithms()
    assert len(algorithms) == len(set(algorithms))
    assert {name: position for position, name in enumerate(algorithms)} == EXPECTED_WIRE_TAGS
