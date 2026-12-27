import Sumeragi.PipelineTiming
import Sumeragi.CommitteeHandoff

/-! Bounded application of a boundary block followed by formation at the
height entered by that exact feedback callback. The predecessor clock stops
at local notice selection. The next receiver has finite quorum service and
its original signing, ingress capacity and stable-round obligations. -/
namespace Sumeragi.CommitteeCycle

open CommitteeHandoff NodeApplication CertifiedApply VotePool VoteAuthentication
open AppliedNotice AppliedWindow PipelineTiming

/-- If the predecessor is already the live tip's parent, resumption needs
the second configuration written by its boundary update. -/
def choose (tip applied : UInt64) (next later : Config) : UInt64 × Config :=
  if tip = applied then (nextHeight applied,next) else (laterHeight applied,later)

/-- The next round receives actual frames and an original signature log for
the epoch of the selected configuration. Honest committee keys are
unforgeable over the verification events the receiver reached, and every
burst vote was reached. The QC is computed by the receiver. -/
structure Round (tip target : UInt64) (cfg : Config) where
  base : ReceivedQuorum.Receiver
  awake : base.halted = false
  context : VotePreimage.Hash32
  projected : cfg.epoch.id.context = byteIdentity context.toList
  burst : Burst (receiver base tip target 0 cfg context)
  committee : Committee
  history : History committee
  members : cfg.committee = committee.members
  backend : Backend
  log : Log
  uses : base.config.verify = verify backend
  reached : VoteOrigin.Reached
  origin : VoteOrigin.HonestOrigin committee (domain (receiver base tip target 0 cfg context)) backend log reached
  recorded : Recorded history (domain (receiver base tip target 0 cfg context)) log
  arrivals : ∀ y ∈ burst.first :: burst.more, VoteOrigin.Seen reached (receiver base tip target 0 cfg context) y
  height : burst.first.fields.height = target
  view : burst.first.fields.view = 0
  kind : burst.first.fields.kind = .commit

/-- A successful drain from the quiet burst retains its signed fields even
when the ingress scheduler changes the relative order of peers. -/
private theorem signedFields {rx : ReceivedQuorum.Receiver} (b : Burst rx) {queued order qc}
    (admitted : IngressQuorum.admitBurst b.decode b.admission b.queue
      ((b.first :: b.more).map fun z => (b.peer z,b.encode z)) = some queued)
    (drain : VoteIngress.drain b.every queued (quorum rx.config.committee.length) =
      order.map (IngressQuorum.envelope b.peer))
    (formed : ReceivedQuorum.run rx b.aggregate b.raiseStage b.peer 0 empty order =
      some (quorum rx.config.committee.length,qc)) : qc.fields = b.first.fields := by
  have frames := IngressQuorum.admittedFrames b.decode b.admission b.peer b.encode b.queue
    (b.first :: b.more) b.gates b.frames
  have room : b.queue.rows.length + (b.first :: b.more).length ≤ b.admission.cap := by
    rw [b.emptyQueue,List.length_nil,Nat.zero_add,b.fit.1]; exact b.capacity
  have stored := Option.some.inj (admitted.symm.trans frames)
  rw [IngressQuorum.noEviction _ _ _ _ room,b.emptyQueue,List.nil_append] at stored
  have perm := VoteIngress.drain_perm queued b.every (quorum rx.config.committee.length)
    (by simp [stored,← b.fit.1])
  rw [drain] at perm
  have stable := (ReceivedQuorum.stableRun b.eligible b.aggregate (fun p s => (p,s)) b.raiseStage
    b.peer order empty 0).trans formed
  obtain ⟨idx,v,_,atVote,_,same,_⟩ :=
    ReceivedQuorum.runForms order (emptyCustody _ _) (fun _ _ held => held) stable
  have member := perm.mem_iff.mp (List.mem_map_of_mem (f := IngressQuorum.envelope b.peer)
    (List.mem_of_getElem? atVote))
  rw [stored] at member
  obtain ⟨original,within,equal⟩ := List.mem_map.mp member
  have identity : original = v := by
    simpa [IngressQuorum.envelope,VoteIngress.Envelope] using congrArg VoteIngress.Entry.payload equal
  exact same.trans (b.fit.2.2 v (identity ▸ within)).1

