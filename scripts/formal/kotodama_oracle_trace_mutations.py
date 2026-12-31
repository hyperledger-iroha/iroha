#!/usr/bin/env python3
"""Check the peak, debit and completed verdict for ordered Oracle queues."""

import argparse

import kotodama_flow_mutations as flow

MODEL = flow.LEAN / "Kotodama/OracleTrace.lean"
MUTATIONS = (
    ("SkipBatchFloor", "checked", ".lockOpen _ => .batchOrLock", ".lockOpen _ => .nonempty"),
    ("RaiseControlFloor", "checked", ".control _ => .nonempty", ".control _ => .batchOrLock"),
    ("QueueEmptyBatch", "checked", ".batch 0 => true", ".batch 0 => false"),
    (
        "WaiveFailedPreflight",
        "checked",
        "if queued then .ok cost else .trap (some cost)",
        "if queued then .ok cost else .trap (some 0)",
    ),
    (
        "ForfeitBeforeEntry",
        "dynamic_rejection",
        "minimum (dynamicFloor c) then limit - v + 5 else limit",
        "minimum (dynamicFloor c) then limit else limit",
    ),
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
    ("EarlyOpcode", "restaged_balance", "else if v < 80 then ⟨", "else if v < 79 then ⟨"),
    ("FreeMintOpcode", "restaged_balance", "⟨v - 80, .trap⟩", "⟨v - 75, .trap⟩"),
    ("OverbillLastMove", "restaged_rejection", "min v 75", "75"),
    (
        "ForgetMintOpening",
        "restaged_rejection",
        "DirectBudget.rejected rate (limit - v + if v < 5 then 0 else 5)",
        "DirectBudget.rejected rate (if v < 5 then 0 else 5)",
    ),
    (
        "IgnoreReturnPeak",
        "restaged_return",
        "max peak (280 + costs.sum) ≤ v ∧ left + 280 + costs.sum = v) ∧",
        "280 + costs.sum ≤ v ∧ left + 280 + costs.sum = v) ∧",
    ),
    (
        "WaiveReturn",
        "restaged_return",
        "applied rate (limit - v + 280 + costs.sum + recordGas)",
        "applied rate (limit - v + 280 + recordGas)",
    ),
    (
        "ForfeitReturnBalance",
        "restaged_return",
        "some ⟨v - 280 - paid.sum, .trap⟩ ∧",
        "some ⟨0, .trap⟩ ∧",
    ),
    (
        "BillUnpaidReturn",
        "restaged_return",
        "DirectBudget.rejected rate (limit - v + 280 + paid.sum) recordGas tail",
        "DirectBudget.rejected rate (limit - v + 280 + paid.sum + n) recordGas tail",
    ),
    (
        "LoseMintRefund",
        "mixed_boundaries",
        ".fixed c => 5 + (prices c).sum",
        ".fixed c => 5 + quote c",
    ),
    (
        "IgnoreMixedQuote",
        "mixed_boundaries",
        ".fixed c => 5 + quote c",
        ".fixed c => 5 + (prices c).sum",
    ),
    (
        "FreeDynamicCall",
        "mixed_boundaries",
        ".dynamic c => 5 + measured c",
        ".dynamic c => measured c",
    ),
    (
        "FreeInterleave",
        "mixed_boundaries",
        "a :: as => max (demand a) (charge a + peak as)",
        "a :: as => max (demand a) (0 + peak as)",
    ),
    ("FundEmptyBatch", "mixed_boundaries", ".dynamic c => !emptyBatch c", ".dynamic _ => true"),
    (
        "KeepFailedReserve",
        "mixed_boundaries",
        "minimum (dynamicFloor c) then v - 5 else 0",
        "minimum (dynamicFloor c) then v - 5 else v - 5",
    ),
    (
        "SkipSubscriptionFloor",
        "subscription_boundaries",
        ".subscription a => 5 + max 4096 (cost a)",
        ".subscription a => 5 + cost a",
    ),
    (
        "KeepSubscriptionReserve",
        "subscription_boundaries",
        ".subscription a => 5 + cost a",
        ".subscription a => 5 + max 4096 (cost a)",
    ),
    (
        "WaiveSubscriptionPreflight",
        "subscription_boundaries",
        "budget < actual then Reply.trap (some budget)",
        "budget < actual then Reply.trap (some 0)",
    ),
    (
        "RejectExactSubscription",
        "subscription_boundaries",
        "budget < actual then Reply.trap",
        "budget ≤ actual then Reply.trap",
    ),
    (
        "SettleLocalSubscription",
        "subscription_boundaries",
        "if isLocal then Reply.deferHost owner",
        "if isLocal then Reply.trap (some (owner * 0))",
    ),
    (
        "BillStickySuffix",
        "subscription_sticky",
        "SubscriptionBudget.deferred why then none else DirectBudget.rejected rate limit recordGas tail",
        "SubscriptionBudget.deferred why then none else DirectBudget.rejected rate (limit + later.length) recordGas tail",
    ),
    (
        "ChargeMixedSuffix",
        "rejection",
        "limit - unspent (limit - debit before) a",
        "limit - unspent (limit - debit before) a + later.length",
    ),
)


QUEUE_MODEL = flow.LEAN / "Kotodama/NativeQueue.lean"
QUEUE_MUTATIONS = (
    ("WrongRegister", "checked", "some (12, 1)", "some (11, 1)"),
    ("FreeDocument", "checked", "some (reg, 64)", "some (reg, 0)"),
    ("BillEnvelope", "checked", ".metadata x.stored (x.size 12) x.encoded",
     ".metadata (x.size 12) (x.size 12) (Nat.le_refl _)"),
    ("InvertToggle", "checked", ".toggle x.flag", ".toggle (!x.flag)"),
    ("SkipTransfer", "checked", ".mintNft x.flag", ".mintNft false"),
    ("DiscountMint", "checked", "⟨380, none⟩", "⟨200, none⟩"),
    ("DuplicateOffer", "checked", "(0xB8, .document", "(0xBD, .document"),
)


if __name__ == "__main__":
    argparse.ArgumentParser(description=__doc__).parse_args()
    flow.check_model(QUEUE_MODEL, QUEUE_MUTATIONS)
    flow.check_model(MODEL, MUTATIONS)
