import Sumeragi.StoreAuthority
import Sumeragi.ExecutorPublication

/-! A forward global commit under service of the original worker. The prepared
frame supplies both Kura's staging slot and the executor's shared handle.
The archive observes the same application header. The caller supplies native
execution, authentication, storage and publication observations at those calls. -/
namespace Sumeragi.NativeApply

open CertifiedApply CertifiedStore

structure Session where
  bodyOf : Nat → KuraAppend.Body
  preparation : ExecutorPrepare.Inputs
  initial : ExecutorPrepare.State
  live : ExecutorPrepare.Live
  certificate : KuraAppend.Certificate
  store : KuraAppend.Env
  disk : Disk
  publication : ExecutorPublication.Inputs
  config : Nat

def Session.frame (x : Session) :=
  ExecutorPrepare.frame x.preparation x.live x.certificate

def Session.prepare (x : Session) (job : CommitApply.Head) :=
  ExecutorPrepare.prepare x.preparation x.initial (x.bodyOf job.body) job.qc

def Session.staged (x : Session) (job : CommitApply.Head) : KuraAppend.Env :=
  {x.store with staging := (x.prepare job).staged.orElse (fun _ => x.store.staging)}

def Session.owner (x : Session) (qc : VotePool.QC) : ExecutorPublication.Owner :=
  { original := ⟨x.live.header,x.live.availability,x.live.source,qc⟩
    blockHash := x.live.blockHash
    result := x.live.result
    config := x.config
    committed := x.frame.id
    frame := x.frame
    overlay := x.live.overlay
    witness := x.live.witness
    historical := x.preparation.origin }

def Session.calls (x : Session) : CommitWorker.Backend where
  prepare job := (x.prepare job).reply
  append job := KuraAppend.result
    (KuraAppend.write (runtime (x.staged job) x.disk) (x.bodyOf job.body) job.qc)
  publish job := ExecutorPublication.publish (x.owner job.qc) (.prepared false)
    x.publication true (x.bodyOf job.body) job.qc

/-- Disagreement is terminal even if an older staging slot was populated.
No outcome from the encoder, disk or archive can turn this reply into append. -/
theorem divergence (x : Session) (job : CommitApply.Head)
    (executed : ExecutorPrepare.Executed x.preparation x.initial (x.bodyOf job.body) job.qc x.live)
    (different : x.live.result ≠ job.qc.fields.value.result)
    (b previous now) (c : CommitApply.Cursor) (busy : c.busy = true) :
    let failed := CommitApply.complete b previous job .fresh c now (CommitWorker.run x.calls job .prepare)
    let e := CommitApply.Event.diverged job.height job.qc.fields.value.blockHash x.live.result
    (x.staged job).staging = x.store.staging ∧ failed.event = some e ∧
      failed.cursor.halted = some e ∧
      ∀ time release discards, (CommitApply.start job failed.phase failed.cursor time release discards).2 = none := by
  have mismatch := ExecutorPrepare.mismatch executed different
  have reply : CommitWorker.run x.calls job .prepare = .prepared (some x.live.result) :=
    (CommitWorker.prepared_iff ..).mpr (by simp [Session.calls,Session.prepare,mismatch])
  dsimp only
  rw [reply]
  obtain ⟨event,halted,_⟩ := CommitApply.divergentPreparation b previous job now c busy
    (some x.live.result) (by simpa using different)
  refine ⟨by simp [Session.staged,Session.prepare,mismatch],event,halted,?_⟩
  intros
  simp [CommitApply.start,halted]

/-- The two locked height observations and the actual journal and marker
outcomes required for a new durable slot. A lost acknowledgement may recover
through the matching, resynchronized marker. -/
structure JournalReady (disk : Disk) (frame : KuraAppend.Frame) where
  first : KuraDurability.Snapshot
  second : KuraDurability.Snapshot
  firstRead : (disk.attempt frame).first = some first
  firstValid : KuraDurability.heightOk (diskFrame frame) first = true
  firstFresh : first.hashes.length < frame.height.toNat
  secondRead : (disk.attempt frame).underWriter = some second
  secondValid : KuraDurability.heightOk (diskFrame frame) second = true
  secondFresh : second.hashes.length < frame.height.toNat
  written : (disk.attempt frame).appendIO.journalsWritten = true
  synced : ∀ j, (disk.attempt frame).appendIO.syncOk j = true
  stageReady : (disk.attempt frame).appendIO.staged = true →
    (disk.attempt frame).appendIO.stageReady = true
  prepared : (disk.attempt frame).appendIO.marker.prepared = true
  recovery : (disk.attempt frame).appendIO.marker.writeOk = false →
    (disk.attempt frame).appendIO.marker.readback = some (diskFrame frame).marker ∧
    KuraDurability.confirm (diskFrame frame).marker (disk.attempt frame).appendIO.marker = true
  flushed : (disk.attempt frame).appendIO.flushOk = true
  indexed : (disk.attempt frame).appendIO.indexReadOk = true

