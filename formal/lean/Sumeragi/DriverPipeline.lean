import Sumeragi.DriverBarrier
import Sumeragi.DriverPersistence
import Sumeragi.PrepareReplay
import Sumeragi.SigningRefinement

/-! The ordered actions of one Core instance enter Kernel::route. This projection
follows persistence work to its completion and the consequent Kernel::effect calls.
An effect admitted to that call can still be suppressed by terminal recovery,
recipient filtering or the transport. Successful worker results refer to the
specific in-flight write. File operations below interpret the successful OS calls.

The file projection starts with a fixed destination for the seat. After an offline handover,
`FileRecordStore::write` selects the successor file in the same instance directory. Both paths
use the same atomic writer and directory barrier. The projection assumes the seat assignment
is stable during the write and does not model offline takeover or rollback. -/
namespace Sumeragi.DriverPipeline


structure State where
  writes : DriverPersistence.Queue
  barrier : DriverBarrier.State
  /-- Successful in-flight writes, newest first (proof history). -/
  receipts : List DriverPersistence.Entry := []

def initial (backoff : DriverPersistence.Backoff) (actions bytes : Nat) : State :=
  ⟨DriverPersistence.empty backoff, {effectsLimit := actions, bytesLimit := bytes}, []⟩

def redirect (b : DriverBarrier.State) (pair : Option (Nat × Nat)) : DriverBarrier.State :=
  match pair with
  | none => b
  | some (old, newer) => DriverBarrier.superseded b old newer

private inductive Acknowledgement where | watermark | reported
private def Acknowledgement.read (q : DriverPersistence.Queue) (seq : Nat) : Acknowledgement → Nat
  | .watermark => q.durable
  | .reported => seq
private def Acknowledgement.rust : Acknowledgement → String
  | .watermark => "durable"
  | .reported => "seq"
private def releaseThrough := Acknowledgement.watermark

def routeRecord (s : State) (k : DriverPersistence.Key) (contents : Nat) : State :=
  let (q, old) := DriverPersistence.pushRecord s.writes k contents
  let b := redirect s.barrier (old.map (fun n => (n, q.last)))
  {s with writes := q, barrier := DriverBarrier.persisting b q.last}

def routeHeld (s : State) (a : DriverBarrier.Action) : State × Option DriverBarrier.Action :=
  let (b, effect) := DriverBarrier.admit s.barrier a
  ({s with barrier := b}, effect)

def poll (s : State) (now : DriverPersistence.Time) : State × Option DriverPersistence.Entry :=
  let (q, work) := DriverPersistence.next s.writes now
  ({s with writes := q}, work)

def completeOk (s : State) (seq : Nat) : State × List DriverBarrier.Action :=
  let q := DriverPersistence.done s.writes seq
  let (b, effects) := DriverBarrier.release s.barrier (releaseThrough.read q seq)
  (⟨q, b, (DriverPersistence.accepted s.writes seq).toList ++ s.receipts⟩, effects)

def completeErr (s : State) (seq : Nat) (write : DriverPersistence.Write) (now : DriverPersistence.Time) : State :=
  let (q, pair) := DriverPersistence.failed s.writes seq write now
  {s with writes := q, barrier := redirect s.barrier pair}

/-- The body ledger (`custody`) only reads the record and counts: it moves no write and no
barrier entry. The `HC826` line exists only in that mutation build. -/
def routeRecordRust := "Action::PersistSafety(record) => {
  let safety = record.as_ref();
  let lock = custody::RecordLock::of(safety);
  let signed = custody::SignedViews::of(safety);
  let (seq, superseded) = self.persist.push_record(record);
  if let Some(old) = superseded { self.barrier.superseded(old, seq); }
  self.barrier.persisting(seq);
  self.custody.record_routed(seq, superseded, lock, signed);
  #[cfg(all(test, sumeragi_core_mutation = \"HC826\"))]
  self.release_bodies(seq); }"

