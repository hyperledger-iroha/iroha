import Sumeragi.CompiledRulesRestartWitness

/-! # A `Compiled` history whose run enters through `Entry.restored`

The settings `CompiledRulesWitness.B`, the digests `CompiledRulesWitness.D` and the history
`CompiledRulesWitness.H` (four validators, height 5, every key's events `ev`). Key 0 crashes
and restarts; keys 1, 2 and 3 run `run_witness` from the fresh entry.

* **Before the crash** (`raw`, `preRun`): key 0 runs `run_witness`'s first four steps from the
  compiled fresh entry `CompiledRulesWitness.entry`: the Prepare of view 0 (index 0), the
  lock (index 1), the Timeout of view 0 carrying it (index 2) and `on_verified_tc(rawTc)`
  (indices 3 and 4). The store acknowledged the record `CompiledRulesRestartWitness.xR` after
  index 4 (`d = 5`), and the Prepare and the Timeout were released after the record holding
  their reservations was acknowledged (`driverInterface`, which gives `summary`).
* **The restart** (`entryR`, `Entry.restored` nested over `Entry.fresh`): `enter_height` on the
  restore branch from a stale signer state, where the compiled `take_restore` returns key 0's
  record `recordR` (`foundR`), which names `xR` (`slotsR`), then `restore_round` on `rR`, the
  fields of `xR` that `restore_round`'s generated program reads (`EntryCases.recOf`), with the
  signals the compiled entry passes (`signals_eq`). It resumes at view 1 (the TC's view
  plus one), installs the lock of view 0, rebuilds the Timeout of view 0 through the compiled
  `build_timeout`, and does not re-sign the Prepare of view 0, whose view is not the resumed
  view (`start_eq`). The same record's restored lock, timeout reservation, cache insertions and
  `high_tc` carry compiled evidence in `CompiledRulesRestartWitness` (`rinR`).
* **After the restart** (`stepR`): `try_prepare` at view 1 for the proposal `held1`, which
  `on_proposal` accepted through a hit on the high TC that `restore_round` put in the cache
  (`acceptedR`, against `CompiledRulesRestartWitness.cache_restored`): index 5.

Key 0's stream is again `ev`: the restart loses no durable event (`run_restored`). `KR` is the
compiled history; `rules KR` and `CompiledSafety.commitAgreement KR` apply.

Exercised: `Entry.restored` with `RestartSigning.Summarises` from a `DriverInterface`,
`CompiledRestoreView.Reads`/`Images`, `EStep.prepare` on the restored state with
`CAccepted.received` through a cache hit on the restored cache; `Ev.poolRestored` with a
`CompiledTimeoutPool.RestoredDurable` (`pool_restored`). -/
namespace Sumeragi.CompiledRulesRestoredWitness

open CompiledSigningProgram CompiledSigning CompiledSigningTraceProgram CompiledSigningTrace
open CompiledViewInvariant CompiledViewInvariantProgram CompiledRestoreView
open CompiledRules CompiledRulesWitness CompiledRulesRestartWitness
open CompiledRecordCheck (SafetyRecord)
open CompiledVerifier (toQC)
open CompiledJustify.Example (C4)
open SigningRefinement (View)

/-! ## The record `restore_round` reads -/

/-- `restore_round`'s reading of `xR`: the compiled projection `EntryCases.recOf` (the fields of
the generated `Rec` read from the generated `SafetyRecord`). -/
def rR : Rec := EntryCases.recOf xR

/-- It is the signed Prepare reservation of view 0 for `x`, the timeout of view 0 carrying the
lock of view 0 for `x`, that lock, and the TC of view 0. -/
theorem rR_eq : rR = ⟨none, some ⟨0, x⟩, some 42, some (0, some ⟨0, x⟩), some ⟨0, x⟩, some 0⟩ := rfl

/-- The record image `restore_round` installs (`safety := some(record)`). -/
def R : RecordImage := imageOf rR (some 0) 0

/-- The fence `timeout_view()` returns. -/
def tv : Option View := timeoutViewAfter rR

/-! ## Before the crash -/