theorem JournalReady.receipt {disk frame} (r : JournalReady disk frame) :
    ∃ p, disk.receipt frame = some (.appended p) := by
  have success : ∃ p, KuraDurability.persist (diskFrame frame) (disk.attempt frame).appendIO = some p := by
    cases ack : (disk.attempt frame).appendIO.marker.writeOk with
    | true => exact ⟨_,KuraDurability.persist_progress _ _ r.written r.synced r.stageReady
        r.prepared ack r.flushed r.indexed⟩
    | false =>
      obtain ⟨seen,confirmed⟩ := r.recovery ack
      exact ⟨_,KuraDurability.persist_recovery_progress _ _ r.written r.synced r.stageReady
        r.prepared ack seen confirmed r.flushed r.indexed⟩
  obtain ⟨p,published⟩ := success
  exact ⟨p,KuraDurability.store_append_progress _ _ _ _ _ _ _ r.firstRead r.firstValid r.firstFresh
    r.secondRead r.secondValid r.secondFresh published⟩

/-- Projections of the same execution and deterministic codec invocations.
In particular the stored QC bytes come from the encoder invoked on this QC.
The executed-wire commitment and the proposed payload have distinct encodings. -/
structure FrameInputs (x : Session) (job : CommitApply.Head) : Prop where
  height : x.frame.height = (x.bodyOf job.body).header.height
  results : x.frame.hasResults = true
  proposal : x.frame.proposalCommitmentsOk = true
  outputStructure : x.frame.outputStructureOk = true
  merkle : x.frame.outputMerkleOk = true
  header : ∀ bytes, x.preparation.encoding.header = .ok bytes →
    x.store.canonicalHeader (x.bodyOf job.body).header = some bytes
  qc : ∀ bytes, x.preparation.encoding.qc = .ok bytes → x.store.canonicalQC job.qc = some bytes
  availability : ∀ bytes, x.preparation.encoding.availability = .ok bytes →
    x.store.canonicalAvailability (x.bodyOf job.body).availability = some bytes
  digest : x.store.resultOf x.live.preimage = some x.live.result
  commitment : ∃ r len hash, x.store.decodeResult x.store.rootScope x.live.preimage = .ok r ∧
    r.headerHeight = x.frame.height ∧ r.timestamp.toNat = x.frame.timestampMs ∧
    x.frame.wireIdentity = some (len,hash) ∧ r.height = x.frame.height ∧
    r.identity = ⟨len,hash,x.frame.inputRoot,x.frame.outputRoot⟩
  payload : ∃ chunks, x.frame.proposalChunks = some chunks ∧
    (x.bodyOf job.body).payload = KuraAppend.wireVersion :: chunks.flatten

/-- Inputs for the forward path. The same immutable handles and pools must
describe every observation. Calls return normally and the owning channels
deliver their matching replies. -/
structure Ready (x : Session) (job : CommitApply.Head) : Prop where
  forward : x.preparation.origin = false
  execution : ExecutorPrepare.Fresh x.preparation x.initial (x.bodyOf job.body) job.qc x.live x.certificate
  pool : x.publication.pool = x.preparation.pool
  storagePool : x.publication.pool = x.store.pool
  next : x.store.tip.toNat + 1 = (x.bodyOf job.body).header.height.toNat
  inputs : FrameInputs x job
  authorized : x.publication.authorizationError = none
  finalized : x.publication.finalizedOk = true
  visible : x.publication.visibility = .published
  captured : ExecutorPublication.Captured (x.owner job.qc) x.publication.archive

