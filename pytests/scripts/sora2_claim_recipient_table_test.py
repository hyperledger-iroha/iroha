"""Tests for the SORA 2 burn claim recipient table (`specs/account_id_commitment.md` section 9.3.5).

The burns and claims are built from the re-keying vectors
(`fixtures/account/rekey_vectors.json`) and the commitment vectors, so every
expected new recipient is a pinned value of those fixtures.

TODO: deleted with `scripts/sora2_claim_recipient_table.py` after Minamoto's adoption.
"""

from __future__ import annotations

import hashlib
import importlib.util
import json
import random
import sys
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[2]
SCRIPT = ROOT / "scripts" / "sora2_claim_recipient_table.py"


def _load():
    spec = importlib.util.spec_from_file_location("sora2_claim_recipient_table", SCRIPT)
    assert spec is not None and spec.loader is not None
    module = importlib.util.module_from_spec(spec)
    sys.modules[spec.name] = module
    spec.loader.exec_module(module)
    return module


tool = _load()
REKEY = json.loads((ROOT / "fixtures/account/rekey_vectors.json").read_text(encoding="utf-8"))
COMMITMENT = json.loads((ROOT / "fixtures/account/id_commitment_vectors.json").read_text(encoding="utf-8"))
POSITIVE = {case["case_id"]: case for case in REKEY["positive"]}
NEGATIVE = {case["case_id"]: case for case in REKEY["negative"]}
DERIVED = {case["case_id"]: case for case in REKEY["derived"]}
VECTORS = {case["case_id"]: case for case in COMMITMENT["positive"]}
H = 1000


def tx(n: int) -> str:
    return hashlib.sha256(f"sora2-burn-{n}".encode()).hexdigest()


def remark(recipient, version=1) -> str:
    return json.dumps({"type": "soraNexusXorClaim", "version": version, "recipient": recipient}, separators=(",", ":"))


def burn(n, literal=None, *, version=1, block=25_900_000, amount="10", text=None, index=None, hex_text=None):
    record = {"sora2_tx_hash": "0x" + tx(n), "block": block + n, "amount": amount}
    if hex_text is not None:
        record["remark_hex"] = hex_text
    else:
        record["remark"] = text if text is not None else remark(literal, version)
    if index is not None:
        record["burn_index"] = index
    return record


def claim(name, tx_hash, recipient, *, height=10, amount="10", outcome="applied"):
    return {
        "minamoto_tx_hash": name,
        "height": height,
        "outcome": outcome,
        "amount": amount,
        "sora_v2_claim_tx_hash": tx_hash,
        "sora_nexus_claim_recipient": recipient,
    }


def literal(case_id: str) -> str:
    source = POSITIVE.get(case_id) or DERIVED.get(case_id)
    return source["retired_i105"]["sora"]


BURNS = [
    burn(1, literal("R1")),  # unpaid single key
    burn(2, literal("R4"), amount="5.5"),  # consumed multisig
    burn(3, literal("R6")),  # claimed twice
    burn(4, literal("D1")),  # derived protocol account
    burn(5, NEGATIVE["RL3"]["i105"]),  # bad checksum
    burn(6, NEGATIVE["RL6"]["i105"]),  # commitment form in version 1
    burn(7, VECTORS["V1"]["i105"]["sora"], version=2),  # version 2 single key
    burn(8, VECTORS["V7"]["i105"]["sora"], version=2),  # version 2 protocol
    burn(9, literal("R11")),  # GOST key: not checked here
    burn(10, NEGATIVE["RN12"]["i105"]),  # multisig with no members
    burn(11, literal("R2"), index=0),
    burn(11, literal("R2"), index=1),  # two burns in one transaction
    burn(13, hex_text="0x" + remark(literal("R2")).encode().hex(), block=25_000_000),
    burn(14, text='{"type":"soraNexusXorClaim","version":1.0,"recipient":"%s"}' % literal("R1")),
    burn(15, text='{"type":"soraNexusXorClaim","version":1,"version":1,"recipient":"%s"}' % literal("R1")),
    burn(16, hex_text="ff00"),
    burn(17, " " + literal("R1")),
    burn(18, VECTORS["V5"]["i105"]["sora"], version=2),  # version 2 multisig
]
CLAIMS = [
    claim("m-02", "  0x" + tx(2).upper() + "　", literal("R4"), amount="5.50"),
    claim("m-03a", tx(3), literal("R6"), height=20),
    claim("m-03b", "0x" + tx(3), literal("R6"), height=30, amount="1"),
    claim("m-orphan", tx(99), literal("R1"), height=40),
    claim("m-badhash", "0X" + tx(5), literal("R1"), height=50),
    claim("m-after", tx(1), literal("R1"), height=H + 1),
    claim("m-rejected", tx(5), literal("R1"), height=60, outcome="rejected"),
    claim("m-alias", tx(7), "merchant@banka.paynet", height=70),
    claim("m-mismatch", tx(9), literal("R1"), height=80),
]
DERIVED_INPUT = [{"retired_id_hex": DERIVED["D1"]["retired_id_hex"], "domain_ascii": DERIVED["D1"]["domain_ascii"],
                  "fields_hex": DERIVED["D1"]["fields_hex"]}]
