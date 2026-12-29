import Sumeragi.CompiledRulesWitness

/-! # Restored-record evidence of `CompiledRules` on the four-validator setting

The settings `CompiledRulesWitness.B` and digests `CompiledRulesWitness.D` (four validators,
height 5). After a restart at height 5 (genesis 4, tip at height 4), `restore_round` receives
the record `xR`: the signed Prepare reservation of view 0 for `x`, the lock `rawQc` (the
Prepare QC of view 0), the recorded timeout of view 0 carrying it, the high TC `rawTc` of
view 0, no parent CommitQC (the tip is genesis) and no proposal. `xR` is the `Ok` value of the compiled `decode` (`xR_decodes`, under the checks that
accept every key and certificate), and the compiled `record_matches_tip` accepts it on the
`Core` view `coreR` (`tipR`), whose verifiers accept every certificate. The per-certificate
observations `QcBridge`/`TcBridge` are the compiled `verify_qc`/`verify_tc` results
`CompiledRulesWitness.qc_ok`/`tc_ok` and their reached aggregate calls.

Exercised: `RecordIn` (`rinR`); `Ev.lockRestored` (`lock_restored`, with `CLock.sound` and
`CLock.kind`); `Ev.recordedRestored` (`recorded_restored`, with `CRecorded.carried`) and
`Ev.recordedOwn` (`recorded_own`); `Ev.poolOwn` with the restored lock and reservation, and
`Ev.reachFresh`/`Ev.reachStep` (`reach_own`); `Ev.stepRestore` inside `Ev.cache`
(`cache_restored`: `enter_height`'s reset followed by `restore_round`'s insertions, covered);
`CWrite.restore` and `CHead` (`head_restored`). `Ev.poolRestored` with this record, and a
`Compiled` history whose run enters through `Entry.restored` with it, are in
`CompiledRulesRestoredWitness`. Not exercised: `CAccepted.resendRestored`, `FormedQc`. -/
namespace Sumeragi.CompiledRulesRestartWitness

open CompiledRules CompiledRulesWitness
open CompiledRecordCheck
open CompiledVerifierProgram CompiledTcVerifierProgram CompiledVerifier CompiledTcVerifier VerifierContracts
open VerifierContractsWitness (hash0)
open CompiledJustify.Example (C4)

/-- The record: the signed Prepare reservation of view 0 for `x` (the Prepare `run_witness`
signs at index 0, persisted before it was sent), lock `rawQc`, the timeout of view 0 carrying
it, the high TC `rawTc`. -/
def xR : SafetyRecord where
  instanceId := hash0
  epoch := 0
  epochContext := hash0
  key := 0
  height := 5
  parentCommitQc := none
  proposal := none
  proposalSignature := none
  prepare := some ⟨0, fx.blockHash, fx.result⟩
  prepareSignature := some 42
  timeout := some ⟨0, some rawQc⟩
  lock := some rawQc
  highTc := some rawTc
  alternateTc := none
  firstPrepare := none

/-- The checks that accept every key and certificate. -/
def chkAll : Checks := ⟨fun _ => true, fun _ => true, fun _ => true⟩

/-- **The record passes the compiled `check_consistency`.** -/
theorem xR_ok : checkConsistency chkAll xR = .ok () := by
  have here : PrepareHere chkAll xR rawQc := ⟨rfl, rfl, rfl, rfl, rfl, rfl⟩
  have tcHere : TcHere chkAll xR rawTc := ⟨rfl, rfl, rfl, rfl, rfl⟩
  refine (checkConsistency_ok_iff chkAll).mpr ⟨Or.inr rfl, Or.inl rfl, rfl, ?_, ?_, ?_, ?_, ?_, ?_⟩
  · intro qc h
    cases h
  · intro qc h
    cases h
    exact here
  · intro t h
    cases h
    exact tcHere
  · intro _ h; cases h
  · intro t h qc hq
    cases h
    cases hq
    exact ⟨here, by decide⟩
  · intro p h
    cases h

/-- **The compiled `decode` returns it** when its frame reads it and both signatures verify. -/
theorem xR_decodes :
    decode chkAll (fun _ : Nat => .ok xR) (fun _ => true) (fun _ => true) 0 = .ok xR := by
  simp [decode, xR_ok]

