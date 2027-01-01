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

/-- Verdicts for the ordered entrypoint root and the routing bundle on the
actual payload. Only unmerged external entries have stable inputs for reuse. -/
structure InputChecks where
  rootOk : Bool
  contextOk : Bool
  unmerged : Bool
  externalOnly : Bool
  deriving DecidableEq, Repr

/-- Both header fields must match, including absent fields. -/
def InputChecks.ok (i : InputChecks) : Bool := i.rootOk && i.contextOk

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
  inputs : InputChecks
  auxiliaryOk : Bool
  outputStructureOk : Bool
  outputNodesOk : Bool
  timestampMs : Nat
  wireIdentity : Option (Nat × Nat)
  inputRoot : Nat
  outputRoot : Nat
  proposalChunks : Option (List Bytes)
  fastComparison : Bool
  deriving DecidableEq, Repr

/-- The full proposal verdict includes DA, pins, policies, NPoS and beacon. -/
def Frame.proposalCommitmentsOk (f : Frame) : Bool := f.inputs.ok && f.auxiliaryOk

/-- The two header claims checked against the entrypoints and routing bundle, and the
values a full traversal of that payload computes. `none` is an absent field or bundle. -/
structure InputReaders where
  headerRoot : Frame → Option Nat
  headerContext : Frame → Option Nat
  root : Frame → Option Nat
  context : Frame → Option Nat

/-- The original comparison in `validate_proposal_commitments`. -/
def InputReaders.ok (r : InputReaders) (f : Frame) : Bool :=
  r.headerRoot f == r.root f && r.headerContext f == r.context f

/-- The private cells of an exclusive proposal owner. Each keeps the first result of the
original traversal of the borrowed graph. That graph cannot change before the
installation consumes its owner, so a filled cell still has the value of `owner`. -/
structure Computed (r : InputReaders) where
  owner : Frame
  root : Option (Option Nat)
  context : Option Nat
  rootExact : ∀ x, root = some x → x = r.root owner
  contextExact : ∀ x, context = some x → r.context owner = some x

/-- `validate_proposal_commitments_with`. Only two filled cells of this same borrow count,
and each read asks for a root compact codec. Every other call traverses the payload. -/
def inputVerdict (r : InputReaders) (f : Frame) (cells : Option (Computed r))
    (reusable : Bool) : Bool :=
  let active := cells.filter fun c =>
    (c.context.isSome && c.root.isSome) && c.owner == f && reusable
  let root := (active.bind Computed.root).getD (r.root f)
  let context := (r.context f).map ((active.bind Computed.context).getD ·)
  r.headerRoot f == root && r.headerContext f == context

/-- Reuse cannot change the verdict. In particular `validate_proposal_commitments` offers
no cells, and both setters keep the comparison that `checkedInstall` requires. -/
theorem inputVerdict_exact (r : InputReaders) (f : Frame) (cells : Option (Computed r))
    (reusable : Bool) : inputVerdict r f cells reusable = r.ok f := by
  unfold inputVerdict InputReaders.ok
  cases cells with
  | none => cases r.context f <;> simp
  | some c =>
    by_cases hit : ((c.context.isSome && c.root.isSome) && c.owner == f && reusable) = true
    · simp only [Bool.and_eq_true, beq_iff_eq, Option.isSome_iff_exists] at hit
      obtain ⟨⟨⟨⟨context, held⟩, ⟨root, filled⟩⟩, rfl⟩, rfl⟩ := hit
      simp [Option.filter, held, filled, c.rootExact _ filled, c.contextExact _ held]
    · cases r.context f <;> simp [Option.filter, hit]

/-- The complete output verdict checks actual row structure and all cached output nodes. -/
def Frame.outputMerkleOk (f : Frame) : Bool := f.outputStructureOk && f.outputNodesOk

namespace SealBound

/-- `ValidBlock::measured_execution_wire` applies the current cap and both codec
meters. A missing measurement always goes through the original verifier. -/
def fromValid (cap : Nat) (metered : Bool) (saved : Option (Nat × Nat)) : Option (Nat × Nat) :=
  saved.bind fun x => if x.1 ≤ cap ∧ metered = false then some x else none

end SealBound

/-- The exclusive ValidBlock owner before certification. The optional field is
the attachment from State, distinct from the identity returned by verification.
The proof records the two checks performed before either setter can attach. -/
structure Attachment (f : Frame) where
  saved : Option (Nat × Nat)
  checked : ∀ x, saved = some x → f.inputs.ok = true

/-- Both the ordinary and staged setters call OutputProposal.checked before
installation. The caller supplies the result of the remaining setter checks
and the optional retained measurement (SealBound.retainWire). -/
def checkedInstall (f : Frame) (accepted : Bool) (saved : Option (Nat × Nat)) :
    Option (Attachment f) :=
  if h : f.proposalCommitmentsOk = true then
    have both : f.inputs.ok = true ∧ f.auxiliaryOk = true := by
      simpa only [Frame.proposalCommitmentsOk, Bool.and_eq_true] using h
    if accepted then some ⟨saved, fun _ _ => both.1⟩ else none
  else none

/-- Neither a staged hit nor a typed retry can publish an unchecked attachment. -/
theorem checkedInstall_iff (f : Frame) (accepted : Bool) (saved : Option (Nat × Nat)) :
    (checkedInstall f accepted saved).isSome = true ↔
      f.proposalCommitmentsOk = true ∧ accepted = true := by
  unfold checkedInstall
  split <;> cases accepted <;> simp_all

/-- Clone, mutable access (including a rolled-back write) and receipt of
another graph start with no attachment, even when all wire bytes agree. -/
def invalidated (f : Frame) : Attachment f := ⟨none, by simp⟩

/-- The second lookup at certification must still return the witness value. -/
def Attachment.original {f : Frame} (a : Attachment f) (cap : Nat) (metered : Bool)
    (value : Nat × Nat) : Bool :=
  (SealBound.fromValid cap metered a.saved).any (· == value)

theorem Attachment.original_iff {f : Frame} (a : Attachment f) (cap : Nat) (metered : Bool)
    (value : Nat × Nat) :
    a.original cap metered value = true ↔
      a.saved = some value ∧ value.1 ≤ cap ∧ metered = false := by
  cases e : a.saved with
  | none => simp [original, SealBound.fromValid, e]
  | some x =>
    by_cases bound : x.1 ≤ cap ∧ metered = false
    · simp [original, SealBound.fromValid, e, bound] <;> grind
    · simp [original, SealBound.fromValid, e, bound] <;> grind

/-- A successful remeasurement cannot restore lost input evidence. -/
@[simp] theorem invalidated_original (f : Frame) (cap : Nat) (metered : Bool) (value : Nat × Nat) :
    (invalidated f).original cap metered value = false := rfl

/-- A measurement obtained during successful witness verification, by the complete
validation or the seal-bound route (`SealBound.verifyWitness_nodes` supplies `nodes`).
The executor retains the allocation that received the certificate. Its
certificate-free projection is the one measured before attachment. -/
structure PreparedIdentity where
  owner : Frame
  measured : Nat × Nat
  exact : owner.wireIdentity = some measured
  nodes : owner.outputNodesOk = true
  originalInputs : Bool
  checkedInputs : originalInputs = true → owner.inputs.ok = true

/-- Attaching only the certificate preserves the certificate-free projection
and the checked output tree. -/
def PreparedIdentity.afterCertificate (before certified : Frame) (value : Nat × Nat)
    (measured : before.wireIdentity = some value)
    (preserved : certified.wireIdentity = before.wireIdentity)
    (nodes : before.outputNodesOk = true)
    (nodesPreserved : certified.outputNodesOk = before.outputNodesOk) : PreparedIdentity :=
  ⟨certified, value, preserved.trans measured, nodesPreserved.trans nodes, false, by simp⟩

/-- Certificate-only move into the reserved shared allocation. The stored
frame changes, while the payload, executed projection and nodes stay put. -/
def Frame.freeze (before : Frame) (id : Nat) (wire : Bytes) (cert : Certificate) : Frame :=
  {before with id, wire, cert := some cert}

/-- Snapshot the attachment before the certificate write clears it. Only
that snapshot can supplement the verifier's measurement and node proof. -/
def certify (before : Frame) (a : Attachment before) (cap : Nat) (metered : Bool)
    (value : Nat × Nat) (measured : before.wireIdentity = some value)
    (nodes : before.outputNodesOk = true) (id : Nat) (wire : Bytes) (cert : Certificate) :
    PreparedIdentity :=
  let base := PreparedIdentity.afterCertificate before (before.freeze id wire cert)
    value measured rfl nodes rfl
  {base with
    originalInputs := a.original cap metered value
    checkedInputs := fun h => a.checked value ((a.original_iff ..).mp h).1}

/-- Remeasuring a clone or a mutated owner still supplies the independently
checked measurement, and never the stronger original-input bit. -/
theorem certify_invalidated (before : Frame) (cap : Nat) (metered : Bool)
    (value : Nat × Nat) (measured : before.wireIdentity = some value)
    (nodes : before.outputNodesOk = true) (id : Nat) (wire : Bytes) (cert : Certificate) :
    let p := certify before (invalidated before) cap metered value measured nodes id wire cert
    p.measured = value ∧ p.originalInputs = false := ⟨rfl, rfl⟩

