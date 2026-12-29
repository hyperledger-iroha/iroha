import FastpqDecodedStorage
import FastpqPrefixRelease
import FastpqReportObserver

/-! Replay all seven normal cleanup calls against the success image and
allow the observer to overwrite its own physical stack. Grants are
snapshots at the three points of use. They need not be constant between
the two releases of the shared transcript. -/
namespace Fastpq.Security.DecodedReturn
open ReportDrop (Owners)
open ReturnBytes (Memory readResult)
open BodyArguments (boundSP decodedSP closureSP proofSlot resultSlot)
open ReportExit (Context Drop Ready)
open ReportObserver (Environment)
set_option maxRecDepth 16384
set_option maxHeartbeats 850000

structure Grants where
  body : Owners
  binding : Owners
  proof : Owners

structure Clear (h : Grants) : Prop where
  body : ReturnCleanup.Clear h.body
  binding : ReturnCleanup.Clear h.binding
  proof : ReturnCleanup.Clear h.proof

structure Trace where
  localExit : Owners × Memory
  bindingExit : Memory
  requests : List DecodedHeap.Request
  finalState : DecodedHeap.State

/-- Every lookup sees the effects of preceding releases. -/
def trace (h : Grants) (m : Memory) : Option Trace := do
  let u ← ReportDrop.series boundSP ReportDrop.boundCalls h.body m
  if PrefixRelease.sameBinding m u.2 then
    let b ← PrefixRelease.run h.binding PrefixRelease.slot u.2
    let qs ← DecodedHeap.schedule b proofSlot
    let s ← DecodedHeap.retire (h.proof,b) qs
    return ⟨u,b,qs,s⟩
  else none

theorem traced {h : Grants} {m : Memory} {t : Trace} (done : trace h m = some t) :
    ReportDrop.series boundSP ReportDrop.boundCalls h.body m = some t.localExit ∧
    (∃ p, ReportDrop.word m ReturnCleanup.arcSlot = some p ∧
      ReportDrop.word t.localExit.2 PrefixRelease.slot = some p) ∧
    PrefixRelease.run h.binding PrefixRelease.slot t.localExit.2 = some t.bindingExit ∧
    DecodedHeap.schedule t.bindingExit proofSlot = some t.requests ∧
    DecodedHeap.retire (h.proof,t.bindingExit) t.requests = some t.finalState := by
  obtain ⟨u,first,more⟩ := Option.bind_eq_some_iff.mp done
  split at more
  · rename_i same
    obtain ⟨b,second,tail⟩ := Option.bind_eq_some_iff.mp more
    obtain ⟨qs,steps,rest⟩ := Option.bind_eq_some_iff.mp tail
    obtain ⟨s,last,fin⟩ := Option.bind_eq_some_iff.mp rest
    cases fin
    exact ⟨first,(PrefixRelease.same_iff ..).mp same,second,steps,last⟩
  · cases more

/-- ReportExit.Drop is total. The partial trace above must succeed
before this projection is used. -/
def closure (h : Owners) : Drop := fun _ p m =>
  ((DecodedHeap.run h p m).map Prod.snd).getD m

def drops (h : Grants) :=
  ReturnCleanup.outer (PrefixRelease.dispatch h.binding (closure h.proof))

theorem clean {h : Grants} (clear : Clear h) : ReportExit.Clean (drops h) := by
  apply ReturnCleanup.clean
  apply PrefixRelease.callers _ _ clear.binding
  intro i target off _ m addr hp
  unfold closure
  cases e : DecodedHeap.run h.proof (closureSP+off) m with
  | none => rfl
  | some s =>
    obtain ⟨qs,_,tail⟩ := Option.bind_eq_some_iff.mp e
    exact DecodedHeap.frame (h.proof,m) s qs tail addr (clear.proof _ hp)

theorem consumed {h : Grants} {m : Memory} {t : Trace} (ok : trace h m = some t) :
    let a := ReportExit.cleanUp boundSP ReportExit.boundCalls (drops h) t.localExit.2
    let b := ReportExit.cleanUp decodedSP ReportExit.decodedCalls (drops h) a
    ReportExit.cleanUp closureSP ReportExit.closureCalls (drops h) b = t.finalState.2 := by
  obtain ⟨_,_,next,steps,tail⟩ := traced ok
  have done : DecodedHeap.run h.proof proofSlot t.bindingExit = some t.finalState := by
    rw [DecodedHeap.run,steps,Option.bind_some,tail]
  have pre := PrefixRelease.consumed_at_call _ (closure h.proof) _ _ next
  dsimp only [drops] at *
  rw [pre]
  change ((DecodedHeap.run h.proof proofSlot t.bindingExit).map Prod.snd).getD _ = _
  rw [done]
  rfl

def chain (k : Context) (h : Grants) (env : Environment) (m : Memory) :=
  (trace h m).bind fun t =>
    (ReportExit.finish k (drops h) (ReportObserver.physical k.r env) t.localExit.2).bind
      fun s => readResult s.mem k.out.toNat

theorem chain_eq {k : Context} {h : Grants} (env : Environment) {m : Memory}
    (ready : Ready k m) (clear : Clear h) (out : ReportExit.outside k.out.toNat) :
    chain k h env m = if (trace h m).isSome then readResult m resultSlot else none := by
  unfold chain
  cases done : trace h m with
  | none => rfl
  | some t =>
    have same := ReturnCleanup.stable (h' := t.localExit.1) (n := t.localExit.2)
      clear.body (traced done).1
    have valid : Ready k t.localExit.2 := ReportExit.ready_keep ready (fun i hp _ => same i hp)
    rw [Option.bind_some,ReportObserver.after_return k env valid (clean clear) out]
    have bytes : ReturnBytes.load t.localExit.2 resultSlot 112 = ReturnBytes.load m resultSlot 112 :=
      ReturnCleanup.load_eq resultSlot 112 fun i hi =>
        same _ (.inl ⟨Nat.le_add_right _ _,Nat.add_lt_add_left hi _⟩)
    unfold readResult
    rw [bytes]
    rfl

def replay (k : Context) (h : Grants) (env : Environment)
    (rights : ReturnBytes.Rights) (m : Memory) (z : ReportExecution.Snapshot) :=
  (ReportMemory.replay rights (ReportExit.prepare k m) boundSP resultSlot z).bind
    (chain k h env)

theorem replay_eq (k : Context) (h : Grants) (env : Environment)
    (rights : ReturnBytes.Rights) (m : Memory) (root : Nat) (w : VerifierReport.Work)
    (clear : Clear h) (out : ReportExit.outside k.out.toNat)
    (access : ReturnBytes.Access rights (boundSP+8600) (boundSP+8672) resultSlot)
    (fits : root < 256^32) (small : ∀ n ∈ Codegen.counters w, n < 2^64) :
    ∃ z, ReportMemory.replay rights (ReportExit.prepare k m) boundSP resultSlot
        (ReportExecution.snapshot root w) = some z ∧
      replay k h env rights m (ReportExecution.snapshot root w) =
        if (trace h z).isSome then some (root,w) else none := by
  obtain ⟨z,done,ready,correct⟩ := ReportExit.internal (ReportExit.prepared k m)
    rights root w access fits small
  refine ⟨z,done,?_⟩
  rw [replay,done,Option.bind_some,chain_eq env ready clear out,correct]

end Fastpq.Security.DecodedReturn
