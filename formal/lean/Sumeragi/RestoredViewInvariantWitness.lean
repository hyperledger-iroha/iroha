import Sumeragi.RestoredViewInvariant

/-!
# A four-validator restart at view 1 with a restored lock from view 0

One key (member 0 of a four-validator committee) at height 3. The committee size enters
only through certificates, which this layer takes as observations.

* Before the crash (`base`): the key reserves and signs Prepare `x` at view 0 (index 0),
  learns the formed PrepareQC for `x` at view 0 (index 1) and signs a Timeout for view 0
  carrying that lock's view (index 2). A TC for view 0 forms. The store acknowledges the
  record after index 2 (`d = 3`) and the Prepare and Timeout are released
  (`DriverInterface`, as `RestartSigning.driverInterface_instance`).
* The node restarts. The compiled entry (`restoredEntry`: `enter_height` on the restore
  branch from a stale state, then `restore_round`) resumes at view 1
  (`resume_view`: the TC's view plus one), installs the lock from view 0, rebuilds the
  Timeout for view 0 through the compiled `build_timeout`, and does not re-sign the
  Prepare (its view is not the resumed view). `Inv` is not vacuous: lock view 0 < view 1.
* After the restart the key signs Prepare `x` at view 1 (`try_prepare`) and an
  `on_tick` Timeout for view 1 carrying the lock's view. `entered_restored_follows`
  applies: the whole history follows the signer rule.
* `resentInstance`: a record whose signed reservation is of the resumed view takes
  `record_vote`'s cached branch at `restart.rs:352` with the three hypotheses
  discharged (`resent_call`).
-/

namespace Sumeragi.RestoredViewInvariantWitness

open CompiledSigningProgram CompiledSigning CompiledSigningTrace CompiledSigningTraceProgram
open CompiledViewInvariant CompiledViewInvariantProgram RestartSigning CompiledRestoreView
open RestoredViewInvariant
open SigningRefinement (View)

def x : Value := ⟨7, 11⟩

/-- The pre-crash stream at height 3. -/
def base (t : Nat) : Event :=
  if t = 0 then .prepare 0 x else if t = 1 then .learn 0 x else if t = 2 then .timeout 0 (some 0) else .idle

theorem base_follows : Signer.Follows base := by
  intro t
  match t with
  | 0 => simp [base, Signer.Allowed, Signer.before]
  | 1 => simp [base, Signer.Allowed]
  | 2 => simp [base, Signer.Allowed, Signer.before, Signer.update, Signer.rank]
  | t + 3 => simp [base, Signer.Allowed]

/-- The record `restore_round` reads: the signed Prepare reservation and the Timeout for
view 0, the lock for `x` at view 0, the TC for view 0. -/
def r : Rec := ⟨none, some ⟨0, x⟩, some 42, some (0, some ⟨0, x⟩), [0], some ⟨0, x⟩, some 0⟩

def R : RecordImage := imageOf r (some 0) 0

def tv : Option View := timeoutViewAfter r

/-- The pre-crash releases: the Prepare and the Timeout. -/
def rel₀ : List (Event × Nat) := [(.prepare 0 x, 0), (.timeout 0 (some 0), 2)]

theorem driverInterface :
    DriverInterface base rel₀ [(3, R)] (some R) (fun _ => some 0) := by
  refine ⟨Or.inl rfl, ?_, ?_, by simp, by simp⟩
  · intro d R' mem
    simp at mem
    obtain ⟨rfl, rfl⟩ := mem
    refine ⟨rfl, rfl, fun c hc => ⟨0, by omega, ?_⟩, fun p hp => ⟨2, by omega, ?_⟩⟩
    · simp [R, imageOf, r] at hc; subst hc; rfl
    · simp [R, imageOf, r, reservedViews] at hp; subst hp; rfl
  · intro x k mem
    simp [rel₀] at mem
    rcases mem with ⟨rfl, rfl⟩ | ⟨rfl, rfl⟩
    · exact ⟨3, R, by simp, by omega, rfl⟩
    · exact ⟨3, R, by simp, by omega, rfl⟩

theorem summary : Summarises base 3 R tv := (interface_releases driverInterface rfl).1

/-- The control signals of `restore_round` for this record: it matches the tip, the key
signs, the entry left view zero. -/
def controls : CompiledEnter.RestoreSignals :=
  {«matches» := true, signer := true, parentQC := true, proposal := none, prepare := none,
   timeout := none, lock := none, highTc := none, oldView := 0, setB := false, signedPrepare := false,
   builtTimeout := true, recordedVote := false, highAfterPrepare := true, voteLive := false,
   timeoutLive := true, commitLive := true}

/-- `restore_round`'s signals for this record. -/
def s : CompiledEnter.RestoreSignals := signalsOf r controls

/-- The `build_timeout` context and the signer's answer. -/
def ctx : TimeoutBuildContext := ⟨1, 2, 3⟩
def sign : TimeoutSignerArgs → Option Nat := fun _ => some 77

/-- A stale signer state of the previous height. -/
def σpre : Sig := ⟨none, some 4, some ⟨2, x⟩, {timeout := some (4, none)}⟩

/-- The compiled restored entry. -/
def start : VState := restoredEntry true true false (some 5) 0 σpre uncheckedCommit ctx ctx 0 0 sign R r s

def s₀ : VState := ⟨restoredSig R tv none (some (0, some 0)), 1⟩

theorem start_eq : start = s₀ := by
  rw [start, s, restoredEntry_eq _ _ _ _ _ _ _ _ _ _ _ _ (reads_signalsOf _ _) rfl rfl rfl]
  rfl

/-- `Inv` at the restart is not vacuous: the lock is from view 0, the view is 1. -/
theorem restart_view : s₀.view = 1 ∧ s₀.sig.high = some ⟨0, x⟩ ∧ Inv s₀ :=
  ⟨rfl, rfl, start_eq ▸ restoredEntry_inv _ _ _ _ _ _ _ _ _ _ _ _ (reads_signalsOf _ _)
    (images_imageOf _ _ _) rfl rfl rfl⟩

/-- `try_prepare` for `x` at view 1 after the restart. -/
def prepControls : PrepareInput := {
  view := 1, timeout := some 0, previous := none, cached := none, signer := some 0
  hasSafety := true, mine := false, proposal := some (1, 7), body := fun _ => true
  execution := fun _ => none, certified := fun _ => [], inSetA := fun _ => true
  stage := 0, ready := none, now := 5 }

def prepBase : RecordInput := {uncheckedCommit with
  data := ⟨.prepare, 1, 2, 3, ⟨1, x⟩⟩
  safety := some R
  high := some ⟨0, x⟩
  execution := fun _ => some (some 8)
  resultOf := fun _ => 11
  signPrepare := fun _ _ _ _ => some 43}

def prepared : RecordResult × List VoteEffect :=
  (runPrepareCast prepControls prepBase).getD (⟨none, [], none⟩, [])

/-- `on_tick`'s `sign_timeout(view)` at view 1: the fence is the restored one (view 0), the
record's reservation is the restored Timeout for view 0. -/
def tickCall : TimeoutInput :=
  ⟨1, some 0, some (0, some ⟨0, x⟩), some 0, ⟨true, some ⟨0, x⟩⟩, ⟨true, some ⟨0, x⟩⟩, true, true⟩

theorem fourValidators :
    ∃ h n st rel, VTrace (lost base 3) 3 start h n st rel ∧ n = 5 ∧
      Signer.Follows h ∧ Signer.before h n = proj st.sig ∧ Inv st ∧
      (∀ u < 3, h u = base u) ∧
      h 3 = .prepare 1 x ∧ h 4 = .timeout 1 (some 0) ∧
      (Event.prepare 1 x, 3) ∈ rel ∧ (Event.timeout 1 (some 0), 4) ∈ rel ∧
      st.view = 1 ∧ st.sig.high = some ⟨0, x⟩ := by
  have t1 := VTrace.step (VTrace.start (base := lost base 3) (cut := 3) (s₀ := s₀))
    (VStep.neutral (Neutral.prepare s₀.sig prepControls prepBase 0 ⟨1, x⟩ prepared.1 prepared.2
      rfl rfl rfl (by decide) rfl))
  have t2 := VTrace.step t1 (VStep.timeout _ .onTick 0 tickCall none false rfl rfl rfl rfl rfl
    (fun r' hr => by
      have e : (prepared.1.safety).map (·.timeout) = some (some (0, some 0)) := by decide
      change prepared.1.safety = some r' at hr
      rw [hr] at e
      simp only [Option.map_some, Option.some.injEq] at e
      rw [e]; rfl))
  rw [← start_eq] at t2
  have run := entered_restored_follows true true false (some 5) 0 σpre uncheckedCommit ctx ctx 0 0 sign
    base_follows summary (reads_signalsOf _ _) (images_imageOf _ _ _) rfl rfl rfl t2
  refine ⟨_, _, _, _, t2, rfl, run.1, run.2.1, run.2.2.2.2, run.2.2.2.1, by decide, by decide,
    by decide, by decide, by decide, by decide⟩

/-! ## The re-signed Prepare at `restart.rs:352` -/

/-- A record whose signed Prepare reservation is of the resumed view 1. -/
def r' : Rec := ⟨none, some ⟨1, x⟩, some 42, none, [], some ⟨0, x⟩, some 0⟩

def R' : RecordImage := imageOf r' (some 0) 0

def s' : CompiledEnter.RestoreSignals := signalsOf r' controls

theorem resentInstance :
    resent s' = true ∧
      compiledVote uncheckedCommit R' (timeoutViewAfter r') none σpre s' r' =
        some ⟨{uncheckedCommit.data with phase := .prepare, candidate := ⟨1, x⟩}, 0, 42⟩ ∧
      Restored R' (compiledVote uncheckedCommit R' (timeoutViewAfter r') none σpre s' r') none := by
  refine ⟨by decide, ?_, ?_⟩
  · obtain ⟨c, sig, hk, -, hs, call, -⟩ :=
      resent_call (tv := timeoutViewAfter r') (bt := none) (σ := σpre) uncheckedCommit
        (reads_signalsOf r' controls) (images_imageOf r' (some 0) 0) (by decide)
    have hc : c = ⟨1, x⟩ := by simp [prepareKept, r'] at hk; exact hk.1.symm
    have hsig : sig = 42 := by simp [imageOf, r'] at hs; exact hs.symm
    subst hc hsig
    simp only [s', compiledVote, show resent (signalsOf r' controls) = true by decide, ite_true, hk,
      Option.bind_some, R', call]
    rfl
  · exact compiled_restored uncheckedCommit (reads_signalsOf r' controls) (images_imageOf r' (some 0) 0)
      (timeoutViewAfter r') σpre ctx ctx 0 0 (fun _ => none)

end Sumeragi.RestoredViewInvariantWitness
