import Sumeragi.NativeApply

/-! Global archive refusal after State visibility. The session records the
eventual archive observations. Each earlier capture has its own observation.
Calls return normally, retain the same owner and deliver their replies.
The retry observes release or the backoff deadline and receives worker service. -/
namespace Sumeragi.ArchiveRetry

open CommitApply NativeApply

def failure : Option Refusal → ExecutorPublication.Failure
  | none => .retry
  | some r => .deferred r

def first (x : Session) (early : ExecutorPublication.Archive) :=
  {x.publication with archive := early}

/-- The pending projection is built from the same decision that became
visible. The live slot has retired the overlay and retains its published QC. -/
def pending (x : Session) (h : Head) : ExecutorPrepare.State :=
  let o := x.owner h.qc
  let d := o.original
  ⟨false,some ⟨o.committed,o.historical⟩,
    some {x.live with overlay := none, origin := some o.historical,
                      phase := .ready d.qc o.frame true}⟩

def initialCalls (x : Session) (h : Head) (early : ExecutorPublication.Archive) :=
  ExecutorPublication.application x.calls x.bodyOf (x.owner h.qc) (.prepared false) (first x early) true

def retryCalls (x : Session) (h : Head) :=
  ExecutorPrepare.application
    (ExecutorPublication.application x.calls x.bodyOf (x.owner h.qc) .pending x.publication true)
    x.bodyOf x.preparation (pending x h)

/-- Both publication calls use one visible execution. Repreparation neither
executes nor stages a frame. The final capture only releases notifications. -/
structure Effects (x : Session) (h : Head) (early : ExecutorPublication.Archive)
    (reason : Option Refusal) : Prop where
  visible : ExecutorPublication.commit (x.owner h.qc) (.prepared false) (first x early)
    (ExecutorPublication.decision (x.bodyOf h.body) h.qc) =
    {phase := .pending,reply := (failure reason).reply,finalized := true,visible := true}
  retained : ExecutorPrepare.prepare x.preparation (pending x h) (x.bodyOf h.body) h.qc =
    {reply := .ok (some h.qc.fields.value.result), live := (pending x h).live}
  finished : ExecutorPublication.commit (x.owner h.qc) .pending x.publication
    (ExecutorPublication.decision (x.bodyOf h.body) h.qc) =
    {phase := .published,reply := .ok x.config,notified := true}

theorem effects {x h early reason} (ok : Ready x h)
    (blocked : ExecutorPublication.capture (x.owner h.qc) early = some (failure reason)) :
    Effects x h early reason := by
  have same : (x.owner h.qc).original = ExecutorPublication.decision (x.bodyOf h.body) h.qc := by
    have matched := ok.matched
    simp [ExecutorPublication.liveMatches] at matched
    exact matched.2
  have held := ExecutorPublication.custodyOfStaged (x.staged h) (x.bodyOf h.body)
    h.qc (x.owner h.qc) (first x early) ok.stage ok.storagePool rfl
    (Option.isSome_iff_ne_none.mpr ok.execution.overlay)
  have metadata : ExecutorPublication.Metadata (x.owner h.qc) (first x early) false :=
    Or.inr ⟨Option.isSome_iff_ne_none.mpr ok.execution.witness,ok.authorized,ok.finalized⟩
  have matched := ok.matched
  rw [← same] at matched
  obtain ⟨visible,_,finished,_⟩ := ExecutorPublication.archiveRetry (x.owner h.qc)
    (first x early) x.publication false (failure reason) matched held metadata ok.visible blocked ok.captured
  rw [visible] at finished
  refine ⟨same ▸ visible,?_,same ▸ finished⟩
  unfold pending
  dsimp only
  rw [ExecutorPrepare.pendingRetry _ _ _ _ _ ok.execution.admitted]
  simp [ExecutorPrepare.pendingMatches,ExecutorPrepare.sameBody,Session.owner,ok.execution.header,
    ok.execution.availability,ok.execution.source]

