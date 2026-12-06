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
  first : UInt64
  last : UInt64
  members : List Nat
  deriving DecidableEq, Repr

structure Source where
  instanceId : Nat
  height : UInt64
  blockHash : Nat
  config : Config
  deriving DecidableEq, Repr

structure Header where
  id : Nat
  hash : Nat
  instanceId : Nat
  epoch : Nat
  height : UInt64
  deriving DecidableEq, Repr

/-- AvailableBody equality in Rust compares both byte sequences by their slices. -/
structure BodyValue where
  source : Source
  header : Header
  availability : Bytes
  payload : Bytes
  deriving DecidableEq, Repr

structure Body extends BodyValue where
  id : Nat
  availabilityPool : Option Nat
  payloadPool : Option Nat
  deriving DecidableEq, Repr

def Body.head (b : Body) (qc : QC) : CommitApply.Head :=
  ⟨b.header.height,b.header.id,b.id,qc⟩

structure Certificate where
  pool : Option Nat
  consensusHeader : Bytes
  commitQC : Bytes
  availability : Bytes
  resultPreimage : Bytes
  deriving DecidableEq, Repr

structure ExecutedIdentity where
  wireLen : Nat
  wireHash : Nat
  inputRoot : Nat
  outputRoot : Nat
  deriving DecidableEq, Repr

structure ResultCommitment where
  headerHeight : UInt64
  timestamp : UInt64
  height : UInt64
  identity : ExecutedIdentity
  deriving DecidableEq, Repr

/-- `wire` is the complete canonical stored frame. The executed-wire identity in
the result commitment and the original proposal are separate projections.
The validation inputs summarize proposal validation, output structure, the
output Merkle tree, and the returned checked input commitment.
`proposalChunks` contains the canonical Norito encoding of the original
projection after preflight. A failed projection or codec operation gives none.
The version byte is supplied by the block wire format. -/
structure Frame where
  id : Nat
  height : UInt64
  headerHash : Nat
  wire : Bytes
  pool : Option Nat
  hasResults : Bool
  cert : Option Certificate
  proposalCommitmentsOk : Bool
  outputStructureOk : Bool
  outputMerkleOk : Bool
  timestampMs : Nat
  wireIdentity : Option (Nat × Nat)
  inputRoot : Nat
  outputRoot : Nat
  proposalChunks : Option (List Bytes)
  fastComparison : Bool
  deriving DecidableEq, Repr

/-- A measurement obtained during successful witness verification, which also
checked the output Merkle tree. The executor retains the immutable allocation
that received the certificate. -/
structure PreparedIdentity where
  owner : Frame
  measured : Nat × Nat
  exact : owner.wireIdentity = some measured
  checkedTree : owner.outputMerkleOk = true

/-- Attaching only the certificate preserves the certificate-free projection
and the checked output tree. -/
def PreparedIdentity.afterCertificate (before certified : Frame) (value : Nat × Nat)
    (measured : before.wireIdentity = some value)
    (preserved : certified.wireIdentity = before.wireIdentity)
    (checkedTree : before.outputMerkleOk = true)
    (preservedTree : certified.outputMerkleOk = before.outputMerkleOk) : PreparedIdentity :=
  ⟨certified, value, preserved.trans measured, preservedTree.trans checkedTree⟩

/-- Eligibility requires inactive codec meters and sufficient archive space.
Frame equality includes the immutable shared allocation identity. -/
private def usePrepared (f : Frame) (p : PreparedIdentity) (eligible : Bool) : Bool :=
  eligible && p.owner == f

def appendIdentity (f : Frame) (prepared : Option PreparedIdentity) (eligible : Bool) :=
  match prepared with
  | some p => if usePrepared f p eligible then some p.measured else f.wireIdentity
  | none => f.wireIdentity

/-- Only eligible, same-allocation witness evidence can replace a fresh tree
traversal. The proposal and output structure are checked separately. -/
def appendOutputMerkle (f : Frame) (prepared : Option PreparedIdentity) (eligible : Bool) : Bool :=
  match prepared with
  | some p => if usePrepared f p eligible then true else f.outputMerkleOk
  | none => f.outputMerkleOk

/-- Fresh append can use the actual measurement of the original execution
when its only transformation was certificate attachment. -/
theorem appendIdentity_afterCertificate (before certified : Frame) (value : Nat × Nat)
    (measured : before.wireIdentity = some value)
    (preserved : certified.wireIdentity = before.wireIdentity)
    (checkedTree : before.outputMerkleOk = true)
    (preservedTree : certified.outputMerkleOk = before.outputMerkleOk) :
    appendIdentity certified
      (some (PreparedIdentity.afterCertificate before certified value measured preserved checkedTree
        preservedTree)) true =
        some value := by
  simp [appendIdentity, usePrepared, PreparedIdentity.afterCertificate]

@[simp] theorem appendIdentity_exact (f : Frame) (prepared : Option PreparedIdentity)
    (eligible : Bool) : appendIdentity f prepared eligible = f.wireIdentity := by
  cases prepared with
  | none => rfl
  | some p =>
    by_cases h : p.owner = f
    · subst f
      cases eligible <;> simp [appendIdentity,usePrepared,p.exact]
    · simp [appendIdentity,usePrepared,h]

