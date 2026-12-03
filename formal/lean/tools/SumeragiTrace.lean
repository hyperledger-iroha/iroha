import Sumeragi.TraceAgreement

/-! Check a real Rust simulator export from the restart or silent-leader rehearsal. -/
open Sumeragi.Trace

def main (args : List String) : IO UInt32 := do
  let checked ← match args with
    | [path] => do
      let input ← IO.FS.readFile path
      pure (parse input >>= verify)
    | ["--silent", path] => do
      let input ← IO.FS.readFile path
      pure (parseSilent input >>= fun (p, rows) => verifySilent p rows)
    | _ => throw (IO.userError "expected [--silent] <Sumeragi trace path>")
  match checked with
  | .ok () => IO.println "Sumeragi trace accepted"; return 0
  | .error err => IO.eprintln s!"Sumeragi trace rejected ({repr err})"; return 1
