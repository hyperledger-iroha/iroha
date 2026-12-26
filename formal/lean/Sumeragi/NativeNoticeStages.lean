import Sumeragi.CompiledCommitStage
import Sumeragi.NativeNoticeOrigin
import Sumeragi.InputIR

/-! Stage order of the compiled commit queue, the scheduler prefix derived
from it, and selection from the compiled `next_input` program.

A stage run (`SRun`) is a sequence of `SCall`s on the node state with the
stage cursor (`SKernel`). Compiled from MIR: `ExecSched::commit`,
`ExecSched::commit_step` (behind the guard of `next`, checked over the slice),
`ExecSched::done` with the stage cursor (split by `done_effect`),
`Kernel::collect`, and the `next_input` selection (the compiled
`InputMachine.program` over labels of `local`). `other` covers every other
driver call: it may set `running` (never to a stage operation it did not find
there), `halted`, and add quiet events.

`SHist` records, for the proofs only, the old record (`Hist`), the marks of
the front job (`Mark`: an issued operation or an accepted successful
completion) and, per publication, its job's marks. `RInv` holds from
`ExecSched::new` and every call keeps it (`SRun.reach`). From it:

* `issue_order`: the front record names only the front job and holds, in
  order, each earlier stage's issue and successful completion before the issue
  of the current operation;
* `published_order`: each publication's record names only its job and holds
  `Prepare` issued, `Prepared(Ok(Some (res x.qc)))`, `Append` issued, durable
  `Appended`, `Commit` issued, in order;
* `published_trace`, `published_durable`: the `CommitApply` replay of that
  record is a reachable trace in `Appended` with the publish in flight (the
  derived scheduler prefix); `front_refines` is the refinement at every state;
* `StageProv.stepFrom`, `inputsStaged`, `inputsLocalStaged`: the
  `FeedbackAgreement` steps and inputs with that derived prefix;
* `reach_committedOk`: `(Commit, Committed(Ok))` always publishes the front job;
* `SRun.base`: the stage-free projection of a stage run is a `Run` of
  `NativeNoticeOrigin` (so `streamAt`, `queueAt` and `inputs` apply);
* `compiled_local`, `selectCompiled`: a compiled local selection pops exactly
  the front of `local`.

Hypotheses: `StageFree` (the summarised regions of `done` store no stage
operation in `running`), `RouteStageFree` (likewise for the summarised route
of `collect`), the `other` constructor, and `StageProv.result` (`res` agrees
with the available certificate). The model is fed only the polls at
`commit_step` and the successful completions (`Mark.input`); see
`front_refines`. -/
namespace Sumeragi.NativeNoticeStages

open CompiledExecQueueProgram (Running Commit Done Oracle Quiet Qc Body)

/-- Events of the compiled programs (not `Sumeragi.Event`). -/
abbrev Ev := CompiledExecQueueProgram.Event
open CompiledCommitStageProgram (Sched Stage Op)
open CompiledCommitStage
open CommitApply (Phase Cursor Input Head)

/-! ### The `CommitApply` model fed by compiled stage calls -/

/-- The `CommitApply` phase of a compiled stage cursor: a `Fresh` stage after a
durable append is the model's re-preparation. -/
def phaseOf : Stage → Bool → Phase
  | .fresh, false => .fresh
  | .fresh, true => .reprepare
  | .prepared, _ => .prepared
  | .appended, _ => .appended

/-- The largest `UInt64`. -/
def maxTime : UInt64 := 0xFFFFFFFFFFFFFFFF

theorem maxTime_toNat : maxTime.toNat = 2 ^ 64 - 1 := by decide

/-- The poll fed when `commit_step` issues an operation: any time, every wait
released, no discard pending. -/
def pollAll : Input := .poll maxTime (fun _ => true) false

private theorem run_poll_eq (b : DriverPersistence.Backoff) (h : Head) (p : Phase) (c : Cursor) :
    CommitApply.run b 0 h p c pollAll =
      ⟨p, .stay, (CommitApply.start h p c maxTime (fun _ => true) false).1, none⟩ := rfl

theorem run_poll (b : DriverPersistence.Backoff) (h : Head) (p : Phase) (c : Cursor)
    (hp : p.op.isSome = true) (hh : c.halted = none) (hw : c.waitFor = none)
    (hr : c.retryAt.all (· ≤ 2 ^ 64 - 1) = true) :
    (CommitApply.run b 0 h p c pollAll).phase = p ∧
      (CommitApply.run b 0 h p c pollAll).cursor.busy = true ∧
      (CommitApply.run b 0 h p c pollAll).cursor.halted = none ∧
      (CommitApply.run b 0 h p c pollAll).cursor.waitFor = none ∧
      (CommitApply.run b 0 h p c pollAll).cursor.retryAt = c.retryAt ∧
      (CommitApply.run b 0 h p c pollAll).edge.marks h = [] := by
  obtain ⟨op, hop⟩ := Option.isSome_iff_exists.mp hp
  rw [run_poll_eq]
  refine ⟨rfl, ?_, ?_, ?_, ?_, rfl⟩ <;>
    cases hb : c.busy <;>
    simp [CommitApply.start, CommitApply.ready, hh, hw, hb, hop, maxTime_toNat, hr]

/-- One fed completion: the phase it reaches, `busy` cleared, the halt kept,
no wait, a representable retry time, and the marks it adds. -/
structure Fed {p : Phase} (m : CommitApply.Result p) (c : Cursor) (q : Phase) (h : Head)
    (marks : List CommitApply.Mark) : Prop where
  phase : m.phase = q
  idle : m.cursor.busy = false
  halted : m.cursor.halted = c.halted
  wait : m.cursor.waitFor = none
  bound : m.cursor.retryAt.all (· ≤ 2 ^ 64 - 1) = true
  marks : m.edge.marks h = marks

theorem Fed.of_eq {p q : Phase} {m : CommitApply.Result p} {e : CommitApply.Edge p q} {cur c : Cursor}
    {ev : Option CommitApply.Event} {h : Head} {marks : List CommitApply.Mark}
    (eq : m = ⟨q, e, cur, ev⟩) (hb : cur.busy = false) (hh : cur.halted = c.halted)
    (hw : cur.waitFor = none) (hr : cur.retryAt.all (· ≤ 2 ^ 64 - 1) = true)
    (hm : e.marks h = marks) : Fed m c q h marks := by
  subst eq
  exact ⟨rfl, hb, hh, hw, hr, hm⟩

/-- A matching `Prepared` answer: `Fresh` becomes `Prepared`. -/
theorem run_prepared_fresh (b : DriverPersistence.Backoff) (h : Head) (c : Cursor) (hb : c.busy = true) :
    Fed (CommitApply.run b 0 h .fresh c (.done 0 (.prepared (some h.qc.fields.value.result))))
      c .prepared h [.checked h] :=
  Fed.of_eq (e := .verified) (ev := none)
    (cur := {c with busy := false, waitFor := none, retryAt := none, prepareRefusal := none, failures := 0})
    (by simp [CommitApply.run, CommitApply.complete, hb]; rfl) rfl rfl rfl rfl rfl

/-- A matching `Prepared` answer after a durable append: `Reprepare` becomes `Appended`. -/
theorem run_prepared_again (b : DriverPersistence.Backoff) (h : Head) (c : Cursor) (hb : c.busy = true) :
    Fed (CommitApply.run b 0 h .reprepare c (.done 0 (.prepared (some h.qc.fields.value.result))))
      c .appended h [.checked h] :=
  Fed.of_eq (e := .verifiedAgain) (ev := none)
    (cur := {c with busy := false, waitFor := none, retryAt := none, prepareRefusal := none})
    (by simp [CommitApply.run, CommitApply.complete, hb]; rfl) rfl rfl rfl rfl rfl

/-- A durable `Appended` answer: `Prepared` becomes `Appended`. -/
theorem run_durable (b : DriverPersistence.Backoff) (h : Head) (c : Cursor) (hb : c.busy = true) :
    Fed (CommitApply.run b 0 h .prepared c (.done 0 (.appended true none))) c .appended h [.durable h] :=
  Fed.of_eq (e := .durable) (ev := none)
    (cur := {c with busy := false, appendRefusal := none, failures := 0, retryAt := none, waitFor := none})
    (by simp [CommitApply.run, CommitApply.complete, hb]) rfl rfl rfl rfl rfl

/-- The cursor after a retried publication answered at time 0. -/
def retriedCursor (b : DriverPersistence.Backoff) (c : Cursor) : Cursor :=
  { c with
    busy := false
    failures := min (2 ^ 32 - 1) (c.failures + 1)
    retryAt := some (min (2 ^ 64 - 1) ((0 : UInt64).toNat +
      DriverPersistence.delay b (min (2 ^ 32 - 1) (c.failures + 1))))
    waitFor := none
    prepareRefusal := none }

