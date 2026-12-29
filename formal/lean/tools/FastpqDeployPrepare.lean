import FastpqDeployContext

/-! Core units 62, 29 and 36 at e3ab3bf1dc1a. prepare_for_verification tail-calls prepare_owned
with the proving switch clear. The projected success route covers source
selection, checked addition of two demands, the reservation and materializer
arguments, the leaf marker and statement digest, and the 784-byte return.
The final reservation is the value after materialization.

TODO: establish the provenance, lifetime and alignment of the input views,
the remaining callees' semantics, and destruction on error and unwind.
The model uses defined scalar loads, non-overflowing addresses and disjoint
local objects. A successful byte projection alone does not authenticate
the owner, effects or computed statement digest. -/

-- Rust: crates/iroha_core/src/fastpq/lane/source.rs::pub(super) fn prepare_for_verification<'a>(
-- Rust: crates/iroha_core/src/fastpq/lane/source.rs::fn prepare_owned<'a>(
-- Rust: crates/iroha_core/src/fastpq/lane/source.rs::impl SourceOwner
-- Rust: crates/iroha_core/src/fastpq/finalized_source.rs::impl AdmittedFinalizedFastpqSource
-- Rust: crates/iroha_core/src/state/fastpq_quantity_capture/commitment_journal/finalized_source/witness.rs::impl AdmittedQuantityArchive
namespace Fastpq.Security.DeployPrepare

open DeployResult (Image)
open DeployContext (encode read64 readWritten)
set_option maxHeartbeats 600000
set_option maxRecDepth 8192

abbrev Words := Nat → Nat

structure Entry where
  tag : Nat
  effects : Nat
  leaf : Nat
  pool : Nat
  deriving DecidableEq, Repr

def maxWord : Nat := 18446744073709551615

structure Layout where
  ownerTag : Nat
  missing : Nat
  tapes : Nat
  tapeCount : Nat
  tapeStride : Nat
  leaves : Nat
  leafCount : Nat
  leafStride : Nat
  pool : Nat

def layout : Layout := ⟨2,13648,13768,13776,232,13712,13720,240,13976⟩

/-- Layout offsets are relative to the owner passed as %1. On the
original arm the out-parameter of AdmittedFinalizedFastpqSource::entry
contains the success sentinel and three words. -/
def selectEntry (m : Words) (entry : Nat → Nat → Words) (owner index : Nat) : Option Entry :=
  let p := layout
  if m owner = p.ownerTag then
    let absent := decide (m (owner + p.missing) = maxWord)
    let short := if absent then true else decide (index ≥ m (owner + p.tapeCount))
    let refused := if short then true else decide (index ≥ m (owner + p.leafCount))
    if refused then none else
      some ⟨1, m (owner + p.tapes) + p.tapeStride * index,
        m (owner + p.leaves) + p.leafStride * index, owner + p.pool⟩
  else
    let reply := entry owner index
    if reply 0 = maxWord then some ⟨0,reply 8,reply 16,reply 24⟩ else none

theorem recovered (m : Words) (entry : Nat → Nat → Words) (owner index : Nat)
    (tag : m owner = 2) (e : Entry) :
    selectEntry m entry owner index = some e ↔
      m (owner + 13648) ≠ maxWord ∧ index < m (owner + 13776) ∧ index < m (owner + 13720) ∧
      e = ⟨1,m (owner + 13768) + 232 * index,m (owner + 13712) + 240 * index,owner + 13976⟩ := by
  by_cases absent : m (owner + 13648) = maxWord
  · simp [selectEntry,layout,tag,absent]
  · simp [selectEntry,layout,tag,absent]
    exact ⟨fun ⟨⟨b,c⟩,d⟩ => ⟨b,c,d.symm⟩, fun ⟨b,c,d⟩ => ⟨⟨b,c⟩,d.symm⟩⟩

