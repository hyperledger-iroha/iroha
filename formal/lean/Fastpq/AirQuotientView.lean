import Fastpq.MaskedCoefficients
import Fastpq.Quotient

/-! The exact AIR division supplies the quotient used by the fixed q77 opening
view. Residue j contains numerator coefficients at degrees j, j+N, j+2N, … .
The remaining AIR hypothesis identifies this numerator on the opened points. -/

-- Rust: crates/fastpq_prover/src/backend/polynomial_division.rs::fn divide(self, numerator:
-- Rust: crates/fastpq_prover/src/backend/quotient_pair_masking.rs::fn apply(&self, quotient:
-- Rust: crates/fastpq_prover/src/backend/deep_masked_quotient.rs::fn build(
-- Rust: crates/fastpq_prover/src/backend/deep_masked_quotient.rs::fn interpolate_numerator<
-- Rust: crates/fastpq_prover/src/backend/polynomial_division.rs::fn new(
-- Rust: crates/fastpq_prover/src/backend/deep_masked_quotient/tests.rs::fn full_relation_plan_uses_actual_degrees_and_refuses_budget_and_source_mismatch(

namespace Fastpq.AirQuotientView
open Lean.Grind Fastpq.FixedView Fastpq.OpeningPrivacy Fastpq.OpeningView Fastpq.QuerySampler
open Sumeragi.Availability.Interpolation (evaluate)
attribute [local instance] Semiring.natCast
variable {B : Type u} {K : Type v} [Field B] [Field K]

/-- Multiplication by X^k while preserving an empty coefficient tail. -/
private def shift (k : Nat) : List K → List K
  | [] => []
  | a :: p => List.replicate k 0 ++ a :: p

private theorem evalShift (k : Nat) (p : List K) (x : K) :
    evaluate (shift k p) x = x^k * evaluate p x := by
  cases p with
  | nil => simp [shift, evaluate, Semiring.mul_zero]
  | cons a p =>
    induction k with
    | zero => simp [shift, Semiring.pow_zero, Semiring.one_mul]
    | succ k ih =>
      simp only [shift, List.replicate_succ, List.cons_append, evaluate,
        AddCommMonoid.zero_add, Semiring.pow_succ] at ih ⊢
      rw [ih]
      grind

/-- Insert k zero coefficients between successive entries of one residue chain. -/
def space (k : Nat) : List K → List K
  | [] => []
  | a :: p => a :: shift k (space k p)

theorem evalSpace (k : Nat) (p : List K) (x : K) :
    evaluate (space k p) x = evaluate p (x^(k+1)) := by
  induction p with
  | nil => rfl
  | cons a p ih =>
    simp only [space, evaluate, evalShift, ih, Semiring.pow_succ]
    grind

/-- Lay out residue j starting at degree j with stride k+1. Adding these
disjoint coefficient lists restores the producer's low-degree-first ordering. -/
private def flattenResidues (k : Nat) : List (List K) → List K
  | [] => []
  | p :: rows => CompositionPolynomial.add (space k p) (shift 1 (flattenResidues k rows))

private theorem evalFlatten (k : Nat) (rows : List (List K)) (x : K) :
    evaluate (flattenResidues k rows) x = Quotient.fromResidues rows (k+1) x := by
  induction rows with
  | nil => rfl
  | cons p rows ih =>
    simp only [flattenResidues, CompositionPolynomial.eval_add, evalShift, evalSpace,
      Semiring.pow_one, ih, Quotient.fromResidues, List.map_cons, evaluate]

/-- Flat q77 quotient recovered from the numerator's descending divisions. -/
def quotient (numerator : Fin 65536 → List K) : List K :=
  flattenResidues 65535 ((List.ofFn numerator).map (fun p => (Quotient.divide p).2))

/-- Every coefficient in residue j lies at degree start+j+stride*i below bound. -/
private def rowsFit (stride start bound : Nat) : List (List K) → Prop
  | [] => True
  | p :: rows => (∀ i < p.length, start + stride*i < bound) ∧
      rowsFit stride (start+1) bound rows

omit [Field K] in
private theorem fitsOfFn {n stride start bound : Nat} (rows : Fin n → List K)
    (h : ∀ j i, i < (rows j).length → start + j.val + stride*i < bound) :
    rowsFit stride start bound (List.ofFn rows) := by
  induction n generalizing start with
  | zero => simp [rowsFit]
  | succ n ih =>
    rw [List.ofFn_succ]
    refine ⟨fun i hi => by simpa using h 0 i hi, ih (fun j => rows j.succ) ?_⟩
    intro j i hi
    have hj := h j.succ i hi
    simp only [Fin.val_succ] at hj
    omega

private theorem divisionLength (p : List K) :
    (Quotient.divide p).2.length = p.length-1 := by
  match p with
  | [] | [_] => rfl
  | _ :: b :: rest =>
    change (Quotient.divide (b :: rest)).2.length + 1 = _
    rw [divisionLength (b :: rest)]
    simp

private theorem divisionFits (stride start bound : Nat) (rows : List (List K))
    (fit : rowsFit stride start (stride+bound) rows) :
    rowsFit stride start bound (rows.map (fun row => (Quotient.divide row).2)) := by
  induction rows generalizing start with
  | nil => trivial
  | cons p rows ih =>
    refine ⟨?_, ih (start+1) fit.2⟩
    intro i hi
    rw [divisionLength] at hi
    have h := fit.1 (i+1) (by omega)
    rw [Nat.mul_add, Nat.mul_one] at h
    omega

theorem spaceLength (k : Nat) (a : K) (p : List K) :
    (space k (a :: p)).length = 1 + (k+1)*p.length := by
  induction p generalizing a with
  | nil => simp [space, shift]
  | cons b p ih =>
    have h : (space k (b :: p)).length = 1 + (k+1)*p.length := ih b
    change (List.replicate k (0:K) ++ space k (b :: p)).length + 1 = _
    rw [List.length_append, List.length_replicate, h, List.length_cons, Nat.mul_succ]
    omega

private theorem flattenBound (k start bound : Nat) (rows : List (List K))
    (fit : rowsFit (k+1) start bound rows) :
    (flattenResidues k rows).length ≤ bound-start := by
  induction rows generalizing start with
  | nil => simp [flattenResidues]
  | cons p rows ih =>
    rw [flattenResidues, CompositionPolynomial.length_add]
    refine Nat.max_le.mpr ⟨?_, ?_⟩
    · cases p with
      | nil => simp [space]
      | cons a p =>
        rw [spaceLength]
        have h := fit.1 p.length (by simp)
        omega
    · have h := ih (start+1) fit.2
      cases e : flattenResidues k rows with
      | nil => simp [shift]
      | cons a p =>
        rw [e, List.length_cons] at h
        simp only [shift, List.length_append, List.length_replicate, List.length_cons]
        omega

private theorem dividedLength {n : Nat} (k bound : Nat) (rows : Fin n → List K)
    (degree : ∀ j i, i < (rows j).length → j.val + (k+1)*i < k+1+bound) :
    (flattenResidues k ((List.ofFn rows).map (fun p => (Quotient.divide p).2))).length ≤ bound := by
  have fit := fitsOfFn (stride := k+1) (start := 0) (bound := k+1+bound) rows
    (fun j i h => by simpa only [Nat.zero_add] using degree j i h)
  exact flattenBound k 0 bound _ (divisionFits (k+1) 0 bound _ fit)

/-- The producer's exclusive numerator degree bound 196803 implies its exact
quotient contains at most 131267 coefficients. Short and empty chains are allowed. -/
theorem quotient_extent (numerator : Fin 65536 → List K)
    (degree : ∀ j i, i < (numerator j).length → j.val + 65536*i < 196803) :
    (quotient numerator).length ≤ 131267 := by
  exact dividedLength 65535 131267 numerator degree

/-- The actual take/drop split at N reconstructs even a quotient shorter than N,
in which case the high polynomial is empty. -/
theorem eval_split (q : List K) (n : Nat) (x : K) :
    evaluate (q.take n) x + x^n * evaluate (q.drop n) x = evaluate q x := by
  by_cases h : q.length ≤ n
  · simp only [List.take_of_length_le h, List.drop_of_length_le h, evaluate,
      Semiring.mul_zero, Semiring.add_zero]
  · have hlen : (q.take n).length = n := by simp only [List.length_take]; omega
    have he := Algebra.evalAppend (q.take n) (q.drop n) x
    rw [List.take_append_drop, hlen] at he
    exact he.symm

/-- The structural producer inputs and the successful remainder check, for every
choice of trace masks. Each chain contains the numerator's active coefficients
through the admitted exclusive bound, with any later zero padding omitted. -/
structure Inputs (B : Type u) (K : Type v) [Field K] where
  trace : Columns B
  extent : ∀ j, (trace j).length = 65536
  numerator : Pads B → Fin 65536 → List K
  remainder : ∀ r j, (Quotient.divide (numerator r j)).1 = 0
  degree : ∀ r j i, i < (numerator r j).length → j.val + 65536*i < 196803

def Inputs.masked (u : Inputs B K) : MaskedCoefficients.Inputs B K where
  trace := u.trace
  extent := u.extent
  split := fun r => let q := quotient (u.numerator r); (q.take 65536, q.drop 65536)
  low := fun r => by simp only [List.length_take]; omega
  high := fun r => by
    simp only [List.length_drop]
    have h := quotient_extent (u.numerator r) (u.degree r)
    omega

omit [Field B] in
/-- At every point the reconstructed unmasked quotient times X^N−1 equals
the complete numerator. This statement also covers points on the trace subgroup. -/
theorem split_identity (u : Inputs B K) (r : Pads B) (x : K) :
    (x^65536-1) * ((MaskedCoefficients.quotientAt u.masked r x).1 +
      x^65536*(MaskedCoefficients.quotientAt u.masked r x).2) =
    Quotient.fromResidues (List.ofFn (u.numerator r)) 65536 x := by
  simp only [MaskedCoefficients.quotientAt, Inputs.masked, eval_split, quotient, evalFlatten]
  symm
  apply Quotient.accepted_at_every_point
  intro p hp
  obtain ⟨j, rfl⟩ := List.mem_ofFn.mp hp
  exact u.remainder r j

/-- For every fixed q77 view, zero-remainder division and the actual N-split
supply quotient validity. The AIR correspondence is required only for the
numerator at the OOD point and the decoded query points. -/
theorem honest_view [IsCharP B modulus] [DecidableEq K] (m : Map B K) (σ : Map K K)
    (frobenius : ∀ x, σ.apply x = x^modulus)
    (fixed : ∀ x, σ.apply x = x ↔ ∃ b, m.apply b = x)
    (period : ∀ x, σ.apply (σ.apply (σ.apply (σ.apply x))) = x)
    {tape indices : List Nat} (decoded : decode tape = some indices)
    (z lambda : K) (ood : ¬ ∃ b, m.apply b = z) (a b : Inputs B K) (air : Air K) :
    let rot := m.apply ((Geometry.initialRoot : B)^128)
    let nodes := indices.map fun i => m.apply (queryPoint i)
    let agrees := fun (u : Inputs B K) => ∀ r x, x ∈ z :: nodes →
      Quotient.fromResidues (List.ofFn (u.numerator r)) 65536 x =
        air x (row m u.trace r x) (row m u.trace r (rot*x))
    let src := fun (u : Inputs B K) =>
      MaskedCoefficients.source m u.masked z (rot*z) lambda (CompositionView.nonsingular m z ood).1
    agrees a → agrees b → ∃ s : Translation B K, ∀ c : Coins B K,
      s.backward (s.forward c) = c ∧ s.forward (s.backward c) = c ∧
      ∀ {Fri : Type w} (fri : CompositionPad K → Fri),
        (src b).answers m (s.forward c) nodes z (rot*z) fri =
          (src a).answers m c nodes z (rot*z) fri := by
  intro rot nodes agrees src ha hb
  exact MaskedCoefficients.honest_view m σ frobenius fixed period decoded z lambda ood
    a.masked b.masked air (fun r x hx => (split_identity a r x).trans (ha r x hx))
    (fun r x hx => (split_identity b r x).trans (hb r x hx))

end Fastpq.AirQuotientView
