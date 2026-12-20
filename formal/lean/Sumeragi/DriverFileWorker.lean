import Sumeragi.DriverCoupled

/-! The record branch of persist::perform uses the instance/key from its owned
job. It returns that same write on an encoding, filesystem or caught worker
failure. The writer's observable file stages start once its staging file opens. -/
namespace Sumeragi.DriverFileWorker
open DriverPersistence DriverPipeline DriverRecordOrigin DriverTimeoutRelease

abbrev Bytes := List UInt8
abbrev Encode := Key → Nat → Option Bytes

/-- Observations for one particular worker invocation. The stage outcomes include
the corresponding write or sync. Setup covers creation of the directory and
staging file. An exception during the persistence operation can suppress the
worker success even after a filesystem change. -/
structure Invocation where
  seq : Nat
  key : Key
  contents : Nat
  previousVisible : Option Bytes
  previousAck : Option Bytes
  setup : Bool
  step : Stage → Bool
  normal : Bool

def owned (w : Invocation) : Entry := ⟨w.seq,.record w.key w.contents⟩

def run (encode : Encode) (w : Invocation) : FileState × Bool :=
  let prior : FileState := ⟨[],none,w.previousVisible,w.previousAck⟩
  match encode w.key w.contents with
  | none => (prior,false)
  | some bytes =>
    if w.setup then
      let (head,tail) := bytes.splitAt (bytes.length/2)
      let (file,ok) := attempt prior head tail w.step stages
      (file,ok && w.normal)
    else (prior,false)

/-- The evidence used by the persistence trace is membership in a log of actual
worker invocations. Only record entries need file evidence in this projection. -/
def Written (encode : Encode) (log : List Invocation) (e : Entry) : Prop :=
  match e.write with
  | .record _ _ => ∃ w ∈ log, owned w = e ∧ (run encode w).2 = true
  | _ => True

/-- A successful return implies successful encoding, both writes, both syncs and
rename. The acknowledged bytes are exactly the encoding of the indicated job. -/
theorem success {encode w} (ok : (run encode w).2 = true) :
    ∃ bytes, encode w.key w.contents = some bytes ∧ w.setup = true ∧ w.normal = true ∧
      (∀ stage ∈ stages, w.step stage = true) ∧
      (run encode w).1.acknowledged = some bytes := by
  cases code : encode w.key w.contents with
  | none => simp [run,code] at ok
  | some bytes =>
    cases setup : w.setup with
    | false => simp [run,code,setup] at ok
    | true =>
      let initial : FileState := ⟨[],none,w.previousVisible,w.previousAck⟩
      let head := bytes.take (bytes.length/2)
      let tail := bytes.drop (bytes.length/2)
      have eq : run encode w =
          ((attempt initial head tail w.step stages).1,(attempt initial head tail w.step stages).2 && w.normal) := by
        simp [run,code,setup,List.splitAt_eq,initial,head,tail]
      rw [eq] at ok
      obtain ⟨yes,normal⟩ := Bool.and_eq_true_iff.mp ok
      have written := file_success w.previousVisible w.previousAck head tail w.step yes
      exact ⟨bytes,rfl,rfl,normal,(attempt_ok ..).mp yes,by simpa [eq,head,tail] using written⟩

private theorem acceptedOwned {s : DriverPipeline.State} {w : Invocation} (flight : s.writes.flight = some (owned w))
    {e} (hit : accepted s.writes w.seq = some e) : e = owned w :=
  Option.some.inj (((accepted_iff ..).mp hit).1.symm.trans flight)

/-- The record result comes from the file operation. Body and prune use a separate
store, whose return value is an input to this projection. The worker owns the
entry until it reports the result, including when it must return it for retry. -/
inductive Completion where
  | record (w : Invocation)
  | body (seq height contents : Nat) (ok full : Bool)
  | prune (seq height : Nat) (ok : Bool)

def Completion.entry : Completion → Entry
  | .record w => owned w
  | .body seq h v _ _ => ⟨seq,.body h v⟩
  | .prune seq h _ => ⟨seq,.prune h⟩

def Completion.ok (encode : Encode) : Completion → Bool
  | .record w => (run encode w).2
  | .body _ _ _ ok _ | .prune _ _ ok => ok

