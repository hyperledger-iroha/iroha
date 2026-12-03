import Sumeragi.CommitWorker

/-! Global KuraBlockStore publication. Opaque identifiers refer to complete
native headers, pool and configuration identities, hashes and immutable objects.
A historical read supplies the restored body value and original full QC.
The canonical encoders, historical schedule, result decoder, BLS verifier and
Kura durable writer act on their indicated inputs. -/
namespace Sumeragi.KuraAppend

abbrev Bytes := List UInt8
abbrev QC := VotePool.QC

inductive Error where
  | rejected (busy : Option CommitApply.Refusal)
  | deferred (original : CommitApply.Refusal)
  deriving DecidableEq, Repr

abbrev Attempt := Except Error
private def invalid : Error := .rejected none

structure Config where
  id : Nat
  epoch : Nat
  first last : UInt64
  members : List Nat
  deriving DecidableEq, Repr

structure Source where
  instanceId : Nat
  height : UInt64
  blockHash : Nat
  config : Config
  deriving DecidableEq, Repr

structure Header where
  id hash instanceId epoch : Nat
  height : UInt64
  deriving DecidableEq, Repr

/-- AvailableBody equality in Rust compares both byte sequences by their slices. -/
structure BodyValue where
  source : Source
  header : Header
  availability payload : Bytes
  deriving DecidableEq, Repr

structure Body extends BodyValue where
  id : Nat
  availabilityPool payloadPool : Option Nat
  deriving DecidableEq, Repr

def Body.head (b : Body) (qc : QC) : CommitApply.Head :=
  ⟨b.header.height,b.header.id,b.id,qc⟩

structure Certificate where
  pool : Option Nat
  consensusHeader commitQC availability resultPreimage : Bytes
  deriving DecidableEq, Repr

structure ExecutedIdentity where
  wireLen wireHash inputRoot outputRoot : Nat
  deriving DecidableEq, Repr

structure ResultCommitment where
  headerHeight : UInt64
  timestamp : UInt64
  height : UInt64
  identity : ExecutedIdentity
  deriving DecidableEq, Repr

/-- `wire` is the complete canonical stored frame. The executed-wire identity in
the result commitment and the streamed resultless proposal are separate projections. -/
structure Frame where
  id : Nat
  height : UInt64
  headerHash : Nat
  wire : Bytes
  pool : Option Nat
  hasResults : Bool
  cert : Option Certificate
  proposalCommitmentsOk outputCacheOk : Bool
  timestampMs : Nat
  wireIdentity : Option (Nat × Nat)
  inputRoot outputRoot : Nat
  proposalChunks : Option (List Bytes)
  deriving DecidableEq, Repr

structure Env where
  pool instanceId rootScope : Nat
  tip : UInt64
  config : UInt64 → Attempt (Option Config)
  bitmapOk : Config → QC → Bool
  verifyAggregate : Config → QC → Bool
  read : UInt64 → Attempt (Option (BodyValue × QC))
  staging : Option (Nat × Frame)
  canonicalHeader : Header → Option Bytes
  canonicalQC : QC → Option Bytes
  canonicalAvailability : Bytes → Option Bytes
  resultOf : Bytes → Option Nat
  decodeResult : Nat → Bytes → Attempt ResultCommitment
  store : Frame → Bool

private def require (p : Prop) [Decidable p] : Attempt Unit :=
  if p then .ok () else .error invalid

private def get (x : Option α) : Attempt α := x.elim (.error invalid) .ok

def validQC (env : Env) (cfg : Config) (hdr : Header) (qc : QC) : Bool :=
  qc.fields.kind == .commit && hdr.epoch == cfg.epoch && hdr.height == qc.fields.height &&
    hdr.hash == qc.fields.value.blockHash && qc.fields.instanceId == env.instanceId &&
    qc.fields.epoch == cfg.epoch && env.bitmapOk cfg qc &&
    qc.signers.length == VotePool.quorum cfg.members.length && env.verifyAggregate cfg qc

def certifiedSource (env : Env) (height : UInt64) (hdr : Header) (qc : QC) : Attempt Source := do
  require (hdr.height = height ∧ hdr.instanceId = env.instanceId ∧ qc.fields.height = height)
  let cfg ← get (← env.config height)
  require (validQC env cfg hdr qc = true)
  require (cfg.first ≤ height ∧ height ≤ cfg.last ∧ cfg.first < cfg.last)
  return ⟨env.instanceId,height,qc.fields.value.blockHash,cfg⟩

def stagedFor (env : Env) (hash : Nat) : Option Frame := do
  let (key, frame) ← env.staging
  if key = hash then some frame else none