@[simp] theorem appendOutputMerkle_exact (f : Frame) (prepared : Option PreparedIdentity)
    (eligible : Bool) : appendOutputMerkle f prepared eligible = f.outputMerkleOk := by
  cases prepared with
  | none => rfl
  | some p =>
    by_cases h : p.owner = f
    · subst f
      cases eligible <;> simp [appendOutputMerkle,usePrepared,p.checkedTree]
    · simp [appendOutputMerkle,usePrepared,h]

structure Env where
  pool : Nat
  instanceId : Nat
  rootScope : Nat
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
  preparedIdentity : Option PreparedIdentity := none
  reuseEligible : Bool := false

private def require (p : Prop) [Decidable p] : Attempt Unit :=
  if p then .ok () else .error invalid

private def get (x : Option α) : Attempt α := x.elim (.error invalid) .ok

def validQC (env : Env) (cfg : Config) (hdr : Header) (qc : QC) : Bool :=
  qc.fields.kind == .commit && hdr.epoch == cfg.epoch && hdr.height == qc.fields.height &&
    hdr.hash == qc.fields.value.blockHash && qc.fields.instanceId == env.instanceId &&
    qc.fields.epoch == cfg.epoch && env.bitmapOk cfg qc &&
    qc.signers == (List.range cfg.members.length).filter qc.signers.contains &&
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
      calc expected = expected.take chunk.length ++ expected.drop chunk.length := (List.take_append_drop ..).symm
           _ = chunk ++ rest.flatten := by rw [head,tail]
    · rintro rfl
      simp

def wireVersion : UInt8 := 1

/-- On unmetered inputs the native exact-frame verifier may establish equality
early. Its successful result is interpreted as exact canonical byte equality.
A mismatch still passes through the streaming comparison. Encoding errors in
either path are represented by the absent chunk projection. -/
def matchesProposal (fast : Bool) (wire : Bytes) (chunks : List Bytes) : Bool :=
  match wire with
  | [] => false
  | version :: payload =>
    version == wireVersion &&
      ((fast && payload == chunks.flatten) || streamMatches payload chunks)

theorem matchesProposal_iff (fast wire chunks) :
    matchesProposal fast wire chunks = true ↔ wire = wireVersion :: chunks.flatten := by
  cases wire with
  | nil => simp [matchesProposal]
  | cons version payload =>
    cases fast <;> simp [matchesProposal,streamMatches_iff]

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
  simp [exactFrames,parts,Part.exact]

/-- The proposal and execution commitment validators may reject and the scoped
result decoder may defer. The decoded commitment is compared with projections
of the very same executed block that is passed to Kura. -/
def validate (env : Env) (f : Frame) : Attempt Unit := do
  let cert ← get f.cert
  require (f.hasResults = true)
  require (f.proposalCommitmentsOk = true)
  require (f.outputStructureOk = true)
  require (appendOutputMerkle f env.preparedIdentity env.reuseEligible = true)
  let r ← env.decodeResult env.rootScope cert.resultPreimage
  require (f.timestampMs < 2^64)
  require (r.headerHeight = f.height ∧ r.timestamp.toNat = f.timestampMs)
  let (len,hash) ← get (appendIdentity f env.preparedIdentity env.reuseEligible)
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
  require (matchesProposal f.fastComparison b.payload chunks = true)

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

private theorem exists_unit_ok (x : Attempt Unit) : (∃ u, x = .ok u) ↔ x = .ok () := by
  constructor
  · rintro ⟨⟨⟩, h⟩; exact h
  · exact fun h => ⟨(), h⟩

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
  simp [certifiedSource,bind_ok,get_ok,require_ok,Pure.pure,Except.pure,and_assoc] <;> grind

theorem validated_iff (env : Env) (f : Frame) : validate env f = .ok () ↔
    ∃ cert, f.cert = some cert ∧ f.hasResults = true ∧ f.proposalCommitmentsOk = true ∧
      f.outputStructureOk = true ∧ f.outputMerkleOk = true ∧
      ∃ r, env.decodeResult env.rootScope cert.resultPreimage = .ok r ∧
        f.timestampMs < 2^64 ∧ r.headerHeight = f.height ∧ r.timestamp.toNat = f.timestampMs ∧
        ∃ len hash, f.wireIdentity = some (len,hash) ∧ r.height = f.height ∧
          r.identity = ⟨len,hash,f.inputRoot,f.outputRoot⟩ := by
  simp [validate,bind_ok,get_ok,require_ok,and_assoc]