/-- The pre-crash stream: `ev` up to index 4. -/
def raw : Nat → Event := RestartSigning.lost ev 5

/-- An evidenced trace from a base that is idle from its cut on is idle beyond its last stretch. -/
theorem etrace_idle_from {C : Committee} {H : History C} {B : Base C H} {D : CompiledJustify.Digests H}
    {base : Nat → Event} {cut : Nat} {s₀ : VState} {h : Nat → Event} {n : Nat} {s : VState}
    {rel : List (Event × Nat)} (idle : ∀ t ≥ cut, base t = .idle) (tr : ETrace B D base cut s₀ h n s rel) :
    ∀ t ≥ n, h t = .idle := by
  induction tr with
  | start => exact idle
  | step _ _ ih => exact extend_idle _ _ _ _ ih

theorem lost_idle (g : Nat → Event) (d : Nat) : ∀ t ≥ d, RestartSigning.lost g d t = .idle := by
  intro t le
  unfold RestartSigning.lost
  rw [if_neg (by omega)]

/-- **The pre-crash run**: `run_witness`'s first four steps from the compiled fresh entry. -/
theorem preRun : Traced B D (fun _ => .idle) 0 s₀ raw := by
  have t1 := ETrace.step (ETrace.start (B := B) (D := D) (base := fun _ => .idle) (cut := 0) (s₀ := s₀)) step0
  have t4 := ETrace.step (ETrace.step (ETrace.step t1 step1) step2) step3
  refine fun _ => ⟨_, _, _, _, t4, fun t _ => ?_⟩
  match t with
  | 0 => decide
  | 1 => decide
  | 2 => decide
  | 3 => decide
  | 4 => decide
  | k + 5 => exact (etrace_idle t4 (k + 5) (by show 5 ≤ k + 5; omega)).trans (lost_idle ev 5 (k + 5) (by omega)).symm

/-- The pre-crash releases: the Prepare of view 0 and the Timeout of view 0. -/
def rel₀ : List (Event × Nat) := [(.prepare 0 x, 0), (.timeout 0 (some 0), 2)]

/-- **The driver and store interface**: the store acknowledged `R` after index 4, it summarises
that prefix, and both releases come after it. -/
theorem driverInterface : RestartSigning.DriverInterface raw rel₀ [(5, R)] (some R) (fun _ => tv) := by
  refine ⟨Or.inl rfl, ?_, ?_, by simp, by simp⟩
  · intro d R' mem
    simp only [List.mem_singleton, Prod.mk.injEq] at mem
    obtain ⟨rfl, rfl⟩ := mem
    refine ⟨rfl, rfl, fun c hc => ?_, fun p hp => ?_⟩
    · obtain rfl : (⟨0, x⟩ : PrepareReservation.Vote) = c := Option.some.inj hc
      exact ⟨0, by omega, rfl⟩
    · obtain rfl : ((0 : Nat), some (0 : Nat)) = p := Option.some.inj hp
      exact ⟨2, by omega, rfl⟩
  · intro e k mem
    simp only [rel₀, List.mem_cons, Prod.mk.injEq, List.mem_nil_iff, or_false] at mem
    rcases mem with ⟨rfl, rfl⟩ | ⟨rfl, rfl⟩
    · exact ⟨5, R, by simp, by omega, rfl⟩
    · exact ⟨5, R, by simp, by omega, rfl⟩

theorem summary : RestartSigning.Summarises raw 5 R tv := (RestartSigning.interface_releases driverInterface rfl).1

/-! ## The restart -/

/-- `restore_round`'s control signals for `xR`: it matches the tip (`tipR`), the key signs, the
entry left view zero, there is no parent CommitQC. -/
def controls : CompiledEnter.RestoreSignals :=
  {«matches» := true, signer := true, parentQC := false, proposal := none, prepare := none,
   timeout := none, lock := none, highTc := none, oldView := 0, setB := false, signedPrepare := false,
   builtTimeout := true, recordedVote := false, highAfterPrepare := true, voteLive := false,
   timeoutLive := true, commitLive := true}