theorem original (m : Words) (entry : Nat → Nat → Words) (owner index : Nat)
    (tag : m owner ≠ 2) (e : Entry) :
    selectEntry m entry owner index = some e ↔ entry owner index 0 = maxWord ∧
      e = ⟨0,entry owner index 8,entry owner index 16,entry owner index 24⟩ := by
  simp [selectEntry,layout,tag]
  exact fun _ => eq_comm

/-- The original owner forwards at +14272 to AdmittedQuantityArchive.
Its binary search compares each candidate record's leading 32 bytes
to leaf.entry_hash at +80. The final equality check is independent of
any assumption about sort order or uniqueness. -/
structure ArchiveLayout where
  archive : Nat
  other : Nat
  len : Nat
  ptr : Nat
  leafStride : Nat
  hash : Nat
  rowStride : Nat
  hashLen : Nat
  pool : Nat

def archiveLayout : ArchiveLayout := ⟨14272,8,24,16,240,80,328,32,288⟩

/-- Model the ordering of memcmp over readable bytes. -/
def byteCompare (bytes : Nat → UInt8) (lhs rhs : Nat) : Nat → Ordering
  | 0 => .eq
  | n + 1 => if bytes lhs = bytes rhs then byteCompare bytes (lhs + 1) (rhs + 1) n
             else if bytes lhs < bytes rhs then .lt else .gt

theorem matching (bytes : Nat → UInt8) (lhs rhs len : Nat)
    (eq : byteCompare bytes lhs rhs len = .eq) :
    ∀ i, i < len → bytes (lhs + i) = bytes (rhs + i) := by
  induction len generalizing lhs rhs with
  | zero => intro i hi; omega
  | succ n ih =>
    rw [byteCompare] at eq
    split at eq
    · next first =>
        intro i hi
        cases i with
        | zero => exact first
        | succ j =>
          rw [show lhs + j.succ = lhs + 1 + j by omega,
              show rhs + j.succ = rhs + 1 + j by omega]
          exact ih _ _ eq j (by omega)
    · split at eq <;> contradiction

def search (greater : Nat → Bool) (len base : Nat) : Nat :=
  if len ≤ 1 then base else
    let half := len / 2
    let mid := base + half
    search greater (len - half) (if greater mid then base else mid)
termination_by len
decreasing_by omega

theorem inside (greater : Nat → Bool) (len base : Nat) (nonempty : 0 < len) :
    base ≤ search greater len base ∧ search greater len base < base + len := by
  induction len using Nat.strongRecOn generalizing base with
  | ind len ih =>
    rw [search]
    split
    · omega
    · have lower : len - len / 2 < len := by omega
      dsimp only
      split
      · have bounds := ih _ lower base (by omega)
        omega
      · have bounds := ih _ lower (base + len / 2) (by omega)
        omega

structure Lookup where
  source : Nat
  archive : Nat
  leaf : Nat
  rows : Nat
  count : Nat
  position : Nat

def lookup (m : Words) (bytes : Nat → UInt8) (owner index : Nat) : Lookup :=
  let p := archiveLayout
  let witness := owner + p.archive
  let source := m witness
  let archive := m (witness + p.other)
  let leaf := m (source + p.ptr) + p.leafStride * index
  let rows := m (archive + p.ptr)
  let count := m (archive + p.len)
  let greater := fun j =>
    decide (byteCompare bytes (rows + p.rowStride * j) (leaf + p.hash) p.hashLen = .gt)
  ⟨source, archive, leaf, rows, count, search greater count 0⟩

def accepted (m : Words) (bytes : Nat → UInt8) (index : Nat) (x : Lookup) : Bool :=
  let p := archiveLayout
  decide (index < m (x.source + p.len)) && decide (x.archive ≠ 0) &&
  decide (m (x.archive + p.other) ≠ maxWord) && decide (x.count ≠ 0) &&
  decide (byteCompare bytes (x.rows + p.rowStride * x.position)
    (x.leaf + p.hash) p.hashLen = .eq) && decide (x.position < x.count)

