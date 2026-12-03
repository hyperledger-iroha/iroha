import Fastpq.ButterflyFold

/-!
# The radix-two transform computes the discrete Fourier transform

The two recursive subproblems select the even and odd coefficients. The same
twiddle contributes to the two output halves with opposite signs. The inverse
uses the inverse generator and multiplies every result by the inverse length.
-/
-- Rust: crates/fastpq_prover/src/cyclotomic.rs::pub fn fft(
-- Rust: crates/fastpq_prover/src/cyclotomic.rs::pub fn ifft(
-- Rust: crates/fastpq_prover/src/cyclotomic.rs::fn normalizing_stage(
-- Rust: crates/fastpq_prover/src/cyclotomic.rs::fn stage(

namespace Fastpq.RadixTransform

open Lean.Grind Fastpq.Algebra.Terminal
attribute [local instance] Semiring.natCast
variable {F : Type u} [Field F]

/-- Butterfly values at one output index, including the width-one early return. -/
def radix : Nat → F → (Nat → F) → Nat → F
  | 0, _, v, _ => v 0
  | bits + 1, root, v, i =>
    let j := i % 2^bits
    let lo := radix bits (root^2) (fun b => v (2*b)) j
    let hi := radix bits (root^2) (fun b => v (2*b+1)) j * root^j
    if i < 2^bits then lo + hi else lo - hi

/-- Fourier sum at the specified output frequency. -/
def dft (n : Nat) (root : F) (v : Nat → F) (i : Nat) : F :=
  total n (fun b => v b * (root^i)^b)

/-- The root requirement used by the radix recursion, including length one. -/
def halfOrder : Nat → F → Prop
  | 0, _ => True
  | bits + 1, root => root^(2^bits) = -1

/-- Inverse-generator transform and postmultiplication by the inverse length. -/
def normalizedInverse (bits : Nat) (root : F) (v : Nat → F) (i : Nat) : F :=
  radix bits root⁻¹ v i * ((2^bits : Nat) : F)⁻¹

private theorem paritySum (h : Nat) (f : Nat → F) :
    total (2*h) f = total h (fun b => f (2*b)) + total h (fun b => f (2*b+1)) := by
  induction h with
  | zero => simp only [total, Semiring.add_zero]
  | succ h ih =>
    change total (2*h) f + f (2*h) + f (2*h+1) =
      (total h (fun b => f (2*b)) + f (2*h)) +
        (total h (fun b => f (2*b+1)) + f (2*h+1))
    rw [ih]
    grind only

/-- The Fourier sums of the even and odd inputs form the butterfly's first output. -/
theorem split_dft (h : Nat) (root : F) (v : Nat → F) (i : Nat) :
    dft (2*h) root v i =
      dft h (root^2) (fun b => v (2*b)) i +
      dft h (root^2) (fun b => v (2*b+1)) i * root^i := by
  have even (b : Nat) : (root^i)^(2*b) = ((root^2)^i)^b := by
    rw [← powers, swapPowers root i 2]
  unfold dft
  rw [paritySum, CommSemiring.mul_comm (total h _) (root^i), ← sumScale]
  congr 1
  · apply sumCongr; intro b _; rw [even]
  · apply sumCongr; intro b _
    rw [Semiring.pow_succ, even]
    grind only

private theorem splitUpper (h : Nat) (root : F) (sign : root^h = -1)
    (v : Nat → F) (j : Nat) :
    dft (2*h) root v (j+h) =
      dft h (root^2) (fun b => v (2*b)) j -
      dft h (root^2) (fun b => v (2*b+1)) j * root^j := by
  have one : (root^2)^h = 1 := by
    rw [swapPowers, sign, Semiring.pow_succ, Semiring.pow_one]
    grind only
  have periodic (w : Nat → F) : dft h (root^2) w (j+h) = dft h (root^2) w j := by
    unfold dft
    rw [Semiring.pow_add, one, Semiring.mul_one]
  rw [split_dft, periodic, periodic, Semiring.pow_add, sign]
  grind only

private theorem halfOrderSquared (bits : Nat) (root : F) (h : halfOrder (bits+1) root) :
    halfOrder bits (root^2) := by
  cases bits with
  | zero => trivial
  | succ k =>
    change (root^2)^(2^k) = -1
    change root^(2^(k+1)) = -1 at h
    rw [powers, Nat.mul_comm, ← Nat.pow_succ]
    exact h

/-- Every output, in natural order, equals its complete Fourier sum. -/
theorem radix_eq_dft (bits : Nat) (root : F) (v : Nat → F) (i : Nat)
    (hi : i < 2^bits) (order : halfOrder bits root) :
    radix bits root v i = dft (2^bits) root v i := by
  induction bits generalizing root v i with
  | zero =>
    simp only [radix, dft, total, Semiring.pow_zero,
      Semiring.mul_one, AddCommMonoid.zero_add]
  | succ bits ih =>
    let h := 2^bits
    have pos : 0 < h := Nat.two_pow_pos bits
    have size : 2^(bits+1) = 2*h := by rw [Nat.pow_succ, Nat.mul_comm]
    have child := halfOrderSquared bits root order
    have modlt : i % h < h := Nat.mod_lt i pos
    have sign : root^h = -1 := order
    rw [radix, ih _ _ _ modlt child, ih _ _ _ modlt child, size]
    by_cases low : i < h
    · rw [if_pos low, Nat.mod_eq_of_lt low]
      exact (split_dft h root v i).symm
    · have bound : i < 2*h := size ▸ hi
      have reduce : i % h = i - h := by
        rw [Nat.mod_eq_sub_mod (Nat.le_of_not_gt low), Nat.mod_eq_of_lt (by omega)]
      have upper : i = i % h + h := by omega
      rw [if_neg low]
      conv => rhs; rw [upper]
      exact (splitUpper h root sign v (i % h)).symm

/-- Distinct powers and period equal to the domain size give the required half turn. -/
theorem domain_halfOrder (d : Domain F) (bits : Nat) (size : d.n = 2^bits) :
    halfOrder bits d.generator := by
  cases bits with
  | zero => trivial
  | succ k =>
    let h := 2^k
    have pos : 0 < h := Nat.two_pow_pos k
    have twice : h + h = d.n := by rw [size, Nat.pow_succ]; dsimp [h]; omega
    have ne : d.generator^h ≠ 1 := by
      intro eq
      rw [← Semiring.pow_zero d.generator] at eq
      have := d.distinct h 0 (by omega) (by omega) eq
      omega
    have sq : d.generator^h * d.generator^h = 1 := by
      rw [← Semiring.pow_add, twice, d.order]
    have factors : (d.generator^h-1)*(d.generator^h+1) = 0 := by grind only
    change d.generator^h = -1
    rcases Field.of_mul_eq_zero factors with h | h <;> grind only

theorem inverse_halfOrder (bits : Nat) (root : F) (order : halfOrder bits root) :
    halfOrder bits root⁻¹ := by
  cases bits with
  | zero => trivial
  | succ k =>
    change (root⁻¹)^(2^k) = -1
    change root^(2^k) = -1 at order
    rw [invPower, order, Field.inv_neg, Field.inv_one]

/-- The inverse-generator transform and final scaling give the Fourier coefficient. -/
theorem inverse_eq_coefficient (d : Domain F) (bits : Nat) (size : d.n = 2^bits)
    (v : Nat → F) (i : Nat) (hi : i < d.n) :
    normalizedInverse bits d.generator v i = coefficient d v i := by
  rw [normalizedInverse, radix_eq_dft bits _ _ _ (size ▸ hi)
    (inverse_halfOrder bits _ (domain_halfOrder d bits size)), ← size, dft, coefficient]
  exact CommSemiring.mul_comm _ _

/-- A forward pass on the computed inverse recovers every sample. -/
theorem forward_inverse (d : Domain F) (bits : Nat) (size : d.n = 2^bits)
    (v : Nat → F) (i : Nat) (hi : i < d.n) :
    radix bits d.generator (normalizedInverse bits d.generator v) i = v i := by
  rw [radix_eq_dft _ _ _ _ (size ▸ hi) (domain_halfOrder d bits size), ← size, dft]
  calc
    _ = total d.n (fun k => coefficient d v k * (d.generator^i)^k) := by
      apply sumCongr; intro k hk; rw [inverse_eq_coefficient d bits size v k hk]
    _ = _ := by rw [total_eq_sum, inverseTransform_sum d v i hi]

/-- The inverse pass also leaves the sole input unchanged on a length-one domain. -/
theorem inverse_singleton (root : F) (v : Nat → F) :
    normalizedInverse 0 root v 0 = v 0 := by
  simp [normalizedInverse, radix, Semiring.natCast_one, Field.inv_one, Semiring.mul_one]

private def inverseDomain (d : Domain F) : Domain F :=
  { d with
    generator := d.generator⁻¹
    order := by rw [invPower, d.order, Field.inv_one]
    distinct := by
      intro i j hi hj eq
      apply d.distinct i j hi hj
      rw [invPower, invPower] at eq
      simpa only [Field.inv_inv] using congrArg (fun a : F => a⁻¹) eq }

/-- Running the normalized inverse on forward-transform values recovers every input
coefficient within the buffer. -/
theorem inverse_forward (d : Domain F) (bits : Nat) (size : d.n = 2^bits)
    (v : Nat → F) (i : Nat) (hi : i < d.n) :
    normalizedInverse bits d.generator (radix bits d.generator v) i = v i := by
  rw [inverse_eq_coefficient d bits size _ i hi, coefficient, ← sumScale]
  calc
    _ = total d.n (fun k => coefficient (inverseDomain d) v k *
          ((inverseDomain d).generator^i)^k) := by
      apply sumCongr; intro k hk
      rw [radix_eq_dft _ _ _ _ (size ▸ hk) (domain_halfOrder d bits size), ← size, dft]
      simp only [coefficient, inverseDomain, Field.inv_inv, Semiring.mul_assoc]
    _ = _ := by rw [total_eq_sum]; exact inverseTransform_sum (inverseDomain d) v i hi

/-- The coefficient buffer's Horner value at every root is the FFT output. -/
theorem forward_evaluates {K : Type} [Field K] (d : Domain K) (bits : Nat)
    (size : d.n = 2^bits) (v : Nat → K) (i : Nat) (hi : i < d.n) :
    radix bits d.generator v i =
      Sumeragi.Availability.Interpolation.evaluate ((List.range d.n).map v) (d.generator^i) := by
  rw [radix_eq_dft _ _ _ _ (size ▸ hi) (domain_halfOrder d bits size), ← size,
    dft, total_eq_sum, Butterfly.evalSeries]

end Fastpq.RadixTransform
