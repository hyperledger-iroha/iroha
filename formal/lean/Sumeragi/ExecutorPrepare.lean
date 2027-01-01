import Sumeragi.KuraAppend

/-! StateExecutor preparation on a normally serviced request. The execution
owner names the original graph and its immutable preimage. Native historical
lookup, PoP admission, aggregate and witness verification, cold execution,
encoding and allocation are observations of calls on the indicated inputs.
A staged write replaces the one shared slot. No write leaves it untouched.
The model does not infer effects from a lost reply or an unwind. -/
namespace Sumeragi.ExecutorPrepare
open KuraAppend

inductive Failure where
  | retry
  | deferred (original : CommitApply.Refusal)
  | recovery
  | recoveryRefusal (owner : Nat)
  deriving DecidableEq, Repr

def Failure.reply : Failure → CommitWorker.Outcome (Option Nat)
  | .retry => .retryable
  | .deferred r => .deferred r
  | .recovery => .recoveryRequired
  | .recoveryRefusal id => .recoveryRefusal id

/-- A failed immutable part either keeps the original local refusal or
latches recovery on a permanent source/custody error. -/
inductive PartError where
  | localRefusal (original : CommitApply.Refusal)
  | permanent
  deriving DecidableEq, Repr

structure Slots where
  header : Option Bytes := none
  qc : Option Bytes := none
  availability : Option Bytes := none
  deriving DecidableEq, Repr

structure Encoding where
  header : Except PartError Bytes
  qc : Except PartError Bytes
  availability : Except PartError Bytes

inductive Encoded where
  | stopped (retained : Slots) (why : PartError)
  | complete (header qc availability : Bytes)
  deriving DecidableEq, Repr

def fill (slot : Option Bytes) (attempt : Except PartError Bytes) :=
  match slot with
  | some bytes => Except.ok bytes
  | none => attempt

def encode (s : Slots) (e : Encoding) : Encoded :=
  match fill s.header e.header with
  | .error why => .stopped s why
  | .ok h => match fill s.qc e.qc with
    | .error why => .stopped {s with header := some h} why
    | .ok q => match fill s.availability e.availability with
      | .error why => .stopped {s with header := some h, qc := some q} why
      | .ok a => .complete h q a

inductive Phase where
  | executed
  | encoding (qc : QC) (slots : Slots)
  /-- The journal is the charged network-input hash buffer of this live owner. -/
  | certifying (qc : QC) (parts : Certificate) (journalHeld : Bool)
  | ready (qc : QC) (staged : Frame) (published : Bool)
  | consuming
  deriving DecidableEq, Repr

structure Live where
  header : Header
  availability : Bytes
  source : Source
  owner : Nat
  overlay : Option Nat
  witness : Option Nat
  blockHash : Nat
  result : Nat
  preimage : Bytes
  origin : Option Bool
  phase : Phase
  deriving DecidableEq, Repr

structure Pending where
  /-- Allocation identity of the immutable event block retained for notification. -/
  eventBlock : Nat
  origin : Bool
  deriving DecidableEq, Repr

structure State where
  recovery : Bool
  pending : Option Pending
  live : Option Live

/-- The post-execution live slot is observed even on errors. A returned
hash only signals presence here. The actual result comes from the live owner. -/
structure Cold where
  reply : Except Failure (Option Nat)
  live : Option Live
  recovery : Bool

structure Inputs where
  pool : Nat
  /-- False selects the forward driver call. True selects historical replay. -/
  origin : Bool
  authority : Except Failure (Nat × Config)
  admittedKeys : Bool
  verifiedQC : Bool
  applied : UInt64 × Nat
  /-- Parent hash projected from the same immutable header. -/
  parentHash : Nat
  execute : Cold
  verifiedWitness : Bool
  encoding : Encoding
  journalError : Option CommitApply.Refusal
  reserveError : Option Failure
  certificateError : Option PartError
  /-- Native frame fields after attaching the certificate to the same graph. -/
  attach : Nat → Certificate → Frame

structure Result where
  reply : CommitWorker.Outcome (Option Nat)
  live : Option Live
  staged : Option (Nat × Frame) := none
  recovery : Bool := false
  deriving DecidableEq, Repr

