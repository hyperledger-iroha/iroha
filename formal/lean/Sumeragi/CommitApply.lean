import Sumeragi.VotePool
import Sumeragi.DriverPersistence

/-! O3 execution scheduler for a queued CommitBlock. A session follows its
original FIFO head through result checking, durable append and publication.
Header, body, applied configuration and refusal owners are opaque identities.
The worker must answer the operation it received. Rust tags its answers by
operation kind; it does not attach a per-operation nonce. -/
namespace Sumeragi.CommitApply

structure Head where
  height : UInt64
  header : Nat
  body : Nat
  qc : VotePool.QC
  deriving DecidableEq, Repr

inductive Op where | prepare | append | publish
  deriving DecidableEq, Repr

inductive Phase where | fresh | prepared | appended | reprepare | applied (config : Nat)
  deriving DecidableEq, Repr

def Phase.op : Phase → Option Op
  | .fresh | .reprepare => some .prepare
  | .prepared => some .append
  | .appended => some .publish
  | .applied _ => none

inductive Event where
  | blockApplied (height : UInt64) (blockHash header config : Nat)
  | diverged (height : UInt64) (blockHash localResult : Nat)
  | recovery (height : UInt64)
  deriving DecidableEq, Repr

def appliedEvent (h : Head) (config : Nat) : Event :=
  .blockApplied h.height h.qc.fields.value.blockHash h.header config

structure Refusal where
  owner : Nat
  release : Option Nat
  deriving DecidableEq, Repr

inductive Reply where
  | prepared (localResult : Option Nat)
  | appended (durable : Bool) (refusal : Option Refusal)
  | published (config : Nat)
  | retry (kind : Op) (refusal : Option Refusal)
  | recoveryRequired (kind : Op)
  | recoveryRefusal (owner : Nat)
  | unrelated
  deriving DecidableEq, Repr

structure Cursor where
  tail : List Head := []
  busy : Bool := false
  halted : Option Event := none
  recoveryOwner : Option Nat := none
  prepareRefusal : Option Refusal := none
  appendRefusal : Option Refusal := none
  failures : Nat := 0
  retryAt : Option Nat := none
  waitFor : Option Nat := none
  deriving DecidableEq, Repr

def liveQueue (h : Head) (p : Phase) (c : Cursor) :=
  match p with | .applied _ => c.tail | _ => h :: c.tail

def commit (halted : Bool) (queue : List Head) (h : Head) :=
  if halted then queue else queue ++ [h]

theorem commitEmpty (h : Head) : commit false [] h = [h] := rfl

theorem commitFIFO (queue : List Head) (h : Head) : commit false queue h = queue ++ [h] := rfl

def enqueue (c : Cursor) (h : Head) :=
  {c with tail := commit c.halted.isSome c.tail h}

def ready (c : Cursor) (now : UInt64) (released : Nat → Bool) :=
  match c.waitFor with
  | some owner => released owner
  | none => c.retryAt.all (· ≤ now.toNat)

-- A prepared or retrying head excludes discards as well as other jobs.
-- A fresh head first yields to the discard queue. Its service is represented
-- by the discardPending input on subsequent polls.
def start (h : Head) (p : Phase) (c : Cursor) (now : UInt64)
    (released : Nat → Bool) (discardPending : Bool) : Cursor × Option (Op × Head) :=
  if c.halted.isSome || c.busy then (c,none) else
  let exclusive := p != .fresh || c.retryAt.isSome
  if (if exclusive then ready c now released else !discardPending) then
    match p.op with
    | some op => ({c with busy := true, waitFor := none}, some (op,h))
    | none => (c,none)
  else (c,none)

inductive Edge : Phase → Phase → Type where
  | stay : Edge p p
  | verified : Edge .fresh .prepared
  | durable : Edge .prepared .appended
  | retryPublish : Edge .appended .reprepare
  | verifiedAgain : Edge .reprepare .appended
  | published (config : Nat) : Edge .appended (.applied config)

structure Result (p : Phase) where
  phase : Phase
  edge : Edge p phase
  cursor : Cursor
  event : Option Event := none

private def stay (p : Phase) (c : Cursor) : Result p := ⟨p,.stay,c,none⟩

