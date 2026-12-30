import Sumeragi.CompiledProgress

/-! Closed instances of the theorems of `CompiledContinue` and
`CompiledProgress`, built on the witness package's instances.

`cutC` is `CompiledCycleWitness.cut` with one epoch covering heights one to
ten in place of the boundary at two: the view-zero CommitQC of `WitnessBase`
installs block two above tip one, the window holds ready configurations at two
and three, the worker notice for two carries `.continuation (.ready currentC)`
and the Core, not awaiting, is in height three. `currentC` has the successor
epoch identity and committee of `CompiledCycleWitness.next`, so the
witness package's height-three burst is a `Round` for `currentC` (`roundC`).
`cutW` keeps only the slot at two, so an awaiting Core at tip two waits.

The worker inputs, schedule, loop turns, timer service, successor
installation state and environment are the witness package's.
`progressAwaitingEnter` uses the awaiting flag on `cutC`, a state the
hypotheses allow but which the Rust Core does not reach: `on_block_applied` of
the parent notice clears `awaiting` once the successor slot is ready.

The second validator has the first receiver's state and environment, verifies
with a backend that accepts every aggregate, and counts as reached only the
aggregates over the height-three Commit preimage. -/
namespace Sumeragi.CompiledProgressWitness

open AppliedNotice AppliedWindow TipWindow CertifiedApply NodeApplication VoteAuthentication CommitteeCycle

/-! ## A continuation inside one epoch -/

/-- The successor epoch identity, starting at height one. -/
def epochC : Epoch := ⟨⟨2,byteIdentity CompiledCycleWitness.context.toList⟩,0,1,1,10,0⟩
def currentC : Config := CompiledValidateHeight.encode ⟨epochC,[0,1,2,3],1⟩ CompiledCycleWitness.native

example : CompiledValidateHeight.valid currentC = true ∧ currentC.committee = CompiledCycleWitness.next.committee ∧
    currentC.epoch.id = CompiledCycleWitness.next.epoch.id := by
  decide +kernel

def windowC : Window := fun i =>
  if i = 2 then some (.ready currentC) else if i = 3 then some (.ready currentC) else none

def priorC : State := ⟨1,noticeTip WitnessBase.tip1,windowC⟩

def cutC : AtSite WitnessBase.site0 where
  tip := noticeTip WitnessBase.tip1
  slots := windowC
  keys := [2,3]
  count := 2
  domain := by
    intro i slot found
    unfold windowC at found
    split at found
    · rename_i two; simp [two]
    · split at found
      · rename_i three; simp [three]
      · cases found
  checked := by decide
  prior := priorC
  older := []
  acceptedBefore := 0
  past := .beginRun
  cfg := currentC
  same := rfl
  consecutive := by decide +kernel
  ready := by decide +kernel
  live := afterCommit priorC WitnessBase.tip1 (WitnessBase.qc 0)
    (WitnessBase.installEnv.exec WitnessBase.value.blockHash)
  outstanding := [WitnessBase.qc 0]
  intervening := .beginRun

def updateC : Update := .continuation (.ready currentC)
def decodeC : Nat → Option Update := fun n => if n = 7 then some updateC else none
def headersC : Headers := ⟨fun _ => 2,fun _ => WitnessBase.value.blockHash,fun _ => currentC.epoch.id⟩

theorem planC : Plan CompiledValidateHeight.valid windowC 2 currentC.epoch.id updateC := by
  refine ⟨by decide, currentC, by decide, rfl, ⟨by decide,by decide,by decide⟩, ?_⟩
  refine ⟨by decide, ⟨by decide,by decide,by decide⟩, ⟨rfl,rfl⟩, by decide +kernel, ?_⟩
  have empty : windowC (laterHeight 2) = none := by decide
  rw [empty]
  trivial

def projectionC : Projection WitnessBase.avail0 WitnessSession.session.config cutC.live where
  decode := decodeC
  update := updateC
  decoded := rfl
  headers := headersC
  height := rfl
  hash := rfl
  plan := planC

/-- The Core, not awaiting, is in height three with its ready configuration. -/
theorem activeC : CompiledContinue.Active cutC.live (nextHeight 2) currentC :=
  ⟨by decide +kernel, by decide +kernel⟩

