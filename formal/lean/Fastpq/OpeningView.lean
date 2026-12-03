import Fastpq.OpeningPrivacy

/-! Joint private-row and quotient openings for fixed q77 coins and public columns.
The same AIR evaluates both witnesses. Each candidate quotient must certify the
AIR identity on the opened set. The two quotients may have different coefficients. -/

-- Rust: crates/fastpq_prover/src/backend/compact_public_columns.rs::const COMMITTED_COLUMN_COUNT:
-- Rust: crates/fastpq_prover/src/backend/compact_public_columns.rs::const PUBLIC_COLUMN_COUNT:
-- Rust: crates/fastpq_prover/src/backend/compact_public_columns.rs::const LAYOUT_ID:
-- Rust: crates/fastpq_prover/src/backend/deep_geometry.rs::fn check_ood(
-- Rust: crates/fastpq_prover/src/backend/deep_masked_quotient.rs::fn interpolate_numerator<
-- Rust: crates/fastpq_prover/src/backend/deep_masked_replay.rs::fn coefficient(&self, column:

namespace Fastpq.OpeningView
open Lean.Grind Fastpq.OpeningPrivacy Fastpq.QuerySampler
open Sumeragi.Availability.Interpolation (evaluate)
attribute [local instance] Semiring.natCast
variable {B : Type u} {K : Type v} [Field B] [Field K]

abbrev Columns (B : Type u) := Fin 301 → List B
abbrev Pads (B : Type u) := Fin 301 → Fin 162 → B

/-- Each of the producer's private columns has its own 162 base coefficients. -/
def row (m : Map B K) (w : Columns B) (r : Pads B) (x : K) (j : Fin 301) : K :=
  traceView m (evaluate ((w j).map m.apply)) (r j) x

/-- The degree split and its independent extension-field mask. -/
def chunks (q : K → K × K) (mask : Fin 78 → K) (x : K) : K × K :=
  let t := padEval identityMap mask x
  ((q x).1 + x^65536 * t, (q x).2 - t)

/-- Both row points used by the AIR belong to the masking closure. -/
theorem currentAndNext [IsCharP B modulus] (m : Map B K) (σ : Map K K)
    (indices : List Nat) (ω : B) (z x : K)
    (opened : x ∈ z :: indices.map (fun i => m.apply (queryPoint i))) :
    x ∈ closure m σ (indices.map queryPoint) ω z ∧
    m.apply ω*x ∈ closure m σ (indices.map queryPoint) ω z := by
  rcases List.mem_cons.mp opened with rfl | h
  · exact ⟨List.mem_append_right _ (List.mem_append_left _ (.head _)),
      List.mem_append_right _ (List.mem_append_right _ (.head _))⟩
  obtain ⟨i, hi, rfl⟩ := List.mem_map.mp h
  have point : (queryPoint i : B) ∈ indices.map queryPoint := List.mem_map.mpr ⟨i, hi, rfl⟩
  constructor
  · exact List.mem_append_left _ (List.mem_map.mpr ⟨_, List.mem_append_left _ point, rfl⟩)
  · exact List.mem_append_left _ (List.mem_map.mpr ⟨_, List.mem_append_right _
      (List.mem_map.mpr ⟨_, point, rfl⟩), m.mul _ _⟩)

/-- An accepted q77 tape admits one reversible shift of all trace pads. For every
assignment of these pads, the coupled rows force equal AIR numerators, and a
second reversible shift makes *both* quotient chunks agree simultaneously at the
queries and OOD point. Neither shift depends on the sampled quotient mask. -/
theorem jointOpeningCoupling [IsCharP B modulus] (m : Map B K) (σ : Map K K)
    (frobenius : ∀ x, σ.apply x = x^modulus)
    (fixed : ∀ x, σ.apply x = x ↔ ∃ b, m.apply b = x)
    (period : ∀ x, σ.apply (σ.apply (σ.apply (σ.apply x))) = x)
    {tape indices : List Nat} (decoded : decode tape = some indices)
    (z : K) (ood : ¬ ∃ b, m.apply b = z) (w₁ w₂ : Columns B)
    (air : K → (Fin 301 → K) → (Fin 301 → K) → K) :
    let ω : B := (Geometry.initialRoot : B)^128
    let opened := z :: indices.map (fun i => m.apply (queryPoint i))
    let closurePoints := closure m σ (indices.map queryPoint) ω z
    let exactQuotient := fun w r (q : K → K × K) => ∀ x ∈ opened,
      (x^65536-1) * ((q x).1 + x^65536*(q x).2) =
        air x (row m w r x) (row m w r (m.apply ω * x))
    ∃ shift : Pads B, ∀ r : Pads B,
      let r' := fun j i => r j i + shift j i
      (∀ x ∈ closurePoints, row m w₂ r' x = row m w₁ r x) ∧
      ∀ q₁ q₂, exactQuotient w₁ r q₁ → exactQuotient w₂ r' q₂ →
        ∃ delta : Fin 78 → K, ∀ t x, x ∈ opened →
          chunks q₂ (fun i => t i + delta i) x = chunks q₁ t x := by
  classical
  intro ω opened closurePoints exactQuotient
  have coupled (j : Fin 301) := q77TraceCoupling m σ frobenius fixed period decoded z ood (w₁ j) (w₂ j)
  refine ⟨fun j => Classical.choose (coupled j), ?_⟩
  intro r r'
  have same (x : K) (hx : x ∈ closurePoints) : row m w₂ r' x = row m w₁ r x := by
    funext j
    exact Classical.choose_spec (coupled j) (r j) x hx
  refine ⟨same, fun q₁ q₂ a₁ a₂ => ?_⟩
  apply q77QuotientCoupling m σ frobenius fixed decoded z ood
    (fun x => (q₁ x).1) (fun x => (q₁ x).2) (fun x => (q₂ x).1) (fun x => (q₂ x).2)
  intro x hx
  obtain ⟨current, next⟩ := currentAndNext m σ indices ω z x hx
  rw [a₁ x hx, a₂ x hx, same x current, same _ next]

end Fastpq.OpeningView
