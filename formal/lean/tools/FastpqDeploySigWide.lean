import FastpqDeployWideRun
import FastpqDeploySigKeep

/-! The vector and scalar stores in the reduction leave the mapped key
coordinates and their read permissions unchanged. -/
namespace Fastpq.Security.DeploySig
open IteratorMapping (Process)
open ScalarMachine (Caller)
open WideStack (Stack get sp)
open PlatformProcess (bytes allow)
open DeployPadReturn (patch_allow)
open SignatureInput.Sha (State)
set_option maxRecDepth 24000
set_option maxHeartbeats 850000

variable {m out : Process}

private theorem pairAllow {p : Nat} {x y : UInt64}
    (h : DeployWide.pair m p x y = some out) : allow out = allow m := by
  unfold DeployWide.pair at h
  obtain ⟨_,_,done⟩ := Option.bind_eq_some_iff.mp h
  rw [← Option.some.inj done,patch_allow,patch_allow]

private theorem writeAllow {p : Nat} {t : State} (h : DeployWide.write m p t = some out) :
    allow out = allow m := by
  unfold DeployWide.write at h
  obtain ⟨_,a,h⟩ := Option.bind_eq_some_iff.mp h
  obtain ⟨_,b,h⟩ := Option.bind_eq_some_iff.mp h
  obtain ⟨_,c,d⟩ := Option.bind_eq_some_iff.mp h
  rw [pairAllow d,pairAllow c,pairAllow b,pairAllow a]

private theorem setupAllow {base : Nat} {ws : List Nat} {r : DeployWide.Setup}
    (h : DeployWide.setup m base ws = some r) : allow r.proc = allow m := by
  unfold DeployWide.setup at h
  obtain ⟨_,_,h⟩ := Option.bind_eq_some_iff.mp h
  obtain ⟨_,_,h⟩ := Option.bind_eq_some_iff.mp h
  obtain ⟨_,a,h⟩ := Option.bind_eq_some_iff.mp h
  obtain ⟨_,b,h⟩ := Option.bind_eq_some_iff.mp h
  obtain ⟨_,c,h⟩ := Option.bind_eq_some_iff.mp h
  obtain ⟨_,_,done⟩ := Option.bind_eq_some_iff.mp h
  obtain ⟨_,_,a⟩ := Option.bind_eq_some_iff.mp a
  obtain ⟨_,_,b⟩ := Option.bind_eq_some_iff.mp b
  obtain ⟨_,_,c⟩ := Option.bind_eq_some_iff.mp c
  rw [← Option.some.inj done]
  dsimp only
  rw [← Option.some.inj c,patch_allow,← Option.some.inj b,patch_allow,
    ← Option.some.inj a,patch_allow]

private theorem storeAllow {p : Nat} {xs : List Nat}
    (h : DeployWide.store m p xs = some out) : allow out = allow m := by
  unfold DeployWide.store at h
  split at h
  · obtain ⟨_,_,h⟩ := Option.bind_eq_some_iff.mp h
    obtain ⟨_,a,b⟩ := Option.bind_eq_some_iff.mp h
    rw [pairAllow b,pairAllow a]
  · contradiction

private theorem reduceAllow {base dst pc : Nat} {t : State} {r : DeployWide.Result}
    (h : DeployWide.reduce m base dst pc t = some r) : allow r.proc = allow m := by
  unfold DeployWide.reduce at h
  obtain ⟨_,wr,h⟩ := Option.bind_eq_some_iff.mp h
  obtain ⟨_,_,h⟩ := Option.bind_eq_some_iff.mp h
  obtain ⟨_,setup,h⟩ := Option.bind_eq_some_iff.mp h
  obtain ⟨_,_,h⟩ := Option.bind_eq_some_iff.mp h
  obtain ⟨_,st,done⟩ := Option.bind_eq_some_iff.mp h
  rw [← Option.some.inj done]
  dsimp only
  rw [storeAllow st,setupAllow setup,writeAllow wr]

private theorem data {a : Caller} {p : Nat} (d : Stack) (t : State)
    (apart : p+64 ≤ sp a-80 ∨ sp a+641 ≤ p) :
    get (DeployWide.output a d t) p 64 = get d p 64 := by
  unfold DeployWide.output WideStack.write WideStack.src WideStack.dst
    ChallengeStack.store ChallengeStack.pair
  repeat rw [AffineFrame.apart _ _ _ _ _
    (by simp only [CompactFields.width,WideStack.width,List.length_replicate]; omega)]

theorem reduced {a : Caller} {s cache : Nat} {b d : Stack} {t : State}
    (h : DeployWide.Reduced a s cache b d m out t) (k : Key a b m) : Key a b out := by
  refine k.kept (reduceAllow h.run) ?_
  rw [h.all]
  exact data (bytes m) t k.apart

#print axioms reduced
end Fastpq.Security.DeploySig