/-- Check each streamed chunk and the exact final length. The unconsumed suffix
models a valid slice at the native cursor. The equality proof also bounds every
successful cursor by the original resident payload length. -/
def streamMatches (expected : Bytes) : List Bytes → Bool
  | [] => expected.isEmpty
  | chunk :: rest => expected.take chunk.length == chunk &&
      streamMatches (expected.drop chunk.length) rest

theorem streamMatches_iff (expected : Bytes) (chunks : List Bytes) :
    streamMatches expected chunks = true ↔ expected = chunks.flatten := by
  induction chunks generalizing expected with
  | nil => simp [streamMatches]
  | cons chunk rest ih =>
    simp only [streamMatches,Bool.and_eq_true,beq_iff_eq,ih,List.flatten_cons]
    constructor
    · rintro ⟨head,tail⟩
      rw [← head,← tail,List.length_take]
      rw [List.take_append_drop]
    · rintro rfl
      simp

inductive Part where | header | qc | availability
private def parts : List Part := [.header,.qc,.availability]

private def Part.exact (env : Env) (b : Body) (qc : QC) (cert : Certificate) : Part → Bool
  | .header => env.canonicalHeader b.header == some cert.consensusHeader
  | .qc => env.canonicalQC qc == some cert.commitQC
  | .availability => env.canonicalAvailability b.availability == some cert.availability

def exactFrames (env : Env) (b : Body) (qc : QC) (c : Certificate) :=
  parts.all (Part.exact env b qc c)

theorem exactFrames_iff (env b qc cert) : exactFrames env b qc cert = true ↔
    env.canonicalHeader b.header = some cert.consensusHeader ∧
    env.canonicalQC qc = some cert.commitQC ∧
    env.canonicalAvailability b.availability = some cert.availability := by
  simp [exactFrames,parts,Part.exact,and_assoc]

/-- The proposal and execution commitment validators may reject and the scoped
result decoder may defer. The decoded commitment is compared with projections
of the very same executed block that is passed to Kura. -/
def validate (env : Env) (f : Frame) : Attempt Unit := do
  let cert ← get f.cert
  require (f.hasResults = true)
  require (f.proposalCommitmentsOk = true)
  require (f.outputCacheOk = true)
  let r ← env.decodeResult env.rootScope cert.resultPreimage
  require (f.timestampMs < 2^64)
  require (r.headerHeight = f.height ∧ r.timestamp.toNat = f.timestampMs)
  let (len,hash) ← get f.wireIdentity
  require (r.height = f.height ∧ r.identity = ⟨len,hash,f.inputRoot,f.outputRoot⟩)

def checkFrame (env : Env) (b : Body) (qc : QC) (f : Frame) : Attempt Unit := do
  require (f.pool = some env.pool)
  require (f.height = b.header.height ∧ f.hasResults = true)
  let cert ← get f.cert
  require (cert.pool = some env.pool)
  require (exactFrames env b qc cert = true)
  require (env.resultOf cert.resultPreimage = some qc.fields.value.result)
  validate env f
  let chunks ← get f.proposalChunks
  require (streamMatches b.payload chunks = true)

inductive Evidence where
  | alreadyStored
  | appended (frame : Frame)
  deriving DecidableEq, Repr

/-- `write` never removes the staged shared handle. On a fresh write the store
receives a clone of exactly the checked frame. An existing committed slot must
supply the original restored body value and full QC, including its signers. -/
def write (env : Env) (b : Body) (qc : QC) : Attempt Evidence := do
  require (b.availabilityPool = some env.pool ∧ b.payloadPool = some env.pool)
  let src ← certifiedSource env b.header.height b.header qc
  require (b.source = src)
  if b.header.height ≤ env.tip then
    let (stored,original) ← get (← env.read b.header.height)
    require (stored = b.toBodyValue ∧ original = qc)
    return .alreadyStored
  else
    require (env.tip.toNat + 1 = b.header.height.toNat)
    let frame ← get (stagedFor env qc.fields.value.blockHash)
    checkFrame env b qc frame
    require (env.store frame = true)
    return .appended frame

/-- Both Rust success returns project to the worker's stored append answer. -/
def result : Attempt Evidence → CommitWorker.AppendResult
  | .ok _ => .stored
  | .error (.rejected busy) => .rejected busy
  | .error (.deferred r) => .deferred r

private theorem bind_ok {x : Attempt α} {k : α → Attempt β} {v : β} :
    (x >>= k) = .ok v ↔ ∃ y, x = .ok y ∧ k y = .ok v := by
  cases x <;> simp [Bind.bind,Except.bind]

private theorem require_ok {p : Prop} [Decidable p] {u : Unit} :
    require p = .ok u ↔ p := by
  cases u; by_cases hp : p <;> simp [require,hp]