def routeHeldRust := "gated => { if let Some(effect) = self.barrier.admit(gated) { self.effect(effect); } }"

/-- `release_bodies` pushes the lock-superseded releases (§7.4 body durability) after the barrier
release: `completeOk` followed by `Reached.release` steps. -/
def completeOkRust := "Ok(()) => { let durable = self.persist.done(seq);
  self.acknowledge_dispatched_prepare(seq, durable);
  for effect in self.barrier.release(" ++ releaseThrough.rust ++ ") { self.effect(effect); }
  #[cfg(not(all(test, sumeragi_core_mutation = \"HC826\")))]
  self.release_bodies(durable); }"

def completeErrRust := "Err(write) => {
  if let Some((old, newer)) = self.persist.failed(seq, write, now) { self.barrier.superseded(old, newer);
    self.custody.superseded(old); } }"

/-- Stages after opening the staging file and splitting the exact record bytes. -/
inductive Stage where | head | tail | syncFile | rename | syncDir
  deriving DecidableEq, Inhabited, Repr

def stages : List Stage := [.head, .tail, .syncFile, .rename, .syncDir]

def Stage.token : Stage → String
  | .head => "faults.before(FsStep::WriteTemp, &temp)?; file.write_all(head)?;"
  | .tail => "faults.before(FsStep::WriteTempRest, &temp)?; file.write_all(tail)?;"
  | .syncFile => "faults.before(FsStep::SyncFile, &temp)?; iroha_fs::sync_file_before_rename(&file)?; drop(file);"
  | .rename => "faults.before(FsStep::Rename, &target)?; fs::rename(&temp, &target)?;"
  | .syncDir => "sync_dir(faults, dir)"

def fileOrderRust := String.intercalate " " (stages.map Stage.token)

/-- The NTFS writer uses the same five stages with a retained handle. A refusal
after the handle rename can leave the complete record visible without an
acknowledgement. Atomic same-volume rename, file flush and write-through
directory metadata are filesystem hypotheses. -/
def Stage.windowsToken : Stage → String
  | .head => "before(AtomicWriteStep::WriteHead, &temporary)?; revalidate()?; file.write_all(head)?;"
  | .tail => "before(AtomicWriteStep::WriteTail, &temporary)?; revalidate()?; file.write_all(tail)?;"
  | .syncFile => "before(AtomicWriteStep::SyncFile, &temporary)?; revalidate()?; file.sync_all()?;
    let staged = snapshot(&file, true, false)?; revalidate()?;"
  | .rename => "before(AtomicWriteStep::Publish, &destination)?; revalidate()?;
    rename_handle(&file, &destination, mode)?; published = true;"
  | .syncDir => "before(AtomicWriteStep::Published, &destination)?; file.sync_all()?;
    if staged.id != snapshot(&file, true, false)?.id { return Err(changed()); }
    before(AtomicWriteStep::SyncDirectory, self.path())?; revalidate()?; self.sync()?;"

def windowsFileOrderRust := String.intercalate " " (stages.map Stage.windowsToken)

structure FileState where
  temporary : List UInt8 := []
  synced : Option (List UInt8) := none
  visible : Option (List UInt8)
  acknowledged : Option (List UInt8)
  deriving DecidableEq, Repr

private def fileStep (s : FileState) (head tail : List UInt8) : Stage → FileState
  | .head => {s with temporary := s.temporary ++ head}
  | .tail => {s with temporary := s.temporary ++ tail}
  | .syncFile => {s with synced := some s.temporary}
  | .rename => {s with visible := s.synced}
  | .syncDir => {s with acknowledged := s.visible}

/-- A false operation result stops the call immediately. 'acknowledged' is the
known durability frontier. An error can leave more data visible on disk. -/
def attempt (s : FileState) (head tail : List UInt8) (ok : Stage → Bool) :
    List Stage → FileState × Bool
  | [] => (s, true)
  | a :: rest => if ok a then attempt (fileStep s head tail a) head tail ok rest else (s, false)

