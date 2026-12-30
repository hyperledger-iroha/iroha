import Amx.RelayReservation

/-! Run the checked admission definitions on a supplied inventory and raw ordered keys.
Emit the full admitted membership in canonical corpus order, independently of the
list insertion order used to model Rust's inventory. -/
open Amx.RelayReservation

private def key (n : Nat) : Key :=
  if n < 3 then .ordinary ⟨n,0⟩ else
    let g := (n-3)/2
    let group : Group := ⟨⟨g/4, (g/2)%2⟩, g%2⟩
    if (n-3)%2 = 0 then .carrier group else .handoff group

private def replay (input : String) : Except String String := do
  let words ← input.trimAscii.toString.splitOn " " |>.mapM fun word =>
    word.toNat?.elim (.error "invalid number") .ok
  let mode :: cap :: count :: rest := words | throw "expected mode, capacity, inventory length"
  unless count ≤ rest.length && rest.all (· < 19) do throw "invalid input"
  let inv := (rest.take count).map key
  let raw := rest.drop count
  let request := raw.map key
  let parsed := parse request
  if mode == 1 && parsed.isNone then return "binding"
  let some before := inv.foldlM (admit cap) [] | return "snapshot"
  let result ← match mode, request, parsed with
    | 0, [k], _ => pure (admit cap before k)
    | 1, _, some r => pure (stage cap before r)
    | 2, [k, _, next], _ =>
      -- A matched pre-sign refusal followed by another admission. The three
      -- checkpoint kinds carry opaque bytes and never count as Reserved.
      let observed ← match raw[1]? with
        | some 0 => pure (Record.reserved 0)
        | some 1 => pure (Record.signed ⟨1,1⟩ 1)
        | some n => if n ≤ 4 then pure (Record.checkpoint n) else throw "invalid progress"
        | none => throw "missing progress"
      pure (admit cap (deferInventory before k observed) next)
    | _, _, _ => throw "invalid replay mode"
  let some after := result | return "capacity"
  let membership := (List.range 19).filter (fun i => after.contains (key i))
  return String.intercalate " " (["accepted",toString after.length] ++ membership.map toString)

def main : IO Unit := do
  let stdin ← IO.getStdin
  repeat
    let line ← stdin.getLine
    if line.isEmpty then break
    IO.println (← IO.ofExcept (replay line))
