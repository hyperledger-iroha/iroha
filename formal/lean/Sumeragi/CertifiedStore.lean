import Sumeragi.CertifiedApply
import Sumeragi.KuraAppend
import Sumeragi.KuraDurability

/-! Global commit publication from a locally formed QC through the execution
worker's concrete Kura append decision to Core's applied watermark. Native
observations, the schedule and codecs, successful application preparation and
State publication, and service of the original FIFO are explicit inputs. -/
namespace Sumeragi.CertifiedStore

structure Disk where
  digest : KuraAppend.Bytes → Nat
  maxWire : Nat
  attempt : KuraAppend.Frame → KuraDurability.Attempt

def diskFrame (f : KuraAppend.Frame) : KuraDurability.Frame :=
  ⟨f.height.toNat,f.headerHash,f.wire⟩

def Disk.receipt (disk : Disk) (f : KuraAppend.Frame) : Option KuraDurability.Receipt :=
  KuraDurability.store disk.digest disk.maxWire (diskFrame f) (disk.attempt f)

def runtime (env : KuraAppend.Env) (disk : Disk) : KuraAppend.Env :=
  {env with store := fun f => (disk.receipt f).isSome}

/-- The abstract queue head's body handle resolves to the original immutable
native object; prepare and publish retain the service results of the worker. -/
def backend (env : KuraAppend.Env) (disk : Disk) (bodyOf : Nat → KuraAppend.Body)
    (app : CommitWorker.Backend) : CommitWorker.Backend :=
  {app with append := fun h => KuraAppend.result (KuraAppend.write (runtime env disk) (bodyOf h.body) h.qc)}

def Existing (env : KuraAppend.Env) (b : KuraAppend.Body) (qc : VotePool.QC) :=
  b.header.height ≤ env.tip ∧ env.read b.header.height = .ok (some (b.toBodyValue,qc))

def Staged (env : KuraAppend.Env) (b : KuraAppend.Body) (qc : VotePool.QC) (f : KuraAppend.Frame) :=
  env.tip < b.header.height ∧ env.tip.toNat + 1 = b.header.height.toNat ∧
  KuraAppend.stagedFor env qc.fields.value.blockHash = some f ∧ KuraAppend.checkFrame env b qc f = .ok ()

/-- The outer existing-height route restores the complete body and QC. The
fresh outer route can itself observe a concurrent durable append under Kura's
locked lookup, or publish the dense next disk slot. -/
def Admitted (env : KuraAppend.Env) (disk : Disk) (b : KuraAppend.Body) (qc : VotePool.QC) :=
  KuraAppend.Authenticated env b qc ∧
    (Existing env b qc ∨ ∃ f receipt, Staged env b qc f ∧ disk.receipt f = some receipt)

theorem stored_iff (env : KuraAppend.Env) (disk : Disk) (b : KuraAppend.Body) (qc : VotePool.QC) :
    KuraAppend.result (KuraAppend.write (runtime env disk) b qc) = .stored ↔ Admitted env disk b qc := by
  rw [KuraAppend.stored_iff]
  constructor
  · rintro ⟨e, h⟩
    cases e with
    | alreadyStored =>
      obtain ⟨auth,old,original⟩ := (KuraAppend.alreadyStored_iff ..).mp h
      exact ⟨auth,Or.inl ⟨old,original⟩⟩
    | appended f =>
      obtain ⟨auth,ahead,next,staged,checked,stored⟩ := (KuraAppend.appended_iff ..).mp h
      obtain ⟨receipt,observed⟩ := Option.isSome_iff_exists.mp stored
      exact ⟨auth,Or.inr ⟨f,receipt,⟨ahead,next,staged,checked⟩,observed⟩⟩
  · rintro ⟨auth,old | ⟨f,receipt,⟨ahead,next,staged,checked⟩,observed⟩⟩
    · exact ⟨.alreadyStored,(KuraAppend.alreadyStored_iff ..).mpr ⟨auth,old⟩⟩
    · exact ⟨.appended f,(KuraAppend.appended_iff ..).mpr
        ⟨auth,ahead,next,staged,checked,Option.isSome_iff_exists.mpr ⟨receipt,observed⟩⟩⟩

theorem durable_iff (env disk bodyOf app) (h : CommitApply.Head) (refusal) :
    CommitWorker.run (backend env disk bodyOf app) h .append = .appended true refusal ↔
      Admitted env disk (bodyOf h.body) h.qc ∧ refusal = none := by
  rw [CommitWorker.durable_iff]
  exact and_congr (stored_iff ..) Iff.rfl