/-- Formation connects the receiver output to the exact scheduled height,
view zero, epoch and installed predecessor value. -/
structure Installed {cfg : Config} (st : CommitInstall.State) {target}
    (r : Round st.tip.height target cfg) (env : CommitInstall.Env) (qc : QC) : Prop where
  offered : ∃ queued order,
    IngressQuorum.admitBurst r.burst.decode r.burst.admission r.burst.queue
      ((r.burst.first :: r.burst.more).map fun z => (r.burst.peer z,r.burst.encode z)) = some queued ∧
    VoteIngress.drain r.burst.every queued (quorum cfg.committee.length) =
      order.map (IngressQuorum.envelope r.burst.peer) ∧
    ReceivedQuorum.run (receiver r.base st.tip.height target 0 cfg r.context) r.burst.aggregate
      r.burst.raiseStage r.burst.peer 0 empty order = some (quorum cfg.committee.length,qc)
  height : qc.fields.height = target
  consecutive : qc.fields.height.toNat = st.tip.height.toNat + 1
  view : qc.fields.view = 0
  kind : qc.fields.kind = .commit
  epoch : qc.fields.epoch = epochBytes cfg.epoch.id r.context
  certified : HonestCommitQC r.history qc.fields.view.toNat qc.fields.value
  accepted : CommitInstall.commitHeight env st false target .formed false qc =
    some (CommitInstall.install env st qc)
  retained : (CommitInstall.install env st qc).tip.commitQC = some qc ∧
    (CommitInstall.install env st qc).tip.prev = some st.tip.value ∧
    (CommitInstall.install env st qc).tip.prevQC = st.tip.commitQC

variable {c : Committee} {h : History c} {d : VotePoolAgreement.Domain}
  {f : VoteOrigin.Formation h d} {site : Site f} {a : Available site}
  {p : AtSite site} {x : NativeApply.Session} {w : WorkInputs a x} {l ts}
  {next later : Config}

local notation "choice" => choose p.live.tip.height a.body.height next later

/-- One execution from predecessor install to its bounded local dispatch,
followed by ingress and install of the successor chosen by that dispatch.
The elapsed bound applies to the predecessor. The following quiet burst is
counted in serviced votes. -/
def Cycle (timing : Schedule w l ts) (v : Projection a x.config p.live)
    (genesis round : UInt64) (st : CommitInstall.State) (env : CommitInstall.Env)
    (r : Round st.tip.height choice.1 choice.2) : Prop :=
  ∃ run : Service a p x, ∃ cursor i qc, run.toWork = timing.work ∧ Completed run v ∧
      run.turns = DriverFairness.first ts ((w.localQueue.length+1)*13) ∧
      i < (w.localQueue.length+1)*13 ∧
      (ts i).now.val ≤ timing.installed + l.beforePoll (before w.objects w.driver w.queued).length
        timing.refusals w.count + ((w.localQueue.length+1)*13-1)*l.turn ∧
      DriverFeedback.opportunities (run.turns.take i) = w.localQueue.length ∧
      selected run cursor i = some (.notice (CommitApply.appliedEvent (head a.item) x.config)) ∧
      (completion run cursor).event = some (CommitApply.appliedEvent (head a.item) x.config) ∧
      readNotice v.decode (selected run cursor i) = some (event a p v) ∧
      ((readNotice v.decode (selected run cursor i)).bind
        (fun e => (HeightResume.callback v.headers CompiledValidateHeight.valid p.live e genesis round true).map (·.action))) =
        some (.enter choice.1 0 choice.2) ∧
      Installed st r env qc ∧
      TipWindow.Run (boot p) [] (TipWindow.afterCommit (updated a p v) st.tip qc
        (env.exec qc.fields.value.blockHash)) (p.outstanding.tail ++ [qc])
        (p.acceptedBefore + p.older.length + 1)