theorem Ready.checked {x job} (ok : Ready x job) :
    KuraAppend.checkFrame x.store (x.bodyOf job.body) job.qc x.frame = .ok () := by
  have pool : x.preparation.pool = x.store.pool := ok.pool.symm.trans ok.storagePool
  have parts := (KuraAppend.exactFrames_iff x.store (x.bodyOf job.body) job.qc x.certificate).mpr
    ⟨ok.inputs.header _ ok.execution.headerBytes,ok.inputs.qc _ ok.execution.qcBytes,
      ok.inputs.availability _ ok.execution.availabilityBytes⟩
  obtain ⟨r,len,hash,decode,height,time,wire,same,identity⟩ := ok.inputs.commitment
  have bounded : x.frame.timestampMs < 2^64 := time ▸ r.timestamp.toNat_lt
  apply (KuraAppend.checked_iff ..).mpr
  refine ⟨congrArg some pool,ok.inputs.height,ok.inputs.results,x.certificate,rfl,
    ok.execution.pool.trans (congrArg some pool),parts,?_,?_,ok.inputs.payload⟩
  · rw [ok.execution.preimage,ok.inputs.digest,ok.execution.result]
  · apply (KuraAppend.validated_iff ..).mpr
    exact ⟨x.certificate,rfl,ok.inputs.results,ok.inputs.proposal,ok.inputs.outputStructure,ok.inputs.merkle,r,
      ok.execution.preimage.symm ▸ decode,bounded,height,time,len,hash,wire,same,identity⟩

theorem Ready.stage {x job} (ok : Ready x job) :
    Staged (x.staged job) (x.bodyOf job.body) job.qc x.frame := by
  obtain ⟨_,slot,_⟩ := ExecutorPrepare.freshProgress ok.execution
  have ahead : x.store.tip.toNat < (x.bodyOf job.body).header.height.toNat := by
    rw [← ok.next]
    exact Nat.lt_succ_self _
  refine ⟨ahead,ok.next,?_,ok.checked⟩
  simp [KuraAppend.stagedFor,Session.staged,Session.prepare,slot,Session.frame]

theorem Ready.matched {x job} (ok : Ready x job) :
    ExecutorPublication.liveMatches (x.owner job.qc)
      (ExecutorPublication.decision (x.bodyOf job.body) job.qc) = true := by
  simp [ExecutorPublication.liveMatches,Session.owner,ExecutorPublication.decision,
    ok.execution.hash,ok.execution.result,ok.execution.header,ok.execution.availability,ok.execution.source]

/-- The worker seals the very frame it stages, stores and publishes. The
configuration is the observation associated with this execution's overlay. -/
structure Replies (x : Session) (job : CommitApply.Head) : Prop where
  live : (x.prepare job).live = some (ExecutorPrepare.sealed x.live false job.qc x.frame)
  slot : (x.staged job).staging = some (job.qc.fields.value.blockHash, x.frame)
  prepared : x.calls.prepare job = .ok (some job.qc.fields.value.result)
  stored : x.calls.append job = .stored
  published : x.calls.publish job = .ok x.config

theorem Ready.replies {x job} (ok : Ready x job)
    (auth : KuraAppend.Authenticated x.store (x.bodyOf job.body) job.qc)
    (journal : JournalReady x.disk x.frame) :
    Replies x job := by
  obtain ⟨prepared,slot,live⟩ := ExecutorPrepare.freshProgress ok.execution
  obtain ⟨p,stored⟩ := journal.receipt
  have held : ExecutorPublication.Custody (x.owner job.qc) x.publication :=
    ExecutorPublication.custodyOfStaged (x.staged job) (x.bodyOf job.body)
      job.qc (x.owner job.qc) x.publication ok.stage ok.storagePool rfl
      (Option.isSome_iff_ne_none.mpr ok.execution.overlay)
  have metadata : ExecutorPublication.Metadata (x.owner job.qc) x.publication false :=
    Or.inr ⟨Option.isSome_iff_ne_none.mpr ok.execution.witness,ok.authorized,ok.finalized⟩
  have same := ok.matched
  simp [ExecutorPublication.liveMatches] at same
  have accepted := (ExecutorPublication.commit_iff (x.owner job.qc) (.prepared false)
    x.publication _ x.config).mpr ⟨same.2,rfl,ok.matched,held,metadata,ok.visible,ok.captured⟩
  refine ⟨?_,?_,prepared,(stored_iff ..).mpr ⟨auth,Or.inr ⟨x.frame,_,ok.stage,stored⟩⟩,?_⟩
  · rw [ok.forward] at live
    exact live
  · simp [Session.staged,Session.prepare,slot,Session.frame]
  · simp [Session.calls,ExecutorPublication.publish,ok.pool,ok.execution.admitted.1,
      ok.execution.admitted.2,accepted]