theorem capacityC : CompiledEnter.Capacity currentC := by decide

theorem sizeC : ∀ cfg, (updated WitnessBase.avail0 cutC projectionC).slots (sat cutC.live.tip.height 1) =
    some (.ready cfg) → CompiledEnter.Capacity cfg := by
  intro cfg found
  have entry : (updated WitnessBase.avail0 cutC projectionC).slots (sat cutC.live.tip.height 1) =
      some (.ready currentC) := by decide +kernel
  rw [entry] at found
  cases found
  exact capacityC

/-- The witness package's height-three round, for `currentC`. -/
noncomputable def roundC (inst : VotePreimage.Hash32) : Round 2 (nextHeight 2) currentC where
  base := CompiledCycleWitness.base inst
  awake := rfl
  context := CompiledCycleWitness.context
  projected := rfl
  burst := CompiledCycleWitness.burst inst
  committee := FourValidatorExample.committee
  history := CompiledCycleWitness.history2
  members := rfl
  backend := CompiledCycleWitness.backend2 inst
  log := CompiledCycleWitness.log2 inst
  uses := rfl
  reached := fun _ _ _ => True
  origin := VoteOrigin.honestOrigin_of_original _ (CompiledCycleWitness.original2 inst)
  recorded := CompiledCycleWitness.recorded2 inst _
  arrivals := fun _ _ _ _ _ _ => trivial
  height := (by decide : (3:UInt64) = nextHeight 2)
  view := rfl
  kind := rfl

/-- `CompiledContinue.continuation` with the due-slot service alternative. -/
theorem continuationServiced :
    CompiledContinue.ContinueRun (p := cutC) (CompiledCycleWitness.schedule CompiledCycleWitness.stream rfl)
      projectionC 0 (nextHeight 2) (.ready currentC) CompiledCycleWitness.st WitnessBase.installEnv
      (roundC (WitnessBase.hash32 1)) :=
  CompiledContinue.continuation (p := cutC) (CompiledCycleWitness.schedule CompiledCycleWitness.stream rfl)
    projectionC rfl CompiledCycleWitness.step (Or.inl CompiledCycleWitness.serviced) CompiledCycleWitness.live
    0 (nextHeight 2) CompiledCycleWitness.st WitnessBase.installEnv rfl rfl activeC (roundC (WitnessBase.hash32 1))

/-- `CompiledContinue.continuation` with the timer-cooldown alternative, on
the stream that `NodeTiming.Serviced` refuses. -/
theorem continuationRearming :
    CompiledContinue.ContinueRun (p := cutC) (CompiledCycleWitness.schedule CompiledCycleWitness.rearming rfl)
      projectionC 0 (nextHeight 2) (.ready currentC) CompiledCycleWitness.st WitnessBase.installEnv
      (roundC (WitnessBase.hash32 1)) :=
  CompiledContinue.continuation (p := cutC) (CompiledCycleWitness.schedule CompiledCycleWitness.rearming rfl)
    projectionC rfl (CompiledCycleWitness.clocked CompiledCycleWitness.rearming CompiledCycleWitness.rearmingNow)
    (Or.inr ⟨_, CompiledCycleWitness.rearmingService⟩) CompiledCycleWitness.rearmingLive
    0 (nextHeight 2) CompiledCycleWitness.st WitnessBase.installEnv rfl rfl activeC (roundC (WitnessBase.hash32 1))

/-- The published slot at four lets the next entry start at view zero. -/
theorem followingC :
    CompiledEnter.outcome (updated WitnessBase.avail0 cutC projectionC).applied 0 (laterHeight 2)
      ((updated WitnessBase.avail0 cutC projectionC).slots (laterHeight 2)) =
      some (.enter (laterHeight 2) 0 currentC) :=
  (CompiledContinue.followingEntry cutC projectionC rfl 0).1 currentC rfl capacityC

/-! ## The unified statement -/

