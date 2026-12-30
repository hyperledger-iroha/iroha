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
* `dropped`: `maxTc` at Core view 0. The call is dropped whole (spec §6.7 rule 1): no
  `high_tc`, no lock step, no forward, no advance. It reads no lock input, so the lock of
  `rawQc` at view 3, which the handler stored above view 0 before the drop rule (and after
  which the model permitted a `sign_timeout(0)` with `hq = 3` that no signer record allows,
  `TcOverflow.s4_violation`), is not reachable from it; the step keeps the invariant and is
  a `VStep` with neither `finite` nor `NoRaise` assumed. -/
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

/-! ## The overflow branch: the call is dropped whole -/

/-- `on_verified_tc(maxTc, false)` at view 0, not awaiting, no stored TC. -/
def dropped : Call := ⟨maxTc, false, none, 0, false, true, true⟩

/-- **No effect**: no `high_tc` write, no `on_qc`, no forward, no advance. -/
theorem dropped_effects : effects dropped = [] := rfl

theorem dropped_highTc : CompiledVerifiedTcProgram.highTcAfter dropped = none := rfl

theorem dropped_reads : Reads dropped tMax none := ⟨rfl, ⟨obs, rfl⟩⟩

/-- **The call reads no lock input**: in particular not `lock`, the input of `rawQc` whose
store puts the lock at view 3 above view 0. -/
theorem dropped_no_lock : ¬ Reads dropped tMax (some lock) := fun r => by
  cases CompiledVerifiedTc.lock_overflow r max_view

def droppedStart : VState := ⟨freshSig none, 0⟩

/-- The call is the overflow step with no lock step, and neither advances nor sends. -/
theorem dropped_step :
    Step droppedStart none (tcSegs none tMax droppedStart.view false)
        ⟨tcSig none tMax droppedStart.view false droppedStart.sig, tcView tMax droppedStart.view false⟩ ∧
      advanceOf (effects dropped) = none ∧ Effect.send ∉ effects dropped :=
  TcOverflow.compiled_overflow dropped_reads max_view droppedStart false (fun _ h => by cases h)

/-- It changes nothing: no event, the same lock, the same view. -/
theorem dropped_state :
    tcSegs none tMax droppedStart.view false = [] ∧
      tcSig none tMax droppedStart.view false droppedStart.sig = droppedStart.sig ∧
      tcView tMax droppedStart.view false = droppedStart.view :=
  ⟨by rw [TcOverflow.tcSegs_overflow rfl]; rfl, by rw [TcOverflow.tcSig_overflow rfl]; rfl,
    TcOverflow.tcView_overflow rfl _ _⟩

theorem dropped_noRaise : NoRaise droppedStart none :=
  TcOverflow.compiled_noRaise dropped_reads max_view droppedStart

theorem dropped_inv :
    Inv ⟨tcSig none tMax droppedStart.view false droppedStart.sig, tcView tMax droppedStart.view false⟩ :=
  (dropped_step.1.inv_iff (fun _ h => by cases h)).mpr dropped_noRaise

/-- **The dropped call's step**, from the program alone: neither `finite` nor `NoRaise` is
assumed (`TcOverflow.compiled_overflow_vstep`). -/
theorem dropped_vstep :
    VStep droppedStart (tcSegs none tMax droppedStart.view false)
      ⟨tcSig none tMax droppedStart.view false droppedStart.sig, tcView tMax droppedStart.view false⟩ :=
  TcOverflow.compiled_overflow_vstep droppedStart false dropped_reads max_view (fun _ h => by cases h)

end Sumeragi.TcOverflowWitness
