import FastpqLocalFrame
import FastpqLocalExit

/-! From a verifier decision and a layout, construct a full return.
No successful drop, memory read or grant is a premise. The address
assignment can be supplied by any successful order of issuance. -/
namespace Fastpq.Security.LocalReceipt
open FieldRealization FixedAirInputs
open LocalRecords (Blocks Fits records)
open LocalFrame (encoded make Access)
open HeapGrants (Safe)
open HeapBridge (dst Placed)
open HeapWrite (alloc)
open PaymentDecision (Frame)
open HeapPlan (Address)
open ProofArrays (DeepProof)
noncomputable section
set_option maxRecDepth 16384
set_option maxHeartbeats 1800000

variable (p : NoritoProof.Bytes) (u : Implementation.Submission) (c : Frame)
    (x : Blocks) (a : Address) (d : DeepProof)
    (v : Verifier.Profile Base Extension) (h : StatementVerifier.Program) (log : Oracle.Table)

def frame := make c x (encoded p u)
def requests := records x (encoded p u).length (dst a d)
def owner := alloc (requests p u x a d)
def views := LocalOwner.grants (owner p u x a d) x (encoded p u).length

structure Setup : Prop where
  fits : Fits x (encoded p u).length
  safe : Safe (requests p u x a d)
  placed : Placed a d
  access : Access c
  writable : ReportExit.outside c.context.out.toNat
  wire : NoritoScope.decode u.env (Implementation.wire p u) = some d

theorem ready (s : Setup p u c x a d) :
    HeapReceipt.Ready p u (frame p u c x) a (owner p u x a d) := by
  refine ⟨s.safe.clear,s.safe.stack,s.safe.apart,s.writable,s.access,?_⟩
  intro e got
  have eq := Option.some.inj (got.symm.trans s.wire)
  exact eq.symm ▸ s.placed

theorem available (s : Setup p u c x a d) {t}
    (decision : (Implementation.decision v p h u log).map (Codegen.result v p h u log) = some t) :
    HeapAdmission.Available p u (frame p u c x) a (owner p u x a d) d (views p u x a d) t := by
  obtain ⟨m,done⟩ := LocalFrame.report p u (PaymentHeap.construct p u (frame p u c x) a)
    v h log s.access decision
  have hdr := LocalFrame.available p u c s.fits s.safe s.access s.wire done
  have live := LocalOwner.live s.fits s.safe
  have tail : Safe (dst a d) := HeapGrants.Safe.right (xs := LocalRecords.locals x
    (encoded p u).length) s.safe
  exact ⟨m,(LocalOwner.last (owner p u x a d) x,LocalExit.localExit m x),
    LocalExit.destroyed m x (encoded p u).length,done,LocalExit.derived s.fits live hdr,
    (LocalExit.body s.fits live hdr).1,LocalExit.binding s.fits live hdr,live.survive,
    HeapGrants.order tail,tail.nodup⟩

theorem complete (s : Setup p u c x a d) {t}
    (decision : (Implementation.decision v p h u log).map (Codegen.result v p h u log) = some t) :
    HeapReceipt.run p u (frame p u c x) a (owner p u x a d) v h log =
      some (views p u x a d,t) :=
  HeapAdmission.complete _ _ _ _ _ _ _ _ (ready _ _ _ _ _ _ s) s.wire decision
    (available _ _ _ _ _ _ _ _ _ s decision)

theorem exact_result (s : Setup p u c x a d) :
    HeapReceipt.run p u (frame p u c x) a (owner p u x a d) v h log =
      ((Implementation.decision v p h u log).map (Codegen.result v p h u log)).map
        (fun t => (views p u x a d,t)) := by
  cases dec : (Implementation.decision v p h u log).map (Codegen.result v p h u log) with
  | some t => exact complete _ _ _ _ _ _ _ _ _ s dec
  | none => simp only [HeapReceipt.run,dec,bind,Option.bind_none,Option.map_none]

theorem issued (fit : Fits x (encoded p u).length) (placed : Placed a d)
    (access : Access c) (writable : ReportExit.outside c.context.out.toNat)
    (wire : NoritoScope.decode u.env (Implementation.wire p u) = some d)
    {g qs grants} (order : qs.Perm (requests p u x a d))
    (issued : HeapGrants.run g qs = .ready grants) :
    HeapReceipt.run p u (frame p u c x) a grants v h log =
      ((Implementation.decision v p h u log).map (Codegen.result v p h u log)).map
        (fun t => (views p u x a d,t)) := by
  obtain ⟨ok,rfl⟩ := HeapGrants.issued issued order
  exact exact_result _ _ _ _ _ _ _ _ _ ⟨fit,ok,placed,access,writable,wire⟩

theorem decoded {t}
    (decision : (Implementation.decision v p h u log).map (Codegen.result v p h u log) = some t) :
    ∃ proof, NoritoScope.decode u.env (Implementation.wire p u) = some proof ∧
      ProofArrays.preflight proof = true ∧ proof.rowRoot = t.1 := by
  rw [Implementation.decision_eq] at decision
  obtain ⟨pair,body,rfl⟩ := Option.map_eq_some_iff.mp decision
  obtain ⟨proof,wire,rest⟩ := Option.bind_eq_some_iff.mp body
  obtain ⟨_,_,fin⟩ := Option.bind_eq_some_iff.mp rest
  unfold NoritoScope.read at wire
  split at wire
  · cases fin
    exact ⟨proof,wire,((NoritoScope.decode_exact ..).mp wire).1.2.1,rfl⟩
  · cases wire

end
end Fastpq.Security.LocalReceipt
