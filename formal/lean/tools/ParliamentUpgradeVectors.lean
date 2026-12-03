import Lean
import ParliamentUpgrade.ParliamentBallot
import ParliamentUpgrade.ReceiptCustody
import ParliamentUpgrade.Upgrade

/-! Finite executions of the Lean decisions for replay on the Rust data model. -/

open Lean ParliamentUpgrade ParliamentUpgrade.Parliament
open Iroha.Isi.Runtime.ChangeSets

private def ballot (body : Body) (emergency : Bool) (t : Tally) : Json :=
  let label := match body with
    | .publicBody => "public"
    | .policy => "policy"
    | .confirmation => "confirmation"
  let decision := (decideBallot body emergency t).map fun (outcome, narrow) =>
    let result := match outcome with
      | .approved => "approved"
      | .rejected => "rejected"
      | .noQuorum => "no_quorum"
    Json.mkObj [("outcome", toJson result), ("narrow", toJson narrow)]
  Json.mkObj [("body", toJson label), ("emergency", toJson emergency), ("seats", toJson t.seats),
    ("aye", toJson t.aye), ("nay", toJson t.nay), ("abstain", toJson t.abstain),
    ("decision", toJson decision)]

private def ballots : List Json :=
  let tallies : List Tally := [
    ⟨2, 2, 0, 0⟩, ⟨3, 2, 0, 0⟩, ⟨3, 2, 0, 1⟩, ⟨4, 1, 1, 1⟩, ⟨4, 2, 1, 0⟩, ⟨4, 3, 0, 0⟩,
    ⟨6, 4, 1, 2⟩, ⟨6, 0, 0, 6⟩, ⟨40, 21, 19, 0⟩, ⟨41, 21, 20, 0⟩,
    ⟨1000, 666, 0, 0⟩, ⟨1000, 666, 0, 1⟩, ⟨1000, 667, 0, 0⟩,
    ⟨1001, 1001, 0, 0⟩, ⟨65535, 0, 0, 0⟩, ⟨1000, 2^32-1, 2^32-1, 2^32-1⟩]
  [Body.policy, .confirmation, .publicBody].flatMap fun b =>
    [false, true].flatMap fun e => tallies.map (ballot b e)

/-- Symbolic identities for the finite committee *sets* used here. Rust hashes the keys. -/
private def digest (members : List Nat) : Nat :=
  members.eraseDups.foldl (fun value id => value + 2^id) 0

private structure Witness where
  validator : Nat
  signer : Nat
  boundMembers : List Nat
  change : Nat := 7
  validFrom : Nat := 100
  validUntil : Nat := 110

private def Witness.model (w : Witness) : Attestation :=
  ⟨1, .universal, w.change, 2, 3, digest w.boundMembers, w.validFrom, w.validUntil,
    w.validator, w.signer⟩

private def Witness.json (w : Witness) : Json :=
  Json.mkObj [("validator", toJson w.validator), ("signer", toJson w.signer),
    ("bound_members", toJson w.boundMembers), ("change", toJson w.change),
    ("valid_from", toJson w.validFrom), ("valid_until", toJson w.validUntil)]

private def support (members : List Nat) (height : Nat) (witnesses : List Witness) : Json :=
  let result := Upgrade.committeeSupports (fun a => a.validator == a.rest)
    (some (digest members)) members (witnesses.map Witness.model) 7 height
  Json.mkObj [("members", toJson members), ("height", toJson height),
    ("witnesses", toJson (witnesses.map Witness.json)), ("supported", toJson result)]

private def supportCases : List Json :=
  let members := [1, 2, 3, 4]
  let witness := fun member : Nat =>
    ({validator := member, signer := member, boundMembers := members} : Witness)
  let firstThree := [1, 2, 3].map witness
  let last := witness 4
  let complete := firstThree ++ [last]
  [support members 99 complete, support members 100 complete, support members 109 complete,
   support members 110 complete, support members 105 firstThree,
   support members 105 (firstThree ++ [witness 3, witness 5]),
   support members 105 (firstThree ++ [{last with signer := 5}]),
   support members 105 (firstThree ++ [{last with boundMembers := [1, 2, 3, 5]}]),
   support members 105 (firstThree ++ [{last with change := 8}]),
   support members 105 (firstThree ++ [{last with validFrom := 106}]),
   support members 105 (firstThree ++ [{last with validUntil := 105}]),
   support members 105 (firstThree ++ [{last with signer := 5}, last]),
   support members.reverse 105 complete, support [1, 2, 3, 5] 105 complete]

