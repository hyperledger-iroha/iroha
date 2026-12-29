import Sumeragi.CompiledIntakeCache

/-! # Four validators: a wire QC misses the compiled cache, then hits it

The committee, history, domain and state of `CompiledRouteAgreement.Witness`. The `Core` holds
one configuration, for height 1 (epoch 7, the four keys, covering height 1); the compiled QC
carries the bitmap `[13]` (keys 0, 2 and 3) and digest 27. After `enter_height`'s reset the first
arrival misses the cache, passes the compiled `verify_qc` and is inserted; it is installed by
`Intake'.wire` with the cache history of the empty run. The second arrival of the same QC hits
the cache, without a verifier call, and is installed with the cache history of the one-operation
run, whose insertion `admits_qc` justifies. The two installations agree (`agreement'`). Every
aggregate event counts as reached, as in the base witness. -/
namespace Sumeragi.CompiledIntakeCacheWitness
open CompiledIntakeCache
open CompiledCertCacheProgram (Cache Op verifyQcCached)
open CompiledVerifierProgram (Qc)
open CompiledVerifier (toQC packetOf)
open CompiledRouteAgreement.Witness (committee fields packet dom backend env live history log original recorded)

/-- The configuration of height 1. -/
def cfg : CompiledIntakeCache.Cfg := ⟨7, .replicate 32 2, [2, 4, 8, 16], (· == 1)⟩

def reads : Reads where
  instanceId := .replicate 32 1
  config := fun k => if k == 1 then some cfg else none
  cfg := cfg
  agg := backend
  digest := fun _ => 27

/-- The compiled QC: the base witness's fields, bitmap `[13]`, signature 19. -/
def qc : Qc := ⟨fields, [13], 19⟩

theorem packet_eq : packetOf committee qc 27 = packet := by
  have ones : CertificateBitmap.ones [13] = [0, 2, 3] := by decide
  have shaped : CertificateBitmap.wellFormed committee.members.length [13] = true := by decide
  show CertificateBitmap.packet committee fields [13] 19 27 = packet
  simp only [CertificateBitmap.packet, ones, shaped]
  rfl

/-- Digest 27 is the QC; every other digest is a TC. -/
def labels : Labels where
  label x := if x = 27 then .qc packet.qc 27 else .tc x
  hash x := by
    by_cases same : x = 27
    · simp [same, RouteCertificate.Entry.hash]
    · simp [same, RouteCertificate.Entry.hash]

def start : Cache := ⟨[], [], 0⟩

/-- The cache after `enter_height`'s `reset` (capacity `4 n = 16`). -/
def entered : Cache := CompiledCertCacheProgram.reset start 16

/-- The first arrival's `verify_qc_cached` call. -/
def ops : List Op := [.qc (reads.qcCall qc)]

/-- The cache after the first arrival. -/
def afterFirst : Cache := CompiledCertCacheProgram.run entered ops

theorem schedules : reads.Schedules committee dom dom.height := by
  intro c found
  have one : dom.height = 1 := rfl
  rw [one] at found
  cases found
  exact ⟨rfl, by decide, by decide⟩

theorem bound : committee.members.length ≤ 1024 := by decide

theorem bindsQ : labels.Bound reads qc := by
  show labels.label 27 = .qc (toQC qc) 27
  have same : toQC qc = packet.qc := by rw [← packet_eq]; rfl
  simp [labels, same]

theorem logOrigin : ∃ l, RouteOrigin.HonestOrigin committee dom reads.agg l (fun _ _ _ => True) ∧
    VoteAuthentication.Recorded history dom l :=
  ⟨log, RouteOrigin.honestOrigin_of_original _ original, recorded⟩

/-- **The first arrival misses the cache.** -/
theorem first_miss : (CompiledCertCacheProgram.hit entered 27).1 = false := by decide

/-- The compiled `verify_qc` accepts the QC under the configuration of height 1. -/
theorem first_verified : CompiledVerifierProgram.isOk
    (CompiledVerifierProgram.verifyQc (reads.verifier cfg) reads.agg qc) = true := by
  have fits : reads.Fits committee dom cfg := ⟨rfl, by decide, by decide⟩
  rw [verify_eq reads fits bound qc 27, packet_eq]
  decide

/-- **The first arrival is verified and inserted.** -/
theorem first_inserted : (verifyQcCached (reads.qcCall qc) entered).1 = true ∧
    (verifyQcCached (reads.qcCall qc) entered).2.set = [27] := by
  have call : reads.qcCall qc =
      { active := true, qcEpoch := epochId 7 (.replicate 32 2), activeEpoch := epochId 7 (.replicate 32 2),
        covers := true, digest := 27, config := true, verified := true } := by
    unfold Reads.qcCall
    have found : reads.config qc.fields.height = some cfg := rfl
    rw [found]
    simp only [first_verified]
    rfl
  rw [call]
  decide

