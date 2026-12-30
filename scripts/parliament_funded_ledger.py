#!/usr/bin/env python3
"""Check the Article 18 balance reconstruction against the original numerical fixture.

Run the Rust evidence verifier with independent pins first. This second pass
checks the printed ledger only. It cannot certify a block or an authority.
"""

from __future__ import annotations

import argparse
import json
import re
from pathlib import Path

FIXTURE = Path(__file__).resolve().parents[1] / "fixtures/governance/parliament_economics_v1.json"
LIMIT = 128 * 1024


def expected_rows() -> list[dict]:
    """Post the funded sample once in height order, without consulting network output."""
    case = json.loads(FIXTURE.read_bytes())["I18"]
    terms = case["given"]
    owner = terms["owner_xor"]
    deposits = {f"boat{i + 1}": terms["per_boat_xor"] for i in range(terms["boats"])}
    draw = terms["samples_xor"] - owner - sum(deposits.values())
    report = terms["test_xor"]
    loan = draw + report
    cover = terms["locked_first_loss_xor"]
    due = terms["order_xor"] - sum(deposits.values())
    balances = {
        **deposits, "producer": owner, "underwriter": cover, "customer": due, "lender": loan,
        "supplier": 0, "inspector": 0, "costs": 0, "principal lock": 0, "protection lock": 0,
    }
    supply = sum(balances.values())
    rows = []

    def record(refusal=None):
        if min(balances.values()) < 0 or sum(balances.values()) != supply:
            raise ValueError("unfunded movement or supply change")
        rows.append({
            "height": 2 + len(rows),
            "balances": {k: str(v) for k, v in balances.items()},
            "refusal": refusal,
        })

    def pay(source, recipient, amount):
        if amount <= 0:
            raise ValueError("nonpositive payment")
        balances[source] -= amount
        balances[recipient] += amount
        record()

    record()  # The fees use a different asset.
    pay("underwriter", "protection lock", cover)
    pay("lender", "principal lock", loan)
    pay("producer", "supplier", owner)
    for boat, amount in deposits.items():
        pay(boat, "supplier", amount)
    record("only release authority may draw down lock")
    pay("principal lock", "supplier", draw)
    record()  # The inspector's signed control after restart.
    record("asset lock remaining amount changed since the drawdown was prepared")
    pay("principal lock", "supplier", report)
    pay("customer", "producer", due)
    pay("producer", "costs", terms["additional_cost_xor"])
    pay("producer", "lender", loan)
    pay("producer", "underwriter", terms["fee_xor"])
    pay("protection lock", "underwriter", cover)
    record("only locked asset locks can be drawn down")
    record()  # The next control authenticates publication of the refused draw.
    expected = case["expect"]
    if ([draw, report] != expected["approved_draws_xor"]
            or balances["producer"] != expected["success_residual_xor"]
            or balances["producer"] - owner != expected["owner_net_xor"]):
        raise ValueError("funded order disagrees with the Article 18 fixture")
    return rows


def unique_fields(pairs):
    """Refuse ambiguous objects, including duplicate balance and refusal fields."""
    obj = dict(pairs)
    if len(pairs) != len(obj):
        raise ValueError("repeated ledger field")
    return obj


def verify(raw: bytes, genesis: str, context: str) -> None:
    """Require the funded chain pins and every exact role, amount, refusal and height."""
    if len(raw) > LIMIT or not all(re.fullmatch("[0-9a-f]{64}", pin) for pin in (genesis, context)):
        raise ValueError("invalid ledger size or pins")
    ledger = json.loads(raw.decode("utf-8"), object_pairs_hook=unique_fields)
    rows = expected_rows()
    tip = rows[-1]["height"]
    if (not isinstance(ledger, dict)
            or set(ledger) != {"genesis_hash", "last_context", "tip", "last_authenticated_publication", "scope", "rows"}
            or ledger["genesis_hash"] != genesis or ledger["last_context"] != context
            or type(ledger["tip"]) is not int or ledger["tip"] != tip
            or type(ledger["last_authenticated_publication"]) is not int
            or ledger["last_authenticated_publication"] != tip - 1
            or ledger["scope"] != "Reconstructed sample units from certified instructions and outcomes. Separate network fees excluded."
            or not isinstance(ledger["rows"], list) or len(ledger["rows"]) != len(rows)):
        raise ValueError("unexpected ledger header, pins or number of checkpoints")
    for observed, expected in zip(ledger["rows"], rows, strict=True):
        if observed != expected or type(observed["height"]) is not int:
            raise ValueError(f"wrong funded checkpoint at height {expected['height']}")


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("ledger", type=Path)
    parser.add_argument("genesis_hash")
    parser.add_argument("last_context")
    args = parser.parse_args()
    try:
        with args.ledger.open("rb") as source:
            verify(source.read(LIMIT + 1), args.genesis_hash, args.last_context)
    except (OSError, ValueError, RecursionError) as error:
        parser.error(str(error))
    print("Article 18 balances and refusal points agree with the fixture at every checkpoint.")


if __name__ == "__main__":
    main()
