import Fastpq.PeriodicSelectors
import Fastpq.ColumnLayout

/-! The verifier fills 41 positions of each 342-cell row from fixed phase
polynomials. The witness supplies the other 301 positions. Both the byte
prefix schedule and the public/committed index order have independent checks. -/

-- Rust: crates/fastpq_prover/src/backend/compact_public_columns.rs::const PUBLIC_COLUMNS:
-- Rust: crates/fastpq_prover/src/backend/compact_public_columns.rs::const fn committed_columns()
-- Rust: crates/fastpq_prover/src/backend/compact_public_columns.rs::const NODE_DOMAIN:
-- Rust: crates/fastpq_prover/src/backend/compact_public_columns.rs::fn domain_limb(
-- Rust: crates/fastpq_prover/src/backend/compact_public_columns.rs::fn base_values(
-- Rust: crates/fastpq_prover/src/backend/compact_public_columns.rs::fn evaluate<F: PolynomialField>(
-- Rust: crates/fastpq_prover/src/backend/compact_public_columns.rs::fn project_base_row(
-- Rust: crates/fastpq_prover/src/backend/compact_public_columns.rs::fn reconstruct_pair_at<F: PolynomialField>(
-- Rust: crates/fastpq_prover/src/backend/compact_public_columns.rs::fn reconstruct_at<F: PolynomialField>(
-- Rust: crates/fastpq_prover/src/backend/deep_masked_quotient.rs::fn reconstruct(

namespace Fastpq.PublicColumns
open Lean.Grind Fastpq.Algebra.Terminal Fastpq.CompositionPolynomial
open Sumeragi.Availability.Interpolation (evaluate)
attribute [local instance] Semiring.natCast
variable {F : Type} [Field F]

/-- Little-endian words in the first 16 bytes of the fixed domain string. -/
def limb : Nat → Nat
  | 0 => 1953718630 | 1 => 1983541616 | 2 => 1836268081 | 3 => 1869494900 | _ => 0

def base (p : Nat) (i : Fin 41) : Nat :=
  if p ≥ 408 then 0
  else if i.val < 4 then limb i.val
  else if i.val < 15 then 0
  else if i.val < 39 then if p < 6 ∧ 24*p+(i.val-15) < 83 then 1 else 0
  else if i.val = 39 then 83 else if p < 6 then min (24*(p+1)) 83 else 83

/-- Rust's short linear combinations of the 512 potentially nonzero extension values. -/
def cell (phases : Nat → F) (i : Fin 41) : F :=
  let active := total 408 phases
  let three := phases 0 + phases 1 + phases 2
  if i.val < 4 then active * (limb i.val : F)
  else if i.val < 15 then 0
  else if i.val < 39 then if i.val-15 < 11 then three + phases 3 else three
  else if i.val = 39 then active*83
  else phases 0 * 24 + phases 1 * 48 + phases 2 * 72 + (active-three)*83

private theorem oneHotTotal (p : Nat) :
    total 408 (fun j => if j = p then (1:F) else 0) = if p < 408 then 1 else 0 :=
  sumDiagonal 408 p 1

private def hot (p j : Nat) : F := if j = p then 1 else 0

private theorem firstThree (p : Nat) :
    hot (F := F) p 0 + hot p 1 + hot p 2 = if p < 3 then 1 else 0 := by
  cases p with
  | zero => simp [hot, Semiring.add_zero]
  | succ p =>
    cases p with
    | zero => simp [hot, Semiring.add_zero, AddCommMonoid.zero_add]
    | succ p =>
      cases p <;> simp [hot, Semiring.add_zero, AddCommMonoid.zero_add] <;> omega

private theorem presence (p byte : Nat) (size : byte < 24) :
    (if byte < 11 then (if p < 3 then (1:F) else 0) + hot p 3 else if p < 3 then 1 else 0) =
      ((if p < 6 ∧ 24*p+byte < 83 then 1 else 0 : Nat) : F) := by
  unfold hot
  repeat' split
  all_goals first | (exfalso; omega) |
    simp only [Semiring.natCast_zero, Semiring.natCast_one, Semiring.add_zero, AddCommMonoid.zero_add]

private theorem prefixCount (p : Nat) :
    hot (F := F) p 0 * 24 + hot p 1 * 48 + hot p 2 * 72 +
      ((if p < 408 then 1 else 0)-(if p < 3 then 1 else 0))*83 =
      ((if p ≥ 408 then 0 else if p < 6 then min (24*(p+1)) 83 else 83 : Nat) : F) := by
  by_cases h₀ : p = 0
  · subst p; simp [hot, Semiring.natCast_eq_ofNat]; grind
  by_cases h₁ : p = 1
  · subst p; simp [hot, Semiring.natCast_eq_ofNat]; grind
  by_cases h₂ : p = 2
  · subst p; simp [hot, Semiring.natCast_eq_ofNat]; grind
  have large : 3 ≤ p := by omega
  have size : min (24*(p+1)) 83 = 83 := by omega
  simp only [hot, if_neg (Ne.symm h₀), if_neg (Ne.symm h₁), if_neg (Ne.symm h₂),
    if_neg (show ¬p<3 by omega), size, ite_self, Semiring.zero_mul, AddCommMonoid.zero_add]
  by_cases active : p < 408
  · rw [if_pos active, if_neg (show ¬p ≥ 408 by omega), ← Semiring.ofNat_eq_natCast 83]; grind
  · rw [if_neg active, if_pos (by omega), Semiring.natCast_zero]; grind

theorem subgroup_cell (p : Nat) (i : Fin 41) :
    cell (fun j => if j = p then (1:F) else 0) i = (base p i : F) := by
  change cell (hot p) i = _
  simp only [cell, base]
  rw [show total 408 (hot p) = (if p<408 then (1:F) else 0) from oneHotTotal p, firstThree]
  by_cases l : i.val < 4
  · rw [if_pos l]
    by_cases a : p < 408
    · rw [if_pos a, if_neg (by omega), if_pos l, Semiring.one_mul]
    · rw [if_neg a, if_pos (by omega), Semiring.zero_mul, Semiring.natCast_zero]
  by_cases z : i.val < 15
  · simp only [if_neg l, if_pos z, ite_self, Semiring.natCast_zero]
  by_cases b : i.val < 39
  · simp only [if_neg l, if_neg z, if_pos b]
    rw [presence p (i.val-15) (by omega)]
    by_cases a : p < 408
    · simp only [if_neg (show ¬p ≥ 408 by omega)]
    · simp only [if_pos (show p ≥ 408 by omega),
        if_neg (show ¬(p < 6 ∧ 24*p+(i.val-15) < 83) by omega)]
  simp only [if_neg l, if_neg z, if_neg b]
  by_cases len : i.val = 39
  · simp only [if_pos len]
    by_cases a : p < 408
    · rw [if_pos a, if_neg (by omega), Semiring.one_mul]; exact Semiring.ofNat_eq_natCast 83
    · rw [if_neg a, if_pos (by omega), Semiring.zero_mul, Semiring.natCast_zero]
  · rw [if_neg len, prefixCount]
    simp only [if_neg len]

private def Bounded (f : F → F) : Prop :=
  ∃ p : List F, p.length ≤ 65409 ∧ ∀ x, evaluate p x = f x

private theorem boundedZero : Bounded (fun _ : F => 0) := ⟨[], Nat.zero_le _, fun _ => rfl⟩

private theorem boundedAdd {f g : F → F} (a : Bounded f) (b : Bounded g) :
    Bounded (fun x => f x + g x) := by
  obtain ⟨p, hp, ep⟩ := a
  obtain ⟨q, hq, eq⟩ := b
  exact ⟨add p q, by rw [length_add]; exact Nat.max_le.mpr ⟨hp,hq⟩,
    fun x => by rw [eval_add, ep, eq]⟩

private theorem boundedScale {f : F → F} (a : Bounded f) (c : F) :
    Bounded (fun x => f x * c) := by
  obtain ⟨p, hp, ep⟩ := a
  exact ⟨scale c p, by simpa only [scale, List.length_map] using hp,
    fun x => by rw [eval_scale, ep, CommSemiring.mul_comm]⟩

private theorem boundedSub {f g : F → F} (a : Bounded f) (b : Bounded g) :
    Bounded (fun x => f x - g x) := by
  simpa only [Ring.mul_neg, Semiring.mul_one, AddCommGroup.sub_eq_add_neg] using
    boundedAdd a (boundedScale b (-1))

private theorem boundedTotal (phases : Nat → F → F) (n : Nat) (bounds : ∀ j, Bounded (phases j)) :
    Bounded (fun x => total n (fun j => phases j x)) := by
  induction n with
  | zero => exact boundedZero
  | succ n ih => exact boundedAdd ih (bounds n)

/-- All 41 polynomials have degree at most 65,408, including at quartic OOD points. -/
theorem public_degree (roots : Nat → F) (i : Fin 41) :
    ∃ p : List F, p.length ≤ 65409 ∧ ∀ x,
      evaluate p x = cell (fun j => PeriodicSelectors.series (roots j) (x^128)) i := by
  let phases := fun j (x : F) => PeriodicSelectors.series (roots j) (x^128)
  have b (j : Nat) : Bounded (phases j) :=
    ⟨_, Nat.le_of_eq (PeriodicSelectors.coefficient_extent _), PeriodicSelectors.eval_coefficients _⟩
  have active := boundedTotal phases 408 b
  have three := boundedAdd (boundedAdd (b 0) (b 1)) (b 2)
  change Bounded (fun x => cell (fun j => phases j x) i)
  simp only [cell]
  split <;> try exact boundedScale active _
  split <;> try exact boundedZero
  split
  · split
    · exact boundedAdd three (b 3)
    · exact three
  · split
    · exact boundedScale active _
    · exact boundedAdd (boundedAdd (boundedAdd (boundedScale (b 0) _) (boundedScale (b 1) _))
        (boundedScale (b 2) _)) (boundedScale (boundedSub active three) _)

end Fastpq.PublicColumns
