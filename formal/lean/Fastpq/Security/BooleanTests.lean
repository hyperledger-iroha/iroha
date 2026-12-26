import Fastpq.Security.RequestIteration

/-! Finite acceptance tests for Appendix C.5. For each output history,
group all draws that produced it before comparing the two probabilities.
A Boolean test accepting exactly the histories with nonnegative excess
mass maximizes the signed gap over all scores in the unit interval. -/

-- Rust: crates/fastpq_prover/src/backend/deep_prover.rs::fn build_unobserved<
-- Rust: crates/fastpq_prover/src/backend/deep_prover.rs::fn open_quotient_masks(
-- Rust: crates/fastpq_isi/src/compact_challenge.rs::fn decode(&self)

namespace Fastpq.Security.BooleanTests
open Std Lean.Grind Hybrid RequestIteration
noncomputable section
open scoped Classical

variable {H I J R : Type}

/-- Keep one summand for each distinct output, even when the sample
lists have repetitions or the two maps have overlapping images. -/
private theorem support (xs : List H) : ∃ ys, ys.Nodup ∧ xs ⊆ ys := by
  induction xs with
  | nil => exact ⟨[],by simp,fun _ h => h⟩
  | cons x xs ih =>
    obtain ⟨ys,nd,sub⟩ := ih
    by_cases h : x ∈ ys
    · exact ⟨ys,nd,fun _ ha => (List.mem_cons.mp ha).elim (fun e => e.symm ▸ h) (sub ·)⟩
    · exact ⟨x::ys,List.nodup_cons.mpr ⟨h,nd⟩,List.cons_subset_cons _ sub⟩

variable [CommRing R]

private theorem congr_total (xs : List I) (f g : I → R) (eq : ∀ i ∈ xs, f i = g i) :
    total xs f = total xs g := by
  induction xs with
  | nil => rfl
  | cons x xs ih =>
    rw [total,total,eq x (.head _),ih (fun i hi => eq i (.tail _ hi))]

private theorem select (ys : List H) (nd : ys.Nodup) (v : H → R) (h : H) :
    total ys (fun y => v y * mark R (decide (h = y))) = if h ∈ ys then v h else 0 := by
  induction ys with
  | nil => simp only [total,List.not_mem_nil,if_false]
  | cons y ys ih =>
    obtain ⟨fresh,tail⟩ := List.nodup_cons.mp nd
    rw [total,ih tail]
    by_cases eq : h = y
    · subst y
      simp only [mark,decide_true,if_true,fresh,if_false,List.mem_cons,true_or,
        Semiring.mul_one,Semiring.add_zero]
    · simp only [mark,decide_false,Bool.false_eq_true,if_false,List.mem_cons,eq,
        false_or,Semiring.mul_zero,AddCommMonoid.zero_add]

variable [LE R]

/-- The probability of one history under a possibly many-to-one map. -/
def atom (d : Law R I) (f : I → H) (h : H) : R :=
  d.avg (fun i => mark R (decide (f i = h)))

private theorem regroup (d : Law R I) (f : I → H) (ys : List H)
    (nd : ys.Nodup) (inside : ∀ i ∈ d.atoms, f i ∈ ys) (v : H → R) :
    d.avg (fun i => v (f i)) = total ys (fun h => v h * atom d f h) := by
  let part := fun i h => v h * mark R (decide (f i = h))
  have h : d.avg (fun i => v (f i)) = d.avg (fun i => total ys (part i)) := by
    apply congr_total
    intro i hi
    dsimp only [part]
    rw [select ys nd v (f i),if_pos (inside i hi)]
  rw [h,Law.sum]
  apply congr_total
  intro y _
  exact d.scale (v y) (fun i => mark R (decide (f i = y)))

omit [LE R] in
private theorem total_sub (xs : List H) (f g : H → R) :
    total xs f - total xs g = total xs (fun h => f h - g h) := by
  induction xs with
  | nil => simp only [total]; grind only
  | cons x xs ih => rw [total,total,total,← ih]; grind only

variable (d₁ : Law R I) (d₂ : Law R J) (f : I → H) (g : J → H)
  [LT R] [LawfulOrderLT R] [IsLinearOrder R] [OrderedRing R]

/-- The extremal test depends only on the two output laws. -/
def positive (h : H) : Bool := decide (atom d₂ g h ≤ atom d₁ f h)

/-- Rounding a bounded continuation to the extremal Boolean test can only
increase its signed gap. This works over the same ordered ring used for
the measurements, with no division and no common support assumption. -/
theorem maximize (score : Score R H) :
    d₁.avg (fun i => score.f (f i)) - d₂.avg (fun j => score.f (g j)) ≤
      d₁.avg (fun i => mark R (positive d₁ d₂ f g (f i))) -
        d₂.avg (fun j => mark R (positive d₁ d₂ f g (g j))) := by
  obtain ⟨ys,nd,sub⟩ := support (d₁.atoms.map f ++ d₂.atoms.map g)
  have left (i : I) (hi : i ∈ d₁.atoms) : f i ∈ ys :=
    sub (List.mem_append.mpr (.inl (List.mem_map.mpr ⟨i,hi,rfl⟩)))
  have right (j : J) (hj : j ∈ d₂.atoms) : g j ∈ ys :=
    sub (List.mem_append.mpr (.inr (List.mem_map.mpr ⟨j,hj,rfl⟩)))
  let test := fun h => mark R (positive d₁ d₂ f g h)
  rw [regroup d₁ f ys nd left score.f,regroup d₂ g ys nd right score.f,
    regroup d₁ f ys nd left test,regroup d₂ g ys nd right test,total_sub,total_sub]
  apply total_mono
  intro h
  obtain ⟨lo,hi⟩ := score.valid h
  by_cases sign : atom d₂ g h ≤ atom d₁ f h
  · have nonneg : 0 ≤ atom d₁ f h - atom d₂ g h := by grind
    have mono := OrderedRing.mul_le_mul_of_nonneg_left hi nonneg
    simp only [test,positive,mark,decide_eq_true sign,if_true,Semiring.one_mul]
    grind
  · have nonneg : 0 ≤ atom d₂ g h - atom d₁ f h := by grind
    have mono := OrderedRing.mul_nonneg lo nonneg
    simp only [test,positive,mark,decide_eq_false sign,Bool.false_eq_true,if_false,
      Semiring.zero_mul]
    grind

variable {budget : R}

/-- Extending all Boolean event bounds to arbitrary bounded scores
preserves the budget exactly in each direction. -/
theorem bound (tests : ∀ test : H → Bool,
    -budget ≤ d₁.avg (fun i => mark R (test (f i))) - d₂.avg (fun j => mark R (test (g j))) ∧
    d₁.avg (fun i => mark R (test (f i))) - d₂.avg (fun j => mark R (test (g j))) ≤ budget)
    (score : Score R H) :
    -budget ≤ d₁.avg (fun i => score.f (f i)) - d₂.avg (fun j => score.f (g j)) ∧
    d₁.avg (fun i => score.f (f i)) - d₂.avg (fun j => score.f (g j)) ≤ budget := by
  constructor
  · have low := (tests (positive d₂ d₁ g f)).1
    have rev := maximize d₂ d₁ g f score
    grind
  · exact le_trans (maximize d₁ d₂ f g score) (tests _).2

/-- Test each request only on predicates of its next history. The resulting
`Good` certificate also covers any adaptive continuation in `iterate`. -/
theorem good (real sim : Step R H)
    (tests : ∀ h, ∀ test : H → Bool,
      -budget ≤ (real.law h).avg (fun i => mark R (test (real.next h i))) -
        (sim.law h).avg (fun j => mark R (test (sim.next h j))) ∧
      (real.law h).avg (fun i => mark R (test (real.next h i))) -
        (sim.law h).avg (fun j => mark R (test (sim.next h j))) ≤ budget) :
    Good budget real sim :=
  fun score h => bound (real.law h) (sim.law h) (real.next h) (sim.next h) (tests h) score

end
end Fastpq.Security.BooleanTests
