#!/usr/bin/env python3
"""Require each dispatch mutation to falsify a concrete Lean outcome.

From formal/lean, build Kotodama.Dispatch and run this checker with lake env.
Only a false proposition from the proof of checked counts as a rejection.
"""

import argparse

import kotodama_flow_mutations as flow

MODEL = flow.LEAN / "Kotodama/Dispatch.lean"
MUTATIONS = (
    (
        "PriorOwner",
        "checked",
        "| .deferHost owner => .deferred owner",
        "| .deferHost owner => .deferred (owner + 1)",
    ),
    ("RecorderFirst", "checked", "if v < q then some .outOfGas", "if v < q then some .capture"),
    (
        "MissRecorder",
        "checked",
        "else if recorderRefuses then some .capture",
        "else if recorderRefuses then some .trace",
    ),
    (
        "BypassInput",
        "checked",
        "if privateInput then ⟨.privacy, v,",
        "if privateInput then ⟨.success, v,",
    ),
    (
        "KeepPreDebit",
        "checked",
        "refused (prepareError v (some a)).balance",
        "refused (prepareError v none).balance",
    ),
    (
        "ChargePreTrap",
        "checked",
        "| .trap none => refused v .trap",
        "| .trap none => refused 0 .trap",
    ),
    (
        "RevokeOutput",
        "checked",
        "⟨.trace, v, 0, 0, .cleared, false, l ==",
        "⟨.trace, v, 0, 0, .original, false, l ==",
    ),
    ("UsePrepCost", "checked", "then ⟨first p, v, 0, 1", "then ⟨first p, 0, 0, 1"),
    (
        "DropPostCharge",
        "checked",
        "⟨.trace, v - q, 0, 1, .cleared, false, l ==",
        "⟨.trace, v, 0, 1, .cleared, false, l ==",
    ),
    (
        "KeepReserve",
        "checked",
        "| none => ⟨.unwind, v - q, 0, 2,",
        "| none => ⟨.unwind, v - q, q, 2,",
    ),
    ("MaskOwner", "checked", "then ⟨first b, v - q, 0, 2", "then ⟨.trace, v - q, 0, 2"),
    ("RefundFault", "checked", "(price.getD q)", "(price.getD 0)"),
    (
        "HideLocal",
        "checked",
        "privateOutput (.deferred owner)",
        "privateOutput (.deferred (owner + 1))",
    ),
    ("ExcessEqual", "checked", "if q < a then Exit.exceeded", "if q ≤ a then Exit.exceeded"),
    (
        "LatePrivacy",
        "checked",
        "else if cause == .success && privateOutput",
        "else if privateOutput",
    ),
    (
        "SkipFinal",
        "checked",
        "else if cause == .success && privateOutput",
        "else if cause == .success && !privateOutput",
    ),
    (
        "PublishLocal",
        "checked",
        "| .trap | .privacy | .outOfGas => some",
        "| .trap | .privacy | .outOfGas | .capture => some",
    ),
    (
        "PreUnwindScrub",
        "checked",
        "| none => ⟨.unwind, v, 0, 1, .original, false, true⟩",
        "| none => ⟨.unwind, v, 0, 1, .original, false, false⟩",
    ),
    ("LoseChanges", "checked", "l == .active\n", "l == .off\n"),
    ("LoseSuccessBalance", "checked", "some ⟨o.remaining, .success⟩", "some ⟨0, .success⟩"),
    ("CreditTrap", "checked", "some ⟨o.remaining, .trap⟩", "some ⟨o.remaining, .success⟩"),
    (
        "IgnoreCapture",
        "checked",
        "else prepared cap v l packet privateOutput body p",
        "else prepared cap v l (if l == .badBodyShell then false else packet) privateOutput body p",
    ),
    (
        "ReplaceShort",
        "checked",
        ":=\n  ⟨why, v, 0, 1, .original, false, false⟩",
        ":=\n  ⟨if why == .outOfGas then .trap else why, v, 0, 1, .original, false, false⟩",
    ),
    ("InvertExcess", "checked", "then Exit.exceeded q a", "then Exit.exceeded a q"),
    (
        "WaiveZero",
        "checked",
        "match debit v a packet with",
        "match debit v a (packet && a != 0) with",
    ),
    (
        "InflateMeter",
        "checked",
        "charged cap v q (price.getD q) recording",
        "charged cap v q ((price.getD q) + 1) recording",
    ),
)


if __name__ == "__main__":
    argparse.ArgumentParser(description=__doc__).parse_args()
    flow.check_model(MODEL, MUTATIONS)
