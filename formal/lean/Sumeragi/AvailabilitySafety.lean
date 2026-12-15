import Std

/-!
# Signed RS16 payload acquisition (§12.8)

One receiver has an independently selected height configuration and an original allocation
pool. Successful transitions are projections of admitted worker actions in that pool.
Failed checks, duplicate input, resource refusal and retries add no accepted row. Indices
are stripe/row pairs. The signed statement uses their stripe-major flat index.

Cryptographic functions, checked compact geometry, and reconstruction of a candidate
codeword are interfaces. The model checks the candidate against actual slots, length,
terminal padding, payload hash, and the *entire* original ordered row table. Collision
resistance enters agreement explicitly as a binding hypothesis on the compared values.
-/

namespace Sumeragi.Availability

abbrev Bytes := List UInt8
abbrev Slots := Nat → Nat → Option Bytes

def emptySlots : Slots := fun _ _ => none

def putRow (slots : Slots) (s i : Nat) (bytes : Bytes) : Slots :=
  fun t j => if s = t ∧ i = j then some bytes else slots t j

/-- The threshold counts distinct occupied in-range coordinates separately in each stripe. -/
def Ready (stripes width k : Nat) (slots : Slots) : Prop :=
  ∀ s, s < stripes → ∃ indices : List Nat, indices.Nodup ∧ k ≤ indices.length ∧
    ∀ i ∈ indices, i < width ∧ (slots s i).isSome = true

structure Shape where
  stripes : Nat
  width : Nat
  k : Nat
  maximumRow : Nat
  terminalRow : Nat
  deriving DecidableEq

def Shape.rowLen (g : Shape) (s : Nat) := if s + 1 = g.stripes then g.terminalRow else g.maximumRow

/-- Uninterpreted identities stand for the complete original values. Epoch includes its
context hash. The remainder binds header fields irrelevant to local reconstruction. -/
structure Header where
  instanceId : Nat
  epoch : Nat
  height : Nat
  originView : Nat
  proposer : Nat
  payloadLen : Nat
  payloadHash : Nat
  availabilityDigest : Nat
  remainder : Nat
  skippedLeaderCount : Nat := 0
  deriving DecidableEq

structure Source where
  instanceId : Nat
  height : Nat
  blockHash : Nat
  epoch : Nat
  containsHeight : Nat → Bool
  committee : List Nat
  layout : Nat
  maxBlockBytes : Nat
  /-- Identity of the other fields in the independently supplied HeightConfig. -/
  configRemainder : Nat

/-- Byte framing and parser are abstracted to their count, ordered hashes, signature
slots and exact inner length. A signature at a different index signs a different statement. -/
structure Frame where
  count : Nat
  innerLen : Nat
  hashes : List Nat
  manifestSig : Nat
  rowSigs : List Nat

structure Context where
  instanceId : Nat
  epoch : Nat
  height : Nat
  originView : Nat
  blockHash : Nat
  availabilityDigest : Nat
  deriving DecidableEq

inductive Statement where
  | manifest (context : Context)
  | row (context : Context) (index length digest : Nat)
  deriving DecidableEq

structure Chunk where
  «instance» : Nat
  height : Nat
  blockHash : Nat
  stripe : Nat
  index : Nat
  bytes : Bytes
  deriving DecidableEq

abbrev WordRows := Nat → Nat → Bytes

/-- The author key selects one width for the entire frame. The bytes of the
untrusted frame never select a suite. -/
inductive SignatureSuite where
  | blsNormal
  | mlDsa65
  deriving DecidableEq

def SignatureSuite.width : SignatureSuite → Nat
  | .blsNormal => 96
  | .mlDsa65 => 3309

def SignatureSuite.frameLen (suite : SignatureSuite) (count : Nat) : Nat :=
  4 + suite.width + count * (32 + suite.width)

theorem frameLenDisjoint (count : Nat) :
    SignatureSuite.blsNormal.frameLen count < SignatureSuite.mlDsa65.frameLen count := by
  simp only [SignatureSuite.frameLen, SignatureSuite.width]
  omega

