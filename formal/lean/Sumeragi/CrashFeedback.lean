import Sumeragi.CrashApplication
import Sumeragi.NodeApplication

/-! The fresh global append, the marker selected at the next writable open,
and the restored applied watermark refer to the same worker job. Stable
media, the authenticated base image, successful historical execution and
the resumed scheduler's initialization are cross-process observations. -/
namespace Sumeragi.CrashFeedback
open NativeApply CertifiedStore KuraDurability CrashApplication
open CommitApply (Head)

def block (x : Session) (job : Head) : CrashApplication.Block :=
  ⟨x.bodyOf job.body,job.qc,x.frame.headerHash⟩

/-- Marker bytes made observable by this publication. An ordinary successful
write has the encoded frame marker. Error recovery has a separately read and
resynchronized marker. -/
def writtenMarker (f : Frame) (io : AppendIO) : Publication → Option Marker
  | .acknowledged => if io.marker.writeOk then some f.marker else none
  | .exactReadback => io.marker.confirmed

/-- No intervening writer, corruption or rollback between this receipt and
the marker selected on this open. Failed append attempts impose no condition. -/
def Stable (x : Session) (i : CrashApplication.Inputs) : Prop :=
  ∀ p, x.disk.receipt x.frame = some (.appended p) →
    writtenMarker (diskFrame x.frame) (x.disk.attempt x.frame).appendIO p = some i.reopened.marker

theorem confirmedFrame {x : Session} {i : CrashApplication.Inputs} {p : Publication}
    (receipt : x.disk.receipt x.frame = some (.appended p))
    (stable : Stable x i) (opened : (KuraReopen.run i.reopened (KuraReopen.program i.path)).2 = true) :
    i.reopened.marker = (diskFrame x.frame).marker ∧
    i.reopened.observation.confirmed = some (diskFrame x.frame).marker ∧
    KuraReopen.Confirmed i.reopened := by
  obtain ⟨_,_,_,stored⟩ := KuraDurability.store_appended_next receipt
  have chosen := stable _ receipt
  have reopened := ((KuraReopen.success_iff ..).mp opened).1
  cases p with
  | acknowledged =>
    obtain ⟨_,renamed,file,dir,bytes,ack⟩ := persist_acknowledged stored
    simp only [writtenMarker,MarkerIO.writeOk,renamed,file,dir,bytes,ack,Bool.and_self,
      if_true,Option.some.injEq] at chosen
    exact ⟨chosen.symm,chosen ▸ reopened.2.2,reopened⟩
  | exactReadback =>
    have observed := (KuraReopen.recoveredTip i.reopened i.path stored chosen opened).2.2.1
    exact ⟨Option.some.inj (reopened.2.2.symm.trans observed),observed,reopened⟩

/-- The retry prefix and final retired historical call for this block. The
reader returns the same immutable block and the interpreter recomputes the
certified result. A checkpoint writer completes its post-block step. -/
structure ReplayService (i : CrashApplication.Inputs) (atHeight : Nat) (b : CrashApplication.Block) where
  read : i.read atHeight = some b
  worker : Session
  historical : worker.preparation.origin = true
  fresh : ExecutorPrepare.Fresh worker.preparation worker.initial b.body b.qc
    worker.live worker.certificate
  pool : worker.publication.pool = worker.preparation.pool
  authorized : worker.publication.authorizationError = none
  finalized : worker.publication.finalizedOk = true
  visible : worker.publication.visibility = .published
  captured : ExecutorPublication.Captured (worker.owner b.qc) worker.publication.archive
  before : List Call
  after : List Call
  attempts : i.attempts b = before ++
    completedCall b worker.preparation worker.initial (worker.owner b.qc) (.prepared false)
      worker.publication true :: after
  retries : ∀ c ∈ before, retryable i.writer c
  checkpoint : i.writer = true → i.afterBlock atHeight = true

