"""Rust-owned admission, rendering and parsing of the 50-byte account ID.

The vectors are the committed section 10 set of ``specs/account_id_commitment.md``
(``fixtures/account/id_commitment_vectors.json``): every positive ID renders to its
I105 literals and parses back, and the native owner refuses every malformed ID and
literal.
"""

from __future__ import annotations

import importlib.util
import json
import sys
import types
from pathlib import Path

import pytest
from client_test_support import torii_package_root

# Load the owner without the package's HTTP imports: a bare package module lets its
# one relative import (the commitment codec) resolve. Identity operations still
# require the real packaged native owner, with no codec substitute.
MODULE_DIR = torii_package_root()
PACKAGE_NAME = "iroha_torii_client_account_id_test_package"
PACKAGE = types.ModuleType(PACKAGE_NAME)
PACKAGE.__path__ = [str(MODULE_DIR)]
sys.modules[PACKAGE_NAME] = PACKAGE
MODULE_SPEC = importlib.util.spec_from_file_location(
    f"{PACKAGE_NAME}._account_id", MODULE_DIR / "_account_id.py"
)
assert MODULE_SPEC is not None and MODULE_SPEC.loader is not None
ACCOUNT_ID = importlib.util.module_from_spec(MODULE_SPEC)
sys.modules[MODULE_SPEC.name] = ACCOUNT_ID
MODULE_SPEC.loader.exec_module(ACCOUNT_ID)

VECTORS = json.loads(
    (Path(__file__).resolve().parents[3] / "fixtures" / "account" / "id_commitment_vectors.json").read_text(
        encoding="utf-8"
    )
)
DISCRIMINANTS = VECTORS["layout"]["chain_discriminants"]
POSITIVE = VECTORS["positive"]
NEGATIVE_IDS = [
    case for case in VECTORS["negative"] if case["layer"] == "id_bytes" and case["outcome"] == "error"
]
PARSING_IDS = [
    case for case in VECTORS["negative"] if case["layer"] == "id_bytes" and case["outcome"] == "parses"
]
NEGATIVE_LITERALS = [case for case in VECTORS["negative"] if case["layer"] == "i105"]


@pytest.mark.parametrize("vector", POSITIVE, ids=lambda vector: f"{vector['case_id']}-{vector['class']}")
@pytest.mark.parametrize("network", sorted(DISCRIMINANTS))
def test_every_committed_id_renders_and_parses_through_the_native_owner(vector, network) -> None:
    canonical = bytes.fromhex(vector["id_hex"])
    literal = vector["i105"][network]
    discriminant = DISCRIMINANTS[network]

    assert len(canonical) == VECTORS["layout"]["id_len"]
    ACCOUNT_ID.validate_canonical_account_id_bytes(canonical)
    assert ACCOUNT_ID.encode_i105_account_id(canonical, discriminant) == literal
    assert (
        ACCOUNT_ID.decode_canonical_i105_account_id(literal, expected_discriminant=discriminant)
        == canonical
    )
    assert ACCOUNT_ID.decode_canonical_i105_account_id(literal) == canonical


def test_the_committed_ids_cover_every_account_class() -> None:
    assert {vector["class"] for vector in POSITIVE} == {"single", "multisig", "protocol"}


@pytest.mark.parametrize(
    "case", NEGATIVE_IDS, ids=lambda case: f"{case['case_id']}-{case['expected_error']}"
)
def test_the_native_owner_refuses_every_malformed_id(case) -> None:
    malformed = bytes.fromhex(case["input_hex"])

    with pytest.raises(ValueError):
        ACCOUNT_ID.validate_canonical_account_id_bytes(malformed)
    with pytest.raises(ValueError):
        ACCOUNT_ID.encode_i105_account_id(malformed, DISCRIMINANTS["sora"])


@pytest.mark.parametrize("case", PARSING_IDS, ids=lambda case: case["case_id"])
def test_ids_refused_only_at_admission_still_parse_and_render(case) -> None:
    # An unassigned curve byte or a key that does not bind the ID is refused at
    # admission (section 5.3), never by the section 2.3 parser.
    canonical = bytes.fromhex(case["input_hex"])

    ACCOUNT_ID.validate_canonical_account_id_bytes(canonical)
    literal = ACCOUNT_ID.encode_i105_account_id(canonical, DISCRIMINANTS["sora"])
    assert ACCOUNT_ID.decode_canonical_i105_account_id(literal) == canonical


@pytest.mark.parametrize(
    "case", NEGATIVE_LITERALS, ids=lambda case: f"{case['case_id']}-{case['expected_error']}"
)
def test_the_native_owner_refuses_every_malformed_literal(case) -> None:
    with pytest.raises(ValueError):
        ACCOUNT_ID.decode_canonical_i105_account_id(
            case["input"], expected_discriminant=case["chain_discriminant"]
        )


def test_canonical_i105_parser_rejects_noncanonical_sentinel_rerender() -> None:
    literal = POSITIVE[0]["i105"]["sora"]

    with pytest.raises(ValueError, match="(?i)i105 checksum mismatch"):
        ACCOUNT_ID.decode_canonical_i105_account_id("n753" + literal.removeprefix("sora"))