/-- A historical schedule reader refused by a physical writer retains the
prepared FIFO head. Until that writer releases the reader there is no second
append. Once released, a successful Kura admission advances that same head. -/
theorem scheduleRetry (first later : KuraAppend.Env) (disk : Disk)
    (bodyOf : Nat → KuraAppend.Body) (app : CommitWorker.Backend)
    (h : CommitApply.Head) (tail : List CommitApply.Head)
    (backoff : DriverPersistence.Backoff) (previous now retryAt : UInt64)
    (owner release : Nat) (released : Nat → Bool)
    (availability : (bodyOf h.body).availabilityPool = some first.pool)
    (payload : (bodyOf h.body).payloadPool = some first.pool)
    (instanceId : (bodyOf h.body).header.instanceId = first.instanceId)
    (height : h.qc.fields.height = (bodyOf h.body).header.height)
    (blocked : first.config (bodyOf h.body).header.height = .error (.rejected (some ⟨owner,some release⟩)))
    (admitted : Admitted later disk (bodyOf h.body) h.qc) :
    let refused := CommitWorker.run (backend first disk bodyOf app) h .append
    let stored := CommitWorker.run (backend later disk bodyOf app) h .append
    let retry := CommitWorker.attempts backoff previous now retryAt h tail released refused stored
    refused = .appended false (some ⟨owner,some release⟩) ∧
    retry.refusedPhase = .prepared ∧ retry.retained = h :: tail ∧
    retry.ready = released release ∧
    (released release = false → retry.retryOp = none) ∧
    (released release = true → retry.retryOp = some (.append,h) ∧
      retry.lastPhase = .appended ∧ retry.lastQueue = h :: tail) := by
  have busy : (backend first disk bodyOf app).append h = .rejected (some ⟨owner,some release⟩) :=
    KuraAppend.scheduleBusy (runtime first disk) _ _ _ availability payload instanceId height blocked
  have success : (backend later disk bodyOf app).append h = .stored := (stored_iff ..).mpr admitted
  have failed : CommitWorker.run (backend first disk bodyOf app) h .append =
      .appended false (some ⟨owner,some release⟩) := by simp [CommitWorker.run,busy]
  obtain ⟨_,_,prepared,retained,advance⟩ := CommitWorker.appendRetry
    (backend first disk bodyOf app) (backend later disk bodyOf app) h backoff previous now retryAt
    released tail (by rw [busy]; simp)
  refine ⟨failed,prepared,retained,?_,?_,?_⟩
  · rw [failed]
    rfl
  · intro wait
    rw [failed]
    let c := (CommitApply.complete backoff previous h .prepared {tail,busy := true} now
      (.appended false (some ⟨owner,some release⟩))).cursor
    have held : CommitApply.ready c retryAt released = false := wait
    have live : c.halted = none := rfl
    have idle : c.busy = false := rfl
    change (CommitApply.start h .prepared c retryAt released true).2 = none
    simp [CommitApply.start,live,idle,held]
  · intro done
    obtain ⟨issued,accepted,queue⟩ := advance (by rw [failed]; exact done)
    exact ⟨issued,accepted.mpr success,queue⟩

/-- Digest equality binds the particular pair of byte sequences observed on retry. -/
def BindsRead (disk : Disk) (f : KuraAppend.Frame) :=
  ∀ read bytes, (disk.attempt f).retryWire = some read → read.selected = some bytes →
    disk.digest bytes = disk.digest f.wire → bytes = f.wire

/-- Retry agrees with the complete canonical SignedBlockWire. Fresh publication
finishes the writer-fenced next slot and the outer flush and index read. -/
theorem diskEvidence (disk : Disk) (f : KuraAppend.Frame) {receipt}
    (observed : disk.receipt f = some receipt)
    (binding : BindsRead disk f) :
    match receipt with
    | .existing bytes => bytes = f.wire ∧ ∃ r, (disk.attempt f).retryWire = some r ∧
        KuraDurability.verifyWire disk.digest disk.maxWire (diskFrame f) r = some bytes
    | .appended p => ∃ current, (disk.attempt f).underWriter = some current ∧
        f.height.toNat = current.hashes.length + 1 ∧
        KuraDurability.persist (diskFrame f) (disk.attempt f).appendIO = some p ∧
        (disk.attempt f).appendIO.flushOk = true ∧ (disk.attempt f).appendIO.indexReadOk = true := by
  cases receipt with
  | existing bytes =>
    obtain ⟨read,source,verified⟩ := KuraDurability.store_existing_witness observed
    have selected := ((KuraDurability.verifyWire_iff ..).mp verified).1
    exact ⟨KuraDurability.store_existing_bytes observed (binding read bytes source selected),
      read,source,verified⟩
  | appended p =>
    obtain ⟨current,read,next,done⟩ := KuraDurability.store_appended_next observed
    exact ⟨current,read,next,done,(KuraDurability.persist_fences done).2.2⟩

