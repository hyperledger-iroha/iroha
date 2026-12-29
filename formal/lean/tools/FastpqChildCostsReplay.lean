import FastpqPaymentSchedule

/-! The input carries only bytes and limits. Print committed counters at
every return and an ordered schedule for the unrestricted cases. Compare
the latter with direct observations of Norito's reservation functions. -/
namespace Fastpq.Security.ChildCostsReplay
open TransactionFields
open PaymentChildren
open NoritoProof (Bytes)
open CompoundDebit (Debit)
open ComputedPayment (attempts budget)
open FieldDebit (Tls)

private def meter (limit : Nat) : Runtime.Meter :=
  ⟨0,limit.toUInt64,by rw [UInt64.le_iff_toNat_le]; exact Nat.zero_le _⟩

private def event : Debit → String
  | (.elements,n) => " E" ++ toString n
  | (.bytes,n) => " B" ++ toString n

private def row (previous : Bytes) (line : String) : IO Bytes := do
  let [name,k,q,f,e,b,d,input] := line.splitOn " " | throw (IO.userError "invalid child row")
  let some [seq,field,elements,bytes,depth] := [q,f,e,b,d].mapM String.toNat?
    | throw (IO.userError s!"invalid limits in {name}")
  unless [seq,field,elements,bytes,depth].all (· < 2^64) do
    throw (IO.userError s!"limit overflow in {name}")
  let bs ← if input == "-" then pure previous else do
    let some xs := (input.splitOn ",").mapM String.toNat?
      | throw (IO.userError s!"invalid input in {name}")
    unless xs.all (· < 256) do throw (IO.userError s!"byte overflow in {name}")
    pure (xs.map Nat.toUInt8)
  if bs.isEmpty then throw (IO.userError "empty input")
  let owner : Runtime.Cell := ⟨seq,field,depth,meter elements,meter bytes⟩
  let s : Tls := ⟨⟨⟨[[0],[0]],0⟩,fun _ => owner⟩,0,none,some 2⟩
  let i := budget ⟨fun _ => 0,fun _ => true⟩
  let (ok,out,trace) ← if k == "T" then do
      let c := signed current (PaymentWalk.ops i) 1 bs s
      pure (c.failed.isNone,c.tls,fun _ : Unit => PaymentSchedule.schedule bs)
    else do
      let (role,kind) ← match k with
        | "I" => pure (Role.instructions,Compound.instruction)
        | "F" => pure (Role.fee,Compound.fee)
        | "M" => pure (Role.metadata,Compound.metadata)
        | _ => throw (IO.userError s!"unknown reader {k}")
      let r := child i role 0 bs s
      pure (r.1 == some bs.length,r.2,fun _ : Unit => some (attempts kind bs))
  unless out.thread.scope.depth == 0 && out.selected == s.selected do
    throw (IO.userError s!"unrestored guard in {name}")
  let after := out.thread.store 0
  let extra ← if name.endsWith "-trace" then do
      let some ops := trace () | throw (IO.userError s!"bad framing in {name}")
      let charge := CompoundDebit.total ops
      unless ok && charge.elements == after.elements.used.toNat &&
          charge.bytes == after.bytes.used.toNat do
        throw (IO.userError s!"inconsistent schedule in {name}")
      pure (String.join (ops.map event))
    else pure ""
  IO.println s!"{name} {if ok then 1 else 0} {after.elements.used} {after.bytes.used}{extra}"
  return bs

def replay : IO Unit := do
  let some dir ← IO.getEnv "FASTPQ_CHILD_COSTS"
    | throw (IO.userError "set FASTPQ_CHILD_COSTS to the directory containing child-input.txt")
  let lines ← IO.FS.lines (System.FilePath.mk dir / "child-input.txt")
  if lines.isEmpty then throw (IO.userError "no child costs")
  let mut previous := []
  for line in lines do previous ← row previous line

end Fastpq.Security.ChildCostsReplay

#eval Fastpq.Security.ChildCostsReplay.replay