theorem afterFirst_set : afterFirst.set = [27] := first_inserted.2

/-- **The second arrival hits the cache.** -/
theorem second_hit : (CompiledCertCacheProgram.hit afterFirst 27).1 = true := by
  rw [CompiledCertCache.hit_fst, afterFirst_set]
  decide

theorem second_accepted : (verifyQcCached (reads.qcCall qc) afterFirst).1 = true := by
  rw [verdict reads labels afterFirst qc schedules bound]
  have active : (reads.config qc.fields.height).isSome = true := rfl
  have hit : RouteCertificate.hit (labels.cache afterFirst) packet = true := by
    rw [hit_cache, afterFirst_set]
    decide
  show (reads.validator labels afterFirst : RouteCertificate.Validator committee dom).cached _
    (packetOf committee qc 27) = true
  rw [packet_eq, active]
  unfold RouteCertificate.Validator.cached RouteCertificate.Validator.accept
  have covers : (reads.validator labels afterFirst : RouteCertificate.Validator committee dom).covers
      packet.qc.fields.height = true := rfl
  have cache : (reads.validator labels afterFirst : RouteCertificate.Validator committee dom).cache =
      labels.cache afterFirst := rfl
  rw [covers, cache, hit]
  simp [CompiledRouteAgreement.Witness.dom]

/-- Node A installs the QC on its first arrival, from `Wire` through `on_current`'s `on_qc`. -/
theorem firstIntake : Intake' history dom env live (toQC qc) (CommitInstall.install env live (toQC qc)) :=
  .wire reads labels start 16 [] qc (fun _ _ _ => True) logOrigin trivial bindsQ schedules bound
    (fun _ _ _ _ _ => trivial) .onCurrent .wire (by decide) (by decide) .qc (by decide) false 1 rfl
    (by rw [show CompiledCertCacheProgram.run (CompiledCertCacheProgram.reset start 16) [] = entered from rfl,
      first_inserted.1]; decide)

/-- Node B installs the same QC on its second arrival, from the cache. -/
theorem secondIntake : Intake' history dom env live (toQC qc) (CommitInstall.install env live (toQC qc)) :=
  .wire reads labels start 16 ops qc (fun _ _ _ => True) logOrigin
    ⟨admits_qc reads labels entered qc logOrigin schedules bound bindsQ (fun _ _ _ _ _ => trivial), trivial⟩
    bindsQ schedules bound (fun _ _ _ _ _ => trivial) .onCurrent .wire (by decide) (by decide) .qc (by decide)
    false 1 rfl (by rw [show CompiledCertCacheProgram.run (CompiledCertCacheProgram.reset start 16) ops = afterFirst
      from rfl, second_accepted]; decide)

/-- The two installations agree. -/
theorem agree : (CommitInstall.install env live (toQC qc)).tip.value =
    (CommitInstall.install env live (toQC qc)).tip.value :=
  agreement' CompiledRouteAgreement.Witness.rules.honestMember firstIntake secondIntake

/-! ## The sync route: a miss verified by the sync loop's own verifier call -/

def syncReads : CompiledIntake.SyncReads where
  awaiting := false
  halted := false
  height := 1
  tipHeight := 0
  present := true
  parentHash := 7
  tipHash := 7
  parentResult := 9
  tipResult := 9
  cached := false
  headerEpoch := epochId 7 (.replicate 32 2)
  configEpoch := epochId 7 (.replicate 32 2)
  verified := true
  held := true

theorem syncCall : SyncCall reads entered qc syncReads where
  cached := by decide
  verified := fun _ => first_verified.symm
  configEpoch := rfl

/-- Node C installs the QC from its sync buffer after `enter_height`. -/
theorem syncIntake : Intake' history dom env live (toQC qc) (CommitInstall.install env live (toQC qc)) :=
  .buffered reads labels start 16 [] qc (fun _ _ _ => True) logOrigin trivial bindsQ schedules bound rfl
    (fun _ _ _ _ => trivial) ⟨7, 9⟩ (epochId 7 (.replicate 32 2)) syncReads (by decide) syncCall rfl rfl rfl rfl rfl
    (by decide) (by decide)

/-! ## The restart recommit route over the compiled record scan -/

/-- The restart `Core` as `CompiledRestore` reads it: tip 0 with value (7, 9), the configuration
of height 1. -/
def core : CompiledRestore.CoreView Unit where
  crypto := ()
  instanceId := VoteAuthentication.byteIdentity (List.replicate 32 1)
  genesis := 0
  height := 0
  cfg := ⟨epochId 7 (.replicate 32 2), (· == 1)⟩
  tipHeight := 0
  tipHash := 7
  tipResult := 9
  config := fun k => if k == 1 then some ⟨epochId 7 (.replicate 32 2), (· == 1)⟩ else none
  verifyQc := fun _ _ => true
  verifyTc := fun _ _ => true
  prepareSigOk := fun _ => true
  proposalSigOk := fun _ => true
  consistent := fun _ => true