def frame (i : Inputs) (l : Live) (cert : Certificate) : Frame :=
  {i.attach l.owner cert with pool := some i.pool, cert := some cert}

def sealed (l : Live) (origin : Bool) (q : QC) (f : Frame) : Live :=
  {l with origin := some origin, phase := .ready q f false}

private def refuse (live : Option Live) (why : Failure) : Result :=
  {reply := why.reply, live}

private def partFailure (l : Live) : PartError → Result
  | .localRefusal r => refuse (some l) (.deferred r)
  | .permanent => {reply := .recoveryRequired, live := some l, recovery := true}

def certify (i : Inputs) (l : Live) (q : QC) (c : Certificate) (journalHeld : Bool) : Result :=
  let retained := fun held => {l with origin := some i.origin, phase := .certifying q c held}
  match if journalHeld then none else i.journalError with
  | some r => refuse (some (retained false)) (.deferred r)
  | none => match i.reserveError with
    | some why => refuse (some (retained true)) why
    | none => match i.certificateError with
      | some why => partFailure (retained true) why
      | none =>
        let f := frame i l c
        {reply := .ok (some l.result), live := some (sealed l i.origin q f),
         staged := some (q.fields.value.blockHash, f)}

def encodeLive (i : Inputs) (l : Live) (q : QC) (slots : Slots) : Result :=
  match encode slots i.encoding with
  | .stopped retained why =>
    partFailure {l with origin := some i.origin, phase := .encoding q retained} why
  | .complete h v a => certify i l q ⟨some i.pool, h, v, a, l.preimage⟩ false

def sameBody (l : Live) (b : Body) : Bool :=
  l.header == b.header && l.availability == b.availability && l.source == b.source

/-- The pending event retains one handle. The decision is read from the
published execution and must share that exact immutable allocation. -/
def pendingMatches (p : Pending) (live : Option Live) (b : Body) (q : QC) : Bool :=
  live.any fun l => sameBody l b && match l.phase with
    | .ready original f true => original == q && p.eventBlock == f.id
    | _ => false

private def usable (q : QC) : Phase → Bool
  | .encoding original _ | .certifying original _ _ => original == q
  | .executed => true
  | _ => false

def prepareLive (i : Inputs) (l : Live) (b : Body) (q : QC) : Result :=
  let reject := refuse (some l) .retry
  if !sameBody l b || (l.origin.isSome && l.origin != some i.origin) then reject
  else match l.phase with
    | .ready original f _ =>
      if original = q then
        {reply := .ok (some l.result), live := some l, staged := some (l.blockHash, f)}
      else reject
    | phase =>
      if !usable q phase then reject
      else if l.result ≠ q.fields.value.result then {reply := .ok (some l.result), live := some l}
      else match phase with
        | .executed =>
          if l.overlay = none then reject
          else if l.witness = none then refuse (some l) .recovery
          else if i.verifiedWitness then encodeLive i l q {} else reject
        | .encoding _ slots => encodeLive i l q slots
        | .certifying _ c held => certify i l q c held
        | _ => reject

def binds (b : Body) (q : QC) : Bool :=
  q.fields.kind == .commit && q.fields.height == b.header.height &&
  q.fields.instanceId == b.header.instanceId && q.fields.epoch == b.header.epoch &&
  q.fields.value.blockHash == b.header.hash

def parentApplied (i : Inputs) (b : Body) : Bool :=
  b.header.height.toNat == min (i.applied.1.toNat + 1) (2^64 - 1) &&
    i.parentHash == i.applied.2

def protects : Phase → Bool
  | .executed | .ready _ _ true => false
  | _ => true

def authenticated (l : Live) (b : Body) (q : QC) : Bool :=
  l.blockHash == q.fields.value.blockHash && sameBody l b &&
    match l.phase with
    | .ready original _ _ => original == q
    | _ => false

def verify (i : Inputs) (b : Body) : Option Failure :=
  match i.authority with
  | .error why => some why
  | .ok (instanceId, cfg) =>
    if b.source.instanceId == instanceId && b.source.config == cfg &&
        i.admittedKeys && i.verifiedQC then none else some .retry