/-- The boundary case on the witness package's boundary instance. -/
theorem progressBoundary :
    CompiledProgress.Outcome (p := CompiledCycleWitness.cut)
      (CompiledCycleWitness.schedule CompiledCycleWitness.stream rfl) CompiledCycleWitness.projection 0 0 true
      CompiledCycleWitness.st WitnessBase.installEnv :=
  CompiledProgress.progress (p := CompiledCycleWitness.cut)
    (CompiledCycleWitness.schedule CompiledCycleWitness.stream rfl) CompiledCycleWitness.projection rfl
    CompiledCycleWitness.step (Or.inl CompiledCycleWitness.serviced) CompiledCycleWitness.live 0 0 true
    CompiledCycleWitness.st WitnessBase.installEnv rfl (fun no => absurd no (by decide))
    (fun _ => CompiledCycleWitness.size)

/-- It is the boundary case, and its run is `CompiledCycle.progress`'s. -/
example : CompiledCycle.BoundaryRun (p := CompiledCycleWitness.cut) (next := CompiledCycleWitness.next)
    (later := CompiledCycleWitness.later) (CompiledCycleWitness.schedule CompiledCycleWitness.stream rfl)
    CompiledCycleWitness.projection 0 0 CompiledCycleWitness.st WitnessBase.installEnv
    (CompiledCycleWitness.round (WitnessBase.hash32 1)) := by
  cases progressBoundary with
  | boundary out _ run =>
    cases out
    exact run (CompiledCycleWitness.round (WitnessBase.hash32 1))
  | proceed _ no => cases no
  | enter out => cases out
  | wait out => cases out

/-- The ordinary continuation case. -/
theorem progressContinuation :
    CompiledProgress.Outcome (p := cutC) (CompiledCycleWitness.schedule CompiledCycleWitness.stream rfl)
      projectionC 0 (nextHeight 2) false CompiledCycleWitness.st WitnessBase.installEnv :=
  CompiledProgress.progress (p := cutC) (CompiledCycleWitness.schedule CompiledCycleWitness.stream rfl)
    projectionC rfl CompiledCycleWitness.step (Or.inl CompiledCycleWitness.serviced) CompiledCycleWitness.live
    0 (nextHeight 2) false CompiledCycleWitness.st WitnessBase.installEnv rfl (fun _ => ⟨currentC, activeC⟩)
    (fun no => absurd no (by decide))

/-- Awaiting on `cutC`: the callback enters height three. The hypotheses allow
this state; the Rust Core does not reach it (see the module comment). -/
theorem enteredC :
    (HeightResume.resume (updated WitnessBase.avail0 cutC projectionC) 0 (nextHeight 2) true).action =
      .enter (nextHeight 2) 0 currentC := by
  decide +kernel

theorem progressAwaitingEnter :
    CompiledProgress.Outcome (p := cutC) (CompiledCycleWitness.schedule CompiledCycleWitness.stream rfl)
      projectionC 0 (nextHeight 2) true CompiledCycleWitness.st WitnessBase.installEnv :=
  CompiledProgress.progress (p := cutC) (CompiledCycleWitness.schedule CompiledCycleWitness.stream rfl)
    projectionC rfl CompiledCycleWitness.step (Or.inl CompiledCycleWitness.serviced) CompiledCycleWitness.live
    0 (nextHeight 2) true CompiledCycleWitness.st WitnessBase.installEnv rfl (fun no => absurd no (by decide))
    (fun _ => sizeC)

/-- `CompiledContinue.entered` on the same state. -/
theorem enteredRun :
    CompiledContinue.Delivery (p := cutC) (CompiledCycleWitness.schedule CompiledCycleWitness.stream rfl)
      projectionC 0 (nextHeight 2) true (.enter (nextHeight 2) 0 currentC) ∧
    CompiledContinue.Succeeds projectionC CompiledCycleWitness.st WitnessBase.installEnv
      (roundC (WitnessBase.hash32 1)) :=
  CompiledContinue.entered (p := cutC) (CompiledCycleWitness.schedule CompiledCycleWitness.stream rfl)
    projectionC rfl CompiledCycleWitness.step (Or.inl CompiledCycleWitness.serviced) CompiledCycleWitness.live
    0 (nextHeight 2) CompiledCycleWitness.st WitnessBase.installEnv rfl sizeC enteredC
    (roundC (WitnessBase.hash32 1))

