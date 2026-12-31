import Sumeragi.CommitApply

/-! The commit operations of the production executor thread. Backend results
refer to the exact body and QC in the issued head. The block store's durability
contract and the correctness of application execution and publication are external. -/
namespace Sumeragi.CommitWorker
open CommitApply

inductive Outcome (α : Type) where
  | ok (value : α)
  | deferred (original : Refusal)
  | retryable | recoveryRequired | panic
  | recoveryRefusal (owner : Nat)
  deriving DecidableEq, Repr

inductive AppendResult where
  | stored | deferred (original : Refusal) | rejected (busy : Option Refusal) | panic
  deriving DecidableEq, Repr

structure Backend where
  prepare : Head → Outcome (Option Nat)
  append : Head → AppendResult
  publish : Head → Outcome Nat

private def answer (op : Op) (success : α → Reply) : Outcome α → Reply
  | .ok value => success value
  | .deferred original => .retry op (some original)
  | .retryable => .retry op none
  | .recoveryRequired | .panic => .recoveryRequired op
  | .recoveryRefusal owner => .recoveryRefusal owner

def run (backend : Backend) (h : Head) : Op → Reply
  | .prepare => answer .prepare .prepared (backend.prepare h)
  | .publish => answer .publish .published (backend.publish h)
  | .append => match backend.append h with
    | .stored => .appended true none
    | .deferred original => .appended false (some original)
    | .rejected busy => .appended false busy
    | .panic => .appended false none

theorem durable_iff (backend : Backend) (h : Head) (r : Option Refusal) :
    run backend h .append = .appended true r ↔ backend.append h = .stored ∧ r = none := by
  cases res : backend.append h <;> simp [run,res,eq_comm]

theorem prepared_iff (backend : Backend) (h : Head) (result : Option Nat) :
    run backend h .prepare = .prepared result ↔ backend.prepare h = .ok result := by
  cases res : backend.prepare h <;> simp [run,answer,res]

theorem published_iff (backend : Backend) (h : Head) (cfg : Nat) :
    run backend h .publish = .published cfg ↔ backend.publish h = .ok cfg := by
  cases res : backend.publish h <;> simp [run,answer,res]

theorem appendAdvances {backend : Backend} (h : Head) (b previous now)
    (c : Cursor) (busy : c.busy = true) :
    (complete b previous h .prepared c now (run backend h .append)).phase = .appended ↔
      backend.append h = .stored := by
  cases res : backend.append h <;> simp [run,res,complete,busy] <;>
    exact (by decide : Phase.prepared ≠ Phase.appended)

/-- The three serviced worker operations for a fresh head. The result keeps
the phase, emitted event and remaining FIFO after consuming the backend replies. -/
def service (backend : Backend) (h : Head) (b : DriverPersistence.Backoff)
    (previous : UInt64) (tail : List Head) : Phase × Option CommitApply.Event × List Head :=
  let c1 := (start h .fresh {tail} 0 (fun _ => false) false).1
  let p := complete b previous h .fresh c1 0 (run backend h .prepare)
  let c2 := (start h p.phase p.cursor 0 (fun _ => false) true).1
  let a := complete b previous h p.phase c2 0 (run backend h .append)
  let c3 := (start h a.phase a.cursor 0 (fun _ => false) true).1
  let done := complete b previous h a.phase c3 0 (run backend h .publish)
  (done.phase,done.event,liveQueue h done.phase done.cursor)

def eventOf (backend : Backend) (h : Head) (b : DriverPersistence.Backoff)
    (previous : UInt64) (tail : List Head) := (service backend h b previous tail).2.1

/-- A fresh FIFO head completes under three successful backend calls on its
own body and QC. The scheduler observes the replies produced by run_exec. -/
theorem applyHead (backend : Backend) (h : Head) (b previous) (tail : List Head) (cfg : Nat)
    (prepared : backend.prepare h = .ok (some h.qc.fields.value.result))
    (stored : backend.append h = .stored) (published : backend.publish h = .ok cfg) :
    let done := service backend h b previous tail
    done.1 = .applied cfg ∧ done.2.1 = some (appliedEvent h cfg) ∧ done.2.2 = tail := by
  unfold service
  rw [(prepared_iff ..).mpr prepared, (durable_iff backend h none).mpr ⟨stored,rfl⟩,
    (published_iff ..).mpr published]
  exact oneHeadProgress b previous h tail cfg

