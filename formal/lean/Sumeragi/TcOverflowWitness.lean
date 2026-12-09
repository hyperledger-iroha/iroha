import Sumeragi.VerifierContractsWitness
import Sumeragi.TcOverflow

/-! # Compiled `on_verified_tc` calls in both branches

Every call below is a `CompiledVerifiedTcProgram.Call` whose `Reads` is proved, so its
`TcLink` comes from `CompiledVerifiedTc.link`; none of them assumes `TcLink` or `finite`.

* `normal`: the verifier-accepted TC `VerifierContractsWitness.rawTc` (view 3, carrying the
  PrepareQC `rawQc` of view 3, height 5) at Core view 3. It stores the TC, learns `rawQc`,
  forwards and advances to view 4; its `VStep` comes from `TcOverflow.compiled_vstep` with the
  TC's soundness (`den`, `tc_sound`), not from a `finite` premise about the model.
* `maxTc`: the same certificate at `view = u64::MAX`, which the compiled `verify_tc_inner`
  also accepts (`maxTc_ok`).
* `safe`: `maxTc` at Core view 5. The call learns `rawQc` and does not advance; `NoRaise`
  holds, the step keeps the invariant and is a `VStep`.
* `raising`: `maxTc` at Core view 0. The call stores the lock at view 3 above the view;
  `NoRaise` and the invariant fail, and the compiled `sign_timeout` of `on_tick` the model
  permits next signs `Timeout(0, hq = 3)`, which no signer record allows. -/
namespace Sumeragi.TcOverflowWitness

open CompiledSigningProgram CompiledSigningTraceProgram CompiledSigningTrace
open CompiledViewInvariantProgram CompiledViewInvariant
open CompiledVerifiedTcProgram (Call Effect effects)
open CompiledVerifiedTc (Reads LockObs lockOf advanceOf onQcOf_effects)
open TcOverflow (NoRaise Step)
open TcRouteBound (TcLink)
open SigningRefinement (View)
open VerifierContractsWitness (rawQc rawTc den tc_sound tc_ok v0 multi multiSign tmo entries hash0)
open RouteOrigin.Witness (backend)

/-- The observations of the `on_qc` call: not awaiting, Core height 5, no lock. -/
def obs : LockObs := ⟨false, 5, none, false⟩

/-- The `on_qc(rawQc, Tc)` input. -/
def lock : LockInput := lockOf rawQc obs

theorem lock_store : lockExit lock = .store := by decide

theorem lock_view : lock.candidate.view = 3 := rfl

/-! ## The normal branch -/

/-- `on_verified_tc(rawTc, false)` at view 3, not awaiting, no stored TC, another leader with
a key. -/
def normal : Call := ⟨rawTc, false, none, 3, false, true, true⟩

theorem normal_effects : effects normal = [.storeTc, .onQc rawQc, .send, .advance 4] := rfl

theorem normal_reads : Reads normal 3 (some lock) := ⟨rfl, ⟨obs, by rw [onQcOf_effects]; rfl⟩⟩

theorem normal_link : TcLink rawTc 3 (some lock) := CompiledVerifiedTc.link normal_reads

def normalStart : VState := ⟨freshSig none, 3⟩

/-- **The normal call's step**, from the program and the TC's soundness. -/
theorem normal_vstep :
    VStep normalStart (tcSegs (some lock) 3 normalStart.view false)
      ⟨tcSig (some lock) 3 normalStart.view false normalStart.sig, tcView 3 normalStart.view false⟩ :=
  TcOverflow.compiled_vstep normalStart false normal_reads den tc_sound (fun _ h => by cases h; rfl)
    (fun _ h _ => by cases h; rfl) (Or.inl (by decide))

/-- It advances to view 4, the compiled `advance_to` write. -/
theorem normal_advances : tcView 3 normalStart.view false = 4 ∧ advanceOf (effects normal) = some 4 :=
  ⟨rfl, by rw [normal_effects]; rfl⟩

