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
# The network XOR definition, and an asset any account could have defined.
XOR = "00000000000040008000000000000001"
OTHER = "00000000000040008000000000000002"
# The approved claim signer is R6's account under its retired and adopted ID.
AUTHORITIES = [POSITIVE["R6"]["retired_id_hex"], POSITIVE["R6"]["new_id_hex"]]


def build(*records, definition=XOR, authorities=AUTHORITIES, **options):
    """`build_table` with the pinned definition and the approved claim signer."""

    return tool.build_table(*records, definition=definition, authorities=authorities, **options)


def tx(n: int) -> str:
    return hashlib.sha256(f"sora2-burn-{n}".encode()).hexdigest()


def remark(recipient, version=1) -> str:
    return json.dumps({"type": "soraNexusXorClaim", "version": version, "recipient": recipient}, separators=(",", ":"))


def burn(n, literal=None, *, version=1, block=25_900_000, amount="10", text=None, index=None, hex_text=None):
    record = {"sora2_tx_hash": tx(n), "block": block + n, "amount": amount}
    if hex_text is not None:
        record["remark_hex"] = hex_text
    else:
        record["remark"] = text if text is not None else remark(literal, version)
    if index is not None:
        record["burn_index"] = index
    return record


def retired_hex(case_id: str) -> str:
    return (POSITIVE.get(case_id) or DERIVED.get(case_id))["retired_id_hex"]


def adopted_hex(case_id: str) -> str:
    return (POSITIVE.get(case_id) or DERIVED.get(case_id))["new_id_hex"]


def claim(name, tx_hash, recipient, *, height=10, amount="10", outcome="applied", paid=None,
          signer="R6", definition=XOR, mint_index=0):
    """A mint of a claim transaction; `paid` is the case whose account it paid, by
    default the account its metadata recipient names, and `signer` the case that
    signed it: retired IDs at or below H, adopted IDs above H."""

    if paid is None:
        paid = next(case_id for case_id in (*POSITIVE, *DERIVED) if literal(case_id) == recipient)
    return {
        "minamoto_tx_hash": name,
        "mint_index": mint_index,
        "height": height,
        "outcome": outcome,
        "asset_definition_hex": definition,
        "authority_hex": retired_hex(signer) if height <= H else adopted_hex(signer),
        "amount": amount,
        "mint_destination_hex": retired_hex(paid) if height <= H else adopted_hex(paid),
        "sora_v2_claim_tx_hash": tx_hash,
        "sora_nexus_claim_recipient": recipient,
    }


def foreign(name, tx_hash, *, height, paid="R1", **fields):
    """A stranger's applied mint of its own asset that carries `tx_hash`."""

    recipient = literal(paid) if height <= H else POSITIVE[paid]["new_i105"]["sora"]
    return {**claim(name, tx_hash, recipient, height=height, paid=paid, signer="R7", definition=OTHER), **fields}


def literal(case_id: str) -> str:
    source = POSITIVE.get(case_id) or DERIVED.get(case_id)
    return source["retired_i105"]["sora"]


def inventory(records, height=H):
    """`D` with its evidence, as published with the State inventory at `height`."""

    return {"height": height, "count": len(records),
            "sha256": tool.derived_inventory_sha256(tool.derived_index(records))}


BURNS = [
    burn(1, literal("R1")),  # unpaid single key
    burn(2, literal("R4"), amount="5.5"),  # consumed multisig
    burn(3, literal("R6")),  # claimed twice
    burn(4, literal("D1")),  # derived protocol account
    burn(5, NEGATIVE["RL3"]["i105"]),  # bad checksum
    burn(6, NEGATIVE["RL6"]["i105"]),  # commitment form in version 1
    burn(7, VECTORS["V1"]["i105"]["sora"], version=2),  # version 2 single key
    burn(8, VECTORS["V7"]["i105"]["sora"], version=2),  # version 2 protocol
    burn(9, literal("R11")),  # GOST key, validated
    burn(10, NEGATIVE["RN12"]["i105"]),  # multisig with no members
    burn(11, literal("R2"), index=0),
    burn(11, literal("R2"), index=1),  # two burns in one transaction
    burn(13, hex_text="0x" + remark(literal("R2")).encode().hex(), block=25_000_000),  # before the start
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
    claim("m-badhash", "0X" + tx(5), literal("R1"), height=50, outcome="rejected"),
    claim("m-after", tx(1), POSITIVE["R1"]["new_i105"]["sora"], height=H + 1, paid="R1"),  # pays R1's adopted ID
    claim("m-rejected", tx(5), literal("R1"), height=60, outcome="rejected"),
    claim("m-alias", tx(7), "merchant@banka.paynet", height=70, paid="R22"),
    claim("m-mismatch", tx(9), literal("R1"), height=80),
]
DERIVED_INPUT = [{"retired_id_hex": DERIVED["D1"]["retired_id_hex"], "domain_ascii": DERIVED["D1"]["domain_ascii"],
                  "fields_hex": DERIVED["D1"]["fields_hex"]}]
D_AT_H = inventory(DERIVED_INPUT)
NO_D_AT_H = inventory([])
STORE = [
    {"sora_v2_claim_tx_hash": "0x" + tx(2), "claimed": True},
    {"sora_v2_claim_tx_hash": tx(1), "claimed": True},
    {"sora_v2_claim_tx_hash": tx(3).upper(), "claimed": True},
    {"sora_v2_claim_tx_hash": "nope", "claimed": False},
    {"sora_v2_claim_tx_hash": tx(7), "claimed": False},
]


@pytest.fixture(scope="module")
def table():
    return build(BURNS, CLAIMS, H, DERIVED_INPUT, STORE, inventory=D_AT_H)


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
    gost = row(table, 9)
    assert gost["new_recipient"]["id_hex"] == POSITIVE["R11"]["new_id_hex"]
    assert single["before_reservation_start_block"] is False
    # Every other row is consumed, held or reviewed.
    assert [found["sora2_tx_hash"] for found in table["rows"] if found["payable"]] == [tx(18)]
    assert table["payable_rows"] == 1
    assert table["inputs"]["derived_inventory"] == {"height": H, "count": 1, "sha256": D_AT_H["sha256"]}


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
    ("n", "code", "reason"),
    [
        (4, "derived_account", "derived protocol account (D, domain iroha-native-asset-escrow-v1): maps to "
            "protocol ID " + DERIVED["D1"]["new_id_hex"]),
        (5, "retired:bad_checksum", "bad_checksum: ERR_CHECKSUM_MISMATCH"),
        (6, "retired:commitment_form_literal", "commitment_form_literal: ERR_INVALID_NORM_VERSION"),
        (8, "protocol_account", "protocol-class recipient"),
        (10, "retired:invalid_multisig_policy",
         "invalid_multisig_policy: ERR_INVALID_MULTISIG_POLICY (policy has no members)"),
        (13, "before_reservation_start", "burned before SORA 2 block 25,867,650"),
        (14, "remark", "remark version 1.0 is not the JSON integer 1 or 2"),
        (15, "remark", "remark repeats a JSON key"),
        (16, "remark", "remark is not UTF-8"),
        (17, "surrounding_whitespace", "recipient has surrounding whitespace"),
    ],
)
def test_review_reasons(table, n: int, code: str, reason: str) -> None:
    found = row(table, n)
    assert found["review_code"] == code
    assert found["review_reason"].startswith(reason)
    assert "new_recipient" not in found
    assert found["payable"] is False


def test_several_burns_in_one_transaction_go_to_review(table) -> None:
    both = rows(table, 11)
    assert [r["burn_index"] for r in both] == [0, 1]
    for found in both:
        assert found["review_code"] == "several_burns"
        assert found["review_reason"].startswith("several burns (2) in one SORA 2 transaction")
        assert found["retired_id_hex"] == POSITIVE["R2"]["retired_id_hex"]
        assert "new_recipient" not in found and found["payable"] is False


