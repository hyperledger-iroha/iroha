import Sumeragi.CompiledContinue
import Sumeragi.CompiledRouteAgreement
import Sumeragi.Liveness

/-! One liveness statement for every reachable combination of update kind and
awaiting flag at one observed BlockApplied notice, the chain of model facts
behind the successor's Commit-share premise, and what a second honest
validator learns from the same CommitQC.

* `progress` covers the four reachable cases by case analysis (`Outcome`):
  `boundary` is `CompiledCycle.progress`; `proceed` is
  `CompiledContinue.continuation`; `enter` and `wait` are the awaiting Core
  with a continuation notice (`CompiledContinue.entered`,
  `CompiledContinue.delivered`). A boundary notice on a Core that is not
  awaiting is excluded (`CompiledContinue.boundaryAwaits`).
  `awaitingCurrentWaits` adds that, under the awaiting invariant of
  `Core::commit_height` and `Core::on_block_applied` (R), an awaiting Core at
  its tip keeps waiting on a continuation.
* `Chain` and `Realize` write down the facts that would replace the burst
  premise `Round.burst` by "the successor's leader proposes and an exact
  quorum of honest validators is live". Links:
  - L1 synchronized entry `Chain.entered`. Compiled at the collector only
    (`CompiledEnter`, through `CompiledContinue.continuation`/`entered`); no
    compiled counterpart for the other live members. Model for later views:
    `Synchronization.catchUpToView`.
  - L2 `Chain.run : Liveness.Run`. T (post-GST delivery, timer and
    scheduling bounds) and R (`Core::propose`, `on_proposal`,
    `maybe_execute`, `record_vote`, `on_vote`, `try_form_qc`, `on_qc`,
    `try_commit`, `commit_height`). Partial compiled counterparts:
    `PacemakerRefinement.timeout_at_level` (the clock), `CompiledSigning`
    (original signing calls at one key), `CompiledPool` (`on_vote`,
    `pool_insert`, `try_form_qc`).
  - L3 the good view: `Chain.warm`, `eligible`, `available`, selected by
    `Liveness.height_progress` through `Rotation.hitsQuorum` after at most
    `f` failed views (`Liveness.failed_view_ends`). Lean-only, proved there.
  - L4 `sharesOrDecided` (Lean-only, proved here from `Liveness.Run`, a
    replay of `Liveness.good_view_decides` stopped before aggregation):
    either an honest running member already holds a CommitQC, or every live
    member's Commit share for one value has reached the collector.
  - L5 `Chain.realize : Realize`: those abstract receipts are the concrete
    `CommitteeHandoff.Burst` of a `CommitteeCycle.Round`. No compiled
    counterpart: it needs the native vote encoding, signature validity under
    the receiver's configuration (`ReceiveVote.Valid`), ingress admission
    (`VoteIngress`, `IngressQuorum`), the receiver's eligibility and the
    origin premises of `Round`. `Round` fixes view zero, so a good view
    after failed views needs a view-indexed `Round`.
  `liveQuorumFits` is a Lean-only link: a live quorum has exactly the length
  `Burst.fit` requires. `Chain.round` composes L4 and L5;
  `continueOrDecided` composes them with `CompiledContinue.continuation`.
* `secondPeer`: any CommitQC a second honest validator installs at the
  successor height through any `RouteInstall.Route` over the round's signing
  history carries the first receiver's value and entered install_commit
  through the compiled guard. `wireSecond`: a second validator that is in the
  successor height and not awaiting, and accepts a wire packet with the first
  receiver's signed fields, installs it through the compiled
  `commit_height` guard. Missing for its progress: the packet's delivery
  (`Core::commit_height` step 1a broadcasts only at the proxy tail of a
  formed certificate; other routes are Status and sync), the second
  validator's own position (its own commit of the predecessor and
  `Core::enter_height`), the aggregate verification result `accepted`
  (`verify_qc` under its own configuration; aggregate completeness, C), and
  its own application schedule for the next notice.

Hypotheses. T: timing or service assumption. C: cryptographic or fault-bound
assumption. R: statement about repository Rust not derived here (named).
O: the observation itself.