def Completion.observed (log : List Invocation) : Completion → Prop
  | .record w => w ∈ log
  | .body .. | .prune .. => True

/-- The store refused the body for capacity (only a body store refuses so). -/
def Completion.full : Completion → Bool
  | .body _ _ _ _ full => full
  | .record _ | .prune .. => false

def Completion.finish (job : Completion) (encode : Encode) (s : DriverPipeline.State) (now : Time) :=
  if job.ok encode then completeOk s job.entry.seq
  else completeErr s job.entry.seq job.entry.write job.full now

/-- Service the record-store branch using its computed file result. -/
def complete (encode : Encode) (s : DriverPipeline.State) (w : Invocation) (now : Time) :=
  (Completion.record w).finish encode s now

private theorem complete_record (encode : Encode) (s : DriverPipeline.State) (w : Invocation) (now : Time) :
    complete encode s w now = if (run encode w).2 then completeOk s w.seq
      else completeErr s w.seq (owned w).write false now := rfl

/-- An actual release by a job that is not a capacity refusal identifies a
successful completion of the dispatched job. A body or prune completion can drain
effects already covered by a record. A capacity refusal of a body releases through
its sequence number (`DriverPipeline.refusedRelease`) and is excluded here. -/
theorem Completion.releasing {job : Completion} {encode log} {s : DriverPipeline.State} {now a}
    (seen : job.observed log) (flight : s.writes.flight = some job.entry)
    (kept : job.full = false ∨ job.ok encode = true)
    (released : a ∈ (job.finish encode s now).2) :
    job.finish encode s now = completeOk s job.entry.seq ∧
    ∀ e, accepted s.writes job.entry.seq = some e → Written encode log e := by
  cases ok : job.ok encode with
  | false =>
    have full : job.full = false := by simpa [ok] using kept
    simp [finish, ok, full, DriverPipeline.completeErr_unfull] at released
  | true =>
    refine ⟨by simp [finish,ok],?_⟩
    intro e hit
    have same := Option.some.inj (((accepted_iff ..).mp hit).1.symm.trans flight)
    rw [same]
    cases job with
    | record w => exact ⟨w,seen,rfl,ok⟩
    | body => trivial
    | prune => trivial

/-- The corresponding kernel transition needs only the matching worker job and
its occurrence in the log. The file-store premise for the genuine success case
is derived from the operation. An error hands back the owned payload. -/
theorem completed {encode log k origin mark admit s}
    (path : After (Written encode log) k origin mark admit s)
    (w : Invocation) (observed : w ∈ log) (flight : s.writes.flight = some (owned w)) (now : Time) :
    After (Written encode log) k origin mark admit (complete encode s w now).1 := by
  cases result : (run encode w).2 with
  | false =>
    simp only [complete_record,result,Bool.false_eq_true,if_false]
    apply After.err path
    intro e hit
    rw [acceptedOwned flight hit]
  | true =>
    simp only [complete_record,result,if_true]
    apply After.ok path
    intro e hit
    rw [acceptedOwned flight hit]
    exact ⟨w,observed,rfl,result⟩

/-- A released occurrence is covered by a specific successful invocation for
the most recently acknowledged record of this owner. All file stages returned
success for that invocation, and its durable bytes decode via the same producer
interface used when the record was enqueued. -/
theorem releasedFile {encode log owner origin mark admit s rs a}
    (path : After (Written encode log) owner origin mark admit s) (marked : mark a)
    (out : ToEffect (Written encode log) s a rs) :
    ∃ w ∈ log, ∃ bytes, origin ≤ w.seq ∧ w.key = owner ∧ lastFile owner rs = some (owned w) ∧
      admit owner w.contents ∧ encode owner w.contents = some bytes ∧
      (∀ stage ∈ stages, w.step stage = true) ∧ (run encode w).1.acknowledged = some bytes := by
  obtain ⟨n,c,lo,last,written,src⟩ := receiptSource path marked out
  obtain ⟨w,mem,eq,ok⟩ := written
  obtain ⟨bytes,code,_,_,all,file⟩ := success ok
  cases w with
  | mk seq key contents v ack prep steps normal =>
    cases eq
    exact ⟨_,mem,bytes,lo,rfl,last,src,code,all,file⟩