def archiveEntry (m : Words) (bytes : Nat → UInt8) (owner index : Nat) : Words :=
  let x := lookup m bytes owner index
  if accepted m bytes index x then
    fun slot => match slot with
    | 0 => maxWord
    | 8 => x.rows + archiveLayout.rowStride * x.position + archiveLayout.hashLen
    | 16 => x.leaf
    | 24 => x.source + archiveLayout.pool
    | _ => 0
  else fun _ => 6

theorem originalMatch (m : Words) (bytes : Nat → UInt8) (owner index : Nat)
    (tag : m owner ≠ 2) (e : Entry)
    (success : selectEntry m (archiveEntry m bytes) owner index = some e) :
    let x := lookup m bytes owner index
    index < m (x.source + 24) ∧ x.archive ≠ 0 ∧ m (x.archive + 8) ≠ maxWord ∧
      x.position < x.count ∧
      e = ⟨0,x.rows + 328 * x.position + 32, x.leaf, x.source + 288⟩ ∧
      ∀ i, i < 32 → bytes (x.rows + 328 * x.position + i) = bytes (x.leaf + 80 + i) := by
  intro x
  obtain ⟨ok, fields⟩ := (original _ _ _ _ tag _).mp success
  by_cases good : accepted m bytes index x = true
  · have h := good
    simp only [accepted, Bool.and_eq_true, decide_eq_true_eq] at h
    obtain ⟨⟨⟨⟨⟨bound,present⟩,complete⟩,_⟩,equal⟩,valid⟩ := h
    refine ⟨bound,present,complete,valid,?_,matching bytes _ _ _ equal⟩
    simpa only [archiveEntry, archiveLayout, ← show x = lookup m bytes owner index from rfl, good, ite_true] using fields
  · simp only [archiveEntry, ← show x = lookup m bytes owner index from rfl, good, Bool.false_eq_true, ite_false] at ok
    contradiction

#print axioms matching
#print axioms inside
#print axioms originalMatch

/-- Block 142 adds the two machine words and detects wrapping by
comparing the sum with the first operand. -/
def demand (materialize verify : Nat) : Option Nat :=
  let total := (verify + materialize) % 18446744073709551616
  if total < materialize then none else some total

theorem checkedAddition (x y : Nat) (hx : x ≤ maxWord) (hy : y ≤ maxWord) :
    demand x y = if x + y ≤ maxWord then some (x + y) else none := by
  unfold maxWord at *
  dsimp only [demand]
  split <;> split <;> first | rfl | omega | congr 1; omega

inductive Part where
  | tag | effects | leafPtr | pool | materialized | reservation | leaf | digest
  | verification | proving
  deriving Repr, DecidableEq

/-- A byte transfer records destination offset, source object, source
offset and length. Scalar words use their little-endian representation. -/
abbrev Move := Nat × Part × Nat × Nat

def project (src : Part → Image) (i : Nat) : List Move → Option UInt8
  | [] => none
  | (dst,part,start,len) :: rest =>
    if dst ≤ i ∧ i < dst + len then src part (start + (i - dst)) else project src i rest

/-- Block 175 rebuilds the forty-byte policy. Its middle word is
reused as the maximum byte count in the statement digest call. -/
def policyMoves : List Move :=
  [(0,.verification,56,16), (16,.verification,72,8), (24,.verification,80,16)]

def policy (verification : Image) : Image :=
  fun i => project (fun _ => verification) i policyMoves

theorem publicPolicy (verification : Image) (i : Fin 40) :
    policy verification i.val = verification (56 + i.val) := by
  simp only [policy, policyMoves, project]
  repeat' first | rfl | omega | split
  all_goals congr 1 <;> omega

/-- %22, the statement view assembled from %26 in block 197. -/
def statementMoves : List Move :=
  [(0,.materialized,8,8), (8,.materialized,16,8), (16,.materialized,328,8),
   (24,.materialized,336,152), (176,.materialized,488,32)]

def statement (materialized : Image) : Image :=
  fun i => project (fun _ => materialized) i statementMoves

theorem digestInput (materialized : Image) (i : Fin 208) :
    statement materialized i.val =
      if i.val < 16 then materialized (8 + i.val) else materialized (312 + i.val) := by
  simp only [statement, statementMoves, project]
  repeat' first | rfl | omega | split
  all_goals congr 1 <;> omega

