import Sumeragi.AvailabilityPairTrace

/-! Check a source capture and reject each deliberately altered observation file. -/
open Sumeragi.Availability

private def accepts (path : String) : IO Bool := do
  return ((PairTrace.parse (← IO.FS.readFile path)).toOption.map PairTrace.check).getD false

def main (args : List String) : IO Unit := do
  let original :: first :: rest := args | throw (IO.userError "expected original and altered captures")
  unless ← accepts original do throw (IO.userError s!"original row-pair capture rejected: {original}")
  for path in first :: rest do
    if ← accepts path then throw (IO.userError s!"altered row-pair capture accepted: {path}")
