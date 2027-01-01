import Std

/-! Successful returns of the singleton `Kura::store_block_durable` publication path.
A frame is a successfully encoded canonical SignedBlockWire. Header and wire hashes
are separate. IO observations are taken under the production fences. The singleton
fresh append describes a consistent predecessor with no outstanding marker above the
new height. Observed readback is distinguished from an acknowledged marker write. -/
namespace Sumeragi.KuraDurability

abbrev Bytes := List UInt8

/-- Post-write extent observation on the same regular file under the writer fence.
An absent observation covers an unsupported descriptor or a failed metadata read.
All staged rewrites and any mismatch still require the original resize. A skipped
resize supplies no evidence for any sync or marker transition. -/
def keepsExtent (staged : Bool) (observed : Option Nat) (target : Nat) : Prop :=
  staged = false ∧ observed = some target

theorem kept_extent_exact (staged : Bool) (actual target : Nat) (observed : Option Nat)
    (faithful : ∀ n, observed = some n → n = actual)
    (kept : keepsExtent staged observed target) :
    staged = false ∧ actual = target :=
  ⟨kept.1, (faithful target kept.2).symm⟩

structure Frame where
  height : Nat
  headerHash : Nat
  bytes : Bytes
  deriving DecidableEq, Repr

structure Slot where
  start : Nat
  length : Nat
  deriving DecidableEq, Repr

structure WireRead where
  countBefore : Nat
  countAfter : Nat
  hashBefore : Nat
  hashAfter : Nat
  slot : Slot
  confirmed : Slot
  inlineBytes : Option Bytes
  sidecarBytes : Option Bytes
  deriving DecidableEq, Repr

def WireRead.selected (r : WireRead) : Option Bytes :=
  if r.slot.start = 2^64-1 then r.sidecarBytes else r.inlineBytes

/-- An outer absent read represents a failed native read or conversion. -/
def verifyWire (digest : Bytes → Nat) (maxWire : Nat) (f : Frame) (r : WireRead) : Option Bytes := do
  let bytes ← r.selected
  if 0 < f.height ∧ 0 < f.bytes.length ∧ f.bytes.length ≤ maxWire ∧
      f.height ≤ r.countBefore ∧ r.hashBefore = f.headerHash ∧
      r.slot.length = f.bytes.length ∧ bytes.length = f.bytes.length ∧
      digest bytes = digest f.bytes ∧ r.confirmed = r.slot ∧
      r.countAfter = r.countBefore ∧ r.hashAfter = f.headerHash then some bytes else none

theorem verifyWire_iff (digest : Bytes → Nat) (maxWire : Nat) (f : Frame) (r : WireRead)
    (bytes : Bytes) : verifyWire digest maxWire f r = some bytes ↔
    r.selected = some bytes ∧ 0 < f.height ∧ 0 < f.bytes.length ∧ f.bytes.length ≤ maxWire ∧
    f.height ≤ r.countBefore ∧ r.hashBefore = f.headerHash ∧ r.slot.length = f.bytes.length ∧
    bytes.length = f.bytes.length ∧ digest bytes = digest f.bytes ∧ r.confirmed = r.slot ∧
    r.countAfter = r.countBefore ∧ r.hashAfter = f.headerHash := by
  constructor
  · intro h
    obtain ⟨b,obs,accepted⟩ := Option.bind_eq_some_iff.mp h
    split at accepted <;> try contradiction
    cases accepted
    exact ⟨obs,by assumption⟩
  · rintro ⟨obs,accepted⟩
    simp [verifyWire,obs,accepted]

structure Marker where
  version : Nat
  count : Nat
  tip : Option Nat
  deriving DecidableEq, Repr

inductive Publication where
  | acknowledged | exactReadback
  deriving DecidableEq, Repr

/-- Observations on the stable, nonempty marker path. The rename includes the
temporary-file checks. Exact readback compares all encoded bytes. -/
structure MarkerWrite where
  renamed : Bool
  fileSynced : Bool
  directorySynced : Bool
  exactBytes : Bool
  acknowledged : Bool
  deriving DecidableEq, Repr

