import Lean
import Sumeragi.DriverReplay

/-! Elaborate the node-driver capture to a literal list. The kernel evaluates the
reducer action routing, both file attempts, persistence completions, polled signed packets, peer order and restart
projection against the observed rows. -/
open Lean Elab Term Sumeragi.DriverReplay

set_option maxRecDepth 16384
set_option maxHeartbeats 8000000

deriving instance ToExpr for Sumeragi.DriverPipeline.Stage
deriving instance ToExpr for Buffer
deriving instance ToExpr for RecordedViews
deriving instance ToExpr for Row

elab "driverCapture%" : term => do
  let some path ← IO.getEnv "SUMERAGI_LEAN_DRIVER_TRACE" | throwError "missing SUMERAGI_LEAN_DRIVER_TRACE"
  let input ← IO.FS.readFile path
  match parse input with
  | .ok rows =>
    -- Give a useful capture error before independently reducing the literal
    -- observations inside the kernel below.
    unless check rows do throwError "driver observations diverge from the persistence, release or restart rules"
    return toExpr rows
  | .error detail => throwError "could not decode {path}: {detail}"

private def observed : List Row := driverCapture%

example : ∃ p r, params observed = some p ∧ run p = some r ∧ Verified observed p r :=
  verified (by decide +kernel)