private def cold (i : Inputs) (b : Body) (q : QC) : Result :=
  let live := i.execute.live
  match i.execute.reply with
  | .error why =>
    let reply := match why with
      | .recoveryRefusal id => CommitWorker.Outcome.recoveryRefusal id
      | _ => if i.execute.recovery then .recoveryRequired else why.reply
    {reply, live, recovery := i.execute.recovery}
  | .ok none => {reply := .ok none, live}
  | .ok (some _) => match live with
    | none => refuse none .retry
    | some l => prepareLive i l b q

private def selectLive (i : Inputs) (s : State) (b : Body) (q : QC) : Result :=
  match s.live with
  | some l =>
    if l.blockHash = q.fields.value.blockHash then prepareLive i l b q
    else if protects l.phase || !parentApplied i b then refuse s.live .retry
    else cold i b q
  | none => if parentApplied i b then cold i b q else refuse none .retry

def prepare (i : Inputs) (s : State) (b : Body) (q : QC) : Result :=
  if b.availabilityPool != some i.pool || b.payloadPool != some i.pool || s.recovery then
    {reply := .recoveryRequired, live := s.live, recovery := s.recovery}
  else match s.pending with
    | some p =>
      if pendingMatches p s.live b q && p.origin == i.origin then
        {reply := .ok (some q.fields.value.result), live := s.live}
      else refuse s.live .retry
    | none =>
      if !binds b q then refuse s.live .retry
      else match if s.live.any (fun l => authenticated l b q) then none else verify i b with
        | some why => refuse s.live why
        | none => selectLive i s b q

def application (app : CommitWorker.Backend) (bodyOf : Nat → Body) (i : Inputs) (s : State) :
    CommitWorker.Backend :=
  {app with prepare := fun h => (prepare i s (bodyOf h.body) h.qc).reply}

/-- Preconditions for ordinary preparation, before inspecting the local result.
Either a retained overlay matches or the applied parent permits cold execution. -/
structure Executed (i : Inputs) (s : State) (b : Body) (q : QC) (l : Live) : Prop where
  admitted : b.availabilityPool = some i.pool ∧ b.payloadPool = some i.pool
  normal : s.recovery = false
  idle : s.pending = none
  bound : binds b q = true
  authority : i.authority = .ok (b.source.instanceId, b.source.config)
  keys : i.admittedKeys = true
  checked : i.verifiedQC = true
  retained : s.live = some l ∨
    (s.live = none ∧ parentApplied i b = true ∧
      i.execute.reply = .ok (some l.result) ∧ i.execute.live = some l ∧ i.execute.recovery = false)
  header : l.header = b.header
  availability : l.availability = b.availability
  source : l.source = b.source
  hash : l.blockHash = q.fields.value.blockHash
  phase : l.phase = .executed
  origin : l.origin = none

structure Fresh (i : Inputs) (s : State) (b : Body) (q : QC) (l : Live) (cert : Certificate)
    : Prop extends Executed i s b q l where
  result : l.result = q.fields.value.result
  overlay : l.overlay ≠ none
  witness : l.witness ≠ none
  checkedWitness : i.verifiedWitness = true
  headerBytes : i.encoding.header = .ok cert.consensusHeader
  qcBytes : i.encoding.qc = .ok cert.commitQC
  availabilityBytes : i.encoding.availability = .ok cert.availability
  preimage : cert.resultPreimage = l.preimage
  pool : cert.pool = some i.pool
  journal : i.journalError = none
  reserved : i.reserveError = none
  attached : i.certificateError = none

theorem executedPath {i s b q l} (ok : Executed i s b q l) :
    prepare i s b q = prepareLive i l b q := by
  have verified : verify i b = none := by
    simp [verify, ok.authority, ok.keys, ok.checked]
  simp only [prepare, ok.admitted.1, ok.admitted.2, ok.normal, ok.idle, ok.bound, verified,
    bne_self_eq_false, Bool.false_or, Bool.not_true, Bool.false_eq_true, ↓reduceIte, ite_self]
  rcases ok.retained with old | ⟨empty, parent, done, live, _⟩
  · simp [selectLive, old, ok.hash]
  · simp [selectLive, empty, parent, cold, done, live]

