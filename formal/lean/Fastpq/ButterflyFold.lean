import Fastpq.Butterfly

/-! The CPU verifier's final Horner loop for one FRI fiber. The normalized
inverse-transform coefficients reconstruct the original values on the
ordered coset for all four supported arities. -/

-- Rust: crates/fastpq_prover/src/backend/fri_fold.rs::fn fold_canonical(
-- Rust: crates/fastpq_prover/src/backend/fri_fold.rs::fn new(arity:
-- Rust: crates/fastpq_prover/src/backend/fri_fold.rs::fn fold_coset(
-- Rust: crates/fastpq_prover/src/backend/deep_coefficient_replay.rs::fn fold_coefficients(

namespace Fastpq.Butterfly

open Lean.Grind
open Fastpq.Algebra.Terminal (Domain)
open Sumeragi.Availability.Interpolation (evaluate interpolate recoversAny)
attribute [local instance] Semiring.natCast
variable {F : Type} [Field F]

/-- Reverse coefficient iteration and final multiplication by the inverse arity. -/
def foldCanonical (a : Arity) (root x β : F) (v : Nat → F) : F :=
  let cs := (List.range a.size).map (coefficient a root⁻¹ v)
  cs.reverse.foldl (fun acc c => acc * (β * x⁻¹) + c) 0 * (a.size : F)⁻¹

/-- Input position j in the source array holds the value at x*root^j. -/
def cosetNodes (d : Domain F) : List F :=
  (List.range d.n).map (fun i => d.offset * d.generator^i)

private theorem reverseHorner (cs : List F) (z : F) :
    cs.reverse.foldl (fun acc c => acc*z+c) 0 = evaluate cs z := by
  induction cs with
  | nil => rfl
  | cons c cs ih =>
    simp only [List.reverse_cons, List.foldl_append, List.foldl_cons, List.foldl_nil, ih, evaluate]
    grind

private theorem invPow (z : F) (k : Nat) : (z⁻¹)^k = (z^k)⁻¹ := by
  induction k <;> simp_all [Semiring.pow_zero, Field.inv_one, Semiring.pow_succ, Field.inv_mul]

private theorem rootSign (a : Arity) (d : Domain F) (size : d.n = a.size) :
    (d.generator⁻¹)^(a.size/2) = -1 := by
  have half : a.size/2 + a.size/2 = a.size := by cases a <;> decide
  have pos : 0 < a.size / 2 := by cases a <;> decide
  have lt : a.size / 2 < d.n := by omega
  have ne : d.generator^(a.size/2) ≠ 1 := by
    intro h
    rw [← Semiring.pow_zero d.generator] at h
    have := d.distinct _ _ lt (by omega) h
    omega
  have sq : d.generator^(a.size/2) * d.generator^(a.size/2) = 1 := by
    rw [← Semiring.pow_add, half, ← size, d.order]
  have factors : (d.generator^(a.size/2)-1) * (d.generator^(a.size/2)+1) = 0 := by grind
  rcases Field.of_mul_eq_zero factors with h | h
  · grind
  · have neg : d.generator^(a.size/2) = -1 := by grind
    rw [invPow, neg, Field.inv_neg, Field.inv_one]

private theorem normalized (a : Arity) (d : Domain F) (size : d.n = a.size)
    (v : Nat → F) {k : Nat} (hk : k < d.n) :
    coefficient a d.generator⁻¹ v k * (a.size:F)⁻¹ = Algebra.Terminal.coefficient d v k := by
  have periodic : (d.generator⁻¹)^a.size = 1 := by rw [← size, invPow, d.order, Field.inv_one]
  rw [coefficient_formula a _ v (size ▸ hk) periodic (rootSign a d size),
    Algebra.Terminal.coefficient_eq_sum, size]
  grind

private theorem evalAppend (cs ds : List F) (z : F) :
    evaluate (cs++ds) z = evaluate cs z + z^cs.length * evaluate ds z := by
  induction cs with
  | nil => simp [evaluate, Semiring.pow_zero, Semiring.one_mul, AddCommMonoid.zero_add]
  | cons c cs ih =>
    simp only [List.cons_append, evaluate, ih, List.length_cons, Semiring.pow_succ]
    grind

private theorem sumAppend (xs : List F) (z : F) : (xs ++ [z]).sum = xs.sum + z := by
  induction xs with
  | nil => simp [Semiring.add_zero, AddCommMonoid.zero_add]
  | cons a xs ih => simp only [List.cons_append, List.sum_cons, ih, Semiring.add_assoc]

theorem evalSeries (n : Nat) (f : Nat → F) (z : F) :
    evaluate ((List.range n).map f) z = ((List.range n).map (fun i => f i*z^i)).sum := by
  induction n with
  | zero => rfl
  | succ n ih =>
    simp only [List.range_succ, List.map_append, List.map_singleton, evalAppend,
      List.length_map, List.length_range, evaluate, sumAppend, ih]
    grind

private theorem sumScale (xs : List Nat) (f : Nat → F) (c : F) :
    (xs.map f).sum * c = (xs.map (fun i => f i*c)).sum := by
  induction xs with
  | nil => simp [Semiring.zero_mul]
  | cons j xs ih => simp only [List.map_cons, List.sum_cons, ← ih]; grind

def interpolant (d : Domain F) (v : Nat → F) : List F :=
  (List.range d.n).map (fun k => Algebra.Terminal.coefficient d v k * (d.offset⁻¹)^k)

private theorem fold_is_polynomial (a : Arity) (d : Domain F) (size : d.n = a.size)
    (v : Nat → F) (β : F) :
    foldCanonical a d.generator d.offset β v = evaluate (interpolant d v) β := by
  rw [foldCanonical, reverseHorner, evalSeries, sumScale, interpolant, evalSeries, ← size]
  apply congrArg List.sum
  apply List.map_congr_left
  intro i hi
  have eq := normalized a d size v (List.mem_range.mp hi)
  rw [size, CommSemiring.mul_pow]
  grind

theorem atNode (d : Domain F) (v : Nat → F) (j : Nat) (hj : j < d.n) :
    evaluate (interpolant d v) (d.offset * d.generator^j) = v j := by
  rw [interpolant, evalSeries, ← Algebra.Terminal.inverseTransform_sum d v j hj]
  apply congrArg List.sum
  apply List.map_congr_left
  intro k _
  have cancel : (d.offset⁻¹)^k * d.offset^k = 1 := by
    rw [← CommSemiring.mul_pow, Field.inv_mul_cancel d.offsetNonzero, Semiring.one_pow]
  rw [CommSemiring.mul_pow]
  grind

theorem cosetDistinct (d : Domain F) : (cosetNodes d).Nodup := by
  apply List.pairwise_iff_getElem.mpr
  intro i j hi hj lt eq
  simp only [cosetNodes, List.length_map, List.length_range] at hi hj
  simp only [cosetNodes, List.getElem_map, List.getElem_range] at eq
  have cancel := Field.inv_mul_cancel d.offsetNonzero
  have different := d.distinct i j hi hj
  grind

/-- For any input values on the ordered multiplicative coset, the Rust bit
reversal, radix-two stages, Horner loop and scalar normalization evaluate
their unique degree-below-arity interpolant at the challenge. -/
theorem fold_eq_interpolate (a : Arity) (d : Domain F) (size : d.n = a.size)
    (v : Nat → F) (sample : F → F) (values : ∀ j < d.n, sample (d.offset*d.generator^j) = v j)
    (β : F) : foldCanonical a d.generator d.offset β v = interpolate (cosetNodes d) sample β := by
  rw [fold_is_polynomial a d size]
  symm
  apply recoversAny _ (cosetDistinct d) _ (by simp [interpolant, cosetNodes])
  intro y hy
  obtain ⟨j, hj, rfl⟩ := List.mem_map.mp hy
  have lt := List.mem_range.mp hj
  exact (values j lt).trans (atNode d v j lt).symm

/-- Applying the CPU fold to an honest producer fiber gives exactly the next
polynomial at the folded point, for every coefficient block count. -/
theorem fold_agrees_with_producer (a : Arity) (d : Domain F) (size : d.n = a.size)
    (β : F) (p q : List F) (count : Nat) (produced : Algebra.fold d.n count β p = some q) :
    foldCanonical a d.generator d.offset β (fun j => evaluate p (d.offset * d.generator^j)) =
      evaluate q (d.offset^d.n) := by
  rw [fold_eq_interpolate a d size _ (evaluate p) (fun _ _ => rfl)]
  apply Algebra.fiberAgreesWithProducer _ _ _ _ _ _ _ produced (cosetDistinct d) (by simp [cosetNodes])
  intro y hy
  obtain ⟨j, _, rfl⟩ := List.mem_map.mp hy
  have power (k m : Nat) : (d.generator^k)^m = d.generator^(k*m) := by
    induction m with
    | zero => simp [Semiring.pow_zero]
    | succ m ih => rw [Semiring.pow_succ, ih, Nat.mul_succ, Semiring.pow_add]
  rw [CommSemiring.mul_pow, power, Nat.mul_comm, ← power, d.order, Semiring.one_pow,
    Semiring.mul_one]

end Fastpq.Butterfly
