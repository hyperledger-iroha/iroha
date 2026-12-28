#!/usr/bin/env python3
"""Require proof-local rejection of counted-loop entry, rank and price changes.

After lake build Kotodama, run from formal/lean with
lake env python3 -B ../../scripts/formal/kotodama_counted_mutations.py.
"""

import kotodama_flow_mutations as flow

MODEL = flow.LEAN / "Kotodama/CountedBudget.lean"
MUTATIONS = (
    ("NonzeroStart", "startsZero", "v == 0", "v == 1"),
    (
        "BypassStart",
        "startsZero",
        ".other false :: rest => initialized",
        ".other _ :: rest => initialized",
    ),
    ("LastJumpWins", "joined", "if state.1 then none", "if state.1 then some pc"),
    ("ExtraPreheader", "entryFacts", "min 32 w.head", "min 33 w.head"),
    ("TraceZero", "traced", "if c.src = 0 then none", "if c.src = 1 then none"),
    ("WrongReply", "followsReply", "source cs k = some 10", "source cs k = some 11"),
    ("DoubleAdvance", "delayed", "cs k = r k + 1", "cs k = r k + 2"),
    ("DoubleWrite", "fold", "if done then 0 else 1", "if done then 0 else 2"),
    ("ReversedGuard", "advances", "k n 10 ≠ 0", "k n 10 = 0"),
    ("LoseContinuation", "earlyExit", "(price + cost)", "price"),
)


def check() -> None:
    """Check the baseline and require each edit to fail its named proof."""
    flow.check_model(MODEL, MUTATIONS)


if __name__ == "__main__":
    check()