/-- A result disagreement reaches the FIFO with the local result. No witness
or encoding outcome can stage a frame or replace the execution on this path. -/
theorem mismatch {i s b q l} (ok : Executed i s b q l)
    (different : l.result ≠ q.fields.value.result) :
    prepare i s b q = {reply := .ok (some l.result), live := some l} := by
  rw [executedPath ok]
  simp [prepareLive, sameBody, ok.header, ok.availability, ok.source, ok.origin, ok.phase,
    usable, different]

theorem freshProgress {i s b q l cert} (ok : Fresh i s b q l cert) :
    (prepare i s b q).reply = .ok (some q.fields.value.result) ∧
    (prepare i s b q).staged = some (q.fields.value.blockHash, frame i l cert) ∧
    (prepare i s b q).live = some (sealed l i.origin q (frame i l cert)) := by
  have parts : Certificate.mk (some i.pool) cert.consensusHeader cert.commitQC
      cert.availability l.preimage = cert := by rw [← ok.pool, ← ok.preimage]
  rw [executedPath ok.toExecuted]
  simp [prepareLive, sameBody, ok.header, ok.availability, ok.source, ok.origin, ok.phase,
    usable, ok.result, ok.overlay, ok.witness, ok.checkedWitness, encodeLive, encode, fill,
    ok.headerBytes, ok.qcBytes, ok.availabilityBytes, parts, certify, ok.journal, ok.reserved, ok.attached]

/-- Exact retries can restage the retained allocation even after its historical
schedule retires. There is no hypothesis on fresh authentication or encoding. -/
theorem restage {i : Inputs} {b : Body} {l : Live} {q : QC} {f published}
    (pools : b.availabilityPool = some i.pool ∧ b.payloadPool = some i.pool)
    (bound : binds b q = true) (hash : l.blockHash = q.fields.value.blockHash)
    (body : sameBody l b = true) (origin : l.origin = some i.origin)
    (ready : l.phase = .ready q f published) :
    prepare i ⟨false,none,some l⟩ b q =
      {reply := .ok (some l.result), live := some l, staged := some (q.fields.value.blockHash,f)} := by
  simp [prepare, pools.1, pools.2, bound, authenticated, hash, body, ready, selectLive,
    prepareLive, origin]

theorem pendingRetry (i : Inputs) (b : Body) (q : QC) (p : Pending) (live : Option Live)
    (pools : b.availabilityPool = some i.pool ∧ b.payloadPool = some i.pool) :
    prepare i ⟨false,some p,live⟩ b q =
      if pendingMatches p live b q && p.origin == i.origin then
        {reply := .ok (some q.fields.value.result), live}
      else {reply := .retryable, live} := by
  simp [prepare, pools.1, pools.2, refuse, Failure.reply]

theorem pendingMatches_iff (p : Pending) (live : Option Live) (b : Body) (q : QC) :
    pendingMatches p live b q = true ↔
      ∃ l f, live = some l ∧ sameBody l b = true ∧ l.phase = .ready q f true ∧ p.eventBlock = f.id := by
  cases live with
  | none => simp [pendingMatches]
  | some l =>
    cases h : l.phase with
    | ready original f published => cases published <;> simp [pendingMatches,h,and_assoc]
    | _ => simp [pendingMatches,h]

/-- Before publication finishes, another block cannot evict the original
owner, even if it authenticates and its parent has already been applied. -/
theorem noEviction (i : Inputs) (b : Body) (q : QC) (l : Live)
    (busy : protects l.phase = true) (other : l.blockHash ≠ q.fields.value.blockHash) :
    let r := prepare i ⟨false,none,some l⟩ b q
    r.live = some l ∧ r.staged = none := by
  simp only [prepare, selectLive, other, busy, Bool.true_or, ↓reduceIte]
  split <;> first | exact ⟨rfl,rfl⟩ | skip
  split <;> first | exact ⟨rfl,rfl⟩ | skip
  split <;> exact ⟨rfl,rfl⟩

