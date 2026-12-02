import Sumeragi.Trace

/-! Read and check the ordered trace written by the Rust conformance rehearsal. -/
def main (args : List String) : IO UInt32 := do
  let [path] := args | throw (IO.userError "expected one Sumeragi trace path")
  let input ← IO.FS.readFile path
  match Sumeragi.Trace.parse input >>= Sumeragi.Trace.check with
  | .ok () => IO.println "Sumeragi trace accepted"; return 0
  | .error err => IO.eprintln s!"Sumeragi trace rejected ({repr err})"; return 1