/-- The configuration of every height: the record's epoch, covering every height. -/
def cfgR : CompiledRestore.Cfg := ⟨epochNat 0 hash0, fun _ => true⟩

/-- The `Core` view after the restart: height 5, the tip at genesis height 4, verifiers and
signature checks that accept. -/
def coreR : CompiledRestore.CoreView SafetyRecord where
  crypto := ()
  instanceId := hashNat hash0
  genesis := 4
  height := 5
  cfg := cfgR
  tipHeight := 4
  tipHash := 0
  tipResult := 0
  config := fun _ => some cfgR
  verifyQc := fun _ _ => true
  verifyTc := fun _ _ => true
  prepareSigOk := fun _ => true
  proposalSigOk := fun _ => true
  consistent := fun _ => true

/-- **The compiled `record_matches_tip` accepts the record.** -/
theorem tipR : CompiledRestore.matchesTip coreR (toRestore xR) = true := by
  simp [CompiledRestore.matchesTip, CompiledRestore.roundVerify, toRestore, xR, coreR, cfgR]

/-- **The record `restore_round` received.** -/
theorem rinR : RecordIn B coreR xR := ⟨⟨chkAll, _, _, _, 0, xR_decodes⟩, tipR, rfl⟩

/-- The verifier observation of the lock: the compiled `verify_qc` accepts it and its
aggregate call was reached. -/
theorem qcBridge : RestoredRecordRules.QcBridge (qcSetting B) coreR rawQc :=
  fun _ _ _ => ⟨qc_ok, seen_rawQc⟩

/-- The verifier observation of the high TC. -/
theorem tcBridge : RestoredRecordRules.TcBridge (qcSetting B) (tcSetting B) coreR rawTc :=
  fun _ _ _ => ⟨tc_ok, seenTc⟩

/-! ## Item 2: the restored lock -/

/-- **A lock `restore_round` wrote** is compiled evidence (`Ev.lockRestored`). -/
theorem lock_restored : CLock B D rawQc := Ev.lockRestored rinR rawQc rfl qcBridge

theorem lock_restored_sound : CompiledJustify.QcSound H (toQC rawQc) := lock_restored.sound

theorem lock_restored_kind : rawQc.fields.kind = .prepare := lock_restored.kind

/-! ## Item 1: the restored reservation -/

/-- **The record's timeout as a reservation** (`Ev.recordedRestored`). -/
theorem recorded_restored : CRecorded B D (0, some rawQc) :=
  Ev.recordedRestored rinR ⟨0, some rawQc⟩ rfl (fun qc h => by cases h; exact qcBridge)

theorem recorded_restored_carried : CompiledTimeoutPool.RecordCarried H (0, some rawQc) :=
  recorded_restored.carried

/-- **A reservation stored by an earlier `sign_timeout(0)`** (`Ev.recordedOwn`): it carried
the restored lock. -/
theorem recorded_own : CRecorded B D (0, some rawQc) :=
  Ev.recordedOwn 0 (some rawQc) none (fun _ h => by cases h; decide) (fun _ h => by cases h; exact lock_restored)
    (fun _ h => by cases h) (fun _ h => by cases h)

/-! ## An own timeout after the restart

`sign_timeout(0)` with the restored lock and the restored reservation of view 0: the compiled
`build_timeout` returns the vote, and `timeout_insert` pools it. The lock's kind and soundness
come from `lock_restored`, the reservation's `RecordCarried` from `recorded_restored`. -/

/-- The signer answers the request for view 0 carrying a QC of view 0. -/
def sign0 (a : CompiledSigningProgram.TimeoutSignerArgs) : Option Nat :=
  if a.view.val = 0 ∧ a.message.hq.map Fin.val = some 0 then some 77 else none

def ctx0 : CompiledSigningProgram.TimeoutBuildContext := ⟨0, 0, 5⟩

def vote0 : CompiledSigningProgram.BuiltTimeoutVote Qc := ⟨0, 0, 5, 0, some rawQc, 0, 77⟩

def tv0 : CompiledFormTcProgram.TimeoutVote := ⟨hash0, 0, hash0, 5, 0, some rawQc, 0, 77⟩

theorem emitted0 :
    CompiledSigningProgram.buildTimeoutNormal CompiledTimeoutPool.qcView ctx0 ctx0 0 0 0 (some rawQc) sign0 =
      some vote0 := rfl

