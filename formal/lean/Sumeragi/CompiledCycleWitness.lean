import Sumeragi.WitnessSession
import Sumeragi.CompiledValidateHeight

/-! A closed instance of every implicit and explicit argument of
`CompiledCycle.progress`, applied once for each `service` alternative.

The view-zero CommitQC of `WitnessBase` installs block two above tip one.
Height two is the last height of its epoch, so the worker notice carries a
boundary update and the callback enters height three of the next epoch. The
parent block at height one is still queued ahead of it at the worker, and an
unrelated local item is ahead of the notice in the Core FIFO. The successor
committee's honest keys 0, 1 and 2 deliver Commit shares for height three
through an empty ingress queue.

The first section settles the parent branch of `CommitteeCycle.choose`:
under `progress`'s hypotheses a boundary update is consumed at the live tip
itself, never at its parent. -/
namespace Sumeragi.CompiledCycleWitness

open AppliedNotice AppliedWindow TipWindow CertifiedApply NodeApplication VoteAuthentication

/-! ## Boundary at the parent is unreachable -/

section Boundary

/-- Above the applied watermark the live tip's own slot is ready. -/
def TipReady (s : State) : Prop :=
  s.applied.toNat < s.tip.height.toNat → ∃ cfg, s.slots s.tip.height = some (.ready cfg)

/-- Every `TipWindow.Run` step preserves `TipReady`: commits install a ready
slot at the new tip, notices only write slots above it and pruning keeps it. -/
theorem tipReady_run {start init s q k} (r : Run start init s q k) (base : TipReady start) :
    TipReady s := by
  induction r with
  | beginRun => exact base
  | @commit s _ _ _ old qc exec cfg _ _ _ ready _ =>
    intro _
    exact ⟨cfg, by simpa [afterCommit, noticeTip, CommitInstall.Tip.fromQC] using ready⟩
  | @applyNotice s _ _ _ _ hd valid e xs _ _ ok ih =>
    intro above
    obtain ⟨next,hh,_,_,updates⟩ := AppliedNotice.accepted.mp ok
    rw [hh] at updates
    obtain ⟨plan,rfl⟩ := updates_iff.mp updates
    change e.height.toNat < s.tip.height.toNat at above
    have lower : s.applied.toNat < s.tip.height.toNat := by omega
    obtain ⟨cfg,slot⟩ := ih lower
    have keep : install s.tip.height s.slots (writes e.height e.config) s.tip.height = some (.ready cfg) :=
      plan.preserveReady (Nat.sub_le _ _) slot
    exact ⟨cfg,keep⟩
  | @enter s _ _ _ ih =>
    intro above
    obtain ⟨cfg,slot⟩ := ih above
    exact ⟨cfg,by simp only [prune]; rw [if_pos (by omega)]; exact slot⟩

variable {c : Committee} {h : History c} {d : VotePoolAgreement.Domain}
  {f : VoteOrigin.Formation h d} {s : Site f} {a : Available s}

theorem cutTipReady (p : AtSite s) : TipReady p.live := by
  have installed : TipReady (afterCommit p.prior s.state.tip f.qc (s.env.exec f.qc.fields.value.blockHash)) :=
    fun _ => ⟨p.cfg, by simpa [afterCommit,noticeTip,CommitInstall.Tip.fromQC] using p.ready⟩
  exact tipReady_run p.intervening installed

