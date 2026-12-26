import NormalizedLine

/-!
The one field challenge is used at all 15 line positions. The excluded
values for the coordinate conversion are explicit. This is a pointwise
domain statement, independent of how the challenge is sampled.
-/
namespace RankTwo.Rows
open Lean.Grind
variable {K : Type u} [Field K]

def excluded : Nat → K → K → List K
  | 0, _, _ => []
  | n+1, z, b => ((-1-z)/(b-z)) :: excluded n (z*z) (b*b)

theorem excluded_length (n : Nat) (z b : K) : (excluded n z b).length = n := by
  induction n generalizing z b with
  | zero => rfl
  | succ n ih => rw [excluded, List.length_cons, ih]

theorem zero_factor (z b t : K) (h : z ≠ b) :
    1+(z+t*(b-z)) = 0 ↔ t = (-1-z)/(b-z) := by
  have inv : (b-z)*(b-z)⁻¹ = 1 := by grind
  constructor <;> intro hx <;> grind

theorem squared_power (x : K) (n : Nat) :
    (x*x) ^ n = x ^ (2*n) := by
  induction n with
  | zero => simp only [Nat.mul_zero, Semiring.pow_zero]
  | succ n ih =>
    rw [Nat.mul_succ,Semiring.pow_add,Semiring.pow_succ (x*x),ih]
    grind

theorem one_power (n : Nat) : (1 : K)^n = 1 := by
  induction n with
  | zero => exact Semiring.pow_zero _
  | succ n ih => rw [Semiring.pow_succ,ih]; grind

/-- For a separated last power, all earlier coordinate factors have
    nonzero slope. Duplicates in the exception list are permitted. -/
theorem shifted_domain (n : Nat) (z g t : K) (hz : z ≠ 0) (hg : g^(2^n) ≠ 1) :
    normal (n+1) z (z*g) t = 0 ↔ t ∈ excluded (n+1) z (z*g) := by
  induction n generalizing z g with
  | zero =>
    have diff : z ≠ z*g := by
      have h : g ≠ 1 := by intro e; rw [e,one_power] at hg; exact hg rfl
      grind
    rw [normal, normal, excluded, excluded, List.mem_singleton]
    have one := zero_factor z (z*g) t diff
    grind
  | succ n ih =>
    have h : g ≠ 1 := by intro e; rw [e,one_power] at hg; exact hg rfl
    have diff : z ≠ z*g := by grind
    have hg' : (g*g)^(2^n) ≠ 1 := by
      rw [squared_power,Nat.mul_comm 2,← Nat.pow_succ]
      exact hg
    have hz' : z*z ≠ 0 := by grind
    have tail := ih (z*z) (g*g) hz' hg'
    rw [normal, excluded, List.mem_cons, show z*g*(z*g) = z*z*(g*g) from by grind]
    have one := zero_factor z (z*g) t diff
    grind

/-- Doubling uses a modular reduction at every squaring, as in the
    canonical arithmetic of qp-plonky2-field 1.6.0. -/
def squareMod (p : Nat) : Nat → Nat → Nat
  | 0, a => a
  | n+1, a => squareMod p n (a*a % p)

def prime : Nat := 0xFFFFFFFF00000001
def shift : Nat := squareMod prime (32-15) 7277203076849721926

theorem goldilocks_shifts :
    shift = 1873558160482552414 ∧
    squareMod prime 14 shift = prime-1 ∧
    squareMod prime 15 shift = 1 := by decide +kernel

#print axioms excluded_length
#print axioms zero_factor
#print axioms squared_power
#print axioms one_power
#print axioms shifted_domain
#print axioms goldilocks_shifts
end RankTwo.Rows