private theorem replies {x h early reason} (ok : Ready x h) (e : Effects x h early reason) :
    CommitWorker.run (initialCalls x h early) h .publish = .retry .publish reason ∧
    CommitWorker.run (retryCalls x h) h .prepare = .prepared (some h.qc.fields.value.result) ∧
    CommitWorker.run (retryCalls x h) h .publish = .published x.config := by
  have admitted : (x.bodyOf h.body).availabilityPool = some x.publication.pool ∧
      (x.bodyOf h.body).payloadPool = some x.publication.pool := by
    rw [ok.pool]
    exact ok.execution.admitted
  have refused : (initialCalls x h early).publish h = (failure reason).reply := by
    change ExecutorPublication.publish _ _ _ _ _ _ = _
    unfold ExecutorPublication.publish
    rw [e.visible]
    simp [first,admitted.1,admitted.2]
  refine ⟨?_,(CommitWorker.prepared_iff ..).mpr ?_,(CommitWorker.published_iff ..).mpr ?_⟩
  · unfold CommitWorker.run
    rw [refused]
    cases reason <;> rfl
  · exact congrArg ExecutorPrepare.Result.reply e.retained
  · change ExecutorPublication.publish _ _ _ _ _ _ = _
    unfold ExecutorPublication.publish
    rw [e.finished]
    simp [admitted.1,admitted.2]

/-- The driver keeps the failure count across successful repreparations.
Every subsequent refusal gets its own release source or saturating deadline. -/
def pauseAgain (b : DriverPersistence.Backoff) (tail : List Head) (failures : Nat)
    (now : UInt64) (reason : Option Refusal) : Cursor :=
  let count := min (2^32-1) (failures + 1)
  {tail,prepareRefusal := reason,failures := count,
   retryAt := some (min (2^64-1) (now.toNat + DriverPersistence.delay b count)),
   waitFor := reason.bind Refusal.release}

/-- Successful append cleared the previous failure count. A resource release
takes priority over the new saturating deadline. -/
def paused (b : DriverPersistence.Backoff) (tail : List Head) (now : UInt64)
    (reason : Option Refusal) : Cursor :=
  pauseAgain b tail 0 now reason

theorem waits (b tail now reason) (h : Head) (later release)
    (blocked : ready (paused b tail now reason) later release = false) :
    start h .reprepare (paused b tail now reason) later release true =
      (paused b tail now reason,none) := by
  simp [start,blocked,show (paused b tail now reason).halted = none from rfl,
    show (paused b tail now reason).busy = false from rfl]

/-- Record the dispatches and completions themselves. The two jobs after
refusal are prepare and publish, even with discards waiting. -/
def Completed (x : Session) (h : Head) (early : ExecutorPublication.Archive)
    (reason : Option Refusal) (b : DriverPersistence.Backoff) (previous : UInt64)
    (tail : List Head) (now later : UInt64) (release : Nat → Bool) : Prop :=
  let send := start h .appended {tail} now release true
  let refused := complete b previous h .appended send.1 now
    (CommitWorker.run (initialCalls x h early) h .publish)
  let check := start h refused.phase refused.cursor later release true
  let checked := complete b previous h refused.phase check.1 later
    (CommitWorker.run (retryCalls x h) h .prepare)
  let retry := start h checked.phase checked.cursor later release true
  let done := complete b previous h checked.phase retry.1 later
    (CommitWorker.run (retryCalls x h) h .publish)
  send.2 = some (.publish,h) ∧ refused.phase = .reprepare ∧
  refused.cursor = paused b tail now reason ∧ refused.event = none ∧
  liveQueue h refused.phase refused.cursor = h :: tail ∧
  check.2 = some (.prepare,h) ∧ checked.event = none ∧
  liveQueue h checked.phase checked.cursor = h :: tail ∧ retry.2 = some (.publish,h) ∧
  done.event = some (appliedEvent h x.config) ∧ liveQueue h done.phase done.cursor = tail ∧
  Trace b previous h (.applied x.config) {tail}
    [.checked h,.durable h,.checked h,.applied (appliedEvent h x.config)]