/-- Eligibility requires inactive codec meters and sufficient archive space.
Frame equality includes the immutable shared allocation identity. -/
private def usePrepared (f : Frame) (p : PreparedIdentity) (eligible : Bool) : Bool :=
  eligible && p.owner == f

/-- Additional codec conditions for the partial structural validator. The
wire check already guards the current archive cap and the two work meters. -/
structure InputScope where
  atRoot : Bool := true
  layoutGuard : Bool := false
  prepaid : Bool := false

/-- PreparedWireIdentity.for_append followed by the data model's own guard. -/
def skipInputs (f : Frame) (prepared : Option PreparedIdentity) (eligible : Bool)
    (scope : InputScope) : Bool :=
  prepared.any (fun p => usePrepared f p eligible && p.originalInputs) &&
    scope.atRoot && !scope.layoutGuard && !scope.prepaid &&
    f.inputs.unmerged && f.inputs.externalOnly

/-- Characterize every hit independently of whether the full checks succeed. -/
theorem skipInputs_iff (f : Frame) (prepared : Option PreparedIdentity) (eligible : Bool)
    (scope : InputScope) :
    skipInputs f prepared eligible scope = true ↔
      (∃ p, prepared = some p ∧ p.owner = f ∧ p.originalInputs = true) ∧
      eligible = true ∧ scope.atRoot = true ∧ scope.layoutGuard = false ∧
      scope.prepaid = false ∧ f.inputs.unmerged = true ∧ f.inputs.externalOnly = true := by
  cases prepared <;> simp [skipInputs, usePrepared, and_assoc, and_left_comm, and_comm]

/-- From the exclusive attachment through both lookups. In particular a
different shared allocation, invalidation, a stale value, or a meter at
either lookup forces the input traversal even if the witness succeeded. -/
theorem certify_skipInputs_iff (before current : Frame) (a : Attachment before)
    (cap : Nat) (metered : Bool) (value : Nat × Nat)
    (measured : before.wireIdentity = some value) (nodes : before.outputNodesOk = true)
    (id : Nat) (wire : Bytes) (cert : Certificate) (eligible : Bool) (scope : InputScope) :
    skipInputs current (some (certify before a cap metered value measured nodes id wire cert))
      eligible scope = true ↔
      (before.freeze id wire cert = current ∧ a.saved = some value ∧ value.1 ≤ cap ∧
        metered = false) ∧ eligible = true ∧ scope.atRoot = true ∧
      scope.layoutGuard = false ∧ scope.prepaid = false ∧ current.inputs.unmerged = true ∧
      current.inputs.externalOnly = true := by
  simp [skipInputs_iff, certify, PreparedIdentity.afterCertificate, Attachment.original_iff]

/-- The auxiliary commitments are always live, including for retained inputs. -/
def appendCommitments (f : Frame) (prepared : Option PreparedIdentity) (eligible : Bool)
    (scope : InputScope) : Bool :=
  if skipInputs f prepared eligible scope then f.auxiliaryOk else f.proposalCommitmentsOk

@[simp] theorem appendCommitments_exact (f : Frame) (prepared : Option PreparedIdentity)
    (eligible : Bool) (scope : InputScope) :
    appendCommitments f prepared eligible scope = f.proposalCommitmentsOk := by
  unfold appendCommitments
  split
  · rename_i hit
    obtain ⟨⟨p, _, same, original⟩, _⟩ := (skipInputs_iff ..).mp hit
    subst f
    simp [Frame.proposalCommitmentsOk, p.checkedInputs original]
  · rfl

def appendIdentity (f : Frame) (prepared : Option PreparedIdentity) (eligible : Bool) :=
  match prepared with
  | some p => if usePrepared f p eligible then some p.measured else f.wireIdentity
  | none => f.wireIdentity

/-- Fresh append can use the actual measurement of the original execution
when its only transformation was certificate attachment. -/
theorem appendIdentity_afterCertificate (before certified : Frame) (value : Nat × Nat)
    (measured : before.wireIdentity = some value)
    (preserved : certified.wireIdentity = before.wireIdentity)
    (nodes : before.outputNodesOk = true)
    (nodesPreserved : certified.outputNodesOk = before.outputNodesOk) :
    appendIdentity certified
      (some (PreparedIdentity.afterCertificate before certified value measured preserved nodes
        nodesPreserved)) true =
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

/-- Structure runs in the current call. Only an eligible receipt for this very
allocation can discharge the already checked output tree traversal. -/
def appendOutputMerkle (f : Frame) (prepared : Option PreparedIdentity) (eligible : Bool) : Bool :=
  f.outputStructureOk && (match prepared with
    | some p => if usePrepared f p eligible then true else f.outputNodesOk
    | none => f.outputNodesOk)

@[simp] theorem appendOutputMerkle_exact (f : Frame) (prepared : Option PreparedIdentity)
    (eligible : Bool) : appendOutputMerkle f prepared eligible = f.outputMerkleOk := by
  cases prepared with
  | none => rfl
  | some p =>
    by_cases h : p.owner = f
    · subst f
      cases eligible <;> simp [appendOutputMerkle, Frame.outputMerkleOk, usePrepared, p.nodes]
    · simp [appendOutputMerkle, Frame.outputMerkleOk, usePrepared, h]

/-- The index borrows the staged graph and its preparation through one store call.
Only a successful append validation in this call can supply the structure check.
The proposal comparison behind it is either made in this call or was made when
these outputs were installed on this same graph, with the same pinned payload slice.
A public store or reload supplies no witness. -/
structure IndexWitness where
  staged : Frame
  prepared : PreparedIdentity
  checked : Bool
  structureOk : checked = true →
    (staged.hasResults && staged.proposalCommitmentsOk && staged.outputStructureOk) = true

/-- Both allocation links must still match. Structure reuse additionally requires
an exact comparison, closed transfer rows and unchanged registry and codec scope.
Eligibility is checked again after I/O. -/
def indexOutputsValid (f : Frame) (witness : Option IndexWitness)
    (eligible sameScope : Bool) : Bool :=
  let prepared := witness.bind fun w => if w.staged == f then some w.prepared else none
  let reuse := witness.any fun w =>
    w.staged == f && usePrepared f w.prepared eligible && w.checked && sameScope
  if reuse then true
  else f.hasResults && f.proposalCommitmentsOk && appendOutputMerkle f prepared eligible

/-- Either reuse path agrees with full validation even on allocation substitution
or a change in scope. The preparation proves the tree nodes independently. -/
theorem indexOutputsValid_exact (f : Frame) (witness : Option IndexWitness)
    (eligible sameScope : Bool) :
    indexOutputsValid f witness eligible sameScope =
      (f.hasResults && f.proposalCommitmentsOk && f.outputMerkleOk) := by
  simp only [indexOutputsValid]
  split
  · rename_i reuse
    cases witness with
    | none => simp at reuse
    | some w =>
      simp [usePrepared] at reuse
      obtain ⟨⟨⟨hs, _, hp⟩, hc⟩, _⟩ := reuse
      have ok := w.structureOk hc
      have nodes := w.prepared.nodes
      rw [hs] at ok
      rw [hp] at nodes
      simp [Frame.outputMerkleOk, nodes, ok]
  · simp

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
  inputScope : InputScope := {}
  /-- A changed archive ceiling can affect the later wire lookup independently. -/
  wireEligible : Option Bool := none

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
early. `norito::verify_exact_canonical_frame` streams the canonical encoding into a
comparison with the offered bytes without a complete encoded buffer; its successful
result is exact canonical byte equality.
After such a complete match the verified header supplies the payload length for
the same archive ceiling the counting preflight applies, so the preflight verdict
is unchanged. A mismatch runs the counting preflight first, then the streaming
comparison. Encoding errors in either path are represented by the absent chunk
projection. -/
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

/-- The compared field can be supplied to Kura only when the comparison and
writer refer to the same graph and codec scope. For a closed proposal without
a merged suffix, the second field of the canonical proposal is the ordinary bare
payload. The result field can come from the image kept since installation
(`storeWithResult`). Every other input stays live, including the signatures and
certificate.
The result type can include a codec error and the subsequent length verdict. -/
def storeWithComparison {α : Type} (current owner : Frame) (eligible : Bool)
    (wire : Bytes) (field : Bytes → Option Bytes) (bare : Frame → Bytes)
    (writeFrame : Frame → Bytes → α) : α :=
  let payload := if eligible && current == owner then field wire else none
  writeFrame current (payload.getD (bare current))

theorem storeWithComparison_exact {α : Type} (current owner : Frame) (eligible : Bool)
    (wire : Bytes) (chunks : List Bytes) (field : Bytes → Option Bytes)
    (bare : Frame → Bytes) (writeFrame : Frame → Bytes → α)
    (matched : matchesProposal owner.fastComparison wire chunks = true)
    (layout : eligible = true → field (wireVersion :: chunks.flatten) = some (bare owner)) :
    storeWithComparison current owner eligible wire field bare writeFrame =
      writeFrame current (bare current) := by
  rw [(matchesProposal_iff ..).mp matched]
  by_cases same : current = owner
  · subst current
    cases eligible with
    | false => rfl
    | true => simp [storeWithComparison, layout rfl]
  · simp [storeWithComparison, same]

