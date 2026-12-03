import Fastpq.ButterflyFold
import Fastpq.AirQuotientView

/-! The q77 fixed schedule reduces a point by the 128 repetitions of its 512
phases. Its one-hot branch and its single-inversion branch evaluate the same
polynomials over the full opening field. -/

-- Rust: crates/fastpq_prover/src/backend/fixed_schedule.rs::fn new(
-- Rust: crates/fastpq_prover/src/backend/fixed_schedule.rs::fn evaluate<F: PolynomialField>(
-- Rust: crates/fastpq_prover/src/backend/fixed_domain.rs::fn new(params:
-- Rust: crates/fastpq_prover/src/backend/compact_public_columns.rs::const PUBLIC_POLYNOMIAL_DEGREE:

namespace Fastpq.PeriodicSelectors
open Lean.Grind Fastpq.Algebra.Terminal
open Sumeragi.Availability.Interpolation (evaluate)
attribute [local instance] Semiring.natCast
variable {F : Type} [Field F]

/-- Forward products are saved at the call and consumed in reverse order on return.
The second result is the updated inverse product, before the preceding entry. -/
def invert (ds : List F) (prefixProduct : F) : List F × F :=
  match ds with
  | [] => ([], prefixProduct⁻¹)
  | a :: rest =>
    let (tail, inverse) := invert rest (prefixProduct*a)
    (inverse*prefixProduct :: tail, inverse*a)

theorem invert_correct (ds : List F) (prefixProduct : F) (hp : prefixProduct ≠ 0)
    (valid : ∀ a ∈ ds, a ≠ 0) :
    invert ds prefixProduct = (ds.map (·⁻¹), prefixProduct⁻¹) := by
  induction ds generalizing prefixProduct with
  | nil => rfl
  | cons a ds ih =>
    have ha := valid a (by simp)
    have hpa : prefixProduct*a ≠ 0 := fun h => (Field.of_mul_eq_zero h).elim hp ha
    simp only [invert, ih _ hpa (fun b hb => valid b (by simp [hb])), List.map_cons, Field.inv_mul]
    have x := Field.inv_mul_cancel hp
    have y := Field.inv_mul_cancel ha
    congr 2 <;> grind only

/-- Value before combining the phase columns. The singular branch uses base
subgroup equality at the reduced point in both the base and extension fields. -/
def value [DecidableEq F] (y h : F) : F :=
  if y = h then 1 else ((y^512-1)*(512:F)⁻¹)*(y-h)⁻¹*h

/-- Rust first tests the entire array for an equal root. Otherwise it batch-inverts
all differences. This model takes canonical decoded points. -/
def schedule [DecidableEq F] (hs : List F) (x : F) : List F :=
  let y := x^128
  if y ∈ hs then hs.map (fun h => if y = h then 1 else 0)
  else hs.zipWith (fun h inv => (y^512-1)*(512:F)⁻¹*inv*h)
    (invert (hs.map (y-·)) 1).1

theorem schedule_correct [DecidableEq F] (hs : List F) (x : F)
    (roots : ∀ h ∈ hs, h^512 = 1) :
    schedule hs x = hs.map (value (x^128)) := by
  simp only [schedule]
  split
  next hit =>
    apply List.map_congr_left
    intro h hh
    have cycle := roots _ hit
    by_cases eq : x^128 = h <;> simp [value, eq, cycle, AddCommGroup.sub_self,
      Semiring.zero_mul]
  next away =>
    have valid : ∀ a ∈ hs.map (x^128-·), a ≠ 0 := by
      intro a ha
      obtain ⟨h, hh, rfl⟩ := List.mem_map.mp ha
      have ne : x^128 ≠ h := fun eq => away (eq ▸ hh)
      grind only
    rw [invert_correct _ 1 (Ne.symm Field.zero_ne_one) valid]
    rw [List.map_map, List.zipWith_map_right, List.zipWith_self]
    apply List.map_congr_left
    intro h hh
    have ne : x^128 ≠ h := fun eq => away (eq ▸ hh)
    simp only [Function.comp_apply, value, if_neg ne]

/-- Fourier form of a phase selector, expressed at the reduced point. -/
def series (h y : F) : F := (512:F)⁻¹ * total 512 (fun k => (h⁻¹*y)^k)

theorem value_eq_series [DecidableEq F] {h : F} (root : h^512 = 1)
    (period : (512:F) ≠ 0) (y : F) : value y h = series h y := by
  have hn : h ≠ 0 := fun z => by rw [show (512 : Nat) = 511 + 1 by decide, Semiring.pow_succ, z, Semiring.mul_zero] at root; exact Field.zero_ne_one root
  have hi := Field.inv_mul_cancel hn
  by_cases eq : y = h
  · subst y
    rw [value, if_pos rfl, series, hi]
    simp only [Semiring.one_pow, sumOnes]
    exact (Field.inv_mul_cancel period).symm.trans
      (congrArg ((512:F)⁻¹ * ·) (Semiring.ofNat_eq_natCast 512))
  · have hz : y-h ≠ 0 := by grind only
    have cancel := Field.inv_mul_cancel hz
    have factor := geometricSeries 512 (h⁻¹*y)
    rw [CommSemiring.mul_pow, invPower, root, Field.inv_one, Semiring.one_mul] at factor
    let t := total 512 (fun k => (h⁻¹*y)^k)
    have scaled : (y-h)*t = (y^512-1)*h := by
      change (h⁻¹*y-1)*t = y^512-1 at factor
      rw [← factor]
      have rebracket : h*(h⁻¹*y-1) = y-h := by
        clear factor cancel hz eq root period
        grind only
      rw [← rebracket]
      simp only [Semiring.mul_assoc, CommSemiring.mul_comm]
    change (if y = h then 1 else _) = (512:F)⁻¹*t
    rw [if_neg eq]
    calc
      _ = (512:F)⁻¹ * ((y-h)⁻¹ * ((y^512-1)*h)) := by simp only [CommSemiring.mul_comm, CommSemiring.mul_left_comm]
      _ = _ := by rw [← scaled, ← Semiring.mul_assoc (y-h)⁻¹, cancel, Semiring.one_mul]

/-- Coefficients at degrees 0,128,…,65408 of the normalized geometric sum. -/
def coefficients (h : F) : List F :=
  AirQuotientView.space 127 ((List.range 512).map (fun k => (512:F)⁻¹ * (h⁻¹)^k))

theorem coefficient_extent (h : F) : (coefficients h).length = 65409 := by
  generalize eq : (List.range 512).map (fun k => (512:F)⁻¹ * (h⁻¹)^k) = cs
  have len := congrArg List.length eq
  simp only [List.length_map, List.length_range] at len
  unfold coefficients
  rw [eq]
  cases cs with
  | nil => simp at len
  | cons a cs => rw [AirQuotientView.spaceLength]; simp only [List.length_cons] at len; omega

set_option maxRecDepth 4096 in
theorem eval_coefficients (h x : F) : evaluate (coefficients h) x = series h (x^128) := by
  rw [coefficients, AirQuotientView.evalSpace, Butterfly.evalSeries, series, ← sumScale, total_eq_sum]
  congr 1
  apply List.map_congr_left
  intro k _
  rw [CommSemiring.mul_pow]
  grind only

theorem schedule_polynomials [DecidableEq F] (hs : List F) (x : F)
    (roots : ∀ h ∈ hs, h^512 = 1) (period : (512:F) ≠ 0) :
    schedule hs x = hs.map (fun h => evaluate (coefficients h) x) := by
  rw [schedule_correct _ _ roots]
  exact List.map_congr_left fun h hh =>
    (value_eq_series (roots _ hh) period _).trans (eval_coefficients h x).symm

end Fastpq.PeriodicSelectors