structure Primitives where
  suite : Nat → SignatureSuite
  headerHash : Header → Nat
  contentHash : List Nat → Nat
  rowHash : Bytes → Nat
  payloadHash : Bytes → Nat
  verify : Nat → Statement → Nat → Prop
  /-- Validated epoch layout and payload length determine the compact stripe geometry. -/
  shape : Nat → Nat → Option Shape
  /-- Field arithmetic can fail or produce a candidate. No correctness property of this
  function is required to prove integrity against the header and its signed commitments. -/
  decode : Shape → Slots → Option WordRows

def context (p : Primitives) (h : Header) : Context :=
  ⟨h.instanceId, h.epoch, h.height, h.originView, p.headerHash h, h.availabilityDigest⟩

/-- Signature authentication for the original author at the signed proposer position. -/
def SignedTable (p : Primitives) (src : Source) (f : Frame) (h : Header) (g : Shape) : Prop :=
  ∃ key, src.committee[h.proposer]? = some key ∧
    p.verify key (.manifest (context p h)) f.manifestSig ∧
    ∀ s < g.stripes, ∀ i < g.width, ∃ hash sig,
      f.hashes[s * g.width + i]? = some hash ∧ f.rowSigs[s * g.width + i]? = some sig ∧
      p.verify key (.row (context p h) (s * g.width + i) (g.rowLen s) hash) sig

/-- Successful prepare under the independent expectation. Token fields model the equality
checks on canonical byte strings after decoding. Layout caps and checked arithmetic are
inside the geometry interface, whose positivity facts are retained here. -/
structure Verified (p : Primitives) (src : Source) (f : Frame) (h : Header) (g : Shape) : Prop where
  instanceEq : h.instanceId = src.instanceId
  heightEq : h.height = src.height
  epochEq : h.epoch = src.epoch
  inEpoch : src.containsHeight h.height = true
  hashEq : p.headerHash h = src.blockHash
  skippedBound : h.skippedLeaderCount ≤ src.committee.length
  payloadNonempty : 0 < h.payloadLen
  fits : h.payloadLen ≤ src.maxBlockBytes
  geometry : p.shape src.layout h.payloadLen = some g
  nonempty : 0 < g.stripes ∧ 0 < g.k ∧ g.k ≤ g.width
  countEq : f.count = g.stripes * g.width
  exactLength : ∃ key, src.committee[h.proposer]? = some key ∧
    f.innerLen = (p.suite key).frameLen f.count
  hashCount : f.hashes.length = f.count
  sigCount : f.rowSigs.length = f.count
  contentEq : p.contentHash f.hashes = h.availabilityDigest
  signedTable : SignedTable p src f h g

def RowMatches (p : Primitives) (f : Frame) (g : Shape) (s i : Nat) (bytes : Bytes) : Prop :=
  bytes.length = g.rowLen s ∧ f.hashes[s * g.width + i]? = some (p.rowHash bytes)

structure Admits (p : Primitives) (src : Source) (f : Frame) (g : Shape) (c : Chunk) : Prop where
  instanceEq : c.instance = src.instanceId
  heightEq : c.height = src.height
  hashEq : c.blockHash = src.blockHash
  stripeBound : c.stripe < g.stripes
  indexBound : c.index < g.width
  matchesRow : RowMatches p f g c.stripe c.index c.bytes

/-- History contains only successful distinct row admissions, newest first. Rejections,
duplicate chunks and retries stutter. Metadata verification always starts with empty slots. -/
inductive Acquired (p : Primitives) (src : Source) (f : Frame) (h : Header) (g : Shape) :
    List Chunk → Slots → Prop where
  | start (verified : Verified p src f h g) : Acquired p src f h g [] emptySlots
  | push {hist slots c} (prev : Acquired p src f h g hist slots) (valid : Admits p src f g c)
      (fresh : slots c.stripe c.index = none) :
      Acquired p src f h g (c :: hist) (putRow slots c.stripe c.index c.bytes)

theorem Acquired.manifest {p src f h g hist slots} (run : Acquired p src f h g hist slots) :
    Verified p src f h g := by
  induction run with
  | start verified => exact verified
  | push _ _ _ ih => exact ih

