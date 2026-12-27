import Sumeragi.CompiledResend

/-!
# A four-validator instance of the fresh entry, the view invariant and the resends

One key of a four-validator committee (member index 0) at height 3. The committee
size enters only through the certificates, which this layer takes as observations.

1. A compiled fresh entry (`CompiledEnter.entryOps`, no restore) from a stale state
   of the previous height. `select_keys` picked signing key 5, so the record is
   `SafetyRecord::fresh`. The view is zero and there is no lock.
2. The key prepares `x` at view 0 (the reservation of `CompiledSigningTrace.Instance`).
3. `raise_stage` re-routes that Prepare: `held` is discharged by `raise_held`.
4. `on_qc` learns a wire PrepareQC for `y` at view 1. The lock is stored, and the view
   advances to 1 (`VStep.learn`).
5. `on_tick` signs a Timeout for view 1 (`sign_timeout(view)`). Its `bounded` premise
   (lock view 1 ≤ 1) is derived from the invariant, not assumed. The Timeout carries
   the lock's view.
6. `rebroadcast` re-sends that Timeout: `held` is discharged by `rebroadcast_held`.

Every premise is discharged by `rfl` or `decide`.
-/

namespace Sumeragi.SigningTraceInvariantsWitness

open CompiledSigningProgram CompiledSigningTrace CompiledSigningTraceProgram
open CompiledViewInvariant CompiledViewInvariantProgram CompiledResend CompiledResendProgram
open SigningRefinement (View)

def x : Value := Instance.x
def y : Value := Instance.y

/-- A stale signer state left by the previous height: a fence, a lock and an own timeout. -/
def σpre : Sig := ⟨none, some 4, some ⟨2, y⟩, {timeout := some (4, none)}⟩

/-- The compiled fresh entry from `σpre`, with no restored record. -/
def entry : Sig := SigningTraceEntry.entered true true false false false (some 5) 0 σpre

def s₀ : VState := ⟨freshSig (some (freshImage 0)), 0⟩

theorem entry_eq : entry = s₀.sig := SigningTraceEntry.entered_fresh _ _ _ _ _ _ _

/-- The wire PrepareQC for `y` at view 1, at height 3, verified, with no earlier lock. -/
def wireLock : LockInput := ⟨false, .wire, false, 3, 3, ⟨1, y⟩, none, true⟩

/-- The Timeout call for view 1: no fence, no reservation, the lock for `y` at view 1. -/
def timeoutCall : TimeoutInput :=
  ⟨1, none, none, none, ⟨true, some ⟨1, y⟩⟩, ⟨true, some ⟨1, y⟩⟩, true, true⟩

theorem fourValidators :
    entry = s₀.sig ∧
    ∃ h s rel, VTrace (fun _ => .idle) 0 s₀ h 6 s rel ∧
      Signer.Follows h ∧ Signer.before h 6 = proj s.sig ∧ Inv s ∧
      h 0 = .prepare 0 x ∧ h 1 = .idle ∧ h 2 = .learn 1 y ∧ h 3 = .idle ∧
      h 4 = .timeout 1 (some 1) ∧ h 5 = .idle ∧
      (Event.prepare 0 x, 1) ∈ rel ∧ (Event.timeout 1 (some 1), 5) ∈ rel ∧
      s.view = 1 ∧ s.sig.high = some ⟨1, y⟩ ∧
      ∃ s₃ : VState, Inv s₃ ∧ s₃.view = 1 ∧ s₃.sig.high = some ⟨1, y⟩ ∧
        ∀ q, s₃.sig.high = some q → q.view.val ≤ (siteArg .onTick s₃.view 0).val := by
  have t1 := VTrace.step (VTrace.start (base := fun _ => .idle) (cut := 0) (s₀ := s₀))
    (VStep.neutral (Neutral.prepare s₀.sig Instance.prepareControls Instance.prepareBase 0 ⟨0, x⟩
      Instance.prepared.1 Instance.prepared.2 rfl rfl rfl (by decide) rfl))
  have t2 := raise_vtrace false t1
  have t3 := VTrace.step t2 (VStep.learn _ wireLock rfl (by decide))
  have inv₃ := (project (inv_fresh _) t3).2
  have t4 := VTrace.step t3 (VStep.timeout _ .onTick 0 timeoutCall none false rfl (by decide) rfl rfl rfl
    (fun r h => by cases h; rfl))
  have t5 := VTrace.step t4 (VStep.neutral (rebroadcastNeutral _ 1 (1, some 1) (by decide)))
  have idle : Signer.Follows (fun _ => Event.idle) := fun _ => trivial
  have run := follows' idle (fresh_start _ (SigningTraceEntry.selected_clean false (some 5) 0)) (inv_fresh _) t5
  refine ⟨entry_eq, _, _, _, t5, run.1, run.2.1, (project (inv_fresh _) t5).2,
    by decide, by decide, by decide, by decide, by decide, by decide, by decide, by decide,
    by decide, by decide, _, inv₃, by decide, by decide, ?_⟩
  exact timeout_bounded inv₃ rfl timeoutCall rfl

end Sumeragi.SigningTraceInvariantsWitness
