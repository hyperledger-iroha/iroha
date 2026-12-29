import Kotodama.NativeQueue

/-! Emit the ordered formula-18 rows for comparison with the compiled IVM policy. -/

open Kotodama.NativeQueue

def main : IO Unit := do
  for (number, kind) in rows do
    let row := record kind
    let document := match row.document with
      | none => "none"
      | some (reg, rate) => s!"{reg} {rate}"
    IO.println s!"oracle-native {number} {row.price} {document}"
