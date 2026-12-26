import Fastpq.Security.CompressedCell
import Fastpq.Security.Records

/-! Appendix C.3. Decompress the distinct addresses checked by one
classical transcript. Other table cells and all workspace coordinates
are fixed in this summand. The selected functional is a tensor of
one-cell reflection rows. Its normalization follows by summing over the
full product basis, including the empty label in every factor. -/

-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_bound(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn authenticate(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn walk_chains(
-- Rust: crates/fastpq_prover/src/backend/deep_binding.rs::fn prepare_parent(

namespace Fastpq.Security.CompressedRecord
open Std Lean.Grind Hybrid Quantum CompressedCell
attribute [local instance] Semiring.natCast

variable {R : Type} [CommRing R] {o : Oracle.Alphabet}

abbrev Label := Option Nat
abbrev Index := List Label

/-- A recorded response, together with the normalized compression axis. -/
structure Factor (R : Type) [CommRing R] (o : Oracle.Alphabet) where
  address : Oracle.Address
  answer : Nat
  mem : answer ∈ o.values address
  axis : Label → R
  weights : Axis o address axis

def labels (f : Factor R o) := basis o f.address
def answer (f : Factor R o) := some f.answer
def reciprocal (f : Factor R o) : R := 2 * (f.axis (answer f))^2

theorem inverse (f : Factor R o) :
    ((o.values f.address).length : R) * reciprocal f = 1 := by
  have h := f.weights.answer f.answer f.mem
  unfold reciprocal answer
  grind

theorem nodup (f : Factor R o) : (labels f).Nodup := by
  apply List.nodup_cons.mpr
  constructor
  · simp
  · have aux (xs : List Nat) (h : xs.Nodup) : (xs.map some).Nodup := by
      induction xs with
      | nil => simp
      | cons x xs ih =>
        obtain ⟨hn,ht⟩ := List.nodup_cons.mp h
        exact List.nodup_cons.mpr ⟨by simpa using hn,ih ht⟩
    exact aux _ (o.unique f.address)

theorem member (f : Factor R o) : answer f ∈ labels f := by
  exact List.mem_cons.mpr (.inr (List.mem_map.mpr ⟨f.answer,f.mem,rfl⟩))

private theorem point_sum {xs : List Label} {i : Label} (nd : xs.Nodup) (hi : i ∈ xs)
    (g : Label → R) (off : ∀ j, j ≠ i → g j = 0) : total xs g = g i := by
  have zero (ys : List Label) (h : i ∉ ys) : total ys g = 0 := by
    induction ys with
    | nil => rfl
    | cons j js ih =>
      have h₁ : j ≠ i := by intro e; subst j; exact h (.head _)
      rw [total,off j h₁,ih (fun hj => h (.tail _ hj))]
      grind
  induction xs with
  | nil => contradiction
  | cons j js ih =>
    obtain ⟨hne,nd⟩ := List.nodup_cons.mp nd
    rw [total]
    by_cases eq : j = i
    · subst j; rw [zero js hne]; grind
    · rw [off j eq, ih nd ((List.mem_cons.mp hi).resolve_left (Ne.symm eq))]
      grind

def point (f : Factor R o) (j : Label) : R := if j = answer f then 1 else 0

theorem point_unit (f : Factor R o) : mass (labels f) (point f) = 1 := by
  rw [mass, point_sum (nodup f) (member f) _ (by intro j h; simp [point,h]; grind)]
  simp [point]; grind

theorem point_dot (f : Factor R o) (v : Label → R) : dot (labels f) v (point f) = v (answer f) := by
  rw [dot, point_sum (nodup f) (member f) _ (by intro j h; simp [point,h]; grind)]
  simp [point]; grind

def row (f : Factor R o) := reflect (labels f) f.axis (point f)

theorem diagonal (f : Factor R o) : row f (answer f) = 1 - reciprocal f := by
  unfold row reflect reciprocal
  rw [point_dot]
  simp [point]; grind

/-- Reflecting the selected unit coordinate gives exactly the row that
reads out that coordinate after reflecting an arbitrary input vector. -/
theorem readout (f : Factor R o) (v : Label → R) :
    dot (labels f) (row f) v = reflect (labels f) f.axis v (answer f) := by
  have h : (fun i => row f i * v i) = fun i =>
      v i * point f i + (-(2*f.axis (answer f))) * (f.axis i * v i) := by
    funext i
    unfold row reflect
    rw [point_dot]
    grind
  unfold dot
  rw [h,total_add,total_mul]
  change dot (labels f) v (point f) + _ * dot (labels f) f.axis v = _
  rw [point_dot]
  unfold reflect
  grind

def product : List (Factor R o) → List Index
  | [] => [[]]
  | f::fs => (labels f).flatMap fun i => (product fs).map (i::·)

def selected (fs : List (Factor R o)) : Index := fs.map answer

def tensor : List (Factor R o) → Index → R
  | [], [] => 1
  | f::fs, i::is => row f i * tensor fs is
  | _, _ => 0

theorem selected_mem (fs : List (Factor R o)) : selected fs ∈ product fs := by
  induction fs with
  | nil => exact .head _
  | cons f fs ih =>
    rw [product]
    exact List.mem_flatMap.mpr ⟨answer f, member f, List.mem_map.mpr ⟨_,ih,rfl⟩⟩

theorem tensor_diag (fs : List (Factor R o)) :
    tensor fs (selected fs) = overlap (fs.map reciprocal) := by
  induction fs with
  | nil => rfl
  | cons f fs ih =>
    change row f (answer f) * tensor fs (selected fs) = (1-reciprocal f) * _
    rw [diagonal,ih]

private theorem append (xs ys : List Index) (w : Index → R) :
    mass (xs ++ ys) w = mass xs w + mass ys w := by
  induction xs with
  | nil => simp only [mass,List.nil_append,total]; grind
  | cons j xs ih => simp only [mass,List.cons_append,total] at ih ⊢; grind

private theorem slice (f : Factor R o) (fs : List (Factor R o))
    (i : Label) (ys : List Index) :
    mass (ys.map (i::·)) (tensor (f::fs)) = (row f i)^2 * mass ys (tensor fs) := by
  induction ys with
  | nil => simp only [mass,List.map_nil,total]; grind
  | cons j ys ih =>
    simp only [List.map_cons,mass,total,tensor] at ih ⊢
    grind

theorem factorize (f : Factor R o) (fs : List (Factor R o)) :
    mass (product (f::fs)) (tensor (f::fs)) =
      mass (labels f) (row f) * mass (product fs) (tensor fs) := by
  have h (xs : List Label) :
      mass (xs.flatMap fun i => (product fs).map (i::·)) (tensor (f::fs)) =
        mass xs (row f) * mass (product fs) (tensor fs) := by
    induction xs with
    | nil => simp only [List.flatMap_nil,mass,total]; grind
    | cons i xs ih =>
      rw [List.flatMap_cons, append, slice, ih]
      change _ = ((row f i)^2 + mass xs (row f)) * _
      grind
  exact h (labels f)

variable [LE R] [LT R] [LawfulOrderLT R] [IsLinearOrder R] [OrderedRing R]

theorem unit_row (f : Factor R o) : mass (labels f) (row f) = 1 :=
  (isometry (CompressedCell.unit f.weights) (point f)).trans (point_unit f)

theorem unit_tensor (fs : List (Factor R o)) :
    mass (product fs) (tensor fs) = 1 := by
  induction fs with
  | nil => simp only [product,mass,total,tensor]; grind
  | cons f fs ih => rw [factorize,unit_row,ih]; grind


theorem width (e : HybridExample.Embedding R) (f : Factor R o) :
    0 ≤ reciprocal f ∧ reciprocal f ≤ e.f (1/2^256) := by
  have low : 0 ≤ reciprocal f := by
    unfold reciprocal
    have := OrderedRing.sq_nonneg (a := f.axis (answer f))
    grind
  refine ⟨low, ?_⟩
  have hsize := OrderedRing.natCast_le_natCast_of_le _ _ (o.size f.address) (R := R)
  have lim := OrderedRing.mul_le_mul_of_nonneg_right hsize low
  rw [inverse] at lim
  have pos : 0 < (((2^256 : Nat)) : R) := by
    have h := OrderedRing.natCast_le_natCast_of_le 1 _ (show 1 ≤ 2^256 by decide) (R := R)
    rw [Semiring.natCast_one] at h
    exact Std.lt_of_lt_of_le OrderedRing.zero_lt_one h
  have one : e.f 1 = 1 := by
    have h := e.natural 1
    simp only [Semiring.natCast_one] at h
    exact h
  have eq := congrArg e.f
    (show ((2^256 : Nat):Rat) * (1/2^256) = 1 by decide +kernel)
  rw [e.mul,e.natural,one] at eq
  by_cases h : e.f (1/2^256) < reciprocal f
  · have := OrderedRing.mul_lt_mul_of_pos_left h pos
    rw [eq] at this
    exact False.elim (Std.not_lt_of_ge lim this)
  grind

/-- One record fixes all nonsampled coordinates. Only the selected cell
coordinates are summed over in its tensor. Its input need not be unit
norm because the full state is a direct sum over records. -/
def record (fs : List (Factor R o)) (input : Index → R) (hit : Index → Bool) :
    Record R Index where
  xs := product fs
  input := input
  row := tensor fs
  hit := hit
  index := selected fs
  sizes := fs.map reciprocal

/-- The record-selection obligation is that the verifier's specific
reply tuple is flagged. Other tuples need not share its flag. -/
theorem valid (e : HybridExample.Embedding R) (fs : List (Factor R o))
    (input : Index → R) (hit : Index → Bool)
    (count : fs.length ≤ calls) (flagged : hit (selected fs) = true) :
    Valid (e.f (1/2^256)) (record fs input hit) where
  size := by simp only [record,List.length_map,count]
  width := by
    intro s hs
    obtain ⟨f,_,rfl⟩ := List.mem_map.mp hs
    exact width e f
  unit := unit_tensor fs
  index := selected_mem fs
  selected := flagged
  diagonal := tensor_diag fs

end Fastpq.Security.CompressedRecord