structure MarkerIO where
  /-- For ordinary append these include pre-marker read and expected-tip derivation.
  For staged append the old and new markers were derived when the stage was prepared. -/
  prepared : Bool
  write : MarkerWrite
  fileResynced : Bool
  directoryResynced : Bool
  readback : Option Marker
  confirmed : Option Marker
  deriving DecidableEq, Repr

def MarkerIO.writeOk (m : MarkerIO) :=
  m.write.renamed && m.write.fileSynced && m.write.directorySynced &&
    m.write.exactBytes && m.write.acknowledged

/-- The same file, directory and reread barriers protect a previously visible
marker on Strict writable reopen and on the in-call recovery path. -/
def confirm (expected : Marker) (m : MarkerIO) : Bool :=
  m.fileResynced && m.directoryResynced && m.confirmed == some expected

theorem confirm_iff (expected : Marker) (m : MarkerIO) :
    confirm expected m = true ↔ m.fileResynced = true ∧ m.directoryResynced = true ∧
      m.confirmed = some expected := by
  simp [confirm,and_assoc]

def publish (expected : Marker) (m : MarkerIO) : Option Publication :=
  if !m.prepared then none
  else if m.writeOk then some .acknowledged
  else if m.readback = some expected ∧ confirm expected m then some .exactReadback else none

theorem publish_readback_iff (expected : Marker) (m : MarkerIO) :
    publish expected m = some .exactReadback ↔
    m.prepared = true ∧ m.writeOk = false ∧ m.fileResynced = true ∧ m.directoryResynced = true ∧
    m.readback = some expected ∧ m.confirmed = some expected := by
  unfold publish
  cases m.prepared <;> cases m.writeOk <;> simp [confirm_iff]
  exact ⟨fun ⟨r,a,b,c⟩ => ⟨a,b,r,c⟩, fun ⟨a,b,r,c⟩ => ⟨r,a,b,c⟩⟩

inductive Journal where
  | data | hashes | index
  deriving DecidableEq, Repr

def syncOrder : List Journal := [.data,.hashes,.index]

/-- Native sync_target stops at its first error. -/
def sync (ok : Journal → Bool) : List Journal → Option (List Journal)
  | [] => some []
  | j :: js => if ok j then (sync ok js).map (j :: ·) else none

theorem sync_complete_iff (ok : Journal → Bool) (js : List Journal) :
    sync ok js = some js ↔ ∀ j ∈ js, ok j = true := by
  induction js with
  | nil => simp [sync]
  | cons j js ih =>
    cases h : ok j <;> simp [sync,h,ih]

/-- One flush of a store object: its journal syncs and the marker publication after them. -/
structure Flush where
  syncOk : Journal → Bool
  expected : Marker
  marker : MarkerIO

/-- Result of one flush, and whether the store object is refused after it. A failed journal
sync refuses the object at once: the kernel may drop the failed pages and report the next
sync of the same file as successful. -/
def Flush.run (refused : Bool) (x : Flush) : Option Publication × Bool :=
  if refused || (sync x.syncOk syncOrder).isNone then (none,true)
  else (publish x.expected x.marker,false)

def flushes : Bool → List Flush → List (Option Publication)
  | _,[] => []
  | refused,x :: xs => (x.run refused).1 :: flushes (x.run refused).2 xs

theorem refused_flushes (xs : List Flush) : ∀ p ∈ flushes true xs, p = none := by
  induction xs with
  | nil => simp [flushes]
  | cons x xs ih =>
    have stop : x.run true = (none,true) := by simp [Flush.run]
    simpa [flushes,stop] using ih

/-- After a failed journal sync neither this flush nor any later one of the same store
object publishes a marker, whatever the later syncs report. -/
theorem failed_journal_sync_is_final (refused : Bool) (x : Flush) (later : List Flush)
    (failed : sync x.syncOk syncOrder = none) : ∀ p ∈ flushes refused (x :: later), p = none := by
  have stop : x.run refused = (none,true) := by simp [Flush.run,failed]
  simpa [flushes,stop] using refused_flushes later

inductive FsyncMode where
  | always | batched
  deriving DecidableEq, Repr

def due (mode : FsyncMode) (pending force : Bool) (elapsed interval : Nat) : Bool :=
  match mode with
  | .always => pending
  | .batched => pending && (force || interval == 0 || elapsed ≥ interval)