theorem checked_iff (env : Env) (b : Body) (qc : QC) (f : Frame) :
    checkFrame env b qc f = .ok () ↔ f.pool = some env.pool ∧ f.height = b.header.height ∧
    f.hasResults = true ∧ ∃ c, f.cert = some c ∧ c.pool = some env.pool ∧
      exactFrames env b qc c = true ∧ env.resultOf c.resultPreimage = some qc.fields.value.result ∧
      validate env f = .ok () ∧ ∃ chunks, f.proposalChunks = some chunks ∧ b.payload = wireVersion :: chunks.flatten := by
  simp [checkFrame,bind_ok,get_ok,require_ok,and_assoc,matchesProposal_iff,exists_unit_ok]

theorem alreadyStored_iff (env : Env) (b : Body) (qc : QC) :
    write env b qc = .ok .alreadyStored ↔ Authenticated env b qc ∧
      b.header.height ≤ env.tip ∧ env.read b.header.height = .ok (some (b.toBodyValue,qc)) := by
  by_cases old : b.header.height ≤ env.tip <;>
    simp [write,Authenticated,old,bind_ok,get_ok,require_ok,Pure.pure,Except.pure,and_assoc] <;> grind

theorem appended_iff (env : Env) (b : Body) (qc : QC) (f : Frame) :
    write env b qc = .ok (.appended f) ↔ Authenticated env b qc ∧
      env.tip < b.header.height ∧ env.tip.toNat + 1 = b.header.height.toNat ∧
      stagedFor env qc.fields.value.blockHash = some f ∧ checkFrame env b qc f = .ok () ∧
      env.store f = true := by
  by_cases old : b.header.height ≤ env.tip
  · have lt : ¬ env.tip < b.header.height := by
      change b.header.height.toNat ≤ env.tip.toNat at old
      change ¬ env.tip.toNat < b.header.height.toNat
      omega
    simp [write,Authenticated,old,lt,bind_ok,get_ok,require_ok,Pure.pure,Except.pure]
  · have lt : env.tip < b.header.height := by
      change ¬ b.header.height.toNat ≤ env.tip.toNat at old
      change env.tip.toNat < b.header.height.toNat
      omega
    simp [write,Authenticated,old,lt,bind_ok,get_ok,require_ok,Pure.pure,Except.pure,and_assoc,exists_unit_ok] <;> grind

theorem stored_iff (r : Attempt Evidence) : result r = .stored ↔ ∃ e, r = .ok e := by
  cases r with
  | ok evidence => simp [result]
  | error err => cases err <;> simp [result]

/-- Only a fresh, successful store yields the original frame's checked length and
hash. Slot replacement or committed readback cannot grant that measurement. -/
def appendedIdentity (slot : Option Frame) : Evidence → Option (Nat × Nat)
  | .alreadyStored => none
  | .appended f => if slot = some f then f.wireIdentity else none

theorem appendedIdentity_sound (env : Env) (b : Body) (qc : QC) (e : Evidence)
    (slot : Option Frame) (wire : Nat × Nat) (success : write env b qc = .ok e)
    (observed : appendedIdentity slot e = some wire) :
    ∃ f, e = .appended f ∧ slot = some f ∧ env.store f = true ∧
      checkFrame env b qc f = .ok () ∧ f.wireIdentity = some wire := by
  cases e with
  | alreadyStored => simp [appendedIdentity] at observed
  | appended f =>
    by_cases same : slot = some f
    · have checked := (appended_iff ..).mp success
      exact ⟨f,rfl,same,checked.2.2.2.2.2,checked.2.2.2.2.1,
        by simpa [appendedIdentity,same] using observed⟩
    · simp [appendedIdentity,same] at observed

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

theorem verifiedQC_iff (env cfg hdr qc) : validQC env cfg hdr qc = true ↔
    qc.fields.kind = .commit ∧ hdr.epoch = cfg.epoch ∧ hdr.height = qc.fields.height ∧
    hdr.hash = qc.fields.value.blockHash ∧ qc.fields.instanceId = env.instanceId ∧
    qc.fields.epoch = cfg.epoch ∧ env.bitmapOk cfg qc = true ∧
    qc.signers = (List.range cfg.members.length).filter qc.signers.contains ∧
    qc.signers.length = VotePool.quorum cfg.members.length ∧ env.verifyAggregate cfg qc = true := by
  simp [validQC,and_assoc]

/-- The schedule read may return the original busy writer before the adapter
can select the already-stored or fresh branch. The worker receives that owner. -/
theorem scheduleBusy (env : Env) (b : Body) (qc : QC) (r : CommitApply.Refusal)
    (availability : b.availabilityPool = some env.pool) (payload : b.payloadPool = some env.pool)
    (instanceId : b.header.instanceId = env.instanceId) (height : qc.fields.height = b.header.height)
    (blocked : env.config b.header.height = .error (.rejected (some r))) :
    result (write env b qc) = .rejected (some r) := by
  simp [write,availability,payload,certifiedSource,require,instanceId,height,blocked,result,
    Bind.bind,Except.bind]

/-- A deferral reading the committed original returns its exact owner to the
worker. Even an available fresh staged frame cannot bypass that read. -/
theorem readDeferred (env : Env) (b : Body) (qc : QC) (r : CommitApply.Refusal)
    (auth : Authenticated env b qc) (old : b.header.height ≤ env.tip)
    (deferred : env.read b.header.height = .error (.deferred r)) :
    result (write env b qc) = .deferred r := by
  obtain ⟨af,pf,src⟩ := auth
  simp [write,af,pf,require,src,old,deferred,result,Bind.bind,Except.bind]

