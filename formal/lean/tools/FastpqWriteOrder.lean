import FastpqFundedTape

/-! Core keeps writes in business order. The separate `key_order` index
puts all occurrences of a key together, breaking ties by the position of
the original write. A rank represents the Rust key comparison on the
keys present in this plan, so distinct keys have distinct ranks and
equal keys have equal ranks. The proof applies to every sorted permutation
of the indices, including an unstable sort. It starts after reservation,
when the number of cloned rows agrees with the reserved port count. -/
-- Rust: crates/iroha_core/src/state/fastpq_quantity_write_plan.rs::pub(super) fn from_inputs<'a, I>(
-- Rust: crates/iroha_core/src/state/fastpq_quantity_write_plan.rs::pub(super) fn ordered_projections(
-- Rust: crates/iroha_core/src/state/fastpq_quantity_write_plan.rs::pub(super) fn order_supply_before_complete_removal(
namespace Fastpq.Security.WriteOrder

variable {n : Nat} {α : Type}

/-- Non-strict order corresponding to `key.cmp(...).then(index.cmp(...))`. -/
def cmp (key : Fin n → Nat) (i j : Fin n) :=
  decide (key i < key j ∨ (key i = key j ∧ i.val ≤ j.val))

private theorem trans (key : Fin n → Nat) (i j k : Fin n)
    (a : cmp key i j) (b : cmp key j k) : cmp key i k := by
  simp only [cmp,decide_eq_true_eq] at *
  omega

private theorem total (key : Fin n → Nat) (i j : Fin n) : cmp key i j || cmp key j i := by
  simp only [cmp,Bool.or_eq_true,decide_eq_true_eq]
  omega

/-- A successful implementation of the index sort must retain every
position exactly once and respect the comparison of indexed rows. -/
structure Sorted (key : Fin n → Nat) (order : List (Fin n)) : Prop where
  perm : order.Perm (List.finRange n)
  pairs : order.Pairwise (fun i j => cmp key i j = true)

/-- The two-port path chooses `[1,0]` exactly for a descending pair.
Longer lists use a reference sort to produce an inhabitant of `Sorted`. -/
def indices : {size : Nat} → (Fin size → Nat) → List (Fin size)
  | 0, _ => []
  | 1, _ => [0]
  | 2, key => if key 1 < key 0 then [1,0] else [0,1]
  | m+3, key => (List.finRange (m+3)).mergeSort (cmp key)

theorem valid (key : Fin n → Nat) : Sorted key (indices key) := by
  match n with
  | 0 => exact ⟨.refl _,.nil⟩
  | 1 => exact ⟨.refl _,by simp [indices]⟩
  | 2 =>
    rw [indices]
    split
    · next lt =>
      exact ⟨.swap ..,by simp [cmp,lt]⟩
    · next ge =>
      refine ⟨.refl _,?_⟩
      simp [cmp]
      omega
  | m+3 =>
    exact ⟨List.mergeSort_perm _ _,List.pairwise_mergeSort (trans key) (total key) _⟩

/-- There is no remaining freedom to permute equal keys. -/
theorem unique {key : Fin n → Nat} {out : List (Fin n)}
    (ok : Sorted key out) : out = indices key := by
  have plan := valid key
  refine List.Perm.eq_of_pairwise ?_ ok.pairs plan.pairs (ok.perm.trans plan.perm.symm)
  intro i j _ _ a b
  simp only [cmp,decide_eq_true_eq] at a b
  omega

private theorem increasing (n : Nat) :
    (List.finRange n).Pairwise (fun i j => i.val ≤ j.val) := by
  apply List.pairwise_iff_getElem.mpr
  intro i j hi hj lt
  rw [List.getElem_finRange,List.getElem_finRange]
  exact Nat.le_of_lt lt

/-- Each key selects the same ordered list of positions before and
after sorting. This also covers repeated writes with identical values. -/
theorem occurrences {key : Fin n → Nat} {out : List (Fin n)}
    (ok : Sorted key out) (k : Nat) :
    (out.filter fun i => decide (key i = k)) =
      ((List.finRange n).filter fun i => decide (key i = k)) := by
  let p := fun i => decide (key i = k)
  refine List.Perm.eq_of_pairwise (fun _ _ _ _ a b => Fin.ext (Nat.le_antisymm a b)) ?_
    ((increasing n).filter p) (ok.perm.filter p)
  apply List.pairwise_filter.mpr
  refine ok.pairs.imp ?_
  intro i j h a b
  simp only [cmp,decide_eq_true_eq] at h a b
  omega

def keyOrder (rank : α → Nat) (xs : List α) :=
  indices (fun i : Fin xs.length => rank (xs.get i))

def ordered (rank : α → Nat) (xs : List α) : List α := (keyOrder rank xs).map xs.get

theorem projection (rank : α → Nat) (xs : List α) {out : List (Fin xs.length)}
    (ok : Sorted (fun i => rank (xs.get i)) out) :
    out.map xs.get = ordered rank xs := by
  rw [unique ok]
  rfl

/-- Only comparisons between rows actually present in the plan matter. -/
theorem comparison {rank other : α → Nat} {xs : List α}
    (eq : ∀ x ∈ xs, ∀ y ∈ xs, rank x ≤ rank y ↔ other x ≤ other y) :
    keyOrder rank xs = keyOrder other xs := by
  have h := valid (fun i : Fin xs.length => rank (xs.get i))
  apply unique (key := fun i : Fin xs.length => other (xs.get i))
  refine ⟨h.perm,h.pairs.imp ?_⟩
  intro i j le
  have forward := eq (xs.get i) (List.get_mem ..) (xs.get j) (List.get_mem ..)
  have backward := eq (xs.get j) (List.get_mem ..) (xs.get i) (List.get_mem ..)
  simp only [cmp,decide_eq_true_eq] at le ⊢
  omega

/-- The physical indices in the sorted plan form a permutation of `0..ports`. -/
theorem positions (rank : α → Nat) (xs : List α) :
    ((keyOrder rank xs).map Fin.val).Perm (List.range xs.length) := by
  have h := (valid (fun i : Fin xs.length => rank (xs.get i))).perm.map Fin.val
  refine h.trans (List.Perm.of_eq ?_)
  apply List.ext_getElem
  · simp
  · intro i hi hj
    rw [List.getElem_map,List.getElem_finRange,List.getElem_range]
    rfl

/-- The successful complete-removal branch swaps both writes and both
indices. The balance key sorts strictly before the supply key. -/
theorem supply_first {rank : α → Nat} {balance supply : α}
    (lt : rank balance < rank supply) :
    keyOrder rank [balance,supply] = [0,1] ∧
    keyOrder rank [supply,balance] = [1,0] ∧
    ordered rank [supply,balance] = ordered rank [balance,supply] := by
  have orig : keyOrder rank [balance,supply] = [0,1] := by
    change (if rank supply < rank balance then [1,0] else [0,1]) = _
    simp [Nat.not_lt_of_ge (Nat.le_of_lt lt)]
  have swapped : keyOrder rank [supply,balance] = [1,0] := by
    change (if rank balance < rank supply then [1,0] else [0,1]) = _
    simp [lt]
  refine ⟨orig,swapped,?_⟩
  rw [ordered,ordered,orig,swapped]
  rfl

theorem sorted (rank : α → Nat) (xs : List α) :
    (ordered rank xs).Pairwise (fun a b => rank a ≤ rank b) := by
  have h := valid (fun i : Fin xs.length => rank (xs.get i))
  apply List.pairwise_map.mpr
  refine h.pairs.imp ?_
  intro i j cmpOk
  simp only [cmp,decide_eq_true_eq] at cmpOk
  omega

private theorem original (xs : List α) :
    (List.finRange xs.length).map xs.get = xs := by
  apply List.ext_getElem
  · simp
  · intro i hi hj
    rw [List.getElem_map,List.getElem_finRange]
    rfl

theorem permutation (rank : α → Nat) (xs : List α) : (ordered rank xs).Perm xs :=
  ((valid (fun i : Fin xs.length => rank (xs.get i))).perm.map xs.get).trans
    (List.Perm.of_eq (original xs))

theorem subsequence (rank : α → Nat) (xs : List α) (k : Nat) :
    ((ordered rank xs).filter fun x => decide (rank x = k)) =
      xs.filter fun x => decide (rank x = k) := by
  have h := occurrences (valid (fun i : Fin xs.length => rank (xs.get i))) k
  rw [ordered,List.filter_map]
  refine (congrArg (List.map xs.get) h).trans ?_
  let p := fun x => decide (rank x = k)
  exact (List.filter_map (f := xs.get) (p := p) (l := List.finRange xs.length)).symm.trans
    (congrArg (List.filter p) (original xs))

/-- Between two occurrences of a key every intervening row has that key. -/
theorem contiguous {rank : α → Nat} {xs left middle right : List α} {a b : α}
    (cut : ordered rank xs = left ++ a :: (middle ++ b :: right))
    (same : rank a = rank b) : ∀ x ∈ middle, rank x = rank a := by
  have h := sorted rank xs
  rw [cut,List.pairwise_append] at h
  obtain ⟨lower,tail⟩ := List.pairwise_cons.mp h.2.1
  intro x hx
  have lo := lower x (List.mem_append_left _ hx)
  have hi := (List.pairwise_append.mp tail).2.2 x hx b List.mem_cons_self
  omega

end Fastpq.Security.WriteOrder
