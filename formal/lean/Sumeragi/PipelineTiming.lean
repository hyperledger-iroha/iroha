import Sumeragi.TimerCooldown

/-! Elapsed time from installation to application on a serviced execution.
All timestamps use one monotonic millisecond scale. Each delay bound is an
environment obligation for one body, file acknowledgement, older job, worker
operation or loop turn. Append and archive retries run the actual scheduler
transitions and may observe a different refusal on every attempt. -/
namespace Sumeragi.PipelineTiming

open CommitApply CertifiedApply NodeApplication NodeTiming

/-- Each interval includes waiting for eligibility, dispatch and a reply. -/
inductive Rounds {α : Type} (step : α → UInt64 → UInt64 → α → Prop) (limit : Nat) :
    α → Nat → α → Nat → Nat → Prop where
  | nil (s t) : Rounds step limit s t s t 0
  | snoc {s t p atPrev n} (prior : Rounds step limit s t p atPrev n)
      (poll reply : UInt64) {q} (order : atPrev ≤ poll.toNat ∧ poll ≤ reply)
      (within : reply.toNat ≤ atPrev + limit) (service : step p poll reply q) :
      Rounds step limit s t q reply.toNat (n+1)

theorem Rounds.elapsed {α step limit s t p u n} (run : @Rounds α step limit s t p u n) :
    u ≤ t + n*limit := by
  induction run with
  | nil => simp
  | snoc prior poll reply order within service ih => rw [Nat.succ_mul]; omega

theorem Rounds.invariant {α step limit s t p u n} (run : @Rounds α step limit s t p u n)
    (P : α → Nat → Prop) (base : P s 0)
    (preserve : ∀ {c poll reply next k}, step c poll reply next → P c k → P next (k+1)) :
    P p n := by
  induction run with
  | nil => exact base
  | snoc prior poll reply order within service ih => exact preserve service ih

def olderStep (b : DriverPersistence.Backoff) (before : UInt64 × List Head)
    (_poll _reply : UInt64) (after : UInt64 × List Head) : Prop :=
  ∃ job tail config log, before.2 = job :: tail ∧ after = (job.height,tail) ∧
    CommitApply.Trace b before.1 job (.applied config) {tail} log

theorem olderCount {b limit state start final finish count}
    (r : Rounds (olderStep b) limit state start final finish count) :
    state.2.length = count + final.2.length := by
  induction r with
  | nil => simp
  | snoc prior poll reply order within service ih =>
    obtain ⟨job,rest,_,_,front,rfl,_⟩ := service
    rw [front] at ih
    simp only [List.length_cons] at ih
    dsimp
    omega

theorem drainedPrefix {b limit prev jobs start last suffix finish count}
    (r : Rounds (olderStep b) limit (prev,jobs) start (last,suffix) finish count) :
    Drains b suffix prev jobs last := by
  have lifted := r.invariant
    (fun (st : UInt64 × List Head) _ => ∀ final, Drains b suffix st.1 st.2 final →
      Drains b suffix prev jobs final)
    (fun _ cont => cont) (by
      intro st poll reply next n hit ih final cont
      obtain ⟨job,tail,config,log,front,rfl,trace⟩ := hit
      apply ih final
      rw [front]
      exact .step trace cont)
  exact lifted last (.empty _)

def refusedAppend (b : DriverPersistence.Backoff) (tip : UInt64) (job : Head)
    (x : NativeApply.Session) (c : Cursor) (poll reply : UInt64) (next : Cursor) : Prop :=
  ∃ release env disk, ready c poll release = true ∧
    ¬CertifiedStore.Admitted env disk (x.bodyOf job.body) job.qc ∧
    next = (complete b tip job .prepared (start job .prepared c poll release true).1 reply
      (CommitWorker.run (CertifiedStore.backend env disk x.bodyOf x.calls) job .append)).cursor

theorem appendWaiting {b tip job x limit tail start cursor time n}
    (run : Rounds (refusedAppend b tip job x) limit {tail} start cursor time n) :
    CertifiedStore.Waiting b tip job tail x.bodyOf x.calls cursor := by
  apply run.invariant (fun cur _ => CertifiedStore.Waiting b tip job tail x.bodyOf x.calls cur) .prepared
  intro c poll reply next k service ih
  obtain ⟨release,env,disk,due,failed,rfl⟩ := service
  exact .refused ih poll reply release due env disk failed

