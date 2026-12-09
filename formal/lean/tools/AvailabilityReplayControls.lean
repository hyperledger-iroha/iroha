import Sumeragi.AvailabilityTrace

/-! Batch-check corruptions of one fresh Rust capture against the same DA replay
used in the positive kernel proof. The first path is the original capture. -/

open Sumeragi.Availability

private def accepts (path : String) : IO Bool := do
  let input ← IO.FS.readFile path
  return match Trace.parse input with
  | .error _ => false
  | .ok capture => Trace.check capture

def main (args : List String) : IO Unit := do
  let original :: first :: rest := args | throw (IO.userError "expected original and mutated capture paths")
  unless ← accepts original do
    throw (IO.userError s!"original DA capture was rejected: {original}")
  for path in first :: rest do
    if ← accepts path then
      throw (IO.userError s!"mutated DA capture was accepted: {path}")
