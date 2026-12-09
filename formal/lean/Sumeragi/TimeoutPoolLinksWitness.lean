import Sumeragi.CompiledRulesRestoredWitness
import Sumeragi.EntryCases
import Sumeragi.TimeoutPoolLinks

/-! # The derived timeout pool constructors on the four-validator setting

The settings `CompiledRulesWitness.B`, the digests `CompiledRulesWitness.D` and the history
`CompiledRulesWitness.H` (four validators, height 5, every key's events `ev`).

* **The own step** (`pool_own'`, `recorded_own'`): `on_tick`'s `sign_timeout(0)` of
  `run_witness` at index 2, after the Prepare of view 0 and the lock `rawQc`. Its position
  (`at0`) is the state `s2` of the evidenced trace from the compiled fresh entry with
  `EStep.timeout`'s premises for `ti`; the call read a safety record without a timeout (`safety0`)
  and the lock `rawQc`. The compiled `build_timeout` returns
  `CompiledRulesRestartWitness.vote0` and `timeout_insert` receives
  `CompiledRulesRestartWitness.tv0`; the lock's evidence is the routed `on_qc` that stored it
  (`lock0_ev`). `carry0` is the carrier projection of the call.
* **The restored step** (`pool_restored'`): after key 0's restart through `Entry.restored` on
  `CompiledRulesRestartWitness.xR` (`CompiledRulesRestoredWitness`), `restore_round` rebuilds
  the timeout of view 0 carrying `rawQc` and pools `tv0`. The restart is the run of key 0
  (`restart0`, a `TimeoutPoolLinks.RestartRead`), whose durable read (`durableRead0`) gives
  `RestoredDurable`.
* The forms without evidence (`pool_ownV`, `recorded_ownV`, `pool_restoredV`) take `at0V` and
  `durableRead0`; the soundness cases `CompiledTimeoutLink.own_step` and `own_recorded` are
  `own_step0` and `own_recorded0`. -/
namespace Sumeragi.TimeoutPoolLinksWitness

open CompiledSigningProgram CompiledSigning CompiledSigningTraceProgram CompiledSigningTrace
open CompiledViewInvariant CompiledViewInvariantProgram
open CompiledRules TimeoutPoolLinks CompiledTimeoutLinkProgram CompiledTimeoutLink
open CompiledRulesWitness CompiledRulesRestartWitness
open CompiledVerifierProgram (Qc)
open CompiledRecordCheck (SafetyRecord RecordedTimeout)
open CompiledVerifier (toQC)
open CompiledRestoreView (toView)
open VerifierContractsWitness (hash0)
open CompiledJustify.Example (C4)

/-! ## The own step -/

/-- The safety record `sign_timeout(0)` read at entry: a record without a timeout. -/
def safety0 : Option SafetyRecord := some {xR with timeout := none}

/-- The identity fields `build_timeout` wrote. -/
def ids0 : PoolIds := ⟨hash0, 0, hash0⟩

/-- **The run's position of `sign_timeout(0)`**: the state `s2` after the Prepare and the lock,
reached from the compiled fresh entry. -/
theorem at0 : TimeoutAt B D (some rawQc) 0 := by
  have t2 := ETrace.step (ETrace.step (ETrace.start (B := B) (D := D) (base := fun _ => .idle) (cut := 0)
    (s₀ := s₀)) step0) step1
  exact TimeoutAt.intro entry t2 .onTick 0 ti rfl rfl rfl rfl rfl (fun r h => by cases h; rfl) rfl rfl

/-- The signing program's input `ti` observed the call. -/
theorem observes0 : Observes ti safety0 (some rawQc) 0 :=
  ⟨rfl, fun x h => by cases h; rfl, rfl⟩

/-- The carried QC, projected: the signing program carries the lock's candidate. -/
theorem carry0 : timeoutCarry ti (toView 0) = some (candOf (toQC rawQc)) := carry_proj observes0

theorem emitted0' :
    buildTimeoutNormal CompiledTimeoutPool.qcView ctx0 ctx0 0 0 (toView 0)
      (ownCarried (ownReserved safety0 0) (some rawQc)) (ownLoad (ownReserved safety0 0) [0]) sign0 = some vote0 :=
  rfl

theorem inserted0 :
    ownInserted (built ids0 ctx0 0 0 (ownCarried (ownReserved safety0 0) (some rawQc))
      (ownLoad (ownReserved safety0 0) [0]) (some 77)) = some tv0 :=
  rfl

/-- The trace event of the call is the pooled vote's: the Timeout of view 0 carrying view 0. -/
theorem event0 : timeoutEvent (toView 0) (timeoutCarry ti (toView 0)) = .timeout 0 (some 0) :=
  event_proj observes0 inserted0

/-- The lock `rawQc` was stored by the routed `on_qc(rawQc, Wire)` call that changed it. -/
theorem lock0_ev : CLock B D rawQc := Ev.lockStored rawQc j0 rfl j0_changed route_hit

/-- **`Ev.poolOwn'`**: the own timeout step from the compiled call at its position. -/
theorem pool_own' : Ev B D (.poolStep 0 (CompiledTimeoutPoolProgram.freshPool 4)
    (CompiledTimeoutPoolProgram.timeoutInsert (CompiledTimeoutPoolProgram.freshPool 4) tv0)) :=
  poolOwn' 0 _ tv0 0 safety0 (some rawQc) ids0 (some 77) ctx0 0 0 sign0 vote0 emitted0' inserted0 rfl rfl logged0
    at0 (fun _ h => by cases h; exact lock0_ev) (fun _ h => by cases h)