/-- `restore_round`'s signals, read from `rR`. -/
def s : CompiledEnter.RestoreSignals := signalsOf rR controls

/-- The `build_timeout` context and the signer's answer. -/
def ctx : TimeoutBuildContext := ⟨0, 0, 5⟩
def sign : TimeoutSignerArgs → Option Nat := fun _ => some 77

/-- The compiled restored entry, from the stale signer state `σpre` of height 4. -/
def start : VState :=
  RestoredViewInvariant.restoredEntry true true false (some 0) 0 σpre uncheckedCommit ctx ctx 0 0 sign R rR s

/-- The state after the restart: the record installed, the fence of view 0, the lock of view 0,
the rebuilt Timeout of view 0, no re-signed Prepare, view 1. -/
def sR : VState := ⟨RestartSigning.restoredSig R tv none (some (0, some 0)), 1⟩

theorem start_eq : start = sR := by
  rw [start, s, RestoredViewInvariant.restoredEntry_eq _ _ _ _ _ _ _ _ _ _ _ _ (reads_signalsOf _ _) rfl rfl rfl]
  rfl

/-! ### The compiled entry on the restore branch -/

/-- The record identity in key 0's slot: height 5. -/
def recordR : CompiledEnter.Record := ⟨5, 0⟩

/-- Key 0 holds it. -/
def keyR : CompiledEnter.Key := ⟨0, true, 0, false, some recordR⟩

/-- The restart's entry inputs: `CompiledRulesWitness.inputs` with key 0's slot holding `recordR`,
which matches the tip. -/
def inputsR : CompiledEnter.Inputs :=
  {inputs with
    probe := ⟨[keyR], [], fun _ => none, none, fun _ _ _ _ => false⟩
    matchesTip := fun _ => true}

/-- `restore_round`'s record reads are those of the witness (`signalsOf rR controls`). -/
def envR : CompiledEnter.Recovery Unit :=
  ⟨fun _ => s, fun _ => 0, fun _ _ rx => (rx, [])⟩

/-- **The compiled `take_restore` returns key 0's record.** -/
theorem foundR : (CompiledEnter.taken inputsR cfg 5).2.2 = some recordR := by decide

/-- The signals the compiled entry passes are the witness's. -/
theorem signals_eq : EntryCases.entrySignals inputsR cfg 5 envR recordR = s := by
  decide

/-- Key 0's slot names `xR`, which the compiled `decode` returned. -/
theorem slotsR : ∀ k ∈ inputsR.probe.rawKeys, ∀ r, k.restore = some r → EntryCases.Slot (fun _ => xR) r := by
  intro k mk r hr
  simp only [inputsR, List.mem_singleton] at mk
  subst mk
  cases hr
  exact ⟨⟨chkAll, _, _, _, 0, xR_decodes⟩, rfl⟩

/-- **The restored entry**, after the pre-crash run from the fresh entry: the record the compiled
`take_restore` returned (`foundR`) names `xR` (`slotsR`), whose tip check is the compiled
`record_matches_tip` (`tipR`). -/
theorem entryR : Entry B D (RestartSigning.lost raw 5) 5 start := by
  have e := Entry.restored entry raw preRun 5 R inputsR cfg 5 envR recordR foundR coreR (fun _ => xR) slotsR
    tipR.symm rinR.setting true true false (some 0) 0 σpre uncheckedCommit ctx ctx 0 0 sign summary
    (by rw [signals_eq]; exact reads_signalsOf _ _) (images_imageOf _ _ _)
  rw [signals_eq] at e
  exact e

theorem entryR' : Entry B D (RestartSigning.lost raw 5) 5 sR := start_eq ▸ entryR

/-! ## After the restart -/

/-- The cache after the restart: `enter_height`'s reset, then `restore_round`'s insertions of the
lock's and the high TC's digests (`CompiledRulesRestartWitness.cache_restored`). -/
noncomputable def cR : CompiledCertCacheProgram.Cache :=
  CompiledCertCacheProgram.run (CompiledCertCacheProgram.reset ⟨[], [], 0⟩ 8) [.restore restoreCall]