/-- A boundary update is consumed at the live tip itself. If the tip were the
notice's child, its own slot would be ready, but the boundary plan requires
that slot to be pending. -/
theorem boundaryAtCurrent (p : AtSite s) {config} (v : Projection a config p.live) {n l : Config}
    (out : v.update = .boundary n l) : p.live.tip.height = a.body.height := by
  obtain ⟨_,_,ok,_⟩ := accept a p v
  rcases (HeightResume.placement ok).2.2 with same | parent
  · exact same
  · exfalso
    have next := (AppliedNotice.accepted.mp ok).1
    change a.body.height.toNat = p.live.applied.toNat + 1 at next
    change p.live.tip.height.toNat = a.body.height.toNat + 1 at parent
    obtain ⟨cfg,slot⟩ := cutTipReady p (by omega)
    have plan := v.plan
    rw [out] at plan
    obtain ⟨fits,current,_,_,_,sched⟩ := plan
    have pending := sched.2.2.2.2.2.1
    have eq : nextHeight a.body.height = p.live.tip.height :=
      UInt64.toNat_inj.mp (by rw [(indices fits).1]; exact parent.symm)
    rw [eq,slot] at pending
    cases pending

/-- The `laterHeight`/`later` branch of `CommitteeCycle.choose` (and of
`Completed.boundary`) never occurs under `progress`'s `AtSite`, `Projection`
and `out` hypotheses. -/
theorem boundaryParentUnreachable {config} :
    ¬ ∃ (p : AtSite s) (v : Projection a config p.live) (n l : Config),
      v.update = .boundary n l ∧ p.live.tip.height.toNat = a.body.height.toNat + 1 := by
  rintro ⟨p,v,n,l,out,parent⟩
  rw [boundaryAtCurrent p v out] at parent
  omega

end Boundary

/-! ## Instance -/

/-- Native layout and chain parameters accepted by the compiled height
validator; `nativeRetry` changes only the retry interval. -/
def native : CompiledValidateHeight.Fields := ⟨⟨2,1,1,4,4⟩,⟨1,2,0,0,4,42⟩⟩
def nativeRetry : CompiledValidateHeight.Fields := ⟨⟨2,1,1,4,4⟩,⟨1,3,0,0,4,42⟩⟩

/-- The epoch of height two ends there; the next epoch starts at three. -/
def current : Config := CompiledValidateHeight.encode ⟨⟨⟨1,5⟩,0,0,1,2,0⟩,[0,1,2,3],1⟩ native
def context : VotePreimage.Hash32 := WitnessBase.hash32 7
def nextEpoch : Epoch := ⟨⟨2,byteIdentity context.toList⟩,0,1,3,10,0⟩
def next : Config := CompiledValidateHeight.encode ⟨nextEpoch,[0,1,2,3],1⟩ native
/-- Same epoch and committee as `next`, different chain parameters. -/
def later : Config := CompiledValidateHeight.encode ⟨nextEpoch,[0,1,2,3],1⟩ nativeRetry

example : CompiledValidateHeight.valid current = true ∧ CompiledValidateHeight.valid next = true ∧
    CompiledValidateHeight.valid later = true ∧ next.params ≠ later.params := by
  decide +kernel

def window : Window := fun i =>
  if i = 2 then some (.ready current) else if i = 3 then some (.pending 2 current.epoch.id) else none

def prior : State := ⟨1,noticeTip WitnessBase.tip1,window⟩

def cut : AtSite WitnessBase.site0 where
  tip := noticeTip WitnessBase.tip1
  slots := window
  keys := [2,3]
  count := 2
  domain := by
    intro i slot found
    unfold window at found
    split at found
    · rename_i two; simp [two]
    · split at found
      · rename_i three; simp [three]
      · cases found
  checked := by decide
  prior := prior
  older := []
  acceptedBefore := 0
  past := .beginRun
  cfg := current
  same := rfl
  consecutive := by decide +kernel
  ready := by decide +kernel
  live := afterCommit prior WitnessBase.tip1 (WitnessBase.qc 0)
    (WitnessBase.installEnv.exec WitnessBase.value.blockHash)
  outstanding := [WitnessBase.qc 0]
  intervening := .beginRun

def update : Update := .boundary next later
def decode : Nat → Option Update := fun n => if n = 7 then some update else none
def headers : Headers := ⟨fun _ => 2,fun _ => WitnessBase.value.blockHash,fun _ => current.epoch.id⟩

