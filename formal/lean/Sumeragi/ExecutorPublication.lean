import Sumeragi.CertifiedStore

/-! Global StateExecutor publication for one retained execution. A session fixes
the original live owner. Its pending projection is made from that same owner
when State becomes visible. Identities name immutable native objects, including
the shared allocation (frame.id), overlay, metadata and queued post-effects.

External observations refer to the calls on that owner, including authorization
against its parent and witness, State publication with its queue fees, archive
writes and the live State view. We follow normal returns through the worker.
An unwind latches recovery and can leave a partially consumed owner. No claim
about effects of a lost reply or a panic is made from the absence of success. -/
namespace Sumeragi.ExecutorPublication

open CommitApply

structure Decision where
  header : KuraAppend.Header
  availability : KuraAppend.Bytes
  source : KuraAppend.Source
  qc : VotePool.QC
  deriving DecidableEq, Repr

def decision (body : KuraAppend.Body) (qc : VotePool.QC) : Decision :=
  ⟨body.header,body.availability,body.source,qc⟩

structure Owner where
  original : Decision
  blockHash : Nat
  result : Nat
  config : Nat
  committed : Nat
  frame : KuraAppend.Frame
  overlay : Option Nat
  witness : Option Nat
  historical : Bool

/-- Preparation checks the live block and result digests. A pending archive
retry instead checks the allocation shared by the event and published frame. -/
def liveMatches (o : Owner) (d : Decision) : Bool :=
  o.blockHash == d.qc.fields.value.blockHash && o.result == d.qc.fields.value.result &&
    o.original == d

inductive Phase where
  | unprepared
  | prepared (finalized : Bool)
  | pending
  | published
  | recovery
  deriving DecidableEq, Repr

inductive Failure where
  | retry
  | deferred (original : Refusal)
  | recovery
  | recoveryRefusal (owner : Nat)
  deriving DecidableEq, Repr

def Failure.reply : Failure → CommitWorker.Outcome Nat
  | .retry => .retryable
  | .deferred original => .deferred original
  | .recovery => .recoveryRequired
  | .recoveryRefusal owner => .recoveryRefusal owner

/-- State outcomes after the worker classifies the original refusal.
An unrecognized deferred reason is a terminal recovery outcome. -/
inductive Visibility where
  | published
  | deferred (original : Refusal)
  | recovery
  deriving DecidableEq, Repr

structure Archive where
  tip : Option (UInt64 × Nat)
  isolated : Bool
  contextError : Option Refusal
  transportError : Option Refusal
  /-- None also represents an absent optional archive destination. A failed
  final flush of the context and its proof transport is also a capture failure:
  the worker reports it for retry and never completes the height. -/
  captureError : Option Failure
  deriving DecidableEq, Repr

structure Inputs where
  pool : Nat
  authorizationError : Option Failure
  finalizedOk : Bool
  visibility : Visibility
  archive : Archive

structure Result where
  phase : Phase
  reply : CommitWorker.Outcome Nat
  finalized : Bool := false
  visible : Bool := false
  notified : Bool := false
  deriving DecidableEq, Repr

private def refuse (p : Phase) (why : Failure) : Result :=
  {phase := p, reply := why.reply}

/-- The original native context must be archived. Transport failure blocks
completion only for an isolated destination. Ordinary historical replay skips
that transport, and ordinary forward execution can warn and continue. -/
def capture (o : Owner) (a : Archive) : Option Failure :=
  if a.tip != some (o.original.header.height,o.frame.headerHash) then some .retry
  else if let some reason := a.contextError then
    some (if a.isolated then .deferred reason else .retry)
  else if (!o.historical || a.isolated) && a.transportError.isSome && a.isolated then
    a.transportError.map Failure.deferred
  else a.captureError

def Captured (o : Owner) (a : Archive) : Prop :=
  a.tip = some (o.original.header.height,o.frame.headerHash) ∧ a.contextError = none ∧
    (a.isolated = true → a.transportError = none) ∧ a.captureError = none

theorem capture_iff (o : Owner) (a : Archive) : capture o a = none ↔ Captured o a := by
  unfold capture Captured
  by_cases tip : a.tip = some (o.original.header.height,o.frame.headerHash)
  · cases a.isolated <;> cases a.contextError <;> cases a.transportError <;> simp [tip]
  · simp [tip]