/-- **`Ev.recordedOwn'`**: the reservation `sign_timeout(0)` writes. -/
theorem recorded_own' : CRecorded B D (0, some rawQc) :=
  recordedOwn' 0 safety0 (some rawQc) at0 (fun _ h => by cases h; exact lock0_ev) (fun _ h => by cases h) [0]

/-- The lock's view bound at the position, derived. -/
theorem lockView0 : ∀ qc, some rawQc = some qc → qc.fields.view ≤ 0 := at0.lockView

/-- The position without evidence: `at0`'s view-invariant trace. -/
theorem at0V : TimeoutAtV (some rawQc) 0 := at0.toV

/-- **`poolOwnV`**: the own step from the position without evidence. -/
theorem pool_ownV : Ev B D (.poolStep 0 (CompiledTimeoutPoolProgram.freshPool 4)
    (CompiledTimeoutPoolProgram.timeoutInsert (CompiledTimeoutPoolProgram.freshPool 4) tv0)) :=
  poolOwnV 0 _ tv0 0 safety0 (some rawQc) ids0 (some 77) ctx0 0 0 sign0 vote0 emitted0' inserted0 rfl rfl logged0
    at0V (fun _ h => by cases h; exact lock0_ev) (fun _ h => by cases h)

/-- **`recordedOwnV`**: the reservation from the position without evidence. -/
theorem recorded_ownV : CRecorded B D (0, some rawQc) :=
  recordedOwnV 0 safety0 (some rawQc) at0V (fun _ h => by cases h; exact lock0_ev) (fun _ h => by cases h) [0]

/-- **`CompiledTimeoutLink.own_step`**: the soundness case of the own insertion, with the
lock's soundness from its evidence. -/
theorem own_step0 : CompiledTimeoutPool.PoolStep (qcSetting B) (tcSetting B) D B.verify B.vreached 0
    (CompiledTimeoutPoolProgram.freshPool 4)
    (CompiledTimeoutPoolProgram.timeoutInsert (CompiledTimeoutPoolProgram.freshPool 4) tv0) :=
  own_step _ tv0 0 safety0 (some rawQc) ids0 (some 77) ctx0 0 0 sign0 vote0 emitted0' inserted0 rfl rfl logged0
    at0V (fun _ h => by cases h; exact Ev.sound lock0_ev) (fun _ h => by cases h)

/-- **`CompiledTimeoutLink.own_recorded`**: the reservation `sign_timeout(0)` writes carries a
sound Prepare QC not above view 0. -/
theorem own_recorded0 : CompiledTimeoutPool.RecordCarried H (0, some rawQc) :=
  own_recorded 0 safety0 (some rawQc) at0V (fun _ h => by cases h; exact Ev.sound lock0_ev) (fun _ h => by cases h)
    [0]

/-! ## The restored step -/