theorem ReplayService.served {i height b} (r : ReplayService i height b) :
    i.read height = some b ∧ calls b i.writer (i.attempts b) = true ∧
    (i.writer = true → i.afterBlock height = true) := by
  refine ⟨r.read,(calls_iff ..).mpr ⟨r.before,r.after,?_,r.retries⟩,r.checkpoint⟩
  rw [r.attempts]
  let w := r.worker
  have matched : ExecutorPublication.liveMatches (w.owner b.qc)
      (ExecutorPublication.decision b.body b.qc) = true := by
    simp [w,ExecutorPublication.liveMatches,Session.owner,ExecutorPublication.decision,
      r.fresh.hash,r.fresh.result,r.fresh.header,r.fresh.availability,r.fresh.source]
  have custody : ExecutorPublication.Custody (w.owner b.qc) w.publication := by
    refine ⟨rfl,?_,⟨w.certificate,rfl,?_⟩,Option.isSome_iff_ne_none.mpr r.fresh.overlay⟩
    · simp [w,Session.owner,Session.frame,ExecutorPrepare.frame,r.pool]
    · simpa [w,r.pool] using r.fresh.pool
  have metadata : ExecutorPublication.Metadata (w.owner b.qc) w.publication false :=
    Or.inr ⟨Option.isSome_iff_ne_none.mpr r.fresh.witness,r.authorized,r.finalized⟩
  have same := matched
  simp [ExecutorPublication.liveMatches] at same
  have published := (ExecutorPublication.commit_iff (w.owner b.qc) (.prepared false)
    w.publication _ w.config).mpr ⟨same.2,rfl,matched,custody,metadata,r.visible,r.captured⟩
  simp [w] at published
  have original : {r.worker.preparation with origin := true} = r.worker.preparation := by
    rw [← r.historical]
  simp [completedCall,original,(ExecutorPrepare.freshProgress r.fresh).1,published]

/-- A crash may reopen the prior marker after the worker prepared its job
and even after unsuccessful append attempts. The restored anchor needs no
historical calls for this slot. -/
theorem beforeMarker {x : Session} {job : Head} (i : CrashApplication.Inputs) (base : Anchor)
    (fresh : ExecutorPrepare.Fresh x.preparation x.initial (x.bodyOf job.body) job.qc
      x.live x.certificate)
    (waiting : Waiting backoff x.store.tip job tail x.bodyOf x.calls cursor)
    (opened : Admitted i) (anchor : base.height = x.store.tip.toNat)
    (genesis : 1 ≤ base.height) (room : base.height+1 < 2^64-1)
    (old : i.reopened.marker.count = x.store.tip.toNat) :
    CommitApply.Trace backoff x.store.tip job .prepared cursor [.checked job] ∧
    recover i base = some base.blocks ∧ CrashApplication.length base.height i.reopened.marker.count = 0 := by
  have checked := (waiting.retained (ExecutorPrepare.freshProgress fresh).1).1
  have count := old.trans anchor.symm
  have cut := acrossCut .priorMarker false base (block x job) opened genesis room
    (by simpa [onDisk] using count) (by simp [onDisk]) (by simp [missing])
  refine ⟨checked,by simpa [image,onDisk] using cut.1,?_⟩
  unfold CrashApplication.length first
  omega

/-- Every post-append cut recovers the staged frame and the original certified
body and QC. An old State image triggers one logical replay. A saved image
already containing this block takes the empty replay range. -/
structure Recovered (i : CrashApplication.Inputs) (point : CrashApplication.Cut) (saved : Bool)
    (base : Anchor) (x : Session) (job : Head) : Prop where
  receipt : ∃ p, x.disk.receipt x.frame = some (.appended p)
  opened : KuraReopen.Confirmed i.reopened
  frameMarker : i.reopened.observation.confirmed = some (diskFrame x.frame).marker
  count : i.reopened.marker.count = base.height+1
  tip : i.reopened.marker.tip = some x.frame.headerHash
  replay : recover i (image point saved base (block x job)) = some (base.blocks ++ [block x job])
  stale : ∀ (state : AppliedNotice.State), state.applied.toNat = base.base + (base.blocks ++ [block x job]).length →
    ∀ event : AppliedNotice.Event, event.height.toNat ≤ i.reopened.marker.count →
      ∀ headers valid, AppliedNotice.consume headers valid state event = none

