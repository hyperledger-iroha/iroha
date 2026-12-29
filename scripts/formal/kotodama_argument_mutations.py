#!/usr/bin/env python3
"""Check argument installation counterexamples in Lean after building Kotodama."""

import argparse

import kotodama_flow_mutations as flow

MODEL = flow.LEAN / "Kotodama/ArgumentInstall.lean"
MUTATIONS = (
    ("StrictInput", "checked", "next ≤ 65536 then spill", "next < 65536 then spill"),
    ("DropPadding", "checked", "align n + spill cursor ns", "n + spill cursor ns"),
    ("ConsumeInputOnSpill", "checked", "align n + spill cursor ns", "align n + spill next ns"),
    ("StrictHeap", "checked", "decide (used + align n ≤ limit)", "decide (used + align n < limit)"),
    ("ForgetSpill", "checked", "scan cursor (used + align n)", "scan cursor (used + 0 * align n)"),
    ("ForgetReservation", "checked", "scan cursor used (limit - reserved)", "scan cursor used limit"),
    ("SaturateReservation", "checked", "decide (reserved ≤ limit)", "decide (0 * reserved ≤ limit)"),
    ("ZeroWords", "checked", "if words = 0 ∨", "if words = 8193 ∨"),
    ("OffByOne", "checked", "∨ 8192 < words then", "∨ 8192 ≤ words then"),
    ("WrongPlanDebit", "checked", "ticket ≠ some actual then", "ticket = none then"),
    ("ReuseTicket", "checked", "⟨.short, balance, none⟩", "⟨.short, balance, ticket⟩"),
    ("DrainOnFailure", "checked", "⟨.short, balance, none⟩", "⟨.short, 0, none⟩"),
    ("StrictGas", "checked", "else if balance < 8 * words", "else if balance ≤ 8 * words"),
    ("FreeTable", "checked", "balance - 8 * words, none", "balance - 0 * words, none"),
    ("IgnoreCapacity", "checked", "if capacity then .ready", "if capacity || true then .ready"),
)


if __name__ == "__main__":
    argparse.ArgumentParser(description=__doc__).parse_args()
    flow.check_model(MODEL, MUTATIONS)
