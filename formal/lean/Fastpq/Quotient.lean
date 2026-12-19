import Sumeragi.AvailabilityInterpolation

/-! Exact division of the AIR numerator by X^N − 1. The descending Rust loop
transfers the coefficient at degree d to d−N. Thus each residue class modulo N
is independent. Its low-to-high coefficients form a polynomial in Y = X^N.
The model starts after the prover has checked the numerator extent and bound. -/

-- Rust: crates/fastpq_prover/src/backend/polynomial_division.rs::fn divide(self, numerator:
-- Rust: crates/fastpq_prover/src/backend/quotient_pair_masking.rs::fn apply(&self, quotient:
-- Rust: crates/fastpq_prover/src/backend/deep_geometry.rs::fn check_ood(
-- Rust: crates/fastpq_prover/src/backend/deep_masked_replay.rs::fn coefficient(&self, column:

namespace Fastpq.Quotient
open Lean.Grind
open Sumeragi.Availability.Interpolation (evaluate)
variable {F : Type u} [Field F]

/-- The high coefficient becomes a quotient coefficient and is added to the
next lower coefficient of this same residue. The final low coefficient is the remainder. -/
def divide : List F → F × List F
  | [] => (0, [])
  | [a] => (a, [])
  | a :: b :: rest =>
    let (carry, quotient) := divide (b :: rest)
    (a + carry, carry :: quotient)

/-- The computed quotient and remainder reconstruct every evaluation of the
original coefficient chain, including when the prover will reject the remainder. -/
theorem division_identity (p : List F) (y : F) :
    evaluate p y = (divide p).1 + (y-1) * evaluate (divide p).2 y := by
  match p with
  | [] => simp only [divide, evaluate]; grind
  | [a] => simp only [divide, evaluate]; grind
  | a :: b :: rest =>
    change a + y * evaluate (b :: rest) y =
      a + (divide (b :: rest)).1 + (y - 1) *
        ((divide (b :: rest)).1 + y * evaluate (divide (b :: rest)).2 y)
    rw [division_identity (b :: rest) y]
    grind

/-- Coefficients of r + (Y−1)q by subtraction of adjacent coefficients of q. -/
def numerator (r : F) : List F → List F
  | [] => [r]
  | q :: qs => (r-q) :: numerator q qs

/-- Completeness. For every quotient, even with leading zero coefficients,
descending division recovers its entire vector and the exact remainder. -/
theorem recover_quotient (r : F) (q : List F) : divide (numerator r q) = (r, q) := by
  induction q generalizing r with
  | nil => rfl
  | cons a q ih =>
    have hs := ih a
    cases h : numerator a q with
    | nil => cases q <;> simp [numerator] at h
    | cons b rest =>
      rw [h] at hs
      simp only [numerator, h, divide, hs]
      congr 1
      grind

/-- A polynomial represented by its coefficient chains, residue zero first. -/
def fromResidues (rows : List (List F)) (n : Nat) (x : F) : F :=
  evaluate (rows.map (fun row => evaluate row (x^n))) x

/-- Dividing every residue yields the ordinary univariate identity for every
value of X. For the Rust layout, row i consists of degrees i, i+N, i+2N, ... -/
theorem reconstruct (rows : List (List F)) (n : Nat) (x : F) :
    fromResidues rows n x = evaluate (rows.map (fun row => (divide row).1)) x +
      (x^n - 1) * fromResidues (rows.map (fun row => (divide row).2)) n x := by
  induction rows with
  | nil => simp only [fromResidues, List.map_nil, evaluate]; grind
  | cons row rows ih =>
    change evaluate row (x^n) + x * fromResidues rows n x =
      (divide row).1 + x * evaluate _ x + (x^n - 1) *
        (evaluate (divide row).2 (x^n) + x * fromResidues _ n x)
    rw [division_identity row, ih]
    grind

private theorem zero_remainder (rows : List (List F)) (x : F)
    (ok : ∀ row ∈ rows, (divide row).1 = 0) :
    evaluate (rows.map (fun row => (divide row).1)) x = 0 := by
  induction rows with
  | nil => rfl
  | cons row rows ih =>
    simp only [List.map_cons, evaluate, ok row (by simp),
      ih (fun r h => ok r (List.mem_cons_of_mem _ h))]
    grind

/-- A zero remainder makes the producer's quotient identity hold at all
points, including every point of the execution subgroup. -/
theorem accepted_at_every_point (rows : List (List F)) (n : Nat)
    (ok : ∀ row ∈ rows, (divide row).1 = 0) (x : F) :
    fromResidues rows n x = (x^n - 1) * fromResidues (rows.map (fun row => (divide row).2)) n x := by
  rw [reconstruct rows, zero_remainder rows x ok]
  grind

/-- Independent pair masking preserves the reconstructed quotient at the verifier's
OOD point, and the vanishing mask preserves every execution-subgroup trace value. -/
theorem masks_preserve (x : F) (n : Nat) (lo hi t trace r : F) :
    (lo + x^n*t) + x^n*(hi-t) = lo + x^n*hi ∧
    (x^n = 1 → trace + (x^n-1)*r = trace) := by
  constructor <;> grind

end Fastpq.Quotient
