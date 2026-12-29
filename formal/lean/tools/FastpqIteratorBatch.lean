import FastpqIteratorLoop
import FastpqIteratorAdmission

/-! The selected payment in an effect bundle. Each frame uses the same
outer roots and effect payload. The selected frame takes the actual
submission and oracle table of the single-payment game. Other ordinals
supply their typed relations and oracle tables independently.
TODO: derive the typed relations, world state and allocation from the
node and prove compilation of the remaining outer loop. -/
namespace Fastpq.Security.IteratorBatch
open FieldRealization FixedAirInputs
open IteratorAdmission (Input Prepared prepare memory submission)
open AuthenticatedExecution (Evidence)
open NoritoProof (Bytes)
open StatementVerifier (Program)
open BundleWork (State)
noncomputable section
set_option maxHeartbeats 1800000
set_option maxRecDepth 16384

structure Environment (u : Input) where
  provider : Nat
  resolver : IteratorLink.Resolver
  link : IteratorRoute.Linked u.slide provider resolver
  other : Nat → Implementation.Submission × Oracle.Table

variable {σ : Type} (v : Verifier.Profile Base Extension) (p : Bytes) (h : Program)
  (raw : RustLib.Failure → Fin 13 → Nat) (f : VerifierReport.Event → σ)
  (u : Input) (env : Environment u) (calls : Oracle.Table)

def contextAt (w : IteratorWire.Bundle) (i : Nat) : IteratorLoop.Context :=
  let pair := if i = u.position then (u.candidate,calls) else env.other i
  let x := (IteratorFrames.registers (memory u w) u.layout.outer i).getD ⟨0,0,0,0,0⟩
  let b := BundleSelection.batch u.offered u.data w.roots
  ⟨p,h,BundleSelection.source pair.1 x b,pair.2⟩

theorem context_selected {t} (ok : prepare u = some t) :
    contextAt p h u env calls t.wire u.position =
    ⟨p,h,submission u t,calls⟩ := by
  simp only [contextAt,↓reduceIte,((IteratorAdmission.prepared ..).mp ok).2.2]
  <;> rfl

def execute : Option (Evidence × State) := do
  let t ← prepare u
  let d ← StrictSource.admit
    (ManifestEvidence.install (BundleSelection.canonical (IteratorAdmission.context u t)))
    u.signedBytes (submission u t).source
  let state ← IteratorLoop.linkedRun v raw f .effect u.slide (contextAt p h u env calls t.wire)
    env.provider env.resolver (memory u t.wire) u.layout.outer
  return (d,state)

def payment (t : Prepared) :=
  BundleAdmission.admit v p h (submission u t) calls raw f .effect u.slide
    t.args (memory u t.wire) (BundleSelection.canonical (IteratorAdmission.context u t)) u.signedBytes

structure Verified (t : Prepared) (d : Evidence) (s : State) : Prop where
  prepared : prepare u = some t
  bound : IteratorAdmission.Bound u t d
  admitted : payment v p h raw f u calls t = some d
  root : ∃ bs receipt, t.wire.frames[u.position]? = some bs ∧
    Implementation.decision v p h
      (BundleAdmission.submission (submission u t) bs u.limits) calls = some receipt ∧
    s.roots[u.position]? = some receipt.1
  ordered : ∃ ys : List BundleWork.Child, ys.length = t.wire.frames.length ∧
    (∀ j bs, t.wire.frames[j]? = some bs →
      ys[j]? = (IteratorLoop.decision v (contextAt p h u env calls t.wire) u.limits j bs).map
        (IteratorLoop.report v (contextAt p h u env calls t.wire) u.limits j bs)) ∧
    s = ⟨BundleWork.aggregate ys,ys.map Prod.fst⟩
  count : s.roots.length = u.offered.count.toNat
  bytes : s.work.proofBytes = (t.wire.frames.map List.length).sum
  transcripts : s.work.transcripts = u.offered.count.toNat

theorem verified {d s} (ok : execute v p h raw f u env calls = some (d,s)) :
    ∃ t, Verified v p h raw f u env calls t d s := by
  rw [execute] at ok
  obtain ⟨t,prep,more⟩ := Option.bind_eq_some_iff.mp ok
  obtain ⟨ev,gate,finish⟩ := Option.bind_eq_some_iff.mp more
  obtain ⟨z,run,eq⟩ := Option.bind_eq_some_iff.mp finish
  rw [IteratorLoop.linked _ _ _ _ _ _ env.link] at run
  cases eq
  rw [StrictSource.admit_eq] at gate
  have b := IteratorAdmission.bound prep gate
  obtain ⟨bs,get,_⟩ := b.proof
  have store := IteratorAdmission.stored prep
  have pick := IteratorLoop.selected v raw f .effect u.slide (contextAt p h u env calls t.wire)
    u.mapped store get run
  obtain ⟨x,receipt,reg,_,_,sup,_,pass,root,_⟩ := pick
  have eq := ((IteratorAdmission.prepared ..).mp prep).2.2
  cases Option.some.inj (reg.symm.trans eq)
  rw [IteratorLoop.decision,context_selected p h u env calls prep] at pass
  have decision : Implementation.decision v p h
      (BundleAdmission.submission (submission u t) bs u.limits) calls = some receipt := pass
  have accepted := (BundleAdmission.from_bytes v p h (submission u t) calls raw f .effect
    u.slide t.args (memory u t.wire) (BundleSelection.canonical (IteratorAdmission.context u t))
    u.signedBytes u.mapped sup d).mpr ⟨gate,by rw [decision];rfl⟩
  obtain ⟨_,_,_,cap,_,_,size,_⟩ := b.limits
  have small : t.wire.frames.length ≤ BundleWork.maxChildren := by rw [size];exact cap
  have full := (IteratorLoop.results v raw f .effect u.slide (contextAt p h u env calls t.wire)
    u.mapped store small _).mp run
  obtain ⟨len,amount,tx,_⟩ := IteratorLoop.totals v raw f .effect u.slide
    (contextAt p h u env calls t.wire) u.mapped store run
  exact ⟨t,prep,b,accepted,⟨bs,receipt,get,decision,root⟩,full,len.trans size,amount,tx.trans size⟩

end
end Fastpq.Security.IteratorBatch