private theorem get_ok {x : Option α} {v : α} : get x = .ok v ↔ x = some v := by
  cases x <;> simp [get]

def Authenticated (env : Env) (b : Body) (qc : QC) : Prop :=
  b.availabilityPool = some env.pool ∧ b.payloadPool = some env.pool ∧
    certifiedSource env b.header.height b.header qc = .ok b.source

theorem source_iff (env : Env) (h : UInt64) (hdr : Header) (qc : QC) (s : Source) :
    certifiedSource env h hdr qc = .ok s ↔ hdr.height = h ∧ hdr.instanceId = env.instanceId ∧
    qc.fields.height = h ∧ ∃ cfg, env.config h = .ok (some cfg) ∧ validQC env cfg hdr qc = true ∧
      cfg.first ≤ h ∧ h ≤ cfg.last ∧ cfg.first < cfg.last ∧
      s = ⟨env.instanceId,h,qc.fields.value.blockHash,cfg⟩ := by
  simp [certifiedSource,bind_ok,get_ok,require_ok,Pure.pure,Except.pure,and_assoc,eq_comm]

theorem validated_iff (env : Env) (f : Frame) : validate env f = .ok () ↔
    ∃ cert, f.cert = some cert ∧ f.hasResults = true ∧ f.proposalCommitmentsOk = true ∧
      f.outputCacheOk = true ∧ ∃ r, env.decodeResult env.rootScope cert.resultPreimage = .ok r ∧
        f.timestampMs < 2^64 ∧ r.headerHeight = f.height ∧ r.timestamp.toNat = f.timestampMs ∧
        ∃ len hash, f.wireIdentity = some (len,hash) ∧ r.height = f.height ∧
          r.identity = ⟨len,hash,f.inputRoot,f.outputRoot⟩ := by
  simp [validate,bind_ok,get_ok,require_ok,and_assoc]

theorem checked_iff (env : Env) (b : Body) (qc : QC) (f : Frame) :
    checkFrame env b qc f = .ok () ↔ f.pool = some env.pool ∧ f.height = b.header.height ∧
    f.hasResults = true ∧ ∃ c, f.cert = some c ∧ c.pool = some env.pool ∧
      exactFrames env b qc c = true ∧ env.resultOf c.resultPreimage = some qc.fields.value.result ∧
      validate env f = .ok () ∧ ∃ chunks, f.proposalChunks = some chunks ∧ b.payload = chunks.flatten := by
  simp [checkFrame,bind_ok,get_ok,require_ok,and_assoc,streamMatches_iff]

theorem alreadyStored_iff (env : Env) (b : Body) (qc : QC) :
    write env b qc = .ok .alreadyStored ↔ Authenticated env b qc ∧
      b.header.height ≤ env.tip ∧ env.read b.header.height = .ok (some (b.toBodyValue,qc)) := by
  by_cases old : b.header.height ≤ env.tip <;>
    simp [write,Authenticated,old,bind_ok,get_ok,require_ok,Pure.pure,Except.pure,and_assoc]

theorem appended_iff (env : Env) (b : Body) (qc : QC) (f : Frame) :
    write env b qc = .ok (.appended f) ↔ Authenticated env b qc ∧
      env.tip < b.header.height ∧ env.tip.toNat + 1 = b.header.height.toNat ∧
      stagedFor env qc.fields.value.blockHash = some f ∧ checkFrame env b qc f = .ok () ∧
      env.store f = true := by
  by_cases old : b.header.height ≤ env.tip <;>
    simp [write,Authenticated,old,bind_ok,get_ok,require_ok,Pure.pure,Except.pure,and_assoc,
      UInt64.not_lt_of_ge,UInt64.lt_of_not_ge]

theorem stored_iff (r : Attempt Evidence) : result r = .stored ↔ ∃ e, r = .ok e := by
  cases r with
  | ok evidence => simp [result]
  | error err => cases err <;> simp [result]

/-- Equality of the restored value and full QC is sufficient on every later
retry even if staging has since been cleared and fresh Kura I/O would fail. -/
theorem replayAfterAppend (before after : Env) (b : Body) (qc : QC) (f : Frame)
    (fresh : write before b qc = .ok (.appended f)) (auth : Authenticated after b qc)
    (advanced : before.tip < after.tip)
    (readBack : after.read b.header.height = .ok (some (b.toBodyValue,qc))) :
    write after b qc = .ok .alreadyStored := by
  have h := (appended_iff ..).mp fresh
  apply (alreadyStored_iff ..).mpr
  refine ⟨auth,?_,readBack⟩
  have adv : before.tip.toNat < after.tip.toNat := advanced
  change b.header.height.toNat ≤ after.tip.toNat
  omega

end Sumeragi.KuraAppend