/-- A different full QC is rejected even if its result and block hash match. -/
theorem noSubstitution (i : Inputs) (b : Body) (q original : QC) (l : Live)
    (different : original ≠ q)
    (owned : (∃ slots, l.phase = .encoding original slots) ∨
      (∃ cert held, l.phase = .certifying original cert held) ∨
      (∃ f published, l.phase = .ready original f published)) :
    prepareLive i l b q = {reply := .retryable, live := some l} := by
  rcases owned with ⟨slots,h⟩ | ⟨cert,held,h⟩ | ⟨f,published,h⟩ <;>
    simp [prepareLive, h, usable, different, refuse, Failure.reply]

def Encoded.slots : Encoded → Slots
  | .stopped retained _ => retained
  | .complete h q a => ⟨some h, some q, some a⟩

private theorem filled {old op bytes} (h : fill old op = .ok bytes) :
    old ≠ none → some bytes = old := by
  cases old <;> simp_all [fill]

/-- Every occupied slot survives each subsequent encoding call, including a
refusal in any later slot. This holds for arbitrary encoder observations. -/
theorem retainedBytes (s : Slots) (e : Encoding) :
    let t := (encode s e).slots
    (s.header ≠ none → t.header = s.header) ∧
    (s.qc ≠ none → t.qc = s.qc) ∧
    (s.availability ≠ none → t.availability = s.availability) := by
  unfold encode
  split
  · exact ⟨fun _ => rfl, fun _ => rfl, fun _ => rfl⟩
  · rename_i _ h
    split
    · exact ⟨filled h, fun _ => rfl, fun _ => rfl⟩
    · rename_i _ v
      split
      · exact ⟨filled h, filled v, fun _ => rfl⟩
      · rename_i _ a
        exact ⟨filled h, filled v, filled a⟩

/-- A resource refusal retains the successfully filled prefix and the original
QC and telemetry origin, and gives the driver that same typed refusal. -/
theorem encodingRefusal {i : Inputs} {s retained : Slots} {r} (l : Live) (q : QC)
    (stop : encode s i.encoding = .stopped retained (.localRefusal r)) :
    encodeLive i l q s =
      {reply := .deferred r,
       live := some {l with origin := some i.origin, phase := .encoding q retained}} := by
  rw [encodeLive, stop]
  rfl

/-- Failure to acquire the hash journal precedes shell reservation and retains
the original owner and all encoded parts without staging anything. -/
theorem journalRefusal {i : Inputs} (l : Live) (q : QC) (c : Certificate)
    {r} (failure : i.journalError = some r) :
    certify i l q c false =
      {reply := .deferred r, live := some {l with origin := some i.origin, phase := .certifying q c false}} := by
  simp [certify, failure, refuse, Failure.reply]

/-- A retry after journal refusal can stage the same certificate and execution
without a new witness, execution or encoding. -/
theorem journalRetry {i later : Inputs} {b : Body} {l : Live} {q : QC}
    (c : Certificate) {r} (failure : i.journalError = some r)
    (sameOrigin : later.origin = i.origin)
    (pools : b.availabilityPool = some later.pool ∧ b.payloadPool = some later.pool)
    (bound : binds b q = true) (checked : verify later b = none)
    (hash : l.blockHash = q.fields.value.blockHash) (body : sameBody l b = true)
    (result : l.result = q.fields.value.result)
    (journal : later.journalError = none) (reserved : later.reserveError = none)
    (attached : later.certificateError = none) :
    let first := certify i l q c false
    let next := prepare later ⟨first.recovery,none,first.live⟩ b q
    next.reply = .ok (some q.fields.value.result) ∧
    next.staged = some (q.fields.value.blockHash,frame later l c) ∧
    next.live = some (sealed l later.origin q (frame later l c)) := by
  simp [sameBody] at body
  simp only [journalRefusal l q c failure]
  simp [prepare, pools.1, pools.2, bound, checked, selectLive, prepareLive, sameBody,
    body.1.1, body.1.2, body.2, hash, sameOrigin, usable, result, certify,
    journal, reserved, attached, frame, sealed]

