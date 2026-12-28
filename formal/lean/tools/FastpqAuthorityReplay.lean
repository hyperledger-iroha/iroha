import FastpqAccountSlice
import FastpqWitnessCharge
import Fastpq.Security.PayloadWire

/-! The whole-transaction row compares the account and key extracted from
the shared versioned payment. The child rows compare the exact-length
decisions and cumulative counters, including on refusal. -/
namespace Fastpq.Security.AuthorityReplay
open FieldDebit
open NoritoProof (Bytes)

private def meter (limit : Nat) : Runtime.Meter :=
  ⟨0,limit.toUInt64,by rw [UInt64.le_iff_toNat_le]; exact Nat.zero_le _⟩

private def display (xs : Bytes) :=
  String.intercalate "," (xs.map fun x => toString x.toNat)

private def run (kind : String) (raw : Bytes) (s : Tls) : Option Bytes × Tls :=
  if kind == "A" then
    let v := AccountSlice.readAt 0 s raw
    (v.1.bind (fun (a,n) => if n = raw.length then some a.toList else none),v.2)
  else WitnessCharge.readAt 0 s (fun _ => true) (WitnessCharge.depthOK (fun _ => 0)) raw

private def row (line : String) : IO Unit := do
  let label::kind::xs := line.splitOn " " | throw (IO.userError "missing reader label")
  let some (seq::field::elements::bytes::depth::wire) := xs.mapM String.toNat?
    | throw (IO.userError s!"invalid budget in {label}")
  unless [seq,field,elements,bytes,depth].all (· < 2^64) && wire.all (· < 256) do
    throw (IO.userError s!"out-of-range input in {label}")
  let raw := wire.map Nat.toUInt8
  if kind == "T" then
    let some e := SignedWire.decode raw | throw (IO.userError "invalid payment envelope")
    let some p := PayloadWire.decode e.payload | throw (IO.userError "invalid payment payload")
    IO.println s!"{label} T - - {display (p.authority.toList ++ e.key)}"
    return
  unless kind == "A" || kind == "W" do throw (IO.userError s!"unknown reader {kind}")
  let owner : Runtime.Cell := ⟨seq,field,depth,meter elements,meter bytes⟩
  let s : Tls := ⟨⟨⟨[[0],[0]],0⟩,fun _ => owner⟩,0,some ⟨0,raw.length,0,some 2⟩,some 2⟩
  let (value,out) := run kind raw s
  unless out.thread.scope.depth == 0 && out.selected == s.selected do
    throw (IO.userError s!"unrestored guard in {label}")
  let after := out.thread.store 0
  let encoded := (value.map display).getD "-"
  IO.println s!"{label} {kind} {after.elements.used} {after.bytes.used} {encoded}"

def replay (file : System.FilePath) : IO Unit := do
  for line in (← IO.FS.lines file) do row line
end Fastpq.Security.AuthorityReplay

def main (args : List String) : IO Unit := do
  let [file] := args | throw (IO.userError "expected the authority vector file")
  Fastpq.Security.AuthorityReplay.replay file
