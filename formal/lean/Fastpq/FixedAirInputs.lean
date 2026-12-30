import Fastpq.ProfileDegree

/-! Algebraic disclosure and quotient completeness for valid unmasked traces
under the structural degree check of the public hash program. -/

-- Rust: crates/fastpq_prover/src/backend/deep_masked_quotient.rs::fn build(
-- Rust: crates/fastpq_prover/src/backend/compact_transfer_air.rs::fn evaluate_into(
-- Rust: crates/fastpq_prover/src/backend/deep_polynomial.rs::fn compose(&self, lambda:

namespace Fastpq.FixedAirInputs
open Lean.Grind Fastpq.OpeningPrivacy Fastpq.FixedColumnGeometry
open Fastpq.QuerySampler (modulus)
variable {B K : Type} [Field B] [Field K] [IsCharP B modulus] [IsCharP K modulus]
variable [DecidableEq B] [DecidableEq K]

/-- The source-side obligations for the compiled relation. -/
structure Witness (m : Map B K) (d : PublicData K) where
  trace : OpeningView.Columns B
  extent : ∀ j, (trace j).length = 65536
  valid : ∀ i, ∀ e ∈ d.baseResidues trace i, e = 0

omit [IsCharP K modulus] in
theorem Witness.degree {m : Map B K} {d : PublicData K} (w : Witness m d) :
    AirNumerator.Bounded (d.air m) m w.trace :=
  ProfileDegree.bounded m d w.trace w.extent

def Witness.divided {m : Map B K} {d : PublicData K} (w : Witness m d) :
    AirQuotientView.Inputs B K :=
  AirNumerator.divisionInput w.trace w.extent
    (AirNumerator.samples m d.ledger d.statement d.alphas d.prover w.trace)
    (AirNumerator.valid_remainders m d.ledger d.statement d.alphas d.prover (d.checker m)
      (fun i _ => source_agreement m d i) w.trace w.degree (valid_of_rows m d w.trace w.valid))

theorem Witness.opens {m : Map B K} {d : PublicData K} (w : Witness m d)
    (r : OpeningView.Pads B) (x : K) :
    Quotient.fromResidues (List.ofFn (w.divided.numerator r)) 65536 x =
      d.air m x (OpeningView.row m w.trace r x)
        (OpeningView.row m w.trace r (m.apply (rotation : B)*x)) :=
  AirNumerator.numerator_at m d.ledger d.statement d.alphas d.prover (d.checker m)
    (fun i _ => source_agreement m d i) w.trace w.degree r x

/-- Original valid, bounded witnesses for the same compiled relation induce the
same algebraic disclosure after a bijection on the independent q77 pad coins. -/
theorem compiled_honest_view (m : Map B K) (σ : Map K K)
    (frobenius : ∀ x, σ.apply x = x^modulus)
    (fixed : ∀ x, σ.apply x = x ↔ ∃ b, m.apply b = x)
    (period : ∀ x, σ.apply (σ.apply (σ.apply (σ.apply x))) = x)
    {tape indices : List Nat} (decoded : QuerySampler.decode tape = some indices)
    (z lambda : K) (ood : ¬ ∃ b, m.apply b = z) (d : PublicData K) (a b : Witness m d) :
    let rot := m.apply (rotation : B)
    let nodes := indices.map fun i => m.apply (OpeningPrivacy.queryPoint i)
    let src := fun (w : Witness m d) => MaskedCoefficients.source m w.divided.masked z (rot*z)
      lambda (CompositionView.nonsingular m z ood).1
    ∃ s : FixedView.Translation B K, ∀ c : FixedView.Coins B K,
      s.backward (s.forward c) = c ∧ s.forward (s.backward c) = c ∧
      ∀ {Fri : Type} (fri : FixedView.CompositionPad K → Fri),
        (src b).answers m (s.forward c) nodes z (rot*z) fri =
          (src a).answers m c nodes z (rot*z) fri :=
  AirQuotientView.honest_view m σ frobenius fixed period decoded z lambda ood
    a.divided b.divided (d.air m) (fun r x _ => a.opens r x) (fun r x _ => b.opens r x)

end Fastpq.FixedAirInputs
