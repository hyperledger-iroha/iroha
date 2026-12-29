import FastpqFundedOrder

/-! Scale selection in `execution_effect/funded_preparation.rs::asset_states`.
Each item pairs a complete definition and incarnation name with the
maximum scale of the effect's five quantities (zero for retirement).
The byte order below gives one canonical grouping. The maximum depends
only on which occurrences share the same complete name.
TODO: connect the original borrowed typed assets and their derived Ord
implementation to the projected input rows. -/
namespace Fastpq.Security.FundedScales
open NoritoProof (Bytes)
set_option maxHeartbeats 1200000
set_option maxRecDepth 8192

abbrev Item := Bytes × Fin 29

def sort (xs : List Item) := xs.mergeSort fun x y => decide (x.1 ≤ y.1)

def larger (a b : Fin 29) := if a ≤ b then b else a

def combine (x y : Item) : Item := (x.1,larger x.2 y.2)

/-- The last retained state is still open until the asset changes. -/
def merge (x : Item) : List Item → List Item
  | [] => [x]
  | y :: ys => if x.1 = y.1 then merge (combine x y) ys else x :: merge y ys

def compact : List Item → List Item
  | [] => []
  | x :: xs => merge x xs

def table (xs : List Item) := compact (sort xs)
def scale (xs : List Item) (key : Bytes) : Fin 29 := ((table xs).lookup key).getD 0

def Sorted (xs : List Item) := xs.Pairwise fun x y => x.1 ≤ y.1
def Strict (xs : List Item) := xs.Pairwise fun x y => x.1 ≤ y.1 ∧ x.1 ≠ y.1
def Separate (xs : List Item) := xs.Pairwise fun x y => x.1 ≠ y.1

theorem sorted (xs : List Item) : Sorted (sort xs) := by
  have h := List.pairwise_mergeSort (le := fun x y : Item => decide (x.1 ≤ y.1))
    (by intro a b c ab bc
        exact decide_eq_true (Std.le_trans (of_decide_eq_true ab) (of_decide_eq_true bc)))
    (by intro a b
        simp only [Bool.or_eq_true,decide_eq_true_eq]
        exact Std.le_total) xs
  simpa only [Sorted,sort,decide_eq_true_eq] using h

theorem sorted_mem {x : Item} {xs} : x ∈ sort xs ↔ x ∈ xs := List.mem_mergeSort

private theorem picked {x y : Item} (same : x.1 = y.1) :
    combine x y = x ∨ combine x y = y := by
  unfold combine larger
  split
  · right; simp [same]
  · left; rfl

private theorem subset (x : Item) (xs : List Item) : merge x xs ⊆ x :: xs := by
  induction xs generalizing x with
  | nil => exact List.Subset.refl _
  | cons y ys ih =>
    rw [merge]
    split
    · rename_i same
      intro z hz
      rcases List.mem_cons.mp (ih (combine x y) hz) with rfl|tail
      · rcases picked same with h|h <;> simp [h]
      · simp [tail]
    · exact List.cons_subset_cons _ (ih y)

private theorem upper (x : Item) (xs : List Item) :
    ∀ z ∈ x :: xs, ∃ v, (z.1,v) ∈ merge x xs ∧ z.2 ≤ v := by
  induction xs generalizing x with
  | nil =>
    intro z hz
    obtain rfl := List.mem_singleton.mp hz
    exact ⟨_,by simp [merge],Std.le_refl _⟩
  | cons y ys ih =>
    intro z hz
    rw [merge]
    split
    · rename_i same
      obtain ⟨v,m,bound⟩ := ih (combine x y) _ List.mem_cons_self
      change larger x.2 y.2 ≤ v at bound
      unfold larger at bound
      rcases List.mem_cons.mp hz with rfl|t
      · exact ⟨_,m,by split at bound <;> omega⟩
      rcases List.mem_cons.mp t with rfl|u
      · exact ⟨v,by rw [← same]; exact m,by split at bound <;> omega⟩
      · exact ih (combine x y) z (List.mem_cons_of_mem _ u)
    · rcases List.mem_cons.mp hz with rfl|tail
      · exact ⟨_,List.mem_cons_self,Std.le_refl _⟩
      obtain ⟨v,m,h⟩ := ih y z tail
      exact ⟨_,List.mem_cons_of_mem _ m,h⟩