/-- The append can also take the result field from the image encoded when these
outputs were installed. The signatures and certificate stay live. A withdrawn,
foreign or out-of-scope image leaves the typed encoding. -/
def storeWithResult {α : Type} (current owner : Frame) (eligible : Bool)
    (image : Option Bytes) (bareResult : Frame → Bytes) (writeFrame : Frame → Bytes → α) : α :=
  writeFrame current
    ((if eligible && current == owner then image else none).getD (bareResult current))

/-- `sealed` is the native codec obligation: `RetainedFields` and `Fields` give the
bytes of the typed result encoder, and those bytes entered the certified identity. -/
theorem storeWithResult_exact {α : Type} (current owner : Frame) (eligible : Bool)
    (image : Option Bytes) (bareResult : Frame → Bytes) (writeFrame : Frame → Bytes → α)
    (sealed : ∀ b, image = some b → b = bareResult owner) :
    storeWithResult current owner eligible image bareResult writeFrame =
      writeFrame current (bareResult current) := by
  unfold storeWithResult
  split
  · rename_i h
    have same : current = owner := by simpa using ((Bool.and_eq_true _ _).mp h).2
    subst same
    cases image with
    | none => rfl
    | some b => simp [sealed b rfl]
  · rfl

/-- The complete comparison made when the outputs were installed. `slice` is the
identity of the pinned immutable payload, never an equality of contents. -/
structure SealedProposal (f : Frame) where
  slice : Nat
  bytes : Bytes
  matched : ∃ chunks, f.proposalChunks = some chunks ∧
    matchesProposal f.fastComparison bytes chunks = true

def proposalVerdict (f : Frame) (payload : Bytes) (slice : Nat)
    (sealed : Option (SealedProposal f)) (current : Bool) : Bool :=
  if sealed.any (fun s => current && s.slice == slice) then true
  else f.proposalChunks.any (fun c => matchesProposal f.fastComparison payload c)

/-- `pinned` holds because the pin keeps that allocation alive and immutable. -/
theorem proposalVerdict_exact (f : Frame) (payload : Bytes) (slice : Nat)
    (sealed : Option (SealedProposal f)) (current : Bool)
    (pinned : ∀ s, sealed = some s → s.slice = slice → s.bytes = payload) :
    proposalVerdict f payload slice sealed current =
      f.proposalChunks.any (fun c => matchesProposal f.fastComparison payload c) := by
  unfold proposalVerdict
  split
  · rename_i h
    cases sealed with
    | none => simp at h
    | some s =>
      simp only [Option.any_some, Bool.and_eq_true, beq_iff_eq] at h
      obtain ⟨chunks, found, ok⟩ := s.matched
      rw [← pinned s rfl h.2, found]
      simp [ok]
  · rfl

namespace StoredTranscript