/-- The native codec is an interface of the universal proof. Only bytes for
which encoding succeeds need a round trip. The concrete replay checks both
the Rust decoder and the on-disk bytes. -/
structure Codec where
  encode : Encode
  read : Key → Bytes → Option Nat
  roundTrip : ∀ k n bytes, encode k n = some bytes → read k bytes = some n

/-- Recover the owned invocation and round-tripped bytes for a particular
accepted record. The same lemma applies to every consensus signing phase. -/
theorem recordReceipt {codec : Codec} {log n k token}
    (written : Written codec.encode log ⟨n,.record k token⟩) :
    ∃ w ∈ log, ∃ bytes, owned w = ⟨n,.record k token⟩ ∧ w.seq = n ∧ w.key = k ∧
      (run codec.encode w).1.acknowledged = some bytes ∧ codec.read k bytes = some token := by
  obtain ⟨w,mem,entry,ok⟩ := written
  obtain ⟨bytes,encoded,_,_,_,ack⟩ := success ok
  cases w
  cases entry
  exact ⟨_,mem,bytes,rfl,rfl,rfl,ack,codec.roundTrip _ _ _ encoded⟩

open DriverCoupled DriverTimeoutReservation in
/-- Join the signed reducer action, actual file result, newest per-key receipt
and restored Prepare/Commit guards. The worker completing now can be writing
for a different key. The witness is for the original validator and instance. -/
theorem releasedTimeout {c : Config α ε σ} (codec : Codec) (log : List Invocation)
    {origin before request s d} (history : DriverCoupled.Trace c (Written codec.encode log) origin before request s d)
    (finishing : Invocation) (ran : finishing ∈ log) (inFlight : d.writes.flight = some (owned finishing))
    (now : Time) (sent : c.broadcast (chosen before request) ∈ (complete codec.encode d finishing now).2) :
    let r := chosen before request
    ∃ sig w bytes next, w ∈ log ∧
      c.sign c.slot ⟨c.domain,r.view,r.carried.map c.qcView⟩ = some sig ∧
      buildTimeout c.domain c.slot c.index c.qcView r c.sign = some ⟨c.domain,r,c.index,sig⟩ ∧
      origin ≤ w.seq ∧ w.key = c.owner ∧
      lastFile c.owner (complete codec.encode d finishing now).1.receipts = some (owned w) ∧
      codec.encode c.owner w.contents = some bytes ∧ (run codec.encode w).1.acknowledged = some bytes ∧
      (∀ stage ∈ stages, w.step stage = true) ∧
      (codec.read c.owner bytes).bind c.decode = some next ∧ RestartFence r next := by
  cases ok : (run codec.encode finishing).2 with
  | false => simp [complete_record, ok, DriverPipeline.completeErr_unfull] at sent
  | true =>
    have auth : ∀ e, accepted d.writes finishing.seq = some e → Written codec.encode log e := by
      intro e hit
      rw [acceptedOwned inFlight hit]
      exact ⟨finishing,ran,rfl,ok⟩
    have passed : ToEffect (Written codec.encode log) d (c.broadcast (chosen before request))
        (completeOk d finishing.seq).1.receipts :=
      .released finishing.seq auth (by simpa [complete_record,ok] using sent)
    obtain ⟨sig,n,contents,next,signature,wire,lo,file,disk,decoded,fence⟩ := published history passed
    obtain ⟨w,mem,entry,wrote⟩ := disk
    obtain ⟨bytes,code,_,_,stagesOk,ack⟩ := success wrote
    have k : w.key = c.owner := by
      exact congrArg (fun (e : Entry) => match e.write with | .record x _ => x | _ => c.owner) entry
    have seq : w.seq = n := congrArg Entry.seq entry
    have full : w.contents = contents :=
      congrArg (fun (e : Entry) => match e.write with | .record _ x => x | _ => 0) entry
    rw [k] at code
    obtain rfl := full
    exact ⟨sig,w,bytes,next,mem,signature,wire,seq ▸ lo,k,by simpa [complete_record,ok,entry] using file,
      code,ack,stagesOk,by simp [codec.roundTrip _ _ _ code,decoded],fence⟩

end Sumeragi.DriverFileWorker