private theorem finish (timing : Schedule w l ts) (v : Projection a x.config p.live)
    (applied : NodeTiming.AppliedWithin timing.work v ts
      (timing.installed + l.beforePoll (before w.objects w.driver w.queued).length timing.refusals w.count +
        ((w.localQueue.length+1)*13-1)*l.turn))
    (out : v.update = .boundary next later) (genesis round : UInt64)
    (st : CommitInstall.State) (env : CommitInstall.Env)
    (same : noticeTip st.tip = (updated a p v).tip) (r : Round st.tip.height choice.1 choice.2) :
    Cycle timing v genesis round st env r := by
  obtain ⟨run,sameWork,done,turns,cursor,i,within,bound,position,picked,emitted,read⟩ :=
    applied
  have entry : (HeightResume.resume (updated a p v) genesis round true).action =
      .enter choice.1 0 choice.2 := by
    rw [done.boundary out genesis round]
    by_cases eq : p.live.tip.height = a.body.height <;> simp [choose,eq]
  obtain ⟨queued,order,qc,admitted,drained,formed,accepted,certified,_,past⟩ :=
    successor done entry st env same r.base r.awake r.context r.projected r.burst r.members
      r.uses r.origin r.recorded r.arrivals r.height r.view r.kind
  have fields := signedFields r.burst admitted drained formed
  have installed := CommitInstall.installedTip env st qc
  refine ⟨run,cursor,i,qc,sameWork,done,turns,within,bound,position,picked,emitted,read,?_,?_,past⟩
  · rw [read,Option.bind_some]
    have callback : HeightResume.callback v.headers CompiledValidateHeight.valid p.live (event a p v) genesis round true =
        some (HeightResume.resume (updated a p v) genesis round true) :=
      HeightResume.callback_iff.mpr ⟨_,done.accepted,rfl⟩
    simp [callback,entry]
  · refine ⟨⟨queued,order,admitted,drained,formed⟩,?_,?_,?_,?_,?_,certified,accepted,
      installed.2.2.1,installed.2.2.2.1,installed.2.2.2.2.1⟩
    · exact (congrArg Fields.height fields).trans r.height
    · have previous : st.tip.height = p.live.tip.height := congrArg Tip.height same
      rw [(congrArg Fields.height fields).trans r.height,previous]
      exact (HeightResume.entered done.accepted entry).2.1
    · exact (congrArg Fields.view fields).trans r.view
    · exact (congrArg Fields.kind fields).trans r.kind
    · exact (congrArg Fields.epoch fields).trans (r.burst.valid r.burst.first (by simp)).2.1

/-- Progress when each pending due slot drains. -/
theorem boundaryCycle (timing : Schedule w l ts) (v : Projection a x.config p.live)
    (original : (x.bodyOf a.body.bodyId).head f.qc = head a.item)
    (step : ∀ i, i+1 < (w.localQueue.length+1)*13 → (ts (i+1)).now.val ≤ (ts i).now.val + l.turn)
    (service : NodeTiming.Serviced ts ((w.localQueue.length+1)*13))
    (openLoop : DriverFeedback.Live (DriverFairness.first ts ((w.localQueue.length+1)*13)))
    (out : v.update = .boundary next later) (genesis round : UInt64)
    (st : CommitInstall.State) (env : CommitInstall.Env)
    (same : noticeTip st.tip = (updated a p v).tip) (r : Round st.tip.height choice.1 choice.2) :
    Cycle timing v genesis round st env r :=
  finish timing v (appliedFromInstall timing v original step service openLoop) out genesis round st env same r

/-- Progress when serviced timer slots can rearm after their cooldown. -/
theorem boundaryCycleCooldown (timing : Schedule w l ts) (v : Projection a x.config p.live)
    (original : (x.bodyOf a.body.bodyId).head f.qc = head a.item)
    (step : ∀ i, i+1 < (w.localQueue.length+1)*13 → (ts (i+1)).now.val ≤ (ts i).now.val + l.turn)
    {served : Nat → DriverTick.Slot → Prop}
    (service : TimerCooldown.Service ts served ((w.localQueue.length+1)*13))
    (openLoop : DriverFeedback.Live (DriverFairness.first ts ((w.localQueue.length+1)*13)))
    (out : v.update = .boundary next later) (genesis round : UInt64)
    (st : CommitInstall.State) (env : CommitInstall.Env)
    (same : noticeTip st.tip = (updated a p v).tip) (r : Round st.tip.height choice.1 choice.2) :
    Cycle timing v genesis round st env r :=
  finish timing v (appliedFromInstallCooldown timing v original step service openLoop) out genesis round st env same r

end Sumeragi.CommitteeCycle
