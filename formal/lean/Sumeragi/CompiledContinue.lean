import Sumeragi.CompiledCycle
import Sumeragi.CompiledCycleWitness

/-! Liveness for an ordinary continuation inside an epoch, and the other
combinations of update kind and awaiting flag at one observed input position.

`CompiledCycle.progress` covers an epoch-boundary notice handled while the Core
awaits height entry. Here the notice carries `.continuation slot` and the Core
is in the height it entered when it committed the predecessor:

* `delivered` is the predecessor half of `CompiledCycle.BoundaryRun` for any
  awaiting flag: the worker schedule and loop service select the original
  notice, the compiled dispatcher (`InputMachine.compiledHandle`,
  `CompiledDispatch.appliedCall`) hands it to the compiled window
  (`CompiledWindow.applyNotice`) and the compiled callback
  (`CompiledEnter.callback`), and the emitted occurrence went through the
  compiled install, flush and commit route (`CompiledInstall`, `CompiledFlush`,
  `CompiledCommitRoute`). The callback returns `HeightResume.resume`'s action.
* `succeeds` is the successor half for any target and ready configuration: the
  next committee's serviced quorum forms the CommitQC at the target, the
  compiled commit_height guard accepts it, and the application window extends.
* `continuation`: not awaiting (`Active`), the notice is for the live tip, the
  watermark advances to it, `CompiledResume.dispatch` takes its `maybeExecute`
  arm, the current height's configuration stays ready, the next height's slot
  is published, and the quorum installs the current height's CommitQC.
  `followingEntry` adds what the published slot gives the next entry: on a ready
  slot the compiled entry gate accepts view zero; on a pending slot it waits for
  the boundary notice that `CompiledCycle.progress` handles.
* `boundaryActiveUnreachable`, `activeParentUnreachable`, `idleUnreachable`:
  a boundary notice never meets a Core that is not awaiting, a Core that is not
  awaiting never receives its tip's parent's notice, and the `idle` arm of the
  callback never runs.
* `awaitingParentReady`, `awaitingParentPending`, `awaitingCurrent`, `entered`:
  awaiting with a continuation. At the parent a ready slot enters the tip's
  successor at view zero and a pending slot waits; at the tip the entry reads
  the slot after the tip. Every entry is followed by the quorum's installation.

Hypotheses. T: timing or service assumption. C: cryptographic or fault-bound
assumption. R: statement about repository Rust not derived here (named).
O: the observation itself.

* `timing : Schedule w l ts` T (body, persistence, worker, archive and
  publication delays) and R (the iroha_core `ExecSched` worker, `Kura` append and
  publication through `WorkInputs`, `Ready`, `JournalReady`, `Historical`).
* `v : Projection` O for `decode`, `update`, `decoded`, `height`, `hash`; R for
  `headers` (header admission) and `plan` (the window's slots are the Core's,
  checked by the compiled validator).