def finish (o : Owner) (a : Archive) : Result :=
  match capture o a with
  | some failure => refuse .pending failure
  | none => {phase := .published, reply := .ok o.config, notified := true}

private def expose (o : Owner) (i : Inputs) : Result :=
  match i.visibility with
  | .published => {finish o i.archive with visible := true}
  | .deferred r => refuse (.prepared true) (.deferred r)
  | .recovery => refuse .recovery .recovery

private def finalize (o : Owner) (i : Inputs) (already : Bool) : Result :=
  if already then expose o i
  else if o.witness.isNone then refuse (.prepared false) .recovery
  else if let some failure := i.authorizationError then refuse (.prepared false) failure
  else if !i.finalizedOk then refuse .recovery .recovery
  else {expose o i with finalized := true}

/-- A missing certificate or overlay is a retryable error. Losing shared
allocation identity or pool custody latches recovery in commit_with. -/
private def preparePublication (o : Owner) (i : Inputs) (already : Bool) : Result :=
  if o.committed != o.frame.id || o.frame.pool != some i.pool then refuse .recovery .recovery
  else match o.frame.cert with
    | none => refuse (.prepared already) .retry
    | some cert =>
      if cert.pool != some i.pool then refuse .recovery .recovery
      else if o.overlay.isNone then refuse (.prepared already) .retry
      else finalize o i already

def commit (o : Owner) (p : Phase) (i : Inputs) (d : Decision) : Result :=
  match p with
  | .recovery => refuse .recovery .recovery
  | .pending =>
    if o.original == d && o.committed == o.frame.id then finish o i.archive
    else refuse .pending .retry
  | .unprepared => refuse .unprepared .retry
  | .published => if liveMatches o d then {phase := .published, reply := .ok o.config}
                  else refuse .published .retry
  | .prepared already =>
    if liveMatches o d then preparePublication o i already else refuse p .retry

def Custody (o : Owner) (i : Inputs) : Prop :=
  o.committed = o.frame.id ∧ o.frame.pool = some i.pool ∧
    (∃ cert, o.frame.cert = some cert ∧ cert.pool = some i.pool) ∧ o.overlay.isSome = true

def Metadata (o : Owner) (i : Inputs) (already : Bool) : Prop :=
  already = true ∨ (o.witness.isSome = true ∧ i.authorizationError = none ∧ i.finalizedOk = true)

private theorem failed (p : Phase) (f : Failure) (cfg : Nat) :
    (refuse p f).reply ≠ .ok cfg := by cases f <;> simp [refuse,Failure.reply]

theorem finish_iff (o : Owner) (a : Archive) (cfg : Nat) :
    (finish o a).reply = .ok cfg ↔ Captured o a ∧ o.config = cfg := by
  rw [← capture_iff]
  cases h : capture o a <;> simp [finish,h,failed]

private theorem expose_iff (o : Owner) (i : Inputs) (cfg : Nat) :
    (expose o i).reply = .ok cfg ↔
      i.visibility = .published ∧ Captured o i.archive ∧ o.config = cfg := by
  cases h : i.visibility <;> simp [expose,h,finish_iff,failed]

private theorem finalize_iff (o : Owner) (i : Inputs) (already : Bool) (cfg : Nat) :
    (finalize o i already).reply = .ok cfg ↔
      Metadata o i already ∧ i.visibility = .published ∧ Captured o i.archive ∧ o.config = cfg := by
  cases already <;> cases w : o.witness <;> cases a : i.authorizationError <;> cases f : i.finalizedOk <;>
    simp [finalize,Metadata,w,a,f,failed,expose_iff]

private theorem prepare_iff (o : Owner) (i : Inputs) (already : Bool) (cfg : Nat) :
    (preparePublication o i already).reply = .ok cfg ↔
      Custody o i ∧ Metadata o i already ∧ i.visibility = .published ∧
      Captured o i.archive ∧ o.config = cfg := by
  unfold preparePublication Custody
  split
  · rename_i bad
    simp [failed]
    intro shared pool
    simp [shared,pool] at bad
  · rename_i good
    simp at good
    cases cert : o.frame.cert with
    | none => simp [failed]
    | some c =>
      cases overlay : o.overlay <;> by_cases pool : c.pool = some i.pool <;>
        simp [good.1,good.2,pool,failed,finalize_iff]