/-- The 31-byte leaf prefix comes through %19. The checked final byte
is stored separately at +599 from the exact load tested in block 197. -/
def assemble (entry : Entry) (leaf materialized reserved digestResult : Image) : Image :=
  fun i =>
    if i < 8 then encode entry.tag i
    else if i < 16 then encode entry.effects (i - 8)
    else if i < 24 then encode entry.leaf (i - 16)
    else if i < 32 then encode entry.pool (i - 24)
    else if i < 552 then materialized (i - 32)
    else if i < 568 then reserved (i - 552)
    else if i < 600 then leaf (120 + (i - 568))
    else if i < 632 then digestResult (2 + (i - 600))
    else if i < 784 then materialized (336 + (i - 632))
    else none

theorem tag (entry : Entry) (leaf materialized reserved digestResult : Image)
    (h : entry.tag < 2^64) :
    read64 (assemble entry leaf materialized reserved digestResult) 0 = entry.tag := by
  refine readWritten _ 0 8 entry.tag ?_ h
  intro i hi
  unfold assemble
  split
  · rw [Nat.zero_add]
  · omega

theorem pointer (entry : Entry) (leaf materialized reserved digestResult : Image)
    (h : entry.effects < 2^64) :
    read64 (assemble entry leaf materialized reserved digestResult) 8 = entry.effects := by
  refine readWritten _ 8 8 entry.effects ?_ h
  intro i hi
  unfold assemble
  split
  · omega
  split
  · rw [Nat.add_sub_cancel_left]
  · omega

theorem leafPtr (entry : Entry) (leaf materialized reserved digestResult : Image)
    (h : entry.leaf < 2^64) :
    read64 (assemble entry leaf materialized reserved digestResult) 16 = entry.leaf := by
  refine readWritten _ 16 8 entry.leaf ?_ h
  intro i hi
  unfold assemble
  split
  · omega
  split
  · omega
  split
  · rw [Nat.add_sub_cancel_left]
  · omega

theorem poolPtr (entry : Entry) (leaf materialized reserved digestResult : Image)
    (h : entry.pool < 2^64) :
    read64 (assemble entry leaf materialized reserved digestResult) 24 = entry.pool := by
  refine readWritten _ 24 8 entry.pool ?_ h
  intro i hi
  unfold assemble
  split
  · omega
  split
  · omega
  split
  · omega
  split
  · rw [Nat.add_sub_cancel_left]
  · omega

theorem ownership (entry : Entry) (leaf materialized reserved digestResult : Image) :
    (∀ i : Fin 520, assemble entry leaf materialized reserved digestResult (32 + i.val) =
      materialized i.val) ∧
    (∀ i : Fin 16, assemble entry leaf materialized reserved digestResult (552 + i.val) =
      reserved i.val) := by
  constructor <;> intro i <;> unfold assemble
  all_goals repeat' first | rfl | omega | split
  all_goals congr 1 <;> omega

theorem expectations (entry : Entry) (leaf materialized reserved digestResult : Image) :
    (∀ i : Fin 32, assemble entry leaf materialized reserved digestResult (568 + i.val) =
      leaf (120 + i.val)) ∧
    (∀ i : Fin 32, assemble entry leaf materialized reserved digestResult (600 + i.val) =
      digestResult (2 + i.val)) ∧
    (∀ i : Fin 152, assemble entry leaf materialized reserved digestResult (632 + i.val) =
      materialized (336 + i.val)) := by
  refine ⟨?_,?_,?_⟩
  all_goals intro i; unfold assemble
  all_goals repeat' first | rfl | omega | split
  all_goals congr 1 <;> omega

/-- Replies are the actual Rust result buffers, including their niche
words. The materializer returns both its result and the updated reservation.
The caller retains the original tape and pool throughout. -/
structure Calls where
  cost : Nat → Image → Image → Image
  verifyCost : Nat → Image → Image
  reserve : Nat → Nat → Image
  materialize : Nat → Nat → Image → Image → Nat → Image → Image × Image
  digest : Image → Nat → Image