/-- Each retry samples the current backend. Once independent authority and the
original read are available the same body and QC can complete. -/
theorem readRetryProgress (before after : Env) (b : Body) (qc : QC) (r : CommitApply.Refusal)
    (initial : Authenticated before b qc) (old : b.header.height ≤ before.tip)
    (refused : before.read b.header.height = .error (.deferred r))
    (restored : Authenticated after b qc) (stillOld : b.header.height ≤ after.tip)
    (readBack : after.read b.header.height = .ok (some (b.toBodyValue,qc))) :
    result (write before b qc) = .deferred r ∧ write after b qc = .ok .alreadyStored :=
  ⟨readDeferred before b qc r initial old refused,(alreadyStored_iff ..).mpr ⟨restored,stillOld,readBack⟩⟩

private def publicationControls : Prop :=
  let qc : QC := ⟨⟨.commit,3,8,9,2,⟨41,52⟩⟩,[0,2,3],71⟩
  let config : Config := ⟨61,8,4,10,[10,11,12,13]⟩
  let hdr : Header := ⟨101,41,3,8,9⟩
  let b : Body := ⟨⟨⟨3,9,41,config⟩,hdr,[12],[1,8,9,10]⟩,202,some 1,some 1⟩
  let c : Certificate := ⟨some 1,[2],[3],[4],[5]⟩
  let f : Frame :=
    ⟨34,9,57,[6,7],some 1,true,some c,true,true,true,40,some (9,18),25,50,some [[8],[],[9,10]],false⟩
  let commitment : ResultCommitment := ⟨9,40,9,⟨9,18,25,50⟩⟩
  let env : Env := {
    pool := 1, instanceId := 3, rootScope := 24, tip := 8, config := fun _ => .ok (some config),
    bitmapOk := fun _ _ => true, verifyAggregate := fun _ _ => true, read := fun _ => .ok none,
    staging := some (41,f), canonicalHeader := fun _ => some [2], canonicalQC := fun _ => some [3],
    canonicalAvailability := fun _ => some [4], resultOf := fun _ => some 52,
    decodeResult := fun scope bytes => if scope = 24 ∧ bytes = [5] then .ok commitment else .error invalid,
    store := fun frame => frame == f }
  let old := {env with tip := 9, staging := none, read := fun _ => .ok (some (b.toBodyValue,qc)), store := fun _ => false}
  let prepared : PreparedIdentity := ⟨f,(9,18),rfl,rfl⟩
  let badTree := {f with id := 35, outputMerkleOk := false}
  let badStructure := {f with outputStructureOk := false}
  let structurePrepared : PreparedIdentity := ⟨badStructure,(9,18),rfl,rfl⟩
  let rejected := CommitWorker.AppendResult.rejected none
  let refusal : CommitApply.Refusal := ⟨16,some 27⟩
  write env b qc = .ok (.appended f) ∧ write old b qc = .ok .alreadyStored ∧
    matchesProposal true b.payload [[8,9,10]] = true ∧
    matchesProposal true [2,8,9,10] [[8,9,10]] = false ∧
    result (write old b {qc with signature := 72}) = rejected ∧
    result (write env b {qc with signers := [0,0,3]}) = rejected ∧
    result (write env {b with payloadPool := some 2} qc) = rejected ∧
    result (write {env with staging := some (41,{f with outputRoot := 10}), store := fun _ => true} b qc) = rejected ∧
    result (write {env with staging := some (41,{f with proposalChunks := some [[8,9]]}), store := fun _ => true} b qc) = rejected ∧
    result (write {env with decodeResult := fun _ _ => .error (.deferred refusal)} b qc) = .deferred refusal ∧
    result (write {old with read := fun _ => .error (.deferred refusal)} b qc) = .deferred refusal ∧
    write {env with preparedIdentity := some prepared, reuseEligible := true} b qc =
      .ok (.appended f) ∧
    appendOutputMerkle badTree (some prepared) true = false ∧
    validate {env with preparedIdentity := some structurePrepared, reuseEligible := true}
      badStructure = .error invalid

example : publicationControls := by
  exact ⟨rfl,rfl,rfl,rfl,rfl,rfl,rfl,rfl,rfl,rfl,rfl,rfl,rfl,rfl⟩

private def Part.rustCheck : Part → String
  | .header => "norito::verify_exact_canonical_frame(body.header(), certificate.consensus_header())
            .map_err(codec)?;"
  | .qc => "norito::verify_exact_canonical_frame(qc, certificate.commit_qc()).map_err(codec)?;"
  | .availability => "norito::verify_exact_canonical_frame(body.availability(), certificate.availability())
            .map_err(codec)?;"

