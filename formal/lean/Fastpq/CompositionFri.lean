import Fastpq.MaskedCoefficients
import Fastpq.QueryPathsAlgebra

/-! Honest q77 FRI completeness from the prover's masked trace and quotient
coefficients to the verifier's reconstruction of the initial query values. -/

-- Rust: crates/fastpq_prover/src/backend/deep_prover.rs::fn commit_ood_composition<
-- Rust: crates/fastpq_prover/src/backend/deep_prover.rs::fn commit_fri_layers<
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn walk_chains(

namespace Fastpq.CompositionFri
open Lean.Grind Fastpq.FixedView Fastpq.MaskedCoefficients Fastpq.OpeningPrivacy
open Fastpq.QueryPaths Fastpq.QueryPathsAlgebra Fastpq.QuerySampler
open Sumeragi.Availability.Interpolation (evaluate)
attribute [local instance] Semiring.natCast
variable {B : Type u} {K : Type} [Field B] [Field K]

private theorem mapNat (m : Map B K) (n : Nat) : m.apply (n : B) = (n : K) := by
  induction n with
  | zero => simp only [Semiring.natCast_zero, m.zero]
  | succ n ih => simp only [Semiring.natCast_succ, m.add, m.one, ih]

private theorem mapPower (m : Map B K) (x : B) (n : Nat) : m.apply (x^n) = (m.apply x)^n := by
  induction n with
  | zero => simp only [Semiring.pow_zero, m.one]
  | succ n ih => simp only [Semiring.pow_succ, m.mul, ih]

variable [IsCharP B modulus]

private theorem mapQueryPoint (m : Map B K) (i : Nat) : m.apply (queryPoint i) = (point 1 i : K) := by
  simp only [queryPoint, point, m.mul, mapPower, mapNat, Semiring.pow_one, Nat.one_mul]

/-- The initial query value reconstructed from the current row, quotient pair,
independent composition-mask opening and shared OOD answers. -/
def openingValue (m : Map B K) (w : Source B K) (c : Coins B K) (z zNext lambda : K) (i : Nat) : K :=
  let x := m.apply (queryPoint i)
  let query := w.query m c x
  query.mask + CompositionView.batched z zNext lambda x query.current query.quotient
    (w.ood m c.trace c.quotient z zNext)

/-- At every initial coset coordinate the coefficient vector returned by the
masked producer evaluates to the verifier's opened DEEP expression. -/
theorem opening_evaluation [DecidableEq K] (m : Map B K) (u : Inputs B K) (c : Coins B K)
    (z lambda : K) (ood : ¬ ∃ b, m.apply b = z) :
    let zNext := m.apply ((Geometry.initialRoot : B)^128)*z
    let w := source m u z zNext lambda (CompositionView.nonsingular m z ood).1
    let p := List.ofFn fun j => c.composition j + w.deep c.trace c.quotient j
    (fun i => evaluate p (point 1 i)) = openingValue m w c z zNext lambda := by
  intro zNext w p
  have geo := CompositionView.nonsingular m z ood
  obtain ⟨lo, hi⟩ := quotientExtents u c.trace c.quotient
  obtain ⟨poly, produced, _, values⟩ := CompositionPolynomial.q77_complete z zNext lambda
    (tracePolynomial m u c.trace) (quotientPolynomials u c.trace c.quotient).1
    (quotientPolynomials u c.trace c.quotient).2 (List.ofFn c.composition) geo.1
    (fun j => by rw [traceExtent]; decide) (by rw [lo]; decide)
    (Nat.le_trans hi (by decide)) List.length_ofFn
  have raw := masked_coefficients m u z zNext lambda geo.1 c
  have same : p = poly := Option.some.inj (raw.symm.trans produced)
  funext i
  let x := m.apply (queryPoint i)
  have atPoint := values x (geo.2 (queryPoint i)).1 (geo.2 (queryPoint i)).2
  simp only [trace_at, chunks_at] at atPoint
  rw [same, ← mapQueryPoint m i]
  simpa only [openingValue, Source.query, Source.ood, CompositionView.batched,
    padEval, identityMap, List.map_id] using atPoint

/-- For every successful query tape and every five fold challenges, the raw
masked coefficient producer supplies all five query oracles and an accepted
terminal. Authentication of their honest openings completes the q77 walk
starting at values reconstructed independently from the DEEP openings. -/
theorem masked_query_completeness [IsCharP K modulus] [DecidableEq K]
    (m : Map B K) (u : Inputs B K) (c : Coins B K)
    (z lambda : K) (ood : ¬ ∃ b, m.apply b = z)
    (β₀ β₁ β₂ β₃ β₄ : K) (auth : Nat → Leaves K → Bool)
    {tape qs : List Nat} (decoded : decode tape = some qs) :
    let zNext := m.apply ((Geometry.initialRoot : B)^128)*z
    let w := source m u z zNext lambda (CompositionView.nonsingular m z ood).1
    let p := List.ofFn fun j => c.composition j + w.deep c.trace c.quotient j
    let atIndex := openingValue m w c z zNext lambda
    let initial := qs.map fun i => (i, atIndex i)
    CompositionPolynomial.compose z zNext lambda (List.ofFn c.composition)
      (List.ofFn (tracePolynomial m u c.trace)) (quotientPolynomials u c.trace c.quotient).1
      (quotientPolynomials u c.trace c.quotient).2 = some p ∧
    ∃ os q, coefficientOracles p β₀ β₁ β₂ β₃ β₄ auth = some (os, q) ∧
      Algebra.profileFold p β₀ β₁ β₂ β₃ β₄ = some q ∧
      Algebra.Terminal.accepts (Geometry.terminalDomain K)
        (fun j => ((terminalVector q)[j]?).getD 0) ∧
      (Authenticates os initial →
        verifyQ77 tape atIndex (encode os initial) (terminalVector q) = true) := by
  intro zNext w p atIndex initial
  refine ⟨masked_coefficients m u z zNext lambda (CompositionView.nonsingular m z ood).1 c, ?_⟩
  have values : (fun i => evaluate p (point 1 i)) = atIndex := opening_evaluation m u c z lambda ood
  obtain ⟨os, q, oracles, folded, terminal, walk⟩ :=
    coefficient_query_completeness p List.length_ofFn β₀ β₁ β₂ β₃ β₄ auth decoded
  refine ⟨os, q, oracles, folded, terminal, ?_⟩
  let accepts (f : Nat → K) :=
    let starts := qs.map fun i => (i, f i)
    Authenticates os starts → verifyQ77 tape f (encode os starts) (terminalVector q) = true
  exact (congrArg accepts values).mp walk

end Fastpq.CompositionFri
