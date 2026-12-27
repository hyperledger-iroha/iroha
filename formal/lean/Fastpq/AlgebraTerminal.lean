import Std

/-!
# FASTPQ terminal inverse Fourier check

The verifier computes every inverse Fourier coefficient of index two or greater on
the complete terminal coset. This file proves that these checks accept exactly
the evaluations of an affine polynomial, using the exact order and nonzero scale
conditions of the field domain. All sums range over the entire terminal vector.
-/
-- Rust: crates/fastpq_prover/src/backend.rs::fn evaluations_have_degree_below(
-- Rust: crates/fastpq_prover/src/backend.rs::fn folded(self, arity:
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn check_terminal_degree(

namespace Fastpq.Algebra.Terminal

open Lean.Grind
attribute [local instance] Semiring.natCast
variable {F : Type u} [Field F]

def total (n : Nat) (f : Nat → F) : F :=
  match n with
  | 0 => 0
  | k+1 => total k f + f k

theorem sumCongr (n : Nat) (f g : Nat → F) (same : ∀ i, i < n → f i = g i) :
    total n f = total n g := by
  induction n with
  | zero => rfl
  | succ n ih => rw [total, total, same n (by omega), ih (fun i hi => same i (by omega))]

private theorem sumZero (n : Nat) : total n (fun _ => (0:F)) = 0 := by
  induction n <;> simp_all [total, Semiring.add_zero]

private theorem sumAdd (n : Nat) (f g : Nat → F) :
    total n (fun i => f i + g i) = total n f + total n g := by
  induction n with
  | zero => simp only [total]; grind
  | succ n ih => simp only [total, ih]; grind

theorem sumScale (n : Nat) (a : F) (f : Nat → F) :
    total n (fun i => a * f i) = a * total n f := by
  induction n with
  | zero => simp only [total]; grind
  | succ n ih => simp only [total, ih]; grind

private theorem sumExchange (m n : Nat) (f : Nat → Nat → F) :
    total m (fun i => total n (f i)) = total n (fun j => total m (fun i => f i j)) := by
  induction m with
  | zero => simp [total, sumZero]
  | succ m ih => simp only [total, sumAdd, ih]

theorem sumDiagonal (n j : Nat) (a : F) :
    total n (fun i => if i = j then a else 0) = if j < n then a else 0 := by
  induction n with
  | zero => simp [total]
  | succ n ih => simp only [total, ih]; split <;> split <;> split <;> grind

theorem powers (x : F) (a b : Nat) : (x^a)^b = x^(a*b) := by
  induction b with
  | zero => simp [Semiring.pow_zero]
  | succ b ih => rw [Semiring.pow_succ, ih, Nat.mul_succ, Semiring.pow_add]

theorem swapPowers (x : F) (a b : Nat) : (x^a)^b = (x^b)^a := by
  rw [powers, Nat.mul_comm, ← powers]

theorem invPower (x : F) (i : Nat) : (x⁻¹)^i = (x^i)⁻¹ := by
  induction i <;> simp_all [Semiring.pow_zero, Field.inv_one, Semiring.pow_succ, Field.inv_mul]

theorem geometricSeries (n : Nat) (x : F) :
    (x-1) * total n (fun k => x^k) = x^n-1 := by
  induction n with
  | zero => simp only [total, Semiring.pow_zero]; grind
  | succ n ih => simp only [total, Semiring.pow_succ]; grind

theorem sumOnes (n : Nat) : total n (fun _ => (1:F)) = (n:F) := by
  induction n <;> simp_all [total, Semiring.natCast_zero, Semiring.natCast_succ]

/-- Hypotheses for the verifier's terminal coset. The fixed profile has n = 128.
Distinctness concerns the generator powers at indices 0 through n−1. -/
structure Domain (F : Type u) [Field F] where
  n : Nat
  two_le : 2 ≤ n
  generator : F
  offset : F
  offsetNonzero : offset ≠ 0
  inverseExists : (n:F) ≠ 0
  order : generator^n = 1
  distinct : ∀ i j, i < n → j < n → generator^i = generator^j → i = j

theorem rootNonzero (d : Domain F) (i : Nat) : d.generator^i ≠ 0 := by
  have hn := d.two_le
  have order : (d.generator^i)^d.n = 1 := by
    rw [swapPowers, d.order, Semiring.one_pow]
  intro zero
  cases nEq : d.n with
  | zero => omega
  | succ n =>
    rw [nEq, Semiring.pow_succ, zero, Semiring.mul_zero] at order
    exact Field.zero_ne_one order

/-- The kernel of forward and inverse Fourier evaluation is one scaled diagonal. -/
theorem orthogonal (d : Domain F) (i j : Nat) (hi : i < d.n) (hj : j < d.n) :
    total d.n (fun k => (((d.generator⁻¹)^i) * (d.generator^j))^k)
      = if i = j then (d.n:F) else 0 := by
  rw [invPower]
  by_cases eq : i = j
  · subst j
    simp [Field.inv_mul_cancel (rootNonzero d i), Semiring.one_pow, sumOnes]
  · rw [if_neg eq]
    let w := (d.generator^i)⁻¹ * d.generator^j
    have rootOrder : w^d.n = 1 := by
      simp only [w, CommSemiring.mul_pow, invPower, swapPowers _ i d.n,
        swapPowers _ j d.n, d.order, Semiring.one_pow, Field.inv_one, Semiring.mul_one]
    have different : w ≠ 1 := by
      intro h
      have cancel := Field.mul_inv_cancel (rootNonzero d i)
      have equality : d.generator^i = d.generator^j := by dsimp [w] at h; grind
      exact eq (d.distinct i j hi hj equality)
    have diffNonzero : w - 1 ≠ 0 := by grind
    have cancel := Field.mul_inv_cancel diffNonzero
    have telescopes := geometricSeries d.n w
    rw [rootOrder] at telescopes
    change total d.n (fun k => w^k) = 0
    grind

/-- The normalized coefficient computed by the verifier at frequency k. -/
def coefficient (d : Domain F) (values : Nat → F) (k : Nat) : F :=
  (d.n:F)⁻¹ * total d.n (fun i => values i * (((d.generator⁻¹)^k)^i))

/-- The Rust inner loop accumulates a row against successive twiddles. The second
coordinate holds the next twiddle after the first n values have been visited. -/
private def scan (values : Nat → F) (frequency : F) : Nat → F × F
  | 0 => (0, 1)
  | i + 1 =>
    let (sum, twiddle) := scan values frequency i
    (sum + values i * twiddle, twiddle * frequency)

private theorem scanFormula (values : Nat → F) (frequency : F) (n : Nat) :
    scan values frequency n =
      (total n (fun i => values i * frequency^i), frequency^n) := by
  induction n <;> simp_all [scan, total, Semiring.pow_zero, Semiring.pow_succ]

/-- The scaled accumulator returned by the verifier equals the mathematical coefficient. -/
theorem scannedCoefficient (d : Domain F) (values : Nat → F) (k : Nat) :
    (scan values ((d.generator⁻¹)^k) d.n).1 * (d.n:F)⁻¹ = coefficient d values k := by
  simp only [scanFormula, coefficient]
  exact CommSemiring.mul_comm _ _

/-- Each accepted terminal answers all upper-frequency checks. -/
def accepts (d : Domain F) (values : Nat → F) : Prop :=
  ∀ k, 2 ≤ k → k < d.n → coefficient d values k = 0

private theorem unnormalized (d : Domain F) (values : Nat → F) (j : Nat) (hj : j < d.n) :
    total d.n (fun k => (total d.n (fun i => values i * (((d.generator⁻¹)^k)^i))) *
      ((d.generator^j)^k)) = values j * (d.n:F) := by
  calc
    _ = total d.n (fun k => total d.n (fun i => values i *
        ((((d.generator⁻¹)^i) * (d.generator^j))^k))) := by
      apply sumCongr; intro k _
      rw [CommSemiring.mul_comm, ← sumScale]
      apply sumCongr; intro i _
      rw [swapPowers _ k i, CommSemiring.mul_pow]
      grind
    _ = total d.n (fun i => total d.n (fun k => values i *
        ((((d.generator⁻¹)^i) * (d.generator^j))^k))) := sumExchange _ _ _
    _ = total d.n (fun i => if i = j then values j * (d.n:F) else 0) := by
      apply sumCongr; intro i hi
      rw [sumScale, orthogonal d i j hi hj]
      split <;> grind
    _ = _ := by rw [sumDiagonal, if_pos hj]

private theorem inverseTransform (d : Domain F) (values : Nat → F) (j : Nat) (hj : j < d.n) :
    total d.n (fun k => coefficient d values k * (d.generator^j)^k) = values j := by
  unfold coefficient
  simp only [Semiring.mul_assoc]
  rw [sumScale, unnormalized _ _ _ hj]
  have cancel := Field.mul_inv_cancel d.inverseExists
  grind

theorem total_eq_sum (n : Nat) (f : Nat → F) :
    total n f = ((List.range n).map f).sum := by
  induction n with
  | zero => rfl
  | succ n ih =>
    have appendLast (xs : List F) (z : F) : (xs ++ [z]).sum = xs.sum + z := by
      induction xs with
      | nil => simp [Semiring.add_zero, AddCommMonoid.zero_add]
      | cons a xs step => simp only [List.cons_append, List.sum_cons, step, Semiring.add_assoc]
    rw [total, ih, List.range_succ, List.map_append, List.map_singleton, appendLast]

/-- Inverse DFT coefficients as a dot product in input order. -/
theorem coefficient_eq_sum (d : Domain F) (v : Nat → F) (k : Nat) :
    coefficient d v k =
      (d.n:F)⁻¹ * ((List.range d.n).map (fun i => v i * ((d.generator⁻¹)^k)^i)).sum := by
  rw [coefficient, total_eq_sum]

/-- Evaluating the inverse coefficients at the j-th root reconstructs that sample. -/
theorem inverseTransform_sum (d : Domain F) (values : Nat → F) (j : Nat) (hj : j < d.n) :
    ((List.range d.n).map (fun k => coefficient d values k * (d.generator^j)^k)).sum =
      values j := by
  rw [← total_eq_sum, inverseTransform d values j hj]

private theorem onlyTwo (n : Nat) (size : 2 ≤ n) (f : Nat → F)
    (others : ∀ k, 2 ≤ k → k < n → f k = 0) : total n f = f 0 + f 1 := by
  induction n with
  | zero => omega
  | succ n ih =>
    by_cases eq : n = 1
    · subst n; simp only [total]; grind
    · rw [total, ih (by omega) (fun k hk h => others k hk (by omega)),
        others n (by omega) (by omega), Semiring.add_zero]

/-- The complete inverse-frequency check implies agreement at every domain point with
a single affine polynomial in the actual, offset coset coordinate. -/
theorem acceptedIsAffine (d : Domain F) (v : Nat → F) (accepted : accepts d v) :
    ∃ a b, ∀ j, j < d.n → v j = a + b * (d.offset * d.generator^j) := by
  refine ⟨coefficient d v 0, coefficient d v 1 * d.offset⁻¹, ?_⟩
  intro j hj
  have allValues := inverseTransform d v j hj
  rw [onlyTwo d.n d.two_le _ (fun k hk h => by rw [accepted k hk h, Semiring.zero_mul]),
    Semiring.pow_zero, Semiring.pow_one] at allValues
  have cancel := Field.mul_inv_cancel d.offsetNonzero
  grind

/-- Honest affine terminal evaluations pass all high-frequency checks. -/
theorem affineIsAccepted (d : Domain F) (v : Nat → F) (a b : F)
    (affine : ∀ j, j < d.n → v j = a + b * (d.offset * d.generator^j)) : accepts d v := by
  intro k hk upper
  have h₀ := orthogonal d k 0 upper (by have := d.two_le; omega)
  have h₁ := orthogonal d k 1 upper (by have := d.two_le; omega)
  simp only [if_neg (show k ≠ 0 by omega), Semiring.pow_zero, Semiring.mul_one] at h₀
  simp only [if_neg (show k ≠ 1 by omega), Semiring.pow_one] at h₁
  unfold coefficient
  have linear : total d.n (fun i => v i * ((d.generator⁻¹)^k)^i) =
      total d.n (fun i => a * ((d.generator⁻¹)^k)^i +
        (b*d.offset) * (((d.generator⁻¹)^k)*d.generator)^i) := by
    apply sumCongr; intro i hi
    rw [affine i hi, CommSemiring.mul_pow]
    grind
  rw [linear, sumAdd, sumScale, sumScale, h₀, h₁]
  grind

end Fastpq.Algebra.Terminal