theorem eventOf_eq (backend : Backend) (h : Head) (b previous) (tail : List Head) (cfg : Nat)
    (prepared : backend.prepare h = .ok (some h.qc.fields.value.result))
    (stored : backend.append h = .stored) (published : backend.publish h = .ok cfg) :
    eventOf backend h b previous tail = some (appliedEvent h cfg) :=
  (applyHead backend h b previous tail cfg prepared stored published).2.1

/-- The executor receives one operation at a time. The backend observation
belongs to this invocation, including for repeated operations on the same head.
Closing the gate or losing the completion channel stops the delivered prefix. -/
structure Turn where
  head : Head
  op : Op
  gateOpen : Bool
  sent : Bool
  backend : Backend

def Turn.reply (t : Turn) := run t.backend t.head t.op

def delivered : List Turn → List Reply
  | [] => []
  | turn :: rest => if turn.gateOpen && turn.sent then turn.reply :: delivered rest else []

theorem delivered_eq (jobs : List Turn) :
    delivered jobs = (jobs.takeWhile (fun t => t.gateOpen && t.sent)).map Turn.reply := by
  induction jobs with
  | nil => rfl
  | cons turn jobs ih =>
    cases openGate : turn.gateOpen <;> cases sent : turn.sent <;> simp [delivered,openGate,sent,ih]

/-- What the executor thread puts on the driver's queue. The clock floor of the
next block is a scheduling hint (specs/sumeragi.md §9.1) beside the replies. -/
inductive Message where
  | floor (height time : UInt64)
  | completion (reply : Reply)
  deriving DecidableEq, Repr

def Message.reply? : Message → Option Reply
  | .floor .. => none
  | .completion reply => some reply

/-- One pass of the worker loop. `floor` is the answer of `proposal_floor`, which
has returned: none covers a missing or panicked answer. -/
structure Pass extends Turn where
  floor : Option UInt64
  floorSent : Bool

/-- `u64::saturating_add(1)`. -/
def following (height : UInt64) : UInt64 := .ofNat (min (2^64-1) (height.toNat + 1))

/-- Only a successful publication asks for the floor, for the height after its head. -/
def Pass.hint (p : Pass) : Option Message :=
  match p.op, p.toTurn.reply with
  | .publish, .published _ => p.floor.map (.floor (following p.head.height))
  | _, _ => none

/-- The floor precedes the reply of the same pass. Either refused send ends the loop. -/
def messages : List Pass → List Message
  | [] => []
  | pass :: rest =>
    if pass.gateOpen then
      let answer := if pass.sent then .completion pass.toTurn.reply :: messages rest else []
      match pass.hint with
      | none => answer
      | some hint => if pass.floorSent then hint :: answer else []
    else []

/-- The hints change neither the replies nor their order. A closed queue refuses
every later send, so a refused floor implies a refused reply (`closed`). -/
theorem messages_replies (passes : List Pass)
    (closed : ∀ p ∈ passes, p.floorSent = false → p.sent = false) :
    (messages passes).filterMap Message.reply? = delivered (passes.map Pass.toTurn) := by
  induction passes with
  | nil => rfl
  | cons pass rest ih =>
    have later := ih fun p held => closed p (List.mem_cons_of_mem _ held)
    have here := closed pass List.mem_cons_self
    have silent : ∀ m, pass.hint = some m → m.reply? = none := by
      intro m hint
      unfold Pass.hint at hint
      split at hint
      · obtain ⟨_, _, rfl⟩ := Option.map_eq_some_iff.mp hint
        rfl
      · cases hint
    simp only [messages, List.map_cons, delivered]
    cases hint : pass.hint with
    | none => cases pass.gateOpen <;> cases pass.sent <;> simp [Message.reply?, later]
    | some m =>
      have quiet := silent m hint
      cases m with
      | completion reply => cases quiet
      | floor =>
        revert here
        cases pass.gateOpen <;> cases pass.sent <;> cases pass.floorSent <;>
          simp [Message.reply?, later]