theorem tW_cached : D.digest (.tc tW) ∈ cR.set := by
  by_cases same : D.digest (.tc tW) = D.digest (.qc (toQC rawQc))
  · simp [cR, CompiledCertCacheProgram.run, CompiledCertCacheProgram.Op.apply,
      CompiledCertCacheProgram.restoreCache, restoreCall, CompiledCertCacheProgram.reset,
      CompiledCertCacheProgram.cacheCertQc, CompiledCertCacheProgram.insert, CompiledCertCacheProgram.hit,
      CompiledCertCacheProgram.setInsert, same]
  · simp [cR, CompiledCertCacheProgram.run, CompiledCertCacheProgram.Op.apply,
      CompiledCertCacheProgram.restoreCache, restoreCall, CompiledCertCacheProgram.reset,
      CompiledCertCacheProgram.cacheCertQc, CompiledCertCacheProgram.insert, CompiledCertCacheProgram.hit,
      CompiledCertCacheProgram.setInsert, same]

/-- `on_proposal`'s `verify_tc_cached(rawTc)` after the restart: a hit on the high TC that
`restore_round` inserted; the verifier is not run. -/
noncomputable def tcHit : CompiledCertCacheProgram.TcCall :=
  ⟨false, 5, 5, 0, 0, D.digest (.tc tW), some (D.digest (.qc (toQC rawQc))), false, false⟩

theorem tcHit_ok : (CompiledCertCacheProgram.verifyTcCached tcHit cR).1 = prop1.verified := by
  simp [CompiledCertCacheProgram.verifyTcCached, tcHit, CompiledCertCacheProgram.hit, tW_cached, prop1]

/-- **The held proposal after the restart**, accepted by `on_proposal` through the restored
cache (`CAccepted.received` against `cache_restored`). -/
theorem acceptedR : CAccepted B D held1 :=
  CAccepted.received prop1_accepts tW rfl cR cache_restored tcHit rfl rfl (fun h => by cases h)
    (fun h => by cases h) tcHit_ok rfl (by intro a h; cases h)

/-- `try_prepare`'s record input on the restored state. -/
def baseR : RecordInput := {base1 with safety := sR.sig.safety, high := sR.sig.high}

def preparedR : RecordResult × List VoteEffect := (runPrepareCast controls1 baseR).getD (⟨none, [], none⟩, [])

def sR1 : VState :=
  ⟨{sR.sig with safety := preparedR.1.safety,
                mine := {sR.sig.mine with prepare := preparedR.1.vote.or sR.sig.mine.prepare}}, sR.view⟩

/-- **Index 5: the Prepare at view 1 after the restart**, with the held proposal accepted
through the restored cache as evidence. -/
theorem stepR : EStep B D sR
    [(prepareEvent (sR.sig.safety.bind (·.prepare)) c1, preparedR.1.vote.toList.map voteEvent)] sR1 :=
  EStep.prepare sR controls1 baseR 0 c1 preparedR.1 preparedR.2 rfl rfl rfl (by decide) rfl
    (fun _ => ⟨held1, none, acceptedR, rfl, rfl⟩)

/-- **Key 0's history is the stream of the restored run.** -/
theorem run_restored : Run B D ev := by
  have tr := ETrace.step (ETrace.start (B := B) (D := D) (base := RestartSigning.lost raw 5) (cut := 5) (s₀ := sR))
    stepR
  refine ⟨_, _, _, entryR', fun _ => ⟨_, _, _, _, tr, fun t _ => ?_⟩⟩
  match t with
  | 0 => decide
  | 1 => decide
  | 2 => decide
  | 3 => decide
  | 4 => decide
  | 5 => decide
  | k + 6 => exact etrace_idle_from (lost_idle raw 5) tr (k + 6) (by show 6 ≤ k + 6; omega)

/-! ## `restore_round`'s rebuilt Timeout in the pool

`restore_round` rebuilds the Timeout of view 0 from `xR`'s timeout (the compiled
`build_timeout`, `CompiledRulesRestartWitness.emitted0`) and `timeout_insert` pools it
(`Ev.poolRestored`). Its `RestoredDurable` premise holds: the record image summarises key 0's
history up to index 4 and the rebuilt Timeout is the record's reservation. -/

