#!/usr/bin/env python3
"""Require return-only price, reservation and refund mutations to fail Lean.

From formal/lean run lake build Kotodama, then
lake env python3 -B ../../scripts/formal/kotodama_return_mutations.py.
Only temporary copies are changed.
"""

import argparse

import kotodama_flow_mutations as flow

MODEL = flow.LEAN / "Kotodama/CoreReturn.lean"
MUTATIONS = (
    ("SkipRecoveryRead", "checked", "measured (.control true)", "measured (.control false)"),
    ("ChargeNoOp", "checked", "w.first = 0 then 16", "w.first = 0 then 128"),
    ("ExtraRecipient", "bounded", "w.first ≤ 256", "w.first ≤ 257"),
    ("FreeRegistration", "checked", "w.first * 200", "w.first * 0"),
    ("FreeTransfer", "checked", "w.first * 180", "w.first * 0"),
    ("ExtraManifestByte", "bounded", "w.manifest ≤ 1048576", "w.manifest ≤ 1048577"),
    ("ShortEnvelope", "framed", "7 + w.manifest + 32", "7 + w.manifest + 31"),
    ("FreeProof", "checked", "64 + w.first", "64 + 0 * w.first"),
    ("FreeSpend", "checked", "| .spend => 16 + w.first", "| .spend => 16 + 0 * w.first"),
    ("ExtraItem", "checked", "weight (rate .singular) 1", "weight (rate .singular) 2"),
    ("ShortSequence", "sequence_bound", "5 + limit s.op", "4 + limit s.op"),
    ("RefundOpcode", "success_iff", "admitted rest (v - 5", "admitted rest (v - 4"),
    ("RefundMeteredTrap", "checked", "some ⟨112, .trap⟩", "some ⟨128, .trap⟩"),
    ("RefundUnmeteredTrap", "checked", "some ⟨0, .trap⟩ ∧", "some ⟨128, .trap⟩ ∧"),
    ("ExportDeferral", "checked", "(.deferHost 9)) = none", "(.deferHost 9)) = some ⟨0, .trap⟩"),
    ("ExportOverrun", "checked", "(.ok 129)) = none", "(.ok 129)) = some ⟨0, .success⟩"),
)

BUDGET_MODEL = flow.LEAN / "Kotodama/ReturnBudget.lean"
BUDGET_MUTATIONS = (
    ("ShortFloor", "checked", "NativeGas.minimum .subscription", "NativeGas.minimum .subscription - 1"),
    ("ExtraPrefix", "checked", "accumulated 0 (SubscriptionBudget", "accumulated 1 (SubscriptionBudget"),
    ("ShortPrice", "checked", "price (SubscriptionReturn.operation a)\n", "price (SubscriptionReturn.operation a) - 1\n"),
    ("ShortSuffix", "checked", "net x + need xs", "net x + (need xs - 1)"),
    ("FreeOpcode", "checked", "5 + net x + spend xs", "4 + net x + spend xs"),
    ("SpendFloor", "exact_threshold", "Admits xs (v - 5 - net x)", "Admits xs (v - 5 - minimum x)"),
    ("CutReserve", "checked", "then .trap none else .ok v", "then .trap none else .ok (v - 1)"),
    ("StrictFloor", "checked", "if v < minimum x", "if v ≤ minimum x"),
    ("PrivateOutput", "checked", "(some reply) false", "(some reply) true"),
    ("WrongOpcode", "replay", "invoke x cap (v - 5)", "invoke x cap (v - 4)"),
    ("PricePeak", "projected", "FlowBudget.debits", "id"),
)

if __name__ == "__main__":
    argparse.ArgumentParser(description=__doc__).parse_args()
    flow.check_model(MODEL, MUTATIONS)
    flow.check_model(BUDGET_MODEL, BUDGET_MUTATIONS)