/-- A newly published slot has crossed both marker syncs. On recovery the
second read also has to name this exact height and application header hash. -/
def Published (f : KuraAppend.Frame) (io : KuraDurability.AppendIO) : Prop :=
  (io.marker.write.fileSynced = true ∧ io.marker.write.directorySynced = true ∧
    io.marker.write.exactBytes = true ∧ ∀ j, io.syncOk j = true) ∨
  (io.marker.fileResynced = true ∧ io.marker.directoryResynced = true ∧
    io.marker.readback = some (diskFrame f).marker ∧ io.marker.confirmed = some (diskFrame f).marker)

/-- Trace a positive worker acknowledgement back to the actual old-body
lookup, an observed matching wire, or the marker publication for a fresh slot.
The digest hypothesis is restricted to bytes observed in a retry read. -/
theorem durableSource (env disk bodyOf app) (h : CommitApply.Head) (refusal)
    (accepted : CommitWorker.run (backend env disk bodyOf app) h .append = .appended true refusal)
    (binding : ∀ f, Staged env (bodyOf h.body) h.qc f → BindsRead disk f) :
    let b := bodyOf h.body
    refusal = none ∧ KuraAppend.Authenticated env b h.qc ∧
    (Existing env b h.qc ∨ ∃ f, Staged env b h.qc f ∧
      ((∃ r, (disk.attempt f).retryWire = some r ∧
        KuraDurability.verifyWire disk.digest disk.maxWire (diskFrame f) r = some f.wire) ∨
       (∃ current, (disk.attempt f).underWriter = some current ∧
         f.height.toNat = current.hashes.length + 1 ∧ Published f (disk.attempt f).appendIO))) := by
  obtain ⟨⟨auth,evidence⟩,noRefusal⟩ := (durable_iff ..).mp accepted
  refine ⟨noRefusal,auth,?_⟩
  rcases evidence with old | ⟨f,receipt,stage,stored⟩
  · exact Or.inl old
  refine Or.inr ⟨f,stage,?_⟩
  have proof := diskEvidence disk f stored (binding f stage)
  cases receipt with
  | existing bytes =>
    obtain ⟨equal,read⟩ := proof
    exact Or.inl (equal ▸ read)
  | appended publication =>
    obtain ⟨current,lookup,next,done,_⟩ := proof
    refine Or.inr ⟨current,lookup,next,?_⟩
    cases publication with
    | acknowledged =>
      obtain ⟨sync,_,file,dir,exactBytes,_⟩ := KuraDurability.persist_acknowledged done
      exact Or.inl ⟨file,dir,exactBytes,sync⟩
    | exactReadback => exact Or.inr (KuraDurability.persist_recovered_marker done)

/-- Production progress from actual successful journal operations, syncs and
marker publication on the dense next slot. No abstract append answer is supplied. -/
theorem freshProgress (env : KuraAppend.Env) (disk : Disk) (b : KuraAppend.Body)
    (qc : VotePool.QC) (f : KuraAppend.Frame) (first second : KuraDurability.Snapshot)
    (auth : KuraAppend.Authenticated env b qc) (stage : Staged env b qc f)
    (readFirst : (disk.attempt f).first = some first)
    (firstOk : KuraDurability.heightOk (diskFrame f) first = true)
    (newFirst : first.hashes.length < f.height.toNat)
    (readSecond : (disk.attempt f).underWriter = some second)
    (secondOk : KuraDurability.heightOk (diskFrame f) second = true)
    (newSecond : second.hashes.length < f.height.toNat)
    (written : (disk.attempt f).appendIO.journalsWritten = true)
    (sync : ∀ j, (disk.attempt f).appendIO.syncOk j = true)
    (ready : (disk.attempt f).appendIO.staged = true → (disk.attempt f).appendIO.stageReady = true)
    (marker : (disk.attempt f).appendIO.marker.prepared = true)
    (markerOk : (disk.attempt f).appendIO.marker.writeOk = true)
    (flush : (disk.attempt f).appendIO.flushOk = true)
    (indexOk : (disk.attempt f).appendIO.indexReadOk = true) : Admitted env disk b qc := by
  have done := KuraDurability.persist_progress (diskFrame f) (disk.attempt f).appendIO
    written sync ready marker markerOk flush indexOk
  exact ⟨auth,Or.inr ⟨f,.appended .acknowledged,stage,
    KuraDurability.store_append_progress _ _ _ _ _ _ _ readFirst firstOk newFirst readSecond secondOk newSecond done⟩⟩

