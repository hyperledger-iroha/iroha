import RetainedPayment
import FastpqConstructed
import FastpqFiatPoint

/-! Start with the signed bytes and verifier submission. A successful
decision determines the proof records, frame, release permissions and
observed report. The model constructs addresses for a serial normal
return. It does not prescribe addresses to Rust's global allocator. -/
namespace Fastpq.Security.ConstructedPayment
open CheckedPayment (Input)
open Verified (profile)
open LocalLayout (blocks address)
open LocalReceipt (frame owner views)
open StatementVerifier (Program)
open ConcreteAir (Sheet)
noncomputable section
set_option maxHeartbeats 2600000
set_option maxRecDepth 16384

variable (p : NoritoProof.Bytes) (h : Program) (a : Input)

def prepared : Input :=
  {a with frame := frame p (Machine.project a.item) (Constructed.caller a.frame) blocks}

def report (calls : Oracle.Table) :=
  let u := Machine.project a.item
  (Implementation.decision profile p h u calls).map (Codegen.result profile p h u calls)

def execute (calls : Oracle.Table) := do
  let d ← FiatPoint.admit a.ctx a.signed a.item.1.source
  let t ← report p h a calls
  return (d,t)

theorem exact_result (calls : Oracle.Table) :
    execute p h a calls = (PaymentInput.admit a.ctx a.signed a.item.1.source).bind
      (fun d => (report p h a calls).map (fun t => (d,t))) := by
  rw [execute,FiatPoint.admit_eq]
  cases PaymentInput.admit a.ctx a.signed a.item.1.source <;> cases report p h a calls <;> rfl

/-- There is no assumption of a successful destructor or an initial
table of live pointers. The fixed address construction works for every
decoded proof and arbitrary bytes outside the initialized regions. -/
theorem returned {calls d t} (small : p.length < 2^60)
    (ok : execute p h a calls = some (d,t)) :
    let u := Machine.project a.item
    ∃ proof, NoritoScope.decode u.env (Implementation.wire p u) = some proof ∧
      RetainedPayment.ready p (prepared p a) address (owner p u blocks address proof) ∧
      RetainedPayment.execute p h (prepared p a) address (owner p u blocks address proof) calls =
        some (d,views p u blocks address proof,t) := by
  rw [exact_result] at ok
  obtain ⟨z,auth,tail⟩ := Option.bind_eq_some_iff.mp ok
  obtain ⟨r,dec,eq⟩ := Option.map_eq_some_iff.mp tail
  obtain ⟨rfl,rfl⟩ := Prod.mk.inj eq
  obtain ⟨proof,wire,start,run⟩ :=
    Constructed.returned p (Machine.project a.item) a.frame profile h calls small dec
  exact ⟨proof,wire,start,Option.bind_eq_some_iff.mpr
    ⟨z,auth,Option.bind_eq_some_iff.mpr ⟨_,run,rfl⟩⟩⟩

theorem authorized (sheet : Sheet) {calls d t cols} (small : p.length < 2^60)
    (ok : execute p h a calls = some (d,t))
    (w : LedgerRows.Witness profile h.code sheet a.item.1.source.fixed.statement cols) :
    (∃ e, SignedWire.decode a.signed = some e ∧ d.tx.payloadBytes = e.payload ∧
      d.tx.signature = e.signature ∧ d.tx.witness = .ed25519 e.key ∧
      FiatPoint.strict e.key = true ∧
      FiatPoint.verifyEd e.key (HashWriter.new PaymentDigest.payment e.payload) e.signature = true) ∧
    EffectExecution.applyEntry a.ctx.request.before a.ctx.request.entry =
      some (TransferAdmission.afterState a.ctx.request) ∧
    BlockReader.Corresponds a.ctx.origin a.ctx.text a.signed d a.ctx.request profile h.code
      sheet a.item.1.source cols := by
  obtain ⟨proof,_,ready,done⟩ := returned p h a small ok
  obtain ⟨valid,exec,_⟩ := RetainedPayment.projected _ _ _ _ _ ready done
  have auth : FiatPoint.admit a.ctx a.signed a.item.1.source = some d := by
    rw [FiatPoint.admit_eq]
    obtain ⟨e,input,rest⟩ := Option.bind_eq_some_iff.mp done
    obtain ⟨_,_,fin⟩ := Option.bind_eq_some_iff.mp rest
    have eq := congrArg Prod.fst (Option.some.inj fin)
    exact input.trans (congrArg some eq)
  exact ⟨FiatPoint.signed auth,(CheckedPayment.executed p h valid exec).2.2.2.1,
    (CheckedPayment.witness p h sheet valid exec w).2⟩

theorem storage {calls d t} (small : p.length < 2^60)
    (ok : execute p h a calls = some (d,t)) :
    let u := Machine.project a.item
    let c := (prepared p a).frame
    ∃ proof m, ∃ z : DecodedReturn.Trace, ∃ b n, NoritoScope.decode u.env (Implementation.wire p u) = some proof ∧
      u.bytes = NoritoProof.encode proof ∧ proof.rowRoot = t.1 ∧
      z.requests = HeapBridge.dst address proof ∧ z.requests.length = 39 ∧
      (DecodedHeap.released z.requests).Nodup ∧
      (∀ q ∈ z.requests, ∀ i, q.header.pointer ≤ i → i < q.header.pointer+q.bytes →
        z.finalState.2 i = none) ∧
      (PlanEntry.replay c.context.r c.memory address proof).bind
        (fun image => DecodedHeap.schedule image BodyArguments.proofSlot) = some z.requests ∧
      (let g := views p u blocks address proof
       PaymentDecision.after (HeapReceipt.frame p u c address g) t = some m ∧
       DecodedReturn.trace g m = some z ∧
       ObserverFields.Observed c.context c.observer (DecodedReturn.drops g)
         z.localExit.2 b n t.1 t.2) := by
  obtain ⟨proof,wire,start,done⟩ := returned p h a small ok
  obtain ⟨other,m,z,b,n,read,bytes,root,copy,_,trace,same,count,nd,_,gone,_,obs⟩ :=
    RetainedPayment.storage _ _ _ _ _ start done
  have eq := Option.some.inj (read.symm.trans wire)
  subst other
  refine ⟨proof,m,z,b,n,wire,bytes,root,same,count,nd,gone,?_,copy,trace,obs⟩
  rw [same]
  exact PlanEntry.recovered _ _ _ _ (start.placement _ wire)

end
end Fastpq.Security.ConstructedPayment

#check Fastpq.Security.ConstructedPayment.exact_result
#print axioms Fastpq.Security.ConstructedPayment.exact_result
#check Fastpq.Security.ConstructedPayment.returned
#print axioms Fastpq.Security.ConstructedPayment.returned
#check Fastpq.Security.ConstructedPayment.authorized
#print axioms Fastpq.Security.ConstructedPayment.authorized
#check Fastpq.Security.ConstructedPayment.storage
#print axioms Fastpq.Security.ConstructedPayment.storage
