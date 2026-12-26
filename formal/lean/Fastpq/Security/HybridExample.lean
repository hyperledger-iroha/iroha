import Fastpq.Security.Hybrid
import Fastpq.Security.HybridAbort

/-! Appendix C.6, the worked quantum distinguishing bound. A rational
instantiation of the abstract C.5 game, using certified *upper bounds* on
the two square roots and the exact C.6 sampling-failure recurrence. This
does not assert that all quantum amplitudes are rational. -/

-- Rust: crates/fastpq_isi/src/compact_challenge.rs::fn decode(&self)
-- Rust: crates/fastpq_isi/src/compact_challenge.rs::const LDE_ROWS:
-- Rust: crates/fastpq_prover/src/backend/deep_prover.rs::fn build_unobserved<
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn walk_chains(

namespace Fastpq.Security.HybridExample
open Fastpq.QuerySampler

def t : Nat := 2^40
def k : Rat := ((modulus^4 : Nat) : Rat)
def rho : Rat := 1 / k
def eta : Rat := (1 + 40 * (domain : Rat)) / k
def u : Rat := 1 / 2^107
def v : Rat := 3 / 2^115

set_option maxRecDepth 8192 in
set_option maxHeartbeats 2000000 in
theorem slack :
    (0 ≤ u ∧ (t : Rat)*rho ≤ u^2) ∧ (0 ≤ v ∧ eta ≤ v^2) ∧
    272*u + 2*(t : Rat)*v + 1 / 2^139 < 1 / 2^72 := by
  decide +kernel

theorem arithmetic :
    272*u + 2*(t : Rat)*v + HybridAbort.failure < 1 / 2^72 := by
  exact Std.lt_trans (Rat.add_lt_add_left.mpr HybridAbort.abort) slack.2.2

/-- For any supplied pair of adjacent rational games satisfying the C.5
oracle model and taking the exact ideal C.6 abort charge, the absolute
output-probability difference is strictly below the displayed number. -/
theorem one_request (game : Nat → Rat)
    (valid : ∀ i, i ≤ 1 → 0 ≤ game i ∧ game i ≤ 1)
    (reply : ∀ i, i < 1 →
      Hybrid.Reply Rat t rho eta HybridAbort.failure (game i) (game (i+1))) :
    -(1 / 2^72) < game 0 - game 1 ∧ game 0 - game 1 < 1 / 2^72 := by
  have h := (Hybrid.adaptive game valid reply slack.1.1 slack.1.2
    slack.2.1.1 slack.2.1.2).2
  rw [show ((1:Nat):Rat) = 1 from rfl, Rat.one_mul] at h
  exact ⟨Std.lt_of_lt_of_le (Rat.neg_lt_neg arithmetic) h.1,
    Std.lt_of_le_of_lt h.2 arithmetic⟩


open Std Lean.Grind
attribute [local instance] Semiring.natCast

/-- Carry exact rational error budgets into the amplitude scalar ring. -/
structure Embedding (R : Type) [CommRing R] [LT R] where
  f : Rat → R
  natural : ∀ n : Nat, f (n : Rat) = (n : R)
  add : ∀ x y, f (x+y) = f x + f y
  mul : ∀ x y, f (x*y) = f x * f y
  strict : ∀ {x y}, x < y → f x < f y

variable {R : Type} [CommRing R] [LE R] [LT R] [LawfulOrderLT R]
  [IsLinearOrder R] [OrderedRing R]

omit [OrderedRing R] in
theorem Embedding.le (e : Embedding R) {x y : Rat} (h : x ≤ y) : e.f x ≤ e.f y := by
  by_cases eq : x = y
  · rw [eq]; exact Std.le_refl _
  exact Std.le_of_lt (e.strict (Rat.lt_of_le_of_ne h eq))

/-- Same calculation for arbitrary real-coordinate amplitudes, given the
usual order-preserving embedding of the rationals in the scalar ring. -/
theorem scalar (e : Embedding R) {a b : R}
    (reply : Hybrid.Reply R t (e.f rho) (e.f eta) (e.f HybridAbort.failure) a b) :
    -e.f (1 / 2^72) < a-b ∧ a-b < e.f (1 / 2^72) := by
  have zero : e.f 0 = 0 := by
    have h := e.natural 0
    simp only [Semiring.natCast_zero] at h
    exact h
  have two : e.f 2 = 2 := by
    have h := e.natural 2
    simp only [← Semiring.ofNat_eq_natCast] at h
    exact h
  have coeff : e.f 272 = 272 := by
    have h := e.natural 272
    simp only [← Semiring.ofNat_eq_natCast] at h
    exact h
  have sq (x : Rat) : e.f (x^2) = (e.f x)^2 := by
    rw [show x^2 = x*x by grind, e.mul]
    grind
  have hu := e.le slack.1.1
  have hv := e.le slack.2.1.1
  have hu₂ := e.le slack.1.2
  have hv₂ := e.le slack.2.1.2
  rw [zero] at hu hv
  rw [e.mul, e.natural, sq] at hu₂
  rw [sq] at hv₂
  have pair := reply.bound hu hu₂ hv hv₂
  have h := e.strict arithmetic
  rw [e.add, e.add, e.mul, e.mul, e.mul, e.natural, coeff, two] at h
  exact ⟨Std.lt_of_lt_of_le (by grind) pair.1, Std.lt_of_le_of_lt pair.2 h⟩

end Fastpq.Security.HybridExample
