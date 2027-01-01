import Fastpq.Security.SourceAdmission

/-! Archive admission after source binding. A successful scan authenticates
each selected tape once, by its digest or, for a small payment tape, by the
earlier comparison of its leaf and its replayed commitment with one journal
row. Later readers use the same frozen map and source.
The pool labels represent allocation identities. The partial digest function
models the original tape codec, including encoding failures. -/

-- Rust: crates/iroha_core/src/state/fastpq_quantity_capture/commitment_journal/finalized_source/witness.rs::pub(crate) fn admit_quantity_archive(
-- Rust: crates/iroha_core/src/state/fastpq_quantity_capture/commitment_journal/finalized_source/witness.rs::fn verify_archive_rows(
-- Rust: crates/iroha_core/src/state/fastpq_quantity_capture/commitment_journal/finalized_source/witness.rs::pub(crate) fn entry(
-- Rust: crates/iroha_core/src/state/fastpq_quantity_capture/commitment_journal/finalized_source/witness/original_rows.rs::pub(super) fn checked_entry(
-- Rust: crates/iroha_core/src/state/fastpq_quantity_capture/commitment_journal/finalized_source/witness/original_rows.rs::fn reusable(
-- Rust: crates/iroha_core/src/state/fastpq_quantity_capture/commitment_journal/finalized_source/witness/original_rows.rs::pub(super) fn begin(
-- Rust: crates/iroha_core/src/state/fastpq_quantity_capture/commitment_journal/finalized_source/witness/original_rows.rs::pub(super) fn finish(self)
-- Rust: crates/iroha_core/src/state/fastpq_quantity_capture/commitment_journal/finalized_source.rs::fn matches_original(
-- Rust: crates/iroha_core/src/state/fastpq_quantity_capture/commitment_journal/finalized_source.rs::fn verify_leaves(
-- Rust: crates/iroha_core/src/state/fastpq_quantity_capture/source_census.rs::fn entry_seal(
-- Rust: crates/iroha_core/src/state/fastpq_quantity_capture/source_census.rs::fn measured_replay(
-- Rust: crates/iroha_core/src/state/fastpq_quantity_capture/source_census.rs::pub(super) fn retained_archive_for_work(
-- Rust: crates/iroha_core/src/state/fastpq_quantity_archive.rs::pub(super) fn rows(
-- Rust: crates/iroha_data_model/src/fastpq/execution_effect.rs::pub fn execution_effects_digest_v1(

namespace Fastpq.Security.CapturedArchive
open SourceAdmission
set_option maxHeartbeats 1000000
set_option maxRecDepth 8192

deriving instance DecidableEq for SourceAdmission.Leaf
deriving instance DecidableEq for SourceAdmission.Tape

variable {A : Type}

abbrev Rows (A : Type) := List (Hash × Tape A)

structure Archive (A : Type) where
  complete : Bool
  leaves : List Leaf
  inventory : List Entry
  pool : Nat
  rows : Option (Nat × Rows A)
  digest : Tape A → Option Hash

/-- Rust slice binary search. The candidate interval is nonempty. On odd
sizes both branches retain the larger half, even after a greater comparison.
Every midpoint and the final base are within the original slice. -/
def locate (rows : Rows A) (key : Hash) (base size : Nat)
    (live : 0 < size) (bound : base + size ≤ rows.length) : Fin rows.length :=
  if more : 1 < size then
    let half := size / 2
    let mid := base + half
    have hm : mid < rows.length := by unfold mid half; omega
    let next := if key.toList < rows[mid].1.toList then base else mid
    have room : next + (size - half) ≤ rows.length := by
      unfold next mid half
      split <;> omega
    locate rows key next (size - half) (by unfold half; omega) room
  else
    ⟨base, by omega⟩
termination_by size
decreasing_by omega

/-- Only the successful row is observed by both Rust callers. -/
def search (rows : Rows A) (key : Hash) : Option (Tape A) :=
  if live : 0 < rows.length then
    let index := locate rows key 0 rows.length live (by omega)
    let row := rows[index.val]
    if row.1 = key then some row.2 else none
  else none

/-- No ordering or uniqueness hypothesis is necessary for this direction. -/
theorem search_mem (rows : Rows A) (key : Hash) (t : Tape A)
    (found : search rows key = some t) : (key,t) ∈ rows := by
  unfold search at found
  split at found
  · dsimp only at found
    split at found
    · rename_i eq
      exact List.mem_iff_getElem.mpr ⟨_, _, Prod.ext eq (Option.some.inj found)⟩
    · contradiction
  · contradiction

/-- Keys in the completed archive are strictly increasing in the byte
order of the underlying hash arrays. -/
def Ordered (rows : Rows A) : Prop :=
  rows.Pairwise fun x y => x.1.toList < y.1.toList

theorem locate_index (rows : Rows A) (sorted : Ordered rows) (i : Nat)
    (hi : i < rows.length) (base size : Nat) (live : 0 < size)
    (bound : base + size ≤ rows.length) (left : base ≤ i) (right : i < base + size) :
    (locate rows rows[i].1 base size live bound).val = i := by
  rw [locate]
  split
  · have hm : base + size / 2 < rows.length := by omega
    have cmp : rows[i].1.toList < rows[base + size / 2].1.toList ↔ i < base + size / 2 := by
      have ordered := List.pairwise_iff_getElem.mp sorted
      constructor
      · intro h
        by_cases eq : i = base + size / 2
        · subst i
          exact False.elim (List.lt_irrefl _ h)
        by_cases lt : i < base + size / 2
        · exact lt
        exact False.elim (List.lt_asymm h (ordered _ _ hm hi (by omega)))
      · exact ordered _ _ hi hm
    dsimp only
    apply locate_index rows sorted i hi
    · split <;> rename_i h <;> rw [cmp] at h <;> omega
    · split <;> rename_i h <;> rw [cmp] at h <;> omega
  · simp only
    omega
termination_by size
decreasing_by omega

theorem search_iff (rows : Rows A) (sorted : Ordered rows) (key : Hash) (t : Tape A) :
    search rows key = some t ↔ (key,t) ∈ rows := by
  refine ⟨search_mem rows key t, ?_⟩
  intro h
  obtain ⟨i, hi, eq⟩ := List.mem_iff_getElem.mp h
  have live : 0 < rows.length := by omega
  have hit := locate_index rows sorted i hi 0 rows.length live (by omega) (by omega) (by omega)
  rw [eq] at hit
  simp [search,live,hit,eq]

/-- The two fallible usize conversions in checked_entry on the captured
64-bit target. -/
def usize (n : UInt32) : Option Nat :=
  if n.toNat < 2^64 then some n.toNat else none

theorem usize_eq (n : UInt32) : usize n = some n.toNat := by
  have small := n.toNat_lt
  have fits : n.toNat < 2^64 := by omega
  simp [usize,fits]

/-- Read the selected tape without rerunning the inventory and digest checks.
The source pool is retained unchanged by the containing archive. -/
def entry (archive : Archive A) (i : Nat) : Option (Leaf × Tape A) :=
  archive.leaves[i]?.bind fun leaf =>
    archive.rows.bind fun frozen =>
      (search frozen.2 leaf.entry.hash).bind fun t => some (leaf,t)

theorem entry_iff (archive : Archive A) (i : Nat) (leaf : Leaf) (t : Tape A) :
    entry archive i = some (leaf,t) ↔ archive.leaves[i]? = some leaf ∧
      ∃ frozen, archive.rows = some frozen ∧ search frozen.2 leaf.entry.hash = some t := by
  simp only [entry,Option.bind_eq_some_iff,Option.some.injEq,Prod.mk.injEq]
  constructor
  · rintro ⟨l,hl,f,hf,t',ht,rfl,rfl⟩
    exact ⟨hl,f,hf,ht⟩
  · rintro ⟨hl,f,hf,ht⟩
    exact ⟨leaf,hl,f,hf,t,ht,rfl,rfl⟩

/-- The inventory entry supplies the expected context, independently of
the effect data. A failed digest is distinct from every leaf digest. -/
def valid (archive : Archive A) (leaf : Leaf) (t : Tape A) : Bool :=
  decide (t.source = leaf.source) &&
    decide ((usize leaf.entryIndex).bind (fun i => archive.inventory[i]?) = some t.entry) &&
    decide (usize leaf.count = some t.effects.length) &&
    decide (archive.digest t = some leaf.digest)

def checkedEntry (archive : Archive A) (i : Nat) : Option (Leaf × Tape A) :=
  if archive.rows.map Prod.fst = some archive.pool then
    (entry archive i).filter fun p => valid archive p.1 p.2
  else none

theorem checked_iff (archive : Archive A) (i : Nat) (leaf : Leaf) (t : Tape A) :
    checkedEntry archive i = some (leaf,t) ↔
      entry archive i = some (leaf,t) ∧ archive.rows.map Prod.fst = some archive.pool ∧
      archive.inventory[leaf.entryIndex.toNat]? = some t.entry ∧ t.source = leaf.source ∧
      leaf.count.toNat = t.effects.length ∧ archive.digest t = some leaf.digest := by
  by_cases pool : archive.rows.map Prod.fst = some archive.pool
  · simp [checkedEntry,pool,valid,usize_eq,and_assoc,and_left_comm,and_comm]
  · simp [checkedEntry,pool]

/-- The checks that run on every read. Only the digest can come from the join. -/
def placed (archive : Archive A) (leaf : Leaf) (t : Tape A) : Bool :=
  decide (t.source = leaf.source) &&
    decide ((usize leaf.entryIndex).bind (fun i => archive.inventory[i]?) = some t.entry) &&
    decide (usize leaf.count = some t.effects.length)

theorem valid_split (archive : Archive A) (leaf : Leaf) (t : Tape A) :
    valid archive leaf t =
      (placed archive leaf t && decide (archive.digest t = some leaf.digest)) := rfl

/-- The Rust read. `reuse` selects the small payment rows. -/
def reusedEntry (archive : Archive A) (reuse : Tape A → Bool) (i : Nat) : Option (Leaf × Tape A) :=
  if archive.rows.map Prod.fst = some archive.pool then
    (entry archive i).filter fun p => placed archive p.1 p.2 &&
      (reuse p.2 || decide (archive.digest p.2 = some p.1.digest))
  else none

def Paired (archive : Archive A) (reuse : Tape A → Bool) : Prop :=
  ∀ i leaf t, entry archive i = some (leaf,t) → reuse t = true →
    archive.digest t = some leaf.digest

theorem reused_eq (archive : Archive A) (reuse : Tape A → Bool)
    (paired : Paired archive reuse) (i : Nat) :
    reusedEntry archive reuse i = checkedEntry archive i := by
  unfold reusedEntry checkedEntry
  split
  · cases found : entry archive i with
    | none => rfl
    | some p =>
      obtain ⟨leaf,t⟩ := p
      cases skip : reuse t
      · simp [Option.filter, valid_split, skip]
      · simp [Option.filter, valid_split, skip, paired i leaf t found skip]
  · rfl

/-- What `CheckedSource` establishes under one State borrow: both sides were
compared with the same journal row before either owner was frozen. -/
structure Joined {C : Type} (archive : Archive A) (journal : Hash → Option C)
    (replay : Tape A → Option C) (finish : C → Option Hash) : Prop where
  digest : ∀ t, archive.digest t = (replay t).bind finish
  leaves : ∀ leaf ∈ archive.leaves, (journal leaf.entry.hash).bind finish = some leaf.digest
  rows : ∀ p rows, archive.rows = some (p,rows) → ∀ k t, (k,t) ∈ rows →
    ∃ c, replay t = some c ∧ journal k = some c

theorem Joined.paired {C : Type} {archive : Archive A} {journal : Hash → Option C}
    {replay : Tape A → Option C} {finish : C → Option Hash}
    (j : Joined archive journal replay finish) (reuse : Tape A → Bool) :
    Paired archive reuse := by
  intro i leaf t found _
  obtain ⟨atLeaf,⟨p,rows⟩,held,hit⟩ := (entry_iff ..).mp found
  obtain ⟨c,tape,row⟩ := j.rows p rows held _ _ (search_mem _ _ _ hit)
  have expected := j.leaves leaf (List.mem_iff_getElem?.mpr ⟨i,atLeaf⟩)
  rw [j.digest t, tape, ← expected, row]

/-- Check all leaves in statement order. -/
def scan (archive : Archive A) : Bool :=
  (List.range archive.leaves.length).all fun i => (checkedEntry archive i).isSome

/-- 'eligible' collects the caller-side pool and unmetered encoding guards.
A failed worker guard or row causes the original caller to repeat the scan.
We observe only success, without modeling the scheduling of Rayon workers. -/
def verifyRows (archive : Archive A) (eligible : Bool) (unmetered : Nat → Bool) : Bool :=
  if archive.leaves.length ≥ 8192 && eligible &&
      (List.range archive.leaves.length).all
        (fun i => unmetered i && (checkedEntry archive i).isSome) then
    true
  else scan archive

theorem verifyRows_eq (archive : Archive A) (eligible : Bool) (unmetered : Nat → Bool) :
    verifyRows archive eligible unmetered = scan archive := by
  unfold verifyRows
  split
  · rename_i passed
    simp only [Bool.and_eq_true,List.all_eq_true] at passed
    exact (List.all_eq_true.mpr fun i hi => (passed.2 i hi).2).symm
  · rfl

/-- The Rust caller checks coverage even on the empty path. An empty
source needs no retained rows. -/
def admit (archive : Archive A) : Bool :=
  archive.complete &&
    (archive.leaves.isEmpty || (archive.rows.isSome && scan archive))

theorem admit_iff (archive : Archive A) :
    admit archive = true ↔ archive.complete = true ∧
      ∀ i, i < archive.leaves.length → ∃ leaf t, checkedEntry archive i = some (leaf,t) := by
  have all : scan archive = true ↔
      ∀ i, i < archive.leaves.length → ∃ leaf t, checkedEntry archive i = some (leaf,t) := by
    simp only [scan,List.all_eq_true,List.mem_range,Option.isSome_iff_exists,Prod.exists]
  rw [← all]
  unfold admit
  rw [Bool.and_eq_true,Bool.or_eq_true,Bool.and_eq_true]
  refine and_congr_right fun _ => ?_
  constructor
  · rintro (empty | ⟨_,pass⟩)
    · simp [scan,List.isEmpty_iff.mp empty]
    · exact pass
  · intro pass
    by_cases empty : archive.leaves = []
    · exact Or.inl (by simp [empty])
    · have pos : 0 < archive.leaves.length := List.length_pos_iff.mpr empty
      obtain ⟨leaf,t,h⟩ := all.mp pass 0 pos
      obtain ⟨_,f,hf,_⟩ := (entry_iff archive 0 leaf t).mp ((checked_iff archive 0 leaf t).mp h).1
      exact Or.inr ⟨by simp [hf],pass⟩

/-- After admission, the immutable reader and a fresh checked read agree
at every position. Both return none outside the statement range. -/
theorem reuse_eq (archive : Archive A) (admitted : admit archive = true) (i : Nat) :
    entry archive i = checkedEntry archive i := by
  by_cases inside : i < archive.leaves.length
  · obtain ⟨leaf,t,h⟩ := ((admit_iff archive).mp admitted).2 i inside
    exact ((checked_iff archive i leaf t).mp h).1.trans h.symm
  · have absent := List.getElem?_eq_none (l := archive.leaves) (Nat.le_of_not_lt inside)
    have missing : entry archive i = none := by simp [entry,absent]
    unfold checkedEntry
    split <;> simp [missing]

/-- A characterization in terms of row membership and the retained
inventory, independent of the binary search implementation. -/
def Original (archive : Archive A) (leaf : Leaf) (t : Tape A) : Prop :=
  (∃ rows, archive.rows = some (archive.pool,rows) ∧ (leaf.entry.hash,t) ∈ rows) ∧
  archive.inventory[leaf.entryIndex.toNat]? = some t.entry ∧ t.source = leaf.source ∧
  leaf.count.toNat = t.effects.length ∧ archive.digest t = some leaf.digest

theorem checked_original (archive : Archive A) (i : Nat) (leaf : Leaf) (t : Tape A)
    (checked : checkedEntry archive i = some (leaf,t)) :
    archive.leaves[i]? = some leaf ∧ Original archive leaf t := by
  obtain ⟨selected,same,facts⟩ := (checked_iff archive i leaf t).mp checked
  obtain ⟨atLeaf,⟨pool,rows⟩,atRows,found⟩ := (entry_iff archive i leaf t).mp selected
  simp [atRows] at same
  subst pool
  exact ⟨atLeaf,⟨rows,atRows,search_mem rows leaf.entry.hash t found⟩,facts⟩

/-- For a key-ordered frozen map, coverage and the existence of each
required original tape characterize admission, including the empty case. -/
theorem admit_ordered_iff (archive : Archive A)
    (ordered : ∀ p rows, archive.rows = some (p,rows) → Ordered rows) :
    admit archive = true ↔ archive.complete = true ∧
      ∀ leaf ∈ archive.leaves, ∃ t, Original archive leaf t := by
  rw [admit_iff]
  refine and_congr_right fun _ => ?_
  constructor
  · intro all leaf mem
    obtain ⟨i,hi,eq⟩ := List.mem_iff_getElem.mp mem
    obtain ⟨l,t,pass⟩ := all i hi
    obtain ⟨hl,original⟩ := checked_original archive i l t pass
    rw [List.getElem?_eq_getElem hi,eq] at hl
    exact ⟨t, (Option.some.inj hl).symm ▸ original⟩
  · intro all i hi
    obtain ⟨t,⟨rows,atRows,mem⟩,facts⟩ := all _ (List.getElem_mem hi)
    have found := (search_iff rows (ordered _ _ atRows) _ t).mpr mem
    have hit := (entry_iff archive i archive.leaves[i] t).mpr
      ⟨List.getElem?_eq_getElem hi,_,atRows,found⟩
    exact ⟨_,t,(checked_iff archive i archive.leaves[i] t).mpr ⟨hit,by simp [atRows],facts⟩⟩

/-- Relate the supplied leaf and tape to an immutable selection. Equality
is used only to compare these observations with the returned pair. -/
def check [DecidableEq A] (archive : Archive A) (i : Nat) (leaf : Leaf) (t : Tape A) : Bool :=
  admit archive && decide (entry archive i = some (leaf,t))

theorem check_iff [DecidableEq A] (archive : Archive A) (i : Nat) (leaf : Leaf) (t : Tape A) :
    check archive i leaf t = true ↔ admit archive = true ∧ entry archive i = some (leaf,t) := by
  simp [check]

theorem check_spec [DecidableEq A] (archive : Archive A) (i : Nat) (leaf : Leaf) (t : Tape A)
    (pass : check archive i leaf t = true) :
    archive.complete = true ∧ archive.leaves[i]? = some leaf ∧
    (∃ rows, archive.rows = some (archive.pool,rows) ∧ (leaf.entry.hash,t) ∈ rows) ∧
    archive.inventory[leaf.entryIndex.toNat]? = some t.entry ∧ t.source = leaf.source ∧
    leaf.count.toNat = t.effects.length ∧ archive.digest t = some leaf.digest := by
  obtain ⟨admitted,selected⟩ := (check_iff archive i leaf t).mp pass
  rw [reuse_eq archive admitted i] at selected
  exact ⟨((admit_iff archive).mp admitted).1,checked_original archive i leaf t selected⟩

/-- Every admitted leaf has a selected original tape. This includes the
last position and makes no assumption about the success of the lookup. -/
theorem check_all [DecidableEq A] (archive : Archive A) (admitted : admit archive = true)
    (i : Nat) (leaf : Leaf) (atLeaf : archive.leaves[i]? = some leaf) :
    ∃ t, check archive i leaf t = true := by
  have inside := (List.getElem?_eq_some_iff.mp atLeaf).choose
  obtain ⟨l,t,h⟩ := ((admit_iff archive).mp admitted).2 i inside
  rw [← reuse_eq archive admitted i] at h
  have same := Option.some.inj (((entry_iff archive i l t).mp h).1.symm.trans atLeaf)
  subst l
  exact ⟨t,(check_iff archive i leaf t).mpr ⟨admitted,h⟩⟩

end Fastpq.Security.CapturedArchive
