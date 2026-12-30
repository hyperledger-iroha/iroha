import Fastpq.Geometry

/-! The 4N numerator coset is the step-32 subdomain of the q77 LDE.
The selected replay stripes have offsets 0, 32, 64 and 96. -/

-- Rust: crates/fastpq_prover/src/backend/deep_masked_replay.rs::fn visit_subdomain(
-- Rust: crates/fastpq_prover/src/backend/deep_masked_replay.rs::fn global_index(&self, row:
-- Rust: crates/fastpq_prover/src/backend/deep_masked_quotient.rs::fn evaluate_parallel_rows<
-- Rust: crates/fastpq_prover/src/backend/polynomial_transform.rs::fn numerator_rotation(

namespace Fastpq.NumeratorDomain
open Lean.Grind
open Fastpq.QuerySampler (modulus)
attribute [local instance] Semiring.natCast
variable {F : Type u} [Field F]

theorem powPow (g : F) (m n : Nat) : (g^m)^n = g^(m*n) := by
  induction n with
  | zero => simp [Semiring.pow_zero]
  | succ n ih => rw [Semiring.pow_succ, ih, Nat.mul_succ, Semiring.pow_add]

private theorem rootEven (k : Nat) (g : F) (full : g^(2^(k+1)) = 1)
    (half : g^(2^k) ≠ 1) (a : Nat) (root : g^a = 1) : a % 2 = 0 := by
  apply Classical.byContradiction
  intro diff
  have rem : a % 2 = 1 := by omega
  have odd : a = 2*(a/2) + 1 := by omega
  have raised := congrArg (fun v : F => v^(2^k)) root
  dsimp only at raised
  rw [Semiring.one_pow, powPow, Nat.mul_comm, ← powPow] at raised
  have square : (g^(2^k))^2 = 1 := by simpa only [powPow, ← Nat.pow_succ] using full
  rw [odd, Semiring.pow_succ, ← powPow, square, Semiring.one_pow, Semiring.one_mul] at raised
  exact half raised

private theorem noSmallRoot (k : Nat) (g : F) (full : g^(2^(k+1)) = 1)
    (half : g^(2^k) ≠ 1) (a : Nat) (bound : a < 2^(k+1)) (root : g^a = 1) : a = 0 := by
  induction k generalizing g a with
  | zero =>
    have even := rootEven 0 g full half a root
    change a < 2 at bound
    omega
  | succ k ih =>
    have even := rootEven (k+1) g full half a root
    have sz := Nat.pow_succ 2 (k+1)
    have aEq : a = 2*(a/2) := by omega
    have sub := ih (g^2)
      (by rw [powPow, Nat.mul_comm, ← Nat.pow_succ]; exact full)
      (by rw [powPow, Nat.mul_comm, ← Nat.pow_succ]; exact half)
      (a / 2) (by omega) (by rw [powPow, ← aEq]; exact root)
    omega

/-- Multiplicative order of the source LDE generator, including the lower bound
that rules out collisions between any two indices in the 2²³-point domain. -/
theorem initialRootDistinct [IsCharP F modulus] (i j : Nat) (hi : i < 8388608)
    (hj : j < 8388608) (eq : (Geometry.initialRoot : F)^i = (Geometry.initialRoot : F)^j) : i = j := by
  let g := (Geometry.initialRoot : F)
  have full : g^8388608 = 1 := Geometry.initial_domain.1
  have half : g^4194304 ≠ 1 := by
    intro same
    have h : (Geometry.generator : F)^64 = (Geometry.generator : F)^0 := by
      rw [Semiring.pow_zero, ← Geometry.profile_coordinates.1, powPow]
      exact same
    have impossible := (Geometry.terminalDomain F).distinct 64 0 (by change 64 < 128; decide) (by change 0 < 128; decide) h
    contradiction
  have forward (a b : Nat) (lt : a < b) (upper : b < 8388608) (same : g^a = g^b) : False := by
    have nonsingular : g^a ≠ 0 := by
      intro h
      rw [show 8388608 = a + (8388608-a) by omega, Semiring.pow_add, h, Semiring.zero_mul] at full
      exact Field.zero_ne_one full
    rw [show b = a + (b-a) by omega, Semiring.pow_add] at same
    have cancel := Field.inv_mul_cancel nonsingular
    have one : g^(b-a) = 1 := by grind
    have zero := noSmallRoot 22 g full half (b-a) (by change b-a < 8388608; omega) one
    omega
  by_cases l : i < j
  · exact (forward i j l hj eq).elim
  by_cases r : j < i
  · exact (forward j i r hi eq.symm).elim
  omega

/-- Natural-order coordinate of the 4N interpolation domain. -/
def point (i : Nat) : F :=
  (Geometry.initialOffset : F) * ((Geometry.initialRoot : F)^32)^i

def domain (F : Type u) [Field F] [IsCharP F modulus] : Algebra.Terminal.Domain F where
  n := 262144
  two_le := by decide
  generator := (Geometry.initialRoot : F)^32
  offset := (Geometry.initialOffset : F)
  offsetNonzero := fun h => (by decide : Geometry.initialOffset ≠ 0)
    ((IsCharP.natCast_eq_zero_iff_of_lt modulus (by decide : Geometry.initialOffset < modulus)).mp h)
  inverseExists := fun h => (by decide : 262144 ≠ 0)
    ((IsCharP.natCast_eq_zero_iff_of_lt modulus (by decide : 262144 < modulus)).mp h)
  order := by rw [powPow]; exact Geometry.initial_domain.1
  distinct := by
    intro i j hi hj eq
    simp only [powPow] at eq
    have same := initialRootDistinct (32*i) (32*j) (by omega) (by omega) eq
    omega

/-- The eight-million-row LDE coordinate visited by one selected stripe and
one of its fixed job-owned rows. -/
def globalIndex (s : Fin 4) (j : Fin 32) (k : Fin 2048) : Nat :=
  32*s.val + 128*(2048*j.val+k.val)

/-- Scatter writes every numerator index exactly once, regardless of job completion order. -/
theorem scatter_bijection (i : Fin 262144) :
    ∃ s : Fin 4, ∃ j : Fin 32, ∃ k : Fin 2048, globalIndex s j k / 32 = i.val ∧
      ∀ t l m, globalIndex t l m / 32 = i.val → t = s ∧ l = j ∧ m = k := by
  refine ⟨⟨i.val%4, by omega⟩, ⟨i.val/8192, by omega⟩, ⟨i.val/4%2048, by omega⟩, ?_, ?_⟩
  · dsimp [globalIndex]; omega
  · intro t l m h
    dsimp [globalIndex] at h
    exact ⟨Fin.ext (by dsimp; omega), Fin.ext (by dsimp; omega), Fin.ext (by dsimp; omega)⟩

/-- The locally wrapped row used as the next trace row is the global
interpolation coordinate four places later, including the final row of every stripe. -/
theorem rotated_index (s : Fin 4) (r : Fin 65536) :
    s.val + 4*((r.val+1)%65536) = (s.val+4*r.val+4)%262144 := by omega

/-- A four-place jump, with wraparound, multiplies the point by the trace root. -/
theorem rotated_point [IsCharP F modulus] (i : Nat) (hi : i < 262144) :
    (point ((i+4)%262144) : F) = (Geometry.initialRoot : F)^128 * point i := by
  let g := (Geometry.initialRoot : F)^32
  have order : g^262144 = 1 := (domain F).order
  have step : g^4 = (Geometry.initialRoot : F)^128 := powPow _ 32 4
  have periodic : g^((i+4)%262144) = g^(i+4) := by
    by_cases h : i+4 < 262144
    · rw [Nat.mod_eq_of_lt h]
    · have e : i+4 = (i+4)%262144 + 262144 := by omega
      conv => rhs; rw [e, Semiring.pow_add, order, Semiring.mul_one]
  change _ * g^_ = _ * (_ * g^i)
  rw [periodic, Semiring.pow_add, step]
  rw [← Semiring.mul_assoc, CommSemiring.mul_comm]

end Fastpq.NumeratorDomain