/-- The record image summarises key 0's history `ev` up to index 4. -/
theorem summary_ev : RestartSigning.Summarises ev 5 R tv := by
  refine ⟨rfl, rfl, fun c hc => ?_, fun p hp => ?_⟩
  · obtain rfl : (⟨0, x⟩ : PrepareReservation.Vote) = c := Option.some.inj hc
    exact ⟨0, by omega, rfl⟩
  · obtain rfl : ((0 : Nat), some (0 : Nat)) = p := Option.some.inj hp
    exact ⟨2, by omega, rfl⟩

/-- **`RestoredDurable` for the rebuilt Timeout.** -/
theorem durable : CompiledTimeoutPool.RestoredDurable C4 H tv0 := by
  intro k member _
  obtain rfl : (0 : Nat) = k := Option.some.inj member
  refine ⟨5, R, tv, none, summary_ev, ⟨fun _ h => (by cases h), fun p hp => ?_⟩⟩
  obtain rfl := Option.some.inj hp
  rfl

/-- **`restore_round`'s pooled Timeout** (`Ev.poolRestored`). -/
theorem pool_restored : Ev B D (.poolStep 0 (CompiledTimeoutPoolProgram.freshPool 4)
    (CompiledTimeoutPoolProgram.timeoutInsert (CompiledTimeoutPoolProgram.freshPool 4) tv0)) :=
  Ev.poolRestored 0 _ tv0 rinR ⟨0, some rawQc⟩ rfl (fun _ h => by cases h; exact qcBridge) ctx0 ctx0 0 0 0 sign0
    vote0 emitted0 rfl ⟨rfl, rfl, rfl, rfl⟩ rfl rfl durable

/-- The timeout pool after it, reached from the fresh pool. -/
theorem reach_restored :
    CReach B D 0 (CompiledTimeoutPoolProgram.timeoutInsert (CompiledTimeoutPoolProgram.freshPool 4) tv0) :=
  Ev.reachStep 0 (Ev.reachFresh 0 4) pool_restored

theorem reach_restored_reach :
    CompiledTimeoutPool.Reach (qcSetting B) (tcSetting B) D B.verify B.vreached 0
      (CompiledTimeoutPoolProgram.timeoutInsert (CompiledTimeoutPoolProgram.freshPool 4) tv0) :=
  reach_restored.reach

/-! ## The compiled history and the safety corollaries -/

/-- **The compiled history**: key 0 runs `run_restored`, the other keys `run_witness`. -/
noncomputable def KR : Compiled C4 H := ⟨B, D, fun p _ => if p = 0 then run_restored else run_witness⟩

/-- `signing`, derived. -/
theorem signing_restored : ∀ p, C4.Honest p → Signer.Follows (H.events p) := (rules KR).signing

/-- `justified`, derived, at key 0's Prepare of view 1 after the restart. -/
theorem justified_restored : ∃ tc : HonestTimeoutCert H 0, ∀ u y, tc.high = some (u, y) → x = y :=
  by
    obtain ⟨tc, high⟩ := CompiledJustify.verifyTc_sound (T := tcOf B) (t := tW) (i := tcHit)
      cache_restored.covered rfl rfl (fun h => by cases h) (fun h => by cases h) rfl tcHit_ok
    refine ⟨tc, fun u y hy => ?_⟩
    rw [high] at hy
    exact (Prod.mk.inj (Option.some.inj hy)).2

theorem justified_event_restored :
    ∃ tc : HonestTimeoutCert H 0, ∀ u y, tc.high = some (u, y) → x = y ∨ HonestOverride H 0 u y.blockHash :=
  (rules KR).justified 0 rfl 5 0 x rfl

/-- **`CompiledSafety.commitAgreement` applied to the instance.** -/
theorem commit_agreement_restored {v w : Nat} {a b : Value} (left : HonestCommitQC H v a)
    (right : HonestCommitQC H w b) : a = b :=
  CompiledSafety.commitAgreement KR left right

end Sumeragi.CompiledRulesRestoredWitness
