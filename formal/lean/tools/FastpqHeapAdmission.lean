import FastpqHeapReceipt
import FastpqStrictFieldPoint

/-! Authentication precedes any AIR hypothesis. After a modeled verifier
decision, the conditions for a normal receipt can be stated without
assuming a successful decoded-proof traversal or any of its reads. -/
namespace Fastpq.Security.HeapAdmission
open FieldRealization FixedAirInputs
open PaymentDecision (Frame after)
open PaymentHeap (construct)
open HeapPlan (Address)
open HeapBridge (dst)
open BodyArguments (proofSlot boundSP)
open ReportDrop (Owners)
open DecodedReturn (Grants)
open HeapReceipt (Ready run)
noncomputable section
set_option maxRecDepth 16384
set_option maxHeartbeats 2000000

/-- Independent of verifier acceptance, a witness and the oracle. -/
theorem authenticated {ctx raw s d} (ok : PaymentInput.admit ctx raw s = some d) :
    ∃ e, SignedWire.decode raw = some e ∧ StrictField.strict64 e.key = true ∧
      PaymentDigest.identity e.key = d.tx.payload.authority.toList ∧
      SignatureInput.verifyEd e.key (HashWriter.new PaymentDigest.payment e.payload)
        e.signature = true ∧
      HashWriter.new PaymentDigest.payment (TransactionAuth.external e.payload) =
        ctx.selection.tape.entry.hash ∧
      ctx.selection.tape.effects[ctx.ordinal.toNat]? =
        some (EffectSelection.expected ctx.selection ctx.ordinal ctx.request) := by
  obtain ⟨e,wire,_,_,_,id,sig,entry,_,_,effect⟩ := PaymentInput.authenticated ok
  have verified := SignatureInput.verify_iff.mpr sig
  exact ⟨e,wire,StrictField.verified verified,id,verified,entry,effect⟩

theorem rejected {ctx raw s e} (wire : SignedWire.decode raw = some e)
    (bad : StrictField.strict64 e.key = false) : PaymentInput.admit ctx raw s = none := by
  cases h : PaymentInput.admit ctx raw s with
  | none => rfl
  | some d =>
    obtain ⟨z,parsed,valid,_⟩ := authenticated h
    have eq : z = e := Option.some.inj (parsed.symm.trans wire)
    rw [eq,bad] at valid
    cases valid

variable (p : NoritoProof.Bytes) (u : Implementation.Submission) (c : Frame) (a : Address)
  (owner : Owners) (v : Verifier.Profile Base Extension)
  (h : StatementVerifier.Program) (log : Oracle.Table)

/-- Conditions only on the six earlier calls, ownership and addresses.
These are checked before the first load from the proof descriptor. -/
def Available (d : ProofArrays.DeepProof) (g : Grants) (t : Nat × VerifierReport.Work) :=
  ∃ m localExit b, after (construct p u c a) t = some m ∧
    SingleHeap.derive owner m = some g ∧
    ReportDrop.series boundSP ReportDrop.boundCalls g.body m = some localExit ∧
    PrefixRelease.run g.binding PrefixRelease.slot localExit.2 = some b ∧
    (∀ q ∈ dst a d, 0 < q.bytes →
      g.proof.live q.header.pointer = some (.allocation q.bytes q.alignment)) ∧
    (dst a d).Pairwise HeapWrite.Before ∧ (DecodedHeap.released (dst a d)).Nodup

theorem complete (ready : Ready p u c a owner) {g t d}
    (wire : NoritoScope.decode u.env (Implementation.wire p u) = some d)
    (decision : (Implementation.decision v p h u log).map (Codegen.result v p h u log) = some t)
    (available : Available p u c a owner d g t) :
    run p u c a owner v h log = some (g,t) := by
  obtain ⟨m,l,b,done,start,first,second,live,order,nd⟩ := available
  have placed := ready.placement d wire
  have valid : PaymentDecision.Valid (HeapReceipt.frame p u c a g) :=
    ⟨SingleHeap.clear start ready.clear,ready.writable,ready.access⟩
  have initial : ∀ q ∈ dst a d, HeapPlan.Initialized b q := by
    intro q mem
    have hdr := HeapBridge.initialized c.memory a d placed q mem
    refine ⟨hdr.1,Eq.trans ?_ hdr.2⟩
    apply DecodeMoves.header_eq
    intro j small
    let i := q.slot+j
    have inside : PaymentHeap.slotByte q i := by unfold PaymentHeap.slotByte i; omega
    have reg := PaymentHeap.region (HeapBridge.located a d placed.1 q mem) inside.1 inside.2
    have before : b i = m i := by
      rcases HeapStack.location a d q mem i inside with stack|slice
      · exact HeapLifetime.before_unowned start first second (PaymentHeap.above reg)
          (ready.stack i stack.1 stack.2)
      · have grant : g.proof.live (a 8) = some (.allocation 240 8) :=
          live _ (HeapStack.parent_mem a d) (show 0 < 240 by decide)
        exact HeapLifetime.before_frame start first second ready.apart (PaymentHeap.above reg)
          grant slice
    have copy := PaymentHeap.copied _ valid done i reg
    exact before.trans (copy.trans (by
      simp only [HeapReceipt.frame,construct,wire,PaymentHeap.installed c.memory a d q mem i inside]
      rfl))
  have scheduled : DecodedHeap.schedule b proofSlot = some (dst a d) :=
    HeapPlan.recovered b proofSlot _ (HeapBuild.program a d) initial
  obtain ⟨s,finish⟩ := HeapWrite.retire_ok (g.proof,b) (dst a d)
    (fun q mem => (initial q mem).2) live order nd
  obtain ⟨r,j,_,_,ptr,_,_,same,_,link,_⟩ := SingleHeap.views start
  have eq : j = l := Option.some.inj (same.symm.trans first)
  subst j
  have binding := (PrefixRelease.same_iff ..).mpr ⟨r,ptr,link⟩
  have trace : DecodedReturn.trace g m = some ⟨l,b,dst a d,s⟩ := by
    simp only [DecodedReturn.trace,bind,first,Option.bind_some,binding,↓reduceIte,second,
      scheduled,finish]
    rfl
  simp only [run,bind,decision,Option.bind_some,done,start,trace]
  rfl

theorem iff_available (ready : Ready p u c a owner) {g t d}
    (wire : NoritoScope.decode u.env (Implementation.wire p u) = some d) :
    run p u c a owner v h log = some (g,t) ↔
      (Implementation.decision v p h u log).map (Codegen.result v p h u log) = some t ∧
      Available p u c a owner d g t := by
  refine ⟨?_,fun pair => complete p u c a owner v h log ready wire pair.1 pair.2⟩
  intro pass
  obtain ⟨valid,result,_⟩ := HeapReceipt.returned p u c a owner v h log ready pass
  obtain ⟨proof,m,z,read,_,_,written,derived,trace,same,_⟩ :=
    HeapReceipt.retained p u c a owner v h log ready pass
  have eq : proof = d := Option.some.inj (read.symm.trans wire)
  subst proof
  obtain ⟨first,_,second,_,last⟩ := DecodedReturn.traced trace
  rw [same] at last
  exact ⟨((PaymentDecision.returned _ _ _ _ _ _ valid _).mp result).1,
    m,z.localExit,z.bindingExit,written,derived,first,second,
    ((HeapWrite.retire_iff _ _).mp ⟨_,last⟩).2⟩

end
end Fastpq.Security.HeapAdmission
