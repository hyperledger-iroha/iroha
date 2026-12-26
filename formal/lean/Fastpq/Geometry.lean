import Fastpq.Algebra
import Fastpq.QuerySampler

/-! Instantiate the inverse Fourier proof at the q77 constants. Integer
certificates are reduced by the kernel. The only algebraic interface required
of the execution backend is a field of the stated characteristic. -/

-- Rust: crates/fastpq_prover/src/backend/deep_geometry.rs::const LDE_ROOT:
-- Rust: crates/fastpq_prover/src/backend/deep_geometry.rs::const COSET_OFFSET:
-- Rust: crates/fastpq_prover/src/backend/deep_geometry.rs::const FRI_ARITIES:
-- Rust: crates/fastpq_prover/src/backend/deep_geometry.rs::const FRI_LENGTHS:
-- Rust: crates/fastpq_prover/src/backend.rs::fn folded(self, arity:
-- Rust: crates/fastpq_isi/src/params.rs::const FASTPQ_FINAL_V1: StarkParameterSet
-- Rust: crates/fastpq_isi/src/poseidon.rs::const MODULUS: u64

namespace Fastpq.Geometry
open Lean.Grind Fastpq.Algebra
open Fastpq.QuerySampler (modulus)
attribute [local instance] Semiring.natCast

def initialRoot : Nat := 0x35c4528b4aa62eb8
def initialOffset : Nat := 0xfd0e69f9a98ee946
def generator : Nat := 0xfbfffffefffffc01
def offset : Nat := 0xcfe841d04dbb5431

private def squareN (a : Nat) : Nat → Nat
  | 0 => a
  | n + 1 => let b := squareN a n; b*b % modulus

private theorem squareN_cast {F : Type u} [Field F] [IsCharP F modulus] (a n : Nat) :
    ((squareN a n : Nat) : F) = (a : F)^(2^n) := by
  induction n with
  | zero => simp [squareN, Semiring.pow_one]
  | succ n ih =>
    rw [squareN, IsCharP.natCast_emod, Semiring.natCast_mul, ih, Nat.pow_succ,
      Nat.mul_two, Semiring.pow_add]

/-- The product of the five Rust arities gives precisely these two terminal coordinates. -/
theorem profile_coordinates {F : Type u} [Field F] [IsCharP F modulus] :
    (initialRoot : F)^(16*16*8*8*4 : Nat) = (generator : F) ∧
    (initialOffset : F)^(16*16*8*8*4 : Nat) = (offset : F) := by
  have root : squareN initialRoot 16 = generator := by decide
  have coset : squareN initialOffset 16 = offset := by decide
  exact ⟨(squareN_cast initialRoot 16).symm.trans (congrArg (fun n : Nat => (n : F)) root),
    (squareN_cast initialOffset 16).symm.trans (congrArg (fun n : Nat => (n : F)) coset)⟩

/-- The LDE root has period dividing the domain size, the coset offset is
outside that subgroup, and 128 LDE steps give the configured trace root. -/
theorem initial_domain {F : Type u} [Field F] [IsCharP F modulus] :
    (initialRoot : F)^8388608 = 1 ∧ (initialOffset : F)^8388608 ≠ 1 ∧
      (initialRoot : F)^128 = (0xbe5b4f4b47ee4647 : Nat) := by
  have root := squareN_cast (F := F) initialRoot 23
  have off := squareN_cast (F := F) initialOffset 23
  have rot := squareN_cast (F := F) initialRoot 7
  rw [show squareN initialRoot 23 = 1 by decide, Semiring.natCast_one] at root
  rw [show squareN initialOffset 23 = 14331664181010753874 by decide] at off
  rw [show squareN initialRoot 7 = 0xbe5b4f4b47ee4647 by decide] at rot
  refine ⟨root.symm, ?_, rot.symm⟩
  intro h
  have eq : ((14331664181010753874 : Nat) : F) = ((1 : Nat) : F) :=
    off.trans (h.trans Semiring.natCast_one.symm)
  exact (by decide : (14331664181010753874 : Nat) ≠ 1)
    ((IsCharP.natCast_eq_iff_of_lt modulus (by decide) (by decide)).mp eq)

private def orbit (i : Nat) : Nat := generator^i % modulus

private theorem orbit_cast {F : Type u} [Field F] [IsCharP F modulus] (i : Nat) :
    ((orbit i : Nat) : F) = (generator : F)^i := by
  rw [orbit, IsCharP.natCast_emod, Semiring.natCast_pow]

set_option maxRecDepth 8192 in
private theorem orbit_unique : ((List.range 128).map orbit).Nodup := by decide

private theorem orbit_injective {i j : Nat} (hi : i < 128) (hj : j < 128)
    (h : orbit i = orbit j) : i = j := by
  have different (a b : Nat) (ha : a < 128) (hb : b < 128) (lt : a < b) :
      orbit a ≠ orbit b := by
    have ordered := List.pairwise_map.mp orbit_unique
    have pair := List.pairwise_iff_getElem.mp ordered a b (by simpa) (by simpa) lt
    simpa only [List.getElem_range] using pair
  by_cases lt : i < j
  · exact False.elim (different i j hi hj lt h)
  by_cases gt : j < i
  · exact False.elim (different j i hj hi gt h.symm)
  omega

/-- The actual terminal coset satisfies every hypothesis of the general theorem. -/
def terminalDomain (F : Type u) [Field F] [IsCharP F modulus] : Terminal.Domain F where
  n := 128
  two_le := by decide
  generator := (generator : F)
  offset := (offset : F)
  offsetNonzero := fun h => (by decide : offset ≠ 0)
    ((IsCharP.natCast_eq_zero_iff_of_lt modulus (by decide : offset < modulus)).mp h)
  inverseExists := fun h => (by decide : 128 ≠ 0)
    ((IsCharP.natCast_eq_zero_iff_of_lt modulus (by decide : 128 < modulus)).mp h)
  order := by
    rw [← orbit_cast, show orbit 128 = 1 by decide, Semiring.natCast_one]
  distinct := by
    intro i j hi hj eq
    rw [← orbit_cast, ← orbit_cast] at eq
    exact orbit_injective hi hj ((IsCharP.natCast_eq_iff_of_lt modulus
      (Nat.mod_lt _ (by decide)) (Nat.mod_lt _ (by decide))).mp eq)

/-- The q77 terminal scan accepts precisely an affine vector on the 128 concrete points. -/
theorem profile_terminal_iff {F : Type u} [Field F] [IsCharP F modulus] (v : Nat → F) :
    Terminal.accepts (terminalDomain F) v ↔
      ∃ a b : F, ∀ j < 128, v j = a + b * ((offset : F) * (generator : F)^j) := by
  constructor
  · exact Terminal.acceptedIsAffine _ _
  · rintro ⟨a, b, affine⟩
    exact Terminal.affineIsAccepted _ _ a b affine

end Fastpq.Geometry
