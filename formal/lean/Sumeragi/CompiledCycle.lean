import Sumeragi.CommitteeCycle
import Sumeragi.CompiledResume
import Sumeragi.CompiledEnter
import Sumeragi.CompiledInstall
import Sumeragi.CompiledBody
import Sumeragi.CompiledCommitRoute
import Sumeragi.CompiledDispatch
import Sumeragi.InputIR

/-! Composition for the boundary cycle at a single observed input position.
One FIFO occurrence connects the compiled installation, action routing,
worker acknowledgement and successor installation. Historical signing, native
worker service, the epoch and validity predicates and normal returns retain their
respective assumptions. -/
namespace Sumeragi.CompiledCycle

open VotePool VoteAuthentication CertifiedApply NodeApplication AppliedNotice
open PipelineTiming CommitteeCycle CompiledDispatch

private theorem turnIndex {q ready t turns i} (observed : turnAt q turns i = some (ready,t)) :
    turns[i]? = some t := by
  induction turns generalizing q i with
  | nil => simp [turnAt] at observed
  | cons x rest ih =>
    cases reached : x.reached <;> cases i <;> simp_all [turnAt]
    exact ih observed

variable {c : Committee} {h : History c} {d : VotePoolAgreement.Domain}
  {f : VoteOrigin.Formation h d} {site : Site f} {a : Available site}
  {p : AtSite site} {x : NativeApply.Session} {w : WorkInputs a x} {l ts}
  {next later : Config}

local notation "choice" => choose p.live.tip.height a.body.height next later
local notation "raw" => CommitApply.appliedEvent (head a.item) x.config

/-- The reached input uses the exact local queue head. The compiled clock
sample, queue update and unmodified ingress are all observable here. -/
structure Calls (q : DriverFeedback.Queue) (t : DriverFeedback.Turn) (e : CommitApply.Event) : Prop where
  active : q.halted = false
  head : q.pending = .worker e :: (DriverFeedback.select q t).2.pending
  pop : ∀ old ingress, InputMachine.program.run t.now.val (DriverTick.coreWakeup ⟨q.halted,t.deadlines⟩)
    ⟨old,List.range q.pending.length,ingress⟩ {} =
    ⟨⟨t.now.val,(List.range q.pending.length).tail,ingress⟩,
      some (.localEvent 0),[.sampleClock,.readWake,.pollLocal]⟩
  /-- The wrapper starts with the clock stored by selection and routes the
  entire returned vector in order, for any correlated Core result. -/
  wrapper : ∀ {A : Type} (applied : Nat) (refuse : Nat → Nat → Bool)
      (reduce : Nat → DriverFeedback.Item → List A),
    InputMachine.runHandle InputMachine.handleProgram t.now.val t.now.val applied (.worker e)
      (fun h => DriverFeedback.admit (refuse h)) reduce =
      (t.now.val, [.store t.now.val, .readApplied applied, .admit applied (.worker e),
                   .reduce t.now.val (.worker e), .route (reduce t.now.val (.worker e))])
  handler : appliedCall (handle .blockApplied q.halted) e = some e

/-- Compose the installer's flush call with the compiled FIFO loop. -/
def install (env : CommitInstall.Env) (st : CommitInstall.State) (qc : QC) :=
  CompiledInstall.runWith CompiledFlush.run env st qc

theorem install_eq (env : CommitInstall.Env) (st : CommitInstall.State) (qc : QC) :
    install env st qc = CommitInstall.install env st qc :=
  CompiledInstall.runWith_eq_install _ CompiledFlush.refines env st qc

/-- Node queue after offering this particular Core output and covering its barrier. -/
def routeCommit (w : WorkInputs a x) (item : CommitInstall.Applied) :=
  CompiledCommitRoute.queue w.objects false false w.queued
    (CompiledCommitRoute.effects w.driver (w.objects.offer item) w.seq)