private def refuse (b : DriverPersistence.Backoff) (now : UInt64) (op : Op)
    (r : Option Refusal) (c : Cursor) : Cursor :=
  let count := min (2^32-1) (c.failures+1)
  let atTime := min (2^64-1) (now.toNat + DriverPersistence.delay b count)
  {c with
    busy := false, failures := count, retryAt := some atTime
    waitFor := r.bind Refusal.release
    prepareRefusal := if op == .append then c.prepareRefusal else r
    appendRefusal := if op == .append then r else c.appendRefusal}

private def terminal (p : Phase) (c : Cursor) (e : Event) (owner : Option Nat) : Result p :=
  ⟨p,.stay,{c with
    busy := false, halted := some e, recoveryOwner := owner
    waitFor := none, retryAt := none},some e⟩

private def diverge (p : Phase) (h : Head) (c : Cursor) (localResult : Option Nat) : Result p :=
  let e := Event.diverged h.height h.qc.fields.value.blockHash (localResult.getD 0)
  ⟨p,.stay,{c with busy := false, halted := some e, waitFor := none},some e⟩

private def matched (c : Cursor) (alreadyAppended : Bool) :=
  {c with
    busy := false, waitFor := none, retryAt := none, prepareRefusal := none
    failures := if alreadyAppended then c.failures else 0}