/-- The same step from the compiled verifier's acceptance instead of soundness. -/
theorem normal_vstep_accepted :
    VStep normalStart (tcSegs (some lock) 3 normalStart.view false)
      ⟨tcSig (some lock) 3 normalStart.view false normalStart.sig, tcView 3 normalStart.view false⟩ :=
  TcRouteBound.verifiedTc_accepted normalStart 3 (some lock) false tc_ok normal_link
    (CompiledVerifiedTc.route normal_reads) (fun _ h => by cases h; rfl) (fun _ h _ => by cases h; rfl)
    (by decide)

/-! ## A verifier-accepted TC at `u64::MAX` -/

/-- `u64::MAX`. -/
def umax : UInt64 := 18446744073709551615

/-- The groups `verify_tc_inner` passes to `verify_aggregate_multi` for `maxTc`. -/
def groupsMax : List (List Nat × List UInt8) := [([0, 1, 2], [0])]

/-- `rawTc` at view `u64::MAX`: keys 0, 1, 2 reporting `hq = 3`, carrying `rawQc`. -/
def maxTc : CompiledTcVerifierProgram.TimeoutCert :=
  ⟨hash0, 0, hash0, 5, umax, entries, multiSign groupsMax, some rawQc⟩

theorem max_view : maxTc.view.toNat + 1 = 2 ^ 64 := rfl

theorem highCheck_maxTc : CompiledTcVerifierProgram.highCheck v0 backend maxTc true = .ok () := by
  unfold CompiledTcVerifierProgram.highCheck
  have hm : CompiledTcVerifierProgram.maxHq maxTc.entries = some 3 := by rfl
  rw [hm]
  simp only [maxTc]
  rw [if_neg (by simp [rawQc, VerifierContractsWitness.fx, CompiledVerifierProgram.epochEq]),
    if_neg (by simp [VerifierContractsWitness.qc_ok, CompiledVerifierProgram.isOk])]

/-- **The compiled `verify_tc` accepts a TC at `u64::MAX`.** -/
theorem maxTc_ok : CompiledTcVerifierProgram.verifyTcInner v0 backend multi tmo maxTc true = .ok () := by
  unfold CompiledTcVerifierProgram.verifyTcInner
  have hs : CompiledTcVerifierProgram.scan v0.members maxTc.view none [] maxTc.entries =
      .ok [(some 3, [0, 1, 2])] := by rfl
  have hg : CompiledTcVerifierProgram.tmoGroups tmo maxTc [(some 3, [0, 1, 2])] = groupsMax := by rfl
  rw [if_neg (by simp [maxTc, v0]), if_neg (by simp [maxTc, v0, CompiledVerifierProgram.epochEq]),
    if_neg (by decide), if_neg (by decide), hs]
  simp only [highCheck_maxTc, hg]
  simp [multi, maxTc]

/-- The model's TC view `u64::MAX`. -/
def tMax : View := ⟨2 ^ 64 - 1, by decide⟩

/-! ## The overflow branch, lock not above the view -/

/-- `on_verified_tc(maxTc, false)` at view 5. -/
def safe : Call := ⟨maxTc, false, none, 5, false, true, true⟩

theorem safe_effects : effects safe = [.storeTc, .onQc rawQc] := rfl

theorem safe_reads : Reads safe tMax (some lock) := ⟨rfl, ⟨obs, by rw [onQcOf_effects]; rfl⟩⟩

theorem safe_link : TcLink maxTc tMax (some lock) := CompiledVerifiedTc.link safe_reads

def safeStart : VState := ⟨freshSig none, 5⟩

theorem safe_noRaise : NoRaise safeStart (some lock) := by
  intro i hi _
  cases hi
  decide

/-- **The safe overflow call is the overflow step**, with no advance and no send. -/
theorem safe_step :
    Step safeStart (some lock) (tcSegs (some lock) tMax safeStart.view false)
        ⟨tcSig (some lock) tMax safeStart.view false safeStart.sig, tcView tMax safeStart.view false⟩ ∧
      advanceOf (effects safe) = none ∧ Effect.send ∉ effects safe :=
  TcOverflow.compiled_overflow safe_reads max_view safeStart false (fun _ h => by cases h; rfl)

