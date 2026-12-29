import FastpqComputedPayment

/-! Chronological reservations for a complete compact signed transfer.
The schedule starts after the version byte. It reconstructs both layers
of framing and inserts the three compound traces at the corresponding
child calls. Only successful reads pay this complete bill. -/
-- Rust: crates/iroha_data_model/src/transaction/signed.rs::impl<'a> norito::core::DecodeFromSlice<'a> for model::SignedTransaction {
-- Rust: crates/iroha_data_model/src/transaction/signed.rs::impl<'a> norito::core::DecodeFromSlice<'a> for model::TransactionPayload {
namespace Fastpq.Security.PaymentSchedule
open NoritoProof (Bytes)
open CompoundDebit (Debit total)
open ComputedPayment (attempts asBill)
open RecordDebit (Bill)
set_option maxHeartbeats 1300000
set_option maxRecDepth 12288

private def body (xs : Bytes) : Debit := (.bytes,xs.length)

def schedule (bs : Bytes) : Option (List Debit) := do
  let [sig,p,multi,key] ← CompactFields.read 4 bs | none
  let [net,auth,time,inst,ttl,nonce,fee,md,att] ← CompactFields.read 9 p | none
  return [body sig,(.elements,64),(.bytes,64),body p,body net,body auth,
      (.elements,50),(.bytes,50),body time,body inst] ++ attempts .instruction inst ++
    [body ttl,body nonce,body fee] ++ attempts .fee fee ++
    [body md] ++ attempts .metadata md ++
    [body att,body multi,body key,(.elements,32),(.bytes,32),(.bytes,32)]

private theorem total_append (xs ys : List Debit) :
    total (xs ++ ys) = CompoundDebit.add (total xs) (total ys) := by
  induction xs with
  | nil => simp [total,CompoundDebit.add]
  | cons d ds ih =>
    rw [List.cons_append,total,ih,total]
    simp only [CompoundDebit.add,Nat.add_assoc]

private theorem outer {raw : Bytes} {e : SignedWire.Envelope}
    (wire : SignedWire.decode raw = some e) :
    CompactFields.read 4 (raw.drop 1) = some (SignedFields.bodies e) := by
  obtain ⟨good,rfl⟩ := SignedWire.decode_iff.mp wire
  rw [SignedFields.framing good]
  refine CompactFields.read_iff.mpr ⟨rfl,?_,rfl⟩
  intro b hb
  simp only [SignedFields.bodies,List.mem_cons,List.not_mem_nil,or_false] at hb
  rcases hb with rfl|rfl|rfl|rfl
  · rw [(SignedFields.geometry good.1).2]; decide
  · exact good.2.1
  · decide
  · rw [SignedFields.key_size good.2.2]; decide

theorem exact_cost {raw : Bytes} {e : SignedWire.Envelope} {x : PayloadWire.Fields}
    (wire : SignedWire.decode raw = some e) (typed : PayloadWire.parse e.payload = some x) :
    ∃ ds, schedule (raw.drop 1) = some ds ∧
      asBill (total ds) = ComputedPayment.cost e.payload x := by
  have good := (SignedWire.decode_iff.mp wire).1
  have payload := (PayloadWire.fields typed good.2.1).1
  have inst := (PayloadWire.parse_iff.mp typed).2.1.2.2.1
  have fees := ComputedPayment.fees typed good.2.1
  have metadata := MetadataDebit.payload typed good.2.1
  have add (a b : Bill) : a + b = ⟨a.elems+b.elems,a.bytes+b.bytes⟩ := rfl
  simp only [schedule,outer wire,SignedFields.bodies,payload,PayloadWire.parts,
    bind,Option.bind_some]
  refine ⟨_,rfl,?_⟩
  simp only [total_append,total,body,CompoundDebit.add,CompoundDebit.cost,attempts,
    InstructionDebit.charges inst,FeeDebit.charge fees,MetadataDebit.total_typed metadata,
    (SignedFields.geometry good.1).2,SignedFields.key_size good.2.2,ComputedPayment.cost,
    asBill,add,Bill.mk.injEq,PaymentBill.widths,PayloadWire.parts,List.map_cons,List.map_nil,
    List.sum_cons,List.sum_nil,List.length_cons,List.length_nil]
  constructor <;> omega

theorem bound {i ptr s c raw d} (h : PaymentEvidence.Bound i ptr s c raw d) :
    ∃ x ds, PayloadWire.parse d.tx.payloadBytes = some x ∧
      PayloadWire.project x = d.tx.payload ∧ schedule (raw.drop 1) = some ds ∧
      asBill (total ds) = ComputedPayment.cost d.tx.payloadBytes x := by
  obtain ⟨_,x,_,_,parse,project,pay,_⟩ := h.trace
  obtain ⟨e,wire,bytes,_⟩ := h.authenticated.signed
  rw [pay] at parse
  have typed : PayloadWire.parse e.payload = some x := by rw [← bytes,parse]
  obtain ⟨ds,scheduled,cost⟩ := exact_cost wire typed
  rw [← bytes] at cost
  exact ⟨x,ds,parse,project,scheduled,cost⟩

/-- The same schedule accounts for the residual snapshot of the charged
parser on a bound transaction. Only the compact bytes enter the schedule. -/
theorem balances {cfg ptr s c raw d}
    (ok : ChargedSelection.Readable (PaymentChildren.decoder (ComputedPayment.budget cfg) ptr s) raw)
    (h : PaymentEvidence.Bound (PaymentBill.budget (ComputedPayment.plan cfg)) ptr s c raw d) :
    ∃ x ds, PayloadWire.parse d.tx.payloadBytes = some x ∧
      PayloadWire.project x = d.tx.payload ∧ schedule (raw.drop 1) = some ds ∧
      asBill (total ds) = ComputedPayment.cost d.tx.payloadBytes x ∧
      ComputedPayment.balances cfg ptr s raw =
        (SignatureCharge.balances s).map (RecordDebit.applyBill (asBill (total ds))) := by
  obtain ⟨x,ds,typed,project,trace,cost⟩ := bound h
  obtain ⟨y,typed',_,paid⟩ := ComputedPayment.charge ok h
  cases Option.some.inj (typed.symm.trans typed')
  exact ⟨x,ds,typed,project,trace,cost,by rw [cost,paid]⟩

end Fastpq.Security.PaymentSchedule