/-- Every successful return names the original exact QC and configuration.
A pending retry needs the shared frame and capture, a published retry needs neither side effect,
and a first publication needs the original shared owner and State visibility. -/
theorem commit_iff (o : Owner) (p : Phase) (i : Inputs) (d : Decision) (cfg : Nat) :
    (commit o p i d).reply = .ok cfg ↔ o.original = d ∧ o.config = cfg ∧
      match p with
      | .recovery | .unprepared => False
      | .pending => o.committed = o.frame.id ∧ Captured o i.archive
      | .published => liveMatches o d = true
      | .prepared already => liveMatches o d = true ∧ Custody o i ∧ Metadata o i already ∧
          i.visibility = .published ∧ Captured o i.archive := by
  cases p <;> by_cases same : o.original = d <;>
    simp [commit,same,failed,liveMatches,and_assoc,and_left_comm,and_comm]
  all_goals split <;> simp_all [failed,finish_iff,prepare_iff,and_assoc,and_left_comm,and_comm]

/-- The native entry point first checks admission of both retained byte
owners. A stopped request/reply channel cannot return a successful config. -/
def publish (o : Owner) (p : Phase) (i : Inputs) (served : Bool)
    (body : KuraAppend.Body) (qc : VotePool.QC) : CommitWorker.Outcome Nat :=
  if body.availabilityPool != some i.pool || body.payloadPool != some i.pool || !served then
    .recoveryRequired
  else (commit o p i (decision body qc)).reply

def application (app : CommitWorker.Backend) (bodyOf : Nat → KuraAppend.Body)
    (o : Owner) (p : Phase) (i : Inputs) (served : Bool) : CommitWorker.Backend :=
  {app with publish := fun h => publish o p i served (bodyOf h.body) h.qc}

/-- These guards identify the same staged handle, including the original
certificate's allocation pool, before the first visibility transition. -/
private theorem preparedStep (o : Owner) (i : Inputs) (d : Decision) (already : Bool)
    (matched : liveMatches o d = true) (held : Custody o i) (metadata : Metadata o i already) :
    commit o (.prepared already) i d = {expose o i with finalized := !already} := by
  obtain ⟨shared,pool,⟨cert,present,admitted⟩,overlay⟩ := held
  obtain ⟨id,overlay⟩ := Option.isSome_iff_exists.mp overlay
  simp [commit,matched,preparePublication,shared,pool,present,admitted,overlay]
  cases already with
  | true => cases v : i.visibility <;> simp [finalize,expose,v,finish,refuse] <;>
      split <;> rfl
  | false =>
    obtain ⟨witness,auth,final⟩ : o.witness.isSome = true ∧ i.authorizationError = none ∧
        i.finalizedOk = true := by simpa [Metadata] using metadata
    obtain ⟨wire,witness⟩ := Option.isSome_iff_exists.mp witness
    simp [finalize,witness,auth,final]

/-- Deferred State keeps the finalized owner. The next call can use its
metadata even when fresh witness authorization would now be refused. -/
theorem visibilityDeferred (o : Owner) (i : Inputs) (d : Decision) (already : Bool) (r : Refusal)
    (matched : liveMatches o d = true) (held : Custody o i) (metadata : Metadata o i already)
    (blocked : i.visibility = .deferred r) :
    commit o (.prepared already) i d =
      {phase := .prepared true,reply := .deferred r,finalized := !already} := by
  rw [preparedStep o i d already matched held metadata]
  simp [expose,blocked,refuse,Failure.reply]

/-- Once visible, a failed capture retains the pending original. A different
request cannot consume it. A successful exact retry delivers notifications
without re-finalizing metadata or publishing State again. -/
theorem archiveRetry (o : Owner) (i later : Inputs) (already : Bool) (failure : Failure)
    (matched : liveMatches o o.original = true) (held : Custody o i)
    (metadata : Metadata o i already) (visible : i.visibility = .published)
    (blocked : capture o i.archive = some failure) (ready : Captured o later.archive) :
    let first := commit o (.prepared already) i o.original
    first = {phase := .pending,reply := failure.reply,visible := true,finalized := !already} ∧
    (∀ other, other ≠ o.original →
      commit o first.phase later other = {phase := .pending,reply := .retryable}) ∧
    commit o first.phase later o.original =
      {phase := .published,reply := .ok o.config,notified := true} ∧
    (∀ next, commit o .published next o.original = {phase := .published,reply := .ok o.config}) := by
  have captured := (capture_iff o later.archive).mpr ready
  rw [preparedStep o i o.original already matched held metadata]
  simp [commit,matched,expose,visible,finish,blocked,captured,refuse,held.1]
  intro other changed
  simp [Ne.symm changed,Failure.reply]