open CertifiedApply
variable {c : Committee} {h : History c} {d : VotePoolAgreement.Domain}

/-- A formed QC, its original protected queue item and this Kura provenance
reach the live Core in applied order. The body projection preserves the worker
job's actual native handle, header and height. -/
theorem applied {f : VoteAuthentication.Formation h d} {s : Site f} (a : Available s) (n : Delivery a)
    (driver : DriverPipeline.State) (objects : Actions) (seq : Nat) (prior : List CommitApply.Head)
    (invariant : DriverBarrier.Invariant driver.barrier) (covered : Covered driver seq)
    (backoff : DriverPersistence.Backoff) (previous : UInt64) (priorConfig : CommitApply.Head → Nat)
    (watermark : servedWatermark previous (before objects driver prior) = n.live.applied)
    (env : KuraAppend.Env) (disk : Disk) (bodyOf : Nat → KuraAppend.Body) (app : CommitWorker.Backend)
    (original : (bodyOf a.body.bodyId).head f.qc = head a.item)
    (prepared : app.prepare (head a.item) = .ok (some f.qc.fields.value.result))
    (admitted : Admitted env disk (bodyOf a.body.bodyId) f.qc)
    (published : app.publish (head a.item) = .ok n.configId) :
    Certified h (.commit f.qc.fields.view.toNat s.installed.tip.value) ∧
    s.installed.result.emitted[a.older.length]? = some a.item ∧
    ServicePrefix backoff [head a.item] previous (enqueue objects false false prior (returned driver (objects.offer a.item) seq))
      n.live.applied ∧
    CommitApply.Trace backoff n.live.applied (head a.item) (.applied n.configId) {}
      [.checked (head a.item),.durable (head a.item),.applied (CommitApply.appliedEvent (head a.item) n.configId)] ∧
    CommitWorker.eventOf (backend env disk bodyOf app) (head a.item) backoff n.live.applied [] =
      some (CommitApply.appliedEvent ((bodyOf a.body.bodyId).head f.qc) n.configId) ∧
    AppliedNotice.consume n.headers n.valid n.live n.event = some n.changes ∧
    (AppliedNotice.publish n.live n.event (some n.changes)).applied = a.body.height := by
  have stored := (stored_iff ..).mpr admitted
  obtain ⟨cert,emitted,_,serviced,trace,event,_,consume,publish⟩ := CertifiedApply.applied a n driver
    objects seq prior invariant covered backoff previous priorConfig watermark (backend env disk bodyOf app)
    prepared stored published
  exact ⟨cert,emitted,serviced,trace,original ▸ event,consume,publish⟩

open CommitApply

/-- Any finite sequence of refused append calls on a prepared head. The clock
and original release source determine when the scheduler may issue each call.
Idle polls leave the same cursor. Each attempt can see a different store. -/
inductive Waiting (b : DriverPersistence.Backoff) (previous : UInt64) (job : Head)
    (tail : List Head) (bodyOf : Nat → KuraAppend.Body) (app : CommitWorker.Backend) :
    Cursor → Prop where
  | prepared : Waiting b previous job tail bodyOf app {tail}
  | refused {cursor : Cursor} (prior : Waiting b previous job tail bodyOf app cursor)
      (now done : UInt64) (release : Nat → Bool) (due : ready cursor now release = true)
      (env : KuraAppend.Env) (disk : Disk) (failed : ¬Admitted env disk (bodyOf job.body) job.qc) :
      Waiting b previous job tail bodyOf app
        (complete b previous job .prepared (start job .prepared cursor now release true).1 done
          (CommitWorker.run (backend env disk bodyOf app) job .append)).cursor

private theorem dispatchReady {job : Head} {cursor : Cursor} {now release}
    (active : cursor.halted = none) (idle : cursor.busy = false)
    (due : ready cursor now release = true) :
    start job .prepared cursor now release true =
      ({cursor with busy := true,waitFor := none},some (.append,job)) := by
  simp [start,active,idle,due,Phase.op]