/-- A floor is sent only after its own publication, for the following height. -/
theorem hint_iff (p : Pass) (height time : UInt64) :
    p.hint = some (.floor height time) ↔
      p.op = .publish ∧ (∃ cfg, p.backend.publish p.head = .ok cfg) ∧
      p.floor = some time ∧ height = following p.head.height := by
  unfold Pass.hint
  constructor
  · intro sent
    split at sent
    · rename_i cfg op reply
      obtain ⟨_, floor, same⟩ := Option.map_eq_some_iff.mp sent
      injection same with high due
      rw [Turn.reply, op] at reply
      exact ⟨op, ⟨cfg, (published_iff ..).mp reply⟩, due ▸ floor, high.symm⟩
    · cases sent
  · rintro ⟨op, ⟨cfg, ok⟩, floor, rfl⟩
    have reply : p.toTurn.reply = .published cfg := by
      rw [Turn.reply, op]; exact (published_iff ..).mpr ok
    simp [op, reply, floor]

private theorem failedAppend {first : Backend} {h : Head} (failed : first.append h ≠ .stored) :
    ∃ refusal, run first h .append = .appended false refusal := by
  cases outcome : first.append h <;> simp_all [run]

/-- Two append attempts with a scheduler poll between their worker replies. -/
structure Attempts where
  firstOp : Option (Op × Head)
  refusedPhase : Phase
  retained : List Head
  ready : Bool
  retryOp : Option (Op × Head)
  lastPhase : Phase
  lastQueue : List Head

def attempts (b : DriverPersistence.Backoff) (previous now atRetry : UInt64) (h : Head)
    (tail : List Head) (released : Nat → Bool) (first second : Reply) : Attempts :=
  let issued := start h .prepared {tail} now released true
  let refused := complete b previous h .prepared issued.1 now first
  let retried := start h refused.phase refused.cursor atRetry released true
  let done := complete b previous h refused.phase retried.1 atRetry second
  ⟨issued.2,refused.phase,liveQueue h refused.phase refused.cursor,CommitApply.ready refused.cursor atRetry released,
   retried.2,done.phase,liveQueue h done.phase done.cursor⟩

private theorem appendKeepsQueue (backend : Backend) (b previous h now) (c : Cursor) (busy : c.busy = true) :
    let done := complete b previous h .prepared c now (run backend h .append)
    liveQueue h done.phase done.cursor = h :: c.tail := by
  cases res : backend.append h <;> simp [run,res,complete,busy,liveQueue] <;> rfl

/-- A failed append keeps the prepared FIFO head intact. Once its retry is
ready and serviced, the next Append issues the identical body and QC. Only
a stored reply advances to appended. The turns run in order with the gate
and completion channel open. -/
theorem appendRetry (first later : Backend) (h : Head) (b : DriverPersistence.Backoff) (previous now atRetry : UInt64)
    (released : Nat → Bool) (tail : List Head) (failed : first.append h ≠ .stored) :
    let retry := attempts b previous now atRetry h tail released (run first h .append) (run later h .append)
    delivered [⟨h,.append,true,true,first⟩,⟨h,.append,true,true,later⟩] =
      [run first h .append,run later h .append] ∧
    retry.firstOp = some (.append,h) ∧ retry.refusedPhase = .prepared ∧ retry.retained = h :: tail ∧
    (retry.ready = true → retry.retryOp = some (.append,h) ∧
      (retry.lastPhase = .appended ↔ later.append h = .stored) ∧ retry.lastQueue = h :: tail) := by
  obtain ⟨refusal,answer⟩ := failedAppend failed
  refine ⟨rfl,?_⟩
  rw [answer]
  refine ⟨rfl,rfl,rfl,?_⟩
  let r := complete b previous h .prepared {tail,busy := true} now (.appended false refusal)
  intro due
  change ready r.cursor atRetry released = true at due
  have phase : r.phase = .prepared := rfl
  have clear : r.cursor.busy = false := rfl
  have active : r.cursor.halted = none := rfl
  have again : start h r.phase r.cursor atRetry released true =
      ({r.cursor with busy := true,waitFor := none},some (.append,h)) := by
    simp [start,phase,active,clear,due,Phase.op]
  let second := complete b previous h r.phase (start h r.phase r.cursor atRetry released true).1 atRetry (run later h .append)
  change (start h r.phase r.cursor atRetry released true).2 = some (.append,h) ∧
    (second.phase = .appended ↔ later.append h = .stored) ∧ liveQueue h second.phase second.cursor = h :: tail
  have busy : (start h r.phase r.cursor atRetry released true).1.busy = true := by rw [again]
  refine ⟨congrArg Prod.snd again,appendAdvances h b previous atRetry _ busy,?_⟩
  exact (appendKeepsQueue later b previous h atRetry _ busy).trans (by rw [again]; rfl)