STORE = [
    {"sora_v2_claim_tx_hash": "0x" + tx(2), "claimed": True},
    {"sora_v2_claim_tx_hash": tx(1), "claimed": True},
    {"sora_v2_claim_tx_hash": tx(3).upper(), "claimed": True},
    {"sora_v2_claim_tx_hash": "nope", "claimed": True},
    {"sora_v2_claim_tx_hash": tx(7), "claimed": False},
]


@pytest.fixture(scope="module")
def table():
    return tool.build_table(BURNS, CLAIMS, H, DERIVED_INPUT, STORE)


def rows(table, n):
    return [row for row in table["rows"] if row["sora2_tx_hash"] == tx(n)]


def row(table, n):
    (found,) = rows(table, n)
    return found


def test_unpaid_burns_map_to_their_re_keyed_ids(table) -> None:
    single = row(table, 1)
    assert single["consumed"] is False and single["consumed_by"] == []
    assert single["remark_recipient"] == literal("R1")
    assert single["retired_id_hex"] == POSITIVE["R1"]["retired_id_hex"]
    assert single["new_recipient"] == {"id_hex": POSITIVE["R1"]["new_id_hex"], "i105": POSITIVE["R1"]["new_i105"]["sora"]}
    assert "review_reason" not in single
    version_2 = row(table, 7)
    assert version_2["new_recipient"]["id_hex"] == VECTORS["V1"]["id_hex"]
    early = row(table, 13)
    assert early["new_recipient"]["id_hex"] == POSITIVE["R2"]["new_id_hex"]
    assert early["before_reservation_start_block"] is True
    assert single["before_reservation_start_block"] is False


def test_multisig_recipients_are_flagged_for_registration(table) -> None:
    multisig = row(table, 2)
    assert multisig["new_recipient"]["id_hex"] == POSITIVE["R4"]["new_id_hex"]
    assert multisig["multisig"]["needs_registration_unless_in_state_at_h"] is True
    assert multisig["multisig"]["policy"]["threshold"] == 2
    assert [m["weight"] for m in multisig["multisig"]["policy"]["members"]] == [1, 2]
    version_2 = row(table, 18)
    assert version_2["new_recipient"]["id_hex"] == VECTORS["V5"]["id_hex"]
    assert version_2["multisig"] == {"policy": None, "needs_registration_unless_in_state_at_h": True}


@pytest.mark.parametrize(
    ("n", "reason"),
    [
        (4, "derived protocol account (D, domain iroha-native-asset-escrow-v1): maps to protocol ID "
            + DERIVED["D1"]["new_id_hex"]),
        (5, "bad_checksum: ERR_CHECKSUM_MISMATCH"),
        (6, "commitment_form_literal: ERR_INVALID_NORM_VERSION"),
        (8, "protocol-class recipient"),
        (9, "key validity of gost3410-2012-256-paramset-a is not checked by this tool"),
        (10, "invalid_multisig_policy: ERR_INVALID_MULTISIG_POLICY (policy has no members)"),
        (14, "remark version 1.0 is not the JSON integer 1 or 2"),
        (15, "remark repeats a JSON key"),
        (16, "remark is not UTF-8"),
        (17, "recipient has surrounding whitespace"),
    ],
)
def test_review_reasons(table, n: int, reason: str) -> None:
    found = row(table, n)
    assert found["review_reason"].startswith(reason)
    assert "new_recipient" not in found