/-! ### An awaiting Core at its tip without a ready successor slot -/

def windowW : Window := fun i => if i = 2 then some (.ready currentC) else none

def priorW : State := ⟨1,noticeTip WitnessBase.tip1,windowW⟩

def cutW : AtSite WitnessBase.site0 where
  tip := noticeTip WitnessBase.tip1
  slots := windowW
  keys := [2,3]
  count := 2
  domain := by
    intro i slot found
    unfold windowW at found
    split at found
    · rename_i two; simp [two]
    · cases found
  checked := by decide
  prior := priorW
  older := []
  acceptedBefore := 0
  past := .beginRun
  cfg := currentC
  same := rfl
  consecutive := by decide +kernel
  ready := by decide +kernel
  live := afterCommit priorW WitnessBase.tip1 (WitnessBase.qc 0)
    (WitnessBase.installEnv.exec WitnessBase.value.blockHash)
  outstanding := [WitnessBase.qc 0]
  intervening := .beginRun

theorem planW : Plan CompiledValidateHeight.valid windowW 2 currentC.epoch.id updateC := by
  refine ⟨by decide, currentC, by decide, rfl, ⟨by decide,by decide,by decide⟩, ?_⟩
  refine ⟨by decide, ⟨by decide,by decide,by decide⟩, ⟨rfl,rfl⟩, by decide +kernel, ?_⟩
  have empty : windowW (laterHeight 2) = none := by decide
  rw [empty]
  trivial

def projectionW : Projection WitnessBase.avail0 WitnessSession.session.config cutW.live where
  decode := decodeC
  update := updateC
  decoded := rfl
  headers := headersC
  height := rfl
  hash := rfl
  plan := planW

theorem unreadyW : ∀ cfg, cutW.live.slots (nextHeight WitnessBase.avail0.body.height) ≠ some (.ready cfg) := by
  intro cfg found
  have empty : cutW.live.slots (nextHeight WitnessBase.avail0.body.height) = none := by decide +kernel
  rw [empty] at found
  cases found

/-- `CompiledProgress.awaitingCurrentWaits` on `cutW`. -/
theorem waitsW :
    (HeightResume.resume (updated WitnessBase.avail0 cutW projectionW) 0 (nextHeight 2) true).action = .wait :=
  CompiledProgress.awaitingCurrentWaits cutW projectionW rfl (by decide +kernel) unreadyW 0 (nextHeight 2)

theorem sizeW : ∀ cfg, (updated WitnessBase.avail0 cutW projectionW).slots (sat cutW.live.tip.height 1) =
    some (.ready cfg) → CompiledEnter.Capacity cfg := by
  intro cfg found
  have empty : (updated WitnessBase.avail0 cutW projectionW).slots (sat cutW.live.tip.height 1) = none := by
    decide +kernel
  rw [empty] at found
  cases found

/-- The waiting case of the unified statement. -/
theorem progressWait :
    CompiledProgress.Outcome (p := cutW) (CompiledCycleWitness.schedule CompiledCycleWitness.stream rfl)
      projectionW 0 (nextHeight 2) true CompiledCycleWitness.st WitnessBase.installEnv :=
  CompiledProgress.progress (p := cutW) (CompiledCycleWitness.schedule CompiledCycleWitness.stream rfl)
    projectionW rfl CompiledCycleWitness.step (Or.inl CompiledCycleWitness.serviced) CompiledCycleWitness.live
    0 (nextHeight 2) true CompiledCycleWitness.st WitnessBase.installEnv rfl (fun no => absurd no (by decide))
    (fun _ => sizeW)

/-! ### The tip's parent: a second commit before the notice -/

/-- The installed tip after the view-zero CommitQC at height two. -/
def tip2 : CommitInstall.Tip :=
  WitnessBase.tip1.fromQC (WitnessBase.qc 0) (WitnessBase.installEnv.exec WitnessBase.value.blockHash)

/-- A CommitQC at height three, installed before the notice for two arrives. -/
def qc3 : VotePool.QC :=
  ⟨⟨.commit,WitnessBase.instanceNat,WitnessBase.epochNat,3,0,WitnessBase.value⟩,[0,1,2],0⟩

