#!/usr/bin/env python3
"""Check the peak, debit and completed verdict for ordered Oracle queues."""

import argparse

import kotodama_flow_mutations as flow

MODEL = flow.LEAN / "Kotodama/OracleTrace.lean"
MUTATIONS = (
    ("IgnorePeak", "checked", "max (quote c)", "max (prices c).sum"),
    ("KeepReserve", "checked", "((prices c).sum + required cs)", "(quote c + required cs)"),
    ("FreeOp", "checked", "5 + max (quote c)", "0 + max (quote c)"),
    ("ForgetPrior", "checked", "(prices c).sum + required cs", "0 + required cs"),
    ("DoubleOp", "checked", "cs.length * 5", "cs.length * 10"),
    ("FreeBody", "checked", "cs.length * 5 + net cs", "cs.length * 5 + 0 * net cs"),
    ("Underquote", "checked", "some (.ok (quote c))", "some (.ok (prices c).sum)"),
    ("Overquote", "checked", "some (.ok (quote c))", "some (.ok (quote c + 1))"),
    ("NoRefund", "checked", "dispatch c (.ok (prices c).sum)", "dispatch c (.ok (quote c))"),
    ("LostMeter", "checked", "some reply, false", "some (Reply.trap none), false"),
    ("MaskFailure", "checked", "some reply, false", "some (Reply.ok (prices c).sum), false"),
    ("PrivateOutput", "checked", "some reply, false", "some reply, true"),
    ("FreeMove", "restaged_balance", "⟨v - 75, .trap⟩", "⟨v - 74, .trap⟩"),
    ("EarlyOpcode", "restaged_balance", "else if v < 80 then", "else if v < 79 then"),
    ("FreeMintOpcode", "restaged_balance", "⟨v - 80, .trap⟩", "⟨v - 75, .trap⟩"),
)


if __name__ == "__main__":
    argparse.ArgumentParser(description=__doc__).parse_args()
    flow.check_model(MODEL, MUTATIONS)