def test_several_burns_in_one_transaction_go_to_review(table) -> None:
    both = rows(table, 11)
    assert [r["burn_index"] for r in both] == [0, 1]
    for found in both:
        assert found["review_reason"].startswith("several burns in one SORA 2 transaction")
        assert found["retired_id_hex"] == POSITIVE["R2"]["retired_id_hex"]


def test_consumed_burns_are_refused(table) -> None:
    assert table["consumed_hashes"] == sorted([tx(2), tx(3), tx(7), tx(9), tx(99)])
    assert row(table, 2)["consumed"] is True and row(table, 2)["consumed_by"] == ["m-02"]
    consumed = table["consumed_hashes"]
    for spelling in (tx(2), "0x" + tx(2), tx(2).upper(), "\t0x" + tx(2) + "\n"):
        assert tool.claim_refusal(spelling, consumed) == "SORA 2 hash already claimed"
    assert tool.claim_refusal(tx(1), consumed) is None
    assert tool.claim_refusal("0X" + tx(1), consumed) == "not a SORA 2 transaction hash the executor accepts"
    assert tool.claim_refusal(None, consumed) == "not a SORA 2 transaction hash the executor accepts"


def test_double_claims_are_listed(table) -> None:
    (double,) = table["claimed_more_than_once"]
    assert double["sora2_tx_hash"] == tx(3)
    assert [c["minamoto_tx_hash"] for c in double["claims"]] == ["m-03a", "m-03b"]
    assert row(table, 3)["consumed_by"] == ["m-03a", "m-03b"]


def test_claim_side_lists(table) -> None:
    assert [c["minamoto_tx_hash"] for c in table["orphan_claims"]] == ["m-orphan"]
    assert [c["minamoto_tx_hash"] for c in table["unparseable_claim_hashes"]] == ["m-badhash"]
    assert table["unparseable_claim_hashes"][0]["metadata_value"] == json.dumps("0X" + tx(5))
    assert [c["minamoto_tx_hash"] for c in table["claims_after_height"]] == ["m-after"]
    assert row(table, 1)["consumed"] is False
    assert [c["minamoto_tx_hash"] for c in table["rejected_claims"]] == ["m-rejected"]
    assert row(table, 5)["consumed"] is False
    (alias,) = table["alias_recipients_to_resolve_at_height"]
    assert alias["minamoto_tx_hash"] == "m-alias" and alias["recipient"] == {"kind": "alias", "alias": "merchant@banka.paynet"}
    assert row(table, 7)["consumed"] is True
    assert [m["claim"]["minamoto_tx_hash"] for m in table["amount_mismatches"]] == ["m-03b"]
    (mismatch,) = table["recipient_mismatches"]
    assert mismatch["claim"]["minamoto_tx_hash"] == "m-mismatch"
    assert mismatch["remark_retired_id_hex"] == POSITIVE["R11"]["retired_id_hex"]


def test_reconciliation_with_the_store(table) -> None:
    assert table["reconciliation"] == {
        "claimed_in_store_not_consumed_on_chain": [tx(1)],
        "consumed_on_chain_not_claimed_in_store": sorted([tx(7), tx(9), tx(99)]),
        "store_hashes_claimed_twice": [],
        "store_unparseable_hashes": [json.dumps("nope")],
    }