/-- Certificate control admission can fail after all three wires were produced.
The next normally authenticated prepare on this owner needs no encoder, witness
or execution success. It reuses the journal even if fresh admission would fail. -/
theorem certificateRetry {i later : Inputs} {b : Body} {l : Live} {q : QC}
    (c : Certificate) (r : CommitApply.Refusal)
    (journal : i.journalError = none)
    (failure : i.reserveError = some (.deferred r) ∨
      (i.reserveError = none ∧ i.certificateError = some (.localRefusal r)))
    (sameOrigin : later.origin = i.origin)
    (pools : b.availabilityPool = some later.pool ∧ b.payloadPool = some later.pool)
    (bound : binds b q = true) (checked : verify later b = none)
    (hash : l.blockHash = q.fields.value.blockHash) (body : sameBody l b = true)
    (result : l.result = q.fields.value.result)
    (reserved : later.reserveError = none) (attached : later.certificateError = none) :
    let first := certify i l q c false
    let next := prepare later ⟨first.recovery,none,first.live⟩ b q
    first.reply = .deferred r ∧ first.staged = none ∧
    next.reply = .ok (some q.fields.value.result) ∧
    next.staged = some (q.fields.value.blockHash,frame later l c) ∧
    next.live = some (sealed l later.origin q (frame later l c)) := by
  let saved := {l with origin := some i.origin, phase := Phase.certifying q c true}
  have refused : certify i l q c false = {reply := .deferred r, live := some saved} := by
    rcases failure with h | ⟨h,err⟩
    · simp [certify, journal, h, saved, refuse, Failure.reply]
    · simp [certify, journal, h, err, saved, partFailure, refuse, Failure.reply]
  simp [sameBody] at body
  simp only [refused]
  simp [prepare, pools.1, pools.2, bound, checked, selectLive, prepareLive, saved,
    sameBody, body.1.1, body.1.2, body.2, hash, sameOrigin, usable, result, certify,
    reserved, attached, frame, sealed]

/-- A resumed encoding can complete with successful observations for just the
missing slots. Each earlier occupied slot is reused even if a fresh encoding
would fail. The resulting certificate also carries the owner's preimage. -/
theorem encodingRetry {i later : Inputs} {b : Body} {l : Live} {q : QC}
    {old saved : Slots} {r : CommitApply.Refusal} {h v a : Bytes}
    (failure : encode old i.encoding = .stopped saved (.localRefusal r))
    (sameOrigin : later.origin = i.origin)
    (pools : b.availabilityPool = some later.pool ∧ b.payloadPool = some later.pool)
    (bound : binds b q = true) (checked : verify later b = none)
    (hash : l.blockHash = q.fields.value.blockHash) (body : sameBody l b = true)
    (result : l.result = q.fields.value.result)
    (header : fill saved.header later.encoding.header = .ok h)
    (qc : fill saved.qc later.encoding.qc = .ok v)
    (availability : fill saved.availability later.encoding.availability = .ok a)
    (journal : later.journalError = none)
    (reserved : later.reserveError = none) (attached : later.certificateError = none) :
    let first := encodeLive i l q old
    let next := prepare later ⟨first.recovery,none,first.live⟩ b q
    let f := frame later l ⟨some later.pool,h,v,a,l.preimage⟩
    next.reply = .ok (some q.fields.value.result) ∧
    next.staged = some (q.fields.value.blockHash,f) ∧
    next.live = some (sealed l later.origin q f) := by
  have complete : encode saved later.encoding = .complete h v a := by
    simp [encode, header, qc, availability]
  simp [sameBody] at body
  simp only [encodingRefusal l q failure]
  simp [prepare, pools.1, pools.2, bound, checked, selectLive, prepareLive, sameBody,
    body.1.1, body.1.2, body.2, hash, sameOrigin, usable, result, encodeLive, complete,
    certify, journal, reserved, attached, frame, sealed]

example : encode ⟨some [1], some [2], none⟩
    ⟨.error .permanent, .error .permanent, .ok [3]⟩ = .complete [1] [2] [3] := by
  decide