/-- Terminal original refusals precede both identity checks. An unrequested
normal completion is ignored. A mismatched normal completion restores the
original in-flight operation. Other operation families are projected out, and so
is the work query a successful publication schedules (`work_query`, the load
attestation's work predicate, read later as its own `PendingWork` operation): it
writes only `work_query`, which this cursor does not read. -/
def complete (b : DriverPersistence.Backoff) (previous : UInt64) (h : Head) (p : Phase)
    (c : Cursor) (now : UInt64) (answer : Reply) : Result p :=
  match answer with
  | .recoveryRefusal owner =>
    let height := if c.busy || (match p with | .applied _ => true | _ => false) then h.height else previous
    terminal p c (.recovery height) (some owner)
  | other =>
    if !c.busy then stay p c else
    match p,other with
    | .fresh,.prepared localResult =>
      if localResult = some h.qc.fields.value.result then ⟨_,.verified,matched c false,none⟩
      else diverge _ h c localResult
    | .reprepare,.prepared localResult =>
      if localResult = some h.qc.fields.value.result then ⟨_,.verifiedAgain,matched c true,none⟩
      else diverge _ h c localResult
    | .prepared,.appended true _ =>
      ⟨_,.durable,{c with
        busy := false, appendRefusal := none, failures := 0
        retryAt := none, waitFor := none},none⟩
    | .prepared,.appended false r => stay _ (refuse b now .append r c)
    | .appended,.published config =>
      ⟨_,.published config,{c with
        busy := false, failures := 0, retryAt := none, waitFor := none
        prepareRefusal := none},some (appliedEvent h config)⟩
    | .appended,.retry .publish r => ⟨_,.retryPublish,refuse b now .publish r c,none⟩
    | .fresh,.retry .prepare r => stay _ (refuse b now .prepare r c)
    | .reprepare,.retry .prepare r => stay _ (refuse b now .prepare r c)
    | p,.recoveryRequired op =>
      if p.op == some op && op != .append then terminal p c (.recovery h.height) none else stay p c
    | p,_ => stay p c

inductive Input where
  | enqueue (head : Head)
  | poll (now : UInt64) (released : Nat → Bool) (discardPending : Bool)
  | done (now : UInt64) (answer : Reply)

def run (b : DriverPersistence.Backoff) (previous : UInt64) (h : Head)
    (p : Phase) (c : Cursor) : Input → Result p
  | .enqueue other => stay p (enqueue c other)
  | .poll now release discards => stay p (start h p c now release discards).1
  | .done now answer => complete b previous h p c now answer

/-- The checked local commitment and the acknowledged durable append are
internal observations. The last marker carries the actual BlockApplied fields. -/
inductive Mark where
  | checked (h : Head)
  | durable (h : Head)
  | applied (e : Event)
  deriving DecidableEq, Repr

def Edge.marks (h : Head) : Edge p q → List Mark
  | .stay | .retryPublish => []
  | .verified | .verifiedAgain => [.checked h]
  | .durable => [.durable h]
  | .published cfg => [.applied (appliedEvent h cfg)]

private def required (h : Head) : Phase → List Mark
  | .fresh => []
  | .prepared => [.checked h]
  | .appended | .reprepare => [.checked h,.durable h]
  | .applied cfg => [.checked h,.durable h,.applied (appliedEvent h cfg)]

private theorem orderedStep (h : Head) {p q log} (e : Edge p q)
    (prev : (required h p).Sublist log) :
    (required h q).Sublist (log ++ e.marks h) := by
  cases e with
  | stay => simpa [Edge.marks] using prev
  | retryPublish => simpa [required,Edge.marks] using prev
  | verifiedAgain => exact List.sublist_append_of_sublist_left prev
  | verified => exact prev.append_right _
  | durable => exact prev.append_right _
  | published => exact prev.append_right _

inductive Trace (b : DriverPersistence.Backoff) (previous : UInt64) (h : Head) :
    (p : Phase) → Cursor → List Mark → Prop where
  | initial (tail) : Trace b previous h .fresh {tail} []
  | step : Trace b previous h p c log → (i : Input) →
    Trace b previous h (run b previous h p c i).phase (run b previous h p c i).cursor
      (log ++ (run b previous h p c i).edge.marks h)

private theorem Trace.order {b previous h p c log} (t : Trace b previous h p c log) :
    (required h p).Sublist log := by
  induction t with
  | initial => exact List.Sublist.refl _
  | step _ _ ih => exact orderedStep _ _ ih

/-- Every completed head has a checked local result before durable append,
then publishes that head's header/hash and the configuration returned by the
worker. All occurrences are ordered, including when publication had to retry. -/
theorem onlyAfterDurable {b previous h cfg c log} (t : Trace b previous h (.applied cfg) c log) :
    [Mark.checked h,.durable h,.applied (appliedEvent h cfg)].Sublist log :=
  t.order

/-- Successive service of matching Prepare, durable Append and Publish answers
applies exactly the initial head, retaining the original queue suffix. -/
private theorem preparedClean (b previous h now) (tail : List Head) :
    complete b previous h .fresh {tail,busy := true} now (.prepared (some h.qc.fields.value.result)) =
      ⟨.prepared,.verified,{tail},none⟩ := by
  simp [complete,matched]

theorem oneHeadProgress (b : DriverPersistence.Backoff) (previous : UInt64) (h : Head)
    (tail : List Head) (cfg : Nat) :
    let c : Cursor := {tail}
    let c1 := (start h .fresh c 0 (fun _ => false) false).1
    let p := complete b previous h .fresh c1 0 (.prepared (some h.qc.fields.value.result))
    let c2 := (start h p.phase p.cursor 0 (fun _ => false) true).1
    let a := complete b previous h p.phase c2 0 (.appended true none)
    let c3 := (start h a.phase a.cursor 0 (fun _ => false) true).1
    let done := complete b previous h a.phase c3 0 (.published cfg)
    done.phase = .applied cfg ∧ done.event = some (appliedEvent h cfg) ∧
      liveQueue h done.phase done.cursor = tail := by
  let finish (p : Result .fresh) :=
    let c2 := (start h p.phase p.cursor 0 (fun _ => false) true).1
    let a := complete b previous h p.phase c2 0 (.appended true none)
    let c3 := (start h a.phase a.cursor 0 (fun _ => false) true).1
    let done := complete b previous h a.phase c3 0 (.published cfg)
    done.phase = .applied cfg ∧ done.event = some (appliedEvent h cfg) ∧ liveQueue h done.phase done.cursor = tail
  change finish (complete b previous h .fresh {tail,busy := true} 0 (.prepared (some h.qc.fields.value.result)))
  rw [preparedClean]
  exact ⟨rfl,rfl,rfl⟩

theorem preparedWorkerTrace (b : DriverPersistence.Backoff) (previous : UInt64) (h : Head)
    (tail : List Head) (reply : Reply) (checked : reply = .prepared (some h.qc.fields.value.result)) :
    Trace b previous h .prepared {tail} [.checked h] := by
  let t0 := Trace.initial (b := b) (previous := previous) (h := h) tail
  let t1 := t0.step (.poll 0 (fun _ => false) false)
  have t2 := t1.step (.done 0 reply)
  rw [checked] at t2
  let receipt := complete b previous h .fresh {tail,busy := true} 0
    (.prepared (some h.qc.fields.value.result))
  have raw : Trace b previous h receipt.phase receipt.cursor (receipt.edge.marks h) := t2
  have eq : receipt = ⟨.prepared,.verified,{tail},none⟩ := preparedClean ..
  exact (congrArg (fun r : Result .fresh => Trace b previous h r.phase r.cursor (r.edge.marks h)) eq).mp raw

/-- A concrete execution of the public trace starting with this head and
arbitrary queued successors. The two polls after preparation may see discards. -/
theorem successfulTrace (b : DriverPersistence.Backoff) (previous : UInt64) (h : Head)
    (tail : List Head) (cfg : Nat) : Trace b previous h (.applied cfg) {tail}
      [.checked h,.durable h,.applied (appliedEvent h cfg)] := by
  have p2 := preparedWorkerTrace b previous h tail _ rfl
  exact (((p2.step (.poll 0 (fun _ => false) true)).step (.done 0 (.appended true none))).step
    (.poll 0 (fun _ => false) true)) |>.step (.done 0 (.published cfg))

theorem wrongReplyKeepsFlight (b previous h now) (c : Cursor) (busy : c.busy = true) (cfg : Nat) :
    (complete b previous h .prepared c now (.published cfg)).cursor = c ∧
    (complete b previous h .prepared c now (.published cfg)).event = none := by simp [complete,busy,stay]

theorem noDoublePublish (b previous h now cfg cfg') (c : Cursor) (idle : c.busy = false) :
    (complete b previous h (.applied cfg) c now (.published cfg')).event = none := by
  simp [complete,idle,stay]

theorem retainedWait (c : Cursor) (now : UInt64) (release : Nat → Bool) (id : Nat)
    (bound : c.waitFor = some id) : ready c now release = release id := by simp [ready,bound]

private theorem completeApplied {b previous h p c now answer height bh header cfg}
    (obs : (complete b previous h p c now answer).event = some (.blockApplied height bh header cfg)) :
    (complete b previous h p c now answer).phase = .applied cfg ∧
      height = h.height ∧ bh = h.qc.fields.value.blockHash ∧ header = h.header := by
  cases p <;> cases answer <;> cases busy : c.busy <;>
    simp [complete,busy,stay,terminal,diverge,appliedEvent] at obs ⊢
  all_goals repeat first | split at obs | contradiction | cases obs
  all_goals grind

/-- An externally observed BlockApplied comes from this original head and the
corresponding successful publish. The projected trace identifies the earlier
matching preparation and durable append by their complete head identity. -/
theorem observedApplied {b previous h p c log i height bh header cfg}
    (prior : Trace b previous h p c log)
    (obs : (run b previous h p c i).event = some (.blockApplied height bh header cfg)) :
    let r := run b previous h p c i
    r.phase = .applied cfg ∧ height = h.height ∧ bh = h.qc.fields.value.blockHash ∧ header = h.header ∧
    [Mark.checked h,.durable h,.applied (appliedEvent h cfg)].Sublist (log ++ r.edge.marks h) := by
  cases i with
  | enqueue _ => contradiction
  | poll _ _ _ => contradiction
  | done now answer =>
    obtain ⟨applied,height,hash,header⟩ := completeApplied obs
    have t := prior.step (.done now answer)
    refine ⟨applied,height,hash,header,onlyAfterDurable (b := b) (previous := previous)
      (c := (complete b previous h p c now answer).cursor) ?_⟩
    rw [← applied]
    exact t

theorem reprepareSkipsAppend (h : Head) (b previous now) (c : Cursor) (busy : c.busy = true) :
    (complete b previous h .reprepare c now (.prepared (some h.qc.fields.value.result))).phase.op =
      some .publish := by simp [complete,busy,Phase.op]

theorem publishRefused (b previous h now) (c : Cursor) (busy : c.busy = true) (r : Option Refusal) :
    let failed := complete b previous h .appended c now (.retry .publish r)
    failed.phase = .reprepare ∧ failed.cursor.waitFor = r.bind Refusal.release ∧
      failed.cursor.prepareRefusal = r ∧ liveQueue h failed.phase failed.cursor = h :: c.tail ∧
      failed.event = none := by simp [complete,busy,refuse,liveQueue]

theorem divergentPreparation (b previous h now) (c : Cursor) (busy : c.busy = true)
    (localResult : Option Nat) (mismatch : localResult ≠ some h.qc.fields.value.result) :
    let failed := complete b previous h .fresh c now (.prepared localResult)
    let e := Event.diverged h.height h.qc.fields.value.blockHash (localResult.getD 0)
    failed.event = some e ∧ failed.cursor.halted = some e ∧
      (start h failed.phase failed.cursor now (fun _ => true) false).2 = none := by
  simp [complete,busy,mismatch,diverge,start]

theorem terminalBeforeFlight (b previous h now) (c : Cursor) (idle : c.busy = false) (owner : Nat) :
    let stopped := complete b previous h .fresh c now (.recoveryRefusal owner)
    stopped.event = some (.recovery previous) ∧ stopped.cursor.recoveryOwner = some owner ∧
    (start h stopped.phase stopped.cursor now (fun _ => true) false).2 = none := by
  simp [complete,idle,terminal,start]

private def Op.rust : Op → String
  | .prepare => "Prepare" | .append => "Append" | .publish => "Commit"

private def dispatchRust (p : Phase) :=
  let name := (p.op.map Op.rust).getD ""
  "(Running::" ++ name ++ ", ExecOp::" ++ name ++ "(commit))"

-- Token renderings cover the complete three commit completion arms. The
-- typed stage selector also controls both variants of each dispatch pair.
def rustRules : List (String × String) := [
  ("applyEnqueue", "pub fn commit(&mut self, block: AvailableBody, qc: Qc) {
    if self.halted.is_some() {
    return;
    }
    super::audit::commit_queued(&qc);
    self.commits.push_back(Arc::new(Commit { block, qc }));
    }"),
  ("applyNext", "if self.halted.is_some() || self.running.is_some() {
    return None;
    }
    let committing = self.halted.is_none()
    && !self.commits.is_empty()
    && (self.stage != Stage::Fresh || self.retry_at.is_some());
    if committing {
    let due = self.commit_retry_ready(now);
    return if due { self.commit_step() } else { None };
    }
    if let Some((height, keep)) = self.discards.pop_front() {
    self.running = Some(Running::Discard);
    return Some(ExecOp::Discard { height, keep });
    }
    if self.halted.is_none() && !self.commits.is_empty() {
    return self.commit_step();
    }"),
  ("applyStep", "fn commit_step(&mut self) -> Option<ExecOp> {
    let commit = self.commits.front().cloned()?;
    let (running, op) = match self.stage {
    Stage::Fresh => {
    let bh = commit.qc.block_hash;
    if self
    .deferred_execution
    .as_ref()
    .is_some_and(|job| job.block_hash == bh)
    {
    let job = self
    .deferred_execution
    .take()
    .expect(\"matched committed job\");
    self.execution_retry.reset();
    self.merged.push(job);
    }
    for list in [&mut self.jobs, &mut self.parked] {
    let (same, rest): (Vec<Job>, Vec<Job>) =
    list.drain(..).partition(|job| job.block_hash == bh);
    *list = rest;
    self.merged.extend(same);
    }
    " ++ dispatchRust .fresh ++ "
    }
    Stage::Prepared => " ++ dispatchRust .prepared ++ ",
    Stage::Appended => " ++ dispatchRust .appended ++ ",
    };
    self.running = Some(running);
    Some(op)
    }"),
  ("applyRetryReady", "fn commit_retry_ready(&mut self, now: Millis) -> bool {
    let Some(wait) = self.commit_wait.as_ref() else {
    return self.retry_at.is_none_or(|at| at <= now);
    };
    let head = self
    .commits
    .front()
    .expect(\"the refused committed head is retained\");
    assert_eq!(
    (wait.height, wait.block_hash),
    (head.block.header().height, head.qc.block_hash)
    );
    debug_assert!(matches!(
    (wait.phase, self.stage),
    (
    CommitWaitPhase::Prepare | CommitWaitPhase::Commit,
    Stage::Fresh
    ) | (CommitWaitPhase::Append, Stage::Prepared)
    ));
    if cfg!(all(test, sumeragi_core_mutation = \"HC74\")) {
    return self.retry_at.is_none_or(|at| at <= now);
    }
    let mut context = Context::from_waker(&self.release_waker);
    if self
    .commit_registration
    .poll_wait(&wait.release, &mut context)
    .is_pending()
    {
    return false;
    }
    self.clear_commit_wait();
    true
    }"),
  ("applyPrepare", "(Running::Prepare, ExecDone::Prepared(result)) => {
    let commit = self.commits.front().cloned()?;
    match result {
    Ok(Some(local)) if local == commit.qc.result => {
    self.clear_commit_wait();
    self.preparation_refusal = None;
    if !self.appended {
    self.failures = 0;
    }
    self.retry_at = None;
    self.stage = if self.appended {
    Stage::Appended
    } else {
    Stage::Prepared
    };
    for job in std::mem::take(&mut self.merged) {
    self.answer(&job, ExecOutcome::Cancelled);
    }
    }
    Ok(local) => {
    self.clear_commit_wait();
    self.halted = Some(HaltReason::ApplyDiverged {
    height: commit.block.header().height,
    });
    for job in std::mem::take(&mut self.merged) {
    self.answer(&job, ExecOutcome::Cancelled);
    }
    self.events.push(Event::ApplyDiverged {
    height: commit.block.header().height,
    block_hash: commit.qc.block_hash,
    local_result: local.unwrap_or(Hash32::ZERO),
    });
    }
    Err(PublicationError::Retryable(reason)) => {
    self.clear_commit_wait();
    self.preparation_refusal = None;
    self.retry(now, \"prepare\", &reason);
    }
    Err(PublicationError::Deferred(original)) => {
    let diagnostic = original.to_string();
    if !cfg!(all(test, sumeragi_core_mutation = \"HC60\")) {
    self.preparation_refusal = Some(original);
    }
    let release = self
    .preparation_refusal
    .as_ref()
    .and_then(|reason| reason.release_wait())
    .cloned();
    self.retain_commit_wait(CommitWaitPhase::Prepare, release);
    self.retry(now, \"prepare\", &diagnostic);
    }
    Err(PublicationError::RecoveryRefusal(original)) => {
    self.require_recovery_refusal(commit.block.header().height, original)
    }
    Err(PublicationError::RecoveryRequired(reason)) => {
    self.require_recovery(commit.block.header().height, &reason)
    }
    }
    }"),
  ("applyAppend", "(Running::Append, ExecDone::Appended { durable, deferred }) => {
    self.append_refusal = if cfg!(all(test, sumeragi_core_mutation = \"HC47\")) {
    None
    } else {
    deferred
    };
    if durable {
    self.clear_commit_wait();
    self.append_refusal = None;
    self.failures = 0;
    self.retry_at = None;
    self.appended = true;
    self.stage = Stage::Appended;
    } else {
    let release = self
    .append_refusal
    .as_ref()
    .and_then(PublicationDeferral::release_wait)
    .cloned();
    self.retain_commit_wait(CommitWaitPhase::Append, release);
    self.retry(now, \"append\", \"block store write failed\");
    }
    }"),
  ("applyPublish", "(Running::Commit, ExecDone::Committed(result)) => match result {
    Ok(config) => {
    self.work_query = self.work_timing.is_some();
    self.clear_commit_wait();
    self.preparation_refusal = None;
    let commit = self.commits.pop_front()?;
    self.failures = 0;
    self.retry_at = None;
    self.stage = Stage::Fresh;
    self.appended = false;
    let height = commit.block.header().height;
    self.applied = height;
    self.events.push(Event::BlockApplied {
    height,
    block_hash: commit.qc.block_hash,
    header: Box::new(commit.block.header().clone()),
    config: *config,
    });
    let applied = self.applied;
    if self
    .proposal_recovery
    .as_ref()
    .is_some_and(|original| original.body.header().height <= applied)
    {
    self.proposal_retry.reset();
    self.proposal_recovery = None;
    }
    for list in [&mut self.jobs, &mut self.parked] {
    let (stale, rest): (Vec<Job>, Vec<Job>) =
    list.drain(..).partition(|job| job.height() <= applied);
    *list = rest;
    for job in stale {
    self.events.push(Event::Executed {
    block_hash: job.block_hash,
    req: job.req,
    outcome: ExecOutcome::Cancelled,
    });
    }
    }
    if self
    .deferred_execution
    .as_ref()
    .is_some_and(|job| job.height() <= applied)
    {
    let job = self.deferred_execution.take().expect(\"matched applied job\");
    self.execution_retry.reset();
    self.answer(&job, ExecOutcome::Cancelled);
    }
    self.unpark(&commit.qc.block_hash);
    return Some(height);
    }
    Err(PublicationError::Deferred(original)) => {
    let diagnostic = original.to_string();
    let release = original.release_wait().cloned();
    self.preparation_refusal = Some(original);
    self.retain_commit_wait(CommitWaitPhase::Commit, release);
    self.stage = Stage::Fresh;
    self.retry(now, \"commit\", &diagnostic);
    }
    Err(PublicationError::Retryable(reason)) => {
    self.clear_commit_wait();
    self.preparation_refusal = None;
    self.stage = Stage::Fresh;
    self.retry(now, \"commit\", &reason);
    }
    Err(PublicationError::RecoveryRefusal(original)) => {
    let height = self
    .commits
    .front()
    .map_or(self.applied, |commit| commit.block.header().height);
    self.require_recovery_refusal(height, original);
    }
    Err(PublicationError::RecoveryRequired(reason)) => {
    if let Some(commit) = self.commits.front() {
    self.require_recovery(commit.block.header().height, &reason);
    }
    }
    }"),
  ("applyUnmatched", "(running, done) => {
    iroha_logger::error!(?running, ?done, \"sumeragi executor answer does not match\");
    self.running = Some(running);
    self.running_cancelled = cancelled;
    }"),
  ("applyDoneHead", "let running = self.running.take();
    if cfg!(all(test, sumeragi_core_mutation = \"HC379\"))
    && matches!(&done, ExecDone::ProposalAdmissionRecovered(Err(error)) if error.is_recovery_required())
    {
    self.running_cancelled = false;
    return None;
    }
    let done = match done.into_recovery_refusal() {
    Ok(original) => {
    let height = match running.as_ref() {
    Some(Running::Execute(job)) => job.height(),
    Some(Running::Build(build)) => build.height,
    Some(Running::RecoverProposal(original)) => original.body.header().height,
    Some(Running::BuildControl(build)) => build.context.height,
    Some(Running::DriveControl(context)) => context.height,
    Some(Running::ReceiveControl { index }) => self.inbound[*index]
    .in_flight
    .as_ref()
    .map_or(self.applied, |identity| identity.context.height),
    Some(Running::Prepare | Running::Append | Running::Commit) => self
    .commits
    .front()
    .map_or(self.applied, |commit| commit.block.header().height),
    Some(Running::Discard | Running::Reject | Running::WorkQuery) | None => {
    self.applied
    }
    };
    self.running_cancelled = false;
    if let Some(Running::Execute(job)) = running {
    self.execution_retry.reset();
    self.answer(&job, ExecOutcome::Cancelled);
    }
    self.require_recovery_refusal(height, original);
    return None;
    }
    Err(done) => done,
    };
    let running = running?;
    let cancelled = std::mem::take(&mut self.running_cancelled)
    && !cfg!(all(test, sumeragi_core_mutation = \"HC78\"));"),
  ("applyRecoveryRefusal", "fn into_recovery_refusal(self) -> Result<crate::execution_attempt::ExecutionDeferred, Self> {
    match self {
    Self::Executed(Err(PublicationError::RecoveryRefusal(original)))
    | Self::Prepared(Err(PublicationError::RecoveryRefusal(original)))
    | Self::Committed(Err(PublicationError::RecoveryRefusal(original)))
    | Self::ProposalAdmissionRecovered(Err(PublicationError::RecoveryRefusal(original)))
    | Self::ControlWitnessBuilt(Err(PublicationError::RecoveryRefusal(original)))
    | Self::ApplicationControlDriven(Err(PublicationError::RecoveryRefusal(original)))
    | Self::ApplicationControlReceived {
    result: Err(PublicationError::RecoveryRefusal(original)),
    ..
    }
    | Self::Built(Err(PublicationError::RecoveryRefusal(original))) => Ok(original),
    other => Err(other),
    }
    }")]

end Sumeragi.CommitApply