def test_consumed_burns_are_refused(table) -> None:
    """Second review, B2: the claim application refuses a hash against the consumed
    set at H and the current holds, never against the consumed set alone."""

    assert table["consumed_hashes"] == sorted([tx(2), tx(3), tx(7), tx(9), tx(99)])
    assert row(table, 2)["consumed"] is True and row(table, 2)["consumed_by"] == ["m-02"]
    exclusions = tool.PaymentExclusions.from_table(table)
    assert table["payment_exclusions"] == {
        "consumed_at_height": table["consumed_hashes"],
        "claimed_after_height": [tx(1)],
        "unparseable_applied_claims": [],
        "store_claimed_not_consumed_at_height": [tx(1)],
        "store_unparseable_claimed_hashes": [],
    }
    for spelling in (tx(2), "0x" + tx(2), tx(2).upper(), "\t0x" + tx(2) + "\n"):
        assert tool.claim_refusal(spelling, exclusions) == "SORA 2 hash already claimed"
    # The fixture's H+1 payment of tx(1) holds it.
    assert tool.claim_refusal(tx(1), exclusions) == "SORA 2 hash claimed after H"
    assert tool.claim_refusal(tx(18), exclusions) is None
    assert tool.claim_refusal("0X" + tx(1), exclusions) == "not a SORA 2 transaction hash the executor accepts"
    assert tool.claim_refusal(None, exclusions) == "not a SORA 2 transaction hash the executor accepts"
    # Without the holds there is no answer.
    with pytest.raises(TypeError):
        tool.claim_refusal(tx(18), table["consumed_hashes"])
    with pytest.raises(TypeError):
        tool.PaymentExclusions(consumed_at_height=frozenset())  # type: ignore[call-arg]
    with pytest.raises(TypeError):
        tool.PaymentExclusions(frozenset(), frozenset(), [tx(1)], (), ())  # type: ignore[arg-type]


def test_store_holds_refuse_claims() -> None:
    """Second review, B2: a store reservation without an applied claim at or below H,
    and an unreadable claimed store record, hold claims as they hold rows."""

    burns = [burn(1, literal("R1")), burn(7, VECTORS["V1"]["i105"]["sora"], version=2)]
    reserved = build(burns, [], H, [], [{"sora_v2_claim_tx_hash": "0x" + tx(1), "claimed": True}], inventory=NO_D_AT_H)
    exclusions = tool.PaymentExclusions.from_table(reserved)
    assert tool.claim_refusal(tx(1), exclusions).startswith("the claim application's store marks the SORA 2 hash")
    assert tool.claim_refusal(tx(7), exclusions) is None
    unresolved = build(burns, [], H, [], [{"sora_v2_claim_tx_hash": "0X" + tx(30), "claimed": True}], inventory=NO_D_AT_H)
    exclusions = tool.PaymentExclusions.from_table(unresolved)
    for value in (tx(1), tx(7), tx(77)):
        assert tool.claim_refusal(value, exclusions).startswith("the claim application's store marks claimed"), value
    assert unresolved["payable_rows"] == 0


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
    assert [c["minamoto_tx_hash"] for c in table["rejected_claims"]] == ["m-badhash", "m-rejected"]
    assert row(table, 5)["consumed"] is False
    (alias,) = table["alias_recipients_to_resolve_at_height"]
    assert alias["minamoto_tx_hash"] == "m-alias"
    assert alias["recipient_metadata"] == {"kind": "alias", "alias": "merchant@banka.paynet"}
    assert row(table, 7)["consumed"] is True
    assert [m["claim"]["minamoto_tx_hash"] for m in table["amount_mismatches"]] == ["m-03b"]
    (mismatch,) = table["recipient_mismatches"]
    assert mismatch["claim"]["minamoto_tx_hash"] == "m-mismatch"
    assert mismatch["remark_retired_id_hex"] == POSITIVE["R11"]["retired_id_hex"]
    assert mismatch["remark_new_id_hex"] == POSITIVE["R11"]["new_id_hex"]