theorem Waiting.retained {b previous job tail bodyOf app cursor}
    (waiting : Waiting b previous job tail bodyOf app cursor)
    (prepared : app.prepare job = .ok (some job.qc.fields.value.result)) :
    Trace b previous job .prepared cursor [.checked job] ∧ cursor.tail = tail ∧
      cursor.halted = none ∧ cursor.busy = false ∧ cursor.prepareRefusal = none ∧
      cursor.recoveryOwner = none := by
  induction waiting with
  | prepared =>
    have answer := (CommitWorker.prepared_iff app job _).mpr prepared
    refine ⟨?_,rfl,rfl,rfl,rfl,rfl⟩
    exact preparedWorkerTrace b previous job tail (CommitWorker.run app job .prepare) answer
  | @refused cursor _ now done release due env disk failed ih =>
    obtain ⟨trace,suffix,active,idle,clean,recovery⟩ := ih
    have issued := dispatchReady (job := job) active idle due
    let worker := backend env disk bodyOf app
    have denied : worker.append job ≠ .stored := fun success => failed ((stored_iff ..).mp success)
    have answer : ∃ r, CommitWorker.run worker job .append = .appended false r := by
      cases outcome : worker.append job <;> simp_all [CommitWorker.run]
    obtain ⟨r,reply⟩ := answer
    have polled : Trace b previous job .prepared {cursor with busy := true,waitFor := none}
        [.checked job] := by
      simpa only [CommitApply.run,issued] using trace.step (.poll now release true)
    rw [issued,reply]
    exact ⟨polled.step (.done done (.appended false r)),suffix,active,rfl,clean,recovery⟩

/-- After any finite refusal history, a serviced ready append with storage
evidence and a successful publish reach the original certified Core notice.
The successor queue survives every refusal and the final publication. -/
theorem appliedAfterRetries {f : VoteAuthentication.Formation h d} {s : Site f}
    (a : Available s) (n : Delivery a) {b tail bodyOf app cursor}
    (waiting : Waiting b n.live.applied (head a.item) tail bodyOf app cursor)
    (prepared : app.prepare (head a.item) = .ok (some f.qc.fields.value.result))
    (now : UInt64) (release : Nat → Bool) (due : ready cursor now release = true)
    (env : KuraAppend.Env) (disk : Disk)
    (original : (bodyOf a.body.bodyId).head f.qc = head a.item)
    (admitted : Admitted env disk (bodyOf a.body.bodyId) f.qc)
    (published : app.publish (head a.item) = .ok n.configId) :
    let job := head a.item
    let worker := backend env disk bodyOf app
    let append := start job .prepared cursor now release true
    let stored := complete b n.live.applied job .prepared append.1 now (CommitWorker.run worker job .append)
    let publish := start job stored.phase stored.cursor now release true
    let done := complete b n.live.applied job stored.phase publish.1 now (CommitWorker.run worker job .publish)
    append.2 = some (.append,job) ∧ publish.2 = some (.publish,job) ∧
    done.event = some (appliedEvent ((bodyOf a.body.bodyId).head f.qc) n.configId) ∧
    liveQueue job done.phase done.cursor = tail ∧
    Trace b n.live.applied job (.applied n.configId) {tail}
      [.checked job,.durable job,.applied (appliedEvent job n.configId)] ∧
    notice n.decode (appliedEvent job n.configId) = some n.event ∧
    AppliedNotice.consume n.headers n.valid n.live n.event = some n.changes ∧
    (AppliedNotice.publish n.live n.event (some n.changes)).applied = a.body.height := by
  obtain ⟨trace,suffix,active,idle,clean,recovery⟩ := waiting.retained prepared
  have issued := dispatchReady (job := head a.item) active idle due
  have stored := (durable_iff env disk bodyOf app (head a.item) none).mpr ⟨admitted,rfl⟩
  have sent := (CommitWorker.published_iff (backend env disk bodyOf app) (head a.item) n.configId).mpr published
  have polled : Trace b n.live.applied (head a.item) .prepared
      {cursor with busy := true,waitFor := none} [.checked (head a.item)] := by
    simpa only [CommitApply.run,issued] using trace.step (.poll now release true)
  have continued := ((polled.step (.done now (.appended true none))).step
    (.poll now release true)).step (.done now (.published n.configId))
  dsimp only
  rw [issued,stored,sent,original]
  cases cursor
  simp only at suffix active idle clean recovery
  subst_vars
  exact ⟨rfl,rfl,rfl,rfl,continued,n.consumed⟩

end Sumeragi.CertifiedStore