/-- `cutC` after a second commit at height three: the notice for two meets the
tip's parent placement. -/
def cutP : AtSite WitnessBase.site0 where
  tip := noticeTip WitnessBase.tip1
  slots := windowC
  keys := [2,3]
  count := 2
  domain := cutC.domain
  checked := by decide
  prior := priorC
  older := []
  acceptedBefore := 0
  past := .beginRun
  cfg := currentC
  same := rfl
  consecutive := by decide +kernel
  ready := by decide +kernel
  live := afterCommit (afterCommit priorC WitnessBase.tip1 (WitnessBase.qc 0)
    (WitnessBase.installEnv.exec WitnessBase.value.blockHash)) tip2 qc3 none
  outstanding := [WitnessBase.qc 0, qc3]
  intervening := .commit .beginRun tip2 qc3 none currentC rfl rfl (by decide +kernel) (by decide +kernel)

def projectionP : Projection WitnessBase.avail0 WitnessSession.session.config cutP.live where
  decode := decodeC
  update := updateC
  decoded := rfl
  headers := headersC
  height := rfl
  hash := rfl
  plan := planC

theorem parentP : cutP.live.tip.height.toNat = WitnessBase.avail0.body.height.toNat + 1 := by decide +kernel

/-- `CompiledContinue.awaitingParentReady`: the awaiting Core at tip three
enters height four at view zero. -/
theorem awaitingParentReadyP :
    (HeightResume.resume (updated WitnessBase.avail0 cutP projectionP) 0 0 true).action =
      .enter (laterHeight 2) 0 currentC :=
  CompiledContinue.awaitingParentReady cutP projectionP rfl parentP 0 0

/-- The installation state after the commit at three. -/
def stP : CommitInstall.State := ⟨tip2.fromQC qc3 none,[],WitnessBase.blocks⟩

theorem sizeP : ∀ cfg, (updated WitnessBase.avail0 cutP projectionP).slots (sat cutP.live.tip.height 1) =
    some (.ready cfg) → CompiledEnter.Capacity cfg := by
  intro cfg found
  have entry : (updated WitnessBase.avail0 cutP projectionP).slots (sat cutP.live.tip.height 1) =
      some (.ready currentC) := by decide +kernel
  rw [entry] at found
  cases found
  exact capacityC

/-- The entering case of the unified statement at the parent placement. -/
theorem progressAwaitingParent :
    CompiledProgress.Outcome (p := cutP) (CompiledCycleWitness.schedule CompiledCycleWitness.stream rfl)
      projectionP 0 0 true stP WitnessBase.installEnv :=
  CompiledProgress.progress (p := cutP) (CompiledCycleWitness.schedule CompiledCycleWitness.stream rfl)
    projectionP rfl CompiledCycleWitness.step (Or.inl CompiledCycleWitness.serviced) CompiledCycleWitness.live
    0 0 true stP WitnessBase.installEnv rfl (fun no => absurd no (by decide)) (fun _ => sizeP)

/-- An epoch ending at height three: the notice for two reserves height four. -/
def epochQ : Epoch := ⟨⟨2,byteIdentity CompiledCycleWitness.context.toList⟩,0,1,1,3,0⟩
def currentQ : Config := CompiledValidateHeight.encode ⟨epochQ,[0,1,2,3],1⟩ CompiledCycleWitness.native

def windowQ : Window := fun i =>
  if i = 2 then some (.ready currentQ) else if i = 3 then some (.ready currentQ) else none

def priorQ : State := ⟨1,noticeTip WitnessBase.tip1,windowQ⟩

def cutQ : AtSite WitnessBase.site0 where
  tip := noticeTip WitnessBase.tip1
  slots := windowQ
  keys := [2,3]
  count := 2
  domain := by
    intro i slot found
    unfold windowQ at found
    split at found
    · rename_i two; simp [two]
    · split at found
      · rename_i three; simp [three]
      · cases found
  checked := by decide
  prior := priorQ
  older := []
  acceptedBefore := 0
  past := .beginRun
  cfg := currentQ
  same := rfl
  consecutive := by decide +kernel
  ready := by decide +kernel
  live := afterCommit (afterCommit priorQ WitnessBase.tip1 (WitnessBase.qc 0)
    (WitnessBase.installEnv.exec WitnessBase.value.blockHash)) tip2 qc3 none
  outstanding := [WitnessBase.qc 0, qc3]
  intervening := .commit .beginRun tip2 qc3 none currentQ rfl rfl (by decide +kernel) (by decide +kernel)