/-- Each occupied slot has an exact actual received chunk from this acquisition. -/
theorem Acquired.provenance {p src f h g hist slots} (run : Acquired p src f h g hist slots)
    {s i bytes} (present : slots s i = some bytes) :
    ∃ c ∈ hist, c.stripe = s ∧ c.index = i ∧ c.bytes = bytes ∧ Admits p src f g c := by
  induction run with
  | start _ => simp [emptySlots] at present
  | @push hist slots c _ valid _ ih =>
    unfold putRow at present
    split at present
    · rename_i eq
      exact ⟨c, .head _, eq.1, eq.2, Option.some.inj present, valid⟩
    · obtain ⟨old, member, facts⟩ := ih present
      exact ⟨old, .tail _ member, facts⟩

/-- Previously admitted rows remain in their original slot. In particular a replay cannot
replace an earlier backing with different bytes. -/
theorem Acquired.retained {p src f h g hist slots} (run : Acquired p src f h g hist slots)
    {old : Chunk} (accepted : old ∈ hist) : slots old.stripe old.index = some old.bytes := by
  induction run with
  | start _ => simp at accepted
  | @push hist slots c prev valid fresh ih =>
    rcases List.mem_cons.mp accepted with rfl | earlier
    · simp [putRow]
    · have present := ih earlier
      have different : ¬(c.stripe = old.stripe ∧ c.index = old.index) := by
        rintro ⟨s, i⟩
        simp_all
      simpa [putRow, different] using present

/-- The successful history itself has no duplicate coordinate, regardless of arrival order. -/
theorem Acquired.distinct {p src f h g hist slots} (run : Acquired p src f h g hist slots) :
    (hist.map fun c => (c.stripe, c.index)).Nodup := by
  induction run with
  | start => simp
  | @push hist slots c prev valid fresh ih =>
    simp only [List.map_cons, List.nodup_cons]
    refine ⟨?_, ih⟩
    intro mem
    obtain ⟨other, held, eq⟩ := List.mem_map.mp mem
    have stripeEq := congrArg Prod.fst eq
    have indexEq := congrArg Prod.snd eq
    have present := prev.retained held
    change other.stripe = c.stripe at stripeEq
    change other.index = c.index at indexEq
    simp [stripeEq, indexEq, fresh] at present

/-- Every counted row is authenticated by the authority in the independent configuration.
The signature is bound to this exact original header, flat coordinate, length and row digest. -/
theorem Acquired.authenticatedRow {p src f h g hist slots} (run : Acquired p src f h g hist slots)
    {s i bytes} (present : slots s i = some bytes) :
    ∃ key sig, src.committee[h.proposer]? = some key ∧
      p.verify key (.manifest (context p h)) f.manifestSig ∧
      f.rowSigs[s * g.width + i]? = some sig ∧
      p.verify key (.row (context p h) (s * g.width + i) bytes.length (p.rowHash bytes)) sig := by
  obtain ⟨c, _, rfl, rfl, rfl, valid⟩ := run.provenance present
  obtain ⟨key, author, manifestSig, rows⟩ := run.manifest.signedTable
  obtain ⟨hash, sig, hashAt, sigAt, signed⟩ := rows _ valid.stripeBound _ valid.indexBound
  obtain ⟨lengthEq, digest⟩ := valid.matchesRow
  have hashEq := Option.some.inj (hashAt.symm.trans digest)
  exact ⟨key, sig, author, manifestSig, sigAt, by simpa only [lengthEq, ← hashEq] using signed⟩

/-- The codec copies the systematic rows in stripe order, with padding only in the final suffix. -/
def dataBytes (g : Shape) (rows : WordRows) : Bytes :=
  (List.range g.stripes).flatMap fun s => (List.range g.k).flatMap fun i => rows s i

/-- Conditions on actual decoder output, including every missing or parity row's signed
commitment. The complete data and padding are extracted from the same candidate codeword. -/
def ValidOutput (p : Primitives) (f : Frame) (h : Header) (g : Shape)
    (slots : Slots) (body : Bytes) : Prop :=
  ∃ rows, p.decode g slots = some rows ∧
    (∀ s < g.stripes, ∀ i < g.width,
      RowMatches p f g s i (rows s i) ∧ ∀ received, slots s i = some received → received = rows s i) ∧
    body = (dataBytes g rows).take h.payloadLen ∧
    (∀ byte ∈ (dataBytes g rows).drop h.payloadLen, byte = 0) ∧
    body.length = h.payloadLen ∧ p.payloadHash body = h.payloadHash

