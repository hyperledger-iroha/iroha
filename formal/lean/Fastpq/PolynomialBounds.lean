import Fastpq.GraphDegree

/-! Exclusive coefficient bounds for the field operations in the compact AIR. -/

-- Rust: crates/fastpq_prover/src/backend/air_degree.rs::const fn constant(value:
-- Rust: crates/fastpq_prover/src/backend/air_degree.rs::fn sum(self, other:
-- Rust: crates/fastpq_prover/src/backend/air_degree.rs::fn product(self, other:

namespace Fastpq.PolynomialBounds
open Lean.Grind Fastpq.GraphDegree
open Sumeragi.Availability.Interpolation (evaluate)
variable {F : Type u} [Field F] {a b : Nat} {f g : F → F}

theorem mono (hf : Represented a f) (h : a ≤ b) : Represented b f := by
  obtain ⟨p, hp, ev⟩ := hf
  exact ⟨p, Nat.le_trans hp h, ev⟩

theorem zero : Represented 0 (fun _ : F => 0) := ⟨[], Nat.le_refl _, fun _ => rfl⟩

theorem constant (c : F) : Represented 1 (fun _ : F => c) :=
  ⟨[c], Nat.le_refl _, fun x => by simp [evaluate, Semiring.mul_zero, Semiring.add_zero]⟩

theorem add (hf : Represented a f) (hg : Represented b g) :
    Represented (max a b) (fun x => f x + g x) := by
  obtain ⟨p, hp, ep⟩ := hf
  obtain ⟨q, hq, eq⟩ := hg
  exact ⟨CompositionPolynomial.add p q, by rw [CompositionPolynomial.length_add]; omega,
    fun x => by rw [CompositionPolynomial.eval_add, ep, eq]⟩

theorem scale (hf : Represented a f) (c : F) :
    Represented a (fun x => f x * c) := by
  obtain ⟨p, hp, ep⟩ := hf
  exact ⟨CompositionPolynomial.scale c p, by simpa [CompositionPolynomial.scale] using hp,
    fun x => by rw [CompositionPolynomial.eval_scale, ep, CommSemiring.mul_comm]⟩

theorem sub (hf : Represented a f) (hg : Represented b g) :
    Represented (max a b) (fun x => f x - g x) := by
  simpa only [Ring.mul_neg, Semiring.mul_one, AddCommGroup.sub_eq_add_neg] using
    add hf (scale hg (-1))

theorem mul (hf : Represented a f) (hg : Represented b g) :
    Represented (productWidth a b) (fun x => f x * g x) := by
  obtain ⟨p, hp, ep⟩ := hf
  obtain ⟨q, hq, eq⟩ := hg
  exact ⟨multiply p q, by rw [multiply_length]; exact productWidth_mono hp hq,
    fun x => by rw [multiply_eval, ep, eq]⟩

end Fastpq.PolynomialBounds