theorem plan : Plan CompiledValidateHeight.valid window 2 current.epoch.id update := by
  refine ⟨by decide, current, by decide, rfl, ⟨by decide,by decide,by decide⟩, ?_⟩
  refine ⟨rfl, ?_, ⟨by decide,by decide,by decide⟩, ⟨rfl,rfl⟩, ⟨by decide,by decide,by decide⟩,
    by decide, by decide +kernel, by decide +kernel, ?_⟩
  · refine ⟨by decide, by decide, by decide, ?_, rfl, Or.inl (by decide)⟩
    decide +kernel
  · have empty : window (laterHeight 2) = none := by decide
    rw [empty]
    trivial

def projection : Projection WitnessBase.avail0 WitnessSession.session.config cut.live where
  decode := decode
  update := update
  decoded := rfl
  headers := headers
  height := rfl
  hash := rfl
  plan := plan

/-- The successor slot read at entry is `next`, whose committee has four keys.
This discharges the `CompiledEnter.Capacity` premise (`4 * length < 2^64`) of
the entry observation for this instance. -/
theorem size : ∀ cfg, (updated WitnessBase.avail0 cut projection).slots (sat cut.live.tip.height 1) =
    some (.ready cfg) → CompiledEnter.Capacity cfg := by
  intro cfg found
  have entry : (updated WitnessBase.avail0 cut projection).slots (sat cut.live.tip.height 1) =
      some (.ready next) := by decide +kernel
  rw [entry] at found
  cases found
  decide

/-! ### The successor committee round at height three -/

section Successor
open VotePool

variable (inst : VotePreimage.Hash32)

/-- The Commit preimage at height three, view zero, in the next epoch. -/
def preimage2 : VotePreimage.Fields :=
  ⟨.commit,inst,2,context,3,0,WitnessBase.hash32 5,WitnessBase.hash32 6⟩

def value2 : Value := ⟨byteIdentity (WitnessBase.hash32 5).toList,byteIdentity (WitnessBase.hash32 6).toList⟩

def roundEvent2 : Nat → Event
  | 0 => .prepare 0 value2
  | 1 => .learn 0 value2
  | 2 => .commit 0 value2
  | _ => .idle

def history2 : History FourValidatorExample.committee where
  events p t := if p < 3 then roundEvent2 t else .idle

def sig2 (key : Nat) : Nat := 300 + key

def log2 : Log := fun key t => if key < 3 ∧ t = 2 then some (preimage2 inst,sig2 key) else none

open Classical in
noncomputable def backend2 : Backend := fun key bytes s =>
  decide (∃ t f, log2 inst key t = some (f,s) ∧ VotePreimage.encode f = bytes)

open Classical in
/-- `backend2` is an ideal oracle: it accepts exactly the logged signatures, so
the idealised premise holds and every event may count as reached.
`VoteOrigin.Witness` is an instance with a verifier that accepts every valid
signature. -/
theorem original2 : Original (backend2 inst) (log2 inst) := by
  intro key bytes s ok
  obtain ⟨t,f,found,enc⟩ := of_decide_eq_true ok
  exact ⟨t,f,found,enc⟩

theorem recorded2 (d : VotePoolAgreement.Domain) : Recorded history2 d (log2 inst) := by
  intro key t f s found _
  unfold log2 at found
  split at found
  · rename_i hk
    obtain ⟨active,rfl⟩ := hk
    simp only [Option.some.injEq,Prod.mk.injEq] at found
    obtain ⟨rfl,rfl⟩ := found
    show (if key < 3 then roundEvent2 2 else .idle) = _
    rw [if_pos active]
    rfl
  · cases found

theorem logged2 {key : Nat} (k : key < 3) : log2 inst key 2 = some (preimage2 inst,sig2 key) := by
  simp [log2,k]

