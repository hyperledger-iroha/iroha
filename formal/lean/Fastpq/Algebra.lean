import Sumeragi.AvailabilityInterpolation
import Fastpq.AlgebraTerminal

/-!
# FASTPQ coefficient and fiber folds

Both ordinary and AXT use the same five FRI reductions. Each prover coefficient is the
Horner evaluation at β of one consecutive arity-sized block. On a fiber with y^r = z,
the original polynomial restricts to one polynomial in y of degree less than r.
Interpolating its values at β gives the producer's next-layer value at z.

The statements here use exact field arithmetic. QueryPathsAlgebra instantiates the
distinct coset nodes, ordered openings and radix-two butterfly for all five q77 rounds.
-/
-- Rust: crates/fastpq_prover/src/backend/deep_geometry.rs::const LDE_ROOT:
-- Rust: crates/fastpq_prover/src/backend/deep_geometry.rs::const FRI_ARITIES:
-- Rust: crates/fastpq_prover/src/backend/deep_geometry.rs::const FRI_LENGTHS:
-- Rust: crates/fastpq_prover/src/backend/deep_geometry.rs::const FRI_DEGREES:
-- Rust: crates/fastpq_prover/src/backend/deep_geometry.rs::fn new()
-- Rust: crates/fastpq_prover/src/backend/deep_coefficient_replay.rs::fn fold_coefficients(
-- Rust: crates/fastpq_prover/src/backend/fri_fold.rs::fn new(arity:
-- Rust: crates/fastpq_prover/src/backend/fri_fold.rs::fn fold_coset(
-- Rust: crates/fastpq_prover/src/backend/fri_fold.rs::fn fold_canonical(

namespace Fastpq.Algebra

open Lean.Grind
open Sumeragi.Availability.Interpolation (evaluate interpolate recoversAny)
variable {F : Type u}

/-- Split the exact source extent into the contiguous blocks consumed by `chunks_exact`. -/
private def blocks (arity : Nat) : Nat → List F → List (List F)
  | 0, _ => []
  | n + 1, p => p.take arity :: blocks arity n (p.drop arity)

private theorem blockCount (arity n : Nat) (p : List F) :
    (blocks arity n p).length = n := by
  induction n generalizing p <;> simp_all [blocks]

private theorem blockWidth (arity n : Nat) (p : List F) (size : p.length = n * arity) :
    ∀ block ∈ blocks arity n p, block.length = arity := by
  induction n generalizing p with
  | zero => simp [blocks]
  | succ n ih =>
    rw [Nat.succ_mul] at size
    intro block mem
    simp only [blocks, List.mem_cons] at mem
    rcases mem with rfl | mem
    · simp [size]
    · apply ih _ _ _ mem
      simp [size]

private theorem flattenBlocks (arity n : Nat) (p : List F) (size : p.length = n * arity) :
    (blocks arity n p).flatten = p := by
  induction n generalizing p with
  | zero => simp_all [blocks]
  | succ n ih =>
    rw [Nat.succ_mul] at size
    have tailSize : (p.drop arity).length = n * arity := by simp [size]
    simp [blocks, ih _ tailSize]

variable [Field F]

/-- Mathematical image of the exact source extent and arity guards, followed by Horner.
The caller supplies the fixed profile's next coefficient count. -/
def fold (arity count : Nat) (β : F) (p : List F) : Option (List F) :=
  if 0 < arity ∧ p.length = count * arity then
    some ((blocks arity count p).map (fun b => evaluate b β))
  else none

/-- Every accepted fold consumes the exact extent and returns the stated lower degree bound. -/
theorem foldExtent {r n : Nat} {β : F} {p q : List F} (ok : fold r n β p = some q) :
    0 < r ∧ p.length = n * r ∧ q.length = n := by
  unfold fold at ok
  split at ok
  · obtain ⟨positive, extent⟩ := ‹0 < r ∧ p.length = n * r›
    cases ok
    simp [positive, extent, blockCount]
  · contradiction

/-- Every exact input with a positive arity completes the arithmetic reduction. -/
theorem foldComplete {r n : Nat} {p : List F} (β : F) (positive : 0 < r)
    (size : p.length = n * r) : ∃ q, fold r n β p = some q ∧ q.length = n := by
  exact ⟨(blocks r n p).map (fun b => evaluate b β), by simp [fold, positive, size],
    by simp [blockCount]⟩

private def combine (z : F) : List F → List F → List F
  | [], q => q.map (fun c => z * c)
  | a :: p, [] => a :: p
  | a :: p, b :: q => (a + z * b) :: combine z p q

private theorem combineBound (z : F) (p q : List F) :
    (combine z p q).length ≤ max p.length q.length := by
  induction p generalizing q with
  | nil => simp [combine]
  | cons a p ih =>
    cases q with
    | nil => simp [combine]
    | cons b q => simpa [combine] using ih q

private theorem evalScale (z x : F) (p : List F) :
    evaluate (p.map (fun c => z * c)) x = z * evaluate p x := by
  induction p with
  | nil => simp only [List.map_nil, evaluate]; grind
  | cons a p ih => simp only [List.map_cons, evaluate]; rw [ih]; grind

private theorem evalCombine (z x : F) (p q : List F) :
    evaluate (combine z p q) x = evaluate p x + z * evaluate q x := by
  induction p generalizing q with
  | nil => simp only [combine, evalScale, evaluate]; grind
  | cons a p ih =>
    cases q with
    | nil => simp only [combine, evaluate]; grind
    | cons b q => simp only [combine, evaluate]; rw [ih]; grind

/-- Coefficients of the polynomial in the fiber coordinate at one folded point.
Column j is the Horner reduction down the jth column of the coefficient blocks. -/
private def fiberPolynomial (z : F) : List (List F) → List F
  | [] => []
  | b :: bs => combine z b (fiberPolynomial z bs)

private theorem fiberDegree (r : Nat) (z : F) (bs : List (List F))
    (width : ∀ b ∈ bs, b.length = r) : (fiberPolynomial z bs).length ≤ r := by
  induction bs with
  | nil => simp [fiberPolynomial]
  | cons b bs ih =>
    exact Nat.le_trans (combineBound _ _ _) (Nat.max_le.mpr ⟨(Nat.le_of_eq (width b (.head _))),
      (ih (fun c h => width c (.tail b h)))⟩)

/-- Appending a coefficient block shifts it by the exact length of the prefix. -/
theorem evalAppend (p q : List F) (y : F) :
    evaluate (p ++ q) y = evaluate p y + y^p.length * evaluate q y := by
  induction p with
  | nil => simp only [List.nil_append, evaluate, List.length_nil, Semiring.pow_zero]; grind
  | cons a p ih =>
    simp only [List.cons_append, evaluate, List.length_cons, Semiring.pow_succ]
    rw [ih]
    grind

private theorem restrictFiber (r : Nat) (z y : F) (point : y^r = z) (bs : List (List F))
    (width : ∀ b ∈ bs, b.length = r) :
    evaluate bs.flatten y = evaluate (fiberPolynomial z bs) y := by
  induction bs with
  | nil => rfl
  | cons b bs ih =>
    simp only [List.flatten_cons, fiberPolynomial, evalCombine, evalAppend,
      width b (.head _), point, ih (fun c h => width c (.tail b h))]

private theorem evaluateTransposed (β z : F) (bs : List (List F)) :
    evaluate (fiberPolynomial z bs) β = evaluate (bs.map (fun b => evaluate b β)) z := by
  induction bs with
  | nil => rfl
  | cons b bs ih => simp only [fiberPolynomial, evalCombine, List.map_cons, evaluate, ih]

/-- A complete fiber of r distinct samples at the same rth power determines a unique
evaluation at every extension-field challenge. For an honest source this is exactly
the value of the lower-degree polynomial computed by the coefficient producer. -/
theorem fiberAgreesWithProducer (r n : Nat) (β z : F) (p q nodes : List F)
    (produced : fold r n β p = some q) (distinct : nodes.Nodup) (arity : nodes.length = r)
    (onFiber : ∀ y ∈ nodes, y^r = z) :
    interpolate nodes (evaluate p) β = evaluate q z := by
  obtain ⟨positive, size, _⟩ := foldExtent produced
  simp only [fold, positive, size, and_self, if_true, Option.some.injEq] at produced
  subst q
  let bs := blocks r n p
  have width := blockWidth r n p size
  have degree := fiberDegree r z bs width
  have samples : ∀ y ∈ nodes, evaluate p y = evaluate (fiberPolynomial z bs) y := by
    intro y member
    simpa only [bs, flattenBlocks r n p size] using restrictFiber r z y (onFiber y member) bs width
  exact (recoversAny nodes distinct _ (arity ▸ degree) _ samples β).trans
    (evaluateTransposed β z bs)

/-- The exact five coefficient reductions used by the shared DEEP proof engine. -/
def profileFold (p : List F) (β₀ β₁ β₂ β₃ β₄ : F) : Option (List F) := do
  let a ← fold 16 8192 β₀ p
  let b ← fold 16 512 β₁ a
  let c ← fold 8 64 β₂ b
  let d ← fold 8 8 β₃ c
  fold 4 2 β₄ d

/-- For every exact initial extent and every tuple of challenges, all five reductions
complete, and the resulting terminal polynomial is affine at every domain point. -/
theorem profileReachesAffine (p : List F) (size : p.length = 131072) (β₀ β₁ β₂ β₃ β₄ : F) :
    ∃ q a b, profileFold p β₀ β₁ β₂ β₃ β₄ = some q ∧ ∀ z, evaluate q z = a + z*b := by
  obtain ⟨p₁, h₁, s₁⟩ := foldComplete (r := 16) (n := 8192) β₀ (by decide) size
  obtain ⟨p₂, h₂, s₂⟩ := foldComplete (r := 16) (n := 512) β₁ (by decide) s₁
  obtain ⟨p₃, h₃, s₃⟩ := foldComplete (r := 8) (n := 64) β₂ (by decide) s₂
  obtain ⟨p₄, h₄, s₄⟩ := foldComplete (r := 8) (n := 8) β₃ (by decide) s₃
  obtain ⟨q, h₅, s₅⟩ := foldComplete (r := 4) (n := 2) β₄ (by decide) s₄
  have result : profileFold p β₀ β₁ β₂ β₃ β₄ = some q := by
    simp [profileFold, h₁, h₂, h₃, h₄, h₅]
  match q, s₅ with
  | [a, b], _ => exact ⟨_, a, b, result, fun z => by simp only [evaluate]; grind⟩

/-- End-to-end arithmetic completeness of the five reductions and the complete
terminal degree test (n = 128 in the fixed profile) for ordinary and AXT. Evaluation of the produced
coefficients generates the vector consumed by the verifier. -/
theorem profilePassesTerminal (d : Terminal.Domain F)
    (p : List F) (size : p.length = 131072) (β₀ β₁ β₂ β₃ β₄ : F) :
    ∃ q, profileFold p β₀ β₁ β₂ β₃ β₄ = some q ∧
      Terminal.accepts d (fun j => evaluate q (d.offset * d.generator^j)) := by
  obtain ⟨q, a, b, result, affine⟩ := profileReachesAffine p size β₀ β₁ β₂ β₃ β₄
  exact ⟨q, result, Terminal.affineIsAccepted _ _ a b
    (fun j _ => by rw [affine]; grind)⟩

end Fastpq.Algebra