def test_reconciliation_with_the_store(table) -> None:
    assert table["reconciliation"] == {
        "claimed_in_store_not_consumed_on_chain": [tx(1)],
        "consumed_on_chain_not_claimed_in_store": sorted([tx(7), tx(9), tx(99)]),
        "store_hashes_claimed_twice": [],
        "store_unparseable_hashes": [json.dumps("nope")],
        "store_unparseable_claimed_hashes": [],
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
        again = build(burns, claims, H, DERIVED_INPUT, store, inventory=D_AT_H)
        assert tool.render(again) == text
    assert tool.render(build(BURNS, CLAIMS, H, DERIVED_INPUT, STORE, inventory=D_AT_H)) == text


def write_inputs(tmp_path: Path, **values) -> dict:
    paths = {}
    for name, value in values.items():
        paths[name] = tmp_path / f"{name}.json"
        paths[name].write_text(value if isinstance(value, str) else json.dumps(value), encoding="utf-8")
    return paths


def arguments_for(paths: dict, height: int = H) -> list:
    return ["--burns", str(paths["burns"]), "--claims", str(paths["claims"]), "--height", str(height),
            "--derived", str(paths["derived"]), "--store", str(paths["store"]),
            "--network-xor-definition", XOR, "--claim-authorities", str(paths["authorities"]),
            "--derived-inventory", str(paths["inventory"])]


def test_cli_writes_the_same_bytes(tmp_path: Path, table, capsys) -> None:
    paths = write_inputs(tmp_path, burns=BURNS, claims=CLAIMS, derived=DERIVED_INPUT, inventory=D_AT_H, store=STORE,
                         authorities=AUTHORITIES)
    out = tmp_path / "table.json"
    assert tool.main(arguments_for(paths) + ["--out", str(out)]) == 0
    assert out.read_text(encoding="utf-8") == tool.render(table)
    assert table["digest"] in capsys.readouterr().out
    assert tool.main(arguments_for(paths)[:-2]) == 0
    without_evidence = json.loads(capsys.readouterr().out)
    assert row(without_evidence, 1)["review_code"] == "derived_inventory_unattested"


def test_inputs_with_repeated_keys_are_refused(tmp_path: Path, capsys) -> None:
    """Second review, B2: `json.loads` keeps the last of two equal keys, so a store
    record `"claimed": true, "claimed": false` would silently erase a hold."""

    store = '[{"sora_v2_claim_tx_hash": "%s", "claimed": true, "claimed": false}]' % tx(1)
    paths = write_inputs(tmp_path, burns=[burn(1, literal("R1"))], claims=[], derived=[], inventory=NO_D_AT_H, store=store,
                         authorities=AUTHORITIES)
    assert tool.main(arguments_for(paths)) == 2
    assert 'repeats the key "claimed"' in capsys.readouterr().err
    with pytest.raises(tool.InputError, match="repeats"):
        tool._load(paths["store"])
    # The same record without the repeat holds the row.
    single = tmp_path / "single.json"
    single.write_text('[{"sora_v2_claim_tx_hash": "%s", "claimed": true}]' % tx(1), encoding="utf-8")
    held = build([burn(1, literal("R1"))], [], H, [], tool._load(single), inventory=NO_D_AT_H)
    assert held["rows"][0]["payment_holds"] == ["store_claimed_not_consumed_at_height"]
    for text in ('{"a": NaN}', "[" * 1_000_000 + "]" * 1_000_000, "not json",
                 '{"nested":{"count":1,"count":0}}'):
        path = tmp_path / "bad.json"
        path.write_text(text, encoding="utf-8")
        with pytest.raises(tool.InputError):
            tool._load(path)


def test_input_errors_are_refused() -> None:
    with pytest.raises(tool.InputError, match="repeats"):
        build([BURNS[0], BURNS[0]], [], H, [], [])
    with pytest.raises(tool.InputError, match="amount must be a decimal string"):
        build([{**BURNS[0], "amount": 10}], [], H, [], [])
    with pytest.raises(tool.InputError, match="outcome"):
        build([], [{**CLAIMS[0], "outcome": "committed"}], H, [], [])
    with pytest.raises(tool.InputError, match="exactly one of"):
        build([{**BURNS[0], "remark_hex": "00"}], [], H, [], [])
    with pytest.raises(tool.InputError, match="burn_index"):
        build([{**BURNS[0], "burn_index": 1 << 32}], [], H, [], [])


def test_burn_hashes_have_one_spelling() -> None:
    """Second review, B1: SORA 2's history spells a hash one way, so two records of one
    transaction are never split into a readable and an unreadable one."""

    first = burn(1, literal("R1"), index=0)
    for spelling in ("0X" + tx(1), "0x" + tx(1), tx(1).upper(), " " + tx(1), tx(1) + "\n", tx(1)[:-1], None, 7):
        second = {**burn(1, literal("R1"), index=1), "sora2_tx_hash": spelling}
        with pytest.raises(tool.InputError, match="lowercase hex digits"):
            build([first, second], [], H, [], [], inventory=NO_D_AT_H)
    assert tool.history_hash(tx(1)) == tx(1)
    assert tool.history_hash("0x" + tx(1)) is None
    both = build([first, burn(1, literal("R1"), index=1)], [], H, [], [], inventory=NO_D_AT_H)
    assert [r["review_code"] for r in both["rows"]] == ["several_burns", "several_burns"]


def test_hash_spelling_follows_the_executor() -> None:
    digits = tx(1)
    assert tool.normalize_claim_hash(digits.upper()) == digits
    assert tool.normalize_claim_hash("0x" + digits) == digits
    assert tool.normalize_claim_hash("　\u00850x" + digits + " ") == digits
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
    assert tool.resolve_recipient(remark(literal("R1"), 2), {})["review_code"] == "commitment:ERR_INVALID_NORM_VERSION"
    assert tool.resolve_recipient(remark(VECTORS["V1"]["i105"]["sora"], 1), {})["review_code"] == (
        "retired:commitment_form_literal"
    )


def test_unknown_versions_have_no_parser() -> None:
    """Second review, F9: `resolve_literal` refuses a version without a parser itself,
    as the adoption import's `burn_resolution` does, whatever the literal."""

    valid = VECTORS["V1"]["i105"]["sora"]
    assert "new_recipient" in tool.resolve_literal(2, valid, {})
    for version in (3, 0, -1, True, 2.0, "2", None):
        resolved = tool.resolve_literal(version, valid, {})
        assert resolved["review_code"] == "remark", version
        assert "new_recipient" not in resolved and resolved["review_reason"].endswith("has no recipient parser")


def test_deeply_nested_remarks_are_reviewed() -> None:
    """Second review: a remark nested past the parser's stack is a `remark` review,
    never a `RecursionError` that aborts the table."""

    deep = "[" * 1_000_000 + "]" * 1_000_000
    with pytest.raises(tool.Review) as raised:
        tool.parse_remark(deep)
    assert raised.value.reason == "remark nests JSON values deeper than 32 levels"
    table = build([burn(1, text=deep), burn(2, literal("R1"))], [], H, [], [], inventory=NO_D_AT_H)
    assert [r["review_code"] if not r["payable"] else "pay" for r in table["rows"]] == ["remark", "pay"]
    # Brackets inside strings are text.
    assert tool.parse_remark(remark("[" * 100 + "{" * 100, 2)) == (2, "[" * 100 + "{" * 100)
    assert not tool.json_depth_exceeds('["\\"[[[[[[[["]', 2)


def test_oversized_version_1_literals_are_resource_limit_reviews() -> None:
    """The Rust claim path's bound (`oversized_literals_are_resource_refusals`)."""

    bound = tool.MAX_PAYLOAD_SYMBOLS

    def reason(literal: str) -> str:
        return tool.resolve_recipient(remark(literal), {})["review_reason"]

    for sentinel in tool.rekey_vectors.SENTINELS:
        assert reason(sentinel + "0" * (bound + 1)).startswith("resource_limit: ERR_DECODE_RESOURCE_LIMIT"), sentinel
        # At the bound the decoder reads the literal: `0` is not an I105 symbol.
        assert reason(sentinel + "0" * bound).startswith("malformed_literal: ERR_INVALID_I105_CHAR"), sentinel
    # Symbols are counted as characters, as Rust's `chars()` counts them.
    kana = next(symbol for symbol in tool.commitment.SYMBOLS if not symbol.isascii())
    assert reason("sora" + kana * (bound + 1)).startswith("resource_limit")
    assert reason("sora" + kana * (bound - 1) + "0").startswith("malformed_literal: ERR_INVALID_I105_CHAR")
    # Without a sentinel only the whole length is bounded.
    longest = bound + tool.LONGEST_SENTINEL_SYMBOLS
    assert reason("x" * (longest + 1)).startswith("resource_limit")
    assert reason("x" * longest).startswith("malformed_literal")
    # A version 2 remark is read by the commitment-form parser, with its own bound.
    assert tool.resolve_recipient(remark("sora" + "0" * (bound + 1), 2), {})["review_code"] == (
        "commitment:ERR_DECODE_RESOURCE_LIMIT"
    )


def test_version_1_length_is_checked_before_whitespace() -> None:
    """Second review: an over-limit version 1 literal is a resource refusal whatever
    surrounds it; within the bound, whitespace is reviewed as whitespace."""

    bound = tool.MAX_PAYLOAD_SYMBOLS
    # The whitespace counts as symbols: after the sentinel, or in the whole literal.
    for text in ("sora" + "2" * bound + " ", " sora" + "2" * (bound + 2), "x" * (bound + 6) + "\n"):
        assert tool.resolve_literal(1, text, {})["review_code"] == "retired:resource_limit", repr(text[-3:])
    assert tool.resolve_literal(1, "sora" + "2" * (bound - 1) + " ", {})["review_code"] == "surrounding_whitespace"
    assert tool.resolve_literal(1, " sora" + "2" * (bound + 1), {})["review_code"] == "surrounding_whitespace"
    # Version 2's parser bounds the payload itself, after the whitespace check.
    assert tool.resolve_literal(2, "sora" + "2" * (bound + 1) + " ", {})["review_code"] == "surrounding_whitespace"


def test_numeric_sentinel_payloads_are_bounded_like_named_ones() -> None:
    """Review finding 9: each canonical numeric sentinel the decoder would try."""

    bound = tool.MAX_PAYLOAD_SYMBOLS
    over = "!" * (bound + 1)
    for literal_text in ("n1" + over, "n42" + over, "n65535" + over, "n753" + over, "n12" + "2" * bound):
        assert tool.exceeds_payload_bound(literal_text), literal_text[:8]
        assert tool.resolve_literal(1, literal_text, {})["review_code"] == "retired:resource_limit"
    # At the bound the symbols are read; `n0` and `n01` are no sentinels.
    for literal_text in ("n1" + "!" * bound, "n01" + over):
        assert not tool.exceeds_payload_bound(literal_text), literal_text[:8]
        assert tool.resolve_literal(1, literal_text, {})["review_code"] == "retired:malformed_literal"
    # A claim's metadata recipient is bounded before it is decoded.
    assert tool.claim_recipient("n1" + over, adopted=False) == {
        "kind": "unparseable", "symbols": bound + 3, "error": "ERR_DECODE_RESOURCE_LIMIT"}
    assert [tool.numeric_sentinel_digits(rest) for rest in ("12x", "753", "0", "65535", "65536", "x")] == [
        [1, 2], [1, 2], [], [1, 2, 3, 4, 5], [1, 2, 3, 4], []]


def test_version_2_numeric_readings_are_bounded_before_conversion() -> None:
    """Review finding 9: `decode_numeric_i105` bounds every reading first and converts
    at most one reading longer than an ID literal's."""

    v2_bound = tool.COMMITMENT_MAX_PAYLOAD_SYMBOLS
    for literal_text in ("n1" + "2" * (v2_bound + 1), "n12" + "2" * v2_bound, "sora" + "2" * (v2_bound + 1)):
        assert tool.resolve_literal(2, literal_text, {})["review_code"] == "commitment:ERR_DECODE_RESOURCE_LIMIT"
    v1 = bytes.fromhex(VECTORS["V1"]["id_hex"])
    for sentinel, code in (("n12", "commitment:ERR_UNEXPECTED_NETWORK_PREFIX"),
                           ("test", "commitment:ERR_UNEXPECTED_NETWORK_PREFIX")):
        literal_text = tool.commitment.i105_encode(v1, sentinel)
        assert tool.resolve_literal(2, literal_text, {})["review_code"] == code, sentinel
    assert tool.decode_commitment_literal(tool.commitment.i105_encode(v1, "n12"), 12) == v1


def test_version_2_readings_are_bounded_before_any_copy(monkeypatch) -> None:
    """Second review: the bound is checked on lengths, so an oversized literal never
    has its payload copied once per numeric reading."""

    copied = []
    original = tool.rekey_vectors.numeric_candidate

    def recording(rest, digits):
        found = original(rest, digits)
        if found is not None:
            copied.append(len(found[1]))
        return found

    monkeypatch.setattr(tool.rekey_vectors, "numeric_candidate", recording)
    v2_bound = tool.COMMITMENT_MAX_PAYLOAD_SYMBOLS
    literal_text = "n12345" + "2" * (4 * v2_bound)
    assert tool.resolve_literal(2, literal_text, {})["review_code"] == "commitment:ERR_DECODE_RESOURCE_LIMIT"
    assert tool.resolve_literal(1, "n12345" + "2" * (tool.MAX_PAYLOAD_SYMBOLS + 1), {})["review_code"] == (
        "retired:resource_limit")
    assert all(length <= v2_bound for length in copied), copied


def test_every_positive_vector_resolves() -> None:
    """Review finding 9: every key is validated as Rust validates it, so BLS, GOST
    and SM2 recipients pay as Rust pays them."""

    for case in REKEY["positive"]:
        resolved = tool.resolve_recipient(remark(case["retired_i105"]["sora"]), {})
        assert resolved["new_recipient"]["id_hex"] == case["new_id_hex"], case["case_id"]


def test_derived_and_store_are_required() -> None:
    """Review finding 3: without the complete `D` a derived account would be paid
    as a single key nobody holds, so there is no default, and a list without the
    inventory's evidence pays no version 1 row."""

    with pytest.raises(TypeError):
        build(BURNS, CLAIMS, H)  # type: ignore[call-arg]
    # Nor is there a default for what counts as a payment.
    for given in ({}, {"definition": XOR}, {"authorities": AUTHORITIES}):
        with pytest.raises(TypeError):
            tool.build_table(BURNS, CLAIMS, H, DERIVED_INPUT, STORE, **given)  # type: ignore[call-arg]
    for derived, store in ((None, STORE), (DERIVED_INPUT, None), ("x", STORE), (DERIVED_INPUT, "x")):
        with pytest.raises(tool.InputError, match="list of records"):
            build(BURNS, CLAIMS, H, derived, store)
    # Rows in block order: R1 (tx 1), D1 (tx 4), the version 2 V1 (tx 7).
    burns = [burn(4, literal("D1")), burn(1, literal("R1")), burn(7, VECTORS["V1"]["i105"]["sora"], version=2)]
    for unattested, d1_code in (([], "derived_inventory_unattested"), (DERIVED_INPUT, "derived_account")):
        without = build(burns, [], H, unattested, [])
        assert [r["sora2_tx_hash"] for r in without["rows"]] == [tx(1), tx(4), tx(7)]
        assert [r.get("review_code") for r in without["rows"]] == ["derived_inventory_unattested", d1_code, None]
        assert [r["payable"] for r in without["rows"]] == [False, False, True]
        assert without["inputs"]["derived_inventory"] is None
        assert "new_recipient" not in without["rows"][0]
    with_d = build(burns, [], H, DERIVED_INPUT, [], inventory=D_AT_H)
    assert [r.get("review_code") for r in with_d["rows"]] == [None, "derived_account", None]
    assert [r["payable"] for r in with_d["rows"]] == [True, False, True]


def test_the_derived_inventory_evidence_must_match() -> None:
    """Second review, F3: the evidence names H, the count and the digest of `D`; any
    disagreement refuses the input."""

    burns = [burn(1, literal("R1"))]
    assert D_AT_H["sha256"] == tool.derived_inventory_sha256(tool.derived_index(DERIVED_INPUT))
    assert NO_D_AT_H["sha256"] == hashlib.sha256(tool.DERIVED_INVENTORY_DOMAIN).hexdigest()
    for wrong, message in (
        ({**D_AT_H, "height": H - 1}, "not at H"),
        ({**D_AT_H, "count": 2}, "names 2 records"),
        ({**D_AT_H, "sha256": NO_D_AT_H["sha256"]}, "names the digest"),
        ({key: value for key, value in D_AT_H.items() if key != "count"}, "exactly height, count"),
        ({**D_AT_H, "extra": 1}, "exactly height, count"),
    ):
        with pytest.raises(tool.InputError, match=message):
            build(burns, [], H, DERIVED_INPUT, [], inventory=wrong)
    # An empty export cannot attest to its own completeness.
    with pytest.raises(tool.InputError, match="list of records"):
        build([burn(4, literal("D1"))], [], H, {**NO_D_AT_H, "records": []}, [])
    with pytest.raises(tool.InputError, match="names 1 records and holds 0"):
        build([burn(4, literal("D1"))], [], H, [], [], inventory=D_AT_H)
    # The digest covers every field of every record.
    changed = [{**DERIVED_INPUT[0], "fields_hex": DERIVED_INPUT[0]["fields_hex"][:-1]}]
    assert tool.derived_inventory_sha256(tool.derived_index(changed)) != D_AT_H["sha256"]


@pytest.mark.parametrize("missing", ["--derived", "--store", "--network-xor-definition", "--claim-authorities"])
def test_the_cli_requires_d_the_store_and_the_payment_rule(tmp_path: Path, capsys, missing: str) -> None:
    options = {"--height": "1", "--network-xor-definition": XOR}
    for name in ("burns", "claims", "derived", "store", "claim-authorities"):
        path = tmp_path / f"{name}.json"
        path.write_text("[]", encoding="utf-8")
        options[f"--{name}"] = str(path)
    assert tool.main([part for option in options.items() for part in option]) == 0
    capsys.readouterr()
    del options[missing]
    with pytest.raises(SystemExit) as raised:
        tool.main([part for option in options.items() for part in option])
    assert raised.value.code == 2
    assert missing in capsys.readouterr().err


def test_later_claims_and_unresolved_store_records_hold_payment(table) -> None:
    """Review finding 4: holds keep a row from payment and keep its historical flags."""

    held = row(table, 1)
    assert held["consumed"] is False and held["claimed_after_height_by"] == ["m-after"]
    assert held["payment_holds"] == ["claimed_after_height", "store_claimed_not_consumed_at_height"]
    assert held["new_recipient"]["id_hex"] == POSITIVE["R1"]["new_id_hex"] and held["payable"] is False
    only_store = build([burn(1, literal("R1"))], [], H, [],
                                  [{"sora_v2_claim_tx_hash": tx(1), "claimed": True}], inventory=NO_D_AT_H)
    assert only_store["rows"][0]["payment_holds"] == ["store_claimed_not_consumed_at_height"]
    unresolved = build(BURNS, CLAIMS, H, DERIVED_INPUT,
                                  STORE + [{"sora_v2_claim_tx_hash": "0X" + tx(30), "claimed": True}], inventory=D_AT_H)
    assert unresolved["payable_rows"] == 0
    assert unresolved["reconciliation"]["store_unparseable_claimed_hashes"] == [json.dumps("0X" + tx(30))]
    for before, after in zip(table["rows"], unresolved["rows"]):
        assert "store_has_unparseable_claimed_hash" in after["payment_holds"]
        assert after["consumed"] == before["consumed"] and after["consumed_by"] == before["consumed_by"]


def test_mint_destinations_are_read_by_the_checkpoint() -> None:
    """Second review, F4: a claim above H paid the adopted 50-byte ID, a claim at or
    below H a retired ID; the checkpoint selects the decoder."""

    burns = [burn(1, literal("R1")), burn(7, VECTORS["V1"]["i105"]["sora"], version=2)]
    adopted = POSITIVE["R1"]["new_i105"]["sora"]
    later = claim("m-later", tx(1), adopted, height=H + 1, paid="R1")
    assert later["mint_destination_hex"] == POSITIVE["R1"]["new_id_hex"]
    table = build(burns, [later], H, [], [], inventory=NO_D_AT_H)
    assert table["claims_after_height"][0]["mint_destination_hex"] == POSITIVE["R1"]["new_id_hex"]
    assert table["recipient_mismatches"] == [] and table["rows"][0]["payment_holds"] == ["claimed_after_height"]
    for wrong, height in ((retired_hex("R1"), H + 1), (POSITIVE["R1"]["new_id_hex"], H)):
        with pytest.raises(tool.InputError, match="mint destination at height"):
            build(burns, [{**later, "height": height, "mint_destination_hex": wrong}], H, [], [], inventory=NO_D_AT_H)
    # A claim above H that paid another adopted ID is a mismatch, for either version.
    others = [claim("m-v1", tx(1), adopted, height=H + 1, paid="R2"),
              claim("m-v2", tx(7), adopted, height=H + 2, paid="R1"),
              claim("m-v2-amount", tx(7), adopted, height=H + 3, paid="R1", amount="11")]
    table = build(burns, others, H, [], [], inventory=NO_D_AT_H)
    assert [(m["claim"]["minamoto_tx_hash"], m["remark_new_id_hex"]) for m in table["recipient_mismatches"]] == [
        ("m-v1", POSITIVE["R1"]["new_id_hex"]), ("m-v2", VECTORS["V1"]["id_hex"]),
        ("m-v2-amount", VECTORS["V1"]["id_hex"])]
    assert [m["claim"]["minamoto_tx_hash"] for m in table["amount_mismatches"]] == ["m-v2-amount"]


def test_a_burn_before_the_reservation_start_is_reviewed() -> None:
    """Review finding 2: section 9.3.5 reserves Minamoto XOR from SORA 2 block 25,867,650."""

    start = tool.RESERVATION_START_BLOCK
    assert start == 25_867_650

    def first(*records):
        return build(list(records), [], H, [], [], inventory=NO_D_AT_H)["rows"][0]

    at = first({**burn(1, literal("R1")), "block": start})
    assert at["payable"] is True and at["before_reservation_start_block"] is False
    before = first({**burn(1, literal("R1")), "block": start - 1})
    assert before["review_code"] == "before_reservation_start" and before["payable"] is False
    assert "new_recipient" not in before and before["retired_id_hex"] == POSITIVE["R1"]["retired_id_hex"]
    bad = first({**burn(1, "garbage"), "block": start - 1})
    assert bad["review_code"] == "before_reservation_start"
    several = first({**burn(1, literal("R1"), index=0), "block": start - 1},
                    {**burn(1, literal("R1"), index=1), "block": start - 1})
    assert several["review_code"] == "several_burns"


def test_mismatches_read_the_mint_destination() -> None:
    """Review finding 5: the account the mint paid, not the metadata recipient."""

    burns = [burn(1, literal("R1")), burn(7, VECTORS["V1"]["i105"]["sora"], version=2)]
    claims = [
        claim("m-pays-other", tx(1), literal("R1"), paid="R2"),
        claim("m-names-other", "0x" + tx(7), literal("R2"), paid="R22"),
    ]
    table = build(burns, claims, H, [], [])
    (mismatch,) = table["recipient_mismatches"]
    assert mismatch["claim"]["minamoto_tx_hash"] == "m-pays-other"
    assert mismatch["claim"]["mint_destination_hex"] == retired_hex("R2")
    assert mismatch["remark_retired_id_hex"] == retired_hex("R1")
    assert mismatch["remark_new_id_hex"] == POSITIVE["R1"]["new_id_hex"]
    assert [c["minamoto_tx_hash"] for c in table["metadata_recipient_not_mint_destination"]] == [
        "m-names-other", "m-pays-other"]
    version_2 = build(burns, [claim("m-v2", tx(7), literal("R1"), paid="R1")], H, [], [])
    (mismatch,) = version_2["recipient_mismatches"]
    assert mismatch["remark_new_id_hex"] == VECTORS["V1"]["id_hex"] and mismatch["remark_retired_id_hex"] is None
    for paid in (None, "", retired_hex("R1").upper(), "02", 7):
        record = {**claim("m-x", tx(1), literal("R1")), "mint_destination_hex": paid}
        with pytest.raises(tool.InputError, match="mint"):
            build(burns, [record], H, [], [])


def test_mismatches_keep_the_comparison_id_of_reviewed_rows() -> None:
    """Second review, F5: a version 2 row reviewed for its block, its burn count or
    its amount keeps the ID a claim's destination is compared with."""

    v1 = VECTORS["V1"]["i105"]["sora"]
    cases = {
        "early": [burn(7, v1, version=2, block=25_000_000)],
        "several": [burn(7, v1, version=2, index=0), burn(7, v1, version=2, index=1)],
        "tiny": [burn(7, v1, version=2, amount="0.0000000001")],
        "protocol": [burn(7, VECTORS["V7"]["i105"]["sora"], version=2)],
    }
    for name, burns in cases.items():
        table = build(burns, [claim("m-other", tx(7), literal("R1"), paid="R1")], H, [], [], inventory=NO_D_AT_H)
        assert all(not r["payable"] for r in table["rows"]), name
        expected = VECTORS["V7" if name == "protocol" else "V1"]["id_hex"]
        assert [m["remark_new_id_hex"] for m in table["recipient_mismatches"]] == [expected] * len(burns), name


def test_amounts_are_exact_and_in_range() -> None:
    """Review finding 5: amounts are integers and scales, never a decimal context."""

    long = "12345678901234567890123456789.1234567890123456789012345678"
    assert tool.amount_text(tool.canonical_amount(long, "t")) == long
    assert tool.amount_text(tool.canonical_amount("5.50", "t")) == "5.5"
    assert tool.amount_text(tool.canonical_amount("007.000", "t")) == "7"
    assert tool.amount_text(tool.canonical_amount("0.0000000000000000000000000001", "t")) == (
        "0.0000000000000000000000000001")
    assert tool.amount_text(tool.canonical_amount("0.000", "t")) == "0"
    largest = str(tool.AMOUNT_MANTISSA_BOUND - 1)
    assert tool.amount_text(tool.canonical_amount(largest, "t")) == largest
    assert tool.amount_text(tool.canonical_amount("0" * 800 + largest, "t")) == largest
    for refused in ("1e5", "+1", "-1", " 1", "1.", ".5", "1_0", "１", "0." + "0" * 28 + "1",
                    str(tool.AMOUNT_MANTISSA_BOUND), "1" * (tool.AMOUNT_TEXT_LIMIT + 1), "NaN"):
        with pytest.raises(tool.InputError):
            tool.canonical_amount(refused, "t")
    # Two amounts that a 28-digit decimal context would round together differ.
    near = [burn(1, literal("R1"), amount=long)]
    table = build(near, [claim("m", tx(1), literal("R1"), amount=long[:-1] + "9")], H, [], [])
    assert [m["claim"]["amount"] for m in table["amount_mismatches"]] == [long[:-1] + "9"]


def test_amount_range_does_not_depend_on_the_conversion_limit() -> None:
    """Second review: leading zeros are removed before the integer conversion, and
    the range is checked on the digit count, so the interpreter's limit on
    converting long digit strings never changes the answer."""

    previous = sys.get_int_max_str_digits()
    sys.set_int_max_str_digits(640)
    try:
        assert tool.canonical_amount("0" * 700 + "1.5", "t") == (15, 1)
        assert tool.canonical_amount("0" * 1000 + ".000000001", "t") == (1, 9)
        with pytest.raises(tool.InputError, match="outside Numeric's range"):
            tool.canonical_amount("1" * 700, "t")
    finally:
        sys.set_int_max_str_digits(previous)


def test_only_network_xor_quantities_are_paid() -> None:
    """Second review: a burn is paid only in an amount `XorQuantity` represents (nine
    fractional digits); another amount goes to review, written exactly."""

    def only(amount):
        return build([burn(1, literal("R1"), amount=amount)], [], H, [], [], inventory=NO_D_AT_H)["rows"][0]

    for amount in ("0.000000001", "1.123456789", "123456789012345678901234567890"):
        assert only(amount)["payable"] is True and only(amount)["amount"] == amount, amount
    for amount, scale in (("0.0000000001", 10), ("1.1234567891", 10), ("0.000000000000000001", 18)):
        reviewed = only(amount)
        assert reviewed["review_code"] == "amount_not_xor_quantity" and reviewed["payable"] is False, amount
        assert reviewed["amount"] == amount and f"has {scale} fractional digits" in reviewed["review_reason"]
        assert "new_recipient" not in reviewed
    # Trailing zeros do not count.
    assert only("1.0000000000000")["payable"] is True and only("1.0000000000000")["amount"] == "1"
    # The block and the burn count come first, as in the adoption import.
    early = {**burn(1, literal("R1"), amount="0.0000000001"), "block": tool.RESERVATION_START_BLOCK - 1}
    assert build([early], [], H, [], [], inventory=NO_D_AT_H)["rows"][0]["review_code"] == "before_reservation_start"


@pytest.mark.parametrize("amount", ["0", "000", "00.0000000000", "0." + "0" * 28])
def test_zero_burn_is_reviewed_with_its_original_amount(amount) -> None:
    burns = [burn(1, literal("R1"), amount=amount),
             burn(2, VECTORS["V1"]["i105"]["sora"], version=2, amount=amount)]
    table = build(burns, [], H, [], [], inventory=NO_D_AT_H)
    assert table["payable_rows"] == 0
    for reviewed in table["rows"]:
        assert reviewed["amount"] == amount
        assert reviewed["review_code"] == "zero_amount"
        assert "new_recipient" not in reviewed
        assert not reviewed["payable"] and not reviewed["consumed"]

    # Keep the exact burn in the audit even if an applied mint disagrees.
    paid = claim("m", tx(1), literal("R1"), amount="0.000000001")
    audit = build(burns, [paid], H, [], [], inventory=NO_D_AT_H)
    assert row(audit, 1)["consumed"] and not row(audit, 1)["payable"]
    assert row(audit, 1)["review_code"] == "zero_amount"
    assert [entry["burn_amount"] for entry in audit["amount_mismatches"]] == [amount]


def test_the_consumed_lookup_is_a_set(monkeypatch) -> None:
    """Second review: each row's consumed check is a set lookup, not a scan of the
    consumed list (quadratic in the number of burns)."""

    class NoScan(list):
        def __contains__(self, item):
            raise AssertionError("the consumed list was scanned")

    original = tool.consumed_set
    monkeypatch.setattr(tool, "consumed_set", lambda claims, height: NoScan(original(claims, height)))
    table = build(BURNS, CLAIMS, H, DERIVED_INPUT, STORE, inventory=D_AT_H)
    assert row(table, 2)["consumed"] is True and row(table, 1)["consumed"] is False


def test_burn_row_pins_are_independent_of_the_generator() -> None:
    """Protect the published answers even if the generator and the table change together."""

    fixture = ROOT / "fixtures/account/sora2_claim_recipient_vectors.json"
    cases = json.loads(fixture.read_text(encoding="utf-8"))["burns"]
    # Each tuple is (transaction number, burn index, exact amount, payable).
    expected = [
        [(1, 0, "1", True)],
        [(2, 0, "1", False)],
        [(3, 0, "1", False), (3, 1, "1", False)],
        [(4, 0, "1", False), (4, 1, "1", False)],
        [(5, 0, "1", False)],
        [(6, 0, "1", False)],
        [(7, 0, "0.000000001", True)],
        [(8, 0, "0.0000000001", False)],
        [(9, 0, "1.000000000000000001", False)],
        [(10, 0, "123456789012345678901234567890.123456789", True)],
        [(11, 0, "1", False), (12, 0, "1", True), (13, 0, "1", False)],
        [(14, 0, "1", False), (15, 0, "1", True)],
        [(16, 0, "1", False)],
        [(17, 0, "1", False)],
        [(18, 0, "1", False), (19, 0, "1", False)],
        [(20, 0, "1", False), (21, 0, "1", False)],
        [(22, 0, "1", False)],
        [(23, 0, "1", False)],
        [(24, 0, "0", False), (25, 0, "0", False)],
        [(26, 0, "1", True), (27, 0, "1", True)],
        [(28, 0, "1", True), (29, 0, "1", True)],
        [(30, 0, "1", True)],
        [(31, 0, "1", False), (32, 0, "1", False)],
        [(33, 0, "1", False), (34, 0, "1", True), (35, 0, "1", False), (36, 0, "1", False)],
        [(38, 0, "1", False), (37, 0, "1", False), (37, 1, "1", False), (39, 0, "0", False)],
        [(40, 0, "1", False)],
    ]
    # Positions of the claims that are mints of another asset, and of the XOR
    # mints by an account that is not an approved signer.
    evidence = {"B20": ([0, 1], []), "B21": ([0, 1], []), "B22": ([0, 1], []), "B23": ([], [0, 1]), "B26": ([1], [])}
    assert [case["case_id"] for case in cases] == [f"B{i}" for i in range(1, len(expected) + 1)]
    for case, answers in zip(cases, expected):
        found = [(r["sora2_tx_hash"], r["burn_index"], r["amount"], r["payable"]) for r in case["rows"]]
        assert found == [(f"{n:064x}", i, amount, eligible) for n, i, amount, eligible in answers], case["case_id"]
        assert (case["other_asset_mints"], case["unexpected_authorities"]) == evidence.get(case["case_id"], ([], []))


def test_the_shared_claim_vectors_hold() -> None:
    """Review finding 9: the answers the adoption import's claim path is tested against,
    which the vector program pins independently of this tool."""

    vectors_tool = _load_vectors()
    assert vectors_tool.main(["--check"]) == 0
    shared = json.loads((ROOT / "fixtures/account/sora2_claim_recipient_vectors.json").read_text(encoding="utf-8"))
    rekey = {**POSITIVE, **NEGATIVE, **DERIVED}
    derived = tool.derived_index(vectors_tool.derived_records(REKEY))
    assert shared["derived_inventory"] == {"count": len(derived), "sha256": tool.derived_inventory_sha256(derived)}
    assert shared["network_xor_definition_hex"] == XOR and shared["claim_authorities"] == AUTHORITIES
    assert len(shared["recipients"]) > 100
    for case in shared["recipients"]:
        resolved = tool.resolve_literal(case["version"], vectors_tool.expand(case["recipient"], rekey), derived)
        assert vectors_tool.outcome(resolved) == case["outcome"], case["case_id"]
    for case in shared["burns"]:
        answer = vectors_tool.burn_answer(case, rekey, REKEY)
        assert answer == {key: case[key] for key in ("rows", "other_asset_mints", "unexpected_authorities")}, case["case_id"]


def _load_vectors():
    spec = importlib.util.spec_from_file_location("sora2_claim_recipient_vectors",
                                                  ROOT / "scripts" / "sora2_claim_recipient_vectors.py")
    assert spec is not None and spec.loader is not None
    module = importlib.util.module_from_spec(spec)
    sys.modules[spec.name] = module
    spec.loader.exec_module(module)
    return module


@pytest.mark.parametrize("height", [H, H + 1])
def test_unreadable_applied_hash_holds_every_burn(height) -> None:
    burns = [burn(1, literal("R1")), burn(7, VECTORS["V1"]["i105"]["sora"], version=2)]
    metadata = literal("R1") if height == H else POSITIVE["R1"]["new_i105"]["sora"]
    for value in ("0X" + tx(1), None, "bad", 1):
        unreadable = claim("m-unreadable", value, metadata, height=height, paid="R1")
        for outcome in ("applied", "rejected"):
            result = build(burns, [{**unreadable, "outcome": outcome}], H, [], [], inventory=NO_D_AT_H)
            assert result["consumed_hashes"] == []
            assert result["unparseable_claim_hashes"][0]["metadata_value"] == json.dumps(value)
            exclusions = tool.PaymentExclusions.from_table(result)
            for found in result["rows"]:
                assert found["consumed"] is False
                assert found["payable"] == (outcome == "rejected")
                assert bool(tool.claim_refusal(found["sora2_tx_hash"], exclusions)) == (outcome == "applied")


def test_burn_and_claim_history_must_be_lists() -> None:
    for malformed in ({}, "", None):
        with pytest.raises(tool.InputError, match="claims"):
            build(BURNS, malformed, H, DERIVED_INPUT, STORE, inventory=D_AT_H)
        with pytest.raises(tool.InputError, match="burns"):
            build(malformed, CLAIMS, H, DERIVED_INPUT, STORE, inventory=D_AT_H)


def test_exclusion_keys_are_canonical_and_never_a_string(table) -> None:
    published = table["payment_exclusions"]
    for key in published:
        missing = {name: value for name, value in published.items() if name != key}
        with pytest.raises(tool.InputError, match="every payment exclusion"):
            tool.PaymentExclusions.from_table({**table, "payment_exclusions": missing})
    for key in ("consumed_at_height", "claimed_after_height", "store_claimed_not_consumed_at_height"):
        for bad in (tx(1), {}, ["0x" + tx(1)], [tx(1).upper()], [tx(1)[:-1]], [" " + tx(1)]):
            with pytest.raises((TypeError, tool.InputError)):
                tool.PaymentExclusions.from_table({**table, "payment_exclusions": {**published, key: bad}})


def test_mint_metadata_uses_the_layout_at_the_claim_height() -> None:
    adopted = POSITIVE["R1"]["new_i105"]["sora"]
    claims = [
        claim("before", tx(2), adopted, height=H, paid="R1"),
        claim("correct", tx(3), f"  {adopted}\n", height=H + 1, paid="R1"),
        claim("mismatch", tx(4), adopted, height=H + 1, paid="R2"),
        claim("obsolete", tx(5), literal("R1"), height=H + 1, paid="R1"),
    ]
    result = build([], claims, H, [], [], inventory=NO_D_AT_H)
    assert [c["minamoto_tx_hash"] for c in result["unparseable_claim_recipients"]] == ["before", "obsolete"]
    assert [c["minamoto_tx_hash"] for c in result["metadata_recipient_not_mint_destination"]] == ["mismatch"]


def test_reconciliation_lists_repeated_and_orphan_claims_across_checkpoint() -> None:
    claims = [claim("first", tx(1), literal("R1"), height=H),
              claim("second", "0x" + tx(1), POSITIVE["R1"]["new_i105"]["sora"], height=H + 1, paid="R1")]
    result = build([], claims, H, [], [], inventory=NO_D_AT_H)
    assert [c["minamoto_tx_hash"] for c in result["orphan_claims"]] == ["first", "second"]
    assert [c["minamoto_tx_hash"] for c in result["claimed_more_than_once"][0]["claims"]] == ["first", "second"]
    assert [c["minamoto_tx_hash"] for c in result["consumed_at_height"]] == ["first"]


def test_oversize_json_integer_only_reviews_its_remark() -> None:
    text = '{"type":"soraNexusXorClaim","version":' + "9" * 5000 + ',"recipient":"x"}'
    result = build([burn(1, text=text), burn(2, literal("R1"))], [], H, [], [], inventory=NO_D_AT_H)
    assert result["rows"][0]["review_code"] == "remark"
    assert result["rows"][1]["payable"] is True


def test_oversized_numeric_literal_does_not_copy_any_large_suffix() -> None:
    class Guarded(str):
        def __getitem__(self, item):
            if isinstance(item, slice):
                assert len(range(*item.indices(len(self)))) <= tool.COMMITMENT_MAX_PAYLOAD_SYMBOLS
            return super().__getitem__(item)

    text = Guarded("n12345" + "x" * (2 * tool.COMMITMENT_MAX_PAYLOAD_SYMBOLS))
    with pytest.raises(tool.commitment.IdError, match="ERR_DECODE_RESOURCE_LIMIT"):
        tool.decode_commitment_literal(text)


@pytest.mark.parametrize("adopted", [False, True])
def test_mint_size_precedes_hex_matching_and_decoding(monkeypatch, adopted) -> None:
    """An impossible mint size must never reach either variable-cost operation."""

    class NoHex:
        @staticmethod
        def fullmatch(value):
            pytest.fail("matched an impossible destination length")

        @staticmethod
        def fromhex(value):
            pytest.fail("decoded an impossible destination length")

    class BeyondRetiredMaximum(str):
        def __len__(self):
            # A full u16 member count and the largest registered key, plus one byte.
            return 2 * (7 + 65_535 * (5 + 8_258) + 1)

    monkeypatch.setattr(tool, "HEX_BYTES", NoHex)
    monkeypatch.setattr(tool, "bytes", NoHex, raising=False)
    if adopted:
        invalid = ["aa" * 49, "a" * 99, "a" * 101, "aa" * 51, "ff" * 100_000]
    else:
        invalid = ["02", "0200" + "ff" * 260, "0202" + "ff" * 8_262,
                   "0a010100010001" + "ff" * 8_264, BeyondRetiredMaximum("0a01010001ffff")]
    for value in invalid:
        with pytest.raises(tool.InputError, match="mint destination at height"):
            tool._mint_destination({"mint_destination_hex": value}, "claim", H + int(adopted), H)


def test_mint_size_accepts_each_structural_layout() -> None:
    tags = set()
    for record in POSITIVE.values():
        retired = record["retired_id_hex"]
        tags.add(retired[2:4])
        for height, value in ((H, retired), (H + 1, record["new_id_hex"])):
            assert tool._mint_destination({"mint_destination_hex": value}, "claim", height, H) == value
    assert tags == {"00", "01", "02"}


def test_retired_literal_helper_refuses_before_suffix_copy_or_conversion(monkeypatch) -> None:
    """Even callers outside the recipient table get the Rust version 1 limit."""

    class PrefixOnly(str):
        def __getitem__(self, key):
            if isinstance(key, slice):
                assert len(range(*key.indices(len(self)))) <= 5, "copied a literal suffix"
            return super().__getitem__(key)

    def no_conversion(payload):
        pytest.fail("converted an over-limit I105 payload")

    codec = tool.rekey_vectors
    monkeypatch.setattr(codec, "_payload_bytes", no_conversion)
    over = "!" * 65_537
    # As in numeric_sentinel_payloads_over_the_bound_are_resource_refusals,
    # n12 has a shorter n1 reading, and n753 has n7 and n75 readings.
    for raw in ("n1" + over, "n12" + "2" * 65_536, "n753" + over, "n65535" + over,
                "sora" + over, "test" + over, "dev" + "ｲ" * 65_537, "x" * 65_543):
        text = PrefixOnly(raw)
        with pytest.raises(codec.RetiredIdError) as refused:
            codec.retired_literal_bytes(text)
        assert refused.value.code == "ERR_DECODE_RESOURCE_LIMIT"
        assert codec.refusal_category(refused.value) == "resource_limit"
        assert tool.resolve_literal(1, text, {})["review_code"] == "retired:resource_limit"


def test_retired_literal_helper_keeps_boundary_verdicts() -> None:
    codec = tool.rekey_vectors
    for text, code in (("n1" + "!" * 65_536, "ERR_INVALID_I105_CHAR"),
                       ("sora" + "!" * 65_536, "ERR_INVALID_I105_CHAR"),
                       ("n01" + "!" * 65_537, "ERR_MISSING_I105_SENTINEL"),
                       ("x" * 65_542, "ERR_MISSING_I105_SENTINEL")):
        with pytest.raises(codec.RetiredIdError) as refused:
            codec.retired_literal_bytes(text)
        assert refused.value.code == code
    retired = bytes.fromhex(retired_hex("R1"))
    numeric = tool.commitment.i105_encode(retired, "n12")
    assert codec.retired_literal_bytes(numeric, expected=12) == retired


# ---- what counts as a payment -------------------------------------------------

UNREADABLE_HASHES = ("0X" + tx(1), None, "bad", 1)


@pytest.mark.parametrize("height", [H, H + 1])
@pytest.mark.parametrize("amount", ["10", "1"])
def test_another_assets_mint_neither_consumes_nor_holds_a_burn(height, amount) -> None:
    """Any account can mint its own asset and attach somebody's burn hash. The burn
    stays payable whatever the amount and wherever the mint went, even to an ID
    that the re-keying refuses, and the mint is kept as evidence."""

    burns = [burn(1, literal("R1")), burn(2, literal("R2"))]
    clean = build(burns, [], H, [], [], inventory=NO_D_AT_H)
    for destination in (retired_hex("R1"), adopted_hex("R1"), NEGATIVE["RN12"]["input_hex"], "ff"):
        mint = foreign("m-stranger", tx(1), height=height, amount=amount, mint_destination_hex=destination)
        table = build(burns, [mint], H, [], [], inventory=NO_D_AT_H)
        assert table["rows"] == clean["rows"] and table["payable_rows"] == 2
        assert table["payment_exclusions"] == clean["payment_exclusions"]
        (kept,) = table["other_asset_mints"]
        assert kept["asset_definition_hex"] == OTHER and kept["mint_destination_hex"] == destination
        assert kept["metadata_value"] == json.dumps(tx(1)) and kept["amount"] == amount
        for key in ("consumed_at_height", "claims_after_height", "amount_mismatches", "recipient_mismatches",
                    "claimed_more_than_once", "orphan_claims", "metadata_recipient_not_mint_destination",
                    "unparseable_claim_recipients", "unexpected_authorities"):
            assert table[key] == [], key
        assert tool.claim_refusal(tx(1), tool.PaymentExclusions.from_table(table)) is None
    # Beside the payment it is not a second payment.
    paid = claim("m-paid", tx(1), literal("R1"))
    both = build(burns, [paid, foreign("m-stranger", tx(1), height=height, amount=amount)], H, [], [], inventory=NO_D_AT_H)
    assert row(both, 1)["consumed_by"] == ["m-paid"] and row(both, 1)["payment_holds"] == []
    assert both["claimed_more_than_once"] == [] and both["amount_mismatches"] == []


@pytest.mark.parametrize("height", [H, H + 1])
def test_another_assets_mint_with_an_unreadable_hash_holds_nothing(height) -> None:
    burns = [burn(1, literal("R1")), burn(7, VECTORS["V1"]["i105"]["sora"], version=2)]
    for value in UNREADABLE_HASHES:
        table = build(burns, [foreign("m-stranger", value, height=height)], H, [], [], inventory=NO_D_AT_H)
        assert table["payable_rows"] == 2 and all(found["payment_holds"] == [] for found in table["rows"])
        assert table["payment_exclusions"]["unparseable_applied_claims"] == []
        assert table["unparseable_claim_hashes"] == []
        assert [c["metadata_value"] for c in table["other_asset_mints"]] == [json.dumps(value)]
        # The same mint of network XOR holds every burn.
        xor = foreign("m-stranger", value, height=height, asset_definition_hex=XOR)
        held = build(burns, [xor], H, [], [], inventory=NO_D_AT_H)
        assert held["payable_rows"] == 0 and held["other_asset_mints"] == []


def test_an_xor_mint_by_an_unexpected_authority_still_counts_and_is_reported() -> None:
    burns = [burn(1, literal("R1")), burn(2, literal("R2")), burn(3, literal("R4"))]
    claims = [
        claim("m-approved", tx(3), literal("R4")),
        claim("m-at", tx(1), literal("R1"), signer="R7"),
        claim("m-after", tx(2), POSITIVE["R2"]["new_i105"]["sora"], height=H + 1, paid="R2", signer="R7"),
        claim("m-rejected", tx(2), literal("R2"), signer="R7", outcome="rejected"),
        foreign("m-foreign", tx(2), height=H),
    ]
    table = build(burns, claims, H, [], [], inventory=NO_D_AT_H)
    assert row(table, 1)["consumed"] is True
    assert row(table, 2)["payment_holds"] == ["claimed_after_height"]
    assert [c["minamoto_tx_hash"] for c in table["unexpected_authorities"]] == ["m-at", "m-after"]
    assert [c["authority_hex"] for c in table["unexpected_authorities"]] == [retired_hex("R7"), adopted_hex("R7")]
    # The approved list only reports.
    everyone = AUTHORITIES + [retired_hex("R7"), adopted_hex("R7")]
    for authorities, reported in ((everyone, 0), ([], 3)):
        other = build(burns, claims, H, [], [], authorities=authorities, inventory=NO_D_AT_H)
        assert len(other["unexpected_authorities"]) == reported
        assert other["rows"] == table["rows"] and other["payment_exclusions"] == table["payment_exclusions"]
        assert other["inputs"]["claim_authorities"] == sorted(authorities)
        assert other["inputs"]["network_xor_definition_hex"] == XOR


def test_one_transaction_can_execute_several_mints() -> None:
    """A record per mint: the mint's position tells the records of a transaction
    apart, and one position is given once."""

    burns = [burn(1, literal("R1"))]
    own = foreign("m", tx(1), height=10, mint_index=0)
    paid = claim("m", tx(1), literal("R1"), mint_index=1)
    table = build(burns, [paid, own], H, [], [], inventory=NO_D_AT_H)
    assert row(table, 1)["consumed_by"] == ["m"]
    assert [c["mint_index"] for c in table["other_asset_mints"]] == [0]
    assert [c["mint_index"] for c in table["consumed_at_height"]] == [1]
    twice = build(burns, [paid, claim("m", tx(1), literal("R1"), mint_index=2)], H, [], [], inventory=NO_D_AT_H)
    assert [c["mint_index"] for c in twice["claimed_more_than_once"][0]["claims"]] == [1, 2]
    with pytest.raises(tool.InputError, match="mint 1 repeats"):
        build(burns, [paid, {**own, "mint_index": 1}], H, [], [])


def test_claim_records_name_the_asset_the_authority_and_the_mint() -> None:
    """No field has a default: a missing one could hide which mint is a payment."""

    good = claim("m", tx(1), literal("R1"))
    for key, values in {
        "mint_index": (-1, True, "0", 1 << 32),
        "asset_definition_hex": ("", XOR.upper() + "0", XOR[:-1], XOR.replace("4", "3"), XOR.replace("8", "0"), 7),
        "authority_hex": ("", "0", "0A", "zz", 7),
    }.items():
        with pytest.raises(tool.InputError, match=key):
            build([], [{name: value for name, value in good.items() if name != key}], H, [], [])
        for value in values:
            with pytest.raises(tool.InputError, match=key):
                build([], [{**good, key: value}], H, [], [])
    # The destination of a mint of another asset is evidence, but still an ID in hex.
    for value in (None, "", "0", "0A", "zz"):
        with pytest.raises(tool.InputError, match="mint_destination_hex"):
            build([], [foreign("m", tx(1), height=10, mint_destination_hex=value)], H, [], [])
    for value in ("", "0" * 32, XOR + "00", None):
        with pytest.raises(tool.InputError, match="network-xor-definition"):
            build([], [], H, [], [], definition=value)
    for value in (None, "ab", {}, ["AB"], [7], [AUTHORITIES[0]] * 2):
        with pytest.raises(tool.InputError, match="claim.authorit"):
            build([], [], H, [], [], authorities=value)


def test_evidence_ids_are_bounded_before_they_are_matched(monkeypatch) -> None:
    class NoHex:
        @staticmethod
        def fullmatch(value):
            pytest.fail("matched an oversized ID")

    monkeypatch.setattr(tool, "HEX_BYTES", NoHex)
    with pytest.raises(tool.InputError, match="authority_hex"):
        tool._evidence_id("aa" * (tool.MAX_RETIRED_ID_BYTES + 1), "claim", "authority_hex")


# ---- unreadable remarks ---------------------------------------------------------


def test_an_unreadable_remark_is_a_review_row_with_its_original_bytes() -> None:
    """A verified burn whose remark cannot be read, or that has none, is reviewed
    and never dropped. The readable burns beside it stay payable."""

    unreadable = {2: b"not json", 3: b"\xff\x00", 4: b"", 5: "\ud83d".encode("utf-8", "surrogatepass")}
    burns = [burn(1, literal("R1"))] + [burn(n, hex_text=data.hex()) for n, data in unreadable.items()]
    table = build(burns, [], H, [], [], inventory=NO_D_AT_H)
    assert len(table["rows"]) == len(burns)
    assert row(table, 1)["payable"] is True and "remark_hex" not in row(table, 1)
    for n, data in unreadable.items():
        found = row(table, n)
        assert found["review_code"] == "remark" and found["payable"] is False, n
        assert bytes.fromhex(found["remark_hex"]) == data
        assert found["remark_recipient"] is None
    # A remark given as text keeps its bytes too, and has the same digest.
    text = build([burn(2, text="not json")], [], H, [], [])
    assert row(text, 2)["remark_hex"] == b"not json".hex()
    assert text["digest"] == build([burn(2, hex_text=b"not json".hex())], [], H, [], [])["digest"]
    # An earlier review keeps the bytes as well.
    early = build([burn(2, hex_text="ff00", block=1)], [], H, [], [])["rows"][0]
    assert (early["review_code"], early["remark_hex"]) == ("before_reservation_start", "ff00")
    # A record that says nothing about the remark is an input error, not an empty remark.
    silent = {key: value for key, value in burn(2, hex_text="").items() if key != "remark_hex"}
    with pytest.raises(tool.InputError, match="exactly one of"):
        build([silent], [], H, [], [])


def test_two_unreadable_remarks_have_different_digests() -> None:
    first, second = (build([burn(1, hex_text=remark_hex)], [], H, [], []) for remark_hex in ("ff00", "ff01"))
    assert first["rows"][0]["review_reason"] == second["rows"][0]["review_reason"] == "remark is not UTF-8"
    assert first["inputs"]["burns_sha256"] != second["inputs"]["burns_sha256"]
    assert first["digest"] != second["digest"]
