import Amx.DecisionContext
import Amx.DecisionCoverage

/-! Replay authenticated height ranges and prepared vote states. The output
contains the coverage verdict and the first height of every retained epoch. -/
open Iroha.Isi.Amx

private def ranges : Nat → List Nat → Except String (List Epoch × List Nat)
  | 0, rest => .ok ([], rest)
  | n+1, first :: last :: rest => do
    let (tail, entries) ← ranges n rest
    return (⟨first, first, last, first⟩ :: tail, entries)
  | _, _ => .error "truncated archive"

private def entries : List Nat → Except String (List PEntry)
  | [] => .ok []
  | first :: deadline :: state :: rest => do
    unless state ≤ 2 do throw "invalid vote state"
    let vote := if state = 0 then none else some 0
    let settled := if state = 2 then some Outcome.abort else none
    return ⟨first, first, 0, deadline, 1, vote, settled⟩ :: (← entries rest)
  | _ => .error "truncated vote"

private def replay (line : String) : Except String String := do
  let words ← (line.trimAscii.toString.splitOn " ").mapM fun word =>
    word.toNat?.elim (.error "invalid height") .ok
  let start :: tip :: count :: rest := words | throw "missing live heights"
  let (archive, votes) ← ranges count rest
  let prepared ← entries votes
  let tracker : Tracker := ⟨0, true, ⟨start, start, tip, start⟩, none⟩
  let p : Participant := ⟨0, 0, tracker, tip, prepared, [], archive, ⟨0⟩, []⟩
  let covered := Amx.DecisionCoverage.validate p
  let retained := Amx.DecisionContext.cachedFilter prepared archive
  return String.intercalate " " (toString covered :: retained.map (fun e => toString e.first))

def main : IO Unit := do
  let stdin ← IO.getStdin
  repeat
    let line ← stdin.getLine
    if line.isEmpty then break
    IO.println (← IO.ofExcept (replay line))