theorem resume {x h early reason b previous tail now later release}
    (ok : Ready x h) (e : Effects x h early reason)
    (stored : Trace b previous h .appended {tail} [.checked h,.durable h])
    (due : ready (paused b tail now reason) later release = true) :
    Completed x h early reason b previous tail now later release := by
  obtain ⟨refused,prepared,published⟩ := replies ok e
  have issue : start h .reprepare (paused b tail now reason) later release true =
      ({paused b tail now reason with busy := true,waitFor := none},some (.prepare,h)) := by
    simp [start,due,Phase.op,show (paused b tail now reason).halted = none from rfl,
      show (paused b tail now reason).busy = false from rfl]
  have wait : Trace b previous h .reprepare (paused b tail now reason) [.checked h,.durable h] :=
    (stored.step (.poll now release true)).step (.done now (.retry .publish reason))
  have issued : Trace b previous h .reprepare
      {paused b tail now reason with busy := true,waitFor := none} [.checked h,.durable h] := by
    simpa only [CommitApply.run,issue] using wait.step (.poll later release true)
  have rechecked : complete b previous h .reprepare
      {paused b tail now reason with busy := true,waitFor := none} later
      (.prepared (some h.qc.fields.value.result)) = ⟨.appended,.verifiedAgain,{tail,failures := 1},none⟩ := by
    simp [complete]
    rfl
  have checked : Trace b previous h .appended {tail,failures := 1}
      [.checked h,.durable h,.checked h] := by
    have step := issued.step (.done later (.prepared (some h.qc.fields.value.result)))
    rw [CommitApply.run,rechecked] at step
    exact step
  have applied := (checked.step (.poll later release true)).step (.done later (.published x.config))
  have eq : complete b previous h .appended (start h .appended {tail} now release true).1 now
      (.retry .publish reason) = ⟨.reprepare,.retryPublish,paused b tail now reason,none⟩ := rfl
  dsimp only [Completed]
  rw [refused,prepared,published,eq]
  dsimp only
  rw [issue]
  dsimp only
  rw [rechecked]
  exact ⟨rfl,rfl,rfl,rfl,rfl,rfl,rfl,rfl,rfl,rfl,rfl,applied⟩

open CertifiedApply CertifiedStore

/-- The original append may itself have been refused arbitrarily often.
The first durable completion clears those retries before publication. -/
theorem durable {x : Session} {h b previous tail cursor now release} (ok : Ready x h)
    (auth : KuraAppend.Authenticated x.store (x.bodyOf h.body) h.qc)
    (journal : JournalReady x.disk x.frame)
    (waiting : Waiting b previous h tail x.bodyOf x.calls cursor)
    (due : ready cursor now release = true) :
    (start h .prepared cursor now release true).2 = some (.append,h) ∧
    CommitWorker.run x.calls h .append = .appended true none ∧
    Trace b previous h .appended {tail} [.checked h,.durable h] := by
  obtain ⟨prepared,_,_⟩ := ExecutorPrepare.freshProgress ok.execution
  obtain ⟨t,suffix,active,idle,clean,recovery⟩ := waiting.retained prepared
  obtain ⟨p,stored⟩ := journal.receipt
  have append := (CommitWorker.durable_iff x.calls h none).mpr
    ⟨(stored_iff ..).mpr ⟨auth,Or.inr ⟨x.frame,_,ok.stage,stored⟩⟩,rfl⟩
  have issued : start h .prepared cursor now release true =
      ({cursor with busy := true,waitFor := none},some (.append,h)) := by
    simp [start,active,idle,due,Phase.op]
  have poll : Trace b previous h .prepared {cursor with busy := true,waitFor := none} [.checked h] := by
    simpa only [CommitApply.run,issued] using t.step (.poll now release true)
  refine ⟨congrArg Prod.snd issued,append,?_⟩
  have completed := poll.step (.done now (CommitWorker.run x.calls h .append))
  rw [append] at completed
  cases cursor
  simp only at suffix active idle clean recovery
  subst_vars
  exact completed

variable {c : Committee} {history : History c} {d : VotePoolAgreement.Domain}

