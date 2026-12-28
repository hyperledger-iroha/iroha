#!/usr/bin/env python3
"""Check the Oracle subscription entry guard and pre-existing failure precedence."""

import argparse

import kotodama_flow_mutations as flow

MODEL = flow.LEAN / "Kotodama/SubscriptionEntry.lean"
MUTATIONS = (
    ("ChargePrepare", "prepare_first", "prepareError v none", "prepareError v (some v)"),
    ("RefundAll", "after_debit", "settle cap v q q false", "settle cap v q 0 false"),
    ("ExportPrior", "closed", "some failed, prior, none", "some failed, prior, some prior"),
    (
        "PreferLimit",
        "priority",
        "| .measured first _ => first",
        "| .measured first second => second.getD first",
    ),
    (
        "CompleteDeferred",
        "incomplete",
        "| .incomplete | .localDecode => true",
        "| .localDecode => true",
    ),
    (
        "DeferInvalid",
        "completed_trap",
        "| .incomplete | .localDecode => true",
        "| .incomplete | .localDecode | .invalid => true",
    ),
    (
        "MislabelBytes",
        "checked",
        "| .budget why => why",
        "| .budget .bytes => .items\n  | .budget why => why",
    ),
    (
        "FinalizeLocal",
        "checked",
        "| .measured first _ => first",
        "| .measured first _ => if first == .localDecode then .invalid else first",
    ),
    ("ReplaceFault", "checked", "some why, post.balance", "some .items, post.balance"),
)


if __name__ == "__main__":
    argparse.ArgumentParser(description=__doc__).parse_args()
    flow.check_model(MODEL, MUTATIONS)