/-- Node 0's receiver at the predecessor height, verifying with the height-three oracle. -/
noncomputable def base : ReceivedQuorum.Receiver :=
  ⟨⟨byteIdentity inst.toList,WitnessBase.epochNat,[0,1,2,3],verify (backend2 inst)⟩,
   ⟨2,0,empty,some 0,fun _ => 0,none,fun _ _ => false,fun _ => false⟩,2,1,false,false⟩

def vote2 (signer : Nat) : Vote := ⟨project (preimage2 inst),signer,sig2 signer⟩

noncomputable abbrev rx : ReceivedQuorum.Receiver :=
  CommitteeHandoff.receiver (base inst) 2 (nextHeight 2) 0 next context

theorem valid2 {signer : Nat} (honest : signer < 3) : ReceiveVote.Valid (rx inst).config (vote2 inst signer) := by
  refine ⟨rfl, rfl, signer, ?_, ?_⟩
  · match signer, honest with
    | 0, _ | 1, _ | 2, _ => rfl
  · classical
    change verify (backend2 inst) signer (project (preimage2 inst)) (sig2 signer) = true
    rw [verify_project]
    exact decide_eq_true ⟨2, preimage2 inst, logged2 inst honest, rfl⟩

def encode2 (v : Vote) : List UInt8 := [UInt8.ofNat v.signer]
def decode2 : List UInt8 → Option Vote
  | [b] => if b.toNat < 3 then some (vote2 inst b.toNat) else none
  | _ => none

def admission2 : VoteIngress.Admission := ⟨true,true,true,true,true,[99],byteIdentity inst.toList,4⟩

theorem members3 {v : Vote} (mem : v ∈ [vote2 inst 0,vote2 inst 1,vote2 inst 2]) :
    v = vote2 inst 0 ∨ v = vote2 inst 1 ∨ v = vote2 inst 2 := by
  simpa using mem

/-- Signers 0, 1 and 2 deliver their height-three Commit shares through
peers 10, 11 and 12 into an empty ingress queue. -/
noncomputable def burst : CommitteeHandoff.Burst (rx inst) where
  first := vote2 inst 0
  more := [vote2 inst 1,vote2 inst 2]
  fit := by
    refine ⟨by simp [CommitteeHandoff.receiver, next, CompiledValidateHeight.encode, quorum],
      (by decide : [0,1,2].Nodup), ?_⟩
    intro v mem
    rcases members3 inst mem with rfl | rfl | rfl <;>
      exact ⟨rfl, by simp [vote2, CommitteeHandoff.receiver, next, CompiledValidateHeight.encode]⟩
  valid := by
    intro v mem
    rcases members3 inst mem with rfl | rfl | rfl
    · exact valid2 inst (by decide)
    · exact valid2 inst (by decide)
    · exact valid2 inst (by decide)
  eligible := Or.inl (show (2:UInt8) ≤ 2 by decide)
  high := rfl
  aggregate := WitnessBase.agg
  canAggregate := ⟨_, rfl⟩
  raiseStage := WitnessBase.raise
  peer := fun v => v.signer + 10
  admission := admission2 inst
  encode := encode2
  decode := decode2 inst
  gates := ⟨rfl,rfl,rfl,rfl,rfl⟩
  frames := by
    intro v mem
    rcases members3 inst mem with rfl | rfl | rfl <;> exact ⟨rfl, rfl, by simp [vote2, admission2]⟩
  queue := {}
  emptyQueue := rfl
  every := 4
  capacity := (by decide : quorum 4 ≤ 4)

noncomputable def round : CommitteeCycle.Round 2 (nextHeight 2) next where
  base := base inst
  awake := rfl
  context := context
  projected := rfl
  burst := burst inst
  committee := FourValidatorExample.committee
  history := history2
  members := rfl
  backend := backend2 inst
  log := log2 inst
  uses := rfl
  reached := fun _ _ _ => True
  origin := VoteOrigin.honestOrigin_of_original _ (original2 inst)
  recorded := recorded2 inst _
  arrivals := fun _ _ _ _ _ _ => trivial
  height := (by decide : (3:UInt64) = nextHeight 2)
  view := rfl
  kind := rfl

