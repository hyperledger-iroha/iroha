#!/usr/bin/env python3
"""Require the named Lean proof to reject each payment accounting change."""

import argparse

import kotodama_flow_mutations as flow

MODEL = flow.LEAN / "Kotodama/PaymentWindow.lean"
MUTATIONS = (
    (
        "SignedWithoutController",
        "charge_bound",
        "a.tariff (s.signed + s.authority) ≤ s.limit",
        "a.tariff s.signed ≤ s.limit",
    ),
    (
        "DropController",
        "rejected_exact",
        "a.effective - a.vm.balance + a.recordGas",
        "a.effective - a.vm.balance",
    ),
    (
        "BillUnspentGas",
        "rejected_exact",
        "a.effective - a.vm.balance + a.recordGas",
        "a.effective + a.recordGas",
    ),
    (
        "DiscardRetryBurn",
        "pending_prefix",
        "prior h t + rejectedBurn (h.attempt t)",
        "prior h t + 0 * rejectedBurn (h.attempt t)",
    ),
    (
        "IgnoreSenderPrincipal",
        "payment_window",
        "q + (if payer = .source then (reserve : Int) else 0)",
        "0 + (if payer = .source then (reserve : Int) else 0)",
    ),
    (
        "IgnoreSenderFee",
        "payment_window",
        "if payer = .source then (reserve : Int) else 0",
        "if payer = .source then (0 : Int) else 0",
    ),
    (
        "IgnoreReceiverFee",
        "payment_window",
        "if payer = .destination then (reserve : Int) else 0",
        "if payer = .destination then (0 : Int) else 0",
    ),
    ("EntryFour", "run_path", "5 ≤ v ∧ ∃ quote actual", "4 ≤ v ∧ ∃ quote actual"),
    ("SkipRefund", "run_path", "Path es (v - 5 - actual)", "Path es (v - 5 - quote)"),
    (
        "IgnoreLastLimit",
        "prefix_bound",
        "envelope limits n + limits n",
        "envelope limits n + 0 * limits n",
    ),
    (
        "IgnoreArtifactBurn",
        "rejected_exact",
        "a.vm.outcome = .success ∧ a.application = .rejected))",
        "a.vm.outcome = .success ∧ a.application = .accepted))",
    ),
    (
        "LoseArtifactRefund",
        "artifact_rejection",
        "price + a.tariff.gasRate * (s.signed - budget s +\n"
        "      (a.vm.balance - (reservations a s).admitted.sum))",
        "price + a.tariff.gasRate * (s.signed - budget s + 0)",
    ),
    (
        "ServeRejectedApplication",
        "reaches_driver",
        "(h.attempt i).application ≠ .rejected",
        "(h.attempt i).application = .rejected",
    ),
)

APPLICATION_MODEL = flow.LEAN / "Kotodama/DirectBudget.lean"
APPLICATION_MUTATIONS = (
    (
        "FreeArtifactWork",
        "checked",
        "rejected a.tariff (a.effective - a.vm.balance) a.recordGas a.tail",
        "rejected a.tariff 0 a.recordGas a.tail",
    ),
    (
        "FreeArtifactController",
        "checked",
        "rejected a.tariff (a.effective - a.vm.balance) a.recordGas a.tail",
        "rejected a.tariff (a.effective - a.vm.balance) 0 a.tail",
    ),
    (
        "KeepAbandonedArtifact",
        "checked",
        "if a.abandoned then none",
        "if false then none",
    ),
    (
        "ForceArtifactCharge",
        "checked",
        "rejected a.tariff (a.effective - a.vm.balance) a.recordGas a.tail",
        "rejected a.tariff (a.effective - a.vm.balance) a.recordGas .funded",
    ),
    (
        "PublishRejectedArtifact",
        "checked",
        "else rejected a.tariff (a.effective - a.vm.balance) a.recordGas a.tail",
        "else some (applied a.tariff (a.effective - a.vm.balance + a.recordGas))",
    ),
    (
        "PublishOverflow",
        "checked",
        "project a.tariff a.effective a.recordGas a.vm a.abandoned a.fits a.tail",
        "project a.tariff a.effective a.recordGas a.vm a.abandoned true a.tail",
    ),
)

RESERVATION_MODEL = MODEL
RESERVATION_MUTATIONS = (
    (
        "IgnoreSignedRecordCap",
        "reservation_bound",
        "if used + cost ≤ signed ∧ used + cost ≤ room then",
        "if used ≤ signed ∧ used + cost ≤ room then",
    ),
    (
        "IgnoreBlockRecordCap",
        "reservation_bound",
        "if used + cost ≤ signed ∧ used + cost ≤ room then",
        "if used + cost ≤ signed ∧ used ≤ room then",
    ),
    (
        "ForgetEarlierWrite",
        "reservation_bound",
        "let later := reserveWrites signed room (used + cost) rest",
        "let later := reserveWrites signed room used rest",
    ),
    (
        "DropAdmittedWrite",
        "reservation_prefix",
        "⟨cost :: later.admitted, later.denied⟩",
        "⟨0 :: later.admitted, later.denied⟩",
    ),
    (
        "KeepDeniedWrite",
        "reservation_denied",
        "else ⟨[], some cost⟩",
        "else ⟨[cost], some cost⟩",
    ),
    (
        "SkipRecordDenial",
        "reservation_denied",
        "else ⟨[], some cost⟩",
        "else ⟨[], none⟩",
    ),
    (
        "FreeRecordPrefix",
        "reservation_refund",
        "a.recordGas = s.authority + (reservations a s).admitted.sum",
        "a.recordGas = s.authority + 0 * (reservations a s).admitted.sum",
    ),
    (
        "RefundAdmittedWrite",
        "reservation_refund",
        "s.signed - budget s + (a.vm.balance - (reservations a s).admitted.sum)",
        "s.signed - budget s + a.vm.balance",
    ),
    (
        "ChargeDeniedWrite",
        "denied_prefix",
        "let records := s.authority + paid.sum",
        "let records := s.authority + paid.sum + cost",
    ),
    (
        "PublishDeniedWrite",
        "denied_prefix",
        "(reservations a s).denied ≠ none → a.application = .rejected",
        "(reservations a s).denied ≠ none → a.application = .accepted",
    ),
    (
        "RecordsOnSkippedVM",
        "skipped_records",
        "a.application = .skipped → s.requests = []",
        "a.application = .accepted → s.requests = []",
    ),
)


if __name__ == "__main__":
    argparse.ArgumentParser(description=__doc__).parse_args()
    flow.check_model(MODEL, MUTATIONS)
    flow.check_model(APPLICATION_MODEL, APPLICATION_MUTATIONS)
    flow.check_model(RESERVATION_MODEL, RESERVATION_MUTATIONS)