theorem attempt_ok (s : FileState) (h t : List UInt8) (ok : Stage → Bool) (steps : List Stage) :
    (attempt s h t ok steps).2 = true ↔ ∀ a ∈ steps, ok a = true := by
  induction steps generalizing s with
  | nil => simp [attempt]
  | cons a rest ih => cases ha : ok a <;> simp [attempt, ha, ih]

theorem file_success (oldVisible oldAck : Option (List UInt8)) (h t : List UInt8)
    (ok : Stage → Bool) (succeeds : (attempt ⟨[], none, oldVisible, oldAck⟩ h t ok stages).2 = true) :
    (attempt ⟨[], none, oldVisible, oldAck⟩ h t ok stages).1.acknowledged = some (h ++ t) := by
  have all := (attempt_ok ..).mp succeeds
  have each (a : Stage) := all a (by cases a <;> simp [stages])
  simp [stages, attempt, each, fileStep]

theorem failedDirectorySync (v d : Option (List UInt8)) (h t : List UInt8) :
    let result := attempt ⟨[], none, v, d⟩ h t (fun a => a != .syncDir) stages
    result.2 = false ∧ result.1.visible = some (h ++ t) ∧ result.1.acknowledged = d := by
  simp [attempt, stages, fileStep]

/-- Reachability of the joint projection of kernel calls. Delivery and transport
can omit effects after release; persistence progress requires worker service.
The store premise applies only to matching successes. -/
inductive Reached (stored : DriverPersistence.Entry → Prop) : State → Prop where
  | init (backoff actions bytes) : Reached stored (initial backoff actions bytes)
  | record {s} (path : Reached stored s) (k : DriverPersistence.Key) (v : Nat) (room : s.writes.last+1 < 2^64) :
      Reached stored (routeRecord s k v)
  | body {s} (path : Reached stored s) (h bytes : Nat) (room : s.writes.last+1 < 2^64) :
      Reached stored {s with writes := DriverPersistence.push s.writes (.body h bytes)}
  | prune {s} (path : Reached stored s) (h : Nat) (room : s.writes.last+1 < 2^64) :
      Reached stored {s with writes := DriverPersistence.push s.writes (.prune h)}
  /-- `Kernel::release_bodies`: the lock-superseded release (§7.4 body durability). -/
  | release {s} (path : Reached stored s) (h contents : Nat) (room : s.writes.last+1 < 2^64) :
      Reached stored {s with writes := DriverPersistence.push s.writes (.release h contents)}
  | offer {s} (path : Reached stored s) (a : DriverBarrier.Action) : Reached stored (routeHeld s a).1
  | poll {s} (path : Reached stored s) (now) : Reached stored (DriverPipeline.poll s now).1
  | ok {s} (path : Reached stored s) (seq)
      (auth : ∀ e, DriverPersistence.accepted s.writes seq = some e → stored e) : Reached stored (completeOk s seq).1
  | err {s} (path : Reached stored s) (seq write now) (returned : DriverPersistence.ReturnedWrite s.writes seq write) :
      Reached stored (completeErr s seq write now)

theorem writesTrace {stored s} (path : Reached stored s) : DriverPersistence.Trace stored s.writes s.receipts := by
  induction path with
  | init => exact .init _
  | record _ k v room ih => exact .record ih k v room
  | body _ h bytes room ih => exact .push ih (.body h bytes) room
  | prune _ h room ih => exact .push ih (.prune h) room
  | release _ h c room ih => exact .push ih (.release h c) room
  | offer _ _ ih => exact ih
  | poll _ now ih => exact .poll ih now
  | ok _ seq auth ih => exact .acknowledged ih seq auth
  | err _ seq write now returned ih => exact .rejected ih seq write now returned

end Sumeragi.DriverPipeline