end Successor

/-! ### Worker inputs, schedule and loop turns -/

def backoff : DriverPersistence.Backoff := ⟨2,8⟩

/-- The parent block's job at height one, still queued at the worker. -/
def parentQC : VotePool.QC :=
  ⟨⟨.commit,WitnessBase.instanceNat,WitnessBase.epochNat,1,0,WitnessBase.parentValue⟩,[0,1,2],0⟩
def olderJob : CommitApply.Head := ⟨1,401,402,parentQC⟩

def never : Nat → Bool := fun _ => false

/-- The first append attempt observes a Kura environment whose pool differs
from the body's, so it is refused and backs off for two milliseconds. -/
def refusingStore : KuraAppend.Env := {WitnessSession.store with pool := 2}

theorem refusedHere : ¬CertifiedStore.Admitted refusingStore WitnessSession.disk
    (WitnessSession.session.bodyOf WitnessSession.job.body) WitnessSession.job.qc := by
  rintro ⟨⟨pool,_⟩,_⟩
  exact absurd pool (by decide)

def refusedCursor : CommitApply.Cursor :=
  (CommitApply.complete backoff WitnessSession.session.store.tip WitnessSession.job .prepared
    (CommitApply.start WitnessSession.job .prepared {tail := []} 3 never true).1 4
    (CommitWorker.run (CertifiedStore.backend refusingStore WitnessSession.disk WitnessSession.session.bodyOf
      WitnessSession.session.calls) WitnessSession.job .append)).cursor

example : refusedCursor.retryAt = some 6 ∧ refusedCursor.failures = 1 := by decide +kernel

def work : WorkInputs WitnessBase.avail0 WitnessSession.session where
  driver := DriverPipeline.initial backoff 8 1000
  objects := WitnessSession.objects
  seq := 0
  queued := [olderJob]
  invariant := DriverBarrier.initialInvariant 8 1000
  covered := fun _ none => nomatch none
  b := backoff
  previous := 0
  tail := []
  historical := WitnessSession.historical
  ok := WitnessSession.ready
  journal := WitnessSession.journal
  cursor := refusedCursor
  now := 6
  release := fun _ => true
  appendDue := by decide +kernel
  later := 7
  released := fun _ => false
  count := 0
  localQueue := [.other 9]
  safe := by
    intro e mem
    rw [List.mem_singleton] at mem
    subst mem
    rfl

def limits : PipelineTiming.Limits := ⟨1,1,1,1,2,1,1,1,1⟩

def schedule (ts : DriverFairness.Stream) (first : (ts 0).now.val = 7) :
    PipelineTiming.Schedule work limits ts where
  installed := 0
  acquired := 1
  released := 2
  drained := 3
  prepared := 3
  retried := 4
  stored := 6
  archiveDone := 6
  refusals := 1
  archiveCursor := none
  acquisition := by decide
  safetyFile := by decide
  prefixLength := 1
  prefixService := .snoc (.nil _ _) 2 3 (by decide) (by decide)
    ⟨olderJob,[head WitnessBase.avail0.item],3,_,rfl,rfl,
      ((((((CommitApply.Trace.initial [head WitnessBase.avail0.item]).step (.poll 2 never false)).step
        (.done 2 (.prepared (some 88)))).step (.poll 2 never true)).step (.done 3 (.appended true none))).step
        (.poll 3 never true)).step (.done 3 (.published 3))⟩
  preparation := by decide
  appendRetries := .snoc (.nil _ _) 3 4 (by decide) (by decide)
    ⟨never,refusingStore,WitnessSession.disk,rfl,refusedHere,rfl⟩
  appendCall := by decide
  archives := .nil _ _
  finalReady := fun _ found => nomatch found
  publication := by decide
  collection := by rw [first]; decide

