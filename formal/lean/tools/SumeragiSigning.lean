import Lean
import Sumeragi.CommitSelection
import Sumeragi.PrepareReservation
import Sumeragi.SigningRefinement

/-! Rust tokens supplied by the same decision trees interpreted in the signing proofs. -/
open Sumeragi

def main : IO Unit := IO.println <| Lean.Json.compress <| Lean.Json.mkObj [
  ("resume", SigningRefinement.resumeViewRust),
  ("timeout", SigningRefinement.timeoutViewRust),
  ("fence", SigningRefinement.voteFenceRust),
  ("select", CommitSelection.selectRust),
  ("cast", CommitSelection.castRust),
  ("reservation", PrepareReservation.guardRust),
  ("store", PrepareReservation.storeRust)]
