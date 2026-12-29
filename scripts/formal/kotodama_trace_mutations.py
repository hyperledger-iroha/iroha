#!/usr/bin/env python3
"""Reject altered direct-call charges, trace outcomes and fee rows at named witnesses."""

import argparse

import kotodama_flow_mutations as flow

MODEL = flow.LEAN / "Kotodama/TraceBudget.lean"
MUTATIONS = (
    ("Short", "checked", "if v < n then", "if v ≤ n then"),
    ("Trap", "checked", "if trap then", "if !trap then"),
    ("Spend", "checked", "v - n, if trap", "v - 0*n, if trap"),
    ("Stop", "checked", "| .abandon => none", "| .abandon => some ⟨v, .trap⟩"),
    ("Scall", "checked", "invoke cap (v - 5)", "invoke cap (v - 4)"),
    ("Minimum", "checked", "v < minimum", "v ≤ minimum"),
    ("ShortOp", "checked", "if v < 5 then", "if v < 6 then"),
    ("Reserve", "checked", "else .ok v", "else .ok minimum"),
    (
        "Retry",
        "checked",
        "match step cap v e with\n    | none => none",
        "match step cap v e with\n    | none => trace cap es v",
    ),
    (
        "Rollback",
        "checked",
        "trace cap es r.balance else some r",
        "trace cap es r.balance else trace cap es r.balance",
    ),
    ("Credit", "checked", "trace cap es r.balance", "trace cap es v"),
    (
        "Controller",
        "checked",
        "project rate effective recordGas r",
        "project rate effective (recordGas + 1) r",
    ),
    (
        "Block",
        "checked",
        "project rate effective recordGas r",
        "project rate (effective + 1) recordGas r",
    ),
    ("Local", "checked", "r abandoned fits tail", "r (!abandoned && false) fits tail"),
    ("Overflow", "checked", "r abandoned fits tail", "r abandoned (fits || true) tail"),
    (
        "Funding",
        "checked",
        "r abandoned fits tail",
        "r abandoned fits (if tail == .deferred then .funded else tail)",
    ),
)


if __name__ == "__main__":
    argparse.ArgumentParser(description=__doc__).parse_args()
    flow.check_model(MODEL, MUTATIONS)
