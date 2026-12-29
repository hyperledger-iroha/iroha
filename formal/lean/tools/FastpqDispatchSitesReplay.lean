import FastpqDispatchSites

/-! Emit the actual inputs to the placement theorem. Keep object offsets
for the instruction windows and owner-relative byte offsets for calls. -/
open Fastpq.Security.DispatchSites

private def label (sym : Symbol) : String :=
  ((reprStr sym).splitOn ".").getLast?.getD ""

#eval show IO Unit from do
  for w in windows do
    let words := String.intercalate " " (w.words.map toString)
    IO.println s!"window {label w.owner} {w.pc} {words}"
  for s in sites do
    let some raw := s.raw | throw (IO.userError "missing branch word")
    IO.println s!"call {label s.owner} {s.offset} {label s.dest} {raw}"