def clock (i : Nat) : DriverTick.Millis := ⟨7 + min i 12, by have := Nat.min_le_right i 12; omega⟩

/-- The view deadline is due at the first sample and serviced there. -/
def busy : DriverFeedback.Turn :=
  {now := clock 0, deadlines := fun k => if k = .view then some (clock 0) else none}

def stream : DriverFairness.Stream := fun i => if i = 0 then busy else {now := clock i}

theorem streamNow (i : Nat) : (stream i).now = clock i := by
  unfold stream
  split
  · rename_i zero; subst zero; rfl
  · rfl

theorem idle {i : Nat} (pos : i ≠ 0) : NodeTiming.dueSlots (stream i) = [] := by
  simp [stream, pos, NodeTiming.dueSlots]

theorem due0 : NodeTiming.dueSlots (stream 0) = [.view] := by decide +kernel

theorem clocked (ts : DriverFairness.Stream) (now : ∀ i, (ts i).now = clock i) :
    ∀ i, i+1 < (work.localQueue.length+1)*13 → (ts (i+1)).now.val ≤ (ts i).now.val + limits.turn := by
  intro i _
  rw [now, now]
  simp only [clock, limits]
  omega

theorem bounded (ts : DriverFairness.Stream) (now : ∀ i, (ts i).now = clock i) (i : Nat) :
    (ts i).now.val < DriverTick.maxMillis := by
  rw [now]
  simp only [clock, DriverTick.maxMillis, ViewDeadline.maxMillis]
  omega

theorem step : ∀ i, i+1 < (work.localQueue.length+1)*13 →
    (stream (i+1)).now.val ≤ (stream i).now.val + limits.turn :=
  clocked stream streamNow

theorem serviced : NodeTiming.Serviced stream ((work.localQueue.length+1)*13) where
  clock i _ := bounded stream streamNow i
  tick i _ due := by
    cases i with
    | zero =>
      have one : NodeTiming.dueSlots (stream (0+1)) = [] := idle (by decide)
      rw [due0, one]
      refine ⟨?_, ?_⟩
      · intro k gone
        cases gone
      · exact ⟨DriverTick.Slot.view, List.mem_singleton_self _, by simp⟩
    | succ j => exact absurd (idle (Nat.succ_ne_zero j)) due

theorem cooldown :
    TimerCooldown.Service stream (fun i k => i = 0 ∧ k = .view) ((work.localQueue.length+1)*13) where
  clock := serviced.clock
  tick i _ due := by
    cases i with
    | zero => exact ⟨DriverTick.Slot.view, by rw [due0]; exact List.mem_singleton_self _, rfl, rfl⟩
    | succ j => exact absurd (idle (Nat.succ_ne_zero j)) due
  spacing := by
    intro i j k lt _ si sj
    omega

theorem plain (ts : DriverFairness.Stream)
    (each : ∀ i, (ts i).reached = true ∧ (ts i).incoming = [] ∧ (ts i).handlerHalt = false) (n : Nat) :
    DriverFeedback.Live (DriverFairness.first ts n) := by
  intro t mem
  simp only [DriverFairness.first, List.mem_map, List.mem_range] at mem
  obtain ⟨i, _, rfl⟩ := mem
  obtain ⟨r, inc, hh⟩ := each i
  exact ⟨r, by simp [inc], hh⟩

theorem live : DriverFeedback.Live (DriverFairness.first stream ((work.localQueue.length+1)*13)) :=
  plain stream (fun i => by unfold stream; split <;> exact ⟨rfl, rfl, rfl⟩) _