def updateQ : Update := .continuation (.pending 3 currentQ.epoch.id)
def decodeQ : Nat → Option Update := fun n => if n = 7 then some updateQ else none
def headersQ : Headers := ⟨fun _ => 2,fun _ => WitnessBase.value.blockHash,fun _ => currentQ.epoch.id⟩

theorem planQ : Plan CompiledValidateHeight.valid windowQ 2 currentQ.epoch.id updateQ := by
  refine ⟨by decide, currentQ, by decide, rfl, ⟨by decide,by decide,by decide⟩, ?_⟩
  refine ⟨by decide, by decide +kernel, by decide +kernel, rfl, ?_⟩
  have empty : windowQ (laterHeight 2) = none := by decide
  rw [empty]
  trivial

def projectionQ : Projection WitnessBase.avail0 WitnessSession.session.config cutQ.live where
  decode := decodeQ
  update := updateQ
  decoded := rfl
  headers := headersQ
  height := rfl
  hash := rfl
  plan := planQ

/-- `CompiledContinue.awaitingParentPending`: the reservation keeps the Core
waiting for the boundary notice of height three. -/
theorem awaitingParentPendingQ :
    (HeightResume.resume (updated WitnessBase.avail0 cutQ projectionQ) 0 0 true).action = .wait :=
  CompiledContinue.awaitingParentPending cutQ projectionQ rfl (by decide +kernel) 0 0

/-! ## The chain with the continuation round -/

/-- `CompiledProgress.liveQuorumFits` at the witness receiver. -/
example : (FourValidatorExample.committee.members.filter FourValidatorExample.quorum.bitmap).length =
    VotePool.quorum (CommitteeHandoff.receiver (CompiledCycleWitness.base (WitnessBase.hash32 1)) 2 (nextHeight 2) 0
      currentC CompiledCycleWitness.context).config.committee.length :=
  CompiledProgress.liveQuorumFits FourValidatorExample.quorum rfl _ _ _ _ _

noncomputable def realizeC : CompiledProgress.Realize FourValidatorExample.committee CompiledProgress.sampleTrace
    FourValidatorExample.quorum 0 0 (0 + CompiledProgress.sampleBudget.commitVoteBy +
      CompiledProgress.sampleBudget.wire) 2 (nextHeight 2) currentC where
  zero := rfl
  round _ _ := roundC (WitnessBase.hash32 1)
  committee _ _ := rfl
  value value shares := by
    have carried : value = CompiledCycleWitness.value2 :=
      CompiledProgress.sampleCarries (shares 0 (CompiledProgress.sampleMember (by decide)))
    rw [carried]
    rfl
  signers _ _ y mem := by
    rcases CompiledCycleWitness.members3 (WitnessBase.hash32 1) mem with rfl | rfl | rfl
    · exact ⟨0, CompiledProgress.sampleMember (by decide), rfl⟩
    · exact ⟨1, CompiledProgress.sampleMember (by decide), rfl⟩
    · exact ⟨2, CompiledProgress.sampleMember (by decide), rfl⟩

noncomputable def chainC : CompiledProgress.Chain FourValidatorExample.committee CompiledProgress.sampleTrace
    CompiledCycleWitness.st.tip.height (nextHeight 2) currentC where
  live := FourValidatorExample.quorum
  online := CompiledProgress.sampleOnline
  rotation := CompiledProgress.sampleRotation
  work := fun _ => True
  clock := CompiledProgress.sampleClock
  budget := CompiledProgress.sampleBudget
  run := CompiledProgress.sampleRun
  start := 0
  view := 0
  entered := trivial
  warm := Nat.le_refl 0
  eligible := CompiledProgress.sampleMember (by decide)
  available := trivial
  collector := 0
  collects := CompiledProgress.sampleMember (by decide)
  realize := realizeC