/-- Follow a formed commit through the original append, one recoverable
capture failure, pending preparation, successful capture and Core consumption.
No worker reply is a premise. The driver services the ready polls in order. -/
theorem applied {f : VoteOrigin.Formation history d} {s : Site f}
    (a : Available s) (n : Delivery a) (x : Session)
    (historical : StoreAuthority.Historical x.store (x.bodyOf a.body.bodyId) f.qc c.members)
    (original : (x.bodyOf a.body.bodyId).head f.qc = head a.item)
    (ok : Ready x (head a.item)) (journal : JournalReady x.disk x.frame)
    (config : x.config = n.configId)
    {b tail cursor now later release early reason}
    (waiting : Waiting b n.live.applied (head a.item) tail x.bodyOf x.calls cursor)
    (appendDue : ready cursor now release = true)
    (blocked : ExecutorPublication.capture (x.owner f.qc) early = some (failure reason))
    (retryDue : ready (paused b tail now reason) later release = true) :
    (start (head a.item) .prepared cursor now release true).2 = some (.append,head a.item) ∧
    CommitWorker.run x.calls (head a.item) .append = .appended true none ∧
    Effects x (head a.item) early reason ∧
    Completed x (head a.item) early reason b n.live.applied tail now later release ∧
    notice n.decode (appliedEvent ((x.bodyOf a.body.bodyId).head f.qc) x.config) = some n.event ∧
    AppliedNotice.consume n.headers n.valid n.live n.event = some n.changes ∧
    (AppliedNotice.publish n.live n.event (some n.changes)).applied = a.body.height := by
  have pool := ok.pool.symm.trans ok.storagePool
  have auth := StoreAuthority.authenticated f historical ok.execution.bound
    (by rw [← pool]; exact ok.execution.admitted)
  obtain ⟨issued,append,trace⟩ := durable ok auth journal waiting appendDue
  have e := effects ok blocked
  refine ⟨issued,append,e,resume ok e trace retryDue,?_⟩
  rw [original,config]
  exact n.consumed

/-- Additional failed captures after the first visible refusal. Each ready
poll rechecks the pending owner. The next archive observation can change. -/
inductive PendingHistory (x : Session) (h : Head) (b : DriverPersistence.Backoff)
    (tail : List Head) : Cursor → Nat → Prop where
  | first (now : UInt64) (early : ExecutorPublication.Archive) (reason : Option Refusal)
      (blocked : ExecutorPublication.capture (x.owner h.qc) early = some (failure reason)) :
      PendingHistory x h b tail (paused b tail now reason) 0
  | again {cursor count} (prior : PendingHistory x h b tail cursor count)
      (now : UInt64) (release : Nat → Bool) (due : ready cursor now release = true)
      (archive : ExecutorPublication.Archive) (reason : Option Refusal)
      (blocked : ExecutorPublication.capture (x.owner h.qc) archive = some (failure reason)) :
      PendingHistory x h b tail (pauseAgain b tail cursor.failures now reason) (count + 1)

private def marks (h : Head) : Nat → List Mark
  | 0 => [.checked h,.durable h]
  | k+1 => marks h k ++ [.checked h]

private theorem pendingFailure {x h early reason} (ok : Ready x h)
    (blocked : ExecutorPublication.capture (x.owner h.qc) early = some (failure reason)) :
    let i := first x early
    let o := x.owner h.qc
    let d := ExecutorPublication.decision (x.bodyOf h.body) h.qc
    let worker := ExecutorPublication.application (retryCalls x h) x.bodyOf o .pending i true
    ExecutorPublication.commit o .pending i d = {phase := .pending,reply := (failure reason).reply} ∧
      CommitWorker.run worker h .publish = .retry .publish reason := by
  have matched := ok.matched
  simp [ExecutorPublication.liveMatches] at matched
  have refused : ExecutorPublication.commit (x.owner h.qc) .pending (first x early)
      (ExecutorPublication.decision (x.bodyOf h.body) h.qc) =
      {phase := .pending,reply := (failure reason).reply} := by
    rw [← matched.2]
    have shared : (x.owner h.qc).committed = (x.owner h.qc).frame.id := rfl
    simp [ExecutorPublication.commit,ExecutorPublication.finish,first,blocked,shared]
    rfl
  refine ⟨refused,?_⟩
  have reply : ExecutorPublication.publish (x.owner h.qc) .pending (first x early) true
      (x.bodyOf h.body) h.qc = (failure reason).reply := by
    unfold ExecutorPublication.publish
    rw [refused]
    simp [first,ok.pool,ok.execution.admitted.1,ok.execution.admitted.2]
  unfold CommitWorker.run ExecutorPublication.application
  dsimp only
  rw [reply]
  cases reason <;> rfl

