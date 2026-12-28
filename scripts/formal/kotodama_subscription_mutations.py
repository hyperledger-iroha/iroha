#!/usr/bin/env python3
"""Check subscription queue counterexamples in Lean after building Kotodama."""

import argparse

import kotodama_flow_mutations as flow

MODEL = flow.LEAN / "Kotodama/SubscriptionBudget.lean"
MUTATIONS = (
    ("DropPayment", "charged_once", "canPay && nonzero", "canPay && !nonzero"),
    ("ZeroPays", "charged_once", "canPay && nonzero", "canPay || nonzero"),
    (
        "MissingInvoice",
        "ordered",
        "[.writeState s.val, .writeInvoice i.val, .unregister] ++\n        (if",
        "[.writeState s.val, .unregister] ++\n        (if",
    ),
    (
        "SwapWrites",
        "ordered",
        "[.writeState s.val, .writeInvoice i.val, .unregister] ++\n        (if",
        "[.writeInvoice i.val, .writeState s.val, .unregister] ++\n        (if",
    ),
    (
        "MissingRenewal",
        "ordered",
        "(if renew then [.register] else [])",
        "(if renew then [] else [.register])",
    ),
    ("ForgetUnregister", "price", "| .unregister => 150", "| .unregister => 0"),
    ("UnpricedRenewal", "price", "200 + 50", "200 + 49"),
    ("NoPayloadCost", "price", "64 + b\n", "64 + 0 * b\n"),
    ("DropUsage", "price", "| .usage s => [.writeState s.val]", "| .usage _ => []"),
    ("PriceUnderflow", "limit", "cost a ≤ 2097860", "cost a ≤ 2097859"),
    ("Overdraw", "rollback", "if available < accumulated 0", "if available ≤ accumulated 0"),
    ("DeferTooSoon", "partial_rollback", "if localRefusal then", "if !localRefusal then"),
    ("PublishRejected", "admission", "if accepted then stage", "if !accepted then stage"),
    (
        "LeakPartial",
        "no_export",
        "⟨completed, internal, none⟩",
        "⟨completed, internal, some internal⟩",
    ),
    ("LostPrefix", "no_export", "prior ++ prefixItems\n", "prior ++ prefixItems.take 0\n"),
    (
        "PriceRetainedOnly",
        "no_export",
        "decide (accumulated 0 (queue a) ≤ available)",
        "decide (accumulated 0 prefixItems ≤ available)",
    ),
    (
        "SuppressBudgetTrap",
        "checked",
        "| .items | .bytes | .invalid => false",
        "| .items | .bytes | .invalid => true",
    ),
    ("CompletedLocalRefusal", "checked", "| .localFailure => true", "| .localFailure => false"),
    ("DropFloor", "funding_iff", "max 4096 (cost a)", "max 0 (cost a)"),
    ("PriceOnlyFloor", "funding_iff", "max 4096 (cost a)", "max 4096 (0 * cost a)"),
)


if __name__ == "__main__":
    argparse.ArgumentParser(description=__doc__).parse_args()
    flow.check_model(MODEL, MUTATIONS)
