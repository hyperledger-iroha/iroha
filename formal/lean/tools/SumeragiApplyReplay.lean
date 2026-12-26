import Lean
import Sumeragi.ApplyReplay

/-! Check both complete native executions, then falsify individual observations
while retaining the rest of the original packets and driver events. -/
open Lean Elab Term Sumeragi.ApplyReplay
set_option maxRecDepth 65536
set_option maxHeartbeats 16000000
deriving instance ToExpr for Row

private def controls (rows : List Row) : List (String × List Row) := [
  ("early applied height", rows.map fun r => match r with | .tip 1 0 => .tip 1 1 | _ => r),
  ("missing FIFO head", rows.map fun r => match r with | .missing _ => .missing 1 | _ => r),
  ("parent execution result", rows.map fun r => match r with
    | .body h b p _ hd => .body h b p (List.replicate 32 0xa1) hd | _ => r),
  ("operation order", rows.map fun r => match r with
    | .append h b => .publish h b | .publish h b => .append h b | _ => r),
  ("local prepared result", rows.map fun r => match r with
    | .prepare h b _ => .prepare h b (List.replicate 32 2) | _ => r),
  ("feedback height", rows.map fun r => match r with
    | .applied h b hd e c => .applied (h+1) b hd e c | _ => r),
  ("feedback epoch context", rows.map fun r => match r with
    | .applied h b hd e _ => .applied h b hd e (List.replicate 32 0) | _ => r),
  ("header hash", rows.map fun r => match r with
    | .applied h b _ e c => .applied h b (List.replicate 32 0) e c | _ => r),
  ("next proposal height", rows.map fun r => match r with
    | .parent h b r e c => .parent (h+1) b r e c | _ => r),
  ("post-application parent result", rows.map fun r => match r with
    | .parent h b _ e c => .parent h b (List.replicate 32 0) e c | _ => r),
  ("header preimage", rows.map fun r => match r with
    | .body h b p r hd => .body h b p r (hd.set 134 0) | _ => r)]

elab "applyCapture%" : term => do
  let some path ← IO.getEnv "SUMERAGI_LEAN_APPLY_TRACE" | throwError "missing SUMERAGI_LEAN_APPLY_TRACE"
  match parse (← IO.FS.readFile path) with
  | .error why => throwError "malformed native application capture: {why}"
  | .ok rows =>
    unless check rows do throwError "native certificate, body or application diverged"
    for (name, changed) in controls rows do
      if check changed then throwError "accepted changed {name}"
    return toExpr rows

private def observed : List Row := applyCapture%
example : check observed = true := by decide +kernel
