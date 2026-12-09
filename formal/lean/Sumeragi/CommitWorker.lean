import Sumeragi.CommitApply

/-! The commit operations of the production executor thread. Backend results
refer to the exact body and QC in the issued head. The block store's durability
contract and the correctness of application execution and publication are external.
After a successful publication the worker also reads the queue's work state
(`Executor::pending_work`, load attestation); a panic there reports `None`. The
reading never changes the reply's publication outcome and is projected out here. -/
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

def rustRules : List (String × String) := [
  ("commitWorkerPoll", "if let Some(op) = self.exec.next(now) { ops.push(Op::Exec(op)); }"),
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
    let work = if committed.is_ok() {
    audit::block_applied(&commit.block, &commit.qc);
    catch_unwind(AssertUnwindSafe(|| executor.pending_work())).unwrap_or(None)
    } else {
    None
    };
    ExecDone::Committed(committed, work)
    }"),
  ("commitWorkerLoop", "for op in exec_rx {
    let Some(_operation) = gate.enter() else {
    break;
    };
    let done = run_exec(&mut executor, &*blocks, op);
    if tx.send(Input::Done(Completion::Exec(done))).is_err() {
    break;
    }
    }")]

end Sumeragi.CommitWorker