private theorem polled {b previous h phase cursor log} (t : Trace b previous h phase cursor log)
    (now release) :
    Trace b previous h phase (start h phase cursor now release true).1 log := by
  have step := t.step (.poll now release true)
  change Trace b previous h phase (start h phase cursor now release true).1 (log ++ []) at step
  rwa [List.append_nil] at step

private theorem recheck {x : Session} {h b previous tail cursor count now release}
    (t : Trace b previous h .reprepare cursor (marks h count))
    (suffix : cursor.tail = tail) (active : cursor.halted = none) (idle : cursor.busy = false)
    (clean : cursor.appendRefusal = none) (owner : cursor.recoveryOwner = none)
    (prepared : CommitWorker.run (retryCalls x h) h .prepare = .prepared (some h.qc.fields.value.result))
    (due : ready cursor now release = true) :
    Trace b previous h .appended {tail,failures := cursor.failures} (marks h (count+1)) := by
  have issue : start h .reprepare cursor now release true =
      ({cursor with busy := true,waitFor := none},some (.prepare,h)) := by
    simp [start,Phase.op,active,idle,due]
  have poll : Trace b previous h .reprepare {cursor with busy := true,waitFor := none} (marks h count) := by
    simpa only [issue] using polled t now release
  have step := poll.step (.done now (CommitWorker.run (retryCalls x h) h .prepare))
  have checked : complete b previous h .reprepare {cursor with busy := true,waitFor := none} now
      (.prepared (some h.qc.fields.value.result)) =
      ⟨.appended,.verifiedAgain,{tail,failures := cursor.failures},none⟩ := by
    cases cursor
    simp only at suffix active idle clean owner
    subst_vars
    simp [complete]
    rfl
  rw [prepared,CommitApply.run,checked] at step
  exact step

private theorem PendingHistory.retained {x h b previous tail cursor count}
    (history : PendingHistory x h b tail cursor count) (ok : Ready x h)
    (stored : Trace b previous h .appended {tail} [.checked h,.durable h]) :
    Trace b previous h .reprepare cursor (marks h count) ∧ cursor.tail = tail ∧
    cursor.halted = none ∧ cursor.busy = false ∧ cursor.appendRefusal = none ∧
    cursor.recoveryOwner = none ∧
    CommitWorker.run (retryCalls x h) h .prepare = .prepared (some h.qc.fields.value.result) ∧
    CommitWorker.run (retryCalls x h) h .publish = .published x.config := by
  induction history with
  | first now early reason blocked =>
    obtain ⟨refused,prepared,published⟩ := replies ok (effects ok blocked)
    have step := (stored.step (.poll now (fun _ => false) true)).step
      (.done now (CommitWorker.run (initialCalls x h early) h .publish))
    rw [refused] at step
    exact ⟨step,rfl,rfl,rfl,rfl,rfl,prepared,published⟩
  | again prior now release due archive reason blocked ih =>
    obtain ⟨t,suffix,active,idle,clean,owner,prepared,published⟩ := ih
    have next := recheck t suffix active idle clean owner prepared due
    have refused := (pendingFailure ok blocked).2
    let worker := ExecutorPublication.application (retryCalls x h) x.bodyOf (x.owner h.qc)
      .pending (ArchiveRetry.first x archive) true
    have step := (polled next now release).step (.done now (CommitWorker.run worker h .publish))
    change CommitWorker.run worker h .publish = _ at refused
    rw [refused] at step
    refine ⟨?_,rfl,rfl,rfl,rfl,rfl,prepared,published⟩
    rw [← List.append_nil (marks h (_+1))]
    exact step