/-- Each retained owner can finalize metadata, expose State and release its
notifications at most once, even across mismatched requests and refused calls. -/
inductive Effect where | metadata | state | notifications

def Effect.occurred : Effect → Result → Bool
  | .metadata => Result.finalized
  | .state => Result.visible
  | .notifications => Result.notified

private def remaining : Phase → Effect → Nat
  | .prepared false, _ => 1
  | .prepared true, .state | .prepared true, .notifications => 1
  | .pending, .notifications => 1
  | _, _ => 0

private theorem spent (o : Owner) (p : Phase) (i : Inputs) (d : Decision) (e : Effect) :
    let r := commit o p i d
    (e.occurred r).toNat + remaining r.phase e ≤ remaining p e := by
  cases p
  case' prepared already => cases already
  all_goals simp only [commit,preparePublication,finalize,expose,finish,
    Bool.false_eq_true,if_true,if_false]
  repeat' split
  all_goals cases e <;> simp [Effect.occurred,remaining,refuse]

def count (o : Owner) (e : Effect) (p : Phase) : List (Inputs × Decision) → Nat
  | [] => 0
  | (i,d) :: rest =>
    let r := commit o p i d
    (e.occurred r).toNat + count o e r.phase rest

theorem atMostOnce (o : Owner) (e : Effect) (p : Phase) (calls : List (Inputs × Decision)) :
    count o e p calls ≤ 1 := by
  have bound : count o e p calls ≤ remaining p e := by
    induction calls generalizing p with
    | nil => simp [count]
    | cons call rest ih =>
      obtain ⟨i,d⟩ := call
      exact Nat.le_trans (Nat.add_le_add_left (ih (commit o p i d).phase) _) (spent o p i d e)
  apply Nat.le_trans bound
  cases p with
  | prepared done => cases done <;> cases e <;> decide
  | _ => cases e <;> decide

open CertifiedApply CertifiedStore
variable {c : Committee} {h : History c} {d : VotePoolAgreement.Domain}

/-- The same immutable frame checked by the store already supplied the
certificate and both pool memberships. The executor must still identify the
shared allocation and retain the overlay. -/
theorem custodyOfStaged (env : KuraAppend.Env) (body : KuraAppend.Body) (qc : VotePool.QC)
    (o : Owner) (i : Inputs) (stage : Staged env body qc o.frame) (pool : i.pool = env.pool)
    (shared : o.committed = o.frame.id) (overlay : o.overlay.isSome = true) : Custody o i := by
  obtain ⟨frame,_,_,cert,present,admitted,_⟩ := (KuraAppend.checked_iff ..).mp stage.2.2.2
  unfold Custody
  rw [pool]
  exact ⟨shared,frame,⟨cert,present,admitted⟩,overlay⟩