theorem safe_inv :
    Inv ⟨tcSig (some lock) tMax safeStart.view false safeStart.sig, tcView tMax safeStart.view false⟩ :=
  (safe_step.1.inv_iff (fun _ h => by cases h)).mpr safe_noRaise

/-- It keeps the view and acquires the lock at view 3. -/
theorem safe_state :
    tcView tMax safeStart.view false = 5 ∧
      (tcSig (some lock) tMax safeStart.view false safeStart.sig).high = some lock.candidate := by
  refine ⟨TcOverflow.tcView_overflow rfl _ _, ?_⟩
  rw [TcOverflow.tcSig_overflow rfl]
  show lockHigh lock = some lock.candidate
  simp [lockHigh, lock_store]

theorem safe_vstep :
    VStep safeStart (tcSegs (some lock) tMax safeStart.view false)
      ⟨tcSig (some lock) tMax safeStart.view false safeStart.sig, tcView tMax safeStart.view false⟩ :=
  safe_step.1.vstep safe_noRaise

/-! ## The overflow branch, lock above the view -/

/-- `on_verified_tc(maxTc, false)` at view 0. -/
def raising : Call := ⟨maxTc, false, none, 0, false, true, true⟩

theorem raising_reads : Reads raising tMax (some lock) := ⟨rfl, ⟨obs, by rw [onQcOf_effects]; rfl⟩⟩

theorem raising_link : TcLink maxTc tMax (some lock) := CompiledVerifiedTc.link raising_reads

def raisingStart : VState := ⟨freshSig none, 0⟩

/-- The state after the call: the lock at view 3, the view still 0. -/
def raisingAfter : VState :=
  ⟨tcSig (some lock) tMax raisingStart.view false raisingStart.sig, tcView tMax raisingStart.view false⟩

theorem raising_step :
    Step raisingStart (some lock) (tcSegs (some lock) tMax raisingStart.view false) raisingAfter ∧
      advanceOf (effects raising) = none ∧ Effect.send ∉ effects raising :=
  TcOverflow.compiled_overflow raising_reads max_view raisingStart false (fun _ h => by cases h; rfl)

theorem raising_not_noRaise : ¬ NoRaise raisingStart (some lock) := by
  intro safe
  have := safe lock rfl lock_store
  exact absurd this (by decide)

theorem raising_breaks : ¬ Inv raisingAfter :=
  fun inv => raising_not_noRaise ((raising_step.1.inv_iff (fun _ h => by cases h)).mp inv)

/-- The `sign_timeout(view)` call of `on_tick` after the raising call: no record, no fence. -/
def tick : TimeoutInput :=
  ⟨0, none, none, none, ⟨false, some lock.candidate⟩, ⟨false, some lock.candidate⟩, true, true⟩

/-- **The signing-rule violation from a compiled, verifier-accepted TC.** After the raising
call the model permits the compiled `sign_timeout(0)` of `on_tick`, whose event is
`Timeout(0, hq = 3)`, and no signer record allows that event. -/
theorem raising_signs :
    (∃ s'', VStep raisingAfter [(timeoutSegEvent tick (siteArg .onTick raisingAfter.view 0),
        releasedOf (timeoutRun tick (siteArg .onTick raisingAfter.view 0)))] s'') ∧
      timeoutSegEvent tick (siteArg .onTick raisingAfter.view 0) = .timeout 0 (some 3) ∧
      ∀ r : Signer.Record, ¬ Signer.Allowed r (.timeout 0 (some 3)) := by
  refine ⟨⟨_, VStep.timeout raisingAfter .onTick 0 tick none false rfl rfl rfl rfl rfl
      (fun r hr => by cases hr)⟩, by decide, ?_⟩
  intro r allowed
  have := allowed.2.2
  simp [Signer.rank] at this

end Sumeragi.TcOverflowWitness