private def retryControl : Prop :=
  let qc : VotePool.QC := ⟨⟨.commit,3,8,9,2,⟨41,52⟩⟩,[0,2,3],71⟩
  let h : Head := ⟨9,101,202,qc⟩
  let later : Backend := ⟨fun _ => .ok (some 52),fun _ => .stored,fun _ => .ok 3⟩
  let owner : Refusal := ⟨16,some 24⟩
  let first := {later with append := fun _ => .deferred owner}
  let retry := fun release => attempts ⟨2,8⟩ 8 3 19 h [h] release (run first h .append) (run later h .append)
  (retry (fun _ => false)).retryOp = none ∧
  (retry (fun k => k == 24)).retryOp = some (.append,h) ∧
  (retry (fun k => k == 24)).lastPhase = .appended ∧
  delivered [⟨h,.append,true,true,first⟩,⟨h,.append,true,true,later⟩] =
    [.appended false (some owner),.appended true none] ∧
  delivered [⟨h,.append,true,false,first⟩,⟨h,.append,true,true,later⟩] = [] ∧
  delivered [⟨h,.append,true,true,first⟩,⟨h,.append,false,true,later⟩] = [.appended false (some owner)]

example : retryControl := by unfold retryControl; decide +kernel

/-- A floor follows the append reply and precedes the reply of its publication. An
unanswered floor or a refused publication sends none, and a closed queue ends the loop. -/
private def floorControl : Prop :=
  let qc : VotePool.QC := ⟨⟨.commit,3,8,9,2,⟨41,52⟩⟩,[0,2,3],71⟩
  let h : Head := ⟨9,101,202,qc⟩
  let ready : Backend := ⟨fun _ => .ok (some 52),fun _ => .stored,fun _ => .ok 3⟩
  let busy := {ready with publish := fun _ => .retryable}
  let pass := fun backend op floor sent => (⟨⟨h,op,true,sent,backend⟩,floor,sent⟩ : Pass)
  messages [pass ready .append (some 77) true,pass ready .publish (some 77) true] =
    [.completion (.appended true none),.floor 10 77,.completion (.published 3)] ∧
  messages [pass ready .publish none true] = [.completion (.published 3)] ∧
  messages [pass busy .publish (some 77) true] = [.completion (.retry .publish none)] ∧
  messages [pass ready .publish (some 77) false,pass ready .prepare none true] = []

example : floorControl := by unfold floorControl; decide +kernel