/-- The exact staged frame with a Kura receipt supplies the shared execution
that State publishes. Successful primitive effects now determine the worker
reply used by the arbitrary finite append-refusal theorem. -/
theorem appliedAfterRetries {f : VoteOrigin.Formation h d} {s : Site f}
    (a : Available s) (n : Delivery a) {b tail bodyOf app cursor}
    (o : Owner) (i : Inputs) (already : Bool)
    (waiting : Waiting b n.live.applied (head a.item) tail bodyOf
      (application app bodyOf o (.prepared already) i true) cursor)
    (prepared : app.prepare (head a.item) = .ok (some f.qc.fields.value.result))
    (now : UInt64) (release : Nat → Bool) (due : ready cursor now release = true)
    (env : KuraAppend.Env) (disk : Disk)
    (original : (bodyOf a.body.bodyId).head f.qc = head a.item)
    (auth : KuraAppend.Authenticated env (bodyOf a.body.bodyId) f.qc)
    (stage : Staged env (bodyOf a.body.bodyId) f.qc o.frame)
    (stored : ∃ receipt, disk.receipt o.frame = some receipt)
    (pool : i.pool = env.pool)
    (matched : liveMatches o (decision (bodyOf a.body.bodyId) f.qc) = true)
    (held : Custody o i) (metadata : Metadata o i already)
    (visible : i.visibility = .published) (captured : Captured o i.archive)
    (config : o.config = n.configId) :
    Trace b n.live.applied (head a.item) (.applied n.configId) {tail}
      [.checked (head a.item),.durable (head a.item),.applied (appliedEvent (head a.item) n.configId)] ∧
    notice n.decode (appliedEvent (head a.item) n.configId) = some n.event ∧
    AppliedNotice.consume n.headers n.valid n.live n.event = some n.changes ∧
    (AppliedNotice.publish n.live n.event (some n.changes)).applied = a.body.height := by
  obtain ⟨receipt,observed⟩ := stored
  have admitted : Admitted env disk (bodyOf a.body.bodyId) f.qc :=
    ⟨auth,Or.inr ⟨o.frame,receipt,stage,observed⟩⟩
  have success : (application app bodyOf o (.prepared already) i true).publish (head a.item) =
      .ok n.configId := by
    change publish o (.prepared already) i true (bodyOf a.body.bodyId) f.qc = _
    have exactDecision : o.original = decision (bodyOf a.body.bodyId) f.qc := by
      simp [liveMatches] at matched
      exact matched.2
    have accepted := (commit_iff o (.prepared already) i _ n.configId).mpr
      ⟨exactDecision,config,matched,held,metadata,visible,captured⟩
    simp [publish,pool,auth.1,auth.2.1,accepted]
  exact (CertifiedStore.appliedAfterRetries a n waiting prepared now release due env disk
    original admitted success).2.2.2.2

/-- Deferred visibility, a failed isolated capture, a mismatching QC, then
ordinary capture and an idempotent repeat on the same owner. -/
private def publicationControls : Prop :=
  let cfg : KuraAppend.Config := ⟨61,8,4,10,[10,11,12,13]⟩
  let qc : VotePool.QC := ⟨⟨.commit,3,8,9,2,⟨41,52⟩⟩,[0,2,3],71⟩
  let d : Decision := ⟨⟨101,41,3,8,9⟩,[4],⟨3,9,41,cfg⟩,qc⟩
  let c : KuraAppend.Certificate := ⟨some 1,[2],[3],[4],[5]⟩
  let f : KuraAppend.Frame :=
    ⟨34,9,57,[6,7],some 1,true,some c,true,true,true,40,some (9,18),25,50,some [[8],[],[9,10]],false⟩
  let o : Owner := ⟨d,41,52,7,34,f,some 9,some 10,false⟩
  let r : Refusal := ⟨11,some 12⟩
  let a : Archive := ⟨some (9,57),false,none,some r,none⟩
  let i : Inputs := ⟨1,none,true,.deferred r,a⟩
  let j := {i with authorizationError := some .retry, finalizedOk := false,
                   visibility := .published, archive := {a with isolated := true}}
  let wrong := {d with qc := {qc with signature := 72}}
  let calls := [(i,d),(j,d),(i,wrong),(i,d),(j,d)]
  count o .metadata (.prepared false) calls = 1 ∧
  count o .state (.prepared false) calls = 1 ∧
  count o .notifications (.prepared false) calls = 1 ∧
  (commit o (.prepared true) j d).reply = .deferred r ∧
  (commit o .pending i wrong).reply = .retryable ∧
  (commit {o with committed := 35} .pending i d).reply = .retryable ∧
  (commit o .pending {i with archive := {a with tip := some (9,58)}} d).phase = .pending ∧
  (commit o .pending i d).reply = .ok 7 ∧
  (commit {o with committed := 35} (.prepared true) i d).phase = .recovery ∧
  (commit {o with frame := {f with cert := some {c with pool := some 2}}}
    (.prepared false) i d).phase = .recovery ∧
  (commit o .recovery i d).reply = .recoveryRequired

example : publicationControls := by
  exact ⟨rfl,rfl,rfl,rfl,rfl,rfl,rfl,rfl,rfl,rfl,rfl⟩