/-- `CompiledProgress.continueOrDecided` on the continuation instance. -/
theorem continueOrDecidedC :
    Liveness.Decided CompiledProgress.sampleTrace CompiledProgress.sampleOnline
        (0 + CompiledProgress.sampleBudget.decisionBy) ∨
      ∃ rd : Round CompiledCycleWitness.st.tip.height (nextHeight 2) currentC,
        CompiledContinue.ContinueRun (p := cutC) (CompiledCycleWitness.schedule CompiledCycleWitness.stream rfl)
          projectionC 0 (nextHeight 2) (.ready currentC) CompiledCycleWitness.st WitnessBase.installEnv rd :=
  CompiledProgress.continueOrDecided (p := cutC) (CompiledCycleWitness.schedule CompiledCycleWitness.stream rfl)
    projectionC rfl CompiledCycleWitness.step (Or.inl CompiledCycleWitness.serviced) CompiledCycleWitness.live
    0 (nextHeight 2) CompiledCycleWitness.st WitnessBase.installEnv rfl rfl activeC chainC

/-! ## A second honest validator -/

section SecondPeer
open RouteCertificate (Packet Validator Binds hit keys verify)
open CompiledCycleWitness (history2 log2 preimage2 value2 roundEvent2)

theorem history2_member {m : Nat} (small : m < 3) : history2.events m = roundEvent2 :=
  funext fun _ => if_pos small

theorem history2_other {m : Nat} (large : ¬ m < 3) : history2.events m = fun _ => .idle :=
  funext fun _ => if_neg large

theorem follows2 : Signer.Follows roundEvent2 := by
  intro t
  match t with
  | 0 => exact (show (0 : Nat) ≤ 0 ∧ (0 : Nat) ≤ 0 from ⟨Nat.le_refl 0, Nat.le_refl 0⟩)
  | 1 => exact trivial
  | 2 => exact (show (0 : Nat) ≤ 0 ∧ (some (0,value2) : Option (Nat × Value)) = some (0,value2) from
      ⟨Nat.le_refl 0, rfl⟩)
  | _+3 => exact trivial

theorem followsIdle : Signer.Follows (fun _ => .idle) := fun _ => trivial

theorem prepared2 : HonestPrepareQC history2 0 value2 :=
  ⟨FourValidatorExample.quorum, fun m mem _ =>
    ⟨0, by rw [history2_member (FourValidatorExample.participating.mp mem)]; rfl⟩⟩

/-- The successor round's signing history obeys the honest member rules:
keys 0, 1 and 2 prepare, learn and commit `value2` at view zero. -/
theorem rules2 : HonestMemberRules history2 where
  signing m _ := by
    by_cases small : m < 3
    · rw [history2_member small]; exact follows2
    · rw [history2_other small]; exact followsIdle
  learned m _ t view value ev := by
    by_cases small : m < 3
    · rw [history2_member small] at ev
      match t, ev with
      | 0, ev => cases ev
      | 1, ev =>
        obtain ⟨rfl,rfl⟩ := Event.learn.inj ev
        exact prepared2
      | 2, ev => cases ev
      | _+3, ev => cases ev
    · rw [history2_other small] at ev
      cases ev
  justified m _ t w value ev := by
    by_cases small : m < 3
    · rw [history2_member small] at ev
      match t, ev with
      | 0, ev => exact absurd (Event.prepare.inj ev).1 (by omega)
      | 1, ev => cases ev
      | 2, ev => cases ev
      | _+3, ev => cases ev
    · rw [history2_other small] at ev
      cases ev

/-- The second validator's domain: the height-three round's instance, epoch
bytes and height. -/
def domain2 : VotePoolAgreement.Domain :=
  ⟨byteIdentity (WitnessBase.hash32 1).toList,
   CommitteeHandoff.epochBytes CompiledCycleWitness.next.epoch.id CompiledCycleWitness.context, nextHeight 2⟩

/-- A CommitQC packet over the height-three Commit preimage, signers 0, 1, 2. -/
def packet2 : Packet := ⟨preimage2 (WitnessBase.hash32 1), [0,1,2], 0, 0, true⟩

