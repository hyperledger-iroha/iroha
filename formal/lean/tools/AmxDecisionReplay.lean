import Amx.DecisionContext
import Amx.DecisionCoverage
import Amx.Settlement

/-! Replay authenticated height ranges and prepared vote states. The output
contains the coverage verdict and the first height of every retained epoch.
Slot cases compare Prepare and hold at the same authenticated watermark.
Resident cases compare the exact remaining vote and escrow identities. -/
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

private def residentEntries (tx : Nat) : List Nat → Except String (List PEntry)
  | [] => .ok []
  | deadline :: state :: rest => do
    unless state ≤ 3 do throw "invalid escrow state"
    let vote := if state = 0 then none else some tx
    let settled := if state = 2 then some Outcome.abort else
      if state = 3 then some Outcome.commit else none
    return ⟨tx, deadline - 1, 0, deadline, 1, vote, settled⟩ :: (← residentEntries (tx+1) rest)
  | _ => .error "truncated escrow"

private def escrowId (s : Escrow) : String :=
  let state := match s.settled with
    | none => 1
    | some .abort => 2
    | some .commit => 3
  toString s.tx ++ "/" ++ toString state

/-- Assign an identity to each original vote and an escrow to each Yes. Both
height inputs are authenticated. The amount stands for the leg effect in this fixture. -/
private def residence (prior incoming : Nat) (inputs : List Nat) : Except String String := do
  let prepared ← residentEntries 1 inputs
  let tracker : Tracker := ⟨0, true, ⟨0, 0, max prior incoming, 0⟩, none⟩
  let escrows := prepared.filterMap fun e => e.vote.map fun effect =>
    let leg : TransferLeg := ⟨⟨⟨1⟩, ⟨3⟩, .dataspace ⟨1⟩⟩, ⟨2⟩, none, effect⟩
    Escrow.mk e.tx effect leg ⟨99⟩ e.settled
  let p : Participant := ⟨1, 0, tracker, prior, prepared, [], [], ⟨99⟩, escrows⟩
  let next := p.observe incoming
  let kept := Amx.Resident.rows next
  unless Amx.Resident.validate TransferLeg.amount next kept do
    throw "projected escrows disagree with the surviving Yes votes"
  let votes := next.prepared.map fun e => toString e.tx
  return String.intercalate " " (["prepared"] ++ votes ++ ["escrows"] ++ kept.map escrowId)

/-- Use the original admission guards on an otherwise protected table. -/
private def slots (n prior incoming deadline atHeight state : Nat) : String :=
  let tracker : Tracker := ⟨0, true, ⟨0, 0, prior, 0⟩, none⟩
  let prepared := (List.range n).map fun i =>
    let vote := if i = 0 && state = 0 then none else some 0
    let settled := if i = 0 && state = 2 then some Outcome.abort else none
    PEntry.mk i (deadline - 1) 0 deadline 1 vote settled
  let held := (List.range n).map fun i => Held.mk i .abort (if i = 0 then atHeight else prior)
  let p : Participant := ⟨0, 0, tracker, prior, prepared, held, [], ⟨0⟩, []⟩
  toString (prepareSpace p incoming) ++ " " ++ toString (holdSpace p incoming)

/-- Compare classification after certification, with the boundary predicate
supplied as an input. Zero encodes an absent boundary. -/
private def handoff (epoch height identity valid : Nat) : String :=
  let context := fun (n id : Nat) => Epoch.mk n (10 * n + 1) (10 * (n + 1)) id
  let t : Tracker := ⟨0, true, context 1 2, some (context 0 1)⟩
  let p : Participant := ⟨0, 0, t, 10, [], [], [], ⟨0⟩, []⟩
  let c : Crypto := ⟨fun _ => 0, fun _ _ _ _ => true, fun _ _ => false,
                    fun _ => true, fun _ _ => valid == 1⟩
  let next := if identity = 0 then none else some (context (epoch + 1) identity)
  match Amx.DecisionContext.participantHandoff c p ⟨0, epoch, height, 0, next⟩ with
  | none => "reject"
  | some q => if q.tracker = t then "stale" else "advance " ++ toString q.tracker.current.id

private def replay (line : String) : Except String String := do
  let tokens := line.trimAscii.toString.splitOn " "
  let capacity := tokens.head? == some "slots"
  let boundary := tokens.head? == some "handoff"
  let resident := tokens.head? == some "resident"
  let words ← (if capacity || boundary || resident then tokens.drop 1 else tokens).mapM fun word =>
    word.toNat?.elim (.error "invalid height") .ok
  if resident then
    let prior :: incoming :: inputs := words | throw "missing escrow heights"
    return ← residence prior incoming inputs
  if boundary then
    let [epoch, height, identity, valid] := words | throw "invalid handoff case"
    return handoff epoch height identity valid
  if capacity then
    let [n, prior, incoming, deadline, atHeight, state] := words | throw "invalid slots case"
    return slots n prior incoming deadline atHeight state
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