theorem acrossDurable {x : Session} {job : Head} {i : CrashApplication.Inputs}
    {point : CrashApplication.Cut} (past : point ≠ .priorMarker) (saved : Bool) (base : Anchor)
    (ok : Ready x job) (auth : KuraAppend.Authenticated x.store (x.bodyOf job.body) job.qc)
    (journal : JournalReady x.disk x.frame)
    (waiting : Waiting backoff x.store.tip job tail x.bodyOf x.calls cursor)
    (due : CommitApply.ready cursor now release = true)
    (stable : Stable x i) (opened : Admitted i)
    (anchor : base.height = x.store.tip.toNat) (genesis : 1 ≤ base.height)
    (room : base.height+1 < 2^64-1)
    (service : block x job ∈ missing point saved (block x job) →
      ReplayService i (base.height+1) (block x job)) :
    CommitWorker.run x.calls job .append = .appended true none ∧
    CommitApply.Trace backoff x.store.tip job .appended {tail} [.checked job,.durable job] ∧
    Recovered i point saved base x job := by
  obtain ⟨_,append,trace⟩ := ArchiveRetry.durable ok auth journal waiting due
  obtain ⟨p,receipt⟩ := journal.receipt
  obtain ⟨selected,observed,confirmed⟩ := confirmedFrame receipt stable opened.1
  have frameHeight : x.frame.height.toNat = base.height+1 := by
    rw [ok.inputs.height,← ok.next,anchor]
  have count : i.reopened.marker.count = base.height+1 :=
    (congrArg Marker.count selected).trans frameHeight
  have tip : i.reopened.marker.tip = some x.frame.headerHash := congrArg Marker.tip selected
  have disk : onDisk point (block x job) = [block x job] := by cases point <;> simp_all [onDisk]
  have replay := (acrossCut point saved base (block x job) opened genesis room
    (by simpa [disk] using count) (fun _ => tip) (fun h => (service h).served)).1
  rw [disk] at replay
  refine ⟨append,trace,⟨⟨p,receipt⟩,confirmed,observed,count,tip,replay,?_⟩⟩
  intro state init event older headers valid
  apply priorNoticeRefused replay _ _ event older
  · cases point <;> cases saved <;> simp_all [image,Anchor.height] <;> omega
  · cases point <;> cases saved <;> simpa [image] using init

/-- Capture refusal is a real visible-before-notified cut. The same worker
has reached State visibility, retained its head and emitted no event when
the process stops. Its durable block is recovered from either saved image. -/
theorem visiblePending {x : Session} {job : Head} {i : CrashApplication.Inputs}
    (saved : Bool) (base : Anchor) (ok : Ready x job)
    (auth : KuraAppend.Authenticated x.store (x.bodyOf job.body) job.qc)
    (journal : JournalReady x.disk x.frame)
    (waiting : Waiting backoff x.store.tip job tail x.bodyOf x.calls cursor)
    (due : CommitApply.ready cursor now release = true)
    (blocked : ExecutorPublication.capture (x.owner job.qc) early = some (ArchiveRetry.failure reason))
    (stable : Stable x i) (opened : Admitted i)
    (anchor : base.height = x.store.tip.toNat) (genesis : 1 ≤ base.height)
    (room : base.height+1 < 2^64-1)
    (service : block x job ∈ missing .visible saved (block x job) →
      ReplayService i (base.height+1) (block x job)) :
    let send := CommitApply.start job .appended {tail} now release true
    let refused := CommitApply.complete backoff x.store.tip job .appended send.1 now
      (CommitWorker.run (ArchiveRetry.initialCalls x job early) job .publish)
    (ExecutorPublication.commit (x.owner job.qc) (.prepared false) (ArchiveRetry.first x early)
      (ExecutorPublication.decision (x.bodyOf job.body) job.qc)).visible = true ∧
    refused.event = none ∧ CommitApply.liveQueue job refused.phase refused.cursor = job :: tail ∧
    CommitApply.Trace backoff x.store.tip job .reprepare (ArchiveRetry.paused backoff tail now reason)
      [.checked job,.durable job] ∧ Recovered i .visible saved base x job := by
  obtain ⟨_,trace,restored⟩ := acrossDurable (point := .visible) (by decide) saved base
    ok auth journal waiting due stable opened anchor genesis room service
  have effects := ArchiveRetry.effects ok blocked
  have admitted := ok.execution.admitted
  have failed : (ArchiveRetry.initialCalls x job early).publish job = (ArchiveRetry.failure reason).reply := by
    change ExecutorPublication.publish _ _ _ _ _ _ = _
    unfold ExecutorPublication.publish
    rw [effects.visible]
    simp [ArchiveRetry.first,ok.pool,admitted.1,admitted.2]
  have answer : CommitWorker.run (ArchiveRetry.initialCalls x job early) job .publish =
      .retry .publish reason := by
    unfold CommitWorker.run
    rw [failed]
    cases reason <;> rfl
  have paused : CommitApply.Trace backoff x.store.tip job .reprepare
      (ArchiveRetry.paused backoff tail now reason) [.checked job,.durable job] :=
    (trace.step (.poll now release true)).step (.done now (.retry .publish reason))
  dsimp only
  rw [effects.visible,answer]
  exact ⟨rfl,rfl,rfl,paused,restored⟩