/-- The final enabled retry rechecks the pending owner. This prefix exposes
the actual worker reply independently of the consumer of BlockApplied. -/
theorem PendingHistory.readyToPublish {x h b previous tail cursor count later released}
    (history : PendingHistory x h b tail cursor count) (ok : Ready x h)
    (stored : Trace b previous h .appended {tail} [.checked h,.durable h])
    (due : ready cursor later released = true) :
    Trace b previous h .appended {tail,failures := cursor.failures}
      ([.checked h,.durable h] ++ List.replicate (count+1) (.checked h)) ∧
    CommitWorker.run (retryCalls x h) h .publish = .published x.config := by
  obtain ⟨t,suffix,active,idle,clean,owner,prepared,published⟩ := history.retained ok stored
  have shape (k : Nat) :
      marks h k = [.checked h,.durable h] ++ List.replicate k (.checked h) := by
    induction k with
    | zero => rfl
    | succ k ih => rw [marks,ih,List.replicate_succ',List.append_assoc]
  rw [← shape]
  exact ⟨recheck t suffix active idle clean owner prepared due,published⟩

/-- Arbitrarily many append refusals and then one or more failed archive
captures. The exact trace has one durable append, one check per capture retry,
one final notice and the original successor queue. -/
theorem appliedAfterCaptures {f : VoteOrigin.Formation history d} {s : Site f}
    (a : Available s) (n : Delivery a) (x : Session)
    (historical : StoreAuthority.Historical x.store (x.bodyOf a.body.bodyId) f.qc c.members)
    (original : (x.bodyOf a.body.bodyId).head f.qc = head a.item)
    (ok : Ready x (head a.item)) (journal : JournalReady x.disk x.frame)
    (config : x.config = n.configId)
    {b tail cursor now release pausedAt count later released}
    (waiting : Waiting b n.live.applied (head a.item) tail x.bodyOf x.calls cursor)
    (appendDue : ready cursor now release = true)
    (captures : PendingHistory x (head a.item) b tail pausedAt count)
    (due : ready pausedAt later released = true) :
    let h := head a.item
    Trace b n.live.applied h (.applied x.config) {tail}
      ([.checked h,.durable h] ++ List.replicate (count+1) (.checked h) ++ [.applied (appliedEvent h x.config)]) ∧
    notice n.decode (appliedEvent ((x.bodyOf a.body.bodyId).head f.qc) x.config) = some n.event ∧
    AppliedNotice.consume n.headers n.valid n.live n.event = some n.changes ∧
    (AppliedNotice.publish n.live n.event (some n.changes)).applied = a.body.height := by
  have pool := ok.pool.symm.trans ok.storagePool
  have auth := StoreAuthority.authenticated f historical ok.execution.bound
    (by rw [← pool]; exact ok.execution.admitted)
  obtain ⟨_,_,stored⟩ := durable ok auth journal waiting appendDue
  obtain ⟨checked,published⟩ := captures.readyToPublish ok stored due
  have done := (polled checked later released).step
    (.done later (CommitWorker.run (retryCalls x (head a.item)) (head a.item) .publish))
  rw [published] at done
  refine ⟨done,?_⟩
  rw [original,config]
  exact n.consumed

private def retryControls : Prop :=
  let clock := paused ⟨2,8⟩ [] 3 none
  let owner := paused ⟨2,8⟩ [] 3 (some ⟨16,some 24⟩)
  let capped := paused ⟨2,8⟩ [] (2^64-2) (some ⟨16,none⟩)
  ready clock 4 (fun _ => true) = false ∧
  ready clock 5 (fun _ => false) = true ∧
  ready owner 100 (fun k => k == 16) = false ∧
  ready owner 4 (fun k => k == 24) = true ∧
  capped.retryAt = some (2^64-1)

example : retryControls := by unfold retryControls; decide +kernel

end Sumeragi.ArchiveRetry