/-- A retried publication: `Appended` becomes `Reprepare`, with a backoff time. -/
theorem run_retried (b : DriverPersistence.Backoff) (h : Head) (c : Cursor) (hb : c.busy = true) :
    Fed (CommitApply.run b 0 h .appended c (.done 0 (.retry .publish none))) c .reprepare h [] :=
  Fed.of_eq (e := .retryPublish) (ev := none)
    (cur := retriedCursor b c)
    (by simp [CommitApply.run, CommitApply.complete, hb]; rfl) rfl rfl rfl (by simpa [retriedCursor] using Nat.min_le_left _ _) rfl

/-- The publication answer in `Appended` with the operation in flight. -/
theorem run_published (b : DriverPersistence.Backoff) (h : Head) (c : Cursor) (cfg : Nat) (hb : c.busy = true) :
    (CommitApply.run b 0 h .appended c (.done 0 (.published cfg))).phase = .applied cfg ∧
      (CommitApply.run b 0 h .appended c (.done 0 (.published cfg))).event =
        some (CommitApply.appliedEvent h cfg) := by
  constructor <;> simp [CommitApply.run, CommitApply.complete, hb]

theorem run_published' (b : DriverPersistence.Backoff) (h : Head) (c : Cursor) (cfg : Nat) (hb : c.busy = true) :
    (CommitApply.run b 0 h .appended c (.done 0 (.published cfg))).phase = .applied cfg :=
  (run_published b h c cfg hb).1

/-! ### Replaying compiled stage calls in the model -/

/-- What a compiled stage call recorded about the front job. -/
inductive Mark where
  /-- `commit_step` issued `op` (it names the front job). -/
  | issued (op : Op)
  /-- `done` accepted `Prepared(Ok(Some v))` of the running `Prepare` for the front job `x`. -/
  | prepared (x : Commit) (v : Nat)
  /-- `done` accepted a durable `Appended` of the running `Append`; `x` was the front job. -/
  | durable (x : Commit)
  /-- `done` accepted `Committed(Err(Retryable | Deferred))` of the running `Commit`; `x` was
  the front job. -/
  | retried (x : Commit)
  deriving DecidableEq

def Mark.job : Mark → Commit
  | .issued op => op.job
  | .prepared x _ | .durable x | .retried x => x

/-- The `CommitApply` input of a mark. -/
def Mark.input : Mark → Input
  | .issued _ => pollAll
  | .prepared _ v => .done 0 (.prepared (some v))
  | .durable _ => .done 0 (.appended true none)
  | .retried _ => .done 0 (.retry .publish none)

/-- A model state: phase, cursor and the marks of the edges taken. -/
structure MState where
  phase : Phase
  cursor : Cursor
  log : List CommitApply.Mark

def MState.feed (b : DriverPersistence.Backoff) (h : Head) (m : MState) (i : Input) : MState :=
  ⟨(CommitApply.run b 0 h m.phase m.cursor i).phase, (CommitApply.run b 0 h m.phase m.cursor i).cursor,
    m.log ++ (CommitApply.run b 0 h m.phase m.cursor i).edge.marks h⟩

/-- The model replay of the marks of one job, from a fresh cursor. -/
def replay (b : DriverPersistence.Backoff) (h : Head) (ms : List Mark) : MState :=
  ms.foldl (fun m x => m.feed b h x.input) ⟨.fresh, {}, []⟩

theorem replay_snoc (b : DriverPersistence.Backoff) (h : Head) (ms : List Mark) (x : Mark) :
    replay b h (ms ++ [x]) = (replay b h ms).feed b h x.input := by
  simp [replay, List.foldl_append]

private theorem fold_trace (b : DriverPersistence.Backoff) (h : Head) :
    ∀ (ms : List Mark) (m : MState), CommitApply.Trace b 0 h m.phase m.cursor m.log →
      CommitApply.Trace b 0 h (ms.foldl (fun m x => m.feed b h x.input) m).phase
        (ms.foldl (fun m x => m.feed b h x.input) m).cursor
        (ms.foldl (fun m x => m.feed b h x.input) m).log
  | [], _, t => t
  | x :: xs, _, t => fold_trace b h xs _ (t.step x.input)

/-- Every replay is a reachable `CommitApply` trace (previous height `0`). -/
theorem replay_trace (b : DriverPersistence.Backoff) (h : Head) (ms : List Mark) :
    CommitApply.Trace b 0 h (replay b h ms).phase (replay b h ms).cursor (replay b h ms).log :=
  fold_trace b h ms _ (CommitApply.Trace.initial [])

/-- The model state agrees with the compiled stage cursor. -/
structure MCorr (m : MState) (s : Sched) : Prop where
  phase : m.phase = phaseOf s.stage s.appended
  halted : m.cursor.halted = none
  wait : m.cursor.waitFor = none
  bound : m.cursor.retryAt.all (· ≤ 2 ^ 64 - 1) = true
  busy : isStage s.running = true → m.cursor.busy = true

theorem MCorr.init {s : Sched} (hs : s.stage = .fresh) (ha : s.appended = false)
    (hr : isStage s.running = false) : MCorr ⟨.fresh, {}, []⟩ s :=
  ⟨by rw [hs, ha]; rfl, rfl, rfl, rfl, fun h => by rw [hr] at h; cases h⟩