def window (x : Image) (off len : Nat) : Image :=
  fun i => if i < len then x (off + i) else none

structure Invocation where
  first : Image
  second : Image
  amount : Option Nat
  allocated : Image
  materialized : Image
  reserved : Image
  digestResult : Image

/-- Wiring on the success path. Later replies have no significance
unless every previous guard passed. -/
def wire (calls : Calls) (p v : Image) (e : Entry) : Invocation :=
  let first := calls.cost e.effects (policy v) (window p 0 40)
  let second := calls.verifyCost e.effects v
  let amount := demand (read64 first 8) (read64 second 8)
  let allocated := calls.reserve e.pool (amount.getD 0)
  let work := calls.materialize e.effects e.leaf (policy v) (window p 0 40)
    e.pool (window allocated 8 16)
  let digestResult := calls.digest (statement work.1) (read64 v 72)
  ⟨first,second,amount,allocated,work.1,work.2,digestResult⟩

def marked (leaf : Image) : Bool :=
  ((leaf 151).getD 0 &&& 1) != 0

def guards (leaf : Image) (w : Invocation) : Bool :=
  decide (DeployContext.read w.first 0 2 = 65535) &&
  decide (DeployContext.read w.second 0 2 = 65535) &&
  w.amount.isSome && decide (read64 w.allocated 0 = maxWord) &&
  decide (read64 w.materialized 0 ≠ maxWord) && marked leaf &&
  decide (DeployContext.read w.digestResult 0 2 = 65535)

def run (m : Words) (bytes : Nat → UInt8) (image : Nat → Image) (owner index : Nat)
    (calls : Calls) (p v : Image) : Option Image := do
  let e ← selectEntry m (archiveEntry m bytes) owner index
  let leaf := image e.leaf
  let w := wire calls p v e
  if guards leaf w then some (assemble e leaf w.materialized w.reserved w.digestResult)
  else none

theorem returned (m : Words) (bytes : Nat → UInt8) (image : Nat → Image)
    (owner index : Nat) (calls : Calls) (p v result : Image) :
    run m bytes image owner index calls p v = some result ↔
      ∃ e, selectEntry m (archiveEntry m bytes) owner index = some e ∧
        let leaf := image e.leaf
        let w := wire calls p v e
        guards leaf w = true ∧
          result = assemble e leaf w.materialized w.reserved w.digestResult := by
  unfold run
  cases sel : selectEntry m (archiveEntry m bytes) owner index with
  | none => simp
  | some e =>
    simp only [Option.some.injEq, exists_eq_left']
    let w := wire calls p v e
    change (if guards (image e.leaf) w then
      some (assemble e (image e.leaf) w.materialized w.reserved w.digestResult)
      else none) = some result ↔
        guards (image e.leaf) w = true ∧ result =
          assemble e (image e.leaf) w.materialized w.reserved w.digestResult
    split
    · next h => rw [Option.some.injEq, and_iff_right h, eq_comm]
    · next h => exact ⟨(fun bad => nomatch bad), fun bad => False.elim (h bad.1)⟩

theorem retainedMark (e : Entry) (leaf : Image) (w : Invocation) (ok : guards leaf w = true) :
    marked leaf = true ∧ assemble e leaf w.materialized w.reserved w.digestResult 599 = leaf 151 := by
  have h := (expectations e leaf w.materialized w.reserved w.digestResult).1 ⟨31,by decide⟩
  simp only [guards, Bool.and_eq_true] at ok
  exact ⟨ok.1.2,h⟩

#print axioms returned
#print axioms retainedMark

#print axioms recovered
#print axioms original
#print axioms checkedAddition
#print axioms publicPolicy
#print axioms digestInput
#print axioms tag
#print axioms pointer
#print axioms leafPtr
#print axioms poolPtr
#print axioms ownership
#print axioms expectations
end Fastpq.Security.DeployPrepare