private def writeRust := "pub(super) fn write(&self, body: &AvailableBody, qc: &Qc) -> Result<(), Attempt<io::Error>> {
        if !body.admitted_to(&self.execution_budget) {
            return Err(invalid(\"publication uses another allocation pool\").into());
        }
        let height = body.header().height;
        let source = certified_source(&*self.schedule, &*self.hasher, height, body.header(), qc)?;
        if body.source() != &source {
            return Err(invalid(\"body custody uses another historical authority\").into());
        }
        let tip = self.height();
        if height <= tip {
            let (stored, original_qc) = self
                .committed_body(height)?
                .ok_or_else(|| invalid(\"committed retry has no original frame\"))?;
            if stored != *body || original_qc != *qc {
                return Err(invalid(\"another committed decision is already stored\").into());
            }
            return Ok(());
        }
        if tip.checked_add(1) != Some(height) {
            return Err(invalid(\"publication would leave a committed height gap\").into());
        }
        let (staged, prepared) = self
            .staging
            .get_for_append(&qc.block_hash)
            .ok_or_else(|| invalid(\"no original executed frame staged for commit\"))?;
        let executed = &staged.executed;
        if !executed.belongs_to(&self.execution_budget) {
            return Err(invalid(\"staged block control uses another allocation pool\").into());
        }
        if executed.header().height().get() != height || !executed.has_results() {
            return Err(invalid(\"staged frame has another height or no execution result\").into());
        }
        let certificate = executed
            .commit_certificate()
            .ok_or_else(|| invalid(\"staged frame has no commit certificate\"))?;
        if !certificate.admitted_to(&self.execution_budget) {
            return Err(invalid(\"staged certificate uses another allocation pool\").into());
        }" ++ "\n" ++
  String.intercalate "\n" (parts.map Part.rustCheck) ++ "\n" ++
  "if result_of_preimage(certificate.result_preimage()) != Some(qc.result) {
            return Err(invalid(\"staged result preimage differs from the certified result\").into());
        }
        let identity =
            super::execution::validate_for_append(executed, self.root_scope, prepared.as_ref())?;
        if !matches_payload(executed, body.payload().as_slice())? {
            return Err(invalid(\"staged proposal differs from the original signed payload\").into());
        }
        self.kura
            .store_block(executed.clone())
            .map_err(io::Error::other)?;
        self.staging.record_append(&staged, identity);
        Ok(())
    }"

/-- Token-checked complete methods from the global Kura publication path. -/
def rustRules : List (String × String) := [
  ("kuraWrite", writeRust),
  ("kuraAppendDelegate", "fn append(&self, body: &AvailableBody, qc: &Qc) -> Result<(), Attempt<io::Error>> {
        self.write(body, qc)
    }"),
  ("kuraStagingGet", "pub fn get(&self, block_hash: &Hash32) -> Option<StagedBlock> {
        self.slot
            .lock()
            .as_ref()
            .map(|slot| &slot.staged)
            .filter(|staged| staged.block_hash == *block_hash)
            .cloned()
    }"),
  ("kuraRecordAppend", "fn record_append(&self, staged: &StagedBlock, identity: (u64, iroha_crypto::Hash)) {
        let Some(mut slot) = self.slot.try_lock() else {
            return;
        };
        if let Some(slot) = slot.as_mut()
            && slot.staged.block_hash == staged.block_hash
            && SharedSignedBlock::ptr_eq(&slot.staged.executed, &staged.executed)
        {
            slot.appended = Some(identity);
        }
    }"),
  ("kuraAppendedIdentity", "pub(super) fn appended_identity<'block>(
        &self,
        staged: &'block StagedBlock,
    ) -> Option<AppendedWireIdentity<'block>> {
        let slot = self.slot.try_lock()?;
        let slot = slot.as_ref()?;
        if slot.staged.block_hash != staged.block_hash
            || !SharedSignedBlock::ptr_eq(&slot.staged.executed, &staged.executed)
        {
            return None;
        }
        Some(AppendedWireIdentity {
            block: &staged.executed,
            identity: slot.appended?,
        })
    }"),
  ("kuraCertifiedSource", "pub(super) fn certified_source(
    schedule: &dyn AvailabilitySchedule,
    crypto: &dyn iroha_sumeragi::crypto::Crypto,

    height: u64,
    header: &BlockHeader,
    qc: &Qc,
) -> Result<AvailabilitySource, Attempt<io::Error>> {
    let instance = schedule.instance();
    if header.height != height || header.instance != instance || qc.height != height {
        return Err(invalid(\"committed source height or instance mismatch\").into());
    }
    let config = schedule
        .height_config(height)?
        .ok_or_else(|| busy(\"authenticated historical authority unavailable\"))?;
    if !Verifier::new(crypto, &instance, &config.epoch.id, &config.committee)
        .verify_commit_qc(qc, Some(header))
    {
        return Err(invalid(\"original commit certificate does not verify\").into());
    }
    AvailabilitySource::new(instance, height, qc.block_hash, config)
        .map_err(|error| invalid(format!(\"invalid committed source: {error:?}\")).into())
}"),
  ("kuraMatchesPayload", "pub(super) fn matches_payload(block: &SignedBlock, payload: &[u8]) -> io::Result<bool> {
    block.matches_original_proposal_wire(payload).map_err(codec)
}"),
  ("kuraOriginalProposal", "pub fn matches_original_proposal_wire(&self, wire: &[u8]) -> Result<bool, NoritoFrameError> {
        let proposal = proposal::Proposal::new(self)?;
        proposal.checked_payload_len()?;
        Self::matches_preflighted_proposal(&proposal, wire)
    }"),
  ("kuraCompareProposal", "fn matches_preflighted_proposal(
        proposal: &impl norito::NoritoSerialize,
        wire: &[u8],
    ) -> Result<bool, NoritoFrameError> {
        struct Compare<'a> {
            expected: &'a [u8],
            position: usize,
            equal: bool,
        }
        impl std::io::Write for Compare<'_> {
            fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
                let end = self
                    .position
                    .checked_add(bytes.len())
                    .ok_or_else(|| std::io::Error::from(std::io::ErrorKind::InvalidData))?;
                self.equal &= self.expected.get(self.position..end) == Some(bytes);
                self.position = end;
                Ok(bytes.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let version_matches = wire.first() == Some(&Self::WIRE_VERSION);
        let expected = wire.get(1..).unwrap_or_default();
        // A matching frame supplies each nested length as we check its actual bytes.
        // On a mismatch the comparison may stop early, so finish the original writer
        // below to surface any later serialization error. Metered callers retain all passes.
        if version_matches
            && !norito::core::decode_limits_active()
            && !norito::core::encode_work_accounting_active()
        {
            match norito::verify_exact_canonical_frame(proposal, expected) {
                Ok(()) => return Ok(true),
                Err(NoritoFrameError::NonCanonicalEncoding) => {}
                Err(error) => return Err(error),
            }
        }
        let mut compare = Compare {
            expected,
            position: 0,
            equal: version_matches,
        };
        norito::core::write_canonical_to_writer(proposal, &mut compare)?;
        Ok(compare.equal && compare.position == compare.expected.len())
    }"),
  ("kuraFinalityMerkle", "pub fn validate_finality_merkle_commitments(
        &self,
    ) -> Result<
        impl FnOnce() -> Option<MerkleTreeCommitment<TransactionEntrypoint>> + '_,
        Box<dyn std::error::Error + Send + Sync>,
    > {
        self.validate_proposal_commitments()?;
        let metered =
            norito::core::decode_limits_active() || norito::core::encode_work_accounting_active();
        if metered {
            self.validate_output_merkle_cache()?;
        } else {
            let result = self
                .result
                .as_ref()
                .ok_or_else(|| MerkleError::InvalidLayout(\"block outputs are missing\".into()))?;
            self.validate_attached_output_merkle(result)?;
        }
        Ok(move || {
            if metered {
                return self.network_input_merkle_commitment();
            }
            let count =
                std::num::NonZeroU64::new(u64::try_from(self.network_entrypoint_count()).ok()?)?;
            Some(MerkleTreeCommitment::new(
                self.header().merkle_root()?,
                count,
            ))
        })
    }"),
  ("kuraAttachedOutputMerkle", "fn validate_attached_output_merkle(&self, result: &BlockResult) -> Result<(), MerkleError> {
        self.validate_attached_result_structure(result)
            .map_err(MerkleError::InvalidLayout)?;
        result
            .output_merkle
            .validate_leaves(result.outputs.iter().map(HashOf::new))
    }"),
  ("kuraWitnessedFrame", r#"pub(super) fn verify(
        phase: &mut PublicationPhase,
        overlay: &StateBlock<'_>,
        witness: &ExecWitness,
    ) -> Result<(Self, ChargedBuffer<u8>), String> {
        let PublicationPhase::Executed { valid, .. } = phase else {
            unreachable!("original executed phase")
        };
        let identity = overlay.verify_sumeragi_execution_witness(valid.as_ref(), witness)?;
        let PublicationPhase::Executed { valid, preimage } =
            std::mem::replace(phase, PublicationPhase::Consuming)
        else {
            unreachable!("same exclusively borrowed execution")
        };
        Ok((Self { valid, identity }, preimage))
    }"#),
  ("kuraCertifyFrame", r#"pub(super) fn certify(
        self,
        certificate: CommitCertificate,
        shell: ReservedSharedSignedBlock,
        events: &mut Vec<EventBox>,
    ) -> (CommittedBlock, PreparedWireIdentity) {
        let committed = self
            .valid
            .with_commit_certificate(certificate)
            .commit_unchecked(shell)
            .unpack(|event| events.push(event.into()));
        let prepared = PreparedWireIdentity {
            block: committed.shared().clone(),
            identity: self.identity,
        };
        (committed, prepared)
    }"#),
  ("kuraWireEligible", r#"pub(crate) fn can_reuse_publication_wire(
    measured: &SharedSignedBlock,
    block: &SharedSignedBlock,
    wire_bytes: u64,
    archive_limit: u64,
) -> bool {
    // The limit covers the payload. Close to the boundary, let the codec check its
    // exact prefix, header and padding and return the original acceptance or refusal.
    wire_bytes <= archive_limit
        && SharedSignedBlock::ptr_eq(measured, block)
        && !norito::core::decode_limits_active()
        && !norito::core::encode_work_accounting_active()
}"#),
  ("kuraPreparedMeasurement", r#"pub(in crate::sumeragi) fn for_block(&self, block: &SharedSignedBlock) -> Option<(u64, Hash)> {
        can_reuse_publication_wire(
            &self.block,
            block,
            self.identity.0,
            norito::core::max_archive_len(),
        )
        .then_some(self.identity)
    }"#),
  ("kuraStagePrepared", r#"pub(super) fn stage_prepared(&self, block: StagedBlock, prepared: &PreparedWireIdentity) {
        self.replace(block, Some(prepared.clone()));
    }"#),
  ("kuraReplaceStaged", r#"fn replace(&self, block: StagedBlock, prepared: Option<PreparedWireIdentity>) {
        *self.slot.lock() = Some(StagingSlot {
            staged: block,
            prepared,
            appended: None,
        });
    }"#),
  ("kuraSnapshotAppend", r#"fn get_for_append(
        &self,
        block_hash: &Hash32,
    ) -> Option<(StagedBlock, Option<PreparedWireIdentity>)> {
        let slot = self.slot.lock();
        let slot = slot
            .as_ref()
            .filter(|slot| slot.staged.block_hash == *block_hash)?;
        Some((slot.staged.clone(), slot.prepared.clone()))
    }"#),
  ("kuraWitnessedOutputSeal", r#"fn validated_output_seal(
        &self,
        block: &SignedBlock,
    ) -> Result<&SealedExecutionOutputs, String> {
        let Some(ExecutionOutputPlanState::Sealed(sealed)) = self.execution_output_plan.as_ref()
        else {
            return Err("execution outputs do not have a completed seal".into());
        };
        let limits = self.frozen_output_capacity()?.policy.limits();
        block
            .validate_execution_outputs(&limits)
            .map_err(|error| error.to_string())?;
        Ok(sealed)
    }"#),
  ("kuraValidateExecutionOutputs", r#"pub fn validate_execution_outputs(
        &self,
        limits: &output_budget::ExecutionOutputLimits,
    ) -> Result<(), SetExecutionOutputsError> {
        self.validate_output_merkle_cache()
            .map_err(|error| SetExecutionOutputsError::InvalidOutputs(error.to_string()))?;
        limits
            .validate_outputs(self.execution_outputs())
            .map_err(SetExecutionOutputsError::InvalidLimits)?;
        let candidate = SignedBlockOutputCandidate {
            signatures: OutputFieldRef(&self.signatures),
            payload: OutputFieldRef(&self.payload),
            result: self.result.as_ref().map(OutputFieldRef),
            commit_certificate: None,
        };
        let frame_len = norito::canonical_frame_len(&candidate)
            .map_err(|error| SetExecutionOutputsError::Encoding(error.to_string()))?;
        let actual = u64::try_from(frame_len)
            .ok()
            .and_then(|len| len.checked_add(1))
            .ok_or_else(|| {
                SetExecutionOutputsError::Encoding("executed wire length overflows u64".into())
            })?;
        let limit = limits
            .max_executed_wire_bytes
            .min(consensus::MAX_EXECUTED_BLOCK_WIRE_BYTES);
        if actual > limit {
            return Err(SetExecutionOutputsError::ExecutedWireTooLarge { actual, limit });
        }
        enforce_payload_len_limit(frame_len.saturating_sub(norito::core::Header::SIZE))
            .map_err(|error| SetExecutionOutputsError::Encoding(error.to_string()))?;
        Ok(())
    }"#),
  ("kuraOutputMerkleCache", r#"pub fn validate_output_merkle_cache(&self) -> Result<(), MerkleError> {
        let result = self
            .result
            .as_ref()
            .ok_or_else(|| MerkleError::InvalidLayout("block outputs are missing".into()))?;
        self.validate_proposal_commitments()
            .map_err(MerkleError::InvalidLayout)?;
        self.validate_attached_output_merkle(result)
    }"#),
  ("kuraValidateOutputStructure", r#"pub fn validate_execution_result_structure(&self) -> Result<(), String> {
        self.validate_proposal_commitments()?;
        let result = self
            .result
            .as_ref()
            .ok_or("block has no execution outputs")?;
        self.validate_attached_result_structure(result)
    }"#),
  ("kuraValidateProposalCommitments", r#"pub fn validate_proposal_commitments(&self) -> Result<(), String> {
        let header = self.header();
        let external = MerkleTree::root_from_typed_leaves(
            self.external_entrypoints_slice()
                .iter()
                .map(TransactionEntrypoint::hash),
        );
        if header.merkle_root() != external
            || header.execution_context_hash() != self.execution_context().map(HashOf::new)
            || header.da_proof_policies_hash() != self.da_proof_policies().map(HashOf::new)
            || header.da_commitments_hash()
                != self
                    .da_commitments()
                    .and_then(crate::da::commitment::DaCommitmentBundle::merkle_commitment)
            || header.da_pin_intents_hash()
                != self
                    .da_pin_intents()
                    .and_then(crate::da::pin_intent::DaPinIntentBundle::merkle_commitment)
            || header.npos_effects_hash() != self.npos_consensus_effects().map(HashOf::new)
            || header.global_beacon_pulse_hash() != self.global_beacon_pulse().map(HashOf::new)
        {
            return Err("proposal header commitments differ from their actual payload".into());
        }
        Ok(())
    }"#),
  ("kuraValidateExecuted", r#"pub(super) fn validate(
    block: &SignedBlock,
    root_scope: iroha_data_model::block::consensus::SumeragiRootScope,
) -> Result<(u64, iroha_crypto::Hash), Attempt<io::Error>> {
    validate_with(block, root_scope, || None)
}"#),
  ("kuraValidateAppend", r#"pub(super) fn validate_for_append(
    block: &iroha_data_model::block::SharedSignedBlock,
    root_scope: iroha_data_model::block::consensus::SumeragiRootScope,
    prepared: Option<&super::PreparedWireIdentity>,
) -> Result<(u64, iroha_crypto::Hash), Attempt<io::Error>> {
    validate_with(block, root_scope, || {
        prepared.and_then(|owner| owner.for_block(block))
    })
}"#),
  ("kuraValidateIdentity", r#"fn validate_with(
    block: &SignedBlock,
    root_scope: iroha_data_model::block::consensus::SumeragiRootScope,
    prepared_identity: impl Fn() -> Option<(u64, Hash)>,
) -> Result<(u64, iroha_crypto::Hash), Attempt<io::Error>> {
    let invalid = |message: &'static str| io::Error::new(io::ErrorKind::InvalidData, message);
    let certificate = block
        .commit_certificate()
        .ok_or_else(|| invalid("executed block has no result certificate"))?;
    if !block.has_results() {
        return Err(invalid("certified block has no execution results").into());
    }
    let checked_inputs = if prepared_identity().is_some() {
        // The witness checked every output leaf and internal node before its sole
        // certificate-only move. Recheck the proposal and all row/policy/fee
        // structure, including their original fallible codecs. On this exact
        // graph the proposal commitments are unchanged, so a structural error
        // has the same InvalidLayout owner as validate_attached_output_merkle.
        block
            .validate_execution_result_structure()
            .map_err(|reason| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    MerkleError::InvalidLayout(reason),
                )
            })?;
        None
    } else {
        Some(
            block
                .validate_finality_merkle_commitments()
                .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?,
        )
    };
    // The owning decoder enforces the finite result-preimage ceiling and input-derived
    // cumulative decode budgets. No schedule decoded here selects availability authority.
    let result = CertifiedResultV1::decode(certificate.result_preimage(), root_scope.into())
        .map_err(|error| {
            if let CertifiedResultError::Body(CommitmentError::Resource(resource)) = error {
                if !cfg!(all(test, sumeragi_core_mutation = "HC20")) {
                    #[cfg(all(test, sumeragi_core_mutation = "HC24"))]
                    return io::Error::new(
                        io::ErrorKind::WouldBlock,
                        CommitmentError::Resource(resource),
                    )
                    .into();
                    #[cfg(not(all(test, sumeragi_core_mutation = "HC24")))]
                    return crate::execution_attempt::canonical_decode_attempt_error(
                        resource,
                        |resource| {
                            io::Error::new(
                                io::ErrorKind::InvalidData,
                                CommitmentError::Resource(resource),
                            )
                        },
                    );
                }
                return io::Error::new(
                    io::ErrorKind::InvalidData,
                    CommitmentError::Resource(resource),
                )
                .into();
            }
            io::Error::new(io::ErrorKind::InvalidData, error).into()
        })?;
    let timestamp_ms = u64::try_from(block.header().creation_time().as_millis())
        .map_err(|_| invalid("block time exceeds u64 milliseconds"))?;
    result
        .check_block(block.header().height().get(), timestamp_ms)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
    let result = result.commitment();
    let (len, hash) = match prepared_identity() {
        Some(identity) => identity,
        None => block
            .executed_block_wire_identity()
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?,
    };
    let input_commitment = || {
        if let Some(read) = checked_inputs {
            return read();
        }
        // The structural check above recomputed this header root from all actual inputs.
        let count = NonZeroU64::new(u64::try_from(block.network_entrypoint_count()).ok()?)?;
        Some(MerkleTreeCommitment::new(
            block.header().merkle_root()?,
            count,
        ))
    };
    if result.height != block.header().height().get()
        || result.execution.executed_block_wire_len != len
        || result.execution.executed_block_wire_hash != hash
        || result.execution.transaction_input_commitment != input_commitment()
        || result.execution.transaction_output_commitment != block.output_merkle_commitment()
    {
        return Err(invalid("executed block differs from its certified result commitment").into());
    }
    Ok((len, hash))
}"#)
]

end Sumeragi.KuraAppend