/-- Only aggregates over the height-three Commit preimage are reached. -/
def reached2 : RouteOrigin.Reached := fun _ bytes _ => bytes = VotePreimage.encode (preimage2 (WitnessBase.hash32 1))

/-- A backend that accepts every aggregate. -/
def acceptAll : RouteCertificate.Aggregate := fun _ _ _ => true

def validator2 : Validator FourValidatorExample.committee domain2 := ⟨acceptAll, fun _ => true, []⟩

theorem origin2 :
    RouteOrigin.HonestOrigin FourValidatorExample.committee domain2 acceptAll (log2 (WitnessBase.hash32 1)) reached2 := by
  intro ks f sig _ seen _ key _ member honest
  have same : f = preimage2 (WitnessBase.hash32 1) := VotePreimage.encode_eq_iff.mp seen
  subst same
  have small : key < 3 := by
    simp [FourValidatorExample.committee, Committee.Honest] at member honest
    omega
  exact ⟨2, CompiledCycleWitness.sig2 key, CompiledCycleWitness.logged2 (WitnessBase.hash32 1) small⟩

theorem trust2 : RouteOrigin.Trust validator2 history2 reached2 :=
  ⟨⟨log2 (WitnessBase.hash32 1), origin2, CompiledCycleWitness.recorded2 (WitnessBase.hash32 1) _⟩, .start⟩

theorem accepted2 : validator2.cached true packet2 = true := by decide +kernel

theorem binds2 : Binds validator2.cache packet2 := by
  intro _ member
  cases member

theorem seen2 : hit validator2.cache packet2 = false →
    reached2 (keys FourValidatorExample.committee packet2) (VotePreimage.encode packet2.fields) packet2.signature :=
  fun _ => rfl

/-- `CompiledProgress.wireSecond` and `CompiledProgress.secondPeer`: the
witness package's first receiver forms and installs the height-three CommitQC;
a second validator in the same state that receives `packet2` by wire installs
it through the compiled guard with the same value, and its route agrees with
the first receiver by `secondPeer`. -/
theorem secondPeerWire :
    ∃ qc, Installed CompiledCycleWitness.st (CompiledCycleWitness.round (WitnessBase.hash32 1))
        WitnessBase.installEnv qc ∧
      RouteInstall.Route history2 domain2 WitnessBase.installEnv CompiledCycleWitness.st packet2.qc
        (CompiledCycle.install WitnessBase.installEnv CompiledCycleWitness.st packet2.qc) ∧
      CompiledRouteAgreement.compiledCommit WitnessBase.installEnv CompiledCycleWitness.st false (nextHeight 2) .qc
        (validator2.cached true packet2) packet2.qc =
        some (CompiledCycle.install WitnessBase.installEnv CompiledCycleWitness.st packet2.qc) ∧
      (CompiledCycle.install WitnessBase.installEnv CompiledCycleWitness.st packet2.qc).tip.commitQC =
        some packet2.qc ∧
      (CompiledCycle.install WitnessBase.installEnv CompiledCycleWitness.st packet2.qc).tip.value =
        (CompiledCycle.install WitnessBase.installEnv CompiledCycleWitness.st qc).tip.value ∧
      packet2.qc.fields.value = qc.fields.value ∧
      CompiledRouteAgreement.Gate WitnessBase.installEnv CompiledCycleWitness.st packet2.qc
        (CompiledCycle.install WitnessBase.installEnv CompiledCycleWitness.st packet2.qc) := by
  obtain ⟨qc,installed,fields⟩ := CompiledContinue.installedAt CompiledCycleWitness.st WitnessBase.installEnv
    (by decide +kernel) (CompiledCycleWitness.round (WitnessBase.hash32 1))
  have same : packet2.qc.fields = qc.fields := by
    rw [fields]
    rfl
  obtain ⟨route,commit,held,value⟩ := CompiledProgress.wireSecond installed validator2 reached2 trust2 packet2 same
    binds2 seen2 WitnessBase.installEnv CompiledCycleWitness.st true rfl accepted2
  obtain ⟨agree,_,_,gate⟩ := CompiledProgress.secondPeer installed rules2 route
  exact ⟨qc,installed,route,commit,held,value,agree,gate⟩

end SecondPeer

end Sumeragi.CompiledProgressWitness