private def notice (proposed approved delay cushion now : Nat) : Json :=
  let change : ChangeSet := ⟨7, 1, .universal, 100, 2, 3, false, [], []⟩
  let record : Record := ⟨change, .scheduled, proposed, 1, approved, ⟨0, delay, cushion⟩, []⟩
  Json.mkObj [("proposed", toJson proposed), ("approved", toJson approved), ("delay", toJson delay),
    ("cushion", toJson cushion), ("now", toJson now),
    ("elapsed", toJson (Upgrade.noticeElapsed record now))]

private def notices : List Json :=
  let max := 2^64-1
  [notice 10 20 20 5 25, notice 10 20 20 5 30, notice 10 20 5 10 29, notice 10 20 5 10 30,
   notice 0 0 0 0 0, notice (max-1) max 2 0 (max-1), notice (max-1) max 2 0 max,
   notice 0 (max-1) 0 max (max-1), notice 0 (max-1) 0 max max]

private def positioned (attempt position : Nat) (verdict : Enactment.Verdict := .enacted)
    (height : Nat := 19) (time : Nat := 300000) : Enactment.Receipt :=
  ⟨attempt, ⟨height, position, time⟩, verdict⟩

private structure ReceiptTrace where
  name : String
  height : Nat
  time : Nat
  inputs : List Enactment.Receipt

private def receiptTraces : List ReceiptTrace :=
  [⟨"interleaved refusals and capacity", 19, 300000,
     [positioned 1 2, positioned 2 3 .enacted 18, positioned 2 3 .enacted 19 300001,
      positioned 2 2, positioned 2 1, positioned 1 3 .superseded, positioned 2 3 .failed,
      positioned 3 4 .superseded, positioned 1 5] ++
     (List.range 14).map (fun i => positioned (i + 4) (i + 5)) ++ [positioned 18 (2^32-1)]⟩,
   ⟨"zero block height", 0, 300000, [positioned 1 0 .enacted 0]⟩,
   ⟨"position boundaries", 19, 300000,
     [positioned 1 0, positioned 2 (2^32-1), positioned 3 (2^32-1)]⟩]

private def receiptSteps (b : ReceiptCustody.Block) (held : List Enactment.Receipt) :
    List Enactment.Receipt → List Json
  | [] => []
  | r :: rest =>
    let accepted := ReceiptCustody.admits b held r
    let next := if accepted then r :: held else held
    let status := match r.verdict with
      | .enacted => "enacted"
      | .superseded => "superseded"
      | .failed => "failed"
    let row := Json.mkObj [("attempt", toJson r.attempt), ("height", toJson r.atPass.height),
      ("position", toJson r.atPass.position), ("time", toJson r.atPass.time), ("status", toJson status),
      ("accepted", toJson accepted), ("held", toJson (next.reverse.map (·.attempt)))]
    row :: receiptSteps b next rest

private def ReceiptTrace.json (t : ReceiptTrace) : Json :=
  -- Admission only compares frame length with 1024. Rust measures each original receipt
  -- and checks that upper bound. Allocation succeeds in these finite runs.
  let block : ReceiptCustody.Block := ⟨t.height, t.time, fun _ => some 1024, fun _ => true⟩
  Json.mkObj [("name", toJson t.name), ("height", toJson t.height), ("time", toJson t.time),
    ("steps", toJson (receiptSteps block [] t.inputs))]

private def jsonRows (name : String) (rows : List Json) : String :=
  s!"  \"{name}\": [\n    " ++ String.intercalate ",\n    " (rows.map Json.compress) ++ "\n  ]"

private def vectors : String :=
  "{\n" ++ String.intercalate ",\n" [jsonRows "ballots" ballots, jsonRows "support" supportCases,
    jsonRows "notices" notices, jsonRows "receipt_traces" (receiptTraces.map ReceiptTrace.json)] ++ "\n}\n"

def main (args : List String) : IO Unit := do
  let path := "vectors/parliament_upgrade.json"
  match args with
  | ["--write"] => IO.FS.writeFile path vectors
  | ["--check"] =>
    unless (← IO.FS.readFile path) == vectors do
      throw (IO.userError s!"stale {path}; review the model and regenerate with --write")
    let steps := (receiptTraces.map fun t => t.inputs.length).sum
    IO.println s!"{ballots.length} ballot, {supportCases.length} committee, {notices.length} notice and {steps} receipt decisions match Lean."
  | _ => throw (IO.userError "expected --check or --write")