/-- Read the actual emitted occurrence and feed it to the node's commit route.
Any older or identical jobs ahead of it keep their positions. -/
theorem delivery (w : WorkInputs a x) :
    ((install site.env site.state f.qc).result.emitted[a.older.length]?).map (routeCommit w) =
    some (before w.objects w.driver w.queued ++ [head a.item]) := by
  rw [install_eq]
  have found := a.output.1
  change (CommitInstall.install site.env site.state f.qc).result.emitted[a.older.length]? = _ at found
  rw [found, Option.map_some, routeCommit, CompiledCommitRoute.queueOrder _ _ _ _ _ w.invariant w.covered]

/-- A delayed delivery reuses the pending FIFO left by the original install.
The covering persistence completion orders the released body after every
previous execution job, including earlier jobs with identical contents. -/
theorem lateDelivery (late : DelayedApply.Late site) (w : WorkInputs late.available x) :
    let waiting := install site.env site.state f.qc
    let key := CompiledWanted.key late.authority late.held.wants late.native
    let received := CompiledBody.run late.held waiting.result.pending late.body key
    waiting.result.stop = .missing ∧ received.stored = [late.body] ∧
    (((received.drain.map CommitInstall.Result.emitted).bind List.head?).map (routeCommit w)) =
      some (before w.objects w.driver w.queued ++ [head late.available.item]) := by
  dsimp only
  rw [install_eq]
  change site.installed.result.stop = _ ∧ _
  obtain ⟨stored, _, emitted⟩ := CompiledBody.late late
  refine ⟨late.waiting.2.2.2.2, stored, ?_⟩
  change (((CompiledBody.run _ site.installed.result.pending _ _).drain.map _).bind List.head?).map _ = _
  rw [emitted]
  simp only [Option.bind_some, List.head?_cons, Option.map_some]
  rw [routeCommit, CompiledCommitRoute.queueOrder _ _ _ _ _ w.invariant w.covered]

/-- A single FIFO position witnesses the predecessor's time, worker event and
callback. A single successor QC witnesses formation under the selected
epoch, the certificate in the successor tip and the retained parent. -/
def BoundaryRun (timing : Schedule w l ts) (v : Projection a x.config p.live)
    (genesis round : UInt64) (st : CommitInstall.State) (env : CommitInstall.Env)
    (r : Round st.tip.height choice.1 choice.2) : Prop :=
    ∃ run : Service a p x, ∃ cursor i qc ready,
      run.toWork = timing.work ∧ Completed run v ∧ run.turns = DriverFairness.first ts ((w.localQueue.length+1)*13) ∧
      i < (w.localQueue.length+1)*13 ∧
      (ts i).now.val ≤ timing.installed + l.beforePoll (before w.objects w.driver w.queued).length
        timing.refusals w.count + ((w.localQueue.length+1)*13-1)*l.turn ∧
      DriverFeedback.opportunities (run.turns.take i) = w.localQueue.length ∧
      (completion run cursor).event = some raw ∧ selected run cursor i = some (.notice raw) ∧
      turnAt (DriverFeedback.collect ⟨false,run.localQueue⟩ ((completion run cursor).event.toList.map
        DriverFeedback.Item.worker)) run.turns i = some (ready,ts i) ∧ Calls ready (ts i) raw ∧
      (((install site.env site.state f.qc).result.emitted[a.older.length]?).map (routeCommit w)) =
        some (before w.objects w.driver w.queued ++ [head a.item]) ∧
      (((appliedCall (handle .blockApplied ready.halted) raw).bind (notice v.decode)).bind
        (fun e => (CompiledEnter.callback v.headers p.live e genesis round true).map (·.action))) =
        some (.enter choice.1 0 choice.2) ∧
      Installed st r env qc ∧
      (∀ verified, CompiledCommitHeight.run false qc.fields.kind qc.fields.height choice.1 .formed verified =
        (false,true)) ∧
      (install env st qc).tip.commitQC = some qc ∧
      (install env st qc).tip.prev = some st.tip.value ∧
      (install env st qc).tip.prevQC = st.tip.commitQC ∧
      TipWindow.Run (boot p) [] (TipWindow.afterCommit (updated a p v) st.tip qc
        (env.exec qc.fields.value.blockHash)) (p.outstanding.tail ++ [qc])
        (p.acceptedBefore + p.older.length + 1)

