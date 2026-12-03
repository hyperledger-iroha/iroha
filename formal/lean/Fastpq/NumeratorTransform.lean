import Fastpq.QuarticTransform
import Fastpq.FixedAirInputs

/-! The masked numerator uses a 2¹⁸-point coset. Its generator comes from the
2¹⁹-point profile root with stride two, and also from the 2²³-point DEEP root
with stride 32. The constructor inverts the embedded offset with quartic inversion. -/

-- Rust: crates/fastpq_prover/src/backend/deep_masked_quotient.rs::fn interpolate_numerator<
-- Rust: crates/fastpq_prover/src/backend/polynomial_transform.rs::pub(super) fn new(
-- Rust: crates/fastpq_prover/src/backend.rs::fn from_lde_parameters(
-- Rust: crates/fastpq_isi/src/params.rs::const FASTPQ_FINAL_V1: StarkParameterSet

namespace Fastpq.NumeratorTransform

open Lean.Grind Fastpq.QuarticTransform
open Fastpq.CyclotomicWord (Word)
open Fastpq.QuerySampler (modulus)
open Sumeragi.Availability.Interpolation (evaluate)
attribute [local instance] Semiring.natCast
variable {K : Type} [Field K] [IsCharP K modulus]

/-- Word-level generator returned for 2¹⁸ rows by FriDomain::from_lde_parameters. -/
def generator : Word := CyclotomicWord.power 0xa9c468a357df6e13 (2^(19-18))

def offset : Words := ⟨BitVec.ofNat 64 Geometry.initialOffset,0,0,0⟩
/-- Coefficients returned by the checked quartic field inversion in the constructor. -/
def inverseOffset : Words :=
  ((FieldInverse.inverse (offset.map BitVec.toNat)).getD FieldInverse.zero).map (BitVec.ofNat 64)

theorem generator_eq : CyclotomicWord.view (K := K) generator = (NumeratorDomain.domain K).generator := by
  rw [generator, CyclotomicWord.power_cast]
  change ((0xa9c468a357df6e13 : Nat) : K)^2 = (Geometry.initialRoot : K)^32
  have value : Geometry.initialRoot^16 % modulus = 0xa9c468a357df6e13 := by decide
  have cast := congrArg (fun n : Nat => (n:K)) value
  simp only [IsCharP.natCast_emod, Semiring.natCast_pow] at cast
  rw [← cast, Algebra.Terminal.powers]

theorem offset_eq (z : K) : read z offset = (NumeratorDomain.domain K).offset := by
  have zero : ((0 : Word).toNat : K) = 0 := Semiring.natCast_zero
  simp only [QuarticTransform.read, offset, FieldExtension.Coefficients.map, FieldExtension.evaluate, zero,
    Semiring.zero_mul, Semiring.add_zero]
  rfl

/-- Quartic inversion succeeds at the concrete, nonzero embedded q77 offset.
Its canonical output fits back into the four stored machine words. -/
theorem inverse_checked (z : K) (root : z^4 = 7) :
    FieldInverse.inverse (offset.map BitVec.toNat) = some (inverseOffset.map BitVec.toNat) := by
  obtain ⟨b, h, bounds, _⟩ := FieldBasis.inverse_at_root (offset.map BitVec.toNat) z root
    (by decide) (by decide)
  rw [inverseOffset, h, Option.getD_some]
  rcases b with ⟨a,b,c,d⟩
  obtain ⟨ha,hb,hc,hd⟩ := bounds
  have fit {k : Nat} (hk : k < modulus) : k % 2^64 = k := Nat.mod_eq_of_lt (Nat.lt_trans hk (by decide))
  simp only [FieldExtension.Coefficients.map, BitVec.toNat_ofNat, fit ha, fit hb, fit hc, fit hd]

/-- The four native inverse FFTs and the source's full untwist produce exactly
the coefficient consumed by the q77 numerator division, at every index. -/
theorem coefficient_at (z : K) (root : z^4 = 7) (v : Nat → Words) (i : Nat) (hi : i < 262144) :
    read z (interpolateLanes 18 generator inverseOffset v i) =
      AirNumerator.coefficient (fun j => read z (v j)) i :=
  interpolate_coefficient (NumeratorDomain.domain K) 18 generator (by rfl) generator_eq
    (by decide) z root offset inverseOffset (offset_eq z) (inverse_checked z root) v i hi

/-- The full coefficient list obtained from the word transform evaluates to every
input sample, in the same natural order used to gather the four replay stripes. -/
theorem recovers_at (z : K) (root : z^4 = 7) (v : Nat → Words) (j : Nat) (hj : j < 262144) :
    evaluate ((List.range 262144).map (fun k => read z (interpolateLanes 18 generator inverseOffset v k)))
      (NumeratorDomain.point j) = read z (v j) :=
  interpolate_horner (NumeratorDomain.domain K) 18 generator (by rfl) generator_eq
    (by decide) z root offset inverseOffset (offset_eq z) (inverse_checked z root) v j hj

/-- The concrete word buffer carrying a witness's masked AIR samples yields
the checked zero high tail and the compiled AIR value at every field point. -/
theorem witness_numerator {B : Type} [Field B] [IsCharP B modulus] [DecidableEq B] [DecidableEq K]
    (m : OpeningPrivacy.Map B K) (d : FixedAirInputs.PublicData K)
    (w : FixedAirInputs.Witness m d) (r : OpeningView.Pads B) (z : K) (root : z^4 = 7)
    (v : Nat → Words) (encoded : ∀ i < 262144, read z (v i) =
      AirNumerator.samples m d.ledger d.statement d.alphas d.prover w.trace r i) :
    let result := fun i => read z (interpolateLanes 18 generator inverseOffset v i)
    (∀ i, 196803 ≤ i → i < 262144 → interpolateLanes 18 generator inverseOffset v i = zero) ∧
      ∀ x, evaluate ((List.range 262144).map result) x =
        d.air m x (OpeningView.row m w.trace r x)
          (OpeningView.row m w.trace r (m.apply (FixedColumnGeometry.rotation : B)*x)) := by
  intro result
  let sample := AirNumerator.samples m d.ledger d.statement d.alphas d.prover w.trace r
  have coeff (i : Nat) (hi : i < 262144) : result i = AirNumerator.coefficient sample i := by
    rw [show result i = _ from coefficient_at z root v i hi]
    let dₙ := NumeratorDomain.domain K
    apply congrArg (fun t : K => (dₙ.n:K)⁻¹ * t * (dₙ.offset⁻¹)^i)
    apply Algebra.Terminal.sumCongr; intro j hj
    exact congrArg (fun a : K => a * ((dₙ.generator⁻¹)^i)^j) (encoded j hj)
  have bounds := AirNumerator.recovered_numerator m d.ledger d.statement d.alphas d.prover
    (d.checker m) (fun i _ => FixedAirInputs.source_agreement m d i) w.trace w.degree r
  constructor
  · intro i low hi
    exact interpolate_zero 18 generator inverseOffset v i z root ((coeff i hi).trans (bounds.1 i low hi))
  · have poly : (List.range 262144).map result = Butterfly.interpolant (NumeratorDomain.domain K) sample := by
      change (List.range 262144).map result = (List.range 262144).map (AirNumerator.coefficient sample)
      apply List.map_congr_left
      intro i hi
      exact coeff i (List.mem_range.mp hi)
    intro x
    rw [poly]
    exact bounds.2 x

end Fastpq.NumeratorTransform
