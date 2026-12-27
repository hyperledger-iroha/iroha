import Lean
import Sumeragi.StoreReplay

open Lean Elab Term Sumeragi.StoreReplay
set_option maxRecDepth 8192
deriving instance ToExpr for Sumeragi.StoreReplay.Identity
deriving instance ToExpr for Sumeragi.StoreReplay.Stage
deriving instance ToExpr for Sumeragi.StoreReplay.Outcome
deriving instance ToExpr for Sumeragi.StoreReplay.Snapshot
deriving instance ToExpr for Sumeragi.StoreReplay.Row

private def changedDigest (xs : List UInt8) := xs.set 0 (xs.headD 0 + 1)

private def controls (rows : List Row) : List (List Row) := [
  rows.map fun | .observed .refused _ s => .observed .refused .ok s | r => r,
  rows.map fun | .observed .stored o s => .observed .stored o {s with state := s.kura} | r => r,
  rows.map fun | .observed .stored o s => .observed .stored o {s with disk := s.disk - 1} | r => r,
  rows.map fun | .observed .retry o s => .observed .retry o {s with kura := s.kura + 1} | r => r,
  rows.map fun | .request h f => .request h {f with wire := changedDigest f.wire} | r => r,
  rows.map fun | .observed .retry o s => .observed .retry o
                  {s with frame := s.frame.map fun f => {f with qc := changedDigest f.qc}} | r => r,
  rows.map fun | .observed .published o s => .observed .published o {s with state := s.state - 1} | r => r,
  rows.map fun | .request h f => .request h {f with block := changedDigest f.block} | r => r,
  rows.map fun | .request h f => .request h {f with result := changedDigest f.result} | r => r,
  rows.eraseIdx 4]

elab "kuraCapture%" : term => do
  let some path ← IO.getEnv "SUMERAGI_LEAN_STORE_TRACE" | throwError "missing SUMERAGI_LEAN_STORE_TRACE"
  match parse (← IO.FS.readFile path) with
  | .error reason => throwError "malformed Kura capture: {reason}"
  | .ok rows =>
    unless check rows do throwError "stored frame, heights or call outcomes diverged"
    for changed in controls rows do
      if check changed then throwError "accepted a changed Kura observation"
    return toExpr rows

private def observed : List Row := kuraCapture%
example : check observed = true := by decide +kernel
