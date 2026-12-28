#!/usr/bin/env python3
"""Require a local proof failure for each change in Core observer pricing."""

import kotodama_flow_mutations as flow

MODEL = flow.LEAN / "Kotodama/ObserverBudget.lean"
MUTATIONS = (
    ("RejectEqual", "reserve_exact", "if available < minimum", "if available ≤ minimum"),
    ("WrongFloor", "early_reserve", "(reserve 1 available =", "(reserve 16 available ="),
    ("LoseHeader", "trigger_formula", "(7 + payload + 32)", "(payload + 32)"),
    ("FreeInput", "funding", "↔ max 1 a ≤ g", "↔ a ≤ g"),
    ("NoRefund", "public_conserved", "available, actual, available - actual", "available, actual, 0"),
    ("FreeTrap", "public_unmetered", "else ⟨.failed, available, available, 0⟩",
     "else ⟨.failed, available, 0, available⟩"),
    ("OmitSteps", "events_exact", "+ h.registers) + h.steps)", "+ h.registers) + 0)"),
    ("HalfEvents", "summary_formula", "sat (events h * 2)", "sat (events h * 1)"),
    ("ShortSchema", "history_funding", "summaryCost h 467", "summaryCost h 466"),
    ("AcceptOverrun", "missing_event", "if a > q then", "if a > q + 2 then"),
)


if __name__ == "__main__":
    flow.check_model(MODEL, MUTATIONS)