theorem logged0 : ∀ k, C4.members[0]? = some k → C4.Honest k →
    ∀ (a : CompiledSigningProgram.TimeoutSignerArgs) sig, sign0 a = some sig →
      ∃ s, timeoutLog C4 H k s = some (a.view.val, a.message.hq.map Fin.val) := by
  intro k _ honest a sig signed
  unfold sign0 at signed
  split at signed
  · rename_i h
    refine ⟨2, ?_⟩
    have hf : C4.faulty k = false := honest
    simp [timeoutLog, hf, H, ev, h.1, h.2]
  · cases signed

/-- **The own timeout step** (`Ev.poolOwn`). -/
theorem pool_own : Ev B D (.poolStep 0 (CompiledTimeoutPoolProgram.freshPool 4)
    (CompiledTimeoutPoolProgram.timeoutInsert (CompiledTimeoutPoolProgram.freshPool 4) tv0)) :=
  Ev.poolOwn 0 _ tv0 ctx0 0 0 0 (some rawQc) (some (0, some rawQc)) (some rawQc) sign0 vote0 emitted0 rfl
    ⟨rfl, rfl, rfl, rfl⟩ rfl rfl logged0 (fun _ h => by cases h; decide) (fun _ h => by cases h; exact lock_restored)
    (fun _ h => by cases h; rfl) (fun _ h => by cases h; exact recorded_restored)

/-- **The timeout pool after it**, reached from the fresh pool (`Ev.reachFresh`, `Ev.reachStep`). -/
theorem reach_own : CReach B D 0 (CompiledTimeoutPoolProgram.timeoutInsert (CompiledTimeoutPoolProgram.freshPool 4) tv0) :=
  Ev.reachStep 0 (Ev.reachFresh 0 4) pool_own

theorem reach_own_reach :
    CompiledTimeoutPool.Reach (qcSetting B) (tcSetting B) D B.verify B.vreached 0
      (CompiledTimeoutPoolProgram.timeoutInsert (CompiledTimeoutPoolProgram.freshPool 4) tv0) :=
  reach_own.reach

/-! ## Item 3: the cache's restore operation -/

/-- `restore_round`'s cache observations: the tip matched, the key signs, the lock's and the
high TC's digests, no parent CommitQC. -/
noncomputable def restoreCall : CompiledCertCacheProgram.RestoreCall :=
  ⟨true, true, some (D.digest (.qc (toQC rawQc))), none, some (D.digest (.tc tW))⟩

/-- **`restore_round`'s insertions** (`Ev.stepRestore`). -/
theorem step_restore : CStep B D (.restore restoreCall) :=
  Ev.stepRestore restoreCall rinR (fun _ h => ⟨rawQc, rfl, by cases h; rfl⟩) (fun _ h => by cases h; exact qcBridge)
    (fun _ h => by cases h) (fun _ h => ⟨rawTc, rfl, by cases h; rfl⟩) (fun _ h => by cases h; exact tcBridge) rfl

/-- **The cache after the restart**: `enter_height`'s reset, then `restore_round`. -/
theorem cache_restored :
    CCache B D (CompiledCertCacheProgram.run (CompiledCertCacheProgram.reset ⟨[], [], 0⟩ 8) [.restore restoreCall]) :=
  Ev.cache ⟨[], [], 0⟩ 8 [.restore restoreCall] (fun o m => by
    simp only [List.mem_singleton] at m
    subst m
    exact step_restore)

theorem cache_restored_covered :
    CompiledCertCache.Covered (CompiledJustify.Good D)
      (CompiledCertCacheProgram.run (CompiledCertCacheProgram.reset ⟨[], [], 0⟩ 8) [.restore restoreCall]) :=
  cache_restored.covered

/-! ## The restored `high_tc` -/

/-- **`restore_round`'s `high_tc` write** (`CWrite.restore`). -/
theorem write_restored : CWrite B D none (xR.highTc.map (CompiledTcVerifier.denote C4.members · true)) :=
  CWrite.restore none rinR (fun _ h => by cases h; exact tcBridge)

/-- The restored TC's head is a `CHead`, hence sound. -/
theorem head_restored : CHead B D tW.head := ⟨_, .step (.refl none) write_restored, rfl⟩

theorem head_restored_sound : OwnProposalJustified.SoundHead H tW.head := head_restored.sound

end Sumeragi.CompiledRulesRestartWitness