def refusedArchive (x : NativeApply.Session) (job : Head) (b : DriverPersistence.Backoff)
    (tail : List Head) (c : Option Cursor) (poll reply : UInt64) (next : Option Cursor) : Prop :=
  ∃ archive reason, ExecutorPublication.capture (x.owner job.qc) archive = some (ArchiveRetry.failure reason) ∧
    match c with
    | none => next = some (ArchiveRetry.paused b tail reply reason)
    | some last => ∃ release, ready last poll release = true ∧ ready last reply release = true ∧
        next = some (ArchiveRetry.pauseAgain b tail last.failures reply reason)

theorem archiveHistory {x job b tail limit start cursor time n}
    (run : Rounds (refusedArchive x job b tail) limit none start cursor time n) :
    (cursor = none ∧ n = 0) ∨ ∃ c k, cursor = some c ∧ n = k+1 ∧
      ArchiveRetry.PendingHistory x job b tail c k := by
  apply run.invariant (fun cur n => (cur = none ∧ n = 0) ∨ ∃ c k, cur = some c ∧ n = k+1 ∧
    ArchiveRetry.PendingHistory x job b tail c k) (Or.inl ⟨rfl,rfl⟩)
  intro previous poll reply result n service ih
  obtain ⟨archive,reason,blocked,next⟩ := service
  rcases ih with ⟨rfl,rfl⟩ | ⟨c,k,rfl,rfl,history⟩
  · exact Or.inr ⟨_,0,next,rfl,.first reply archive reason blocked⟩
  · obtain ⟨release,_,due,rfl⟩ := next
    exact Or.inr ⟨_,k+1,rfl,rfl,.again history reply release due archive reason blocked⟩

structure Limits where
  body : Nat
  persistence : Nat
  older : Nat
  prepare : Nat
  append : Nat
  archive : Nat
  publish : Nat
  collect : Nat
  turn : Nat

def Limits.beforePoll (l : Limits) (older refusals captures : Nat) : Nat :=
  l.body + l.persistence + older*l.older + l.prepare + (refusals+1)*l.append +
    captures*l.archive + l.publish + l.collect

variable {c : Committee} {h : History c} {d : VotePoolAgreement.Domain}
  {f : VoteAuthentication.Formation h d} {s : Site f} {a : Available s}
  {p : AtSite s} {x : NativeApply.Session}

/-- External body, file and OS observations share a clock with worker replies.
The successful append poll and publication poll are the ones in the job's
worker trace. Older items and refusals are counted by their actual transitions. -/
structure Schedule (w : WorkInputs a x) (l : Limits) (ts : DriverFairness.Stream) where
  installed : Nat
  acquired : Nat
  released : Nat
  drained : Nat
  prepared : Nat
  retried : Nat
  stored : Nat
  archiveDone : Nat
  refusals : Nat
  archiveCursor : Option Cursor
  acquisition : installed ≤ acquired ∧ acquired ≤ installed + l.body
  safetyFile : acquired ≤ released ∧ released ≤ acquired + l.persistence
  prefixLength : Nat
  prefixService : Rounds (olderStep w.b) l.older
    (w.previous, before w.objects w.driver w.queued ++ head a.item :: w.tail) released
    (x.store.tip,head a.item :: w.tail) drained prefixLength
  preparation : drained ≤ prepared ∧ prepared ≤ drained + l.prepare
  appendRetries : Rounds (refusedAppend w.b x.store.tip (head a.item) x) l.append
    {tail := w.tail} prepared w.cursor retried refusals
  appendCall : retried ≤ w.now.toNat ∧ w.now.toNat ≤ stored ∧ stored ≤ retried + l.append
  archives : Rounds (refusedArchive x (head a.item) w.b w.tail) l.archive
    none stored archiveCursor archiveDone w.count
  finalReady : ∀ cur, archiveCursor = some cur → ready cur w.later w.released = true
  publication : archiveDone ≤ w.later.toNat ∧ w.later.toNat ≤ archiveDone + l.publish
  collection : w.later.toNat ≤ (ts 0).now.val ∧ (ts 0).now.val ≤ w.later.toNat + l.collect

theorem Schedule.captures {w : WorkInputs a x} {l ts} (r : Schedule w l ts) :
    WorkerEmission.Captures x (head a.item) w.b w.tail w.later w.released w.count := by
  rcases archiveHistory r.archives with ⟨_,eq⟩ | ⟨cur,k,same,eq,history⟩
  · rw [eq]; exact .first
  · rw [eq]; exact .retried history (r.finalReady _ same)

/-- Build the worker witness from the timed calls, including the observed
predecessor and suffix of every older job. -/
def Schedule.work {w : WorkInputs a x} {l ts} (r : Schedule w l ts) : Work a x :=
  {toWorkInputs := w,earlier := drainedPrefix r.prefixService,
   waiting := appendWaiting r.appendRetries,captures := r.captures}