open CertifiedApply NodeApplication
variable {c : Committee} {h : History c} {d : VotePoolAgreement.Domain}
  {f : VoteAuthentication.Formation h d} {s : Site f} {a : Available s} {site : AtSite s}
  {x : Session}

/-- The selected driver event carries the same height as the recovered
frame. Re-delivering that specific previously accepted occurrence after
restart cannot cause another Core write, for any header view and configuration validator
used by the restarted Core. -/
theorem notified {i : CrashApplication.Inputs} (w : Service a site x)
    (v : Projection a x.config site.live)
    (original : (x.bodyOf a.body.bodyId).head f.qc = head a.item)
    (saved : Bool) (base : Anchor) (stable : Stable x i) (opened : Admitted i)
    (anchor : base.height = x.store.tip.toNat) (genesis : 1 ≤ base.height)
    (room : base.height+1 < 2^64-1)
    (service : block x (head a.item) ∈ missing .notified saved (block x (head a.item)) →
      ReplayService i (base.height+1) (block x (head a.item))) :
    Completed w v ∧ Recovered i .notified saved base x (head a.item) ∧
    ∃ cursor j, (completion w cursor).event = some (CommitApply.appliedEvent (head a.item) x.config) ∧
      selected w cursor j = some (.notice (CommitApply.appliedEvent (head a.item) x.config)) ∧
      (∀ (state : AppliedNotice.State), state.applied.toNat =
          base.base + (base.blocks ++ [block x (head a.item)]).length →
        ∀ headers valid, (readNotice v.decode (selected w cursor j)).bind
          (AppliedNotice.consume headers valid state) = none) := by
  have done := complete w v original
  have pool := w.ok.pool.symm.trans w.ok.storagePool
  have auth := StoreAuthority.authenticated f w.historical w.ok.execution.bound
    (by rw [← pool]; exact w.ok.execution.admitted)
  have restored := (acrossDurable (point := .notified) (by decide) saved base w.ok auth w.journal
    w.waiting w.appendDue stable opened anchor genesis room service).2.2
  obtain ⟨cursor,j,_,emit,_,_,picked,read,_⟩ := done.delivered
  refine ⟨done,restored,cursor,j,emit,picked,?_⟩
  intro state init headers valid
  rw [read,Option.bind_some]
  apply restored.stale state init _ _ headers valid
  change a.body.height.toNat ≤ _
  have same := congrArg CommitApply.Head.height original
  change (x.bodyOf a.body.bodyId).header.height = a.body.height at same
  rw [restored.count,anchor,← same]
  exact Nat.le_of_eq w.ok.next.symm

end Sumeragi.CrashFeedback
