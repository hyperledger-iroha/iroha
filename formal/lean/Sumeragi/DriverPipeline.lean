import Sumeragi.DriverBarrier
import Sumeragi.DriverPersistence
import Sumeragi.SigningRefinement

/-! The ordered actions of one Core instance enter Kernel::route. This projection
follows persistence work to its completion and the consequent Kernel::effect calls.
An effect admitted to that call can still be suppressed by terminal recovery,
recipient filtering or the transport. Successful worker results refer to the
specific in-flight write. File operations below interpret the successful OS calls.
The body bookkeeping of both completion arms (`body_resolved`, `unstored` and the
`BodyStoreFull` report) touches neither the queue nor the barrier: it decides which
Core inputs wait for a body and which sends the kernel filters, outside this projection
(`DriverBodyHold`). Two body steps do touch the barrier: `route` makes a proposal, a
Prepare vote or a dissemination of a block wait for the latest queued write of its body
(`routeBound`, with the sequence `body_bound` chose), and a capacity refusal releases
the effects that waited through the refused sequence number. -/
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

/-- `route`'s body bound (§7.4 body durability). -/
def routeBound (s : State) (seq : Nat) : State :=
  {s with barrier := DriverBarrier.awaiting s.barrier seq}

/-- A capacity refusal is final and every earlier write is resolved, so the effects
that waited through the refused sequence number go on. -/
def refusedRelease (b : DriverBarrier.State) (seq : Nat) :
    DriverPersistence.Failure → DriverBarrier.State × List DriverBarrier.Action
  | .refused => DriverBarrier.release b seq
  | _ => (b, [])

def completeErr (s : State) (seq : Nat) (write : DriverPersistence.Write) (full : Bool)
    (now : DriverPersistence.Time) : State × List DriverBarrier.Action :=
  let (q, failure) := DriverPersistence.failed s.writes seq write full now
  let (b, effects) := refusedRelease (redirect s.barrier failure.pair) seq failure
  ({s with writes := q, barrier := b}, effects)

/-- A failure that is not a capacity refusal releases nothing. -/
theorem completeErr_unfull (s : State) (seq : Nat) (w : DriverPersistence.Write) (now : DriverPersistence.Time) :
    (completeErr s seq w false now).2 = [] := by
  show (refusedRelease _ seq (DriverPersistence.failed s.writes seq w false now).2).2 = []
  cases hf : (DriverPersistence.failed s.writes seq w false now).2 with
  | refused => exact absurd (DriverPersistence.failed_refused_full hf) (by simp)
  | _ => rfl

def routeRecordRust := "Action::PersistSafety(record) => {
  let (seq, superseded) = self.persist.push_record(record);
  if let Some(old) = superseded { self.barrier.superseded(old, seq); }
  self.barrier.persisting(seq); }"

def routeBoundRust := "if let Some(seq) = self.body_bound(&action) { self.barrier.awaiting(seq); }"

def routeHeldRust := "gated => { if let Some(effect) = self.barrier.admit(gated) { self.effect(effect); } }"

def completeOkRust := "Ok(()) => { let durable = self.persist.done(seq);
  if let Some((block_hash, _)) = self.body_resolved(seq, true) { self.unstored.remove(&block_hash); }
  for effect in self.barrier.release(" ++ releaseThrough.rust ++ ") { self.effect(effect); } }"

def completeErrRust := "Err(failed) => match self.persist.failed(seq, failed, now) {
  Failure::Superseded { old, newer } => self.barrier.superseded(old, newer),
  Failure::Pruned => { self.body_resolved(seq, false); }
  Failure::Refused(_) => {
    if let Some((block_hash, height)) = self.body_resolved(seq, false) {
      self.unstored.insert(block_hash, height);
      self.out.push_back(Op::Report(Report::Fault(LocalFault::BodyStoreFull { height, block_hash },)));
    }
    for effect in self.barrier.release(seq) { self.effect(effect); } }
  Failure::Retried | Failure::Unknown => {} }"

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
  | offer {s} (path : Reached stored s) (a : DriverBarrier.Action) : Reached stored (routeHeld s a).1
  | bound {s} (path : Reached stored s) (seq : Nat)
      (live : ∃ e ∈ DriverPersistence.live s.writes, e.seq = seq) : Reached stored (routeBound s seq)
  | poll {s} (path : Reached stored s) (now) : Reached stored (DriverPipeline.poll s now).1
  | ok {s} (path : Reached stored s) (seq)
      (auth : ∀ e, DriverPersistence.accepted s.writes seq = some e → stored e) : Reached stored (completeOk s seq).1
  | err {s} (path : Reached stored s) (seq write full now)
      (returned : DriverPersistence.ReturnedWrite s.writes seq write) :
      Reached stored (completeErr s seq write full now).1

theorem writesTrace {stored s} (path : Reached stored s) : DriverPersistence.Trace stored s.writes s.receipts := by
  induction path with
  | init => exact .init _
  | record _ k v room ih => exact .record ih k v room
  | body _ h bytes room ih => exact .push ih (.body h bytes) room
  | prune _ h room ih => exact .push ih (.prune h) room
  | offer _ _ ih | bound _ _ _ ih => exact ih
  | poll _ now ih => exact .poll ih now
  | ok _ seq auth ih => exact .acknowledged ih seq auth
  | err _ seq write full now returned ih => exact .rejected ih seq write full now returned

end Sumeragi.DriverPipeline