open CompiledRulesRestoredWitness in
/-- Key 0's stream after the restart, traced from the restored entry `sR`. -/
theorem tracedR : Traced B D (RestartSigning.lost raw 5) 5 sR ev := by
  have tr := ETrace.step (ETrace.start (B := B) (D := D) (base := RestartSigning.lost raw 5) (cut := 5) (s₀ := sR))
    stepR
  refine fun _ => ⟨_, _, _, _, tr, fun t _ => ?_⟩
  match t with
  | 0 => decide
  | 1 => decide
  | 2 => decide
  | 3 => decide
  | 4 => decide
  | 5 => decide
  | k + 6 => exact etrace_idle_from (lost_idle raw 5) tr (k + 6) (by show 6 ≤ k + 6; omega)

open CompiledRulesRestoredWitness in
/-- **Key 0 restarted on `xR`**: `Entry.restored`'s premises of `entryR` (the record `recordR`
the compiled `take_restore` returned names `xR`) and the stream traced from the restored
entry. -/
theorem restart0 : RestartRead B D ev xR :=
  RestartRead.intro (denote := fun _ => xR) entry raw preRun 5 R inputsR cfg 5 envR recordR foundR coreR slotsR
    tipR.symm rinR.setting true true false (some 0) 0 σpre uncheckedCommit ctx ctx 0 0 sign summary
    (by rw [signals_eq]; exact CompiledRestoreView.reads_signalsOf _ _) (CompiledRestoreView.images_imageOf _ _ _)
    (by rw [signals_eq]; show Traced B D (RestartSigning.lost raw 5) 5 start ev; rw [start_eq]; exact tracedR)

/-- The restart is key 0's run. -/
theorem restart0_run : Run B D ev := restart0.run

theorem inserted_restored :
    restoreInserted xR.timeout (fun v q l => built ids0 ctx0 0 v q l (some 77)) true = some tv0 := rfl

/-- **`Ev.poolRestored'`**: `restore_round`'s pooled timeout, with `RestoredDurable` derived from
the restart. -/
theorem pool_restored' : Ev B D (.poolStep 0 (CompiledTimeoutPoolProgram.freshPool 4)
    (CompiledTimeoutPoolProgram.timeoutInsert (CompiledTimeoutPoolProgram.freshPool 4) tv0)) :=
  poolRestored' 0 _ tv0 rinR ⟨0, some rawQc, [0]⟩ rfl (fun _ h => by cases h; exact qcBridge) ids0 (some 77) true
    ctx0 ctx0 0 0 sign0 vote0 rfl inserted_restored rfl rfl
    (fun k mem _ => by
      obtain rfl : (0 : Nat) = k := Option.some.inj mem
      exact restart0)

/-- The durable prefix key 0 read, without evidence. -/
theorem durableRead0 : DurableRead ev xR := restart0.toDurable

/-- **`poolRestoredV`**: the restored step from the durable read without evidence. -/
theorem pool_restoredV : Ev B D (.poolStep 0 (CompiledTimeoutPoolProgram.freshPool 4)
    (CompiledTimeoutPoolProgram.timeoutInsert (CompiledTimeoutPoolProgram.freshPool 4) tv0)) :=
  poolRestoredV 0 _ tv0 rinR ⟨0, some rawQc, [0]⟩ rfl (fun _ h => by cases h; exact qcBridge) ids0 (some 77) true
    ctx0 ctx0 0 0 sign0 vote0 rfl inserted_restored rfl rfl
    (fun k mem _ => by
      obtain rfl : (0 : Nat) = k := Option.some.inj mem
      exact durableRead0)

/-- **The `record` observation is definitional for the decoded record's projection**: with
`Entry.restored`'s record tied to the decoded record `x` through `EntryCases.recOf`,
`DurableRead.record` holds by `rfl` (`RestartRead` has no `record` premise). -/
theorem record_recOf (x : SafetyRecord) : (EntryCases.recOf x).timeout = x.timeout.map reservationOf := rfl

/-- `durable`, derived for this instance. -/
theorem durable0 : CompiledTimeoutPool.RestoredDurable C4 H tv0 :=
  restored_durable (C := C4) (H := H) (me := 0) (x := xR) (rt := ⟨0, some rawQc, [0]⟩)
    (fun k mem _ => by
      obtain rfl : (0 : Nat) = k := Option.some.inj mem
      exact durableRead0)
    rfl rfl rfl rfl

end Sumeragi.TimeoutPoolLinksWitness