/-- A successful acquisition-to-AvailableBody transition under the fixed original pool.
This receiver event precedes the separate durable StoreBody barrier. -/
structure Delivered (p : Primitives) (src : Source) (f : Frame) (h : Header) (g : Shape)
    (slots : Slots) (body : Bytes) : Prop where
  acquired : ∃ hist, Acquired p src f h g hist slots
  ready : Ready g.stripes g.width g.k slots
  verified : ValidOutput p f h g slots body

theorem Delivered.manifest {p src f h g slots body} (d : Delivered p src f h g slots body) :
    Verified p src f h g :=
  let ⟨_, a⟩ := d.acquired; a.manifest

theorem Delivered.payload {p src f h g slots body} (d : Delivered p src f h g slots body) :
    body.length = h.payloadLen ∧ p.payloadHash body = h.payloadHash := by
  obtain ⟨_, _, _, _, _, len, hash⟩ := d.verified
  exact ⟨len, hash⟩

/-- Empty body delivery is incompatible with a verified compact geometry. -/
theorem Delivered.nonempty {p src f h g slots body} (d : Delivered p src f h g slots body) :
    0 < body.length := d.payload.1 ▸ d.manifest.payloadNonempty

/-- Even a row which never arrived must have a matching commitment in the regenerated
codeword. Inconsistent signed parity is therefore sufficient to disqualify that output. -/
theorem Delivered.regeneratedRow {p src f h g slots body rows}
    (d : Delivered p src f h g slots body) (decoded : p.decode g slots = some rows)
    {s i} (stripe : s < g.stripes) (column : i < g.width) :
    RowMatches p f g s i (rows s i) := by
  obtain ⟨candidate, output, allRows, _⟩ := d.verified
  cases Option.some.inj (output.symm.trans decoded)
  exact (allRows _ stripe _ column).1

/-- The extracted body's unused systematic tail must be all zero even if a bad author
signed every noncanonical row. -/
theorem Delivered.zeroPadding {p src f h g slots body rows}
    (d : Delivered p src f h g slots body) (decoded : p.decode g slots = some rows) :
    ∀ byte ∈ (dataBytes g rows).drop h.payloadLen, byte = 0 := by
  obtain ⟨candidate, output, _, _, pad, _⟩ := d.verified
  cases Option.some.inj (output.symm.trans decoded)
  exact pad

/-- Agreement is scoped to the same requested block identity. A leader may equivocate
across different header hashes. Consensus supplies uniqueness of the certified value.
Binding is the computational hypothesis excluding a collision on the compared inputs. -/
theorem payloadAgreement {p sx fx hx gx slotsx a sy fy hy gy slotsy b}
    (bindHeader : p.headerHash hx = p.headerHash hy → hx = hy)
    (bindPayload : p.payloadHash a = p.payloadHash b → a = b)
    (x : Delivered p sx fx hx gx slotsx a) (y : Delivered p sy fy hy gy slotsy b)
    (same : sx.blockHash = sy.blockHash) : a = b := by
  have headerEq := bindHeader (x.manifest.hashEq.trans (same.trans y.manifest.hashEq.symm))
  apply bindPayload
  exact x.payload.2.trans ((congrArg Header.payloadHash headerEq).trans y.payload.2.symm)

/-- Missing even one stripe's threshold prevents delivery regardless of the decoder
or the commitments of the other stripes. -/
theorem deficientStripe {p src f h g slots body s} (inside : s < g.stripes)
    (deficit : ∀ indices : List Nat, indices.Nodup →
      (∀ i ∈ indices, i < g.width ∧ (slots s i).isSome = true) → indices.length < g.k) :
    ¬ Delivered p src f h g slots body := by
  intro d
  obtain ⟨indices, unique, enough, occupied⟩ := d.ready s inside
  exact (Nat.not_le_of_lt (deficit indices unique occupied)) enough

theorem metadataAlone {p src f h g body} : ¬ Delivered p src f h g emptySlots body := by
  intro d
  obtain ⟨indices, _, enough, occupied⟩ := d.ready 0 d.manifest.nonempty.1
  cases indices with
  | nil => have := d.manifest.nonempty.2.1; simp at enough; omega
  | cons i rest => simpa [emptySlots] using (occupied i (.head _)).2

end Sumeragi.Availability
