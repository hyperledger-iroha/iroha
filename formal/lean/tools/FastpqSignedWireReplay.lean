import Fastpq.Security.SignedWire

/-! Inspect the compact single-key transfer fixture at the outer codec
boundary. The fixture test compares all three byte arrays independently. -/

open Fastpq.Security.SignedWire

def main (args : List String) : IO Unit := do
  let [file] := args | throw (IO.userError "Expected one signed transaction file.")
  let raw := (← IO.FS.readBinFile file).data.toList
  let some e := decode raw | throw (IO.userError "Rejected noncanonical signed envelope.")
  IO.println s!"Matched {raw.length} signed bytes, {e.payload.length} payload bytes."
  IO.println e.signature
  IO.println e.payload
  IO.println e.key
