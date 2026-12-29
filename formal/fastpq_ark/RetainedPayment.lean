import CheckedPayment
import FastpqHeapReceipt
import FastpqStrictFieldPoint

/-! Specialize the signed-payment theorem to the retained-vector
constructor, one ownership table and the five-limb key check. -/
namespace Fastpq.Security.RetainedPayment
open CheckedPayment (Input)
open Verified (profile)
open HeapPlan (Address)
open ReportDrop (Owners)
open DecodedReturn (Grants)
open StatementVerifier (Program)
open ConcreteAir (Sheet)
noncomputable section
set_option maxHeartbeats 2000000
set_option maxRecDepth 16384

variable (p : NoritoProof.Bytes) (h : Program) (a : Input) (addr : Address) (owner : Owners)

def input (g : Grants) : Input :=
  {a with frame := HeapReceipt.frame p (Machine.project a.item) a.frame addr g}

def ready :=
  HeapReceipt.Ready p (Machine.project a.item) a.frame addr owner

def execute (calls : Oracle.Table) := do
  let d ← PaymentInput.admit a.ctx a.signed a.item.1.source
  let z ← HeapReceipt.run p (Machine.project a.item) a.frame addr owner profile h calls
  return (d,z)

theorem projected {calls d g t} (start : ready p a addr owner)
    (pass : execute p h a addr owner calls = some (d,g,t)) :
    PaymentDecision.Valid (input p a addr g).frame ∧
    CheckedPayment.execute p h (input p a addr g) calls = some (d,t) ∧
    HeapReceipt.run p (Machine.project a.item) a.frame addr owner profile h calls = some (g,t) := by
  obtain ⟨e,admit,tail⟩ := Option.bind_eq_some_iff.mp pass
  obtain ⟨z,receipt,fin⟩ := Option.bind_eq_some_iff.mp tail
  have eq : (e,z) = (d,g,t) := Option.some.inj fin
  obtain ⟨rfl,rfl⟩ := Prod.mk.inj eq
  obtain ⟨valid,ok,_⟩ := HeapReceipt.returned _ _ _ _ _ _ _ _ start receipt
  exact ⟨valid,Option.bind_eq_some_iff.mpr ⟨e,admit,Option.bind_eq_some_iff.mpr
    ⟨_,ok,rfl⟩⟩,receipt⟩

/-- Every satisfying witness for the submitted statement refers to this
signed transaction. Its decoded authority key passes the limb program. -/
theorem authorized (sheet : Sheet) {calls d g t cols} (start : ready p a addr owner)
    (pass : execute p h a addr owner calls = some (d,g,t))
    (w : LedgerRows.Witness profile h.code sheet a.item.1.source.fixed.statement cols) :
    (∃ e, SignedWire.decode a.signed = some e ∧ StrictField.strict64 e.key = true ∧
      SignatureInput.verifyEd e.key (HashWriter.new PaymentDigest.payment e.payload) e.signature = true) ∧
    BlockReader.Corresponds a.ctx.origin a.ctx.text a.signed d a.ctx.request profile h.code
      sheet a.item.1.source cols := by
  obtain ⟨valid,ok,_⟩ := projected p h a addr owner start pass
  obtain ⟨auth,bound⟩ := CheckedPayment.witness p h sheet valid ok w
  obtain ⟨e,decoded,_,_,_,_,sig,_⟩ := auth
  have verified := SignatureInput.verify_iff.mpr sig
  exact ⟨⟨e,decoded,StrictField.verified verified,verified⟩,bound⟩

/-- The same successful payment supplies all the release requests,
their backing capacities and the work counts observed by the caller. -/
theorem storage {calls d g t} (start : ready p a addr owner)
    (pass : execute p h a addr owner calls = some (d,g,t)) :
    let u := Machine.project a.item
    let c := (input p a addr g).frame
    ∃ proof m z b n, NoritoScope.decode u.env (Implementation.wire p u) = some proof ∧
      u.bytes = NoritoProof.encode proof ∧ proof.rowRoot = t.1 ∧
      PaymentDecision.after c t = some m ∧ SingleHeap.derive owner m = some g ∧
      DecodedReturn.trace g m = some z ∧ z.requests = HeapBridge.dst addr proof ∧
      z.requests.length = 39 ∧ (DecodedHeap.released z.requests).Nodup ∧
      ((z.requests.take 20).map (fun q =>
        Runtime.Vec.capacity q.header.length 16 * 16 + q.bytes)).sum ≤ 664664 ∧
      (∀ q ∈ z.requests, ∀ i, q.header.pointer ≤ i → i < q.header.pointer+q.bytes →
        z.finalState.2 i = none) ∧
      (∀ x, DecodeObject.testPC c.context.r x (HeapEntry.inputs a.frame.memory addr proof) =
        DecodeObject.expectedPC (DecodeObject.site c.context.r x).code) ∧
      ObserverFields.Observed c.context c.observer (DecodedReturn.drops g)
        z.localExit.2 b n t.1 t.2 := by
  obtain ⟨_,_,receipt⟩ := projected p h a addr owner start pass
  obtain ⟨valid,ok,_⟩ := HeapReceipt.returned _ _ _ _ _ _ _ _ start receipt
  obtain ⟨proof,m,z,wire,bytes,root,written,derived,trace,same,count,nd,cost,gone,branches,_⟩ :=
    HeapReceipt.retained _ _ _ _ _ _ _ _ start receipt
  obtain ⟨m',z',b,n,written',trace',obs⟩ := ObservedPayment.observed _ _ _ _ _ _ valid ok
  have eq : m' = m := Option.some.inj (written'.symm.trans written)
  subst m'
  have eq' : z' = z := Option.some.inj (trace'.symm.trans trace)
  subst z'
  exact ⟨proof,m,z,b,n,wire,bytes,root,written,derived,trace,same,count,nd,cost,gone,branches,obs⟩

end
end Fastpq.Security.RetainedPayment

#check Fastpq.Security.RetainedPayment.projected
#print axioms Fastpq.Security.RetainedPayment.projected
#check Fastpq.Security.RetainedPayment.authorized
#print axioms Fastpq.Security.RetainedPayment.authorized
#check Fastpq.Security.RetainedPayment.storage
#print axioms Fastpq.Security.RetainedPayment.storage
