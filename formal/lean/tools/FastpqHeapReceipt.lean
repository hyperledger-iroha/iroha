import FastpqHeapStack
import FastpqHeapEntry
import FastpqObservedPayment

/-! Specialize the payment result to one initial ownership table. Decode
the retained vectors and derive the three cleanup views. A successful
receipt recovers the payment model, the exact destructor program and the
capacities and bounds for the same proof. -/
namespace Fastpq.Security.HeapReceipt
open FieldRealization FixedAirInputs
open PaymentDecision (Frame result after)
open PaymentHeap (construct)
open BodyArguments (proofSlot boundSP resultSlot)
open HeapPlan (Address)
open HeapBridge (dst Placed)
open ReportDrop (Owners)
open DecodedReturn (Grants)
noncomputable section
set_option maxRecDepth 16384
set_option maxHeartbeats 2000000

variable (p : NoritoProof.Bytes) (u : Implementation.Submission) (c : Frame) (a : Address)
  (owner : Owners)

def frame (g : Grants) := construct p u {c with grants := g} a

structure Ready : Prop where
  clear : ReturnCleanup.Clear owner
  stack : HeapStack.Clear owner
  apart : HeapLifetime.Disjoint owner
  writable : ReportExit.outside c.context.out.toNat
  access : ReturnBytes.Access c.rights (boundSP+8600) (boundSP+8672) resultSlot
  placement : ∀ d, NoritoScope.decode u.env (Implementation.wire p u) = some d → Placed a d

variable (v : Verifier.Profile Base Extension) (h : StatementVerifier.Program) (log : Oracle.Table)

/-- Grants in the input frame play no part in computing this result. -/
def run := do
  let t ← (Implementation.decision v p h u log).map (Codegen.result v p h u log)
  let m ← after (construct p u c a) t
  let g ← SingleHeap.derive owner m
  let _ ← DecodedReturn.trace g m
  return (g,t)

theorem returned (ready : Ready p u c a owner) {g t}
    (pass : run p u c a owner v h log = some (g,t)) :
    PaymentDecision.Valid (frame p u c a g) ∧
    result v p h u log (frame p u c a g) = some t ∧
    ∃ m z, after (frame p u c a g) t = some m ∧ SingleHeap.derive owner m = some g ∧
      DecodedReturn.trace g m = some z := by
  obtain ⟨b,decision,tail⟩ := Option.bind_eq_some_iff.mp pass
  obtain ⟨m,written,tail⟩ := Option.bind_eq_some_iff.mp tail
  obtain ⟨grants,start,tail⟩ := Option.bind_eq_some_iff.mp tail
  obtain ⟨z,trace,fin⟩ := Option.bind_eq_some_iff.mp tail
  have eq : (grants,b) = (g,t) := Option.some.inj fin
  obtain ⟨rfl,rfl⟩ := Prod.mk.inj eq
  have valid : PaymentDecision.Valid (frame p u c a grants) :=
    ⟨SingleHeap.clear start ready.clear,ready.writable,ready.access⟩
  exact ⟨valid,(PaymentDecision.returned _ _ _ _ _ _ valid _).mpr
    ⟨decision,m,z,written,trace⟩,m,z,written,start,trace⟩

theorem parent {g t m d} (valid : PaymentDecision.Valid (frame p u c a g))
    (wire : NoritoScope.decode u.env (Implementation.wire p u) = some d)
    (ok : Placed a d) (done : after (frame p u c a g) t = some m) :
    DecodedHeap.header m (proofSlot+192) = some ⟨a 8,5,5⟩ := by
  let q := HeapPlan.atField (HeapPlan.base proofSlot) HeapPlan.outer ⟨a 8,5,5⟩
  have mem : q ∈ dst a d := HeapStack.parent_mem a d
  have already := (HeapBridge.initialized c.memory a d ok q mem).2
  change DecodedHeap.header m q.slot = some q.header
  refine Eq.trans ?_ already
  apply DecodeMoves.header_eq
  intro j hj
  have inside : PaymentHeap.slotByte q (q.slot+j) := by unfold PaymentHeap.slotByte; omega
  have reg := PaymentHeap.region (HeapBridge.located a d ok.1 q mem) inside.1 inside.2
  rw [PaymentHeap.copied _ valid done _ reg]
  simp only [frame,construct,wire,PaymentHeap.installed c.memory a d q mem _ inside]

theorem retained (ready : Ready p u c a owner) {g t}
    (pass : run p u c a owner v h log = some (g,t)) :
    ∃ d m z, NoritoScope.decode u.env (Implementation.wire p u) = some d ∧
      u.bytes = NoritoProof.encode d ∧ d.rowRoot = t.1 ∧
      after (frame p u c a g) t = some m ∧ SingleHeap.derive owner m = some g ∧
      DecodedReturn.trace g m = some z ∧ z.requests = dst a d ∧
      z.requests.length = 39 ∧ (DecodedHeap.released z.requests).Nodup ∧
      ((z.requests.take 20).map (fun q =>
        Runtime.Vec.capacity q.header.length 16 * 16 + q.bytes)).sum ≤ 664664 ∧
      (∀ q ∈ z.requests, ∀ i, q.header.pointer ≤ i → i < q.header.pointer+q.bytes →
        z.finalState.2 i = none) ∧
      (∀ x, DecodeObject.testPC c.context.r x (HeapEntry.inputs c.memory a d) =
        DecodeObject.expectedPC (DecodeObject.site c.context.r x).code) ∧
      (DecodeObject.replayMoves c.context.r (HeapEntry.inputs c.memory a d)).bind
        (fun b => DecodedHeap.schedule b proofSlot) = some z.requests := by
  obtain ⟨valid,receipt,m,z,written,start,trace⟩ := returned p u c a owner v h log ready pass
  obtain ⟨d,wire,bytes,pre,root⟩ := PaymentDecision.decoded _ _ _ _ _ _ valid receipt
  have ok := ready.placement d wire
  have keep := HeapStack.keep start trace ready.apart ready.stack ok
    (parent p u c a valid wire ok written)
  have same := PaymentHeap.exact_requests p u {c with grants := g} a
    ⟨valid.clear,valid.writable,valid.access⟩ wire ok written trace keep
  have match' : DecodedStorage.matchesProof d z.requests = true := by
    rw [same]
    exact HeapBuild.matched a _ d pre
  have last := (DecodedReturn.traced trace).2.2.2.2
  exact ⟨d,m,z,wire,bytes,root,written,start,trace,same,DecodedStorage.count _ _ pre match',
    (DecodedHeap.unique _ _ _ last).1,(DecodedStorage.budget d _ pre match').2,
    fun q mem i lo hi => DecodedHeap.gone _ _ _ last i q mem ⟨lo,hi⟩,
    fun x => HeapEntry.branch _ x _ _ _ ok,
    (HeapEntry.recovered _ _ _ _ ok).trans (congrArg some same.symm)⟩

end
end Fastpq.Security.HeapReceipt