theorem boundary {timing : Schedule w l ts} {v : Projection a x.config p.live}
    {genesis round : UInt64} {st : CommitInstall.State} {env : CommitInstall.Env}
    {r : Round st.tip.height choice.1 choice.2}
    (size : ∀ cfg, (updated a p v).slots (TipWindow.sat p.live.tip.height 1) = some (.ready cfg) →
      CompiledEnter.Capacity cfg)
    (cycle : Cycle timing v genesis round st env r) :
    BoundaryRun timing v genesis round st env r := by
  obtain ⟨run,sameCursor,i,qc,same,done,turns,within,time,position,pick,emitted,read,entry,installed,past⟩ := cycle
  obtain ⟨ready,t,atTurn,alive,forward⟩ := selectedCall pick
  have exactTurn := turnIndex atTurn
  rw [turns] at exactTurn
  have eq : ts i = t := by simpa [DriverFairness.first,List.getElem?_map,List.getElem?_range,within] using exactTurn
  subst t
  have selectedHere : (DriverFeedback.select ready (ts i)).1 = .notice raw := by
    have hit := turnAt_eq (DriverFeedback.collect ⟨false,run.localQueue⟩
      ((completion run sameCursor).event.toList.map DriverFeedback.Item.worker)) run.turns i
    rw [atTurn,Option.map_some] at hit
    exact Option.some.inj (hit.trans pick)
  change appliedCall (handle .blockApplied ready.halted) raw = some raw at forward
  have pop := InputMachine.noticeSelected selectedHere
  refine ⟨run,sameCursor,i,qc,ready,same,done,turns,within,time,position,emitted,pick,atTurn,
    ⟨alive,(pop 0 []).1,fun old ingress => (pop old ingress).2,
      fun applied refuse reduce => InputMachine.compiledHandle _ _ applied _ _ _ reduce
        (DriverFeedback.admitWorker (refuse applied) _),forward⟩,
    delivery w,?_,installed,?_,?_,?_,?_,past⟩
  · have decoded : notice v.decode raw = some (event a p v) := by
      simpa only [pick, readNotice] using read
    have normal := CompiledEnter.callback_eq v.headers p.live (event a p v) genesis round true (by
      intro xs accepted cfg found
      have eq := Option.some.inj (accepted.symm.trans done.accepted)
      subst xs
      exact size cfg found)
    rw [forward, Option.bind_some, decoded, Option.bind_some, normal]
    simpa only [read, Option.bind_some] using entry
  · intro verified
    simp [CompiledCommitHeight.run,CompiledCommitHeight.trusted,installed.kind,installed.height]
  · simpa only [install_eq] using installed.retained.1
  · simpa only [install_eq] using installed.retained.2.1
  · simpa only [install_eq] using installed.retained.2.2

/-- Conditional liveness from the worker schedule, timer service and the next
committee's serviced quorum. The clock bound ends at selection of the original
worker notice. The successor certificate is reached by the quorum-th vote. -/
theorem progress (timing : Schedule w l ts) (v : Projection a x.config p.live)
    (original : (x.bodyOf a.body.bodyId).head f.qc = head a.item)
    (step : ∀ i, i+1 < (w.localQueue.length+1)*13 → (ts (i+1)).now.val ≤ (ts i).now.val + l.turn)
    (service : NodeTiming.Serviced ts ((w.localQueue.length+1)*13) ∨
      ∃ served, TimerCooldown.Service ts served ((w.localQueue.length+1)*13))
    (live : DriverFeedback.Live (DriverFairness.first ts ((w.localQueue.length+1)*13)))
    (out : v.update = .boundary next later) (genesis round : UInt64)
    (st : CommitInstall.State) (env : CommitInstall.Env)
    (same : noticeTip st.tip = (updated a p v).tip) (r : Round st.tip.height choice.1 choice.2)
    (size : ∀ cfg, (updated a p v).slots (TipWindow.sat p.live.tip.height 1) = some (.ready cfg) →
      CompiledEnter.Capacity cfg) :
    BoundaryRun timing v genesis round st env r := by
  apply boundary size
  rcases service with due | ⟨_, cooldown⟩
  · exact boundaryCycle timing v original step due live out genesis round st env same r
  · exact boundaryCycleCooldown timing v original step cooldown live out genesis round st env same r

end Sumeragi.CompiledCycle
