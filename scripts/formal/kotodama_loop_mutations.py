#!/usr/bin/env python3
"""Reject loop pricing and ranking changes at their corresponding Lean proofs.

After lake build Kotodama, run from formal/lean with
lake env python3 -B ../../scripts/formal/kotodama_loop_mutations.py.
"""

import kotodama_flow_mutations as flow

MODEL = flow.LEAN / "Kotodama/LoopBudget.lean"
# Reuse the flow checker's exact edit and theorem-local Lean diagnostics.
MUTATIONS = (
    ("LostFinal", "Run.remaining", "s.iter * n + s.test.sum", "s.iter * n + 0"),
    ("FreeBody", "Run.remaining", "s.test.sum + s.body.sum", "s.test.sum + 0"),
    ("ResumeFault", "Slice.outcome", "bad : (measure t).ok = false", "bad : (measure t).ok = true"),
    ("StalledIndex", "counted_step", "fun i j => j = i + 1", "fun i j => j = i + 0"),
    ("StalledPage", "page_step", "j = (i + 1) %", "j = (i + 0) %"),
    ("ForgedPageCap", "Scan.selectedCap", "| none => 64", "| none => 1"),
    ("IgnoreRequest", "Scan.bounds", "selected ≠ request", "selected ≤ request"),
    ("OverScan", "Scan.bounds", "examined ≠ 64", "examined ≤ 64"),
    (
        "NetAsPeak",
        "page_returned",
        "(measure t).spend ≤ bound ∧ j = n",
        "(measure t).reserve ≤ bound ∧ j = n",
    ),
)


PROGRESS = flow.LEAN / "Kotodama/LoopProgress.lean"
PROGRESS_MUTATIONS = (
    ("ZeroCopy", "provenance", "c.src != 0 && tracks cs c.src", "c.src != 1 && tracks cs c.src"),
    ("OtherExit", "selected", "word.branch = some w.dst", "word.branch = some (w.dst + 1)"),
    ("FreeBackedge", "priceLeft", "w.body.map Word.price ++ [w.back]", "w.body.map Word.price"),
)
REDUCTION = flow.LEAN / "Kotodama/ReductionBudget.lean"
REDUCTION_MUTATIONS = (
    ("RewindInput", "growth", "m.input ≤ offset", "0 ≤ offset"),
    ("TruncateSpill", "growth", "size ≤ aligned", "0 ≤ aligned"),
)


def check() -> None:
    """Require a passing baseline and a theorem-local failure for every mutation."""
    flow.check_model(MODEL, MUTATIONS)
    flow.check_model(PROGRESS, PROGRESS_MUTATIONS)
    flow.check_model(REDUCTION, REDUCTION_MUTATIONS)


if __name__ == "__main__":
    check()