def test_output_and_digest_are_byte_stable_across_runs_and_input_order(table) -> None:
    text = tool.render(table)
    body = {key: value for key, value in table.items() if key != "digest"}
    assert table["digest"] == hashlib.sha256(tool.render(body).encode("utf-8")).hexdigest()
    for seed in range(5):
        shuffle = random.Random(seed)
        burns, claims, store = list(BURNS), list(CLAIMS), list(STORE)
        shuffle.shuffle(burns)
        shuffle.shuffle(claims)
        shuffle.shuffle(store)
        again = tool.build_table(burns, claims, H, DERIVED_INPUT, store)
        assert tool.render(again) == text
    assert tool.render(tool.build_table(BURNS, CLAIMS, H, DERIVED_INPUT, STORE)) == text


def test_cli_writes_the_same_bytes(tmp_path: Path, table, capsys) -> None:
    paths = {}
    for name, value in (("burns", BURNS), ("claims", CLAIMS), ("derived", DERIVED_INPUT), ("store", STORE)):
        paths[name] = tmp_path / f"{name}.json"
        paths[name].write_text(json.dumps(value), encoding="utf-8")
    out = tmp_path / "table.json"
    arguments = ["--burns", str(paths["burns"]), "--claims", str(paths["claims"]), "--height", str(H),
                 "--derived", str(paths["derived"]), "--store", str(paths["store"]), "--out", str(out)]
    assert tool.main(arguments) == 0
    assert out.read_text(encoding="utf-8") == tool.render(table)
    assert table["digest"] in capsys.readouterr().out


def test_input_errors_are_refused() -> None:
    with pytest.raises(tool.InputError, match="repeats"):
        tool.build_table([BURNS[0], BURNS[0]], [], H)
    with pytest.raises(tool.InputError, match="amount must be a decimal string"):
        tool.build_table([{**BURNS[0], "amount": 10}], [], H)
    with pytest.raises(tool.InputError, match="outcome"):
        tool.build_table([], [{**CLAIMS[0], "outcome": "committed"}], H)
    with pytest.raises(tool.InputError, match="exactly one of"):
        tool.build_table([{**BURNS[0], "remark_hex": "00"}], [], H)


def test_hash_spelling_follows_the_executor() -> None:
    digits = tx(1)
    assert tool.normalize_claim_hash(digits.upper()) == digits
    assert tool.normalize_claim_hash("0x" + digits) == digits
    assert tool.normalize_claim_hash("　\u00850x" + digits + " ") == digits
    for refused in ("0X" + digits, digits[:-1], digits + "0", "\u001c" + digits, "﻿" + digits, 7, None, ""):
        assert tool.normalize_claim_hash(refused) is None, repr(refused)


def test_remark_versions_select_their_parser() -> None:
    assert tool.parse_remark(remark("x", 2)) == (2, "x")
    for text, reason in (
        (remark("x", 3), "remark version 3"),
        (remark("x", True), "remark version true"),
        ('{"type":"other","version":1,"recipient":"x"}', "remark type"),
        ('{"type":"soraNexusXorClaim","version":1,"recipient":"x","extra":0}', "remark keys"),
        ('{"type":"soraNexusXorClaim","version":NaN,"recipient":"x"}', "remark contains the non-JSON constant"),
        ('["soraNexusXorClaim"]', "remark is not a JSON object"),
        ("not json", "remark is not JSON"),
        ('{"type":"soraNexusXorClaim","version":1,"recipient":"\\ud800"}', "remark recipient is not Unicode text"),
    ):
        with pytest.raises(tool.Review) as raised:
            tool.parse_remark(text)
        assert raised.value.reason.startswith(reason), text
    # A version 2 remark never falls back to the retired parser, and the reverse.
    assert tool.resolve_recipient(remark(literal("R1"), 2), {})["review_reason"].startswith("malformed literal")
    assert tool.resolve_recipient(remark(VECTORS["V1"]["i105"]["sora"], 1), {})["review_reason"].startswith(
        "commitment_form_literal"
    )


def test_every_positive_vector_resolves_or_names_its_unchecked_key() -> None:
    for case in REKEY["positive"]:
        resolved = tool.resolve_recipient(remark(case["retired_i105"]["sora"]), {})
        if case["key_check"] == "full":
            assert resolved["new_recipient"]["id_hex"] == case["new_id_hex"], case["case_id"]
        else:
            assert resolved["review_reason"].startswith("key validity of"), case["case_id"]