theorem Schedule.firstPoll {w : WorkInputs a x} {l ts} (r : Schedule w l ts) :
    (ts 0).now.val ≤ r.installed +
      l.beforePoll (before w.objects w.driver w.queued).length r.refusals w.count := by
  have count := olderCount r.prefixService
  simp only [List.length_append,List.length_cons] at count
  have one := r.prefixService.elapsed
  have two := r.appendRetries.elapsed
  have three := r.archives.elapsed
  have eq : r.prefixLength = (before w.objects w.driver w.queued).length := by omega
  rw [eq] at one
  have := r.acquisition.2
  have := r.safetyFile.2
  have := r.preparation.2
  have := r.appendCall.2.2
  have := r.publication.2
  have := r.collection.2
  unfold Limits.beforePoll
  rw [Nat.succ_mul]
  omega

/-- The selected Core notice and the lower-layer traces share the original job.
Every time bound is per serviced operation, including release or backoff. -/
theorem appliedFromInstallFrequent {w : WorkInputs a x} {l ts} (r : Schedule w l ts)
    (v : Projection a x.config p.live) (original : (x.bodyOf a.body.bodyId).head f.qc = head a.item)
    (step : ∀ i, i+1 < (w.localQueue.length+1)*13 →
      (ts (i+1)).now.val ≤ (ts i).now.val + l.turn)
    (opportunities : DriverFairness.Frequent ts 13 ((w.localQueue.length+1)*13))
    (openLoop : DriverFeedback.Live (DriverFairness.first ts ((w.localQueue.length+1)*13))) :
    AppliedWithin r.work v ts (r.installed + l.beforePoll (before w.objects w.driver w.queued).length r.refusals w.count +
      ((w.localQueue.length+1)*13-1)*l.turn) := by
  exact appliedByFrequent r.work v original _ _ _ r.firstPoll step opportunities openLoop

theorem appliedFromInstall {w : WorkInputs a x} {l ts} (r : Schedule w l ts)
    (v : Projection a x.config p.live) (original : (x.bodyOf a.body.bodyId).head f.qc = head a.item)
    (step : ∀ i, i+1 < (w.localQueue.length+1)*13 →
      (ts (i+1)).now.val ≤ (ts i).now.val + l.turn)
    (service : Serviced ts ((w.localQueue.length+1)*13))
    (openLoop : DriverFeedback.Live (DriverFairness.first ts ((w.localQueue.length+1)*13))) :
    AppliedWithin r.work v ts (r.installed + l.beforePoll (before w.objects w.driver w.queued).length r.refusals w.count +
      ((w.localQueue.length+1)*13-1)*l.turn) := by
  exact appliedFromInstallFrequent r v original step service.frequent openLoop

theorem appliedFromInstallCooldown {w : WorkInputs a x} {l ts} (r : Schedule w l ts)
    (v : Projection a x.config p.live) (original : (x.bodyOf a.body.bodyId).head f.qc = head a.item)
    (step : ∀ i, i+1 < (w.localQueue.length+1)*13 →
      (ts (i+1)).now.val ≤ (ts i).now.val + l.turn)
    {served : Nat → DriverTick.Slot → Prop}
    (service : TimerCooldown.Service ts served ((w.localQueue.length+1)*13))
    (openLoop : DriverFeedback.Live (DriverFairness.first ts ((w.localQueue.length+1)*13))) :
    AppliedWithin r.work v ts (r.installed + l.beforePoll (before w.objects w.driver w.queued).length r.refusals w.count +
      ((w.localQueue.length+1)*13-1)*l.turn) := by
  exact appliedFromInstallFrequent r v original step service.frequent openLoop

/-- With all twelve slots initially due, the thirteenth turn can be the first
local opportunity. Keeping even a single slot due indefinitely prevents it. -/
private def draining (i : Nat) : DriverFeedback.Turn :=
  {now := 0, deadlines := fun k => if k ∈ DriverTick.slots.drop i then some 0 else none}

private instance (t : DriverFeedback.Turn) : Decidable (DriverFairness.free t) := by
  unfold DriverFairness.free
  infer_instance

example : (List.range 12).all (fun i => decide (¬DriverFairness.free (draining i))) = true ∧
    DriverFairness.free (draining 12) := by decide +kernel

example : ¬Serviced (fun _ => draining 11) 2 := by
  intro h
  obtain ⟨_,k,old,gone⟩ := h.tick 0 (by decide) (by decide)
  exact gone old

end Sumeragi.PipelineTiming