* `original` R (`Kura` body store returns the installed body's header).
* `step`, `service`, `live` T (clock budget per turn, timer service by one of
  the two alternatives, the event loop keeps running).
* `same` R (the successor installation reads the Core's tip after this notice).
* `active : Active p.live round cfg` R: `Core::commit_height` step 5 (round.rs)
  entered `tip + 1` through `Core::enter_height`, which read that ready slot,
  and `Core::on_block_applied` never replaces a ready slot above the pruning
  floor. With `awaiting = true` the callback ignores `round`, so the awaiting
  theorems have no position premise.
* `r : Round` C (`Round.origin`: honest committee keys are unforgeable over the
  reached verifications; the committee's fault bound), T (the burst arrives at
  an empty ingress queue), R (`Round.base` is the receiver left by
  `Core::enter_height`; `Round.recorded`: `record_vote`/`persist`; `arrivals`:
  `ReceiveVote` verifies before `pool_insert`).
* `size` (awaiting only) R: the committee constructed by `Committee::new` has at
  most 1024 keys, so the checked cache-capacity product fits.

Implicit in the variables: the formation `f`, its install `site`, the body's
availability `a`, the cut `p`, the session `x` and `w : WorkInputs a x`, with
the same classification as for `CompiledCycle.progress`. Normal returns only;
dev-profile MIR. -/
namespace Sumeragi.CompiledContinue

open VotePool VoteAuthentication CertifiedApply NodeApplication AppliedNotice
open PipelineTiming CommitteeCycle CompiledDispatch
open TipWindow (sat sat_nat)

private theorem turnIndex {q ready t turns i} (observed : turnAt q turns i = some (ready,t)) :
    turns[i]? = some t := by
  induction turns generalizing q i with
  | nil => simp [turnAt] at observed
  | cons x rest ih =>
    cases reached : x.reached <;> cases i <;> simp_all [turnAt]
    exact ih observed

/-- Where a Core that is not awaiting stands when the notice is selected: in
the height after its tip, whose ready configuration is still in its window.
R: `Core::commit_height` step 5 and `Core::enter_height` (round.rs); not
derived here. -/
structure Active (s : State) (round : UInt64) (cfg : Config) : Prop where
  next : round.toNat = s.tip.height.toNat + 1
  ready : s.slots round = some (.ready cfg)

private def sampleConfig : Config := ⟨⟨⟨1,0⟩,0,0,1,10,0⟩,[0,1,2,3],0⟩

/-- `Active` can hold: a Core at tip two whose window holds height three. -/
example : Active ⟨1,⟨2,0,none⟩,fun i => if i = 3 then some (.ready sampleConfig) else none⟩ 3 sampleConfig :=
  ⟨by decide, by decide⟩

variable {c : Committee} {h : History c} {d : VotePoolAgreement.Domain}
  {f : VoteOrigin.Formation h d} {site : Site f} {a : Available site}
  {p : AtSite site} {x : NativeApply.Session} {w : WorkInputs a x} {l ts}

local notation "raw" => CommitApply.appliedEvent (head a.item) x.config

/-! ## The predecessor half -/

/-- One FIFO occurrence from worker emission to the callback's action, for
either awaiting flag. The first twelve conjuncts of `CompiledCycle.BoundaryRun`
with `awaiting` and `act` in place of `true` and the boundary entry. -/
def Delivery (timing : Schedule w l ts) (v : Projection a x.config p.live)
    (genesis round : UInt64) (awaiting : Bool) (act : HeightResume.Action) : Prop :=
  ∃ run : Service a p x, ∃ cursor i ready,
    run.toWork = timing.work ∧ Completed run v ∧
    run.turns = DriverFairness.first ts ((w.localQueue.length+1)*13) ∧
    i < (w.localQueue.length+1)*13 ∧
    (ts i).now.val ≤ timing.installed + l.beforePoll (before w.objects w.driver w.queued).length
      timing.refusals w.count + ((w.localQueue.length+1)*13-1)*l.turn ∧
    DriverFeedback.opportunities (run.turns.take i) = w.localQueue.length ∧
    (completion run cursor).event = some raw ∧ selected run cursor i = some (.notice raw) ∧
    turnAt (DriverFeedback.collect ⟨false,run.localQueue⟩ ((completion run cursor).event.toList.map
      DriverFeedback.Item.worker)) run.turns i = some (ready,ts i) ∧ CompiledCycle.Calls ready (ts i) raw ∧
    (((CompiledCycle.install site.env site.state f.qc).result.emitted[a.older.length]?).map
      (CompiledCycle.routeCommit w)) = some (before w.objects w.driver w.queued ++ [head a.item]) ∧
    (((appliedCall (handle .blockApplied ready.halted) raw).bind (notice v.decode)).bind
      (fun e => (CompiledEnter.callback v.headers p.live e genesis round awaiting).map (·.action))) =
      some act

/-- The compiled callback on a Core that is not awaiting needs no capacity
premise: dispatch never calls entry. -/
theorem observe_false (s : State) (g height : UInt64) :
    CompiledEnter.observe s g height false = some (HeightResume.resume s g height false) := by
  by_cases active : sat s.applied 1 = height <;>
    simp [CompiledEnter.observe,CompiledResume.dispatch,CompiledResume.anchor,HeightResume.resume,active]

theorem callback_false (hd : Headers) (s : State) (e : AppliedNotice.Event) (g height : UInt64) :
    CompiledEnter.callback hd s e g height false =
      HeightResume.callback hd CompiledValidateHeight.valid s e g height false := by
  rw [CompiledEnter.callback, CompiledWindow.consume_eq, HeightResume.callback]
  cases consume hd CompiledValidateHeight.valid s e with
  | none => rfl
  | some xs => exact observe_false _ _ _

/-- The predecessor half from the same service premises as
`CompiledCycle.progress`, for either awaiting flag. The capacity premise is
needed only when the Core awaits. -/
theorem delivered (timing : Schedule w l ts) (v : Projection a x.config p.live)
    (original : (x.bodyOf a.body.bodyId).head f.qc = head a.item)
    (step : ∀ i, i+1 < (w.localQueue.length+1)*13 → (ts (i+1)).now.val ≤ (ts i).now.val + l.turn)
    (service : NodeTiming.Serviced ts ((w.localQueue.length+1)*13) ∨
      ∃ served, TimerCooldown.Service ts served ((w.localQueue.length+1)*13))
    (live : DriverFeedback.Live (DriverFairness.first ts ((w.localQueue.length+1)*13)))
    (genesis round : UInt64) (awaiting : Bool)
    (size : awaiting = true → ∀ cfg, (updated a p v).slots (sat p.live.tip.height 1) = some (.ready cfg) →
      CompiledEnter.Capacity cfg) :
    Delivery timing v genesis round awaiting (HeightResume.resume (updated a p v) genesis round awaiting).action := by
  have applied : NodeTiming.AppliedWithin timing.work v ts (timing.installed +
      l.beforePoll (before w.objects w.driver w.queued).length timing.refusals w.count +
      ((w.localQueue.length+1)*13-1)*l.turn) := by
    rcases service with due | ⟨_, cooldown⟩
    · exact appliedFromInstall timing v original step due live
    · exact appliedFromInstallCooldown timing v original step cooldown live
  obtain ⟨run,sameWork,done,turns,cursor,i,within,bound,position,picked,emitted,read⟩ := applied
  obtain ⟨ready,t,atTurn,alive,forward⟩ := selectedCall picked
  have exactTurn := turnIndex atTurn
  rw [turns] at exactTurn
  have eq : ts i = t := by simpa [DriverFairness.first,List.getElem?_map,List.getElem?_range,within] using exactTurn
  subst t
  have selectedHere : (DriverFeedback.select ready (ts i)).1 = .notice raw := by
    have hit := turnAt_eq (DriverFeedback.collect ⟨false,run.localQueue⟩
      ((completion run cursor).event.toList.map DriverFeedback.Item.worker)) run.turns i
    rw [atTurn,Option.map_some] at hit
    exact Option.some.inj (hit.trans picked)
  change appliedCall (handle .blockApplied ready.halted) raw = some raw at forward
  have pop := InputMachine.noticeSelected selectedHere
  refine ⟨run,cursor,i,ready,sameWork,done,turns,within,bound,position,emitted,picked,atTurn,
    ⟨alive,(pop 0 []).1,fun old ingress => (pop old ingress).2,
      fun applied refuse reduce => InputMachine.compiledHandle _ _ applied _ _ _ reduce
        (DriverFeedback.admitWorker (refuse applied) _),forward⟩,
    CompiledCycle.delivery w,?_⟩
  have decoded : notice v.decode raw = some (event a p v) := by
    simpa only [picked, readNotice] using read
  have normal : CompiledEnter.callback v.headers p.live (event a p v) genesis round awaiting =
      HeightResume.callback v.headers CompiledValidateHeight.valid p.live (event a p v) genesis round awaiting := by
    cases awaiting with
    | false => exact callback_false _ _ _ _ _
    | true =>
      exact CompiledEnter.callback_eq v.headers p.live (event a p v) genesis round true (by
        intro xs accepted cfg found
        have eq := Option.some.inj (accepted.symm.trans done.accepted)
        subst xs
        exact size rfl cfg found)
  have resumed : HeightResume.callback v.headers CompiledValidateHeight.valid p.live (event a p v) genesis round
      awaiting = some (HeightResume.resume (updated a p v) genesis round awaiting) :=
    HeightResume.callback_iff.mpr ⟨_,done.accepted,rfl⟩
  rw [forward, Option.bind_some, decoded, Option.bind_some, normal, resumed]
  rfl

/-! ## The successor half -/

/-- The last six conjuncts of `CompiledCycle.BoundaryRun` for any target and
ready configuration. -/
def Succeeds (v : Projection a x.config p.live) {target : UInt64} {cfg : Config}
    (st : CommitInstall.State) (env : CommitInstall.Env) (r : Round st.tip.height target cfg) : Prop :=
  ∃ qc, Installed st r env qc ∧
    (∀ verified, CompiledCommitHeight.run false qc.fields.kind qc.fields.height target .formed verified =
      (false,true)) ∧
    (CompiledCycle.install env st qc).tip.commitQC = some qc ∧
    (CompiledCycle.install env st qc).tip.prev = some st.tip.value ∧
    (CompiledCycle.install env st qc).tip.prevQC = st.tip.commitQC ∧
    TipWindow.Run (boot p) [] (TipWindow.afterCommit (updated a p v) st.tip qc
      (env.exec qc.fields.value.blockHash)) (p.outstanding.tail ++ [qc])
      (p.acceptedBefore + p.older.length + 1)

/-- The successor's serviced quorum forms a CommitQC with the signed fields of
the first burst vote, and the compiled guard installs it on the tip, at any
consecutive target. -/
theorem installedAt {target : UInt64} {cfg : Config} (st : CommitInstall.State) (env : CommitInstall.Env)
    (cons : st.tip.height.toNat + 1 = target.toNat) (r : Round st.tip.height target cfg) :
    ∃ qc, Installed st r env qc ∧ qc.fields = r.burst.first.fields := by
  have ahead : st.tip.height < r.burst.first.fields.height := by
    apply UInt64.lt_iff_toNat_lt.mpr
    rw [r.height,← cons]
    omega
  obtain ⟨queued,ordered,qc,admitted,_,drained,formed,fields,cert⟩ :=
    VoteOrigin.burstCertificate (CommitteeHandoff.receiver r.base st.tip.height target 0 cfg r.context)
      r.members r.uses r.origin r.recorded r.burst.aggregate r.burst.raiseStage r.burst.peer
      r.burst.first r.burst.more r.burst.fit r.burst.valid r.arrivals
      ⟨r.awake,ahead,r.height,rfl,(ReceiveVote.near_iff _ _).mpr
        (by rw [r.view]; exact ⟨by simp [CommitteeHandoff.receiver],by simp [CommitteeHandoff.receiver]⟩)⟩
      r.burst.eligible r.burst.high r.burst.canAggregate r.burst.admission r.burst.decode r.burst.encode
      r.burst.gates r.burst.frames r.burst.queue r.burst.every r.burst.emptyQueue r.burst.capacity
  have qheight : qc.fields.height = target := (congrArg Fields.height fields).trans r.height
  have qkind : qc.fields.kind = .commit := (congrArg Fields.kind fields).trans r.kind
  have tip := CommitInstall.installedTip env st qc
  have installed : Installed st r env qc := by
    refine ⟨⟨queued,ordered,admitted,drained,formed⟩,qheight,?_,(congrArg Fields.view fields).trans r.view,qkind,
      (congrArg Fields.epoch fields).trans (r.burst.valid r.burst.first (by simp)).2.1,?_,
      CommitInstall.commits_iff.mpr ⟨rfl,qkind,qheight,Or.inl rfl,rfl⟩,tip.2.2.1,tip.2.2.2.1,tip.2.2.2.2.1⟩
    · rw [qheight,← cons]
    · rw [fields]
      simpa [VotePoolAgreement.event,r.kind,HonestCommitQC] using cert
  exact ⟨qc,installed,fields⟩

/-- The successor's serviced quorum installs at any consecutive target whose
configuration is ready in the published window. -/
theorem succeeds (v : Projection a x.config p.live) {target : UInt64} {cfg : Config}
    (st : CommitInstall.State) (env : CommitInstall.Env)
    (same : noticeTip st.tip = (updated a p v).tip)
    (cons : st.tip.height.toNat + 1 = target.toNat)
    (ready : (updated a p v).slots target = some (.ready cfg))
    (r : Round st.tip.height target cfg) : Succeeds v st env r := by
  obtain ⟨qc,installed,_⟩ := installedAt st env cons r
  have qkind := installed.kind
  have qheight := installed.height
  obtain ⟨_,_,_,⟨tail,eq,run⟩,_,_⟩ := accept a p v
  refine ⟨qc,installed,?_,?_,?_,?_,?_⟩
  · intro verified
    simp [CompiledCommitHeight.run,CompiledCommitHeight.trusted,qkind,qheight]
  · simpa only [CompiledCycle.install_eq] using installed.retained.1
  · simpa only [CompiledCycle.install_eq] using installed.retained.2.1
  · simpa only [CompiledCycle.install_eq] using installed.retained.2.2
  · rw [eq]
    exact run.commit _ _ _ cfg same qkind (by rw [qheight]; exact cons) (by rw [qheight]; exact ready)

/-- The boundary case of `CompiledCycle.progress` is the conjunction of the
two halves. -/
theorem boundaryRun_iff {timing : Schedule w l ts} {v : Projection a x.config p.live}
    {genesis round : UInt64} {st : CommitInstall.State} {env : CommitInstall.Env} {next later : Config}
    {r : Round st.tip.height (choose p.live.tip.height a.body.height next later).1
      (choose p.live.tip.height a.body.height next later).2} :
    CompiledCycle.BoundaryRun (next := next) (later := later) timing v genesis round st env r ↔
      Delivery timing v genesis round true (.enter (choose p.live.tip.height a.body.height next later).1 0
        (choose p.live.tip.height a.body.height next later).2) ∧ Succeeds v st env r := by
  constructor
  · rintro ⟨run,cursor,i,qc,ready,c1,c2,c3,c4,c5,c6,c7,c8,c9,c10,c11,c12,c13,c14,c15,c16,c17,c18⟩
    exact ⟨⟨run,cursor,i,ready,c1,c2,c3,c4,c5,c6,c7,c8,c9,c10,c11,c12⟩,⟨qc,c13,c14,c15,c16,c17,c18⟩⟩
  · rintro ⟨⟨run,cursor,i,ready,c1,c2,c3,c4,c5,c6,c7,c8,c9,c10,c11,c12⟩,⟨qc,c13,c14,c15,c16,c17,c18⟩⟩
    exact ⟨run,cursor,i,qc,ready,c1,c2,c3,c4,c5,c6,c7,c8,c9,c10,c11,c12,c13,c14,c15,c16,c17,c18⟩

/-! ## Where a Core that is not awaiting stands -/

/-- The cut's live window is bounded, from the checked startup window. -/
theorem liveBounded (p : AtSite site) : TipWindow.Bounded p.live := by
  have b := TipWindow.checkedInitial p.domain p.checked
  obtain ⟨_,_,_,_,past⟩ :=
    p.past.headAfter rfl b _ _ p.cfg p.same site.kind p.consecutive p.ready rfl p.intervening
  exact past.bounded b

/-- Not awaiting, the notice is for the live tip itself and the Core is in the
height after it. The parent placement would put the Core's ready slot three
heights above the applied watermark, outside the window. -/
theorem activeAtCurrent (p : AtSite site) {config} (v : Projection a config p.live)
    {round : UInt64} {cfg : Config} (active : Active p.live round cfg) :
    p.live.tip.height = a.body.height ∧ round = AppliedWindow.nextHeight a.body.height := by
  obtain ⟨_,_,ok,_⟩ := accept a p v
  have fits := v.plan.1
  have next := (AppliedNotice.accepted.mp ok).1
  change a.body.height.toNat = p.live.applied.toNat + 1 at next
  rcases (HeightResume.placement ok).2.2 with here | parent
  · change p.live.tip.height = a.body.height at here
    refine ⟨here,UInt64.toNat_inj.mp ?_⟩
    rw [active.next,(AppliedWindow.indices fits).1,here]
  · exfalso
    change p.live.tip.height.toNat = a.body.height.toNat + 1 at parent
    have window := (liveBounded p).window round _ active.ready
    rw [active.next] at window
    omega

/-- A boundary notice never reaches a Core that is not awaiting: the boundary
plan needs the slot after the tip pending, `Active` needs it ready. -/
theorem boundaryAwaits (p : AtSite site) {config} (v : Projection a config p.live) {n l : Config}
    (out : v.update = .boundary n l) (round : UInt64) (cfg : Config) : ¬ Active p.live round cfg := by
  intro active
  obtain ⟨_,isNext⟩ := activeAtCurrent p v active
  have plan := v.plan
  rw [out] at plan
  obtain ⟨_,_,_,_,_,sched⟩ := plan
  have pending := sched.2.2.2.2.2.1
  rw [← isNext,active.ready] at pending
  cases pending

theorem boundaryActiveUnreachable {config} :
    ¬ ∃ (p : AtSite site) (v : Projection a config p.live) (n l : Config) (round : UInt64) (cfg : Config),
      v.update = .boundary n l ∧ Active p.live round cfg := by
  rintro ⟨p,v,n,l,round,cfg,out,active⟩
  exact boundaryAwaits p v out round cfg active

theorem activeParentUnreachable {config} :
    ¬ ∃ (p : AtSite site) (_v : Projection a config p.live) (round : UInt64) (cfg : Config),
      Active p.live round cfg ∧ p.live.tip.height.toNat = a.body.height.toNat + 1 := by
  rintro ⟨p,v,round,cfg,active,parent⟩
  rw [(activeAtCurrent p v active).1] at parent
  omega

/-- Not awaiting, the callback always takes `maybeExecute`. -/
theorem activeResume (p : AtSite site) {config} (v : Projection a config p.live)
    {round : UInt64} {cfg : Config} (active : Active p.live round cfg) (genesis : UInt64) :
    (HeightResume.resume (updated a p v) genesis round false).action = .maybeExecute := by
  obtain ⟨_,_,ok,_⟩ := accept a p v
  have here := (activeAtCurrent p v active).1
  change (HeightResume.resume (publish p.live (event a p v) (some (AppliedWindow.writes a.body.height v.update)))
    genesis round false).action = _
  rw [HeightResume.active ok]
  rw [if_pos]
  change a.body.height.toNat + 1 = round.toNat
  rw [active.next,here]

theorem idleUnreachable {config} :
    ¬ ∃ (p : AtSite site) (v : Projection a config p.live) (round : UInt64) (cfg : Config) (genesis : UInt64),
      Active p.live round cfg ∧ (HeightResume.resume (updated a p v) genesis round false).action = .idle := by
  rintro ⟨p,v,round,cfg,genesis,active,idle⟩
  rw [activeResume p v active genesis] at idle
  cases idle

/-! ## Ordinary continuation -/

/-- Progress for an ordinary continuation: the predecessor's notice is
selected and handled by the compiled callback on a Core that is not awaiting,
the applied watermark reaches the notice, `CompiledResume.dispatch` takes its
`maybeExecute` arm, the Core stays in `round = notice + 1`, whose ready
configuration survives publication, the slot for `round + 1` holds the
notice's continuation slot, and the quorum installs `round`'s CommitQC on the
tip. -/
def ContinueRun (timing : Schedule w l ts) (v : Projection a x.config p.live) (genesis round : UInt64)
    (slot : Slot) (st : CommitInstall.State) (env : CommitInstall.Env) {cfg : Config}
    (r : Round st.tip.height round cfg) : Prop :=
  p.live.tip.height = a.body.height ∧ round = AppliedWindow.nextHeight a.body.height ∧
  (updated a p v).applied = a.body.height ∧
  CompiledResume.dispatch (updated a p v).applied (updated a p v).tip.height round false (updated a p v).slots =
    .maybeExecute ∧
  (updated a p v).slots round = some (.ready cfg) ∧
  (updated a p v).slots (AppliedWindow.laterHeight a.body.height) = some slot ∧
  Delivery timing v genesis round false .maybeExecute ∧
  Succeeds v st env r

/-- Conditional liveness for an ordinary continuation, from the service
premises of `CompiledCycle.progress`, with `Active` in place of the boundary
and awaiting restriction and no capacity premise. -/
theorem continuation (timing : Schedule w l ts) (v : Projection a x.config p.live)
    (original : (x.bodyOf a.body.bodyId).head f.qc = head a.item)
    (step : ∀ i, i+1 < (w.localQueue.length+1)*13 → (ts (i+1)).now.val ≤ (ts i).now.val + l.turn)
    (service : NodeTiming.Serviced ts ((w.localQueue.length+1)*13) ∨
      ∃ served, TimerCooldown.Service ts served ((w.localQueue.length+1)*13))
    (live : DriverFeedback.Live (DriverFairness.first ts ((w.localQueue.length+1)*13)))
    (genesis round : UInt64) (st : CommitInstall.State) (env : CommitInstall.Env)
    (same : noticeTip st.tip = (updated a p v).tip)
    {slot : Slot} (out : v.update = .continuation slot)
    {cfg : Config} (active : Active p.live round cfg)
    (r : Round st.tip.height round cfg) :
    ContinueRun timing v genesis round slot st env r := by
  obtain ⟨atTip,isNext⟩ := activeAtCurrent p v active
  have fits := v.plan.1
  have live' : p.live.tip.height.toNat ≤ a.body.height.toNat + 1 := by rw [atTip]; omega
  have keep : (updated a p v).slots round = some (.ready cfg) := by
    change AppliedNotice.install p.live.tip.height p.live.slots
      (AppliedWindow.writes a.body.height v.update) round = _
    rw [isNext,v.plan.next live',out]
    change p.live.slots (AppliedWindow.nextHeight a.body.height) = _
    rw [← isNext]
    exact active.ready
  have later : (updated a p v).slots (AppliedWindow.laterHeight a.body.height) = some slot := by
    change AppliedNotice.install p.live.tip.height p.live.slots
      (AppliedWindow.writes a.body.height v.update) (AppliedWindow.laterHeight a.body.height) = _
    rw [v.plan.later live',out]
    rfl
  have satNext : sat a.body.height 1 = round := by
    apply UInt64.toNat_inj.mp
    rw [sat_nat,active.next,atTip]
    omega
  have dispatch : CompiledResume.dispatch (updated a p v).applied (updated a p v).tip.height round false
      (updated a p v).slots = .maybeExecute := by
    change CompiledResume.dispatch a.body.height p.live.tip.height round false _ = _
    simp [CompiledResume.dispatch,satNext]
  have del := delivered timing v original step service live genesis round false (fun no => absurd no (by decide))
  rw [activeResume p v active genesis] at del
  have cons : st.tip.height.toNat + 1 = round.toNat := by
    have height : st.tip.height = p.live.tip.height := congrArg Tip.height same
    rw [height,active.next]
  exact ⟨atTip,isNext,rfl,dispatch,keep,later,del,succeeds v st env same cons keep r⟩

/-- What the published slot gives the next entry, which `commit_height` calls
after committing `round`. On a ready slot the compiled entry gate accepts view
zero at `round + 1`; on a pending slot it waits for the boundary notice, the
case of `CompiledCycle.progress`. -/
theorem followingEntry (p : AtSite site) {config} (v : Projection a config p.live) {slot : Slot}
    (out : v.update = .continuation slot) (genesis : UInt64) :
    (∀ l, slot = .ready l → CompiledEnter.Capacity l →
      CompiledEnter.outcome (updated a p v).applied genesis (AppliedWindow.laterHeight a.body.height)
        ((updated a p v).slots (AppliedWindow.laterHeight a.body.height)) =
        some (.enter (AppliedWindow.laterHeight a.body.height) 0 l)) ∧
    (∀ b id, slot = .pending b id →
      CompiledEnter.outcome (updated a p v).applied genesis (AppliedWindow.laterHeight a.body.height)
        ((updated a p v).slots (AppliedWindow.laterHeight a.body.height)) = some .wait) := by
  obtain ⟨_,_,ok,_⟩ := accept a p v
  have fits := v.plan.1
  obtain ⟨one,two⟩ := AppliedWindow.indices fits
  have tipBound : p.live.tip.height.toNat ≤ a.body.height.toNat + 1 := by
    rcases (HeightResume.placement ok).2.2 with here | parent
    · change p.live.tip.height = a.body.height at here
      rw [here]; omega
    · change p.live.tip.height.toNat = a.body.height.toNat + 1 at parent
      omega
  have later : (updated a p v).slots (AppliedWindow.laterHeight a.body.height) = some slot := by
    change AppliedNotice.install p.live.tip.height p.live.slots
      (AppliedWindow.writes a.body.height v.update) (AppliedWindow.laterHeight a.body.height) = _
    rw [v.plan.later tipBound,out]
    rfl
  have applied : (updated a p v).applied = a.body.height := rfl
  rw [later,applied]
  refine ⟨?_,?_⟩
  · rintro l rfl fitsCap
    have bound : AppliedWindow.laterHeight a.body.height ≤ sat a.body.height 2 := by
      rw [UInt64.le_iff_toNat_le,sat_nat,two]
      omega
    rw [CompiledEnter.outcome_eq _ _ _ _ bound fitsCap]
    have plan := v.plan
    rw [out] at plan
    obtain ⟨_,current,slotH,_,coversH,sched⟩ := plan
    obtain ⟨_,coversL,sameL,_,_⟩ := sched
    have epoch : l.epoch = current.epoch := sameL.1
    refine congrArg some (HeightResume.enters_iff.mpr ⟨rfl,?_,?_⟩)
    · rw [epoch]; exact coversL
    · intro _
      rw [epoch]
      have := UInt64.le_iff_toNat_le.mp coversH.1
      omega
  · rintro b id rfl
    simp [CompiledEnter.outcome,CompiledEnter.gate]

/-! ## Awaiting with a continuation -/

/-- At the tip's parent, a ready continuation slot enters the tip's successor
at view zero. -/
theorem awaitingParentReady (p : AtSite site) {config} (v : Projection a config p.live) {l : Config}
    (out : v.update = .continuation (.ready l))
    (parent : p.live.tip.height.toNat = a.body.height.toNat + 1) (genesis round : UInt64) :
    (HeightResume.resume (updated a p v) genesis round true).action =
      .enter (AppliedWindow.laterHeight a.body.height) 0 l :=
  HeightResume.readyParent (accept a p v).2.2.1 parent out

/-- At the tip's parent, a pending continuation slot keeps the Core waiting:
it reserves the first height of the next epoch for the boundary notice of the
tip (`HeightResume.pendingThenBoundary`). -/
theorem awaitingParentPending (p : AtSite site) {config} (v : Projection a config p.live) {b id}
    (out : v.update = .continuation (.pending b id))
    (parent : p.live.tip.height.toNat = a.body.height.toNat + 1) (genesis round : UInt64) :
    (HeightResume.resume (updated a p v) genesis round true).action = .wait :=
  HeightResume.pendingParent (accept a p v).2.2.1 parent out

/-- At the tip itself, the entry reads the slot after the tip, which a
continuation does not write. -/
theorem awaitingCurrent (p : AtSite site) {config} (v : Projection a config p.live) {slot : Slot}
    (out : v.update = .continuation slot) (here : p.live.tip.height = a.body.height) (genesis round : UInt64) :
    (HeightResume.resume (updated a p v) genesis round true).action =
      HeightResume.enter a.body.height genesis (AppliedWindow.nextHeight a.body.height)
        (p.live.slots (AppliedWindow.nextHeight a.body.height)) := by
  have now := congrArg HeightResume.Result.action (HeightResume.current (g := genesis) (r := round)
    (accept a p v).2.2.1 here)
  refine now.trans ?_
  change HeightResume.enter a.body.height genesis (AppliedWindow.nextHeight a.body.height)
    (AppliedWindow.nextSlot p.live.slots a.body.height v.update) = _
  rw [out]
  rfl

/-- Every entry the awaiting callback makes is followed by the successor
quorum's installation at the entered height. -/
theorem entered (timing : Schedule w l ts) (v : Projection a x.config p.live)
    (original : (x.bodyOf a.body.bodyId).head f.qc = head a.item)
    (step : ∀ i, i+1 < (w.localQueue.length+1)*13 → (ts (i+1)).now.val ≤ (ts i).now.val + l.turn)
    (service : NodeTiming.Serviced ts ((w.localQueue.length+1)*13) ∨
      ∃ served, TimerCooldown.Service ts served ((w.localQueue.length+1)*13))
    (live : DriverFeedback.Live (DriverFairness.first ts ((w.localQueue.length+1)*13)))
    (genesis round : UInt64) (st : CommitInstall.State) (env : CommitInstall.Env)
    (same : noticeTip st.tip = (updated a p v).tip)
    (size : ∀ cfg, (updated a p v).slots (sat p.live.tip.height 1) = some (.ready cfg) →
      CompiledEnter.Capacity cfg)
    {target : UInt64} {cfg : Config}
    (enters : (HeightResume.resume (updated a p v) genesis round true).action = .enter target 0 cfg)
    (r : Round st.tip.height target cfg) :
    Delivery timing v genesis round true (.enter target 0 cfg) ∧ Succeeds v st env r := by
  have del := delivered timing v original step service live genesis round true (fun _ => size)
  rw [enters] at del
  obtain ⟨_,_,ok,_⟩ := accept a p v
  obtain ⟨_,next,_,ready,_,_⟩ := HeightResume.entered ok enters
  rw [HeightResume.entryPrune] at ready
  have cons : st.tip.height.toNat + 1 = target.toNat := by
    have height : st.tip.height = p.live.tip.height := congrArg Tip.height same
    rw [height,next]
  exact ⟨del,succeeds v st env same cons ready r⟩

end Sumeragi.CompiledContinue
