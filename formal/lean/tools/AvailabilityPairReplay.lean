import Lean
import Sumeragi.AvailabilityPairTrace

/-! Transcribe observed native events into literals so the kernel checks every erasure case. -/
open Lean Elab Term Sumeragi.Availability

set_option maxRecDepth 8192

deriving instance ToExpr for Trace.Observation
deriving instance ToExpr for Trace.PushResult
deriving instance ToExpr for Trace.PollResult
deriving instance ToExpr for Trace.Event
deriving instance ToExpr for PairTrace.Run
deriving instance ToExpr for PairTrace.Capture

elab "pairCapture%" : term => do
  let some path ← IO.getEnv "SUMERAGI_LEAN_DA_PAIRS_OUT" | throwError "missing row-pair capture path"
  match PairTrace.parse (← IO.FS.readFile path) with
  | .ok capture => return toExpr capture
  | .error reason => throwError "invalid row-pair capture: {reason}"

private def captured : PairTrace.Capture := pairCapture%

private theorem checked :
    captured.runs.map (·.missing) = PairTrace.patterns ∧
    ∀ a b : Fin 3, ∃ r ∈ captured.runs, r.missing = (a.val,b.val) ∧
      PairTrace.Repaired captured.payload r :=
  PairTrace.allPairsRepaired (by rfl)

open Lean Elab Command in
run_cmd do
  let allowed := [``propext, ``Classical.choice, ``Quot.sound]
  for ax in ← liftCoreM (collectAxioms ``checked) do
    unless allowed.contains ax do throwError "unapproved axiom in the row-pair replay: {ax}"