/-- The record of height 2 that carries the CommitQC of height 1. -/
def record : CompiledRestore.Record Unit where
  instanceId := VoteAuthentication.byteIdentity (List.replicate 32 1)
  epoch := epochId 7 (.replicate 32 2)
  key := 0
  height := 2
  parentCommitQc := some ⟨.commit, 1, 0, 0, 0⟩
  proposal := none
  timeout := none
  lock := none
  highTc := none
  alternateTc := none
  signing := ()

def records : List (Option (CompiledRestore.Record Unit)) := [some record]

theorem found : CompiledRestore.recommitCandidate records core.tipHeight = some record := by decide

def restoreReads : CompiledIntake.RestoreReads where
  candidate := true
  recordConfig := false
  roundCerts := false
  roundVerified := true
  nextConfig := true
  parentPresent := true
  kind := .commit
  qcHeight := 1
  tipHeight := 0
  contains := true
  verified := true

theorem next : reads.config (TipWindow.sat restoreReads.tipHeight 1) = some cfg := rfl

theorem restoreCall : RestoreCall reads qc restoreReads where
  nextConfig := by rw [next]; rfl
  contains := by
    intro c found
    rw [next] at found
    cases found
    rfl
  verified := by
    intro c found
    rw [next] at found
    cases found
    exact first_verified.symm
  kind := rfl
  qcHeight := rfl

/-- Node D recommits the record's parent CommitQC at restart. -/
theorem restoreIntake : Intake' history dom env live (toQC qc) (CommitInstall.install env live (toQC qc)) :=
  .restored reads labels start 16 [] qc (fun _ _ _ => True) logOrigin trivial schedules bound
    (fun _ _ _ _ _ => trivial) core (fun _ => some packet) records record found restoreReads (by decide) restoreCall
    rfl rfl rfl rfl rfl (by rw [show reads.digest qc = 27 from rfl, packet_eq]) rfl

/-- The four routes agree. -/
theorem allAgree : (CommitInstall.install env live (toQC qc)).tip.value =
      (CommitInstall.install env live (toQC qc)).tip.value ∧
    (CommitInstall.install env live (toQC qc)).tip.value =
      (CommitInstall.install env live (toQC qc)).tip.value :=
  ⟨agreement' CompiledRouteAgreement.Witness.rules.honestMember firstIntake syncIntake,
    agreement' CompiledRouteAgreement.Witness.rules.honestMember secondIntake restoreIntake⟩

/-! ## The cache links of `verify_tc_cached` and `restore_round` -/

/-- A TC for another instance: `verify_tc` refuses it. -/
def foreignTc : CompiledTcVerifierProgram.TimeoutCert where
  instanceId := .replicate 32 0
  epoch := 7
  epochContext := .replicate 32 2
  height := 1
  view := 0
  entries := []
  aggSig := 0
  highPqc := none

def tcCall : CompiledCertCacheProgram.TcCall where
  awaiting := false
  tcHeight := 1
  height := 1
  tcEpoch := 0
  cfgEpoch := 0
  digest := 5
  high := none
  full := false
  withHigh := false

theorem tcLink : TcLink reads labels dom (fun _ _ => false) (fun _ => []) foreignTc tcCall where
  high := rfl
  full := by decide
  tcHeight := rfl
  height := rfl
  label := by simp [labels, tcCall]
  bound := fun _ none => by cases none

example : Admits labels (Reason history dom) (.tc tcCall) entered :=
  admits_tc reads labels entered tcCall tcLink logOrigin schedules rfl bound (fun _ _ _ none => by cases none)

/-- `restore_round` on the record with the parent CommitQC of height 1, digest 27. -/
def restoreCacheCall : CompiledCertCacheProgram.RestoreCall where
  tipMatches := CompiledRestore.matchesTip core record
  signer := true
  lock := none
  parent := some 27
  highTc := none

theorem restoreLink : RestoreLink reads labels core record (fun _ _ _ => True) restoreCacheCall where
  tipMatches := rfl
  lock := trivial
  parent := by
    unfold RecordDigest
    exact ⟨qc, rfl, fun _ _ _ => ⟨cfg, rfl, CompiledTcVerifier.isOk_iff.mp first_verified⟩, bindsQ,
      fun _ _ _ _ _ => trivial⟩
  highTc := fun _ none => by cases none

example : Admits labels (Reason history dom) (.restore restoreCacheCall) entered :=
  admits_restore reads labels core record restoreCacheCall entered restoreLink logOrigin schedules bound

/-- The committee has four validators. -/
example : committee.members.length = 4 := rfl

end Sumeragi.CompiledIntakeCacheWitness