/-- The spans of a supported compact singleton, in wire order. The two
accounts and three hashes have fixed bare widths. Asset and witness spans
include their field prefixes. Quantities are five consecutive, individually
framed typed writes. The map key is outside this value. -/
structure Spans where
  batch : {b : Bytes // b.length = 32}
  source : {b : Bytes // b.length = 50}
  destination : {b : Bytes // b.length = 50}
  asset : Bytes
  quantities : Bytes
  witnesses : Bytes
  authority : {b : Bytes // b.length = 32}
  poseidon : {b : Bytes // b.length = 32}

/-- Compact prefix writer and fixed sequence counts from the canonical codec. -/
structure Layout where
  length : Nat → Bytes
  one : Bytes
  accountCount : Bytes

/-- Bare delta with the indicated static fields and actual replacements. -/
def delta (l : Layout) (sample row : Spans) : Bytes :=
  let account := l.length (l.accountCount.length + 50) ++ l.accountCount
  account ++ row.source.val ++ account ++ row.destination.val ++ sample.asset ++
    row.quantities ++ sample.witnesses

/-- Four enclosing field lengths come from the original sample. The inner
digest field and both account prefixes have fixed lengths. -/
def render (l : Layout) (sample row : Spans) : Bytes :=
  let d := (delta l sample sample).length
  let ds := l.one.length + (l.length d).length + d
  let digest := l.length 32
  let opt := 1 + digest.length + 32
  let entry := digest.length + 32 + (l.length ds).length + ds +
    digest.length + 32 + (l.length opt).length + opt
  let value := l.one.length + (l.length entry).length + entry
  l.length value ++ l.one ++ l.length entry ++ digest ++ row.batch.val ++
    l.length ds ++ l.one ++ l.length d ++ delta l sample row ++
    digest ++ row.authority.val ++ l.length opt ++ [1] ++ digest ++ row.poseidon.val

/-- Reusing the sample's enclosing lengths emits the ordinary row's bytes.
Individual quantities, account identities and all hashes may differ. The
ordinary typed encoder supplies each span and the checked scratch offsets. -/
theorem render_exact (l : Layout) (sample row : Spans)
    (asset : sample.asset = row.asset) (paths : sample.witnesses = row.witnesses)
    (width : sample.quantities.length = row.quantities.length) :
    render l sample row = render l row row := by
  have same : (delta l sample sample).length = (delta l row row).length := by
    simp only [delta, List.length_append, sample.source.property, row.source.property,
      sample.destination.property, row.destination.property, asset, paths, width]
  have actual : delta l sample row = delta l row row := by simp [delta, asset, paths]
  simp only [render, same, actual]

end StoredTranscript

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
  require (appendCommitments f env.preparedIdentity env.reuseEligible env.inputScope = true)
  require (appendOutputMerkle f env.preparedIdentity env.reuseEligible = true)
  let r ← env.decodeResult env.rootScope cert.resultPreimage
  require (f.timestampMs < 2^64)
  require (r.headerHeight = f.height ∧ r.timestamp.toNat = f.timestampMs)
  let (len,hash) ← get (appendIdentity f env.preparedIdentity (env.wireEligible.getD env.reuseEligible))
  require (r.height = f.height ∧ r.identity = ⟨len,hash,f.inputRoot,f.outputRoot⟩)

/-- Reuse preserves the entire validation result, including any earlier
rejection and the original refusal from the scoped preimage decoder. -/
theorem validate_without_preparation (env : Env) (f : Frame) :
    validate env f = validate {env with preparedIdentity := none} f := by
  simp only [validate, appendCommitments_exact, appendOutputMerkle_exact, appendIdentity_exact]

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
      f.outputMerkleOk = true ∧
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

/-- Only a fresh, successful store creates the original frame's checked length and
hash. An exact restage can preserve it. Readback alone cannot create it. -/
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

/-- An eligible repeat prepare tests the prior receipt under the slot lock.
Equality of frames includes the allocation id. A plain stage, an active
meter or a different owner supplies no prepared measurement. -/
def restageIdentity (old : Option (Nat × Frame)) (prior : Option (Nat × Nat))
    (hash : Nat) (f : Frame) (p : Option PreparedIdentity) (eligible : Bool) :=
  let measured := p.bind fun x => if usePrepared f x eligible then some x.measured else none
  if old = some (hash, f) ∧ measured = prior then prior else none

/-- A successful lookup implies the same slot, its original receipt and an
agreeing eligible prepare. Conversely those three conditions preserve it. -/
theorem restageIdentity_iff (old : Option (Nat × Frame)) (prior : Option (Nat × Nat))
    (hash : Nat) (f : Frame) (p : Option PreparedIdentity) (eligible : Bool) (wire : Nat × Nat) :
    restageIdentity old prior hash f p eligible = some wire ↔
      old = some (hash, f) ∧ prior = some wire ∧
      (p.bind fun x => if usePrepared f x eligible then some x.measured else none) = some wire := by
  unfold restageIdentity
  dsimp only
  split
  · rename_i h
    exact ⟨fun e => ⟨h.1, e, h.2.trans e⟩, fun h' => h'.2.1⟩
  · rename_i h
    exact ⟨by simp, fun e => False.elim (h ⟨e.1, e.2.2.trans e.2.1.symm⟩)⟩

/-- The slot must still hold the key looked up for this QC when the store
records its successful write. A busy slot can always drop the hint. -/
def recordedIdentity (slot : Option (Nat × Frame)) (qc : QC) (e : Evidence) :=
  if slot.map Prod.fst = some qc.fields.value.blockHash then
    appendedIdentity (slot.map Prod.snd) e
  else none

/-- Restaging cannot turn readback or a different append into evidence for
this graph. The authorization still traces to the original successful write. -/
theorem restageIdentity_sound (env : Env) (b : Body) (qc : QC) (e : Evidence)
    (old : Option (Nat × Frame)) (hash : Nat) (f : Frame)
    (p : Option PreparedIdentity) (eligible : Bool) (wire : Nat × Nat)
    (success : write env b qc = .ok e)
    (hit : restageIdentity old (recordedIdentity old qc e)
      hash f p eligible = some wire) :
    hash = qc.fields.value.blockHash ∧ e = .appended f ∧
      env.store f = true ∧ checkFrame env b qc f = .ok () ∧
      f.wireIdentity = some wire := by
  obtain ⟨same, prior, _⟩ := (restageIdentity_iff ..).mp hit
  unfold recordedIdentity at prior
  split at prior
  case isFalse => contradiction
  rename_i key
  obtain ⟨g, event, owner, stored, checked, exactWire⟩ :=
    appendedIdentity_sound env b qc e _ wire success prior
  have eq : f = g := by simpa [same] using owner
  subst g
  exact ⟨by simpa [same] using key, event, stored, checked, exactWire⟩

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
    ⟨34,9,57,[6,7],some 1,true,some c,⟨true,true,true,true⟩,true,true,true,
      40,some (9,18),25,50,some [[8],[],[9,10]],false⟩
  let commitment : ResultCommitment := ⟨9,40,9,⟨9,18,25,50⟩⟩
  let env : Env := {
    pool := 1, instanceId := 3, rootScope := 24, tip := 8, config := fun _ => .ok (some config),
    bitmapOk := fun _ _ => true, verifyAggregate := fun _ _ => true, read := fun _ => .ok none,
    staging := some (41,f), canonicalHeader := fun _ => some [2], canonicalQC := fun _ => some [3],
    canonicalAvailability := fun _ => some [4], resultOf := fun _ => some 52,
    decodeResult := fun scope bytes => if scope = 24 ∧ bytes = [5] then .ok commitment else .error invalid,
    store := fun frame => frame == f }
  let old := {env with tip := 9, staging := none, read := fun _ => .ok (some (b.toBodyValue,qc)), store := fun _ => false}
  let before := {f with cert := none}
  let attachment := (checkedInstall before true (some (9,18))).getD (invalidated before)
  let prepared := certify before attachment 9 false (9,18) rfl rfl f.id f.wire c
  let remeasured := certify before (invalidated before) 9 false (9,18) rfl rfl f.id f.wire c
  let badTree := {f with id := 35, outputNodesOk := false}
  let badStructure := {f with outputStructureOk := false}
  let structurePrepared : PreparedIdentity := ⟨badStructure,(9,18),rfl,rfl,true,fun _ => rfl⟩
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
    skipInputs f (some prepared) true {} = true ∧
    skipInputs f (some remeasured) true {} = false ∧
    skipInputs f none true {} = false ∧
    skipInputs {f with id := 99} (some prepared) true {} = false ∧
    skipInputs f (some prepared) true {prepaid := true} = false ∧
    appendOutputMerkle badTree (some prepared) true = false ∧
    indexOutputsValid f (some ⟨f,prepared,true,fun _ => rfl⟩) true true = true ∧
    indexOutputsValid badTree (some ⟨f,prepared,true,fun _ => rfl⟩) true true = false ∧
    indexOutputsValid badTree (some ⟨badTree,prepared,true,fun _ => rfl⟩) true true = false ∧
    indexOutputsValid badStructure (some ⟨badStructure,structurePrepared,false,by simp⟩) true true = false ∧
    validate {env with preparedIdentity := some structurePrepared, reuseEligible := true}
      badStructure = .error invalid

example : publicationControls := by
  repeat' first | rfl | apply And.intro

private def Part.rustCheck : Part → String
  | .header => "norito::verify_exact_canonical_frame(body.header(), certificate.consensus_header())
            .map_err(codec)?;"
  | .qc => "norito::verify_exact_canonical_frame(qc, certificate.commit_qc()).map_err(codec)?;"
  | .availability => "norito::verify_exact_canonical_frame(body.availability(), certificate.availability())
            .map_err(codec)?;"

private def writeRust := "pub(super) fn write(&self, body: &AvailableBody, qc: &Qc) -> Result<(), Attempt<io::Error>> {
        self.kura.settle_early_body();
        let mut retire = RetireOnRefusal(Some((&self.staging, &qc.block_hash)));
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
        retire.0 = None;
        let executed = &staged.executed;
        let result = prepared
            .as_ref()
            .and_then(|p| WithdrawnResult::take(p, executed));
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
        let same_scope = ComparedProposal::validation_scope();
        let validation =
            super::execution::validate_for_append(executed, self.root_scope, prepared.as_ref())?;
        let wire = body.payload().as_slice();
        let sealed = result
            .as_ref()
            .and_then(|result| {
                result.checked_source(prepared.as_ref()?, executed, &validation, wire)
            })
            .filter(|_| same_scope());
        // Keep this pin in the caller through every Kura return and unwind.
        // The comparison itself borrows the exact body slice for the call.
        let (result, payload_pin) = match result.and_then(WithdrawnResult::into_writer) {
            Some((image, pin)) => (Some(image), pin),
            None => (None, None),
        };
        let sealed = sealed.filter(|_| payload_pin.is_some());
        let proposal = if sealed.is_some() {
            None
        } else {
            Some(matches_payload(executed, wire)?.ok_or_else(|| {
                invalid(\"staged proposal differs from the original signed payload\")
            })?)
        };
        let identity = validation.identity;
        let witness = prepared.as_ref().map(|prepared| PreparedIndexWitness {
            block: executed,
            prepared,
            checked: (sealed.is_some() || same_scope()).then_some(CheckedStructure {
                proposal: proposal.as_ref(),
                sealed: sealed.as_ref().map(|source| (executed, source)),
                result,
                validation,
            }),
            proposal: proposal.as_ref(),
        });
        self.kura
            .store_block_with_index_witness(executed.clone(), witness)
            .map_err(io::Error::other)?;
        drop(payload_pin);
        self.staging.record_append(&staged, identity);
        Ok(())
    }"

/-! ## Seal-bound output verification

`StateBlock::bound_seal` lets `verified_execution_output` (Finishing),
`verify_publication_witness_with` (prepare's witness check and commit authorization) and
the attachment check of `execute_and_seal_ordinary_outputs_with_amx` skip the complete
`SignedBlock::validate_execution_outputs`. It requires an unmetered measurement of the
very block whose proposal and certificate-free identity equal the locally minted seal's,
within the frozen executed-wire limit. `bound_complete` shows that the complete verdict
then holds. The `*_exact` theorems show that each Rust order returns exactly what the
original order returns, including every refusal and its first error. The laws, as
discharged in Rust:

* When keyed AXT source receipts are selected, the checked proposal stages
  prepaid carrier membership before execution. Keyed attachment checks the
  signed source again before installation. A refusal at either site returns
  before a seal is minted. `sealAfterAttach_exact` starts with the measured
  attachment and makes no claim about membership admission.
* `Seal` is minted by `attach_execution_outputs` after `install_source_outputs`
  accepts the value under the frozen write-once limits. Both `OutputProposal::install`
  and `install_staged_result` call `checked` before attaching a result. The exclusive owner lends
  only a shared proposal through the last commitment check. Reuse requires only
  External entries with memoized intents and an unmetered root without ambient
  decode flags on that same borrow. In particular the registry-sensitive outer hash
  of a sealed reveal is always checked again. The consuming install
  validates the actual rows, structure, policy and frame limit. Its optional scheduler
  can only run the supplied job. Each indexed leaf uses its original row, and each
  parent reads the same ordered pair after both children have joined. A missing
  slot precludes projection. A staging miss returns to the typed setter before
  attachment. The identity is measured before any other change.
  A worker may compare the entire original proposal frame during execution of
  plain transfers. Both the immutable wire slice and the exclusive proposal
  borrow remain live through installation. Reuse requires the same slice
  including its length, instruction registry, chain and unmetered compact
  profile after scheduling. Otherwise installation compares the wire itself.
  A complete comparison also fixes every bare external entry. The ordered
  AXT digest can replace each compact element prefix with its V1 wire length
  and version byte. The count, remaining wire budget and end of the entry
  sequence must agree. A miss leaves the typed digest writer in charge.
  Only the compared bare payload enters the new frame. All output checks,
  framing, checksum and identity measurement remain at installation.
* `structure_canonical`, `rows_canonical`, `leaves_canonical`: those checks read only
  values that the canonical certificate-free wire carries. The cached internal nodes
  are not on the wire; `parentsOk` checks them.
* `Measures`: an unmetered `executed_block_wire_identity` encodes the frame (the Merkle
  view rechecks every cached internal node) and refuses a payload above the current
  archive cap. An admitted append receipt (`Receipt`) gives the same facts.
  The original `ValidBlock` can also lend the exact measurement from attachment
  (`fromValid_measures`). The Rust ownership assumption is that the measured
  graph is unchanged. Cloning drops the measurement and every mutable borrow
  clears it first, including the certificate-only write. Witness verification
  retains its own identity across that write (`PreparedIdentity.afterCertificate`).
* `Binds`: equal length and Blake2b-256 of the executed wire mean the same wire, the
  collision-resistance assumption finalize already makes for its binding. -/

namespace SealBound

/-- The executed block as the complete output validation reads it. `wire` is the
canonical certificate-free executed wire: the version byte and the canonical frame
of signatures, payload and result. It omits the cached internal output nodes, which
`nodesOk` checks, and the non-wire lifecycle custody, which no check reads. -/
structure Model (P L : Type) where
  wire : P → Bytes
  /-- Blake2b-256 of the executed wire, as `executed_block_wire_identity` returns it. -/
  digest : Bytes → Nat
  /-- `SignedBlock::hash`, the header hash. -/
  proposal : P → Nat
  /-- Results present, proposal commitments, AXT policy snapshot and output rows. -/
  structureOk : P → Bool
  /-- `limits.validate_outputs(outputs)`. -/
  rowsWithin : L → P → Bool
  /-- `limits.max_executed_wire_bytes.min(MAX_EXECUTED_BLOCK_WIRE_BYTES)`. -/
  wireLimit : L → Nat
  /-- The canonical frame encodes: no codec refusal, `wire` is its image. -/
  encodes : P → Bool
  /-- The cached leaf level and layout equal the hashes of the actual output rows. -/
  leavesOk : P → Bool
  /-- Every cached internal output node is the hash of its children. -/
  parentsOk : P → Bool
  /-- These checks read canonical values only: the wire carries the rows, the leaf
  level and the layout, but not the cached internal nodes. -/
  structure_canonical : ∀ p q, encodes p = true → encodes q = true → wire p = wire q →
    structureOk p = structureOk q
  rows_canonical : ∀ lim p q, encodes p = true → encodes q = true → wire p = wire q →
    rowsWithin lim p = rowsWithin lim q
  leaves_canonical : ∀ p q, encodes p = true → encodes q = true → wire p = wire q →
    leavesOk p = leavesOk q

variable {P L : Type} {m : Model P L}

/-- `validate_leaves` over the actual output rows: every cached output node. -/
def Model.nodesOk (m : Model P L) (p : P) : Bool := m.leavesOk p && m.parentsOk p

/-- The frame payload: the executed wire minus its version byte and the 40-byte
Norito header (the output candidate has no alignment padding). -/
def Model.payloadLen (m : Model P L) (p : P) : Nat := (m.wire p).length - 41

/-- The certificate-free identity `(wire_bytes, wire_hash)`. -/
def Model.identity (m : Model P L) (p : P) : Nat × Nat :=
  ((m.wire p).length, m.digest (m.wire p))

/-- The complete `validate_execution_outputs(limits)` verdict under archive cap `cap`. -/
def Model.complete (m : Model P L) (lim : L) (cap : Nat) (p : P) : Bool :=
  m.encodes p && m.structureOk p && m.rowsWithin lim p && m.nodesOk p &&
    decide ((m.wire p).length ≤ m.wireLimit lim) && decide (m.payloadLen p ≤ cap)

/-- A successful unmetered measurement `x` of `p` under archive cap `cap`: the
canonical encoding succeeded, rechecked every cached internal node and kept the
payload within the cap. -/
def Model.Measures (m : Model P L) (cap : Nat) (p : P) (x : Nat × Nat) : Prop :=
  x = m.identity p ∧ m.encodes p = true ∧ m.parentsOk p = true ∧ m.payloadLen p ≤ cap

/-- A locally minted seal under the frozen limits `lim`. `minted` is the ghost
value accepted by the ordinary or staged checked output installation that
supplied the certificate-free measurement. -/
structure Seal (m : Model P L) (lim : L) where
  minted : P
  proposal : Nat
  identity : Nat × Nat
  witness : Option Nat
  encodes : m.encodes minted = true
  structureOk : m.structureOk minted = true
  leavesOk : m.leavesOk minted = true
  rowsWithin : m.rowsWithin lim minted = true
  withinLimit : (m.wire minted).length ≤ m.wireLimit lim
  proposalEq : proposal = m.proposal minted
  identityEq : identity = m.identity minted

/-- `bound_seal`'s comparison: `verify_binding` and the frozen wire limit. -/
def bound {lim : L} (s : Seal m lim) (p : P) (x : Nat × Nat) : Bool :=
  m.proposal p == s.proposal && x == s.identity && decide (x.1 ≤ m.wireLimit lim)

/-- Seal-bound identity equality implies the complete verdict. -/
theorem bound_complete {lim : L} {cap : Nat} (s : Seal m lim) {p : P} {x : Nat × Nat}
    (measured : m.Measures cap p x)
    (binds : m.identity p = m.identity s.minted → m.wire p = m.wire s.minted)
    (h : bound s p x = true) : m.complete lim cap p = true := by
  obtain ⟨hx, enc, parents, archive⟩ := measured
  simp only [bound, Bool.and_eq_true, beq_iff_eq, decide_eq_true_eq] at h
  obtain ⟨⟨_, ident⟩, limit⟩ := h
  have wire : m.wire p = m.wire s.minted := binds (hx.symm.trans (ident.trans s.identityEq))
  have len : (m.wire p).length = x.1 := by rw [hx]; rfl
  simp only [Model.complete, Model.nodesOk, Bool.and_eq_true, decide_eq_true_eq]
  refine ⟨⟨⟨⟨⟨enc, ?_⟩, ?_⟩, ?_, parents⟩, by omega⟩, archive⟩
  · rw [m.structure_canonical _ _ enc s.encodes wire]; exact s.structureOk
  · rw [m.rows_canonical _ _ _ enc s.encodes wire]; exact s.rowsWithin
  · rw [m.leaves_canonical _ _ enc s.encodes wire]; exact s.leavesOk

/-- A durable append receipt for this exact graph: its length is the actual
executed wire, Kura's append validated every cached output node, and
`can_reuse_publication_wire` admitted it under the current archive cap. -/
def Model.Receipt (m : Model P L) (cap : Nat) (p : P) (x : Nat × Nat) : Prop :=
  x = m.identity p ∧ m.encodes p = true ∧ m.nodesOk p = true ∧ x.1 ≤ cap

/-- `MeasuredOutputAttachment::after_append` reuses an admitted receipt as the measurement. -/
theorem Model.Receipt.measures {cap : Nat} {p : P} {x : Nat × Nat} (r : m.Receipt cap p x) :
    m.Measures cap p x := by
  obtain ⟨hx, enc, nodes, capped⟩ := r
  simp only [Model.nodesOk, Bool.and_eq_true] at nodes
  refine ⟨hx, enc, nodes.2, ?_⟩
  have : x.1 = (m.wire p).length := by rw [hx]; rfl
  simp only [Model.payloadLen]; omega

/-- `appended_outputs_revalidate`. -/
def revalidate (m : Model P L) (lim : L) (p : P) (n : Nat) : Bool :=
  m.structureOk p && m.rowsWithin lim p && decide (n ≤ m.wireLimit lim)

theorem revalidate_complete {lim : L} {cap : Nat} {p : P} {x : Nat × Nat}
    (receipt : m.Receipt cap p x) (h : revalidate m lim p x.1 = true) :
    m.complete lim cap p = true := by
  obtain ⟨hx, enc, nodes, capped⟩ := receipt
  have len : x.1 = (m.wire p).length := by rw [hx]; rfl
  simp only [revalidate, Bool.and_eq_true, decide_eq_true_eq] at h
  obtain ⟨⟨st, rows⟩, limit⟩ := h
  simp only [Model.complete, Model.payloadLen, Bool.and_eq_true, decide_eq_true_eq]
  exact ⟨⟨⟨⟨⟨enc, st⟩, rows⟩, nodes⟩, by omega⟩, by omega⟩

inductive SealError where
  | notSealed | capacity | witness
  | invalid (code : Nat) | measure (code : Nat) | seal (code : Nat)
  deriving DecidableEq, Repr

theorem ok_bind {α β : Type} (a : α) (f : α → Except SealError β) :
    (Except.ok a >>= f) = f a := rfl
theorem error_bind {α β : Type} (e : SealError) (f : α → Except SealError β) :
    (Except.error e >>= f) = Except.error e := rfl
theorem map_ok {α β : Type} (f : α → β) (a : α) :
    Except.map f (Except.ok a : Except SealError α) = Except.ok (f a) := rfl
theorem map_error {α β : Type} (f : α → β) (e : SealError) :
    Except.map f (Except.error e : Except SealError α) = Except.error e := rfl

attribute [local simp] ok_bind error_bind map_ok map_error

/-- One call on a `StateBlock` whose frozen output limits are `lim`. -/
structure Call (m : Model P L) (lim : L) where
  /-- `ExecutionOutputPlanState::Sealed`. -/
  plan : Option (Seal m lim)
  /-- `frozen_output_capacity()` succeeds (write-once: it then returns `lim`). -/
  frozen : Bool
  /-- `max_archive_len()` during this call. -/
  cap : Nat
  /-- A decode-limit scope or bounded encode work is active. -/
  metered : Bool
  /-- `validate_execution_outputs(lim)`, with its first error. -/
  validate : P → Except SealError Unit
  /-- The measurement used by this call, of the graph under verification. -/
  measure : P → Except SealError (Nat × Nat)
  /-- `verify_measured_output_seal`: binding, header, World delta, surface, FASTPQ. -/
  verifyMeasured : Seal m lim → P → Nat × Nat → Except SealError Unit
  validate_ok : metered = false → ∀ p, validate p = .ok () ↔ m.complete lim cap p = true
  measure_sound : metered = false → ∀ p x, measure p = .ok x → m.Measures cap p x

variable {lim : L}

/-- `validated_output_seal_with`. -/
def validatedSealWith (c : Call m lim) (p : P) (appended : Option Nat) :
    Except SealError (Seal m lim) :=
  match c.plan with
  | none => .error .notSealed
  | some s =>
    if !c.frozen then .error .capacity
    else if appended.any (revalidate m lim p) then .ok s
    else (c.validate p).map fun _ => s

/-- `bound_seal`. -/
def boundSeal (c : Call m lim) (p : P) (x : Nat × Nat) : Option (Seal m lim) :=
  if c.metered then none
  else match c.plan with
    | none => none
    | some s => if c.frozen && bound s p x then some s else none

/-- The binding assumption: the current graph does not collide with the sealed one. -/
def Binds (c : Call m lim) (p : P) : Prop :=
  ∀ s, c.plan = some s → m.identity p = m.identity s.minted → m.wire p = m.wire s.minted

theorem boundSeal_validated {c : Call m lim} {p : P} {x : Nat × Nat} {s : Seal m lim}
    (measured : c.metered = false → m.Measures c.cap p x) (binds : Binds c p)
    (h : boundSeal c p x = some s) (appended : Option Nat) :
    validatedSealWith c p appended = .ok s := by
  unfold boundSeal at h
  cases hm : c.metered with
  | true => simp [hm] at h
  | false =>
    simp only [hm] at h
    cases hp : c.plan with
    | none => simp [hp] at h
    | some s' =>
      simp only [hp] at h
      cases hf : c.frozen <;> cases hb : bound s' p x <;> simp [hf, hb] at h
      subst h
      have complete := bound_complete s' (measured hm) (binds s' hp) hb
      have ok := (c.validate_ok hm p).2 complete
      cases ha : appended.any (revalidate m lim p) <;>
        simp [validatedSealWith, hp, hf, ha, ok, Except.map]

/-- Original order of `verified_execution_output`. -/
def verifiedOriginal (c : Call m lim) (p : P) : Except SealError (Seal m lim × (Nat × Nat)) := do
  let s ← validatedSealWith c p none
  let x ← c.measure p
  c.verifyMeasured s p x
  pure (s, x)

/-- `seal_bound_execution_output`. -/
def sealBoundOutput (c : Call m lim) (p : P) : Option (Except SealError (Seal m lim × (Nat × Nat))) :=
  if c.metered then none
  else match c.measure p with
    | .error _ => none
    | .ok x => (boundSeal c p x).map fun s => (fun _ => (s, x)) <$> c.verifyMeasured s p x

/-- `verified_execution_output`. -/
def verified (c : Call m lim) (p : P) : Except SealError (Seal m lim × (Nat × Nat)) :=
  (sealBoundOutput c p).getD (verifiedOriginal c p)

theorem verified_exact (c : Call m lim) (p : P) (binds : Binds c p) :
    verified c p = verifiedOriginal c p := by
  unfold verified sealBoundOutput
  cases hm : c.metered with
  | true => rfl
  | false =>
    cases hx : c.measure p with
    | error e => rfl
    | ok x =>
      cases hs : boundSeal c p x with
      | none => simp [hs]
      | some s =>
        have v := boundSeal_validated (fun _ => c.measure_sound hm p x hx) binds hs none
        simp [verifiedOriginal, v, hx, hs]

/-- The attachment-time check in `execute_and_seal_ordinary_outputs_with_amx`, given the
attachment `x` that `attach_execution_outputs` measured on `p` and returned. -/
def sealAfterAttach (c : Call m lim) (p : P) (x : Nat × Nat) : Except SealError Unit := do
  let s ← match boundSeal c p x with
    | some s => pure s
    | none => validatedSealWith c p none
  c.verifyMeasured s p x

def sealAfterAttachOriginal (c : Call m lim) (p : P) (x : Nat × Nat) : Except SealError Unit := do
  let s ← validatedSealWith c p none
  c.verifyMeasured s p x

theorem sealAfterAttach_exact (c : Call m lim) (p : P) (x : Nat × Nat)
    (measured : c.metered = false → m.Measures c.cap p x) (binds : Binds c p) :
    sealAfterAttach c p x = sealAfterAttachOriginal c p x := by
  unfold sealAfterAttach sealAfterAttachOriginal
  cases hs : boundSeal c p x with
  | none => rfl
  | some s => simp [boundSeal_validated measured binds hs none]

/-- After `sealAfterAttach` succeeds, State only returns a bound, certificate-free
measurement for the original validation owner. -/
def retainWire (c : Call m lim) (p : P) (x : Nat × Nat) (certified : Bool) : Option (Nat × Nat) :=
  if (boundSeal c p x).isSome && !certified then some x else none

/-- The complete test for original evidence on an untouched installation.
The verifier's later measurement cannot replace a missing retained value. -/
theorem original_from_install (c : Call m lim) (p : P) (x : Nat × Nat)
    (certified : Bool) (f : Frame) (accepted : Bool) (cap : Nat) (metered : Bool)
    (value : Nat × Nat) :
    (checkedInstall f accepted (retainWire c p x certified)).any
      (fun a => a.original cap metered value) = true ↔
      f.proposalCommitmentsOk = true ∧ accepted = true ∧ (boundSeal c p x).isSome = true ∧
      certified = false ∧ x = value ∧ value.1 ≤ cap ∧ metered = false := by
  unfold checkedInstall
  split
  · rename_i ok
    cases accepted <;> simp [Attachment.original_iff, retainWire, and_assoc, ok]
  · simp_all

/-- On the unchanged graph, the retained measurement satisfies `Call.measure_sound`
even if the archive cap has changed since execution. The seal, World and witness
checks are still performed by `verified` and `verifyWitness`. -/
theorem fromValid_measures (c : Call m lim) (p : P) (x y : Nat × Nat)
    (certified metered : Bool) (cap : Nat)
    (measured : c.metered = false → m.Measures c.cap p x)
    (hit : fromValid cap metered (retainWire c p x certified) = some y) :
    certified = false ∧ metered = false ∧ m.Measures cap p y := by
  cases hc : certified with
  | true => simp [fromValid, retainWire, hc] at hit
  | false =>
    cases hm : c.metered with
    | true => simp [fromValid, retainWire, hc, boundSeal, hm] at hit
    | false =>
      cases hb : boundSeal c p x with
      | none => simp [fromValid, retainWire, hc, hb] at hit
      | some s =>
        by_cases eligible : x.1 ≤ cap ∧ metered = false
        · have same : x = y := by simpa [fromValid, retainWire, hc, hb, eligible] using hit
          subst y
          obtain ⟨hx, enc, parents, _⟩ := measured hm
          refine ⟨rfl, eligible.2, hx, enc, parents, ?_⟩
          have len : (m.wire p).length = x.1 := by rw [hx]; rfl
          simp only [Model.payloadLen, len]
          exact Nat.le_trans (Nat.sub_le _ _) eligible.1
        · simp [fromValid, retainWire, hc, hb, eligible] at hit

/-- Original order of `verify_publication_witness_with`. -/
def verifyWitnessOriginal (c : Call m lim) (p : P) (appended : Option Nat) (w : Nat) :
    Except SealError (Nat × Nat) := do
  let s ← validatedSealWith c p appended
  let x ← c.measure p
  c.verifyMeasured s p x
  if s.witness != some w then throw .witness
  pure x

/-- `verify_publication_witness_with`. `same` is the pointer comparison of the measured
attachment with the graph under verification (`seal_bound_measurement`). -/
def verifyWitness (c : Call m lim) (p : P) (appended : Option Nat) (same : Bool) (w : Nat) :
    Except SealError (Nat × Nat) :=
  if c.metered then verifyWitnessOriginal c p appended w
  else do
    let measured := c.measure p
    let s ← match measured with
      | .ok x => match (if same then boundSeal c p x else none) with
        | some s => pure s
        | none => validatedSealWith c p appended
      | .error _ => validatedSealWith c p appended
    let x ← measured
    c.verifyMeasured s p x
    if s.witness != some w then throw .witness
    pure x

theorem verifyWitness_exact (c : Call m lim) (p : P) (appended : Option Nat) (same : Bool)
    (w : Nat) (binds : Binds c p) :
    verifyWitness c p appended same w = verifyWitnessOriginal c p appended w := by
  unfold verifyWitness
  cases hm : c.metered with
  | true => rfl
  | false =>
    simp only [Bool.false_eq_true, if_false]
    unfold verifyWitnessOriginal
    cases hx : c.measure p with
    | error e => simp only
    | ok x =>
      simp only
      cases same with
      | false => simp only [Bool.false_eq_true, if_false]
      | true =>
        cases hs : boundSeal c p x with
        | none => simp only [if_true]
        | some s =>
          have v := boundSeal_validated (fun _ => c.measure_sound hm p x hx) binds hs appended
          simp [v]

/-- An admitted append receipt changes no verdict of `validated_output_seal_with`. -/
theorem validatedSealWith_receipt (c : Call m lim) (p : P) (x : Nat × Nat)
    (unmetered : c.metered = false) (receipt : m.Receipt c.cap p x) :
    validatedSealWith c p (some x.1) = validatedSealWith c p none := by
  unfold validatedSealWith
  cases c.plan with
  | none => rfl
  | some s =>
    cases c.frozen with
    | false => rfl
    | true =>
      cases hr : revalidate m lim p x.1 with
      | false => simp [hr]
      | true =>
        have ok := (c.validate_ok unmetered p).2 (revalidate_complete receipt hr)
        simp [hr, ok]

/-- The pre-effort witness check: complete validation, then measurement. -/
theorem verifyWitness_original (c : Call m lim) (p : P) (appended : Option Nat) (same : Bool)
    (w : Nat) (binds : Binds c p)
    (receipt : ∀ n, appended = some n →
      c.metered = false ∧ ∃ x : Nat × Nat, x.1 = n ∧ m.Receipt c.cap p x) :
    verifyWitness c p appended same w = verifyWitnessOriginal c p none w := by
  rw [verifyWitness_exact c p appended same w binds]
  cases appended with
  | none => rfl
  | some n =>
    obtain ⟨unmetered, x, hn, r⟩ := receipt n rfl
    subst hn
    unfold verifyWitnessOriginal
    rw [validatedSealWith_receipt c p x unmetered r]

/-- A successful `verified_execution_output` establishes the complete verdict. -/
theorem verified_complete (c : Call m lim) (p : P) (r : Seal m lim × (Nat × Nat))
    (unmetered : c.metered = false) (binds : Binds c p) (ok : verified c p = .ok r) :
    m.complete lim c.cap p = true := by
  rw [verified_exact c p binds] at ok
  unfold verifiedOriginal validatedSealWith at ok
  cases hp : c.plan with
  | none => simp [hp] at ok
  | some s =>
    cases hf : c.frozen with
    | false => simp [hp, hf] at ok
    | true =>
      cases hv : c.validate p with
      | error e => simp [hp, hf, hv] at ok
      | ok u => exact (c.validate_ok unmetered p).1 hv

/-- A successful unmetered witness check, by either route, establishes the complete
verdict and so every cached output node (`PreparedIdentity.nodes`). -/
theorem verifyWitness_complete (c : Call m lim) (p : P) (appended : Option Nat) (same : Bool)
    (w : Nat) (x : Nat × Nat) (unmetered : c.metered = false) (binds : Binds c p)
    (receipt : ∀ n, appended = some n → ∃ y : Nat × Nat, y.1 = n ∧ m.Receipt c.cap p y)
    (ok : verifyWitness c p appended same w = .ok x) : m.complete lim c.cap p = true := by
  rw [verifyWitness_original c p appended same w binds
    (fun n h => ⟨unmetered, receipt n h⟩)] at ok
  unfold verifyWitnessOriginal validatedSealWith at ok
  cases hp : c.plan with
  | none => simp [hp] at ok
  | some s =>
    cases hf : c.frozen with
    | false => simp [hp, hf] at ok
    | true =>
      cases hv : c.validate p with
      | error e => simp [hp, hf, hv] at ok
      | ok u => exact (c.validate_ok unmetered p).1 hv

/-- The cached output nodes that `PreparedIdentity.nodes` records, after a successful
unmetered witness check by either route. -/
theorem verifyWitness_nodes (c : Call m lim) (p : P) (appended : Option Nat) (same : Bool)
    (w : Nat) (x : Nat × Nat) (unmetered : c.metered = false) (binds : Binds c p)
    (receipt : ∀ n, appended = some n → ∃ y : Nat × Nat, y.1 = n ∧ m.Receipt c.cap p y)
    (ok : verifyWitness c p appended same w = .ok x) : m.nodesOk p = true := by
  have h := verifyWitness_complete c p appended same w x unmetered binds receipt ok
  simp only [Model.complete, Bool.and_eq_true] at h
  exact h.1.1.2

end SealBound

/-- Token-checked complete methods from the global Kura publication path. -/
def rustRules : List (String × String) := [
  ("kuraWrite", writeRust),
  ("kuraIndexWitness", r#"pub(crate) fn covers(&self, indexed: &SignedBlock) -> bool {
        use iroha_data_model::block::execution_output::ExecutionOutputV1;

        std::ptr::eq(self.block.as_ref(), indexed)
            && self.prepared.for_block(self.block).is_some()
            && norito::core::unmetered_encode_root()
            && norito::core::effective_decode_flags().is_none()
            && indexed.execution_outputs().iter().all(|output| {
                matches!(output, ExecutionOutputV1::Network(row)
                    if matches!(&*row.result, Ok(steps) if steps.is_empty())
                        && row.result.batch_transfer_outcomes().is_empty()
                        && row.result.contract_events().is_empty()
                        && row.completions.is_empty())
            })
    }"#),
  ("kuraIndexStructure", r#"pub(crate) fn covers_structure(&self, indexed: &SignedBlock) -> bool {
        std::ptr::eq(self.block.as_ref(), indexed)
            && self.prepared.for_block(self.block).is_some()
            && self.compared(indexed)
    }"#),
  ("kuraIndexValidationScope", r#"pub fn validation_scope() -> impl Fn() -> bool {
        let scope = (core::unmetered_encode_root() && core::effective_decode_flags().is_none())
            .then(|| (parent::Registry::capture(), core::max_archive_len()));
        move || {
            scope.as_ref().is_some_and(|(registry, limit)| {
                core::unmetered_encode_root()
                    && core::effective_decode_flags().is_none()
                    && core::max_archive_len() == *limit
                    && registry.current()
            })
        }
    }"#),
  ("kuraIndexValidation", r#"fn index_outputs_valid(block: &SignedBlock, witness: Option<PreparedIndexWitness<'_>>) -> bool {
        if witness
            .as_ref()
            .is_some_and(|witness| witness.covers_structure(block))
        {
            #[cfg(test)]
            INDEX_STRUCTURE_REUSES.set(INDEX_STRUCTURE_REUSES.get() + 1);
            true
        } else if witness.is_some_and(|witness| witness.covers(block)) {
            #[cfg(test)]
            INDEX_TREE_REUSES.set(INDEX_TREE_REUSES.get() + 1);
            block.validate_execution_result_structure().is_ok()
        } else {
            block.validate_output_merkle_cache().is_ok()
        }
    }"#),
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
  ("kuraMatchesPayload", r#"pub(super) fn matches_payload<'a>(
    block: &'a SignedBlock,
    payload: &'a [u8],
) -> io::Result<Option<ComparedProposal<'a>>> {
    #[cfg(test)]
    crate::kura::tests::APPEND_PROPOSAL_COMPARISONS
        .set(crate::kura::tests::APPEND_PROPOSAL_COMPARISONS.get() + 1);
    ComparedProposal::compare(block, payload).map_err(codec)
}"#),
  ("kuraOriginalProposal", "pub fn matches_original_proposal_wire(&self, wire: &[u8]) -> Result<bool, NoritoFrameError> {
        let proposal = proposal::Proposal::new(self)?;
        Self::matches_proposal_wire(&proposal, wire, || proposal.checked_payload_len())
    }"),
  ("kuraCompareProposal", "fn matches_proposal_wire(
        proposal: &impl norito::NoritoSerialize,
        wire: &[u8],
        preflight: impl FnOnce() -> Result<usize, NoritoFrameError>,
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
        let compare_exact = version_matches
            && !norito::core::decode_limits_active()
            && !norito::core::encode_work_accounting_active();
        let exact = compare_exact.then(|| norito::verify_exact_canonical_frame(proposal, expected));
        if let Some(Ok(())) = exact {
            // Every field, the header, padding, checksum and end of frame matched. The
            // verified header therefore gives the actual payload size, even for a padded type.
            let len = norito::core::Header::read(expected)?.length;
            enforce_payload_len_limit(
                usize::try_from(len).map_err(|_| NoritoFrameError::LengthMismatch)?,
            )?;
            return Ok(true);
        }
        // An early mismatch cannot vouch for later fields or the size. Preserve the
        // original counting error and its priority; metered callers perform every pass.
        preflight()?;
        if let Some(Err(error)) = exact
            && !matches!(error, NoritoFrameError::NonCanonicalEncoding)
        {
            return Err(error);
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
            .validate_leaves(result.outputs.iter().map(output_leaf_hash))
    }"),
  ("kuraWitnessedFrame", r#"pub(super) fn verify(
        phase: &mut PublicationPhase,
        overlay: &StateBlock<'_>,
        witness: &CapturedExecWitness,
    ) -> Result<(Self, ChargedBuffer<u8>), String> {
        let PublicationPhase::Executed { valid, .. } = phase else {
            unreachable!("original executed phase")
        };
        // Certificate allocation can retry later in a different codec scope.
        // A remeasurement here must never acquire the old result on retry.
        let measured = valid.measured_execution_wire().is_some();
        let identity = overlay.verify_valid_execution_witness(valid, witness);
        if !measured || identity.is_err() {
            drop(valid.take_sealed_result());
        }
        let identity = identity?;
        let PublicationPhase::Executed { valid, preimage } =
            std::mem::replace(phase, PublicationPhase::Consuming)
        else {
            unreachable!("same exclusively borrowed execution")
        };
        Ok((Self { valid, identity }, preimage))
    }"#),
  ("kuraCertifyFrame", r#"pub(super) fn certify(
        mut self,
        certificate: CommitCertificate,
        shell: ReservedSharedSignedBlock,
        events: &mut Vec<EventBox>,
    ) -> (CommittedBlock, PreparedWireIdentity) {
        // A remeasurement can bind the certificate-free bytes to the State
        // seal without retaining the original validated input graph. Only
        // ValidBlock's mutation-invalidated attachment proves that stronger fact.
        let original_inputs = self
            .valid
            .measured_execution_wire()
            .is_some_and(|(_, identity)| identity == self.identity);
        // No candidate block or detached identity can enter here. Move the
        // attachment out of this very ValidBlock, then freeze that graph.
        let result = self.valid.take_sealed_result().filter(|_| original_inputs);
        let committed = self
            .valid
            .with_commit_certificate(certificate)
            .commit_unchecked(shell)
            .unpack(|event| events.push(event.into()));
        let prepared = PreparedWireIdentity {
            block: committed.shared().clone(),
            identity: self.identity,
            original_inputs,
            result,
        };
        (committed, prepared)
    }"#),
  ("kuraAppendEvidence", r#"pub(in crate::sumeragi) fn for_append(
        &self,
        block: &SharedSignedBlock,
    ) -> Option<((u64, Hash), bool)> {
        self.for_block(block)
            .map(|identity| (identity, self.original_inputs))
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
        // Prepare can repeat after durable append. Carry the store's existing
        // measurement across that retry only for the same certified allocation
        // and an agreeing, witness-checked prepare. A prepare never creates an
        // append receipt, even if another allocation has identical wire bytes.
        let measured = prepared
            .as_ref()
            .and_then(|wire| wire.for_block(&block.executed));
        let mut slot = self.slot.lock();
        let appended = slot.as_ref().and_then(|old| {
            old.appended.filter(|identity| {
                Some(*identity) == measured
                    && old.staged.block_hash == block.block_hash
                    && SharedSignedBlock::ptr_eq(&old.staged.executed, &block.executed)
            })
        });
        let retired = slot.replace(StagingSlot {
            staged: block,
            prepared,
            appended,
        });
        drop(slot);
        drop(retired);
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
        self.validated_output_seal_with(block, None)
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
        self.validate_result_rows_and_policy()
    }"#),
  ("kuraValidateAfterInputs", r#"pub fn validate_execution_result_after_checked_inputs(&self) -> Result<(), String> {
        if !norito::core::unmetered_encode_root()
            || norito::core::effective_decode_flags().is_some()
            || norito::core::prepaid_validation_active()
            || self.lane_merge().is_some()
            || !self
                .external_entrypoints_slice()
                .iter()
                .all(|entry| matches!(entry, TransactionEntrypoint::External(_)))
        {
            return self.validate_execution_result_structure();
        }
        self.validate_auxiliary_commitments()?;
        self.validate_result_rows_and_policy()
    }"#),
  ("kuraRowsAndPolicy", r#"fn validate_result_rows_and_policy(&self) -> Result<(), String> {
        let result = self
            .result
            .as_ref()
            .ok_or("block has no execution outputs")?;
        self.validate_attached_result_structure(result)
    }"#),
  ("kuraAttachedStructure", r#"pub(super) fn validate_attached_result_structure(
        &self,
        result: &BlockResult,
    ) -> Result<(), String> {
        result
            .axt_policy_snapshot
            .validate()
            .map_err(|error| error.to_string())?;
        self.validate_output_rows(&result.outputs, &result.fastpq_transcripts)
    }"#),
  ("kuraValidateRows", r#"pub(super) fn validate_output_rows(
        &self,
        outputs: &[ExecutionOutputV1],
        transcripts: &BTreeMap<Hash, Vec<TransferTranscript>>,
    ) -> Result<(), String> {
        validate_execution_outputs_v1(outputs, self.hash(), self.header().height().get(), self)?;
        if transcripts
            .iter()
            .any(|(owner, rows)| rows.is_empty() || rows.iter().any(|row| row.batch_hash != *owner))
        {
            return Err("FASTPQ vector is empty or differs from its actual call key".into());
        }
        // Extra protocol/nested keys remain structural, not authenticated, here.
        // Core's actual source inventory and exact global executed wire authenticate them.
        Ok(())
    }"#),
  ("kuraValidateProposalCommitments", r#"pub fn validate_proposal_commitments(&self) -> Result<(), String> {
        self.validate_proposal_commitments_with(self.into())
    }"#),
  ("kuraValidateProposalWith", r#"pub fn validate_proposal_commitments_with(
        &self,
        inputs: ProposalCommitments<'_>,
    ) -> Result<(), String> {
        let complete = inputs
            .1
            .filter(|c| c.context.get().is_some() && c.root.get().is_some());
        let inputs = ProposalCommitments(self, complete.filter(|_| std::ptr::eq(self, inputs.0)));
        let header = self.header();
        if header.merkle_root() != inputs.input_root()
            || header.execution_context_hash() != inputs.context_hash()
        {
            return Err("proposal header commitments differ from their actual payload".into());
        }
        self.validate_auxiliary_commitments()
    }"#),
  ("kuraInputsUnbound", r#"fn from(block: &'a SignedBlock) -> Self {
        Self(block, None)
    }"#),
  ("kuraInputsReusable", r#"pub fn reusable(self) -> bool {
        self.1.is_some()
            && norito::core::unmetered_encode_root()
            && norito::core::effective_decode_flags().is_none()
            && !norito::core::prepaid_validation_active()
            && norito::core::default_encode_flags() == norito::core::header_flags::COMPACT_LEN
    }"#),
  ("kuraInputsContext", r#"pub fn context_hash(self) -> Option<HashOf<super::BlockExecutionContextBundle>> {
        let bundle = self.0.execution_context()?;
        let local = std::cell::OnceCell::new();
        let active = self.1.filter(|_| self.reusable());
        let cell = active.map_or(&local, |c| &c.context);
        #[cfg(any(test, feature = "identity-probe"))]
        note_commitment(usize::from(cell.get().is_some()));
        Some(*cell.get_or_init(|| HashOf::new(bundle)))
    }"#),
  ("kuraInputsRoot", r#"pub fn input_root(self) -> Option<HashOf<MerkleTree<TransactionEntrypoint>>> {
        let local = std::cell::OnceCell::new();
        let active = self.1.filter(|_| self.reusable());
        let cell = active.map_or(&local, |c| &c.root);
        #[cfg(any(test, feature = "identity-probe"))]
        note_commitment(2 + usize::from(cell.get().is_some()));
        *cell.get_or_init(|| {
            #[cfg(any(test, feature = "identity-probe"))]
            INPUT_TRAVERSALS.set(INPUT_TRAVERSALS.get() + 1);
            let entries = self.0.network_entrypoints();
            MerkleTree::root_from_typed_leaves(entries.map(TransactionEntrypoint::hash))
        })
    }"#),
  ("kuraAuxiliaryCommitments", r#"fn validate_auxiliary_commitments(&self) -> Result<(), String> {
        let header = self.header();
        if header.da_proof_policies_hash() != self.da_proof_policies().map(HashOf::new)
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
    validate_with(block, root_scope, || None).map(|validated| validated.identity)
}"#),
  ("kuraValidateAppend", r#"pub(super) fn validate_for_append(
    block: &iroha_data_model::block::SharedSignedBlock,
    root_scope: iroha_data_model::block::consensus::SumeragiRootScope,
    prepared: Option<&super::PreparedWireIdentity>,
) -> Result<AppendValidation, Attempt<io::Error>> {
    validate_with(block, root_scope, || {
        prepared.and_then(|owner| owner.for_append(block))
    })
}"#),
  ("kuraValidateIdentity", r#"fn validate_with(
    block: &SignedBlock,
    root_scope: iroha_data_model::block::consensus::SumeragiRootScope,
    prepared_identity: impl Fn() -> Option<((u64, Hash), bool)>,
) -> Result<AppendValidation, Attempt<io::Error>> {
    let invalid = |message: &'static str| io::Error::new(io::ErrorKind::InvalidData, message);
    let certificate = block
        .commit_certificate()
        .ok_or_else(|| invalid("executed block has no result certificate"))?;
    if !block.has_results() {
        return Err(invalid("certified block has no execution results").into());
    }
    let structure_source = prepared_identity();
    let checked_inputs = if let Some((_, original_inputs)) = structure_source {
        // Only the still-attached original had its input root and routing
        // hash checked by OutputProposal::install on this exact graph.
        // Always recheck the other commitments, every row, fee and policy.
        let structure = if original_inputs {
            block.validate_execution_result_after_checked_inputs()
        } else {
            block.validate_execution_result_structure()
        };
        structure.map_err(|reason| {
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
    let wire_source = prepared_identity();
    let (len, hash) = match wire_source {
        Some((identity, _)) => identity,
        None => block
            .executed_block_wire_identity()
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?,
    };
    let input_commitment = || {
        if let Some(read) = checked_inputs {
            return read();
        }
        // The original seal or the structural check recomputed this exact header root.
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
    let identity = (len, hash);
    Ok(AppendValidation {
        identity,
        original: structure_source == Some((identity, true)) && wire_source == structure_source,
    })
}"#)
]

end Sumeragi.KuraAppend
