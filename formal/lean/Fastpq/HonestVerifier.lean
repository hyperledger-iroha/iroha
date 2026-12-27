import Fastpq.FixedAirInputs
import Fastpq.CompositionFri

/-! Algebraic completeness of the q77 out-of-domain check, five query folds and
terminal scan for one original witness and one choice of all producer masks. -/

-- Rust: crates/fastpq_prover/src/backend/deep_geometry.rs::fn check_ood(
-- Rust: crates/fastpq_prover/src/backend/deep_composition.rs::fn new(z: F, trace_root:
-- Rust: crates/fastpq_prover/src/backend/deep_prover.rs::fn commit_ood_composition<
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn walk_chains(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn check_terminal_degree(

namespace Fastpq.HonestVerifier
open Lean.Grind Fastpq.FixedAirInputs Fastpq.FixedColumnGeometry Fastpq.FixedView
open Fastpq.OpeningPrivacy Fastpq.MaskedCoefficients
open Fastpq.QueryPaths Fastpq.QueryPathsAlgebra
open Fastpq.QuerySampler (modulus)
variable {B K : Type} [Field B] [Field K] [IsCharP B modulus] [IsCharP K modulus]
variable [DecidableEq B] [DecidableEq K]

/-- Applied to canonical field values of the fixed shape, this is the scalar
comparison in check_ood, with the first quotient chunk at degree zero. -/
def oodAccepts (air : Air K) (z : K) (opened : OodAnswers K) : Bool :=
  decide (air z opened.current opened.next =
    (z^65536-1)*(opened.quotient.1 + z^65536*opened.quotient.2))

/-- A valid witness passes the OOD comparison with its actual randomized chunks
and both of its masked trace rows. -/
theorem honest_ood (m : Map B K) (d : PublicData K) (w : Witness m d)
    (coins : Coins B K) (z lambda : K) (outside : ¬ ∃ b, m.apply b = z) :
    let zNext := m.apply (rotation : B)*z
    let src := source m w.divided.masked z zNext lambda (CompositionView.nonsingular m z outside).1
    oodAccepts (d.air m) z (src.ood m coins.trace coins.quotient z zNext) = true := by
  intro zNext src
  apply _root_.decide_eq_true
  let q := quotientAt w.divided.masked coins.trace z
  let t := padEval identityMap coins.quotient z
  have actual := (AirQuotientView.split_identity w.divided coins.trace z).trans (w.opens coins.trace z)
  have masks := (Quotient.masks_preserve z 65536 q.1 q.2 t 0 0).1
  change d.air m z (OpeningView.row m w.trace coins.trace z) (OpeningView.row m w.trace coins.trace zNext) =
    (z^65536-1)*((q.1+z^65536*t)+z^65536*(q.2-t))
  rw [masks]
  exact actual.symm

/-- The witness supplies original trace coefficients and valid unmasked AIR
slots. For any masks, admitted query tape, off-base z, and folding challenges,
its masked OOD opening passes, the honest coefficient producer completes, and
the resulting five folds have an accepted terminal polynomial. Authentication
of the honest round openings yields an accepting q77 query walk. -/
theorem algebraic_completeness (m : Map B K) (d : PublicData K) (w : Witness m d)
    (coins : Coins B K) (z lambda : K) (outside : ¬ ∃ b, m.apply b = z)
    (β₀ β₁ β₂ β₃ β₄ : K) (auth : Nat → Leaves K → Bool)
    {tape qs : List Nat} (decoded : QuerySampler.decode tape = some qs) :
    let zNext := m.apply (rotation : B)*z
    let u := w.divided.masked
    let src := source m u z zNext lambda (CompositionView.nonsingular m z outside).1
    let opened := src.ood m coins.trace coins.quotient z zNext
    let p := List.ofFn fun i => coins.composition i + src.deep coins.trace coins.quotient i
    let atIndex := CompositionFri.openingValue m src coins z zNext lambda
    let initial := qs.map fun i => (i, atIndex i)
    oodAccepts (d.air m) z opened = true ∧
    CompositionPolynomial.compose z zNext lambda (List.ofFn coins.composition)
      (List.ofFn (tracePolynomial m u coins.trace)) (quotientPolynomials u coins.trace coins.quotient).1
      (quotientPolynomials u coins.trace coins.quotient).2 = some p ∧
    ∃ os q, coefficientOracles p β₀ β₁ β₂ β₃ β₄ auth = some (os,q) ∧
      Algebra.profileFold p β₀ β₁ β₂ β₃ β₄ = some q ∧
      Algebra.Terminal.accepts (Geometry.terminalDomain K) (fun j => ((terminalVector q)[j]?).getD 0) ∧
      (Authenticates os initial →
        verifyQ77 tape atIndex (encode os initial) (terminalVector q) = true) := by
  intro zNext u src opened p atIndex initial
  exact ⟨honest_ood m d w coins z lambda outside,
    CompositionFri.masked_query_completeness m u coins z lambda outside β₀ β₁ β₂ β₃ β₄ auth decoded⟩

end Fastpq.HonestVerifier
