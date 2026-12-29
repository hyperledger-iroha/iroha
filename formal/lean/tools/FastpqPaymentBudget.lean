import FastpqCompoundDebit

/-! Replay one compact signed transfer with independent Rust measurements
for the instruction, fee and metadata readers. Each measurement includes the
remaining limits on entry and the deltas actually committed before return,
including on refusal. The complete Rust decoder's output stays outside Lean.
CompoundDebit.singleton_exact justifies replaying the committed deltas
for this fixed owner, including partial charges on refusal. -/
namespace Fastpq.Security.PaymentBudget
open FieldDebit (Tls)
open TransactionFields
open NoritoProof (Bytes)

private def meter (limit : Nat) : Runtime.Meter :=
  ⟨0,limit.toUInt64,by rw [UInt64.le_iff_toNat_le]; exact Nat.zero_le _⟩

private structure Probe where
  body : Bytes
  elementsLeft : Nat
  bytesLeft : Nat
  ok : Bool
  elementsUsed : Nat
  bytesUsed : Nat

private def probe (body : Bytes) (xs : List Nat) : IO Probe := do
  let [e,b,ok,u,p] := xs | throw (IO.userError "missing compound probe")
  unless ok ≤ 1 && u ≤ e && p ≤ b do throw (IO.userError "invalid compound charge")
  return ⟨body,e,b,ok == 1,u,p⟩

/-- A mismatched probe is a test error. Tag it with an out-of-range depth
so the caller rejects the row even if both decoders would otherwise refuse. -/
private def applyProbe (r : Probe) (body : Bytes) (s : Tls) : Bool × Runtime.Store :=
  let cell := s.thread.store 0
  if s.active.ids == [0] && r.body == body && cell.elements.free == r.elementsLeft &&
      cell.bytes.free == r.bytesLeft then
    CompoundDebit.effect r.ok ⟨r.elementsUsed,r.bytesUsed⟩ s
  else (false,fun _ => { cell with depth := 2^64 })

private def row (raw instruction fee metadata : Bytes) (expected : SignedWire.Envelope)
    (line : String) : IO Unit := do
  let name::ns := line.splitOn " " | throw (IO.userError "missing case name")
  let some (seq::field::elements::bytes::depth::rest) := ns.mapM String.toNat?
    | throw (IO.userError s!"malformed row {name}")
  unless [seq,field,elements,bytes,depth].all (· < 2^64) do
    throw (IO.userError s!"out-of-range input in {name}")
  let a ← probe instruction (rest.take 5)
  let b ← probe fee ((rest.drop 5).take 5)
  let c ← probe metadata (rest.drop 10)
  let budget : PaymentChildren.Budget := {
    bases := fun _ => 0
    grant := fun n => n == 64 || n == 32
    effects := fun k _ => applyProbe (match k with
      | .instruction => a
      | .fee => b
      | .metadata => c)
  }
  let i := PaymentChildren.inputs budget
  let owner : Runtime.Cell := ⟨seq,field,depth,meter elements,meter bytes⟩
  let s : Tls := ⟨⟨⟨[[0],[0]],0⟩,fun _ => owner⟩,0,none,some 2⟩
  let cursor := signed current (ChargedPayment.services i) 1 (raw.drop 1) s
  let after := cursor.tls.thread.store 0
  unless after.depth == depth do throw (IO.userError s!"wrong child entry in {name}")
  unless cursor.tls.thread.scope.depth == 0 && cursor.tls.selected == s.selected do
    throw (IO.userError s!"unrestored guard in {name}")
  let got := ChargedPayment.parse i 0 s raw
  let ok := cursor.failed.isNone
  unless got == (if ok then some expected else none) do
    throw (IO.userError s!"parse and field decoder disagree in {name}")
  IO.println s!"{name} {if ok then 1 else 0} {after.elements.used} {after.bytes.used}"

def replay : IO Unit := do
  let some dir ← IO.getEnv "FASTPQ_PAYMENT_BUDGET"
    | throw (IO.userError "set FASTPQ_PAYMENT_BUDGET to the transfer and probe directory")
  let folder := System.FilePath.mk dir
  let raw := (← IO.FS.readBinFile (folder / "tx.bin")).data.toList
  unless raw.length == 607 do throw (IO.userError "expected the 607-byte fixture")
  let some e := SignedWire.decode raw | throw (IO.userError "invalid signed transfer")
  let some [_,_,_,instruction,_,_,fee,metadata,_] := CompactFields.read 9 e.payload
    | throw (IO.userError "invalid transfer fields")
  let lines ← IO.FS.lines (folder / "budget.txt")
  if lines.isEmpty then throw (IO.userError "no payment budget cases")
  for line in lines do row raw instruction fee metadata e line

end Fastpq.Security.PaymentBudget

#eval Fastpq.Security.PaymentBudget.replay