def rustRules : List (String × String) := [
  ("executorAdmission", r#"fn require_body_admission(
    body: &AvailableBody,
    budget: &iroha_allocation::AllocationBudget,
) -> Result<(), PublicationError> {
    if !body.admitted_to(budget) {
        return Err(PublicationError::RecoveryRequired(
            "available body belongs to another State pool".into(),
        ));
    }
    Ok(())
}"#),
  ("executorCall", r#"fn call<T>(&self, request: impl FnOnce(mpsc::SyncSender<T>) -> Request) -> Option<T> {
        let (tx, rx) = mpsc::sync_channel(1);
        self.requests.as_ref()?.send(request(tx)).ok()?;
        rx.recv().ok()
    }"#),
  ("executorCommit", r#"fn commit(
        &mut self,
        block: &AvailableBody,
        commit_qc: &Qc,
    ) -> Result<AppliedConfig, PublicationError> {
        require_body_admission(block, &self.execution_budget)?;

        self.call(|reply| Request::Commit(block.clone(), commit_qc.clone(), reply))
            .unwrap_or_else(|| {
                Err(PublicationError::RecoveryRequired(
                    "executor thread stopped".into(),
                ))
            })
    }"#),
  ("executorPending", r#"fn matches(&self, live: Option<&Live<'_>>, block: &AvailableBody, qc: &Qc) -> bool {
        live.is_some_and(|live| {
            live.header == *block.header()
                && live.availability == *block.availability()
                && live.source == *block.source()
                && matches!(&live.phase, PublicationPhase::Published { staged, qc: original, .. }
                    if original == qc && iroha_data_model::block::SharedSignedBlock::ptr_eq(
                        &self.event_block, &staged.executed))
        })
    }"#),
  ("executorWorkerCommit", r#"fn commit(
        &mut self,
        block: &AvailableBody,
        qc: &Qc,
    ) -> Result<AppliedConfig, PublicationError> {
        self.commit_with(block, qc, StateBlock::try_publish_with_queue_fees)
    }"#),
  ("executorCommitWith", r#"fn commit_with(
        &mut self,
        block: &AvailableBody,
        qc: &Qc,
        publish: impl FnOnce(
            &mut StateBlock<'s>,
            Option<(&Queue, &[iroha_crypto::HashOf<TransactionEntrypoint>])>,
        ) -> crate::state::StatePublicationOutcome,
    ) -> Result<AppliedConfig, PublicationError> {
        if let Some(reason) = &self.recovery {
            return Err(PublicationError::RecoveryRequired(reason.clone()));
        }

        match catch_unwind(AssertUnwindSafe(|| self.commit_inner(block, qc, publish))) {
            Ok(Err(error)) if self.recovery.is_some() => {
                let reason = match error {
                    PublicationError::RecoveryRequired(reason) => reason,
                    other => format!("publication requires recovery: {other}"),
                };
                self.recovery = Some(reason.clone());
                Err(PublicationError::RecoveryRequired(reason))
            }
            Ok(result) => result,
            Err(_) => {
                let reason = "publication panicked; recovery required".to_owned();
                self.recovery = Some(reason.clone());
                Err(PublicationError::RecoveryRequired(reason))
            }
        }
    }"#),
  ("executorCommitInner", r#"fn commit_inner(
        &mut self,
        block: &AvailableBody,
        qc: &Qc,
        publish: impl FnOnce(
            &mut StateBlock<'s>,
            Option<(&Queue, &[iroha_crypto::HashOf<TransactionEntrypoint>])>,
        ) -> crate::state::StatePublicationOutcome,
    ) -> Result<AppliedConfig, PublicationError> {
        if let Some(pending) = &self.pending_commit {
            if !pending.matches(self.live.as_ref(), block, qc) {
                return Err("another committed decision is awaiting archive capture".into());
            }
            return self.finish_commit();
        }
        let live = self
            .live
            .as_mut()
            .ok_or("commit without its prepared overlay")?;
        if live.block_hash != qc.block_hash
            || live.result != qc.result
            || live.header != *block.header()
            || live.availability != *block.availability()
            || live.source != *block.source()
        {
            return Err("commit differs from its original prepared execution".into());
        }
        match &live.phase {
            PublicationPhase::Published { qc: original, .. } if original == qc => {
                return Ok(live.applied_config.clone());
            }
            PublicationPhase::Prepared { qc: original, .. } if original == qc => {}
            _ => return Err("commit without its exact prepared certificate".into()),
        }
        let PublicationPhase::Prepared {
            hashes,
            committed,
            staged,
            state_events,
            ..
        } = &mut live.phase
        else {
            unreachable!("checked prepared phase")
        };
        if !cfg!(all(test, sumeragi_core_mutation = "HC62"))
            && (!iroha_data_model::block::SharedSignedBlock::ptr_eq(
                committed.shared(),
                &staged.executed,
            ) || !staged
                .executed
                .belongs_to(&self.state.ivm_execution_budget()))
        {
            self.recovery = Some("prepared block lost original shared execution custody".into());
            return Err("prepared block lost original shared execution custody".into());
        }
        let certificate = staged
            .executed
            .commit_certificate()
            .ok_or("prepared frame lost its certificate")?;
        if !certificate.admitted_to(&self.state.ivm_execution_budget()) {
            self.recovery = Some("prepared certificate lost its original pool custody".into());
            return Err("prepared certificate lost its original pool custody".into());
        }
        let overlay = live
            .overlay
            .as_mut()
            .ok_or("prepared publication lost its original overlay")?;
        // A startup execution may predate Queue attachment. Capture its first attached
        // owner before metadata finalization and retain it until archive completion.
        if (state_events.is_none() && live.publication_queue.is_none())
            || cfg!(all(test, sumeragi_core_mutation = "HC871"))
        {
            live.publication_queue.clone_from(&self.queue);
        }
        if state_events.is_none() {
            // A normal authorization refusal retains the same original and can retry
            // after append. Metadata finalization itself is one-shot and may unwind.
            let native_execution = NativeExecutionAuthorization {
                telemetry_origin: live
                    .telemetry_origin
                    .expect("original prepared telemetry origin"),
                state: std::ptr::from_ref(self.state) as usize,
                tip: crate::state::native_execution_tip::NativeExecutionTipRecord {
                    root_scope: self.context.root_scope,
                    height: live.header.height,
                    creation_time_ms: u64::try_from(
                        committed.as_ref().header().creation_time().as_millis(),
                    )
                    .expect("block creation time fits u64"),
                    iroha_hash: committed.as_ref().hash(),
                    core_hash: live.block_hash.0,
                    result: live.result.0,
                },
                parent: Some((live.header.parent_hash, live.header.parent_result)),
            };
            overlay.authorize_captured_output_publication(
                committed,
                live.witness.as_ref().ok_or_else(|| {
                    PublicationError::RecoveryRequired(
                        "original witness disappeared before publication".into(),
                    )
                })?,
                certificate,
                native_execution,
                self.context.staging.appended_identity(staged),
            )?;
            self.recovery =
                Some("finalizing original metadata; recovery required on failure".into());
            *state_events = Some(
                overlay
                    .apply_without_execution_with_sumeragi_commit(
                        committed,
                        certificate,
                        std::mem::take(&mut live.committee),
                    )
                    .map_err(|error| error.to_string())?,
            );
        }
        self.recovery = Some("publishing original State; recovery required on failure".into());
        let fees = live
            .publication_queue
            .as_deref()
            .map(|queue| (queue, hashes.as_slice()));
        match publish(overlay, fees) {
            crate::state::StatePublicationOutcome::Published => {}
            crate::state::StatePublicationOutcome::Deferred(reason) => {
                let error = publication::original_refusal(reason);
                if !error.is_recovery_required() {
                    self.recovery = None;
                }
                return Err(error);
            }
            crate::state::StatePublicationOutcome::RecoveryRequired(reason) => {
                return Err(publication::original_recovery(reason));
            }
        }
        let state_events = state_events
            .take()
            .expect("original finalized State events");
        // Retire only after the complete original State and its retained post-effects
        // have published. State's Drop releases siblings before refunds and notices.
        drop(live.overlay.take().expect("original published overlay"));
        let PublicationPhase::Prepared {
            hashes,
            committed,
            staged,
            prepared_wire,
            qc,
            ..
        } = std::mem::replace(&mut live.phase, PublicationPhase::Consuming)
        else {
            unreachable!("original prepared owner")
        };
        self.pending_commit = Some(PendingCommit {
            event_block: committed.shared().clone(),
            telemetry_origin: live
                .telemetry_origin
                .expect("original prepared telemetry origin"),
            native_contexts: live
                .native_contexts
                .take()
                .expect("original preapply context projection"),
            state_hash: committed.as_ref().hash(),
            queue: live.publication_queue.take(),
            hashes,
            events: std::mem::take(&mut live.events),
            state_events,
        });
        live.phase = PublicationPhase::Published {
            staged,
            prepared_wire,
            qc,
        };
        self.recovery = None;
        self.finish_commit()
    }"#),
  ("executorFinish", r#"fn finish_commit(&mut self) -> Result<AppliedConfig, PublicationError> {
        let pending = self
            .pending_commit
            .as_ref()
            .ok_or_else(|| "no committed decision is awaiting completion".to_owned())?;
        let live = self
            .live
            .as_ref()
            .expect("published execution pinned by pending commit");
        let height = live.height;
        let block_hash = live.block_hash;
        let capture = (|| -> Result<(), PublicationError> {
            let view = self.state.view();
            let current = u64::try_from(view.height()).map_err(|_| "State height exceeds u64")?;
            if current != height || view.latest_block_hash() != Some(pending.state_hash) {
                return Err("State changed while committed archive capture was pending".into());
            }
            // The context precedes the proof transport that refers to it; one flush then makes
            // both durable before this height completes.
            iroha_fs::durable_commit(
                || -> Result<(), PublicationError> {
                    self.context
                        .native_context_archive
                        .publish(&pending.native_contexts)
                        .map_err(|error| {
                            // The complete original projection was already admitted before State
                            // publication. This path borrows those bytes and performs only namespace
                            // and immutable I/O checks; it has no allocation release source to invent.
                            if self
                                .context
                                .native_context_archive
                                .retains_isolated_fastpq_source()
                            {
                                PublicationError::Deferred(
                                    super::driver::traits::PublicationDeferral::IsolatedSourceTransport(
                                        error,
                                    ),
                                )
                            } else {
                                PublicationError::from(format!(
                                    "original native context archive publication failed: {error}"
                                ))
                            }
                        })?;
                    // Startup replay re-derives already certified history: its optional proof transport
                    // was captured, or refused, by forward execution. Only an isolated FASTPQ replay
                    // exists to produce that transport.
                    let transport = pending.telemetry_origin
                        != CommitTelemetryOrigin::HistoricalReplay
                        || self
                            .context
                            .native_context_archive
                            .retains_isolated_fastpq_source();
                    if transport
                        && let Err(error) = self
                            .context
                            .native_context_archive
                            .publish_fastpq_source(self.state.kura(), &pending.native_contexts)
                    {
                        if self
                            .context
                            .native_context_archive
                            .retains_isolated_fastpq_source()
                        {
                            // PendingCommit retains the exact original charged tape. Only
                            // this isolated destination may defer its local completion.
                            return Err(PublicationError::Deferred(
                                super::driver::traits::PublicationDeferral::IsolatedSourceTransport(
                                    error,
                                ),
                            ));
                        }
                        // Optional proof transport cannot strand mandatory native publication.
                        // Missing transport remains unresolved at this exact certified source;
                        // no outbox cursor or proof acknowledgement is emitted here.
                        iroha_logger::warn!(%error, height, "FASTPQ source transport remains unresolved");
                    }
                    Ok(())
                },
                |error| {
                    PublicationError::from(format!(
                        "committed native context flush failed: {error}"
                    ))
                },
            )?;
            if let Some(archives) = &self.archives {
                archives.capture(&view)?;
            }
            Ok(())
        })();
        capture?;
        let next = live.applied_config.clone();
        let pending = self
            .pending_commit
            .take()
            .ok_or_else(|| "committed completion disappeared".to_owned())?;
        self.completed_replay = None;
        self.applied = (height, block_hash);
        self.cancel_proposal_reads();
        self.proposal_decode = None;
        self.assembly_parent_service = None;
        self.context
            .applied_watch
            .publish(height, pending.state_hash);
        self.results
            .retain(|_, (source, _)| source.height() > height);
        if let Some(queue) = &pending.queue {
            queue.remove_committed_hashes_with_state(
                pending.hashes.as_slice().iter().copied(),
                self.state,
            );
        }
        self.admit_scheduled(height.saturating_add(1));
        self.admit_scheduled(height.saturating_add(2));
        self.state.publish_c10_event_block(pending.event_block);
        for event in pending.events.into_iter().chain(pending.state_events) {
            let _ = self.context.events.send(event);
        }
        Ok(next)
    }"#),
  ("executorDispatch", r#"Request::Commit(block, qc, reply) => {
                let _ = reply.send(self.commit(&block, &qc));
            }"#)]

end Sumeragi.ExecutorPublication