theorem forced_pending (mode : FsyncMode) (elapsed interval : Nat) :
    due mode true true elapsed interval = true := by cases mode <;> rfl

structure AppendIO where
  /-- Preflight, recovery, encoding and the write/flush of all three journals. -/
  journalsWritten : Bool
  staged : Bool
  syncOk : Journal → Bool
  marker : MarkerIO
  /-- Successful stage promotion/recovery with no deferred recovery fault. -/
  stageReady : Bool
  /-- Completion of the outer forced flush and subsequent index read. -/
  flushOk : Bool
  indexReadOk : Bool

def Frame.marker (f : Frame) : Marker := ⟨1,f.height,some f.headerHash⟩

/-- On the staged path Rust also reads the marker after a sync error. Its exact
new marker selects stage recovery. On the ordinary path a sync error returns
immediately and refuses the store object (`failed_journal_sync_is_final`). The outer
forced flush covers both eager and batched modes. -/
private def publicationStep (f : Frame) (io : AppendIO) : Option Publication :=
  let synced := (sync io.syncOk syncOrder).isSome
  if synced then publish f.marker io.marker
  else if io.staged then
    publish f.marker {io.marker with write := {io.marker.write with acknowledged := false}}
  else none

def persist (f : Frame) (io : AppendIO) : Option Publication :=
  if !io.journalsWritten then none else
    match publicationStep f io with
    | none => none
    | some p =>
      if (!io.staged || io.stageReady) && io.flushOk && io.indexReadOk then some p else none

