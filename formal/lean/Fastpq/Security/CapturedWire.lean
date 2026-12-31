import Fastpq.Security.SourceAdmission

/-! Captured ordinary witnesses. The input is the retained, already checked
inventory, its original wire and the authenticated block. Pool numbers model
allocation identities. Canonical field equality, the digest of the ordered
public fields and the outcome of the metered serializer are inputs. No
injectivity of the digest is used to establish equality of private paths.
The digest is a root over the digests of consecutive ranges of keys
(`rooted`); `workers_exact` shows that workers return the same value. -/

-- Rust: crates/iroha_core/src/state/fastpq_quantity_capture/commitment_journal/finalized_source/witness.rs::pub(crate) fn wire(&self)
-- Rust: crates/iroha_core/src/state/fastpq_quantity_capture/commitment_journal/finalized_source/witness.rs::pub(in crate::state) fn verify_transcripts_for(
-- Rust: crates/iroha_core/src/state/fastpq_quantity_capture/commitment_journal/finalized_source/witness.rs::pub(crate) fn verify_source_binding(
-- Rust: crates/iroha_core/src/state/fastpq_quantity_capture/commitment_journal/finalized_source/witness.rs::pub(crate) fn verify_finalized_source(
-- Rust: crates/iroha_core/src/state/fastpq_quantity_capture/commitment_journal/finalized_source/witness.rs::fn offers_original(&self)
-- Rust: crates/iroha_core/src/state/fastpq_source_inventory/content_verification.rs::pub(crate) fn verify_ordinary_witness_bundles(
-- Rust: crates/iroha_core/src/state/fastpq_source_inventory/content_verification.rs::fn preflight_final_transcript_entries<'a>(
-- Rust: crates/iroha_core/src/state/fastpq_source_inventory/content_verification.rs::fn verify_final_public_seal(
-- Rust: crates/iroha_core/src/state/fastpq_source_inventory/content_verification.rs::fn checked_owned_count(
-- Rust: crates/iroha_core/src/state/fastpq_source_inventory/public_seal.rs::fn write_public_transcript_entries<'a>(
-- Rust: crates/iroha_core/src/state/fastpq_source_inventory/public_seal.rs::fn seal_public_transcript_entries<'a>(
-- Rust: crates/iroha_core/src/state/fastpq_source_inventory/public_seal.rs::fn seal_range<'a>(
-- Rust: crates/iroha_core/src/state/fastpq_source_inventory/public_seal.rs::fn join_ranges(
-- Rust: crates/iroha_core/src/state/fastpq_source_inventory/public_seal.rs::fn hash_counted(
-- Rust: crates/iroha_core/src/state/fastpq_source_inventory/public_seal.rs::pub(super) fn seal_during_census<
-- Rust: crates/iroha_data_model/src/execution_witness.rs::pub enum ExecutionWitnessKeyTagV1 {
-- Rust: crates/iroha_data_model/src/execution_witness.rs::const fn tagged_fixed_key<
-- Rust: crates/iroha_data_model/src/execution_witness.rs::pub const FASTPQ_ORDINARY_SOURCE_STATEMENTS_WITNESS_KEY_V1:

namespace Fastpq.Security.CapturedWire

abbrev Hash := SourceAdmission.Hash
abbrev Bytes := List UInt8
abbrev KV := Bytes × Bytes

/-- Canonical equality representatives in stream order. -/
structure PublicDelta where
  sender : Bytes
  recipient : Bytes
  asset : Bytes
  amount : Bytes
  senderBefore : Bytes
  senderAfter : Bytes
  recipientBefore : Bytes
  recipientAfter : Bytes
  deriving DecidableEq

abbrev Delta := PublicDelta × Bytes × Bytes

structure Transcript where
  batch : Hash
  authority : Hash
  poseidon : Option Hash
  deltas : List Delta
  deriving DecidableEq

abbrev Bundles := List (SourceAdmission.Bundle (List Transcript))
abbrev Block := SourceAdmission.Block Bytes (List Transcript)

structure Fields where
  reads : List KV
  writes : List KV
  batches : List Bytes
  deriving DecidableEq

abbrev Wire := SourceAdmission.Wire Fields (List Transcript)
abbrev Public := List (SourceAdmission.Bundle (List (Hash × Hash × Option Hash × List PublicDelta)))

/-- Preserve grouping, multiplicity, order and the optional digest. Omit
only the two private sparse-tree paths per delta. -/
def projection (xs : Bundles) : Public :=
  xs.map fun (key,ts) => (key, ts.map fun t =>
    (t.batch, t.authority, t.poseidon, t.deltas.map Prod.fst))

/-- Consecutive ranges of `n` entries. Only the last one can be shorter. -/
def ranges {α : Type} (n : Nat) (pos : 0 < n) (xs : List α) : List (List α) :=
  if _ : xs = [] then [] else xs.take n :: ranges n pos (xs.drop n)
termination_by xs.length
decreasing_by
  have := List.length_pos_iff.mpr (by assumption : ¬xs = [])
  simp only [List.length_drop]
  omega

/-- The ranges in order are the original entries: none is lost or repeated. -/
theorem ranges_exact {α : Type} (n : Nat) (pos : 0 < n) (xs : List α) :
    (ranges n pos xs).flatten = xs := by
  induction xs using ranges.induct n pos with
  | case1 => simp [ranges]
  | case2 xs more ih =>
    rw [ranges, dif_neg more, List.flatten_cons, ih, List.take_append_drop]

/-- The range that the walking worker hands out at position `i`. -/
def rangeAt {α : Type} (n : Nat) (xs : List α) (i : Nat) : List α := (xs.drop (i * n)).take n

/-- The slots allocated by `div_ceil` are exactly the ranges of the serial loop. -/
theorem ranges_at {α : Type} (n : Nat) (pos : 0 < n) (xs : List α) :
    ranges n pos xs = (List.range ((xs.length + n - 1) / n)).map (rangeAt n xs) := by
  induction xs using ranges.induct n pos with
  | case1 =>
    have none : (([] : List α).length + n - 1) / n = 0 :=
      Nat.div_eq_of_lt (by simp only [List.length_nil]; omega)
    rw [ranges, dif_pos rfl, none]
    rfl
  | case2 xs more ih =>
    have len := List.length_pos_iff.mpr more
    have count : (xs.length + n - 1) / n = ((xs.drop n).length + n - 1) / n + 1 := by
      rw [List.length_drop]
      by_cases long : n ≤ xs.length
      · have e : xs.length + n - 1 = (xs.length - n + n - 1) + n := by omega
        rw [e, Nat.add_div_right _ pos]
      · have zero : (xs.length - n + n - 1) / n = 0 := Nat.div_eq_of_lt (by omega)
        have e : xs.length + n - 1 = (xs.length - 1) + n := by omega
        rw [zero, e, Nat.add_div_right _ pos, Nat.div_eq_of_lt (by omega)]
    rw [ranges, dif_neg more, ih, count, List.range_succ_eq_map, List.map_cons, List.map_map]
    congr 1
    · simp [rangeAt]
    · apply List.map_congr_left
      intro i _
      simp only [rangeAt, Function.comp, List.drop_drop, Nat.succ_eq_add_one, Nat.succ_mul]
      rw [Nat.add_comm n]

/-- One root stream over the number of keys and every range digest in order. -/
def rooted (root : Nat → List Hash → Hash) (leaf : Public → Hash) (xs : Public) : Hash :=
  root xs.length ((ranges 256 (by decide) xs).map leaf)

/-- The worker path. One missing range result discards them all and the caller
hashes the complete map. -/
def workers (root : Nat → List Hash → Hash) (leaf : Public → Hash) (xs : Public)
    (slot : Nat → Option Hash) : Hash :=
  match (List.range ((xs.length + 256 - 1) / 256)).mapM slot with
  | some digests => root xs.length digests
  | none => rooted root leaf xs

private theorem slots_exact (slot : Nat → Option Hash) (value : Nat → Hash)
    (each : ∀ i d, slot i = some d → d = value i) :
    ∀ (is : List Nat) (ds : List Hash), is.mapM slot = some ds → ds = is.map value
  | [], ds, found => by simpa [List.mapM_nil] using found.symm
  | i :: is, ds, found => by
    rw [List.mapM_cons] at found
    cases first : slot i with
    | none => simp [first] at found
    | some d =>
      cases rest : is.mapM slot with
      | none => simp [first, rest] at found
      | some tail =>
        have eq : ds = d :: tail := by simpa [first, rest] using found.symm
        rw [eq, List.map_cons, each i d first, slots_exact slot value each is tail rest]

/-- Neither the number of workers nor their order can change the seal. -/
theorem workers_exact (root : Nat → List Hash → Hash) (leaf : Public → Hash) (xs : Public)
    (slot : Nat → Option Hash)
    (each : ∀ i d, slot i = some d → d = leaf (rangeAt 256 xs i)) :
    workers root leaf xs slot = rooted root leaf xs := by
  unfold workers
  split
  · next digests found =>
    rw [slots_exact slot (fun i => leaf (rangeAt 256 xs i)) each _ _ found, rooted,
      ranges_at 256 (by decide), List.map_map]
    rfl
  · rfl

structure Inventory where
  keys : List Hash
  sorted : keys.Pairwise (fun a b => a.toList < b.toList)
  transcripts : UInt64
  deltas : UInt64
  digest : Hash

/-- The two overflow tests are the usize conversion and the checked u64 addition. -/
def fits (owned : UInt64) (n m : Nat) : Bool :=
  decide (m < 2^64) && decide (n + m < 2^64) && decide (n + m ≤ owned.toNat)

theorem fits_iff (owned : UInt64) (n m : Nat) :
    fits owned n m = true ↔ n + m ≤ owned.toNat := by
  have := owned.toNat_lt
  simp only [fits,Bool.and_eq_true,decide_eq_true_eq]
  omega

def countDeltas (ts : List Transcript) := (ts.map (·.deltas.length)).sum

def deltaScan (key : Hash) (owned : UInt64) : List Transcript → Nat → Option Nat
  | [], d => some d
  | t :: ts, d =>
    if t.batch ≠ key ∨ t.deltas = [] then none
    else if fits owned d t.deltas.length then deltaScan key owned ts (d + t.deltas.length)
    else none

def Shape (key : Hash) (ts : List Transcript) : Prop :=
  ∀ t ∈ ts, t.batch = key ∧ t.deltas ≠ []

theorem delta_scan_iff (key : Hash) (owned : UInt64) (ts : List Transcript)
    (d z : Nat) (bound : d ≤ owned.toNat) :
    deltaScan key owned ts d = some z ↔
      Shape key ts ∧ z = d + countDeltas ts ∧ z ≤ owned.toNat := by
  induction ts generalizing d with
  | nil => simp [deltaScan,Shape,countDeltas,eq_comm]; grind
  | cons t ts ih =>
    simp only [deltaScan, fits_iff, countDeltas, List.map_cons, List.sum_cons, Shape,
      List.forall_mem_cons]
    split
    · simp; grind
    · split
      · rename_i ok
        rw [ih _ ok]
        simp only [Shape,countDeltas]
        grind
      · simp; grind

def countT (xs : Bundles) := (xs.map (·.2.length)).sum
def countD (xs : Bundles) := (xs.map (fun x => countDeltas x.2)).sum

def Valid (xs : Bundles) : Prop :=
  ∀ x ∈ xs, x.2 ≠ [] ∧ Shape x.1 x.2

def scan (i : Inventory) : Bundles → List Hash → Nat → Nat → Bool
  | [], [], n, d => decide (n = i.transcripts.toNat ∧ d = i.deltas.toNat)
  | (k,ts) :: xs, k' :: ks, n, d =>
    if k ≠ k' ∨ ts = [] then false
    else if fits i.transcripts n ts.length then
      match deltaScan k i.deltas ts d with
      | none => false
      | some z => scan i xs ks (n + ts.length) z
    else false
  | _, _, _, _ => false

theorem scan_iff (i : Inventory) (xs : Bundles) (ks : List Hash) (n d : Nat)
    (bound : d ≤ i.deltas.toNat) :
    scan i xs ks n d = true ↔ xs.map Prod.fst = ks ∧ Valid xs ∧
      n + countT xs = i.transcripts.toNat ∧ d + countD xs = i.deltas.toNat := by
  induction xs generalizing ks n d with
  | nil => cases ks <;> simp [scan,Valid,countT,countD]
  | cons x xs ih =>
    obtain ⟨k,ts⟩ := x
    cases ks with
    | nil => simp [scan]
    | cons k' ks =>
      have ds := delta_scan_iff k i.deltas ts d (d + countDeltas ts) bound
      simp only [scan, fits_iff, List.map_cons, List.cons.injEq, Valid, List.forall_mem_cons,
        countT,countD,List.sum_cons]
      split
      · simp; grind
      · split
        · cases h : deltaScan k i.deltas ts d with
          | none => simp; grind
          | some z =>
            obtain ⟨ok,eq,le⟩ := (delta_scan_iff _ _ _ _ _ bound).mp h
            rw [ih _ _ _ le]
            simp only [Valid,countT,countD]
            grind
        · simp; grind

def preflight (i : Inventory) (xs : Bundles) : Bool :=
  decide (xs.length = i.keys.length) && scan i xs i.keys 0 0

def Ordered (i : Inventory) (xs : Bundles) : Prop :=
  xs.map Prod.fst = i.keys ∧ Valid xs ∧
    countT xs = i.transcripts.toNat ∧ countD xs = i.deltas.toNat

theorem preflight_iff (i : Inventory) (xs : Bundles) :
    preflight i xs = true ↔ Ordered i xs := by
  simp only [preflight,Bool.and_eq_true,decide_eq_true_eq,scan_iff i xs _ _ _ (Nat.zero_le _),
    Nat.zero_add, Ordered]
  exact and_iff_right_of_imp fun h => by rw [← h.1, List.length_map]

theorem ordered_keys (i : Inventory) (xs : Bundles) (h : Ordered i xs) :
    (xs.map Prod.fst).Pairwise (fun a b => a.toList < b.toList) := h.1.symm ▸ i.sorted

def Sealed (digest : Public → Hash) (i : Inventory) (xs : Bundles) : Prop :=
  Ordered i xs ∧ digest (projection xs) = i.digest

/-- A serializer failure discards the partial hash. The observed seal
compares the digest and both counts, including for an empty inventory. -/
def recheck (digest : Public → Hash) (codecOK : Bool) (i : Inventory) (xs : Bundles) : Bool :=
  preflight i xs && codecOK &&
    decide ((digest (projection xs), countT xs, countD xs) =
      (i.digest, i.transcripts.toNat, i.deltas.toNat))

theorem recheck_iff (digest : Public → Hash) (codecOK : Bool) (i : Inventory) (xs : Bundles) :
    recheck digest codecOK i xs = true ↔ codecOK = true ∧ Sealed digest i xs := by
  simp only [recheck,Bool.and_eq_true,decide_eq_true_eq,Prod.mk.injEq,preflight_iff,Sealed,Ordered]
  grind

/-- windows(2) over the writes tests only neighboring keys. -/
def ascending : List KV → Bool
  | [] | [_] => true
  | x :: y :: xs => decide (x.1 < y.1) && ascending (y :: xs)

theorem ascending_iff (xs : List KV) :
    ascending xs = true ↔ xs.Pairwise (fun x y => x.1 < y.1) := by
  induction xs with
  | nil => simp [ascending]
  | cons x xs ih =>
    cases xs with
    | nil => simp [ascending]
    | cons y ys =>
      rw [ascending,Bool.and_eq_true,decide_eq_true_eq,List.pairwise_cons,ih]
      constructor
      · rintro ⟨lt,ordered⟩
        refine ⟨?_,ordered⟩
        intro z hz
        rcases List.mem_cons.mp hz with rfl | mem
        · exact lt
        · exact List.lt_trans lt ((List.pairwise_cons.mp ordered).1 z mem)
      · exact fun h => ⟨h.1 y (by simp),h.2⟩

def key : Bytes := 0xD7 :: "iroha:fastpq:ordinary-source-statements:v1".toUTF8.toList

def family (writes : List KV) := writes.filter (fun w => w.1.head? == key.head?)

def checkFamily (writes : List KV) (manifest : Bytes) : Bool :=
  match family writes with
  | [w] => decide (w.1 = key) && decide (w.2 = manifest)
  | _ => false

theorem family_iff (writes : List KV) (manifest : Bytes) :
    checkFamily writes manifest = true ↔ family writes = [(key,manifest)] := by
  unfold checkFamily
  cases family writes with
  | nil => simp
  | cons w rest => cases rest <;> simp [Prod.ext_iff]

/-- An offered copy denotes a distinct allocation, even if all bytes agree.
The preverified original belongs to the inventory retained at construction.
codecOK records the outcome if the current call traverses the encoder. -/
structure Capture where
  pool : Nat
  wirePool : Nat
  sourcePool : Nat
  manifest : SourceAdmission.Source
  manifestBytes : Bytes
  original : Wire
  offered : Option Wire
  native : Option (Hash × Bytes)
  inventory : Inventory
  digest : Public → Hash
  verified : Sealed digest inventory original.transcripts
  decodeLimits : Bool
  encodeMeter : Bool
  depthOK : Bool
  codecOK : Bool

def Capture.wire (c : Capture) := c.offered.getD c.original

/-- none selects the exact inventory object. A different inventory must
be rechecked even if its sorted keys and seal have the same values. -/
def cache (c : Capture) (other : Option Inventory) : Bool :=
  c.offered.isNone && other.isNone && !c.decodeLimits && !c.encodeMeter &&
    (c.wire.transcripts.isEmpty || c.depthOK)

def verifyFor (c : Capture) (other : Option Inventory) : Bool :=
  if cache c other then true
  else recheck c.digest c.codecOK (other.getD c.inventory) c.wire.transcripts

theorem cache_valid (c : Capture) (other : Option Inventory) (h : cache c other = true) :
    Sealed c.digest (other.getD c.inventory) c.wire.transcripts := by
  cases h₁ : c.offered <;> cases h₂ : other <;> simp [cache,h₁,h₂] at h
  simpa [Capture.wire,h₁] using c.verified

theorem verify_for_iff (c : Capture) (other : Option Inventory) :
    verifyFor c other = true ↔
      (cache c other = true ∨ c.codecOK = true) ∧
        Sealed c.digest (other.getD c.inventory) c.wire.transcripts := by
  by_cases h : cache c other = true
  · simp [verifyFor,h,cache_valid c other h]
  · simp [verifyFor,h,recheck_iff]

def binding (c : Capture) : Bool :=
  decide (c.wirePool = c.pool) && decide (c.sourcePool = c.pool) &&
    ascending c.wire.rest.writes && c.wire.rest.batches.isEmpty &&
    verifyFor c none && checkFamily c.wire.rest.writes c.manifestBytes

def Bound (c : Capture) : Prop :=
  c.wirePool = c.pool ∧ c.sourcePool = c.pool ∧
  c.wire.rest.writes.Pairwise (fun x y => x.1 < y.1) ∧ c.wire.rest.batches = [] ∧
  (cache c none = true ∨ c.codecOK = true) ∧
  Sealed c.digest c.inventory c.wire.transcripts ∧
  family c.wire.rest.writes = [(key,c.manifestBytes)]

theorem binding_iff (c : Capture) : binding c = true ↔ Bound c := by
  simp [binding,Bound,ascending_iff,verify_for_iff,family_iff,and_assoc]

def check (c : Capture) (b : Block) : Bool :=
  match SourceAdmission.finalized (binding c) c.wire c.original c.manifest c.native b with
  | .ok () => true
  | .error _ => false

def Matches (c : Capture) (b : Block) : Prop :=
  Bound c ∧ c.wire = c.original ∧ c.native = some (b.hash,b.execution) ∧
    c.manifest = b.source ∧ c.original.transcripts = b.certified

theorem check_iff (c : Capture) (b : Block) : check c b = true ↔ Matches c b := by
  unfold check Matches
  rw [← binding_iff,← SourceAdmission.finalized_iff]
  cases SourceAdmission.finalized (binding c) c.wire c.original c.manifest c.native b <;> simp

/-- The certified list agrees in full, including the private paths omitted
from the public seal. Its counts and ordered keys follow from preflight. -/
theorem certified (c : Capture) (b : Block) (h : check c b = true) :
    b.certified = c.wire.transcripts ∧ Sealed c.digest c.inventory b.certified ∧
      (b.certified.map Prod.fst).Pairwise (fun a b => a.toList < b.toList) := by
  obtain ⟨bindingOK,wire,_,_,bundles⟩ := (check_iff c b).mp h
  have verified := bindingOK.2.2.2.2.2.1
  rw [← bundles, ← wire]
  exact ⟨rfl,verified,ordered_keys _ _ verified.1⟩

end Fastpq.Security.CapturedWire
