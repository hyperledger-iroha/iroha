#!/usr/bin/env python3
"""Require each Core query gas mutation to break a specific Lean proof.

From formal/lean run lake build Kotodama.QueryBudget, then
lake env python3 -B ../../scripts/formal/kotodama_query_mutations.py.
Only temporary copies are mutated. No extra environment settings are needed.
"""

import argparse

import kotodama_flow_mutations as flow

MODEL = flow.LEAN / "Kotodama/QueryBudget.lean"
MUTATIONS = (
    ("IndependentCaps", "checked_iff", "∧ weight p i b ≤ u", "∧ weight p i b ≤ u + 1"),
    ("SortedDiscount", "sorting", "| .page true _ => 1000", "| .page true _ => 250"),
    ("SkipOffset", "sorting", "| .page false n => n", "| .page false n => 0 * n"),
    ("ShortHeader", "framing", "40 + pad a + b", "39 + pad a + b"),
    ("FreeQuantity", "checked", "| .balance .. => payload", "| .balance .. => 0 * payload"),
    ("SkipSingularFloor", "checked", "pool o / rate o.shape = 0 then", "pool o / rate o.shape = 1 then"),
    ("ResumeCursor", "checked", "o.shape = .cursor then .cursor", "o.shape = .cursor then .paid"),
    ("IgnoreOffsetBudget", "checked", "if work o > pool o", "if work o > o.available"),
    ("OverrunHeap", "checked", "align (envelope o) ≤ o.heapFree", "align (envelope o) ≤ o.heapFree + 8"),
    ("LoseRefund", "checked", "| .paid => some (cost o)", "| .paid => some o.available"),
    ("FreePreflight", "checked", "| .metered => some o.available", "| .metered => none"),
    ("ShortPrefix", "checked", "bytes < 16384 then 2", "bytes < 16384 then 1"),
)


if __name__ == "__main__":
    argparse.ArgumentParser(description=__doc__).parse_args()
    flow.check_model(MODEL, MUTATIONS)
