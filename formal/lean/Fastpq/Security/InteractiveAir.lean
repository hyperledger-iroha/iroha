import Fastpq.Security.InteractiveBatch

/-! Integer exception counts for the first two q77 challenges. Independence
is expressed as a decomposition into equal-size coordinate lines. The pivot
and the partition of the coefficient vectors may differ between candidates. -/

-- Rust: crates/fastpq_prover/src/backend/deep_geometry.rs::fn check_ood(
-- Rust: crates/fastpq_prover/src/backend/deep_geometry.rs::const FRI_DEGREES:
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_bound(

namespace Fastpq.Security
open Lean.Grind Fastpq.GraphDegree
noncomputable section
open scoped Classical
variable {K : Type u} {A : Type v} {B : Type w}

theorem exception_union (coins : List A) (cs : List B) (bad : B → A → Prop)
    (k : Nat) (bound : ∀ c ∈ cs, tally coins (fun x => flag (bad c x)) ≤ k) :
    tally coins (fun x => flag (∃ c ∈ cs, bad c x)) ≤ cs.length * k := by
  have h : tally coins (fun x => flag (∃ c ∈ cs, bad c x)) ≤
      tally coins (fun x => tally cs (fun c => flag (bad c x))) := by
    apply tally_mono
    intro x _
    by_cases b : ∃ c ∈ cs, bad c x
    · rw [show flag (∃ c ∈ cs, bad c x) = 1 by simp [flag,b]]
      obtain ⟨c, hc, e⟩ := b
      exact tally_at_least cs (fun c => bad c x) c hc e
    · simp [flag,b]
  apply Nat.le_trans h
  rw [tally_swap, ← tally_const]
  exact tally_mono bound

variable [Field K]

theorem scalar_line (coins : List K) (nd : coins.Nodup) (constant pivot : K)
    (nz : pivot ≠ 0) :
    tally coins (fun x => flag (constant + x*pivot = 0)) ≤ 1 := by
  have linear : Represented 2 (fun x : K => constant + x*pivot) :=
    PolynomialBounds.add (PolynomialBounds.constant _) (rep_shift (PolynomialBounds.constant _))
  have witness : ∃ x : K, constant + x*pivot ≠ 0 := by
    by_cases h : constant = 0
    · exact ⟨1, by simpa [h,Semiring.one_mul,AddCommMonoid.zero_add] using nz⟩
    · exact ⟨0, by simpa [Semiring.zero_mul,Semiring.add_zero] using h⟩
  obtain ⟨x,h⟩ := witness
  exact Nat.le_of_lt_succ (polynomial_roots linear (y := x) h _ nd)

/-- A coordinate partition of the challenge space. Each line fixes the 922
other coefficients. The counting identity says that each original outcome
appears once, with multiplicity. -/
structure CoordinateLines (coins : List K) (vectors : List A) (m : Nat) (test : A → K) where
  line : Fin m → K → A
  count : ∀ f : A → Nat,
    tally vectors f = tally (List.finRange m) (fun i => tally coins (fun x => f (line i x)))
  pivot : K
  nonzero : pivot ≠ 0
  constant : Fin m → K
  affine : ∀ i x, test (line i x) = constant i + x * pivot

theorem coordinate_count {coins : List K} {vectors : List A} {m : Nat} {test : A → K}
    (nd : coins.Nodup) (lines : CoordinateLines coins vectors m test) :
    tally vectors (fun x => flag (test x = 0)) ≤ m := by
  rw [lines.count]
  have bound : tally (List.finRange m) (fun i =>
      tally coins (fun x => flag (test (lines.line i x) = 0))) ≤
      tally (List.finRange m) (fun _ => 1) := by
    apply tally_mono
    intro i _
    simp only [lines.affine]
    exact scalar_line coins nd _ _ lines.nonzero
  simpa [tally_const] using bound

theorem alpha_count {coins : List K} (nd : coins.Nodup) (vectors : List A)
    (cs : List B) (small : cs.length ≤ 12) (m : Nat) (test : B → A → K)
    (lines : ∀ c ∈ cs, CoordinateLines coins vectors m (test c)) :
    tally vectors (fun x => flag (∃ c ∈ cs, test c x = 0)) ≤ 12*m := by
  exact Nat.le_trans (exception_union vectors cs (fun c x => test c x = 0) m
    (fun c hc => coordinate_count nd (lines c hc))) (Nat.mul_le_mul_right m small)

def residual (P low high : K → K) (x : K) :=
  P x - (x^65536 - 1)*(low x + x^65536*high x)

/-- The q77 candidate widths, without the honest-polynomial restriction. -/
theorem residual_degree {P low high : K → K} (num : Represented 327680 P)
    (lo : Represented 131072 low) (hi : Represented 131072 high) :
    Represented 327680 (residual P low high) := by
  have p := rep_power (K := K) 65536
  have z := PolynomialBounds.sub p (PolynomialBounds.constant (1:K))
  exact PolynomialBounds.mono (PolynomialBounds.sub num
    (PolynomialBounds.mul z (PolynomialBounds.add lo (PolynomialBounds.mul p hi)))) (by decide)

theorem hash_term_degree {p q s : K → K}
    (hp : Represented 131072 p) (hq : Represented 131072 q)
    (selector : Represented 65409 s) :
    Represented 327680 (fun x => p x*q x*s x) :=
  PolynomialBounds.mono (PolynomialBounds.mul (PolynomialBounds.mul hp hq) selector) (by decide)

theorem tree_term_degree {p s : K → K}
    (hp : Represented 131072 p) (selector : Represented 65536 s) :
    Represented 327680 (fun x => p x*s x) :=
  PolynomialBounds.mono (PolynomialBounds.mul hp selector) (by decide)

/-- After a nonexceptional alpha, the witness row makes every corresponding
residual nonzero for every choice of the two quotient pieces. -/
theorem ood_count (coins : List K) (nd : coins.Nodup) (cs : List B)
    (small : cs.length ≤ 12) (P low high : B → K → K)
    (degrees : ∀ c ∈ cs, Represented 327680 (P c) ∧
      Represented 131072 (low c) ∧ Represented 131072 (high c))
    (witness : ∀ c ∈ cs, ∃ h, h^65536 = 1 ∧ P c h ≠ 0) :
    tally coins (fun z => flag (∃ c ∈ cs, residual (P c) (low c) (high c) z = 0)) ≤
      60 * 65536 := by
  have one (c : B) (hc : c ∈ cs) :
      tally coins (fun z => flag (residual (P c) (low c) (high c) z = 0)) ≤ 327680 := by
    obtain ⟨h, root, nz⟩ := witness c hc
    obtain ⟨num, lo, hi⟩ := degrees c hc
    have nonzero : residual (P c) (low c) (high c) h ≠ 0 := by
      unfold residual
      rw [root, AddCommGroup.sub_self, Semiring.zero_mul]
      grind only
    exact Nat.le_of_lt (polynomial_roots (residual_degree num lo hi) nonzero _ nd)
  exact Nat.le_trans (exception_union coins cs
    (fun c z => residual (P c) (low c) (high c) z = 0) 327680 one) (by omega)

end
end Fastpq.Security
