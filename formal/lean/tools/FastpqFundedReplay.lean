import FastpqFundedPair

/-! Compare the first one or two allocations on fresh Rust and Lean arenas.
Only the work cap and base words are inputs. A dash denotes a repeated key. -/
open Fastpq.Security.FundedPair

private def row (s : String) : Option String := do
  let [cap,a,b] := s.splitOn " " | none
  let n ← cap.toNat?
  let x ← a.toNat?
  guard (n < 2^64 && x < 2^32)
  if b = "-" then
    return match single n x.toUInt32 with
      | none => "none"
      | some p => s!"some {p}"
  let y ← b.toNat?
  guard (y < 2^32)
  return match pair n x.toUInt32 y.toUInt32 with
    | none => "none"
    | some (p,q) => s!"some {p} {q}"

def main : IO Unit := do
  let stdin ← IO.getStdin
  let mut count := 0
  repeat
    let line ← stdin.getLine
    if line.isEmpty then break
    let some value := row line.trimAscii.toString | throw (IO.userError "invalid funded path input")
    IO.println value
    count := count + 1
  if count = 0 then throw (IO.userError "empty funded path inputs")