`progress`: `timing` T and R (iroha_core `ExecSched` worker, Kura append and
publication), `v` O (decode, update, headers, plan) with R for `headers` and
`plan` (header admission; the window is the Core's), `original` R (Kura body
store), `step`, `service`, `live` T, `same` R (the successor installation reads
the Core's tip), `position` R (`Core::commit_height` step 5 and
`Core::enter_height` put a Core that is not awaiting in the height after its
tip with a ready configuration), `size` R (`Committee::new` bounds the
committee so the cache capacity fits). Every `Round` in the conclusion's
universally quantified runs is C (`Round.origin`, fault bound), T (quiet
burst) and R (`Round.base`, `recorded`, `arrivals`), as for
`CompiledCycle.progress`.
`awaitingCurrentWaits`: `unready` R (`Core::commit_height` step 5 sets
awaiting only without a ready successor configuration;
`Core::on_block_applied` enters as soon as one is ready).
`sharesOrDecided`: `run` T and R as L2; `entered` T (L1); `warm`, `eligible`,
`available` T (good view, work at the leader); `collects` T.
`Chain.round`, `continueOrDecided`: the chain's fields as above; `realize` R
(L5, not derived).
`secondPeer`: `installed` O (the first receiver's formation), `rules` C and R
(`HonestMemberRules`: honest keys follow the signing, learning and
justification rules; `record_vote`, lock learning, `propose`), `route` C and R
(certificate provenance through `RouteOrigin.Trust`).
`wireSecond`: `installed` O; `trust`, `binds`, `seen` C and R (signature
origin, cache history, `verify_qc_cached`); `same` R (the packet carries the
formed certificate's fields); `current` R (the second validator's own
`enter_height` into the successor height); `accepted` C and R (`verify_qc`
under its configuration accepts the aggregate). Normal returns only;
dev-profile MIR. -/
namespace Sumeragi.CompiledProgress

open VotePool VoteAuthentication CertifiedApply NodeApplication AppliedNotice
open PipelineTiming CommitteeCycle CompiledDispatch
open TipWindow (sat sat_nat)

variable {c : Committee} {h : History c} {d : VotePoolAgreement.Domain}
  {f : VoteOrigin.Formation h d} {site : Site f} {a : Available site}
  {p : AtSite site} {x : NativeApply.Session} {w : WorkInputs a x} {l ts}

/-! ## All reachable combinations -/

/-- With the Core awaiting, the callback either waits or enters at view zero. -/
theorem awaitingAction (s : State) (g height : UInt64) :
    (HeightResume.resume s g height true).action = .wait ∨
      ∃ target cfg, (HeightResume.resume s g height true).action = .enter target 0 cfg := by
  show HeightResume.enter s.applied g (sat s.tip.height 1) (s.slots (sat s.tip.height 1)) = .wait ∨
    ∃ target cfg, HeightResume.enter s.applied g (sat s.tip.height 1) (s.slots (sat s.tip.height 1)) =
      .enter target 0 cfg
  generalize s.slots (sat s.tip.height 1) = slot
  unfold HeightResume.enter
  split
  · split
    · exact Or.inl rfl
    · exact Or.inr ⟨_, _, rfl⟩
  · exact Or.inl rfl

/-- Every entry the awaiting callback makes reads a ready slot of the
published window at the successor of the installation tip. -/
theorem entryReady {config} (v : Projection a config p.live) {genesis round target : UInt64} {cfg : Config}
    (st : CommitInstall.State) (same : noticeTip st.tip = (updated a p v).tip)
    (enters : (HeightResume.resume (updated a p v) genesis round true).action = .enter target 0 cfg) :
    (updated a p v).slots target = some (.ready cfg) ∧ st.tip.height.toNat + 1 = target.toNat := by
  obtain ⟨_,_,ok,_⟩ := accept a p v
  obtain ⟨_,next,_,ready,_,_⟩ := HeightResume.entered ok enters
  rw [HeightResume.entryPrune] at ready
  have height : st.tip.height = p.live.tip.height := congrArg Tip.height same
  exact ⟨ready, by rw [height,next]⟩

/-- An awaiting Core at its tip, whose window has no ready configuration after
the tip, keeps waiting on a continuation notice. -/
theorem awaitingCurrentWaits (p : AtSite site) {config} (v : Projection a config p.live) {slot : Slot}
    (out : v.update = .continuation slot) (here : p.live.tip.height = a.body.height)
    (unready : ∀ cfg, p.live.slots (AppliedWindow.nextHeight a.body.height) ≠ some (.ready cfg))
    (genesis round : UInt64) :
    (HeightResume.resume (updated a p v) genesis round true).action = .wait := by
  rw [CompiledContinue.awaitingCurrent p v out here genesis round]
  cases found : p.live.slots (AppliedWindow.nextHeight a.body.height) with
  | none => rfl
  | some s =>
    cases s with
    | pending => rfl
    | ready cfg => exact absurd found (unready cfg)

/-- The four reachable combinations at one observed notice, each with its run
for every successor round at the height the Core is in or enters. -/
inductive Outcome (timing : Schedule w l ts) (v : Projection a x.config p.live) (genesis round : UInt64)
    (awaiting : Bool) (st : CommitInstall.State) (env : CommitInstall.Env) : Prop where
  /-- Boundary notice, Core awaiting: `CompiledCycle.progress`. -/
  | boundary {nxt lat : Config} (out : v.update = .boundary nxt lat) (awaits : awaiting = true)
      (run : ∀ r : Round st.tip.height (choose p.live.tip.height a.body.height nxt lat).1
        (choose p.live.tip.height a.body.height nxt lat).2,
        CompiledCycle.BoundaryRun (next := nxt) (later := lat) timing v genesis round st env r)
  /-- Continuation, Core in the height after its tip: `CompiledContinue.continuation`. -/
  | proceed {slot : Slot} {cfg : Config} (out : v.update = .continuation slot) (awaits : awaiting = false)
      (active : CompiledContinue.Active p.live round cfg)
      (run : ∀ r : Round st.tip.height round cfg,
        CompiledContinue.ContinueRun timing v genesis round slot st env r)
  /-- Continuation, Core awaiting, the callback enters: `CompiledContinue.entered`. -/
  | enter {slot : Slot} {target : UInt64} {cfg : Config} (out : v.update = .continuation slot)
      (awaits : awaiting = true)
      (enters : (HeightResume.resume (updated a p v) genesis round true).action = .enter target 0 cfg)
      (ready : (updated a p v).slots target = some (.ready cfg))
      (cons : st.tip.height.toNat + 1 = target.toNat)
      (run : ∀ r : Round st.tip.height target cfg,
        CompiledContinue.Delivery timing v genesis round true (.enter target 0 cfg) ∧
          CompiledContinue.Succeeds v st env r)
  /-- Continuation, Core awaiting, the callback waits. -/
  | wait {slot : Slot} (out : v.update = .continuation slot) (awaits : awaiting = true)
      (delivery : CompiledContinue.Delivery timing v genesis round true .wait)

/-- Conditional liveness at one observed notice for every reachable
combination of update kind and awaiting flag. The boundary case is
`CompiledCycle.progress`. -/
theorem progress (timing : Schedule w l ts) (v : Projection a x.config p.live)
    (original : (x.bodyOf a.body.bodyId).head f.qc = head a.item)
    (step : ∀ i, i+1 < (w.localQueue.length+1)*13 → (ts (i+1)).now.val ≤ (ts i).now.val + l.turn)
    (service : NodeTiming.Serviced ts ((w.localQueue.length+1)*13) ∨
      ∃ served, TimerCooldown.Service ts served ((w.localQueue.length+1)*13))
    (live : DriverFeedback.Live (DriverFairness.first ts ((w.localQueue.length+1)*13)))
    (genesis round : UInt64) (awaiting : Bool) (st : CommitInstall.State) (env : CommitInstall.Env)
    (same : noticeTip st.tip = (updated a p v).tip)
    (position : awaiting = false → ∃ cfg, CompiledContinue.Active p.live round cfg)
    (size : awaiting = true → ∀ cfg, (updated a p v).slots (sat p.live.tip.height 1) = some (.ready cfg) →
      CompiledEnter.Capacity cfg) :
    Outcome timing v genesis round awaiting st env := by
  cases out : v.update with
  | boundary nxt lat =>
    cases awaiting with
    | false =>
      obtain ⟨cfg,active⟩ := position rfl
      exact absurd active (CompiledContinue.boundaryAwaits p v out round cfg)
    | true =>
      exact .boundary out rfl fun r =>
        CompiledCycle.progress timing v original step service live out genesis round st env same r (size rfl)
  | continuation slot =>
    cases awaiting with
    | false =>
      obtain ⟨cfg,active⟩ := position rfl
      exact .proceed out rfl active fun r =>
        CompiledContinue.continuation timing v original step service live genesis round st env same out active r
    | true =>
      rcases awaitingAction (updated a p v) genesis round with waits | ⟨target,cfg,enters⟩
      · have del := CompiledContinue.delivered timing v original step service live genesis round true size
        rw [waits] at del
        exact .wait out rfl del
      · obtain ⟨ready,cons⟩ := entryReady v st same enters
        exact .enter out rfl enters ready cons fun r =>
          CompiledContinue.entered timing v original step service live genesis round st env same (size rfl)
            enters r

/-! ## What the commit-share premise hides -/

/-- L4, Lean-only. In a good view of a `Liveness.Run`, either an honest
running member holds a CommitQC by the decision deadline, or every live
member's Commit share for one proposed value has reached the collector by
`commitVoteBy + wire`. A replay of `Liveness.good_view_decides` that stops
before the collector aggregates. -/
theorem sharesOrDecided {k : Committee} {q : Quorum k} {online : Nat → Prop} {leader : Nat → Nat}
    {work : Nat → Prop} {clock : Liveness.Clock} {b : Liveness.Budget} {r : Liveness.Trace}
    (run : Liveness.Run q online leader work clock b r) {s view : Nat} (entered : r s (.enter view))
    (warm : b.depth ≤ view) (eligible : leader view ∈ q) (available : work view) {j : Nat} (collects : j ∈ q) :
    Liveness.Decided r online (s + b.decisionBy) ∨
      ∃ value, ∀ m, m ∈ q → Liveness.By r (s + b.commitVoteBy + b.wire) (.receiveVote .commit j m view value) := by
  classical
  by_cases pending : Liveness.Decided r online (s + b.decisionBy)
  · exact Or.inl pending
  right
  have window : Liveness.GoodWindow q leader work r b s view := ⟨entered, warm, eligible, available⟩
  have before {t} (le : t ≤ s + b.decisionBy) : ¬ Liveness.Decided r online t :=
    fun decided => pending (decided.later le)
  obtain ⟨value, prop⟩ := run.propose entered eligible available warm pending
  have voteLe : b.voteBy ≤ b.lockBy := by simp [Liveness.Budget.lockBy]
  have lockLe : b.lockBy ≤ b.commitVoteBy := by simp [Liveness.Budget.commitVoteBy]
  have commitLe : b.commitVoteBy ≤ b.decisionBy := by simp [Liveness.Budget.decisionBy, Nat.add_assoc]
  have ready (m) (hm : m ∈ q) : Liveness.By r (s + max b.readyBy b.stageBy) (.ready m view value) := by
    have eq : s + b.build + b.execution = s + b.readyBy := by simp [Liveness.Budget.readyBy, Nat.add_assoc]
    have readyLe : b.readyBy ≤ max b.readyBy b.stageBy := Nat.le_max_left ..
    have voteAt : max b.readyBy b.stageBy + b.localWork = b.voteBy := rfl
    exact (run.execute window hm prop (by omega) (before (by omega))).later (by omega)
  have stage (m) (hm : m ∈ q) : Liveness.By r (s + max b.readyBy b.stageBy) (.broadcastStage m view) := by
    have sat := Liveness.saturated_timeout clock m view (Nat.le_trans (run.capReached m hm) warm)
    have hi := run.capUpper m hm
    have half := Nat.div_le_div_right hi (c := 2)
    have lo := run.fits m hm
    have raised := run.stage hm eligible available entered (by omega) pending
    have upper : b.anchorSpread + clock.timeout m view / 2 + b.tick ≤ b.stageBy := by
      rw [sat]; unfold Liveness.Budget.stageBy; omega
    have stageLe : b.stageBy ≤ max b.readyBy b.stageBy := Nat.le_max_right ..
    exact raised.later (by omega)
  have voteAt : max b.readyBy b.stageBy + b.localWork = b.voteBy := rfl
  have prepares (m) (hm : m ∈ q) :
      Liveness.By r (s + b.voteBy) (.sendVote .prepare m view value) ∨
        Liveness.By r (s + b.voteBy) (.qc .prepare m view value) := by
    simpa [Liveness.Budget.voteBy, Nat.add_assoc] using
      run.prepare window (by omega) hm (ready m hm) (stage m hm) (before (by omega))
  have locks (i) (hi : i ∈ q) : Liveness.By r (s + b.lockBy) (.qc .prepare i view value) := by
    by_cases known : ∃ m, m ∈ q ∧ Liveness.By r (s + b.voteBy) (.qc .prepare m view value)
    · obtain ⟨m, hm, held⟩ := known
      have limit : s + b.voteBy + b.status ≤ s + b.lockBy := by
        have := Nat.le_max_left b.status (b.wire + b.localWork)
        unfold Liveness.Budget.lockBy
        omega
      exact (run.relayLock window (by omega) hm hi ((stage m hm).later (by omega)) held
        (before (by omega))).later limit
    · have pool (m) (hm : m ∈ q) := run.deliverVote hm hi
          ((prepares m hm).resolve_right (fun held => known ⟨m, hm, held⟩))
      have limit : s + b.voteBy + b.wire + b.localWork ≤ s + b.lockBy := by
        have := Nat.le_max_right b.status (b.wire + b.localWork)
        unfold Liveness.Budget.lockBy
        omega
      exact (run.aggregate window (by omega) pending hi pool).later limit
  have commits (m) (hm : m ∈ q) : Liveness.By r (s + b.commitVoteBy) (.sendVote .commit m view value) := by
    simpa [Liveness.Budget.commitVoteBy, Nat.add_assoc] using
      run.commitVote window (by unfold Liveness.Budget.commitVoteBy at commitLe; omega) hm
        ((stage m hm).later (by omega)) (locks m hm) (before (by
          unfold Liveness.Budget.commitVoteBy at commitLe
          omega))
  exact ⟨value, fun m hm => run.deliverVote hm collects (commits m hm)⟩

/-- Lean-only. A live quorum of a committee has exactly the length that
`CommitteeHandoff.Burst.fit` requires of a burst at a receiver whose
configuration lists that committee. -/
theorem liveQuorumFits {k : Committee} (q : Quorum k) {cfg : Config} (members : cfg.committee = k.members)
    (base : ReceivedQuorum.Receiver) (tip target view : UInt64) (context : VotePreimage.Hash32) :
    (k.members.filter q.bitmap).length =
      quorum (CommitteeHandoff.receiver base tip target view cfg context).config.committee.length := by
  rw [← List.countP_eq_length_filter, q.exactSize]
  simp [CommitteeHandoff.receiver, members, Committee.q, Committee.f, quorum]

/-- L5. The Commit shares the trace delivers at the collector are the burst of
a successor `Round`. No compiled counterpart; not derived. -/
structure Realize (k : Committee) (r : Liveness.Trace) (live : Quorum k) (collector view time : Nat)
    (tip target : UInt64) (cfg : Config) : Type where
  /-- `Round` fixes view zero (`Round.view`, `CommitteeHandoff.receiver … 0`). -/
  zero : view = 0
  round : ∀ value, (∀ m, m ∈ live → Liveness.By r time (.receiveVote .commit collector m view value)) →
    Round tip target cfg
  /-- The round's committee is the trace's. -/
  committee : ∀ value shares, (round value shares).committee = k
  /-- The burst carries the delivered value. -/
  value : ∀ value shares, (round value shares).burst.first.fields.value = value
  /-- Every burst signer index names a live member in committee order. -/
  signers : ∀ value shares, ∀ y ∈ (round value shares).burst.first :: (round value shares).burst.more,
    ∃ m, m ∈ live ∧ k.members[y.signer]? = some m

/-- The successor height from the synchronized entry of its live quorum to the
burst at one collector. Each field names its link. -/
structure Chain (k : Committee) (r : Liveness.Trace) (tip target : UInt64) (cfg : Config) : Type where
  live : Quorum k
  online : Nat → Prop
  rotation : Rotation k
  work : Nat → Prop
  clock : Liveness.Clock
  budget : Liveness.Budget
  /-- L2: post-GST delivery, scheduling and reducer obligations (T, R). -/
  run : Liveness.Run live online rotation.leader work clock budget r
  start : Nat
  view : Nat
  /-- L1: synchronized first entry of the view (T; compiled at the collector only). -/
  entered : r start (.enter view)
  /-- L3: a saturated view led by a live member with work (T). -/
  warm : budget.depth ≤ view
  eligible : rotation.leader view ∈ live
  available : work view
  collector : Nat
  collects : collector ∈ live
  /-- L5 (R, not derived). -/
  realize : Realize k r live collector view (start + budget.commitVoteBy + budget.wire) tip target cfg

variable {k : Committee} {r : Liveness.Trace} {tip target : UInt64} {cfg : Config}

/-- L4 at the chain's good view. -/
theorem Chain.shares (ch : Chain k r tip target cfg) :
    Liveness.Decided r ch.online (ch.start + ch.budget.decisionBy) ∨
      ∃ value, ∀ m, m ∈ ch.live → Liveness.By r (ch.start + ch.budget.commitVoteBy + ch.budget.wire)
        (.receiveVote .commit ch.collector m ch.view value) :=
  sharesOrDecided ch.run ch.entered ch.warm ch.eligible ch.available ch.collects

/-- L4 then L5: either an honest running member holds a CommitQC by the
deadline, or the successor round of `CompiledCycle.progress` and
`CompiledProgress.progress` exists, with the trace's committee and value. -/
theorem Chain.round (ch : Chain k r tip target cfg) :
    Liveness.Decided r ch.online (ch.start + ch.budget.decisionBy) ∨
      ∃ rd : Round tip target cfg, rd.committee = k ∧
        ∃ value, rd.burst.first.fields.value = value ∧ ∀ m, m ∈ ch.live →
          Liveness.By r (ch.start + ch.budget.commitVoteBy + ch.budget.wire)
            (.receiveVote .commit ch.collector m ch.view value) := by
  rcases ch.shares with done | ⟨value,shares⟩
  · exact Or.inl done
  · exact Or.inr ⟨ch.realize.round value shares,ch.realize.committee value shares,value,
      ch.realize.value value shares,shares⟩

/-- Ordinary continuation with the chain in place of the round premise. -/
theorem continueOrDecided (timing : Schedule w l ts) (v : Projection a x.config p.live)
    (original : (x.bodyOf a.body.bodyId).head f.qc = head a.item)
    (step : ∀ i, i+1 < (w.localQueue.length+1)*13 → (ts (i+1)).now.val ≤ (ts i).now.val + l.turn)
    (service : NodeTiming.Serviced ts ((w.localQueue.length+1)*13) ∨
      ∃ served, TimerCooldown.Service ts served ((w.localQueue.length+1)*13))
    (live : DriverFeedback.Live (DriverFairness.first ts ((w.localQueue.length+1)*13)))
    (genesis round : UInt64) (st : CommitInstall.State) (env : CommitInstall.Env)
    (same : noticeTip st.tip = (updated a p v).tip)
    {slot : Slot} (out : v.update = .continuation slot)
    {cfg : Config} (active : CompiledContinue.Active p.live round cfg)
    (ch : Chain k r st.tip.height round cfg) :
    Liveness.Decided r ch.online (ch.start + ch.budget.decisionBy) ∨
      ∃ rd : Round st.tip.height round cfg, CompiledContinue.ContinueRun timing v genesis round slot st env rd := by
  rcases ch.round with done | ⟨rd,_⟩
  · exact Or.inl done
  · exact Or.inr ⟨rd,CompiledContinue.continuation timing v original step service live genesis round st env same
      out active rd⟩

/-! ### A closed instance of the chain

Committee `FourValidatorExample.committee`, live quorum `{0,1,2}`, leader 0
at view zero, every value-carrying event fixed to the round's value
`CompiledCycleWitness.value2` and every event present from time zero. It is a
consistency witness for the structures, not a timed execution: the trace
decides at time zero, so both disjuncts of `Chain.round` hold. -/

def carries (y : Value) : Liveness.Event → Prop
  | .proposal _ z | .ready _ _ z | .sendVote _ _ _ z | .receiveVote _ _ _ _ z | .qc _ _ _ z
  | .committed _ _ z => z = y
  | _ => True

def sampleTrace : Liveness.Trace := fun _ e => carries CompiledCycleWitness.value2 e

theorem sampleBy {t : Nat} {e : Liveness.Event} (held : carries CompiledCycleWitness.value2 e) :
    Liveness.By sampleTrace t e := ⟨0, Nat.zero_le _, held⟩

theorem sampleCarries {t : Nat} {e : Liveness.Event} (held : Liveness.By sampleTrace t e) :
    carries CompiledCycleWitness.value2 e :=
  let ⟨_,_,found⟩ := held; found

def sampleRotation : Rotation FourValidatorExample.committee where
  active := [3, 0, 1, 2]
  unique := by decide
  subset := by intro i hi; simp [FourValidatorExample.committee] at *; omega
  retained := by decide
  firstSlot := 1

def sampleClock : Liveness.Clock := ⟨fun _ => 0, fun _ => 0, fun _ _ => 50⟩
def sampleBudget : Liveness.Budget := ⟨0,0,1,1,50,1,1,1,1⟩
def sampleOnline (m : Nat) : Prop := m < 3

theorem sampleMember {m : Nat} (small : m < 3) : m ∈ FourValidatorExample.quorum :=
  FourValidatorExample.participating.mpr small

theorem sampleRun : Liveness.Run FourValidatorExample.quorum sampleOnline sampleRotation.leader
    (fun _ => True) sampleClock sampleBudget sampleTrace where
  honest m online := by
    change m < 3 at online
    constructor
    · simp [FourValidatorExample.committee]; omega
    · simp [Committee.Honest, FourValidatorExample.committee]; omega
  running _ := FourValidatorExample.participating.mp
  capReached _ _ := Nat.le_refl 0
  capUpper _ _ := Nat.le_refl 50
  fits _ _ := (by decide : 32 < 50)
  timeout _ _ _ _ _ := sampleBy trivial
  timeoutDelivery _ _ _ := sampleBy trivial
  timeoutPool _ _ _ _ _ := sampleBy trivial
  synchronize _ _ _ _ _ := sampleBy trivial
  propose _ _ _ _ _ := ⟨CompiledCycleWitness.value2, sampleBy rfl⟩
  execute _ _ prop _ _ := sampleBy (sampleCarries prop)
  stage _ _ _ _ _ _ := sampleBy trivial
  prepare _ _ _ ready _ _ := Or.inl (sampleBy (sampleCarries ready))
  deliverVote _ _ sent := sampleBy (sampleCarries sent)
  aggregate _ _ _ _ all := sampleBy (sampleCarries (all 0 (sampleMember (by decide))))
  relayLock _ _ _ _ _ held _ := sampleBy (sampleCarries held)
  commitVote _ _ _ _ held _ := sampleBy (sampleCarries held)
  relayCommit _ _ held := Or.inl (sampleBy (sampleCarries held))
  applyQC _ _ := ⟨0, CompiledCycleWitness.value2, sampleBy rfl⟩

/-- The successor round of `CompiledCycleWitness` realizes the shares. -/
noncomputable def sampleRealize : Realize FourValidatorExample.committee sampleTrace FourValidatorExample.quorum
    0 0 (0 + sampleBudget.commitVoteBy + sampleBudget.wire) 2 (AppliedWindow.nextHeight 2)
    CompiledCycleWitness.next where
  zero := rfl
  round _ _ := CompiledCycleWitness.round (WitnessBase.hash32 1)
  committee _ _ := rfl
  value value shares := by
    have carried : value = CompiledCycleWitness.value2 := sampleCarries (shares 0 (sampleMember (by decide)))
    rw [carried]
    rfl
  signers _ _ y mem := by
    rcases CompiledCycleWitness.members3 (WitnessBase.hash32 1) mem with rfl | rfl | rfl
    · exact ⟨0, sampleMember (by decide), rfl⟩
    · exact ⟨1, sampleMember (by decide), rfl⟩
    · exact ⟨2, sampleMember (by decide), rfl⟩

noncomputable def sampleChain : Chain FourValidatorExample.committee sampleTrace 2 (AppliedWindow.nextHeight 2)
    CompiledCycleWitness.next where
  live := FourValidatorExample.quorum
  online := sampleOnline
  rotation := sampleRotation
  work := fun _ => True
  clock := sampleClock
  budget := sampleBudget
  run := sampleRun
  start := 0
  view := 0
  entered := trivial
  warm := Nat.le_refl 0
  eligible := sampleMember (by decide)
  available := trivial
  collector := 0
  collects := sampleMember (by decide)
  realize := sampleRealize

/-- `sharesOrDecided` and `Chain.round` on the closed chain: the shares reach
collector 0 and the witness round is produced. -/
example : ∃ value, ∀ m, m ∈ FourValidatorExample.quorum →
    Liveness.By sampleTrace (0 + sampleBudget.commitVoteBy + sampleBudget.wire)
      (.receiveVote .commit 0 m 0 value) :=
  ⟨CompiledCycleWitness.value2, fun _ _ => sampleBy rfl⟩

theorem sampleRound :
    Liveness.Decided sampleTrace sampleOnline (0 + sampleBudget.decisionBy) ∨
      ∃ rd : Round 2 (AppliedWindow.nextHeight 2) CompiledCycleWitness.next,
        rd.committee = FourValidatorExample.committee ∧
        ∃ value, rd.burst.first.fields.value = value ∧ ∀ m, m ∈ FourValidatorExample.quorum →
          Liveness.By sampleTrace (0 + sampleBudget.commitVoteBy + sampleBudget.wire)
            (.receiveVote .commit 0 m 0 value) :=
  sampleChain.round

/-! ## A second honest validator -/

section SecondPeer
open RouteCertificate (Packet Validator Binds hit keys)

/-- Any CommitQC a second honest validator installs through any
`RouteInstall.Route` over the successor round's signing history carries the
first receiver's value, is the compiled install of that certificate and
entered install_commit through the compiled commit_height guard or the restart
recommit check. -/
theorem secondPeer {target : UInt64} {cfg : Config} {st : CommitInstall.State} {env : CommitInstall.Env}
    {qc : QC} {rd : Round st.tip.height target cfg} (installed : Installed st rd env qc)
    (rules : HonestMemberRules rd.history) {d₂ : VotePoolAgreement.Domain} {env₂ : CommitInstall.Env}
    {s₂ : CommitInstall.State} {q₂ : QC} {result : CommitInstall.Installed}
    (route : RouteInstall.Route rd.history d₂ env₂ s₂ q₂ result) :
    q₂.fields.value = qc.fields.value ∧
    result.tip.value = (CompiledCycle.install env st qc).tip.value ∧
    result = CompiledCycle.install env₂ s₂ q₂ ∧
    CompiledRouteAgreement.Gate env₂ s₂ q₂ result := by
  obtain ⟨_,_,cert,_⟩ := route.provenance
  have agree : q₂.fields.value = qc.fields.value := honestAgreement rules cert installed.certified
  have eq := CompiledRouteAgreement.Route.compiledInstall route
  have first : (CompiledCycle.install env st qc).tip.value = qc.fields.value := by
    rw [CompiledCycle.install_eq]; exact (CommitInstall.installedTip env st qc).2.1
  have second : (CompiledCycle.install env₂ s₂ q₂).tip.value = q₂.fields.value := by
    rw [CompiledCycle.install_eq]; exact (CommitInstall.installedTip env₂ s₂ q₂).2.1
  exact ⟨agree,by rw [eq,second,first,agree],eq,CompiledRouteAgreement.Route.gate route⟩

/-- A second validator in the successor height, not awaiting, that accepts a
wire packet with the first receiver's signed fields installs it through the
compiled commit_height guard, by a `RouteInstall.Route`, with the first
receiver's value. -/
theorem wireSecond {target : UInt64} {cfg : Config} {st : CommitInstall.State} {env : CommitInstall.Env}
    {qc : QC} {rd : Round st.tip.height target cfg} (installed : Installed st rd env qc)
    {d₂ : VotePoolAgreement.Domain} (v₂ : Validator rd.committee d₂) (reached : RouteOrigin.Reached)
    (trust : RouteOrigin.Trust v₂ rd.history reached) (pkt : Packet) (same : pkt.qc.fields = qc.fields)
    (binds : Binds v₂.cache pkt)
    (seen : hit v₂.cache pkt = false →
      reached (keys rd.committee pkt) (VotePreimage.encode pkt.fields) pkt.signature)
    (env₂ : CommitInstall.Env) (s₂ : CommitInstall.State) (active : Bool)
    (current : d₂.height = target) (accepted : v₂.cached active pkt = true) :
    RouteInstall.Route rd.history d₂ env₂ s₂ pkt.qc (CompiledCycle.install env₂ s₂ pkt.qc) ∧
    CompiledRouteAgreement.compiledCommit env₂ s₂ false target .qc (v₂.cached active pkt) pkt.qc =
      some (CompiledCycle.install env₂ s₂ pkt.qc) ∧
    (CompiledCycle.install env₂ s₂ pkt.qc).tip.commitQC = some pkt.qc ∧
    (CompiledCycle.install env₂ s₂ pkt.qc).tip.value = (CompiledCycle.install env st qc).tip.value := by
  have kind : pkt.qc.fields.kind = .commit := by rw [same]; exact installed.kind
  have height : pkt.qc.fields.height = target := by rw [same]; exact installed.height
  have commit : CommitInstall.commitHeight env₂ s₂ false target .qc (v₂.cached active pkt) pkt.qc =
      some (CompiledCycle.install env₂ s₂ pkt.qc) :=
    CommitInstall.commits_iff.mpr ⟨rfl,kind,height,Or.inr accepted,CompiledCycle.install_eq _ _ _⟩
  have peer : RouteInstall.peer env₂ s₂ v₂ .wire false active pkt = some (CompiledCycle.install env₂ s₂ pkt.qc) := by
    rw [RouteInstall.peer,current]
    exact commit
  have first : (CompiledCycle.install env st qc).tip.value = qc.fields.value := by
    rw [CompiledCycle.install_eq]; exact (CommitInstall.installedTip env st qc).2.1
  have second : (CompiledCycle.install env₂ s₂ pkt.qc).tip.value = pkt.qc.fields.value := by
    rw [CompiledCycle.install_eq]; exact (CommitInstall.installedTip env₂ s₂ pkt.qc).2.1
  have held : (CompiledCycle.install env₂ s₂ pkt.qc).tip.commitQC = some pkt.qc := by
    rw [CompiledCycle.install_eq]; exact (CommitInstall.installedTip env₂ s₂ pkt.qc).2.2.1
  refine ⟨.received v₂ reached trust .wire false active pkt binds seen peer,
    (CompiledRouteAgreement.compiledCommit_eq ..).trans commit,held,?_⟩
  rw [second,first,same]

end SecondPeer

end Sumeragi.CompiledProgress