theorem persist_fences {f : Frame} {io : AppendIO} {p : Publication}
    (h : persist f io = some p) :
    io.journalsWritten = true ∧ (io.staged = true → io.stageReady = true) ∧
    io.flushOk = true ∧ io.indexReadOk = true := by
  unfold persist at h
  repeat first | contradiction | split at h
  rename_i safe
  simp only [Bool.and_eq_true, Bool.or_eq_true, Bool.not_eq_true'] at safe
  refine ⟨by simpa using (by assumption : ¬ (!io.journalsWritten) = true),?_,safe.1.2,safe.2⟩
  intro staged
  exact safe.1.1.resolve_left (by simp [staged])
  all_goals contradiction

theorem ordinary_syncs {f : Frame} {io : AppendIO} {p : Publication}
    (ordinary : io.staged = false) (h : persist f io = some p) :
    io.syncOk .data = true ∧ io.syncOk .hashes = true ∧ io.syncOk .index = true := by
  cases a : io.syncOk .data <;> cases b : io.syncOk .hashes <;> cases c : io.syncOk .index <;>
    simp_all [persist,publicationStep,sync,syncOrder]

/-- Even a readback that equals the new marker cannot advance a recovered append
until Kura successfully resynchronizes the marker and its containing directory. -/
theorem persist_recovered_marker {f : Frame} {io : AppendIO}
    (h : persist f io = some .exactReadback) :
    io.marker.fileResynced = true ∧ io.marker.directoryResynced = true ∧
    io.marker.readback = some f.marker ∧ io.marker.confirmed = some f.marker := by
  unfold persist at h
  repeat first | contradiction | split at h
  all_goals try contradiction
  cases h
  have step : publicationStep f io = some .exactReadback := by assumption
  simp only [publicationStep] at step
  split at step
  · exact (publish_readback_iff _ _).1 step |>.2.2
  · split at step <;> try contradiction
    exact (publish_readback_iff _ _).1 step |>.2.2

theorem persist_progress (f : Frame) (io : AppendIO)
    (written : io.journalsWritten = true) (synced : ∀ j, io.syncOk j = true)
    (ready : io.staged = true → io.stageReady = true)
    (prepared : io.marker.prepared = true) (writeOk : io.marker.writeOk = true)
    (flush : io.flushOk = true) (indexOk : io.indexReadOk = true) :
    persist f io = some .acknowledged := by
  cases stage : io.staged <;>
    simp_all [persist,publicationStep,sync,syncOrder,publish]

theorem persist_acknowledged {f : Frame} {io : AppendIO}
    (h : persist f io = some .acknowledged) :
    (∀ j, io.syncOk j = true) ∧ io.marker.write.renamed = true ∧
      io.marker.write.fileSynced = true ∧ io.marker.write.directorySynced = true ∧
      io.marker.write.exactBytes = true ∧ io.marker.write.acknowledged = true := by
  unfold persist at h
  repeat first | contradiction | split at h
  all_goals try contradiction
  cases h
  have step : publicationStep f io = some .acknowledged := by assumption
  have ack (m : MarkerIO) (ok : publish f.marker m = some .acknowledged) :
      m.writeOk = true := by
    unfold publish at ok
    split at ok
    · contradiction
    · split at ok
      · assumption
      · split at ok <;> contradiction
  by_cases synced : (sync io.syncOk syncOrder).isSome = true
  · have accepted : publish f.marker io.marker = some .acknowledged := by
      simpa [publicationStep,synced] using step
    refine ⟨?_,by simpa [MarkerIO.writeOk,and_assoc] using ack _ accepted⟩
    cases a : io.syncOk .data <;> cases b : io.syncOk .hashes <;> cases c : io.syncOk .index <;>
      simp [sync,syncOrder,a,b,c] at synced
    intro j
    cases j <;> assumption
  · cases staged : io.staged with
    | false => simp [publicationStep,synced,staged] at step
    | true =>
      let failed := {io.marker with write := {io.marker.write with acknowledged := false}}
      have accepted : publish f.marker failed = some .acknowledged := by
        simpa [publicationStep,synced,staged,failed] using step
      have impossible := ack _ accepted
      simp [failed,MarkerIO.writeOk] at impossible

/-- A successful retry of the marker barriers is sufficient even if the
original write returned an error. Both append paths may take this route. -/
theorem persist_recovery_progress (f : Frame) (io : AppendIO)
    (written : io.journalsWritten = true) (synced : ∀ j, io.syncOk j = true)
    (ready : io.staged = true → io.stageReady = true)
    (prepared : io.marker.prepared = true) (lost : io.marker.writeOk = false)
    (visible : io.marker.readback = some f.marker) (confirmed : confirm f.marker io.marker = true)
    (flush : io.flushOk = true) (indexOk : io.indexReadOk = true) :
    persist f io = some .exactReadback := by
  cases stage : io.staged <;>
    simp_all [persist,publicationStep,sync,syncOrder,publish]

/-! ### Bodies written before their certificate

A stored frame is `head ++ body ++ field`. The head has a fixed size, and only the head and
the last field depend on the certificate. The bytes of an early body lie above the marked
journals, so no publication above refers to them before the append. -/

/-- The place of a sealed execution and its certificate-free length and hash. -/
structure EarlySlot where
  height : Nat
  start : Nat
  identity : Nat × Nat
  deriving DecidableEq, Repr

/-- Bytes from the frame's start up to its certificate field. -/
structure EarlyBody where
  slot : EarlySlot
  head : Bytes
  body : Bytes
  synced : Bool
  deriving DecidableEq, Repr

/-- What an append writes around an early body. -/
structure EarlyRest where
  slot : EarlySlot
  head : Bytes
  field : Bytes
  deriving DecidableEq, Repr

/-- Overwrite the head in place and add the field behind the body. Any difference leaves the
whole frame to the ordinary append. -/
def EarlyBody.finish (early : EarlyBody) (rest : EarlyRest) : Option Bytes :=
  if early.synced = true ∧ early.slot = rest.slot ∧ rest.head.length = early.head.length then
    some (rest.head ++ (early.head ++ early.body).drop rest.head.length ++ rest.field)
  else none

theorem finish_exact {early : EarlyBody} {rest : EarlyRest} {bytes : Bytes}
    (h : early.finish rest = some bytes) :
    early.synced = true ∧ early.slot = rest.slot ∧
      bytes = rest.head ++ early.body ++ rest.field := by
  unfold EarlyBody.finish at h
  split at h
  · rename_i accepted
    obtain ⟨synced,slot,size⟩ := accepted
    cases h
    exact ⟨synced,slot,by rw [size,List.drop_left]⟩
  · contradiction

/-- If the measured identity binds the two certificate-free frames in question, a finished
early body is the frame of exactly the certified execution. -/
theorem finish_own_frame {measure : Bytes → Nat × Nat} {absent sealedHead body : Bytes}
    {early : EarlyBody} {rest : EarlyRest} {bytes : Bytes}
    (written : early.slot.identity = measure (early.head ++ early.body ++ absent))
    (certified : rest.slot.identity = measure (sealedHead ++ body ++ absent))
    (size : early.head.length = sealedHead.length)
    (binds : measure (early.head ++ early.body ++ absent) = measure (sealedHead ++ body ++ absent) →
      early.head ++ early.body ++ absent = sealedHead ++ body ++ absent)
    (h : early.finish rest = some bytes) : bytes = rest.head ++ body ++ rest.field := by
  obtain ⟨_,slot,exact⟩ := finish_exact h
  have same := binds (written.symm.trans ((congrArg EarlySlot.identity slot).trans certified))
  have whole := List.append_cancel_right same
  rw [exact,(List.append_inj whole size).2]

/-- Length of the data file that readers may use while an early body lies behind it. -/
def readable (dataLen : Nat) : Option EarlyBody → Nat
  | none => dataLen
  | some early => min dataLen early.slot.start

theorem early_body_unreadable (published : Nat) (early : EarlyBody)
    (behind : early.slot.start = published) (written : Nat) :
    readable (published + written) (some early) = published := by
  simp [readable,behind]

/-- Another height, offset, identity or an unfinished write never reaches the journal. -/
private def earlyControl : Bool :=
  let slot : EarlySlot := ⟨7,100,3,41⟩
  let early : EarlyBody := ⟨slot,[1,2],[3,4],true⟩
  let rest : EarlyRest := ⟨slot,[8,9],[5]⟩
  early.finish rest == some [8,9,3,4,5] &&
    ({early with synced := false}.finish rest).isNone &&
    (early.finish {rest with slot := {slot with height := 8}}).isNone &&
    (early.finish {rest with slot := {slot with start := 99}}).isNone &&
    (early.finish {rest with slot := {slot with identity := (3,42)}}).isNone &&
    (early.finish {rest with head := [8]}).isNone

example : earlyControl = true := by decide +kernel

structure Snapshot where
  /-- Dense entries, indexed from zero, read while block_data.lock() is held. The
  lock is released after the read. `Attempt.underWriter` says what keeps the second
  snapshot current until publication. -/
  hashes : List Nat
  deriving DecidableEq, Repr

/-- Native checked conversions and nonzero heights are represented by the outer
entry guard. The saturating successor is needed for the last u64 height. -/
def heightOk (f : Frame) (s : Snapshot) : Bool :=
  let expected := min (2^64-1) (s.hashes.length+1)
  if f.height < expected then
    match s.hashes[f.height-1]? with
    | some h => h == f.headerHash
    | none => true
  else decide (f.height ≤ expected)

structure Attempt where
  /-- Recovery, fences, representable heights, dense initial block_data. -/
  first : Option Snapshot
  /-- Storage budget followed by the second dense block_data lookup, read under
  block_data.lock() with the writer, prune and canonical-chain guards held. The lock
  is released for the journal writes, and those three guards keep every other owner
  from changing the chain length. Publication re-takes block_data.lock() while the
  block store is still held and pushes only onto a chain of the snapshot's length. -/
  underWriter : Option Snapshot
  initialCapacity : Bool
  retryWire : Option WireRead
  appendIO : AppendIO

inductive Receipt where
  | existing (observed : Bytes)
  | appended (publication : Publication)
  deriving DecidableEq, Repr

def existing (digest : Bytes → Nat) (maxWire : Nat) (f : Frame) (attempt : Attempt) :
    Option Receipt :=
  (attempt.retryWire.bind (verifyWire digest maxWire f)).map Receipt.existing

private inductive Route where
  | fresh | retry
  deriving DecidableEq

private def route (f : Frame) (a : Attempt) : Option Route :=
  match a.first with
  | none => none
  | some first =>
    if f.height = 0 ∨ heightOk f first = false then none
    else if f.height ≤ first.hashes.length then
      if a.initialCapacity then some .retry else none
    else match a.underWriter with
      | none => none
      | some second =>
        if heightOk f second = false then none
        else if f.height ≤ second.hashes.length then some .retry else some .fresh

def store (digest : Bytes → Nat) (maxWire : Nat) (f : Frame) (a : Attempt) : Option Receipt :=
  match route f a with
  | none => none
  | some .retry => existing digest maxWire f a
  | some .fresh => (persist f a.appendIO).map Receipt.appended

theorem store_existing_witness {digest maxWire f a bytes}
    (h : store digest maxWire f a = some (.existing bytes)) :
    ∃ r, a.retryWire = some r ∧ verifyWire digest maxWire f r = some bytes := by
  unfold store at h
  split at h <;> try contradiction
  · cases o : a.retryWire <;> simp_all [existing,Option.map_eq_some_iff]
  · simp [Option.map_eq_some_iff] at h

/-- Only the actual pair of digests needs to bind the frame on this read. -/
theorem store_existing_bytes {digest maxWire f a bytes}
    (h : store digest maxWire f a = some (.existing bytes))
    (binding : digest bytes = digest f.bytes → bytes = f.bytes) : bytes = f.bytes := by
  obtain ⟨r,_,v⟩ := store_existing_witness h
  have w := (verifyWire_iff digest maxWire f r bytes).1 v
  exact binding w.2.2.2.2.2.2.2.2.1

theorem store_appended_witness {digest maxWire f a p}
    (h : store digest maxWire f a = some (.appended p)) :
    ∃ first second, a.first = some first ∧ a.underWriter = some second ∧
      first.hashes.length < f.height ∧ second.hashes.length < f.height ∧
      heightOk f first = true ∧ heightOk f second = true ∧ persist f a.appendIO = some p := by
  unfold store at h
  split at h <;> try contradiction
  · cases o : a.retryWire <;> simp [existing,o,Option.map_eq_some_iff] at h
  · rename_i routed
    obtain ⟨_,stored,eq⟩ := Option.map_eq_some_iff.mp h
    cases eq
    unfold route at routed
    repeat first | contradiction | split at routed
    exact ⟨_,_,by assumption,by assumption,by omega,by omega,
      by simpa using (not_or.mp (by assumption : ¬(f.height = 0 ∨ heightOk f _ = false))).2,
      by simpa using (by assumption : ¬heightOk f _ = false),stored⟩

theorem heightOk_fresh_next {f : Frame} {s : Snapshot}
    (fresh : s.hashes.length < f.height) (valid : heightOk f s = true) :
    f.height = s.hashes.length + 1 := by
  have bounded : f.height ≤ min (2^64-1) (s.hashes.length+1) := by
    by_cases below : f.height < min (2^64-1) (s.hashes.length+1)
    · exact Nat.le_of_lt below
    · simpa [heightOk,below] using valid
  exact Nat.le_antisymm (Nat.le_trans bounded (Nat.min_le_right _ _)) fresh

theorem store_appended_next {digest maxWire f a p}
    (h : store digest maxWire f a = some (.appended p)) :
    ∃ current, a.underWriter = some current ∧ f.height = current.hashes.length + 1 ∧
      persist f a.appendIO = some p := by
  obtain ⟨_,s,_,read,_,fresh,_,valid,done⟩ := store_appended_witness h
  exact ⟨s,read,heightOk_fresh_next fresh valid,done⟩

theorem store_append_progress (digest maxWire f a first second p)
    (firstRead : a.first = some first) (validFirst : heightOk f first = true)
    (gapFirst : first.hashes.length < f.height)
    (secondRead : a.underWriter = some second) (validSecond : heightOk f second = true)
    (gapSecond : second.hashes.length < f.height) (done : persist f a.appendIO = some p) :
    store digest maxWire f a = some (.appended p) := by
  have nonzero : f.height ≠ 0 := by omega
  simp [store,route,firstRead,validFirst,(Nat.not_le_of_gt gapFirst),secondRead,validSecond,(Nat.not_le_of_gt gapSecond),nonzero,done]

theorem store_retry_progress (digest maxWire f a first r bytes)
    (firstRead : a.first = some first) (valid : heightOk f first = true) (positive : f.height ≠ 0)
    (present : f.height ≤ first.hashes.length) (capacity : a.initialCapacity = true)
    (read : a.retryWire = some r) (exactRead : verifyWire digest maxWire f r = some bytes) :
    store digest maxWire f a = some (.existing bytes) := by
  simp [store,route,firstRead,valid,positive,present,capacity,existing,read,exactRead]

theorem store_locked_retry_progress (digest maxWire f a first second r bytes)
    (firstRead : a.first = some first) (validFirst : heightOk f first = true)
    (fresh : first.hashes.length < f.height)
    (secondRead : a.underWriter = some second) (validSecond : heightOk f second = true)
    (present : f.height ≤ second.hashes.length)
    (read : a.retryWire = some r) (exactRead : verifyWire digest maxWire f r = some bytes) :
    store digest maxWire f a = some (.existing bytes) := by
  have nonzero : f.height ≠ 0 := by omega
  simp [store,route,firstRead,validFirst,nonzero,Nat.not_le_of_gt fresh,secondRead,
    validSecond,present,existing,read,exactRead]

/-- Failure controls distinguish volatile visibility, recovery, and prior publication. -/
private def readbackControl : Bool :=
  let f : Frame := ⟨7,41,[12,33]⟩
  let recovered : MarkerIO := ⟨true,⟨true,true,false,false,false⟩,true,true,some f.marker,some f.marker⟩
  let io : AppendIO := ⟨true,false,fun _ => true,recovered,true,true,true⟩
  persist f io == some .exactReadback &&
    (persist f {io with marker := {recovered with directoryResynced := false}}).isNone &&
    (persist f {io with marker := {recovered with fileResynced := false}}).isNone &&
    (persist f {io with marker := {recovered with confirmed := none}}).isNone &&
    (persist f {io with marker := {recovered with readback := some {f.marker with tip := some 1}}}).isNone &&
    (persist f {io with indexReadOk := false}).isNone &&
    (persist f {io with staged := true,stageReady := false}).isNone &&
    (persist f {io with syncOk := fun j => j != .hashes}).isNone

example : readbackControl = true := by decide +kernel

private def wireControl : Bool :=
  let f : Frame := ⟨7,41,[12,33]⟩
  let digest := fun (b : Bytes) => (b.head?.getD 0).toNat
  let slot : Slot := ⟨2^64-1,2⟩
  let r : WireRead := ⟨8,8,41,41,slot,slot,some [1,20],some f.bytes⟩
  let check := verifyWire digest 2 f
  check r == some f.bytes && (check {r with hashAfter := 40}).isNone &&
    (check {r with countAfter := 9}).isNone &&
    (check {r with confirmed := {slot with start := 99}}).isNone &&
    (check {r with sidecarBytes := none}).isNone &&
    (check {r with sidecarBytes := some [11,33]}).isNone

example : wireControl = true := by decide +kernel

private def Journal.syncRust : Journal → String
  | .data => "self.sync_target(FsyncTarget::Data, Self::ensure_data_file)?;"
  | .hashes => "self.sync_target(FsyncTarget::Hashes, Self::ensure_hashes_file)?;"
  | .index => "self.sync_target(FsyncTarget::Index, Self::ensure_index_file)?;"

def rustRules : List (String × String) := [
  ("kuraSyncJournals", String.intercalate "\n" ("fn sync_journals(&mut self) -> Result<()> {" ::
    syncOrder.map Journal.syncRust ++ ["Ok(())","}"])),
  ("kuraSyncSequence", "if let Err(error) = self.sync_journals() {
    self.commit_marker_pending = None;
    self.fsync.clear();
    self.journal_sync_failed = true;
    return Err(Self::unknown_da_rewrite_state(
    \"a sync of the canonical block journals failed\",
    &error,
    ));
    }
    self.commit_pending_marker()?;
    self.fsync.clear();"),
  ("kuraRefusedStore", "fn ensure_journal_syncs_succeeded(&self) -> Result<()> {
    if self.journal_sync_failed {
    return Err(Error::DaBlockRewriteCommitStateUnknown {
    detail: \"a sync of the canonical block journals failed; their durable state is \\
                         unknown until the store is opened again\"
    .to_owned(),
    });
    }
    Ok(())
    }"),
  ("kuraAppendRefuses", "self.ensure_journal_syncs_succeeded()?;"),
  ("kuraMarkerRefuses", "self.ensure_journal_syncs_succeeded()?;"),
  ("kuraPruneRefuses", "self.ensure_journal_syncs_succeeded()?;"),
  ("kuraReadSyncedMarker", "fn read_synced_commit_marker(
    &mut self,
    expected: &BlockStoreCommitMarker,
    ) -> Result<Option<BlockStoreCommitMarker>> {
    let marker = self.read_commit_marker()?;
    if marker.as_ref() == Some(expected) && !cfg!(all(test, sumeragi_core_mutation = \"HC816\")) {
    self.confirm_commit_marker(expected)?;
    }
    Ok(marker)
    }"),
  ("kuraConfirmMarker", "fn confirm_commit_marker(&mut self, expected: &BlockStoreCommitMarker) -> Result<()> {
    let path = self.commit_marker_path();
    let parent = path.parent().ok_or_else(|| {
    Error::IO(
    std::io::Error::new(ErrorKind::InvalidInput, \"commit marker has no parent\"),
    path.clone(),
    )
    })?;
    Self::sync_commit_marker_file(&path, parent)?;
    if self.read_commit_marker()?.as_ref() != Some(expected) {
    return Err(Error::IO(
    std::io::Error::new(ErrorKind::InvalidData, \"commit marker changed during sync\"),
    path,
    ));
    }
    Ok(())
    }"),
  ("kuraSyncDue", "fn is_due(&self, now: Instant, force: bool) -> bool {
    match self.mode {
    FsyncMode::Always => self.pending_since.is_some(),
    FsyncMode::Batched => self.pending_since.is_some_and(|pending| {
    force
    || self.interval == Duration::ZERO
    || now.saturating_duration_since(pending) >= self.interval
    }),
    }
    }"),
  ("kuraExactWire", "fn ensure_existing_block_wire_matches(
    &self,
    block: &SignedBlock,
    height: u64,
    canonical_hash: HashOf<BlockHeader>,
    ) -> Result<()> {
    let (wire_len, wire_hash) = Self::canonical_block_wire_identity(block)?;
    let mut store = self.block_store.lock();
    let position = height
    .checked_sub(1)
    .ok_or(Error::CanonicalBlockWireMismatch { height })?;
    let count = store.read_exact_durable_index_count()?;
    if height > count || store.read_block_hash(position)? != canonical_hash {
    return Err(Error::CanonicalBlockWireMismatch { height });
    }
    let slot = store.read_block_index(position)?;
    if slot.length != wire_len {
    return Err(Error::CanonicalBlockWireMismatch { height });
    }
    let bytes = if slot.is_evicted() {
    store
    .read_optional_da_cache(height)?
    .ok_or(Error::CanonicalBlockWireMismatch { height })?
    } else {
    let mut bytes = vec![0; usize::try_from(wire_len)?];
    store.read_block_data(slot.start, &mut bytes)?;
    bytes
    };
    let confirmed = store.read_block_index(position)?;
    if bytes.len() as u64 != wire_len
    || Hash::new(&bytes) != wire_hash
    || confirmed.start != slot.start
    || confirmed.length != slot.length
    || store.read_exact_durable_index_count()? != count
    || store.read_block_hash(position)? != canonical_hash
    {
    return Err(Error::CanonicalBlockWireMismatch { height });
    }
    Ok(())
    }"),
  ("kuraHeightGuard", "fn validate_next_or_existing_block(
    block_data: &[(
    HashOf<BlockHeader>,
    Option<iroha_data_model::block::SharedSignedBlock>,
    )],
    actual_height: u64,
    actual_height_usize: usize,
    block_hash: HashOf<BlockHeader>,
    ) -> Result<()> {
    let expected_next_height = u64::try_from(block_data.len())?.saturating_add(1);
    if actual_height < expected_next_height {
    let index = actual_height_usize.saturating_sub(1);
    if let Some((expected, _)) = block_data.get(index) {
    if *expected == block_hash {
    return Ok(());
    }
    return Err(Error::BlockHeightConflict {
    height: actual_height,
    expected: *expected,
    actual: block_hash,
    });
    }
    }
    if actual_height > expected_next_height {
    return Err(Error::BlockHeightGap {
    expected_next_height,
    actual_height,
    });
    }
    Ok(())
    }"),
  ("kuraMarkerReadback", "if readback.as_ref() == Some(&expected_marker) {
    self.commit_marker_count = count;
    self.commit_marker_pending = None;
    return Ok(());
    }"),
  ("kuraPushStored", "block_data.push((block_hash, Some(block.clone())));")]

end Sumeragi.KuraDurability
