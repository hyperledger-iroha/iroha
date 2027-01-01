import FastpqDigest

/-! Transaction membership at a completed publication. A block supplies
its header hash, bare external payload bytes, sealed carrier identities,
and the result of reveal authentication against the pre-block record.
The signed identity, replay index, journal height and rollback view
are computed here. Lists model observable lookup, hiding the sorted runs of
history and their merges. `BlockReader.atCut_eq` relates the runs to one list.

TODO: refine pre-block sealed-record authentication, reader acquisition,
the ordered search in a run, background merges of adjacent runs and
allocation failure paths to this model. -/

-- Rust: crates/iroha_core/src/tx.rs::pub(crate) fn for_each_canonical_carrier_membership_hash(
-- Rust: crates/iroha_core/src/tx.rs::pub(crate) fn carrier_outer_identity(
-- Rust: crates/iroha_core/src/tx.rs::pub(crate) fn authenticated_signed_replay_alias(
-- Rust: crates/iroha_core/src/state/carrier_source_admission.rs::pub(super) fn fill_from_preblock(
-- Rust: crates/iroha_core/src/state.rs::fn stage_canonical_carrier_membership_from_slice(
-- Rust: crates/iroha_core/src/state/storage_transactions.rs::fn admit_tip_from_sources(
-- Rust: crates/iroha_core/src/state/storage_transactions.rs::fn tip_from_sources(
-- Rust: crates/iroha_core/src/state/storage_transactions.rs::fn membership_at_cut<
-- Rust: crates/iroha_core/src/state/storage_transactions.rs::fn admit_publication(
-- Rust: crates/iroha_core/src/state/storage_transactions.rs::fn publish_in_place(
-- Rust: crates/iroha_core/src/state/storage_transactions/history.rs::fn advance(
-- Rust: crates/iroha_core/src/state/storage_transactions/history.rs::fn build_successor(
-- Rust: crates/iroha_core/src/state/storage_transactions/runs.rs::pub(super) fn get<Q>(
-- Rust: crates/iroha_core/src/state/storage_transactions/runs.rs::pub(super) fn merge_runs(

namespace Fastpq.Security.LedgerHistory
open SourceAdmission (Hash)
open NoritoProof (Bytes)
open PaymentOrigin (Index Tip membership earlier)
set_option maxRecDepth 4096
set_option maxHeartbeats 300000

inductive Carrier where
  | external (payload : Bytes)
  | commitment (outer : Hash)
  | reveal (outer : Hash) (payload : Bytes) (authenticated : Bool)
  | ballot (outer : Hash)

structure Block where
  hash : Hash
  entries : List Carrier

def signed (payload : Bytes) :=
  HashWriter.new PaymentDigest.payment (TransactionAuth.external payload)

/-- Both signed and outer identities are probed by the block reader, even
when the pre-block record does not authorize publishing a reveal alias. -/
def row : Carrier → BlockReader.Row
  | .external p => .external (signed p)
  | .commitment h | .ballot h => .other h
  | .reveal h p _ => .reveal h (signed p)

def outer : Carrier → Option Hash
  | .ballot _ => none
  | .external p => some (signed p)
  | .commitment h | .reveal h _ _ => some h

def aliasKey : Carrier → Option Hash
  | .reveal _ p true => some (signed p)
  | _ => none

def visit (x : Carrier) : List Hash :=
  match outer x with
  | none => []
  | some k => k :: ((aliasKey x).filter (· != k)).toList

theorem visit_iff (x : Carrier) (k : Hash) :
    k ∈ visit x ↔ outer x = some k ∨ aliasKey x = some k := by
  cases x with
  | reveal h p auth =>
    cases auth <;> by_cases eq : signed p = h <;>
      simp [visit,outer,aliasKey,Option.filter,eq] <;> grind
  | _ => simp [visit,outer,aliasKey,eq_comm]

theorem visited {x k} (hit : k ∈ visit x) :
    BlockReader.key (row x) = k ∨ BlockReader.intent (row x) = some k := by
  rw [visit_iff] at hit
  cases x with
  | reveal h p auth => cases auth <;>
    simp_all [row,outer,aliasKey,BlockReader.key,BlockReader.intent]
  | _ => simp_all [row,outer,aliasKey,BlockReader.key,BlockReader.intent]

theorem capacity (xs : List Carrier) : (xs.flatMap visit).length ≤ xs.length * 2 := by
  induction xs with
  | nil => simp
  | cons x xs ih =>
    have bound : (visit x).length ≤ 2 := by
      unfold visit
      split
      · decide
      · rename_i k _
        cases (aliasKey x).filter (· != k) <;> simp
    rw [List.flatMap_cons,List.length_append,List.length_cons]; omega

/-- The ordinary publication path stages with the empty merge set.
Membership depends only on the set of sorted, unique identity bytes. -/
def keys (b : Block) :=
  ((b.entries.flatMap visit).mergeSort (fun x y => decide (x.toList ≤ y.toList))).eraseDups

theorem staged (b : Block) (k : Hash) :
    k ∈ keys b ↔ ∃ x ∈ b.entries, outer x = some k ∨ aliasKey x = some k := by
  simp only [keys,List.mem_eraseDups,List.mem_mergeSort,List.mem_flatMap,visit_iff]

theorem capacity64 (b : Block) (space : b.entries.length * 2 < 2^64) :
    (b.entries.flatMap visit).length < 2^64 :=
  Nat.lt_of_le_of_lt (capacity _) space

abbrev Map := List (Hash × UInt64)

def promote (t : Tip) (prior : Map) := t.keys.map (fun k => (k,t.height)) ++ prior

theorem promoted (t : Tip) (prior : Map) (k : Hash) :
    (promote t prior).lookup k = if k ∈ t.keys then some t.height else prior.lookup k := by
  obtain ⟨n,ks⟩ := t
  unfold promote
  dsimp only
  induction ks with
  | nil => simp
  | cons j js ih =>
    simp only [List.map_cons,List.cons_append,List.lookup_cons,ih,List.mem_cons]
    by_cases eq : k = j
    · simp [eq]
    · rw [beq_eq_false_iff_ne.mpr eq]; simp [eq]

/-- The first pair for a key is the most recent promoted insertion. -/
def rows : List Block → Map
  | [] => []
  | b :: bs => promote ⟨(bs.length+1).toUInt64,keys b⟩ (rows bs)

def cut : List Block → Index
  | [] => ⟨none,[]⟩
  | b :: bs => ⟨some ⟨(bs.length+1).toUInt64,keys b⟩,rows bs⟩

/-- Histories supplied to the external interface are in chain order. -/
def index (blocks : List Block) := cut blocks.reverse
def journal (blocks : List Block) := blocks.map Block.hash

theorem splitLast (bs : List Block) : bs = [] ∨ ∃ xs b, bs = xs ++ [b] := by
  by_cases h : bs = []
  · exact .inl h
  · exact .inr ⟨_,_,(List.dropLast_concat_getLast h).symm⟩

theorem tip (xs : List Block) (b : Block) : index (xs ++ [b]) =
    ⟨some ⟨(xs.length+1).toUInt64,keys b⟩,rows xs.reverse⟩ := by
  simp [index,cut]

theorem u64 (n : Nat) (h : n < 2^64) : n.toUInt64.toNat = n := by
  rw [Nat.toUInt64,UInt64.toNat_ofNat',Nat.mod_eq_of_lt h]

theorem row_bound {bs : List Block} {k v}
    (hit : (rows bs).lookup k = some v) : v.toNat ≤ bs.length := by
  induction bs with
  | nil => simp [rows] at hit
  | cons b bs ih =>
    rw [rows,promoted] at hit
    split at hit
    · cases hit
      exact Nat.mod_le _ _
    · exact Nat.le_succ_of_le (ih hit)

def Fresh (blocks : List Block) (k : Hash) := ∀ b ∈ blocks, k ∉ keys b

theorem row_none (bs : List Block) (k : Hash) : (rows bs).lookup k = none ↔ Fresh bs k := by
  induction bs with
  | nil => simp [rows,Fresh]
  | cons b bs ih =>
    rw [rows,promoted]
    by_cases h : k ∈ keys b <;> simp only [Fresh,List.forall_mem_cons] at ih ⊢ <;>
      simp [h,← ih]

theorem history_cut (bs : List Block) (k : Hash) (fit : bs.length+1 < 2^64) :
    ((rows bs.reverse).lookup k).filter (· < (bs.length+1).toUInt64) =
      (rows bs.reverse).lookup k := by
  cases h : (rows bs.reverse).lookup k with
  | none => rfl
  | some v =>
    have bound := row_bound h
    rw [List.length_reverse] at bound
    have lt : v < (bs.length+1).toUInt64 := by
      rw [UInt64.lt_iff_toNat_lt,u64 _ fit]; omega
    rw [Option.filter_eq_some_iff]
    exact ⟨rfl,decide_eq_true lt⟩

theorem read_tip (bs : List Block) (b : Block) (k : Hash) (undo : Bool)
    (fit : bs.length+1 < 2^64) :
    membership (index (bs ++ [b])) undo k =
      if !undo && (keys b).contains k then some (bs.length+1).toUInt64
      else (rows bs.reverse).lookup k := by
  rw [tip]
  simp only [membership,bind,Option.bind,history_cut bs k fit]

theorem read (bs : List Block) (k : Hash) (fit : bs.length < 2^64) :
    membership (index bs) false k = (rows bs.reverse).lookup k := by
  rcases splitLast bs with rfl|⟨older,b,rfl⟩
  · rfl
  · rw [List.length_append,List.length_singleton] at fit
    rw [read_tip older b k false fit]
    simp only [List.reverse_append,List.reverse_singleton,List.singleton_append,
      rows,promoted,List.length_reverse,Bool.not_false,Bool.true_and,List.contains_iff_mem]

theorem missing (bs : List Block) (k : Hash) (fit : bs.length < 2^64) :
    membership (index bs) false k = none ↔ Fresh bs k := by
  rw [read bs k fit,row_none]
  simp only [Fresh,List.mem_reverse]


def retained (bs : List Block) (replace : Bool) :=
  if replace then bs.dropLast else bs

def expected (bs : List Block) (replace : Bool) :=
  if replace then bs.length else bs.length + 1

/-- The nonzero staged height bounds the checked sum on success. A
repetition returns the old pair. An append promotes only the former tip.
Replacement keeps the same rollback map. -/
def publish (i : Index) (replace : Bool) (t : Tip) : Option Index :=
  if t.height = 0 then none else
  match i.latest with
  | none => if !replace && t.height == 1 then some ⟨some t,i.history⟩ else none
  | some old =>
    if !replace && old.height == t.height && old.keys == t.keys then some i
    else if old.height.toNat + (if replace then 0 else 1) = t.height.toNat then
      some ⟨some t,if replace then i.history else promote old i.history⟩
    else none

theorem repeated {i : Index} {t : Tip} (found : i.latest = some t) (nz : t.height ≠ 0) :
    publish i false t = some i := by simp [publish,nz,found]

theorem advance (bs : List Block) (b : Block) (n : UInt64) (height : n.toNat = bs.length + 1) :
    publish (index bs) false ⟨n,keys b⟩ = some (index (bs ++ [b])) := by
  have ne : n ≠ 0 := by intro h; rw [h] at height; simp at height
  have eq : (bs.length + 1).toUInt64 = n := by rw [← height,Nat.toUInt64,UInt64.ofNat_toNat]
  rw [tip,eq]
  rcases splitLast bs with rfl|⟨older,old,rfl⟩
  · have one : n = 1 := UInt64.toNat_inj.mp height
    rw [one]
    rfl
  · rw [List.length_append,List.length_singleton] at height
    have prior := u64 (older.length+1) (by have := n.toNat_lt; omega)
    have diff : (older.length+1).toUInt64 ≠ n := by
      intro h; rw [h] at prior; omega
    rw [tip]
    simp only [publish,ne,↓reduceIte,Bool.not_false,beq_eq_false_iff_ne.mpr diff,
      Bool.and_false,Bool.false_and,Bool.false_eq_true,prior,height,List.reverse_append,
      List.reverse_singleton,List.singleton_append,rows,List.length_reverse]

theorem replace_tip (bs : List Block) (old b : Block) (n : UInt64)
    (height : n.toNat = bs.length + 1) :
    publish (index (bs ++ [old])) true ⟨n,keys b⟩ = some (index (bs ++ [b])) := by
  have ne : n ≠ 0 := by intro h; rw [h] at height; simp at height
  have eq : (bs.length + 1).toUInt64 = n := by rw [← height,Nat.toUInt64,UInt64.ofNat_toNat]
  rw [tip,tip,eq]
  simp [publish,ne]

theorem publish_step (bs : List Block) (replace : Bool) (b : Block) (n : UInt64)
    (positive : 0 < n.toNat) (height : n.toNat = expected bs replace) :
    publish (index bs) replace ⟨n,keys b⟩ = some (index (retained bs replace ++ [b])) := by
  cases replace with
  | false => exact advance bs b n height
  | true =>
    rcases splitLast bs with rfl|⟨older,old,rfl⟩
    · exact False.elim ((Nat.ne_of_gt positive) height)
    · simp only [retained,↓reduceIte,List.dropLast_concat]
      apply replace_tip
      simpa only [expected,↓reduceIte,List.length_append,List.length_singleton] using height

theorem rollback (bs : List Block) (k : Hash) (fit : bs.length < 2^64) :
    membership (index bs) true k = membership (index bs.dropLast) false k := by
  rcases splitLast bs with rfl|⟨older,b,rfl⟩
  · rfl
  · rw [List.length_append,List.length_singleton] at fit
    rw [List.dropLast_concat,read_tip older b k true fit,read older k (by omega)]
    rfl

theorem append_fresh (bs : List Block) (n : UInt64) (height : n.toNat = bs.length+1) (k : Hash) :
    earlier (index bs) n k = false ↔ Fresh bs k := by
  have fit : bs.length < 2^64 := by have := n.toNat_lt; omega
  rw [← missing bs k fit,earlier,read bs k fit]
  cases hit : (rows bs.reverse).lookup k with
  | none => simp
  | some v =>
    have lt := row_bound hit
    rw [List.length_reverse] at lt
    have below : v < n := by rw [UInt64.lt_iff_toNat_lt]; omega
    simp [below]

theorem replace_fresh (bs : List Block) (b : Block) (n : UInt64)
    (height : n.toNat = bs.length+1) (k : Hash) :
    earlier (index (bs ++ [b])) n k = false ↔ k ∈ keys b ∨ Fresh bs k := by
  have fit : bs.length + 1 < 2^64 := by rw [← height]; exact n.toNat_lt
  have eq : (bs.length + 1).toUInt64 = n := by rw [← height,Nat.toUInt64,UInt64.ofNat_toNat]
  rw [earlier,read_tip bs b k false fit,eq,← append_fresh bs n height k,earlier,
      read bs k (by omega)]
  by_cases mem : k ∈ keys b <;> simp [mem]

end Fastpq.Security.LedgerHistory