/-- A second subsystem's deadline becomes due at the second sample, after the
view deadline was serviced there. `NodeTiming.Serviced` refuses this stream;
the cooldown alternative accepts it. -/
def rearming : DriverFairness.Stream := fun i =>
  if i = 0 then busy
  else if i = 1 then {now := clock 1, deadlines := fun k => if k = .build then some (clock 1) else none}
  else {now := clock i}

theorem rearmingNow (i : Nat) : (rearming i).now = clock i := by
  unfold rearming
  split
  · rename_i zero; subst zero; rfl
  · split
    · rename_i one; subst one; rfl
    · rfl

theorem rearming0 : NodeTiming.dueSlots (rearming 0) = [.view] := by decide +kernel
theorem rearming1 : NodeTiming.dueSlots (rearming 1) = [.build] := by decide +kernel
theorem rearmingIdle {i : Nat} (far : 2 ≤ i) : NodeTiming.dueSlots (rearming i) = [] := by
  simp [rearming, NodeTiming.dueSlots, show i ≠ 0 by omega, show i ≠ 1 by omega]

theorem notServiced : ¬NodeTiming.Serviced rearming ((work.localQueue.length+1)*13) := by
  intro s
  obtain ⟨sub,_⟩ := s.tick 0 (by decide) (by rw [rearming0]; simp)
  have kept := sub DriverTick.Slot.build (by rw [rearming1]; simp)
  rw [rearming0] at kept
  simp at kept

theorem rearmingService : TimerCooldown.Service rearming
    (fun i k => (i = 0 ∧ k = .view) ∨ (i = 1 ∧ k = .build)) ((work.localQueue.length+1)*13) where
  clock i _ := bounded rearming rearmingNow i
  tick i _ due := by
    match i with
    | 0 => exact ⟨DriverTick.Slot.view, by rw [rearming0]; exact List.mem_singleton_self _, Or.inl ⟨rfl,rfl⟩⟩
    | 1 => exact ⟨DriverTick.Slot.build, by rw [rearming1]; exact List.mem_singleton_self _, Or.inr ⟨rfl,rfl⟩⟩
    | j+2 => exact absurd (rearmingIdle (by omega)) due
  spacing := by
    intro i j k lt _ si sj
    rcases si with ⟨rfl,rfl⟩ | ⟨rfl,rfl⟩ <;> rcases sj with ⟨rfl,eq⟩ | ⟨rfl,eq⟩ <;>
      first | omega | cases eq

theorem rearmingLive : DriverFeedback.Live (DriverFairness.first rearming ((work.localQueue.length+1)*13)) :=
  plain rearming (fun i => by unfold rearming; split <;> (try split) <;> exact ⟨rfl, rfl, rfl⟩) _

/-- The successor install starts from the predecessor's installed tip. -/
def st : CommitInstall.State :=
  ⟨WitnessBase.tip1.fromQC (WitnessBase.qc 0) (WitnessBase.installEnv.exec WitnessBase.value.blockHash),[],
    WitnessBase.blocks⟩

example : st.tip = WitnessBase.site0.installed.tip := rfl

/-- `CompiledCycle.progress` with the due-slot service alternative. -/
theorem progressServiced :
    CompiledCycle.BoundaryRun (p := cut) (next := next) (later := later) (schedule stream rfl) projection 0 0 st
      WitnessBase.installEnv (round (WitnessBase.hash32 1)) :=
  CompiledCycle.progress (p := cut) (schedule stream rfl) projection rfl step (Or.inl serviced) live rfl 0 0
    st WitnessBase.installEnv rfl (round (WitnessBase.hash32 1)) size

/-- `CompiledCycle.progress` with the timer-cooldown alternative. -/
theorem progressCooldown :
    CompiledCycle.BoundaryRun (p := cut) (next := next) (later := later) (schedule stream rfl) projection 0 0 st
      WitnessBase.installEnv (round (WitnessBase.hash32 1)) :=
  CompiledCycle.progress (p := cut) (schedule stream rfl) projection rfl step (Or.inr ⟨_, cooldown⟩) live rfl 0 0
    st WitnessBase.installEnv rfl (round (WitnessBase.hash32 1)) size

