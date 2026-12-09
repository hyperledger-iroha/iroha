import Fastpq.PublicColumns
import Fastpq.NumeratorDomain

/-! Instantiate the phase selectors on the actual Goldilocks trace root.
Every physical row reduces to its phase modulo 512, including the cyclic
successor at the end of a trace. -/

-- Rust: crates/fastpq_prover/src/backend/fixed_schedule.rs::fn evaluate<F: PolynomialField>(
-- Rust: crates/fastpq_prover/src/backend/compact_public_columns.rs::fn evaluate<F: PolynomialField>(
-- Rust: crates/fastpq_prover/src/backend/compact_public_columns.rs::fn reconstruct_pair_at<F: PolynomialField>(
-- Rust: crates/fastpq_prover/src/backend/deep_geometry.rs::const LDE_ROOT:
-- Rust: crates/fastpq_prover/src/gadgets/compact_smt_air.rs::pub const fn phase(self)

namespace Fastpq.FixedColumnGeometry
open Lean.Grind Fastpq.PublicColumns Fastpq.PeriodicSelectors Fastpq.NumeratorDomain
open Fastpq.QuerySampler (modulus)
attribute [local instance] Semiring.natCast
variable {F : Type} [Field F] [IsCharP F modulus]

def rotation : F := (Geometry.initialRoot : F)^128
def phaseGenerator : F := (rotation : F)^128
def root (j : Nat) : F := (phaseGenerator : F)^j

theorem phase_order : (phaseGenerator : F)^512 = 1 := by
  rw [phaseGenerator, rotation, powPow, powPow]
  exact (Geometry.initial_domain (F := F)).1

theorem root_order (i : Nat) : (root i : F)^512 = 1 := by
  rw [root, Algebra.Terminal.swapPowers, phase_order, Semiring.one_pow]

theorem root_distinct {i j : Nat} (hi : i < 512) (hj : j < 512)
    (eq : (root i : F) = root j) : i = j := by
  simp only [root, phaseGenerator, rotation, powPow] at eq
  have same := initialRootDistinct _ _ (by omega) (by omega) eq
  omega

private theorem reduced_row (r : Nat) : ((rotation : F)^r)^128 = root (r%512) := by
  rw [Algebra.Terminal.swapPowers]
  change (phaseGenerator : F)^r = phaseGenerator^(r%512)
  conv => lhs; rw [← Nat.mod_add_div r 512, Semiring.pow_add, ← powPow, phase_order,
    Semiring.one_pow, Semiring.mul_one]

private theorem period_nonzero : (512:F) ≠ 0 := by
  intro h
  rw [Semiring.ofNat_eq_natCast 512] at h
  exact (by decide : 512 ≠ 0) ((IsCharP.natCast_eq_zero_iff_of_lt modulus (by decide : 512 < modulus)).mp h)

/-- The polynomial value used at every evaluation point, including the OOD pair. -/
def phase (x : F) (j : Nat) : F := series (root j) (x^128)

theorem physical_phase (r j : Nat) (hj : j < 512) :
    phase ((rotation : F)^r) j = if j = r%512 then 1 else 0 := by
  classical
  rw [phase, reduced_row, ← value_eq_series (root_order j) period_nonzero]
  have h := root_order (F := F) (r%512)
  by_cases eq : j = r%512
  · subst j; rw [value, if_pos rfl, if_pos rfl]
  · have ne : (root (r%512) : F) ≠ root j := fun same =>
      eq (root_distinct hj (Nat.mod_lt _ (by decide)) same.symm)
    rw [value, if_neg ne, h, AddCommGroup.sub_self, Semiring.zero_mul, Semiring.zero_mul,
      Semiring.zero_mul, if_neg eq]

/-- The batch evaluation at any field point produces the 512 polynomial values in order. -/
theorem native_phases [DecidableEq F] (x : F) :
    schedule ((List.range 512).map root) x = (List.range 512).map (phase x) := by
  rw [schedule_correct, List.map_map]
  · exact List.map_congr_left fun j _ => value_eq_series (root_order j) period_nonzero _
  · intro h hh
    obtain ⟨j, _, rfl⟩ := List.mem_map.mp hh
    exact root_order j

theorem physical_cell (r : Nat) (i : Fin 41) :
    cell (phase ((rotation : F)^r)) i = (base (r%512) i : F) := by
  have prefixEq : Algebra.Terminal.total 408 (phase ((rotation : F)^r)) =
      Algebra.Terminal.total 408 (fun j => if j = r%512 then 1 else 0) :=
    Algebra.Terminal.sumCongr _ _ _ (fun j hj => physical_phase r j (by omega))
  rw [← subgroup_cell (F := F) (r%512) i]
  simp only [cell, prefixEq, physical_phase r 0 (by decide), physical_phase r 1 (by decide),
    physical_phase r 2 (by decide), physical_phase r 3 (by decide)]

/-- Subgroup projection of any admitted complete witness row is reversible. -/
theorem project_physical (r : Nat) (row : Fin 342 → F)
    (checked : ∀ i, row (publicIndex i) = (base (r%512) i : F)) :
    reconstruct (cell (phase ((rotation : F)^r))) (row ∘ committedIndex) = row :=
  reconstruct_recovers _ _ (fun i => (checked i).trans (physical_cell r i).symm)

/-- The 4N prover caches exactly 2048 public rows. Reducing the sample index
modulo this period preserves the reduced field point on which all 41 depend. -/
theorem cache_reduction (i : Nat) :
    (point (i%2048) : F)^128 = (point i : F)^128 := by
  let g := ((Geometry.initialRoot : F)^32)^128
  have order : g^2048 = 1 := by
    simpa only [g, powPow] using (Geometry.initial_domain (F := F)).1
  have cycle : g^(i%2048) = g^i := by
    conv => rhs; rw [← Nat.mod_add_div i 2048, Semiring.pow_add, ← powPow, order,
      Semiring.one_pow, Semiring.mul_one]
  simp only [point, CommSemiring.mul_pow]
  rw [Algebra.Terminal.swapPowers ((Geometry.initialRoot : F)^32) (i%2048) 128,
    Algebra.Terminal.swapPowers ((Geometry.initialRoot : F)^32) i 128]
  exact congrArg ((Geometry.initialOffset : F)^128 * ·) cycle

theorem cached_phase (i : Nat) : phase (point (i%2048) : F) = phase (point i) := by
  funext j
  simp only [phase, cache_reduction]

omit [IsCharP F modulus] in
private theorem advance (i : Nat) : (point (i+4) : F) = rotation * point i := by
  let g := (Geometry.initialRoot : F)^32
  have step : g^4 = rotation := powPow _ 32 4
  change _ * g^(i+4) = rotation * (_ * g^i)
  rw [Semiring.pow_add, step, ← Semiring.mul_assoc, CommSemiring.mul_comm]

theorem cached_next (i : Nat) :
    phase (point ((i+4)%2048) : F) = phase (rotation * point i) := by
  rw [cached_phase, advance]

end Fastpq.FixedColumnGeometry