private theorem strict_merge (x : Item) (xs : List Item) (h : Sorted (x :: xs)) :
    Strict (merge x xs) := by
  induction xs generalizing x with
  | nil => simp [merge,Strict]
  | cons y ys ih =>
    obtain ⟨first,rest⟩ := List.pairwise_cons.mp h
    obtain ⟨second,tail⟩ := List.pairwise_cons.mp rest
    rw [merge]
    split
    · exact ih _ (List.pairwise_cons.mpr
        ⟨fun z hz => first z (List.mem_cons_of_mem _ hz),tail⟩)
    · rename_i ne
      refine List.pairwise_cons.mpr ⟨?_,ih y rest⟩
      intro z hz
      have old := subset y ys hz
      refine ⟨first z old,?_⟩
      rcases List.mem_cons.mp old with rfl|m
      · exact ne
      · intro eq
        exact ne (Std.le_antisymm (first _ List.mem_cons_self) (eq.symm ▸ second _ m))

theorem strict (xs : List Item) : Strict (table xs) := by
  have h := sorted xs
  unfold table
  cases e : sort xs with
  | nil => simp [compact,Strict]
  | cons x tail => exact strict_merge _ _ (e ▸ h)

theorem separate (xs : List Item) : Separate (table xs) :=
  (strict xs).imp fun h => h.2

theorem member {xs key s} (h : (key,s) ∈ compact xs) : (key,s) ∈ xs := by
  cases xs with
  | nil => simp [compact] at h
  | cons x xs => exact subset x xs h

theorem dominates {xs : List Item} {key s} (h : (key,s) ∈ xs) :
    ∃ v, (key,v) ∈ compact xs ∧ s ≤ v := by
  cases xs with
  | nil => contradiction
  | cons x xs => exact upper x xs _ h

theorem read {xs : List Item} {key s} (separated : Separate xs) (hit : (key,s) ∈ xs) :
    xs.lookup key = some s := by
  induction xs with
  | nil => contradiction
  | cons x xs ih =>
    obtain ⟨ne,rest⟩ := List.pairwise_cons.mp separated
    rcases List.mem_cons.mp hit with rfl|tail
    · simp
    · obtain ⟨a,b⟩ := x
      have diff : key ≠ a := Ne.symm (ne _ tail)
      simp [List.lookup_cons,show (key == a) = false by simpa using diff,ih rest tail]

theorem find {xs : List Item} {key s} (hit : xs.lookup key = some s) :
    (key,s) ∈ xs := by
  obtain ⟨u,v,eq,_⟩ := List.lookup_eq_some_iff.mp hit
  simp [eq]

theorem covers {xs key s} (hit : (key,s) ∈ xs) : s ≤ scale xs key := by
  obtain ⟨v,h,le⟩ := dominates (sorted_mem.mpr hit)
  rw [scale,read (separate xs) h]
  exact le

theorem least {xs key s} (bound : ∀ v, (key,v) ∈ xs → v ≤ s) : scale xs key ≤ s := by
  unfold scale
  cases h : (table xs).lookup key with
  | none => exact Fin.zero_le _
  | some v => exact bound v (sorted_mem.mp (member (find h)))

theorem occurs {xs key s} (hit : (key,s) ∈ xs) : (key,scale xs key) ∈ xs := by
  obtain ⟨v,h,_⟩ := dominates (sorted_mem.mpr hit)
  rw [scale,read (separate xs) h]
  exact sorted_mem.mp (member h)

theorem default_zero {xs key} (miss : ∀ v, (key,v) ∉ xs) : scale xs key = 0 :=
  Std.le_antisymm (least (fun v h => False.elim (miss v h))) (Fin.zero_le _)

/-- Within any other sorted grouping, equal names have the same maximum.
This covers a typed sort whose order between different assets can differ
from the order of their serialized bytes. -/
theorem grouped {xs ys : List Item} (same : ∀ x, x ∈ xs ↔ x ∈ ys)
    (groups : Separate (compact ys)) (key : Bytes) :
    ((compact ys).lookup key).getD 0 = scale xs key := by
  apply Std.le_antisymm
  · cases h : (compact ys).lookup key with
    | none => exact Fin.zero_le _
    | some v => exact covers ((same _).mpr (member (find h)))
  apply least
  intro v hit
  obtain ⟨w,m,le⟩ := dominates ((same _).mp hit)
  rw [read groups m]
  exact le

theorem permuted {xs ys : List Item} (p : xs.Perm ys) (key : Bytes) :
    scale xs key = scale ys key :=
  Std.le_antisymm
    (least (fun _ h => covers (p.mem_iff.mp h)))
    (least (fun _ h => covers (p.mem_iff.mpr h)))

end Fastpq.Security.FundedScales