/-- A retry history starts at the prepared head with `Waiting.prepared`. Each
`Waiting.refused` records another actually ready poll and failed Kura admission. -/
def RetryHistory (x : Session) (b : DriverPersistence.Backoff) (previous : UInt64)
    (job : CommitApply.Head) (cursor : CommitApply.Cursor) :=
  Waiting b previous job [] x.bodyOf x.calls cursor

theorem noRetries (x : Session) (b previous job) : RetryHistory x b previous job {} := Waiting.prepared

variable {c : Committee} {h : History c} {d : VotePoolAgreement.Domain}

/-- From a formed CommitQC and a covered persistence barrier, service of the
older queue and of this ready job produces the certified applied height. Each
of the three worker replies follows from its native decision and IO inputs. -/
theorem applied {f : VoteAuthentication.Formation h d} {s : Site f}
    (a : Available s) (n : Delivery a) (x : Session)
    (driver : DriverPipeline.State) (objects : Actions) (seq : Nat) (prior : List CommitApply.Head)
    (invariant : DriverBarrier.Invariant driver.barrier) (covered : Covered driver seq)
    (b : DriverPersistence.Backoff) (previous : UInt64) (priorConfig : CommitApply.Head → Nat)
    (watermark : servedWatermark previous (before objects driver prior) = n.live.applied)
    (original : (x.bodyOf a.body.bodyId).head f.qc = head a.item)
    (history : StoreAuthority.Historical x.store (x.bodyOf a.body.bodyId) f.qc c.members)
    (ok : Ready x (head a.item)) (journal : JournalReady x.disk x.frame)
    (config : x.config = n.configId) (cursor : CommitApply.Cursor)
    (retries : RetryHistory x b n.live.applied (head a.item) cursor)
    (now : UInt64) (release : Nat → Bool) (due : CommitApply.ready cursor now release = true) :
    Certified h (.commit f.qc.fields.view.toNat s.installed.tip.value) ∧
    s.installed.result.emitted[a.older.length]? = some a.item ∧
    ServicePrefix b [head a.item] previous (enqueue objects false false prior (returned driver (objects.offer a.item) seq))
      n.live.applied ∧
    Replies x (head a.item) ∧
    (∃ p, x.disk.receipt x.frame = some (.appended p)) ∧
    CommitApply.Trace b n.live.applied (head a.item) (.applied n.configId) {}
      [.checked (head a.item),.durable (head a.item),.applied (CommitApply.appliedEvent (head a.item) n.configId)] ∧
    notice n.decode (CommitApply.appliedEvent (head a.item) n.configId) = some n.event ∧
    AppliedNotice.consume n.headers n.valid n.live n.event = some n.changes ∧
    (AppliedNotice.publish n.live n.event (some n.changes)).applied = a.body.height := by
  have pool := ok.pool.symm.trans ok.storagePool
  have auth := StoreAuthority.authenticated f history ok.execution.bound
    (by rw [← pool]; exact ok.execution.admitted)
  have replies := ok.replies auth journal
  refine ⟨s.installation.2.2.2,a.output.1,?_,replies,journal.receipt,?_⟩
  · rw [queueOrder driver objects seq prior a.item invariant covered,← watermark]
    exact servicePrefix b priorConfig previous (before objects driver prior) [head a.item]
  · have admitted : Admitted (x.staged (head a.item)) x.disk (x.bodyOf a.body.bodyId) f.qc :=
      (stored_iff ..).mp replies.stored
    have published := replies.published
    rw [config] at published
    exact (CertifiedStore.appliedAfterRetries a n retries replies.prepared now release due
      (x.staged (head a.item)) x.disk original admitted published).2.2.2.2

end Sumeragi.NativeApply
