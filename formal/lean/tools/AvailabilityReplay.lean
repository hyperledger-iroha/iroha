import Lean
import Sumeragi.AvailabilityTrace

/-! Parse the fresh file into a literal list of observations. The kernel reduces
the acquisition checker on those observations and checks the delivery theorem. -/

open Lean Elab Term Sumeragi.Availability

set_option maxRecDepth 8192

deriving instance ToExpr for Trace.Observation
deriving instance ToExpr for Trace.PushResult
deriving instance ToExpr for Trace.PollResult
deriving instance ToExpr for Trace.Event
deriving instance ToExpr for Trace.Capture

elab "availabilityCapture%" : term => do
  let some path ← IO.getEnv "SUMERAGI_LEAN_DA_TRACE_OUT" | throwError "missing acquisition capture path"
  match Trace.parse (← IO.FS.readFile path) with
  | .ok capture => return toExpr capture
  | .error reason => throwError "invalid acquisition capture: {reason}"

private def captured : Trace.Capture := availabilityCapture%

private theorem accepted : Trace.check captured = true := by rfl

private theorem delivered :
    ∃ d, Trace.finish captured = some d ∧ d.payload = captured.payload ∧
      Ready 2 3 2 (Frontier.replay 3 2 2 d.history).1 ∧
      Trace.recoveredPadded d.history = some (d.payload ++ [0]) :=
  Trace.checkedRepair accepted

open Lean Elab Command in
run_cmd do
  let allowed := [``propext, ``Classical.choice, ``Quot.sound]
  for ax in ← liftCoreM (collectAxioms ``delivered) do
    unless allowed.contains ax do throwError "unapproved axiom in the availability replay: {ax}"