/-- Rust token groups checked against the enclosing production items. -/
def rustRules : List (String × String) := [
  ("executorPrepareEntry", "fn prepare(
        &mut self,
        block: &AvailableBody,
        commit_qc: &Qc,
    ) -> Result<Option<Hash32>, PublicationError> {
        self.prepare_with_origin(block, commit_qc, CommitTelemetryOrigin::Forward)
    }"),
  ("executorPrepareCall", "fn prepare_with_origin(
        &mut self,
        block: &AvailableBody,
        commit_qc: &Qc,
        origin: CommitTelemetryOrigin,
    ) -> Result<Option<Hash32>, PublicationError> {
        require_body_admission(block, &self.execution_budget)?;

        self.call(|reply| Request::Prepare(block.clone(), commit_qc.clone(), origin, reply))
            .unwrap_or_else(|| {
                Err(PublicationError::RecoveryRequired(
                    \"executor thread stopped\".into(),
                ))
            })
    }"),
  ("executorParentApplied", "fn parent_applied(&self, block: &AvailableBody) -> bool {
        block.header().height == self.applied.0.saturating_add(1)
            && block.header().parent_hash == self.applied.1
    }"),
  ("executorPublicationPending", "fn publication_pending(&self) -> bool {
        self.pending_commit.is_some()
            || self.live.as_ref().is_some_and(|live| {
                matches!(
                    live.phase,
                    PublicationPhase::EncodingCertificate { .. }
                        | PublicationPhase::Certifying { .. }
                        | PublicationPhase::Prepared { .. }
                        | PublicationPhase::Consuming
                )
            })
    }"),
  ("executorStage", r#"pub fn stage(&self, block: StagedBlock) {
        self.replace(block, None);
    }"#),
  ("executorPrepareDispatch", "Request::Prepare(block, qc, origin, reply) => {
                let _ = reply.send(self.prepare_with_origin(&block, &qc, origin));
            }"),
  ("executorPreparePending", r#"if let Some(pending) = &self.pending_commit {
            return if pending.matches(self.live.as_ref(), block, qc)
                && pending.telemetry_origin == origin
            {
                Ok(Some(qc.result))
            } else {
                Err(PublicationError::Retryable(
                    "another committed decision is awaiting archive capture".into(),
                ))
            };
        }"#),
  ("executorPublicationHashes", r#"pub(super) fn publication_hashes(
        &mut self,
        budget: &iroha_allocation::AllocationBudget,
    ) -> Result<super::PublicationHashes, iroha_allocation::ChargedBufferError> {
        let count = self.valid.as_ref().network_input_hashes().len();
        let mut hashes = match ChargedBuffer::new(count, budget) {
            Ok(hashes) => hashes,
            Err(error) => {
                drop(self.valid.take_sealed_result());
                return Err(error);
            }
        };
        for hash in self.valid.as_ref().network_input_hashes() {
            hashes
                .try_push(hash)
                .expect("exact sealed network input count");
        }
        Ok(hashes)
    }"#),
  ("executorAcquireJournal", r#"if hashes.is_none() {
            *hashes = Some(valid.publication_hashes(&budget).map_err(|error| {
                PublicationError::Deferred(preparation::buffer_refusal(&error).into())
            })?);
        }"#),
  ("executorResultMismatch", "if live.result != qc.result {
            return Ok(Some(live.result));
        }"),
  ("executorEncodeParts", "for (slot, part) in [
                (
                    header_wire,
                    super::commitment::CertificatePart::Header(block.header()),
                ),
                (qc_wire, super::commitment::CertificatePart::Qc(qc)),
                (
                    availability_wire,
                    super::commitment::CertificatePart::Availability(&live.availability),
                ),
            ] {
                if slot.is_some() {
                    continue;
                }
                match encode(part, &budget) {
                    Ok(bytes) => {
                        *slot = Some(bytes);
                        *refusal = None;
                    }
                    Err(error) => {
                        let message = error.to_string();
                        if !error.is_local_refusal() {
                            self.recovery =
                                Some(format!(\"original certificate encoding failed: {message}\"));
                        }
                        let failure = preparation::encoding_failure(&error);
                        *refusal = Some(error);
                        return Err(failure);
                    }
                }
            }"),
  ("executorCertRefused", "Err((original, error)) => {
                let message = error.to_string();
                if !error.is_local_refusal() {
                    self.recovery = Some(format!(\"original certificate source changed: {message}\"));
                }
                let failure = preparation::certificate_failure(&error);
                *parts = Some(original);
                *refusal = Some(error);
                return Err(failure);
            }")]

end Sumeragi.ExecutorPrepare