theorem MCorr.fed {m : MState} {s s' : Sched} {i : Input} {b : DriverPersistence.Backoff} {h : Head}
    {q : Phase} {marks : List CommitApply.Mark} (corr : MCorr m s)
    (fed : Fed (CommitApply.run b 0 h m.phase m.cursor i) m.cursor q h marks)
    (hq : q = phaseOf s'.stage s'.appended) (hr : isStage s'.running = false) :
    MCorr (m.feed b h i) s' :=
  ⟨fed.phase.trans hq, fed.halted.trans corr.halted, fed.wait, fed.bound,
    fun h' => by rw [hr] at h'; cases h'⟩

theorem phaseOf_op (st : Stage) (ap : Bool) : (phaseOf st ap).op.isSome = true := by
  cases st <;> cases ap <;> rfl

/-! ### Compiled stage runs -/

open CompiledCollectProgram (Kernel)
open NativeNoticeOrigin (Hist Call Run Inv)

/-- The modelled node with the stage cursor. -/
structure SKernel where
  exec : Sched
  localQueue : List Ev

def SKernel.base (k : SKernel) : Kernel := ⟨CompiledCommitStage.base k.exec, k.localQueue⟩

/-- A kernel returned by the compiled `collect`, with the stage cursor it
cannot write (only `done` writes it). -/
def lift (k : Kernel) (st : Stage) (ap : Bool) : SKernel :=
  ⟨⟨k.exec.running, k.exec.commits, k.exec.applied, k.exec.halted, k.exec.events, st, ap⟩, k.localQueue⟩

/-- The initial node: compiled `ExecSched::new` and an empty `local`. -/
def SKernel.start (a : UInt64) : SKernel := ⟨CompiledCommitStageProgram.new a, []⟩

/-- Proof-only record: the old record, the marks of the current front job,
and, per publication, the marks its job had collected. -/
structure SHist where
  base : Hist := {}
  front : List Mark := []
  marks : List (List Mark) := []

/-- `1` when the front of a queue is a notice. -/
def headCount : List Ev → Nat
  | x :: _ => if CompiledExecQueue.Event.isApplied x then 1 else 0
  | [] => 0

/-- The summarised `Kernel::route` of `collect` never stores a stage operation
in `running` (hypothesis on the oracle; same justification as `StageFree`). -/
def RouteStageFree (o : CompiledCollectProgram.Oracle) : Prop :=
  ∀ n items, isStage (o.route n items).running = false

variable (res : Qc → Nat)

/-- One driver call on the modelled node with the stage cursor. Compiled:
`commit`, `commit_step` (behind the guard of `next`, checked over the slice),
`done` (split by `done_effect`), `collect`, and the `next_input` selection
(the compiled `InputMachine.program` over labels of `local`). `other` is every
other driver call: it may set `running` (never to a stage operation it did not
find there) and `halted`, and add quiet events; it touches neither `commits`,
`applied` nor the stage cursor. -/
inductive SCall : SKernel × SHist → SKernel × SHist → Prop where
  | commit {k : SKernel} {g : SHist} {block : Body} {qc : Qc} {s : Sched} :
      CompiledCommitStageProgram.commit k.exec block qc = some s →
      SCall (k, g) (⟨s, k.localQueue⟩, {g with base := {g.base with
        enqueued := g.base.enqueued ++ if k.exec.halted.isSome then [] else [{ block, qc }]}})
  | step {k : SKernel} {g : SHist} {s : Sched} {op : Op} :
      k.exec.running = none → k.exec.halted = none →
      CompiledCommitStageProgram.commitStep k.exec = some (s, some op) →
      SCall (k, g) (⟨s, k.localQueue⟩, {g with front := g.front ++ [.issued op]})
  | quietDone {k : SKernel} {g : SHist} {o : Oracle} {now : UInt64} {d : Done} {s : Sched}
      {r : Option UInt64} :
      StageFree o → CompiledCommitStageProgram.done res o k.exec now d = some (s, r) →
      Spec res o k.exec d s r .none → SCall (k, g) (⟨s, k.localQueue⟩, g)
  | preparedDone {k : SKernel} {g : SHist} {o : Oracle} {now : UInt64} {d : Done} {s : Sched}
      {r : Option UInt64} {x : Commit} :
      StageFree o → CompiledCommitStageProgram.done res o k.exec now d = some (s, r) →
      Spec res o k.exec d s r (.prepared x) →
      SCall (k, g) (⟨s, k.localQueue⟩, {g with front := g.front ++ [.prepared x (res x.qc)]})
  | durableDone {k : SKernel} {g : SHist} {o : Oracle} {now : UInt64} {d : Done} {s : Sched}
      {r : Option UInt64} {x : Commit} :
      StageFree o → k.exec.commits.head? = some x →
      CompiledCommitStageProgram.done res o k.exec now d = some (s, r) → Spec res o k.exec d s r .durable →
      SCall (k, g) (⟨s, k.localQueue⟩, {g with front := g.front ++ [.durable x]})
  | retriedDone {k : SKernel} {g : SHist} {o : Oracle} {now : UInt64} {d : Done} {s : Sched}
      {r : Option UInt64} {x : Commit} :
      StageFree o → k.exec.commits.head? = some x →
      CompiledCommitStageProgram.done res o k.exec now d = some (s, r) → Spec res o k.exec d s r .retried →
      SCall (k, g) (⟨s, k.localQueue⟩, {g with front := g.front ++ [.retried x]})
  | publish {k : SKernel} {g : SHist} {o : Oracle} {now : UInt64} {d : Done} {s : Sched}
      {r : Option UInt64} {x : Commit} {cfg : Nat} :
      StageFree o → CompiledCommitStageProgram.done res o k.exec now d = some (s, r) →
      Spec res o k.exec d s r (.published x cfg) →
      SCall (k, g) (⟨s, k.localQueue⟩,
        { base := {g.base with completed := g.base.completed ++ [(x, cfg)]}
          front := []
          marks := g.marks ++ [g.front] })
  | collect {k : SKernel} {g : SHist} {o : CompiledCollectProgram.Oracle} {k' : Kernel} :
      RouteStageFree o → CompiledCollectProgram.collect o k.base = some k' →
      SCall (k, g) (lift k' k.exec.stage k.exec.appended, {g with base := {g.base with
        enqueued := g.base.enqueued ++ k'.exec.commits.drop k.exec.commits.length
        appended := g.base.appended ++ k'.localQueue.drop k.localQueue.length}})
  | select {k : SKernel} {g : SHist} (lab : Ev → Nat) {sample wake clock : Nat}
      {ingress : List (Nat × Nat)} {id : Nat} :
      (InputMachine.program.run sample wake ⟨clock, k.localQueue.map lab, ingress⟩ {}).output =
        some (.localEvent id) →
      SCall (k, g) ({k with localQueue := k.localQueue.tail},
        {g with base := {g.base with popped := g.base.popped + headCount k.localQueue}})
  | other {k : SKernel} {g : SHist} (running : Option Running) (halted : Option Nat)
      (events answers : List Quiet) :
      running = k.exec.running ∨ isStage running = false →
      SCall (k, g)
        (⟨{ k.exec with
            running := running
            halted := halted
            events := k.exec.events ++ events.map Quiet.event },
          k.localQueue ++ answers.map Quiet.event⟩,
         {g with base := {g.base with appended := g.base.appended ++ answers.map Quiet.event}})

inductive SRun : SKernel × SHist → SKernel × SHist → Prop where
  | refl (a) : SRun a a
  | step {a b c} : SRun a b → SCall res b c → SRun a c

/-! ### Selection from the compiled `next_input` program -/

/-- Whenever the compiled `next_input` program (`InputMachine.program`, over
the labels `lab` of `local`) returns a local event, `local` was non-empty,
the returned identity is the label of its front, and the residual queue is
the labels of the rest. -/
theorem compiled_local {α : Type} (lab : α → Nat) (l : List α) (sample wake clock : Nat)
    (ingress : List (Nat × Nat)) {id : Nat}
    (hit : (InputMachine.program.run sample wake ⟨clock, l.map lab, ingress⟩ {}).output =
      some (.localEvent id)) :
    ∃ x rest, l = x :: rest ∧ id = lab x ∧
      (InputMachine.program.run sample wake ⟨clock, l.map lab, ingress⟩ {}).state.localEvents =
        rest.map lab := by
  rw [InputMachine.compiled] at hit ⊢
  by_cases due : wake ≤ sample
  · simp [InputMachine.expected, due] at hit
  · cases l with
    | cons x rest =>
      simp only [InputMachine.expected, due, if_false, List.map_cons, Option.some.injEq,
        InputMachine.Observed.localEvent.injEq] at hit ⊢
      exact ⟨x, rest, rfl, hit.symm, rfl⟩
    | nil =>
      rcases ingress with _ | ⟨⟨peer, msg⟩, rest⟩ <;> simp [InputMachine.expected, due] at hit

/-- A compiled local selection is a `select` step of the old run. -/
theorem selectCompiled {k : Kernel} (g : Hist) (lab : Ev → Nat) {sample wake clock : Nat}
    {ingress : List (Nat × Nat)} {id : Nat}
    (hit : (InputMachine.program.run sample wake ⟨clock, k.localQueue.map lab, ingress⟩ {}).output =
      some (.localEvent id)) :
    ∃ x rest, k.localQueue = x :: rest ∧ id = lab x ∧
      Call (k, g) ({k with localQueue := rest},
        {g with popped := g.popped + if CompiledExecQueue.Event.isApplied x then 1 else 0}) := by
  obtain ⟨x, rest, hl, hid, _⟩ := compiled_local lab k.localQueue sample wake clock ingress hit
  exact ⟨x, rest, hl, hid, .select hl⟩

/-! ### Projection onto the old run -/

/-- The loop of `Kernel::collect` keeps `running` or stores the summarised
route's value. -/
theorem loop_running (o : CompiledCollectProgram.Oracle) :
    ∀ (items : List Ev) (k k' : Kernel), CompiledCollectProgram.collectLoop o items k = some k' →
      k'.exec.running = k.exec.running ∨ ∃ n items', k'.exec.running = (o.route n items').running
  | [], k, k', h => by
    rw [CompiledCollectProgram.collectLoop.eq_1] at h
    simp only [Option.some.injEq] at h
    subst h
    exact Or.inl rfl
  | e :: rest, k, k', h => by
    cases e with
    | blockApplied height hash header cfg =>
      simp only [CompiledCollectProgram.collectLoop] at h
      have r := loop_running o rest _ k' h
      exact r
    | other t i =>
      simp only [CompiledCollectProgram.collectLoop] at h
      have r := loop_running o rest _ k' h
      exact r
    | recovery height =>
      simp only [CompiledCollectProgram.collectLoop] at h
      rcases loop_running o rest _ k' h with r | r
      · exact Or.inr ⟨13, _, r⟩
      · exact Or.inr r

/-- Under `RouteStageFree`, `collect` stores no new stage operation in `running`. -/
theorem collect_running {o : CompiledCollectProgram.Oracle} {k k' : Kernel}
    (h : CompiledCollectProgram.collect o k = some k') (free : RouteStageFree o) :
    k'.exec.running = k.exec.running ∨ isStage k'.exec.running = false := by
  rcases loop_running o _ _ _ h with r | ⟨n, items, r⟩
  · exact Or.inl r
  · exact Or.inr (by rw [r]; exact free n items)

/-- A quiet change of the scheduler is an `other` step of the old run. -/
theorem quiet_other {k : Kernel} (g : Hist) {s : CompiledExecQueueProgram.Sched}
    (q : CompiledExecQueue.Quietly k.exec s) : Call (k, g) (⟨s, k.localQueue⟩, g) := by
  obtain ⟨cm, ap, qs, ev⟩ := q
  obtain ⟨r, cs, a, hl, es⟩ := s
  dsimp only at cm ap ev
  subst cm ap ev
  have c := Call.other (k := k) (g := g) r hl qs []
  rw [List.map_nil, List.append_nil, List.append_nil] at c
  exact c

/-- The stage-free projection of a call is a call of the old run. -/
theorem SCall.base {res : Qc → Nat} {a b : SKernel × SHist} (c : SCall res a b) :
    Call (a.1.base, a.2.base) (b.1.base, b.2.base) := by
  cases c with
  | commit hc => exact .commit (commit_base hc).1
  | @step k g s op _ _ hs =>
    obtain ⟨_, _, _, rfl⟩ := commitStep_issues hs
    exact quiet_other (k := k.base) g.base ⟨rfl, rfl, [], (List.append_nil _).symm⟩
  | quietDone _ _ spec => exact quiet_other _ spec.1
  | preparedDone _ _ spec => exact quiet_other _ spec.1
  | durableDone _ _ _ spec => exact quiet_other _ spec.1
  | retriedDone _ _ _ spec => exact quiet_other _ spec.1
  | publish _ hd spec => exact .publish (done_old hd spec.1) spec.1
  | collect _ hc => exact .collect hc
  | @select k g lab sample wake clock ingress id hit =>
    obtain ⟨x, rest, hl, _, _⟩ := compiled_local lab k.localQueue sample wake clock ingress hit
    obtain ⟨exec, lq⟩ := k
    dsimp only at hl
    subst hl
    exact .select rfl
  | other running halted events answers _ => exact .other running halted events answers

theorem SRun.base {res : Qc → Nat} {a b : SKernel × SHist} (r : SRun res a b) :
    Run (a.1.base, a.2.base) (b.1.base, b.2.base) := by
  induction r with
  | refl => exact .refl _
  | step _ c ih => exact .step ih c.base

/-- The old invariant (`streamAt`, `queueAt`, `inputs`) holds on the
projection of every stage run from `ExecSched::new`. -/
theorem SRun.inv {res : Qc → Nat} {a : UInt64} {k : SKernel} {g : SHist}
    (r : SRun res (SKernel.start a, {}) (k, g)) : Inv k.base g.base :=
  r.base.inv (NativeNoticeOrigin.start_inv a)

/-! ### The stage record invariant -/

theorem _root_.Sumeragi.CompiledCommitStage.SInv.frame {s s' : Sched} (inv : SInv s) (hs : s'.stage = s.stage) (ha : s'.appended = s.appended)
    (hc : ∃ more, s'.commits = s.commits ++ more)
    (hr : s'.running = s.running ∨ isStage s'.running = false) : SInv s' := by
  obtain ⟨more, hc⟩ := hc
  refine ⟨fun h => ?_, fun h => ?_, fun h => ?_, fun h => ?_⟩
  · rcases hr with hr | hr
    · rw [hr] at h ⊢
      obtain ⟨ne, eq⟩ := inv.stage h
      exact ⟨by rw [hc]; simp [ne], by rw [hs]; exact eq⟩
    · rw [hr] at h; cases h
  · rw [ha]; exact inv.appended (by rw [← hs]; exact h)
  · rw [ha]; exact inv.prepared (by rw [← hs]; exact h)
  · rw [hc] at h
    obtain ⟨h1, _⟩ := List.append_eq_nil_iff.mp h
    obtain ⟨e1, e2⟩ := inv.empty h1
    exact ⟨hs.trans e1, ha.trans e2⟩

/-- A stage operation in `running` fixes the stage. -/
theorem _root_.Sumeragi.CompiledCommitStage.SInv.stage_eq {s : Sched} (inv : SInv s) {st : Stage} (h : s.running = some st.running) :
    s.stage = st := by
  have e := Option.some.inj ((inv.stage (by rw [h]; exact isStage_running st)).2.symm.trans h)
  generalize s.stage = a at e ⊢
  cases a <;> cases st <;> first | rfl | cases e

/-- The marks a stage needs for job `x`: the issues and successful
completions that reach it. -/
def need (res : Qc → Nat) (x : Commit) : Stage → List Mark
  | .fresh => []
  | .prepared => [.issued (.prepare x), .prepared x (res x.qc)]
  | .appended => [.issued (.prepare x), .prepared x (res x.qc), .issued (.append x), .durable x]

/-- The record of one publication of job `x`. -/
structure Pub (res : Qc → Nat) (x : Commit) (ms : List Mark) : Prop where
  /-- Every mark names `x`: no other job's stage is in between. -/
  job : ∀ m ∈ ms, m.job = x
  /-- `Prepare` issued, `Prepared(Ok(Some (res x.qc)))`, `Append` issued,
  durable `Appended`, `Commit` issued, in this order. -/
  order : (need res x .appended ++ [Mark.issued (.commit x)]).Sublist ms
  /-- The model replay is in `Appended` with the operation in flight. -/
  model : ∀ b h, h.qc.fields.value.result = res x.qc →
    (replay b h ms).phase = .appended ∧ (replay b h ms).cursor.busy = true

/-- The stage record invariant of a compiled stage run. -/
structure RInv (res : Qc → Nat) (k : SKernel) (g : SHist) : Prop where
  sinv : SInv k.exec
  job : ∀ m ∈ g.front, k.exec.commits.head? = some m.job
  order : ∀ x, k.exec.commits.head? = some x → (need res x k.exec.stage).Sublist g.front
  durable : ∀ x, k.exec.commits.head? = some x → k.exec.appended = true →
    (need res x .appended).Sublist g.front
  issued : ∀ x, k.exec.commits.head? = some x → isStage k.exec.running = true →
    (need res x k.exec.stage ++ [Mark.issued (k.exec.stage.op x)]).Sublist g.front
  model : ∀ b h x, k.exec.commits.head? = some x → h.qc.fields.value.result = res x.qc →
    MCorr (replay b h g.front) k.exec
  length : g.marks.length = g.base.completed.length
  published : ∀ p ms, (p, ms) ∈ g.base.completed.zip g.marks → Pub res p.1 ms

variable {res}

theorem RInv.start (a : UInt64) : RInv res (SKernel.start a) {} := by
  refine ⟨new_sinv a, (fun m hm => by cases hm), (fun x hx => ?_), (fun x hx => ?_), (fun x hx => ?_),
    (fun _ _ x hx => ?_), rfl, (fun p ms hm => by cases hm)⟩ <;>
    simp [SKernel.start, CompiledCommitStageProgram.new] at hx

/-- Calls that touch neither the stage cursor nor the record keep the invariant. -/
theorem RInv.frame {k k' : SKernel} {g g' : SHist} (inv : RInv res k g)
    (hs : k'.exec.stage = k.exec.stage) (ha : k'.exec.appended = k.exec.appended)
    (hc : ∃ more, k'.exec.commits = k.exec.commits ++ more)
    (hr : k'.exec.running = k.exec.running ∨ isStage k'.exec.running = false)
    (hf : g'.front = g.front) (hm : g'.marks = g.marks) (hp : g'.base.completed = g.base.completed) :
    RInv res k' g' := by
  have si := inv.sinv.frame hs ha hc hr
  obtain ⟨more, hc⟩ := hc
  obtain ⟨si0, jb, od, du, is, md, ln, pb⟩ := inv
  have run : isStage k'.exec.running = true → k'.exec.running = k.exec.running := by
    intro h
    rcases hr with hr | hr
    · exact hr
    · rw [hr] at h; cases h
  rcases hk : k.exec.commits with _ | ⟨y, ys⟩
  · have fr : g.front = [] := by
      cases hfr : g.front with
      | nil => rfl
      | cons m _ =>
        have := jb m (by rw [hfr]; exact List.mem_cons_self)
        rw [hk] at this; cases this
    obtain ⟨es, ea⟩ := si0.empty hk
    have nostage : isStage k'.exec.running = false := by
      cases h : isStage k'.exec.running
      · rfl
      · exact absurd hk (si0.stage (by rw [← run h]; exact h)).1
    refine ⟨si, fun m hm => ?_, fun x _ => ?_, fun x _ h => ?_, fun x _ h => ?_, fun b h x _ _ => ?_,
      (by rw [hm, hp]; exact ln), (by rw [hm, hp]; exact pb)⟩
    · rw [hf, fr] at hm; cases hm
    · rw [hs, es]; exact List.nil_sublist _
    · rw [ha, ea] at h; cases h
    · rw [nostage] at h; cases h
    · rw [hf, fr]
      exact MCorr.init (hs.trans es) (ha.trans ea) nostage
  · have hh : k'.exec.commits.head? = k.exec.commits.head? := by rw [hc, hk]; rfl
    refine ⟨si, fun m hm => ?_, fun x hx => ?_, fun x hx h => ?_, fun x hx h => ?_,
      fun b h x hx hres => ?_, (by rw [hm, hp]; exact ln), (by rw [hm, hp]; exact pb)⟩
    · rw [hh]; rw [hf] at hm; exact jb m hm
    · rw [hh] at hx; rw [hs, hf]; exact od x hx
    · rw [hh] at hx; rw [ha] at h; rw [hf]; exact du x hx h
    · rw [hh] at hx; rw [hs, hf]; have e := run h; rw [e] at h; exact is x hx h
    · rw [hh] at hx
      have m := md b h x hx hres
      rw [hf]
      exact ⟨by rw [hs, ha]; exact m.phase, m.halted, m.wait, m.bound,
        fun h' => m.busy (by rw [← run h']; exact h')⟩

/-- Every compiled stage call keeps the stage record invariant. -/
theorem SCall.rinv {a b : SKernel × SHist} (c : SCall res a b) (inv : RInv res a.1 a.2) :
    RInv res b.1 b.2 := by
  cases c with
  | @commit k g block qc s hc =>
    obtain ⟨_, hs, ha, hr⟩ := commit_base hc
    refine inv.frame ?_ ?_ ?_ ?_ ?_ ?_ ?_
    · exact hs
    · exact ha
    · rw [commit_eq, Option.some.injEq] at hc
      subst hc
      cases hh : k.exec.halted.isSome
      · exact ⟨[{ block, qc }], by simp⟩
      · exact ⟨[], by simp⟩
    · exact Or.inl hr
    all_goals rfl
  | @step k g s op _ _ hs =>
    have si := inv.sinv.commitStep hs
    obtain ⟨rest, hc, hop, rfl⟩ := commitStep_issues hs
    obtain ⟨_, jb, od, du, is, md, ln, pb⟩ := inv
    have hx : k.exec.commits.head? = some op.job := by rw [hc]; rfl
    refine ⟨si, (fun m hm => ?_), (fun y hy => ?_), (fun y hy h => ?_), (fun y hy _ => ?_),
      (fun b h y hy hres => ?_), ln, pb⟩
    · rcases List.mem_append.mp hm with hm | hm
      · exact jb m hm
      · rw [List.mem_singleton] at hm
        subst hm
        exact hx
    · exact List.sublist_append_of_sublist_left (od y hy)
    · exact List.sublist_append_of_sublist_left (du y hy h)
    · have e : y = op.job := by
        have hy' : k.exec.commits.head? = some y := hy
        rw [hx] at hy'
        exact (Option.some.inj hy').symm
      subst e
      have hop' : Mark.issued (k.exec.stage.op op.job) = Mark.issued op := congrArg Mark.issued hop.symm
      show (need res op.job k.exec.stage ++ [Mark.issued (k.exec.stage.op op.job)]).Sublist
        (g.front ++ [Mark.issued op])
      rw [hop']
      exact (od _ hx).append (List.Sublist.refl _)
    · have m := md b h y hy hres
      obtain ⟨p1, p2, p3, p4, p5, _⟩ :=
        run_poll b h (replay b h g.front).phase (replay b h g.front).cursor
          (by rw [m.phase]; exact phaseOf_op _ _) m.halted m.wait m.bound
      have bound : (CommitApply.run b 0 h (replay b h g.front).phase (replay b h g.front).cursor
          pollAll).cursor.retryAt.all (· ≤ 2 ^ 64 - 1) = true := by rw [p5]; exact m.bound
      show MCorr (replay b h (g.front ++ [Mark.issued op])) _
      rw [replay_snoc]
      exact ⟨p1.trans m.phase, p3, p4, bound, fun _ => p2⟩
  | @quietDone k g o now d s r free hd spec =>
    obtain ⟨q, hs, ha, hr⟩ := spec
    refine inv.frame ?_ ?_ ?_ ?_ ?_ ?_ ?_
    · exact hs
    · exact ha
    · exact ⟨[], by rw [List.append_nil]; exact q.1⟩
    · show s.running = k.exec.running ∨ isStage s.running = false
      rcases hr with hr | hr | ⟨n, hr⟩
      · exact Or.inr (by rw [hr]; rfl)
      · exact Or.inl hr
      · exact Or.inr (by rw [hr]; exact free n)
    all_goals rfl
  | @preparedDone k g o now d s r x free hd spec =>
    have si := inv.sinv.done free hd
    obtain ⟨q, hrun, hx, _, hs, ha, hr, _⟩ := spec
    have hst : k.exec.stage = .fresh := inv.sinv.stage_eq (st := .fresh) hrun
    have hc : s.commits = k.exec.commits := q.1
    obtain ⟨_, jb, od, du, is, md, ln, pb⟩ := inv
    have busy : ∀ b h, h.qc.fields.value.result = res x.qc → (replay b h g.front).cursor.busy = true :=
      fun b h hres => (md b h x hx hres).busy (by rw [hrun]; rfl)
    refine ⟨si, (fun m hm => ?_), (fun y hy => ?_), (fun y hy h => ?_), (fun y hy h => ?_),
      (fun b h y hy hres => ?_), ln, pb⟩
    · show s.commits.head? = some m.job
      rw [hc]
      rcases List.mem_append.mp hm with hm | hm
      · exact jb m hm
      · rw [List.mem_singleton] at hm
        subst hm
        exact hx
    · have hy' : s.commits.head? = some y := hy
      rw [hc, hx] at hy'
      cases hy'
      have hi := is x hx (by rw [hrun]; rfl)
      rw [hst] at hi
      show (need res x s.stage).Sublist (g.front ++ [Mark.prepared x (res x.qc)])
      rw [hs]
      cases hap : k.exec.appended
      · exact hi.append_right _
      · exact List.sublist_append_of_sublist_left (du x hx hap)
    · have hy' : s.commits.head? = some y := hy
      rw [hc, hx] at hy'
      cases hy'
      have h' : s.appended = true := h
      rw [ha] at h'
      exact List.sublist_append_of_sublist_left (du x hx h')
    · have h' : isStage s.running = true := h
      rw [hr] at h'
      cases h'
    · have hy' : s.commits.head? = some y := hy
      rw [hc, hx] at hy'
      cases hy'
      have m := md b h x hx hres
      show MCorr (replay b h (g.front ++ [Mark.prepared x (res x.qc)])) s
      rw [replay_snoc]
      cases hap : k.exec.appended
      · have e : (replay b h g.front).phase = .fresh := by rw [m.phase, hst, hap] <;> rfl
        refine MCorr.fed (q := .prepared) (marks := [.checked h]) m ?_ ?_ (by rw [hr]; rfl)
        · show Fed (CommitApply.run b 0 h (replay b h g.front).phase (replay b h g.front).cursor
            (.done 0 (.prepared (some (res x.qc))))) _ _ _ _
          rw [e, ← hres]
          exact run_prepared_fresh b h _ (busy b h hres)
        · rw [hs, ha, hap] <;> rfl
      · have e : (replay b h g.front).phase = .reprepare := by rw [m.phase, hst, hap] <;> rfl
        refine MCorr.fed (q := .appended) (marks := [.checked h]) m ?_ ?_ (by rw [hr]; rfl)
        · show Fed (CommitApply.run b 0 h (replay b h g.front).phase (replay b h g.front).cursor
            (.done 0 (.prepared (some (res x.qc))))) _ _ _ _
          rw [e, ← hres]
          exact run_prepared_again b h _ (busy b h hres)
        · rw [hs, ha, hap] <;> rfl
  | @durableDone k g o now d s r x free hx hd spec =>
    have si := inv.sinv.done free hd
    obtain ⟨q, hrun, _, hs, ha, hr, _⟩ := spec
    have hst : k.exec.stage = .prepared := inv.sinv.stage_eq (st := .prepared) hrun
    have hap : k.exec.appended = false := inv.sinv.prepared hst
    have hc : s.commits = k.exec.commits := q.1
    obtain ⟨_, jb, od, du, is, md, ln, pb⟩ := inv
    have hi := is x hx (by rw [hrun]; rfl)
    rw [hst] at hi
    refine ⟨si, (fun m hm => ?_), (fun y hy => ?_), (fun y hy h => ?_), (fun y hy h => ?_),
      (fun b h y hy hres => ?_), ln, pb⟩
    · show s.commits.head? = some m.job
      rw [hc]
      rcases List.mem_append.mp hm with hm | hm
      · exact jb m hm
      · rw [List.mem_singleton] at hm
        subst hm
        exact hx
    · have hy' : s.commits.head? = some y := hy
      rw [hc, hx] at hy'
      cases hy'
      show (need res x s.stage).Sublist (g.front ++ [Mark.durable x])
      rw [hs]
      exact hi.append_right _
    · have hy' : s.commits.head? = some y := hy
      rw [hc, hx] at hy'
      cases hy'
      exact hi.append_right _
    · have h' : isStage s.running = true := h
      rw [hr] at h'
      cases h'
    · have hy' : s.commits.head? = some y := hy
      rw [hc, hx] at hy'
      cases hy'
      have m := md b h x hx hres
      show MCorr (replay b h (g.front ++ [Mark.durable x])) s
      rw [replay_snoc]
      have e : (replay b h g.front).phase = .prepared := by rw [m.phase, hst, hap] <;> rfl
      refine MCorr.fed (q := .appended) (marks := [.durable h]) m ?_ ?_ (by rw [hr]; rfl)
      · show Fed (CommitApply.run b 0 h (replay b h g.front).phase (replay b h g.front).cursor
          (.done 0 (.appended true none))) _ _ _ _
        rw [e]
        exact run_durable b h _ (m.busy (by rw [hrun]; rfl))
      · rw [hs, ha] <;> rfl
  | @retriedDone k g o now d s r x free hx hd spec =>
    have si := inv.sinv.done free hd
    obtain ⟨q, hrun, _, hs, ha, hr, _⟩ := spec
    have hst : k.exec.stage = .appended := inv.sinv.stage_eq (st := .appended) hrun
    have hap : k.exec.appended = true := inv.sinv.appended hst
    have hc : s.commits = k.exec.commits := q.1
    obtain ⟨_, jb, od, du, is, md, ln, pb⟩ := inv
    refine ⟨si, (fun m hm => ?_), (fun y hy => ?_), (fun y hy h => ?_), (fun y hy h => ?_),
      (fun b h y hy hres => ?_), ln, pb⟩
    · show s.commits.head? = some m.job
      rw [hc]
      rcases List.mem_append.mp hm with hm | hm
      · exact jb m hm
      · rw [List.mem_singleton] at hm
        subst hm
        exact hx
    · show (need res y s.stage).Sublist (g.front ++ [Mark.retried x])
      rw [hs]
      exact List.nil_sublist _
    · have hy' : s.commits.head? = some y := hy
      rw [hc, hx] at hy'
      cases hy'
      exact List.sublist_append_of_sublist_left (du x hx hap)
    · have h' : isStage s.running = true := h
      rw [hr] at h'
      cases h'
    · have hy' : s.commits.head? = some y := hy
      rw [hc, hx] at hy'
      cases hy'
      have m := md b h x hx hres
      show MCorr (replay b h (g.front ++ [Mark.retried x])) s
      rw [replay_snoc]
      have e : (replay b h g.front).phase = .appended := by rw [m.phase, hst, hap] <;> rfl
      refine MCorr.fed (q := .reprepare) (marks := []) m ?_ ?_ (by rw [hr]; rfl)
      · show Fed (CommitApply.run b 0 h (replay b h g.front).phase (replay b h g.front).cursor
          (.done 0 (.retry .publish none))) _ _ _ _
        rw [e]
        exact run_retried b h _ (m.busy (by rw [hrun]; rfl))
      · rw [hs, ha, hap] <;> rfl
  | @publish k g o now d s r x cfg free hd spec =>
    have si := inv.sinv.done free hd
    obtain ⟨p, hs, ha, hr, _⟩ := spec
    have hrun : k.exec.running = some .commit := p.running
    have hx : k.exec.commits.head? = some x := p.front
    have hst : k.exec.stage = .appended := inv.sinv.stage_eq (st := .appended) hrun
    obtain ⟨_, jb, od, du, is, md, ln, pb⟩ := inv
    refine ⟨si, (fun m hm => ?_), (fun y _ => ?_), (fun y _ h => ?_), (fun y _ h => ?_),
      (fun b h y _ _ => ?_), ?_, ?_⟩
    · have hm' : m ∈ ([] : List Mark) := hm
      cases hm'
    · show (need res y s.stage).Sublist []
      rw [hs]
      exact List.nil_sublist _
    · have h' : s.appended = true := h
      rw [ha] at h'
      cases h'
    · have h' : isStage s.running = true := h
      rw [hr] at h'
      cases h'
    · exact MCorr.init hs ha (by rw [hr]; rfl)
    · show (g.marks ++ [g.front]).length = (g.base.completed ++ [(x, cfg)]).length
      simp [ln]
    · intro p' ms hm
      have hm' : (p', ms) ∈ (g.base.completed ++ [(x, cfg)]).zip (g.marks ++ [g.front]) := hm
      rw [List.zip_append ln.symm] at hm'
      rcases List.mem_append.mp hm' with old | new
      · exact pb p' ms old
      · have e : [(x, cfg)].zip [g.front] = [((x, cfg), g.front)] := rfl
        rw [e, List.mem_singleton] at new
        obtain ⟨rfl, rfl⟩ := Prod.mk.inj new
        refine ⟨fun m hm => ?_, ?_, fun b h hres => ⟨?_, ?_⟩⟩
        · have := jb m hm
          rw [hx] at this
          exact (Option.some.inj this).symm
        · have hi := is x hx (by rw [hrun]; rfl)
          rw [hst] at hi
          exact hi
        · rw [(md b h x hx hres).phase, hst] <;> cases k.exec.appended <;> rfl
        · exact (md b h x hx hres).busy (by rw [hrun]; rfl)
  | @collect k g o k' free hc =>
    refine inv.frame ?_ ?_ ?_ ?_ ?_ ?_ ?_
    · rfl
    · rfl
    · obtain ⟨_, _, _, ⟨more, cm⟩, _⟩ := CompiledCollect.collect_moved hc
      exact ⟨more, cm⟩
    · exact collect_running hc free
    all_goals rfl
  | select lab hit =>
    refine inv.frame ?_ ?_ ?_ ?_ ?_ ?_ ?_
    · rfl
    · rfl
    · exact ⟨[], (List.append_nil _).symm⟩
    · exact Or.inl rfl
    all_goals rfl
  | other running halted events answers hr =>
    refine inv.frame ?_ ?_ ?_ ?_ ?_ ?_ ?_
    · rfl
    · rfl
    · exact ⟨[], (List.append_nil _).symm⟩
    · exact hr
    all_goals rfl

theorem SRun.rinv {a b : SKernel × SHist} (r : SRun res a b) (inv : RInv res a.1 a.2) :
    RInv res b.1 b.2 := by
  induction r with
  | refl => exact inv
  | step _ c ih => exact c.rinv ih

/-- The stage record invariant at every state reachable from `ExecSched::new`. -/
theorem SRun.reach {a : UInt64} {k : SKernel} {g : SHist} (r : SRun res (SKernel.start a, {}) (k, g)) :
    RInv res k g :=
  r.rinv (RInv.start a)

/-! ### Stage order (deliverable 1) -/

/-- Stage order of the front job. In every state reachable from
`ExecSched::new`: every mark of the front record names the front job `x`; the
record holds, in order, the issue and successful completion of every stage
before the current one; and when `running` holds a stage operation, it is the
operation of the current stage and its issue follows them. -/
theorem issue_order {a : UInt64} {k : SKernel} {g : SHist} (r : SRun res (SKernel.start a, {}) (k, g))
    {x : Commit} (hx : k.exec.commits.head? = some x) :
    (∀ m ∈ g.front, m.job = x) ∧ (need res x k.exec.stage).Sublist g.front ∧
      (isStage k.exec.running = true → k.exec.running = some k.exec.stage.running ∧
        (need res x k.exec.stage ++ [Mark.issued (k.exec.stage.op x)]).Sublist g.front) := by
  have inv := r.reach
  refine ⟨fun m hm => ?_, inv.order x hx, fun h => ⟨(inv.sinv.stage h).2, inv.issued x hx h⟩⟩
  have := inv.job m hm
  rw [hx] at this
  exact (Option.some.inj this).symm

/-- Every publication of a reachable state has its record: every mark names
the published job, and the record holds `Prepare` issued,
`Prepared(Ok(Some (res x.qc)))`, `Append` issued, durable `Appended` and
`Commit` issued, in this order. -/
theorem published_order {a : UInt64} {k : SKernel} {g : SHist} (r : SRun res (SKernel.start a, {}) (k, g))
    {x : Commit} {cfg : Nat} {ms : List Mark} (mem : ((x, cfg), ms) ∈ g.base.completed.zip g.marks) :
    (∀ m ∈ ms, m.job = x) ∧
      [Mark.issued (.prepare x), .prepared x (res x.qc), .issued (.append x), .durable x,
        .issued (.commit x)].Sublist ms :=
  ⟨(r.reach.published _ _ mem).job, (r.reach.published _ _ mem).order⟩

private theorem mem_zip_of_mem {α β : Type} {l₁ : List α} {l₂ : List β} (hl : l₂.length = l₁.length)
    {a : α} (ha : a ∈ l₁) : ∃ b, (a, b) ∈ l₁.zip l₂ := by
  obtain ⟨i, hi, rfl⟩ := List.getElem_of_mem ha
  have hz : i < (l₁.zip l₂).length := by simp [hl, hi]
  have := List.getElem_mem hz
  rw [List.getElem_zip] at this
  exact ⟨_, this⟩

/-- Every publication of a reachable state has a record. -/
theorem published_record {a : UInt64} {k : SKernel} {g : SHist} (r : SRun res (SKernel.start a, {}) (k, g))
    {p : Commit × Nat} (hp : p ∈ g.base.completed) : ∃ ms, (p, ms) ∈ g.base.completed.zip g.marks :=
  mem_zip_of_mem r.reach.length hp

/-- The scheduler prefix derived from the compiled stage calls: for any head
whose certificate result is `res x.qc`, the `CommitApply` replay of a
publication's record is a reachable trace in `Appended` with the publish
operation in flight. -/
theorem published_trace {a : UInt64} {k : SKernel} {g : SHist} (r : SRun res (SKernel.start a, {}) (k, g))
    {x : Commit} {cfg : Nat} {ms : List Mark} (mem : ((x, cfg), ms) ∈ g.base.completed.zip g.marks)
    (b : DriverPersistence.Backoff) (h : Head) (hres : h.qc.fields.value.result = res x.qc) :
    CommitApply.Trace b 0 h .appended (replay b h ms).cursor (replay b h ms).log ∧
      (replay b h ms).cursor.busy = true := by
  obtain ⟨ph, busy⟩ := (r.reach.published _ _ mem).model b h hres
  exact ⟨ph ▸ replay_trace b h ms, busy⟩

/-- Feeding the publication to the derived prefix applies the head, after a
checked preparation and a durable append (`CommitApply.onlyAfterDurable`). -/
theorem published_durable {a : UInt64} {k : SKernel} {g : SHist} (r : SRun res (SKernel.start a, {}) (k, g))
    {x : Commit} {cfg : Nat} {ms : List Mark} (mem : ((x, cfg), ms) ∈ g.base.completed.zip g.marks)
    (b : DriverPersistence.Backoff) (h : Head) (hres : h.qc.fields.value.result = res x.qc) :
    [CommitApply.Mark.checked h, .durable h, .applied (CommitApply.appliedEvent h cfg)].Sublist
      ((replay b h ms).log ++
        (CommitApply.run b 0 h .appended (replay b h ms).cursor (.done 0 (.published cfg))).edge.marks h) := by
  obtain ⟨t, busy⟩ := published_trace r mem b h hres
  have t' := t.step (.done 0 (.published cfg))
  have hp := run_published' b h _ cfg busy
  revert t' hp
  generalize CommitApply.run b 0 h .appended (replay b h ms).cursor (.done 0 (.published cfg)) = R
  obtain ⟨ph, e, cur, ev⟩ := R
  intro t' hp
  dsimp only at t' hp ⊢
  subst hp
  exact CommitApply.onlyAfterDurable t'

/-- Remark 1.4 of `reports/notice.md` at run level: in a reachable state,
`(Commit, Committed(Ok cfg))` publishes the front job; the branch with empty
`commits` is unreachable. -/
theorem reach_committedOk {a : UInt64} {k : SKernel} {g : SHist} (r : SRun res (SKernel.start a, {}) (k, g))
    (hrun : k.exec.running = some .commit) {o : Oracle} {now : UInt64} {cfg : Nat} {s : Sched}
    {ret : Option UInt64}
    (h : CompiledCommitStageProgram.done res o k.exec now (.committed (.ok cfg)) = some (s, ret)) :
    ∃ x, k.exec.commits.head? = some x ∧
      CompiledExecQueue.Published (base k.exec) (.committed (.ok cfg)) (base s) ret x cfg ∧
      s.stage = .fresh ∧ s.appended = false :=
  committedOk_publishes r.reach.sinv hrun h

/-- The nearest refinement of `CommitApply.run` by the compiled stage calls.
At every reachable state with front job `x` and every head `h` whose
certificate result is `res x.qc`, the replay of the front record (each issued
operation fed as `pollAll`, each successful completion at time `0`, previous
height `0`) is a reachable `CommitApply` trace in phase
`phaseOf stage appended`, not halted, not waiting, with a representable retry
time, and busy whenever a stage operation is in flight. Not refined: quiet
completions (Prepare retries, non-durable appends, mismatched answers), halting
completions, retry times and backoff counters, and the queue tail. -/
theorem front_refines {a : UInt64} {k : SKernel} {g : SHist} (r : SRun res (SKernel.start a, {}) (k, g))
    {x : Commit} (hx : k.exec.commits.head? = some x) (b : DriverPersistence.Backoff) (h : Head)
    (hres : h.qc.fields.value.result = res x.qc) :
    CommitApply.Trace b 0 h (phaseOf k.exec.stage k.exec.appended) (replay b h g.front).cursor
        (replay b h g.front).log ∧ MCorr (replay b h g.front) k.exec := by
  have m := r.reach.model b h x hx hres
  exact ⟨m.phase ▸ replay_trace b h g.front, m⟩

/-- Every normal return of the compiled `done` from a state with the stage
invariant is an `SCall` (under `StageFree`). -/
theorem done_scall {k : SKernel} (g : SHist) {o : Oracle} {now : UInt64} {d : Done} {s : Sched}
    {r : Option UInt64} (inv : SInv k.exec) (free : StageFree o)
    (h : CompiledCommitStageProgram.done res o k.exec now d = some (s, r)) :
    ∃ g', SCall res (k, g) (⟨s, k.localQueue⟩, g') := by
  obtain ⟨e, spec⟩ := done_effect h
  cases e with
  | none => exact ⟨_, .quietDone free h spec⟩
  | prepared x => exact ⟨_, .preparedDone free h spec⟩
  | durable =>
    cases hc : k.exec.commits with
    | nil => exact absurd hc (inv.stage (by rw [spec.2.1]; rfl)).1
    | cons x rest => exact ⟨_, .durableDone free (by rw [hc]; rfl) h spec⟩
  | retried =>
    cases hc : k.exec.commits with
    | nil => exact absurd hc (inv.stage (by rw [spec.2.1]; rfl)).1
    | cons x rest => exact ⟨_, .retriedDone free (by rw [hc]; rfl) h spec⟩
  | published x cfg => exact ⟨_, .publish free h spec⟩

/-! ### `FeedbackAgreement.Inputs` with the derived prefix -/

section Inputs

open CertifiedApply (head)
open CompiledExecQueue (appliedOf)

variable {c : Committee} {H : History c} {d : VotePoolAgreement.Domain}

/-- Provenance of a published job for the derived prefix: the old `Prov`
(hypothesis per job) and agreement of the opaque `res` of the compiled stage
program with the result field of the available certificate. -/
structure StageProv (res : Qc → Nat) (H : History c) (d : VotePoolAgreement.Domain) (x : Commit)
    extends NativeNoticeOrigin.Prov H d x where
  result : (head available.item).qc.fields.value.result = res x.qc

/-- The `FeedbackAgreement.Step` of a publication whose scheduler prefix is
the `CommitApply` replay of its compiled stage record `ms` (not the synthetic
`publishReady`). -/
def StageProv.stepFrom {x : Commit} (p : StageProv res H d x) (b : DriverPersistence.Backoff)
    {ms : List Mark} (pub : Pub res x ms) (cfg : Nat) : FeedbackAgreement.Step H d where
  formation := p.formation
  site := p.site
  available := p.available
  backoff := b
  previous := 0
  phase := .appended
  cursor := (replay b (head p.available.item) ms).cursor
  log := (replay b (head p.available.item) ms).log
  prior := (pub.model b _ p.result).1 ▸ replay_trace b _ ms
  input := .done 0 (.published cfg)

theorem StageProv.stepFrom_event {x : Commit} (p : StageProv res H d x) (b : DriverPersistence.Backoff)
    {ms : List Mark} (pub : Pub res x ms) (cfg : Nat) :
    (p.stepFrom b pub cfg).result.event = some (CommitApply.appliedEvent (head p.available.item) cfg) :=
  (run_published b _ _ cfg (pub.model b _ p.result).2).2

/-- The steps of a compiled stage run: one per publication, each with the
scheduler prefix replayed from its compiled stage record. -/
def stepsStaged (g : SHist) (prov : ∀ p ∈ g.base.completed, StageProv res H d p.1)
    (pub : ∀ p ms, (p, ms) ∈ g.base.completed.zip g.marks → Pub res p.1 ms)
    (b : DriverPersistence.Backoff) : List (FeedbackAgreement.Step H d) :=
  (g.base.completed.zip g.marks).attach.map fun q =>
    (prov q.1.1 (List.of_mem_zip q.2).1).stepFrom b (pub q.1.1 q.1.2 q.2) q.1.1.2

theorem stepsStaged_cover {g : SHist} (prov : ∀ p ∈ g.base.completed, StageProv res H d p.1)
    (pub : ∀ p ms, (p, ms) ∈ g.base.completed.zip g.marks → Pub res p.1 ms)
    (b : DriverPersistence.Backoff) (ln : g.marks.length = g.base.completed.length) :
    ∀ p ∈ g.base.completed, ∃ w ∈ stepsStaged g prov pub b, ∃ e,
      CompiledCollect.enc (appliedOf p.1 p.2) = .worker e ∧ w.result.event = some e := by
  intro p hp
  obtain ⟨ms, mem⟩ := mem_zip_of_mem ln hp
  exact ⟨(prov p (List.of_mem_zip mem).1).stepFrom b (pub p ms mem) p.2,
    List.mem_map.mpr ⟨⟨(p, ms), mem⟩, List.mem_attach _ _, rfl⟩, _,
    (prov p (List.of_mem_zip mem).1).toProv.enc p.2, StageProv.stepFrom_event _ _ _ _⟩

private theorem enc_isApplied {y : Ev} {e : CommitApply.Event} (h : CompiledCollect.enc y = .worker e)
    (applied : ∃ hgt hash hdr cfg, e = .blockApplied hgt hash hdr cfg) :
    CompiledExecQueue.Event.isApplied y = true := by
  obtain ⟨hgt, hash, hdr, cfg, rfl⟩ := applied
  cases y <;> simp_all [CompiledCollect.enc, CompiledExecQueue.Event.isApplied]

/-- `FeedbackAgreement.Inputs` for any steps that cover every publication of
the old record (generalises `NativeNoticeOrigin.inputs`). -/
theorem inputsOf {k : Kernel} {g : Hist} (inv : Inv k g) (ws : List (FeedbackAgreement.Step H d))
    (cover : ∀ p ∈ g.completed, ∃ w ∈ ws, ∃ e,
      CompiledCollect.enc (appliedOf p.1 p.2) = .worker e ∧ w.result.event = some e)
    (q : DriverFeedback.Queue) (turns : List DriverFeedback.Turn)
    (sources : ∀ e : CommitApply.Event,
      (DriverFeedback.Item.worker e ∈ q.pending ∨ ∃ t ∈ turns, DriverFeedback.Item.worker e ∈ t.incoming) →
      (∃ hgt hash hdr cfg, e = .blockApplied hgt hash hdr cfg) →
      DriverFeedback.Item.worker e ∈ g.appended.map CompiledCollect.enc) :
    FeedbackAgreement.Inputs ws q turns := by
  intro hash header cfg e src
  obtain ⟨y, hy, ey⟩ := List.mem_map.mp (sources _ src ⟨_, _, _, _, rfl⟩)
  have notice := enc_isApplied ey ⟨_, _, _, _, rfl⟩
  have ya : y ∈ CompiledExecQueue.applied g.appended := List.mem_filter.mpr ⟨hy, notice⟩
  obtain ⟨j, hj, hjy⟩ := List.getElem_of_mem ya
  obtain ⟨x, cfg', hc, _, rfl⟩ := NativeNoticeOrigin.streamAt inv (List.getElem?_eq_some_iff.mpr ⟨hj, hjy⟩)
  obtain ⟨w, hw, e', he, hev⟩ := cover _ (List.mem_of_getElem? hc)
  refine ⟨w, hw, ?_⟩
  rw [hev]
  rw [ey] at he
  exact congrArg some (DriverFeedback.Item.worker.inj he).symm

/-- `inputsOf` with `local` as the observed queue (generalises
`NativeNoticeOrigin.inputsLocal`). -/
theorem inputsLocalOf {k : Kernel} {g : Hist} (inv : Inv k g) (ws : List (FeedbackAgreement.Step H d))
    (cover : ∀ p ∈ g.completed, ∃ w ∈ ws, ∃ e,
      CompiledCollect.enc (appliedOf p.1 p.2) = .worker e ∧ w.result.event = some e)
    (halted : Bool) (turns : List DriverFeedback.Turn)
    (later : ∀ t ∈ turns, ∀ i ∈ t.incoming, CompiledCollect.isNotice i = true →
      i ∈ g.appended.map CompiledCollect.enc) :
    FeedbackAgreement.Inputs ws ⟨halted, k.localQueue.map CompiledCollect.enc⟩ turns := by
  refine inputsOf inv ws cover _ turns fun e src ba => ?_
  obtain ⟨hgt, hash, hdr, cfg, rfl⟩ := ba
  rcases src with here | ⟨t, ht, hi⟩
  · obtain ⟨y, hy, ey⟩ := List.mem_map.mp here
    have notice := enc_isApplied ey ⟨_, _, _, _, rfl⟩
    have ya : y ∈ CompiledExecQueue.applied k.localQueue := List.mem_filter.mpr ⟨hy, notice⟩
    rw [inv.queued] at ya
    have yb : y ∈ CompiledExecQueue.applied g.appended := List.mem_of_mem_drop ya
    exact List.mem_map.mpr ⟨y, (List.mem_filter.mp yb).1, ey⟩
  · exact later t ht _ hi rfl

/-- `FeedbackAgreement.Inputs` from a compiled stage run, with every step's
scheduler prefix derived from the compiled stage calls (`stepsStaged`). -/
theorem inputsStaged {a : UInt64} {k : SKernel} {g : SHist} (r : SRun res (SKernel.start a, {}) (k, g))
    (prov : ∀ p ∈ g.base.completed, StageProv res H d p.1) (b : DriverPersistence.Backoff)
    (q : DriverFeedback.Queue) (turns : List DriverFeedback.Turn)
    (sources : ∀ e : CommitApply.Event,
      (DriverFeedback.Item.worker e ∈ q.pending ∨ ∃ t ∈ turns, DriverFeedback.Item.worker e ∈ t.incoming) →
      (∃ hgt hash hdr cfg, e = .blockApplied hgt hash hdr cfg) →
      DriverFeedback.Item.worker e ∈ g.base.appended.map CompiledCollect.enc) :
    FeedbackAgreement.Inputs (stepsStaged g prov r.reach.published b) q turns :=
  inputsOf r.inv _ (stepsStaged_cover prov _ b r.reach.length) q turns sources

/-- `inputsStaged` with `local` as the observed queue. -/
theorem inputsLocalStaged {a : UInt64} {k : SKernel} {g : SHist}
    (r : SRun res (SKernel.start a, {}) (k, g))
    (prov : ∀ p ∈ g.base.completed, StageProv res H d p.1) (b : DriverPersistence.Backoff)
    (halted : Bool) (turns : List DriverFeedback.Turn)
    (later : ∀ t ∈ turns, ∀ i ∈ t.incoming, CompiledCollect.isNotice i = true →
      i ∈ g.base.appended.map CompiledCollect.enc) :
    FeedbackAgreement.Inputs (stepsStaged g prov r.reach.published b)
      ⟨halted, k.localQueue.map CompiledCollect.enc⟩ turns :=
  inputsLocalOf r.inv _ (stepsStaged_cover prov _ b r.reach.length) halted turns later

end Inputs

/-! ### A concrete stage provenance -/

namespace Example

open CertifiedApply (head)

/-- A `res` that agrees with the certificate of `WitnessBase.avail0`. -/
noncomputable def certResult : Qc → Nat := fun _ => (head WitnessBase.avail0.item).qc.fields.value.result

noncomputable def prov :
    StageProv certResult WitnessBase.history WitnessBase.domain NativeNoticeOrigin.Example.job :=
  ⟨NativeNoticeOrigin.Example.prov, rfl⟩

end Example

end Sumeragi.NativeNoticeStages