/-- The poll moves every operation unchanged to the worker. Its branch for a build
only corrects the pacing estimate, and no operation of a FIFO head is a build. The
kernel keeps a floor for the next build and changes no head, phase or cursor. -/
def rustRules : List (String × String) := [
  ("commitWorkerPoll", "if let Some(op) = self.exec.next(now) {
    if let ExecOp::Build { height, .. } = &op
    && let Some(waited) = self.exec.end_build_pause(now, *height)
    {
    self.core.exclude_build_wait(*height, waited);
    }
    ops.push(Op::Exec(op));
    }"),
  ("commitWorkerFloor", "Completion::ProposalFloor { height, at } => {
    self.exec.aim_build(height, at);
    self.core.aim_proposal(now, height, at);
    }"),
  ("commitWorkerAim", "pub fn aim_build(&mut self, height: u64, floor: Millis) {
    self.proposal_floor = Some((height, floor));
    self.build_pause = None;
    }"),
  ("commitWorkerHint", "fn proposal_floor<E: Executor>(
    executor: &mut E,
    clock: &dyn Clock,
    applied: u64,
    ) -> Option<Completion> {
    let wait = catch_unwind(AssertUnwindSafe(|| executor.time_to_next_block()))
    .ok()
    .flatten()?;
    let margin = if wait.is_zero() { 0 } else { 2 };
    let wait = u64::try_from(wait.as_millis()).unwrap_or(Millis::MAX);
    Some(Completion::ProposalFloor {
    height: applied.saturating_add(1),
    at: clock.now().saturating_add(wait).saturating_add(margin),
    })
    }"),
  ("commitWorkerSend", "Op::Exec(op) => self.exec.send(op).map_err(|_| Worker::Exec)?,"),
  ("commitWorkerCollect", "self.collect();"),
  ("commitWorkerPrepare", "ExecOp::Prepare(commit) => ExecDone::Prepared(
    catch_unwind(AssertUnwindSafe(|| {
    executor.prepare(&commit.block, &commit.qc)
    }))
    .unwrap_or_else(|_| Err(PublicationError::RecoveryRequired(failed(\"prepare\")))),
    ),"),
  ("commitWorkerAppend", "ExecOp::Append(commit) => {
    let appended = catch_unwind(AssertUnwindSafe(|| {
    blocks.append(&commit.block, &commit.qc)
    }))
    .unwrap_or_else(|_| Err(std::io::Error::other(\"block store panicked\").into()));
    match appended {
    Ok(()) => ExecDone::Appended {
    durable: true,
    deferred: None,
    },
    Err(crate::execution_attempt::ExecutionAttemptError::Deferred(reason)) => {
    ExecDone::Appended {
    durable: false,
    deferred: Some(reason.into()),
    }
    }
    Err(crate::execution_attempt::ExecutionAttemptError::Rejected(error)) => {
    iroha_logger::warn!(%error, \"sumeragi block store append failed; retrying\");
    let deferred = if cfg!(all(test, sumeragi_core_mutation = \"HC275\")) {
    None
    } else {
    error.get_ref().and_then(|cause| {
    match cause.downcast_ref::<crate::state::StateViewError>() {
    Some(crate::state::StateViewError::Busy(wait)) => {
    Some(traits::PublicationDeferral::StateViewBusy(wait.clone()))
    }
    _ => None,
    }
    })
    };
    ExecDone::Appended {
    durable: false,
    deferred,
    }
    }
    }
    }"),
  ("commitWorkerPublish", "ExecOp::Commit(commit) => {
    let committed = catch_unwind(AssertUnwindSafe(|| {
    executor.commit(&commit.block, &commit.qc).map(Box::new)
    }))
    .unwrap_or_else(|_| Err(PublicationError::RecoveryRequired(failed(\"commit\"))));
    if committed.is_ok() {
    audit::block_applied(&commit.block, &commit.qc);
    }
    ExecDone::Committed(committed)
    }"),
  ("commitWorkerLoop", "for op in exec_rx {
    let Some(_operation) = gate.enter() else {
    break;
    };
    let applies = match &op {
    ExecOp::Commit(commit) => Some(commit.block.header().height),
    _ => None,
    };
    let done = run_exec(&mut executor, &*blocks, op);
    if let Some(height) = applies
    && matches!(done, ExecDone::Committed(Ok(_)))
    && let Some(floor) =
    proposal_floor(&mut executor, &*clock, height)
    && tx.send(Input::Done(floor)).is_err()
    {
    break;
    }
    if tx.send(Input::Done(Completion::Exec(done))).is_err() {
    break;
    }
    }")]

end Sumeragi.CommitWorker