/-- The cooldown alternative on a stream that `NodeTiming.Serviced` refuses. -/
theorem progressRearming :
    CompiledCycle.BoundaryRun (p := cut) (next := next) (later := later) (schedule rearming rfl) projection 0 0 st
      WitnessBase.installEnv (round (WitnessBase.hash32 1)) :=
  CompiledCycle.progress (p := cut) (schedule rearming rfl) projection rfl (clocked rearming rearmingNow)
    (Or.inr ⟨_, rearmingService⟩) rearmingLive rfl 0 0 st WitnessBase.installEnv rfl (round (WitnessBase.hash32 1)) size

/-! ## Hypotheses satisfied by unrelated data -/

/-- `Round.base`, its verifier and the burst fix the successor's instance
identity. Nothing ties it to the predecessor's formation domain: the same
predecessor run proceeds into a round on instance `hash32 9`. -/
theorem progressForeignInstance :
    CompiledCycle.BoundaryRun (p := cut) (next := next) (later := later) (schedule stream rfl) projection 0 0 st
      WitnessBase.installEnv (round (WitnessBase.hash32 9)) :=
  CompiledCycle.progress (p := cut) (schedule stream rfl) projection rfl step (Or.inl serviced) live rfl 0 0
    st WitnessBase.installEnv rfl (round (WitnessBase.hash32 9)) size

example : byteIdentity (WitnessBase.hash32 9).toList ≠ WitnessBase.instanceNat := by decide +kernel

/-- `same` compares only the notice projection of the tip: the successor
install state may carry an unrelated FIFO entry and an empty block store. -/
def stForeign : CommitInstall.State := ⟨st.tip,[⟨9,99,WitnessBase.qc 1,⟨1,1⟩⟩],fun _ => none⟩

theorem progressForeignState :
    CompiledCycle.BoundaryRun (p := cut) (next := next) (later := later) (schedule stream rfl) projection 0 0
      stForeign WitnessBase.installEnv (round (WitnessBase.hash32 1)) :=
  CompiledCycle.progress (p := cut) (schedule stream rfl) projection rfl step (Or.inl serviced) live rfl 0 0
    stForeign WitnessBase.installEnv rfl (round (WitnessBase.hash32 1)) size

/-- `PipelineTiming.olderStep` ignores its poll and reply times: the same
older-job round step at times 2 and 3 accepts a worker trace whose own poll
and completion happen at 100 and 200. -/
example : PipelineTiming.olderStep backoff (0,[olderJob,head WitnessBase.avail0.item]) 2 3
    (1,[head WitnessBase.avail0.item]) :=
  ⟨olderJob,[head WitnessBase.avail0.item],3,_,rfl,rfl,
    ((((((CommitApply.Trace.initial [head WitnessBase.avail0.item]).step (.poll 100 never false)).step
      (.done 100 (.prepared (some 88)))).step (.poll 100 never true)).step (.done 200 (.appended true none))).step
      (.poll 200 never true)).step (.done 200 (.published 3))⟩

/-- Refused append attempts choose their own Kura environment: `refusingStore`
(pool 2) is not the session's store (pool 1) that later admits the body. -/
example : refusingStore.pool ≠ WitnessSession.session.store.pool := by decide

/-- The Kura configuration the native session reads for height two places the
epoch end at ten; the Core's applied window ends it at two. -/
example : WitnessSession.kcfg.last ≠ current.epoch.last := by decide

/-- The Core's epoch identity for height two is unrelated to the epoch bytes
the predecessor's Commit votes signed. Only the successor is tied
(`Round.projected`). -/
example : current.epoch.id.context ≠ byteIdentity (WitnessBase.hash32 2).toList := by decide +kernel

end Sumeragi.CompiledCycleWitness
