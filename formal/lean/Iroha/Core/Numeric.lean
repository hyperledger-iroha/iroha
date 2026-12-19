/-!
# Exact asset quantities

A canonical Iroha `Quantity` is `m * 10^-s` with `0 ≤ m ≤ 2^511 - 1` and `s ≤ 28`. Every such value
is a whole number of `10^-28` units, so the model represents a quantity by that natural number of
units and states the canonical domain as a predicate on it. Addition and subtraction of canonical
quantities are exact in these units; the only way they can fail is by leaving the domain, which is
what `checkedAdd` and `checkedSub` report.

Rust counterpart: `crates/iroha_primitives/src/numeric.rs` (`Quantity::checked_add`,
`Quantity::checked_sub`, `NumericSpec::check`).
-/

namespace Iroha

/-- Largest canonical fractional scale. -/
def maxScale : Nat := 28

/-- Largest canonical mantissa: the signed 512-bit maximum. -/
@[irreducible] def maxMantissa : Nat := 2 ^ 511 - 1

/-- `q` has a representation `m * 10^-s` at scale `s` inside the canonical domain. -/
def fitsAt (q : Nat) (s : Nat) : Bool :=
  q % 10 ^ (maxScale - s) == 0 && Nat.ble (q / 10 ^ (maxScale - s)) maxMantissa

/-- `q` is a canonical quantity: some scale in `0..=28` represents it exactly. -/
def representable (q : Nat) : Bool :=
  (List.range (maxScale + 1)).any (fitsAt q)

/-- `Quantity::checked_add`: exact sum, refused outside the canonical domain. -/
def checkedAdd (a b : Nat) : Option Nat :=
  if representable (a + b) then some (a + b) else none

/-- `Quantity::checked_sub`: exact difference, refused below zero or outside the domain. -/
def checkedSub (a b : Nat) : Option Nat :=
  if b ≤ a ∧ representable (a - b) then some (a - b) else none

theorem checkedAdd_eq_some {a b c : Nat} :
    checkedAdd a b = some c ↔ representable (a + b) = true ∧ c = a + b := by
  unfold checkedAdd
  generalize representable (a + b) = r
  cases r <;> simp [eq_comm]

theorem checkedSub_eq_some {a b c : Nat} :
    checkedSub a b = some c ↔ b ≤ a ∧ representable (a - b) = true ∧ c = a - b := by
  unfold checkedSub
  generalize representable (a - b) = r
  by_cases h : b ≤ a <;> cases r <;> simp [h, eq_comm]

/-- Zero is canonical. -/
theorem representable_zero : representable 0 = true := by
  unfold representable
  rw [List.any_eq_true]
  refine ⟨maxScale, List.mem_range.2 (Nat.lt_succ_self _), ?_⟩
  unfold fitsAt
  rw [Nat.sub_self, Nat.zero_div, Nat.zero_mod, Nat.ble_eq_true_of_le (Nat.zero_le maxMantissa)]
  rfl

attribute [irreducible] representable

/-- Numeric specification of an asset definition (`NumericSpec`). `none` is unconstrained. -/
structure NumericSpec where
  scale : Option Nat
  deriving DecidableEq, Repr

/-- `NumericSpec::check`: the canonical scale of `q` does not exceed the specified scale. -/
def NumericSpec.admits (spec : NumericSpec) (q : Nat) : Bool :=
  match spec.scale with
  | none => true
  | some s => q % 10 ^ (maxScale - s) == 0

@[simp] theorem NumericSpec.admits_zero (spec : NumericSpec) : spec.admits 0 = true := by
  unfold NumericSpec.admits
  split <;> simp

/-- Admitted quantities are closed under exact addition. -/
theorem NumericSpec.admits_add {spec : NumericSpec} {a b : Nat}
    (ha : spec.admits a = true) (hb : spec.admits b = true) : spec.admits (a + b) = true := by
  unfold NumericSpec.admits at *
  cases h : spec.scale with
  | none => rfl
  | some s =>
    simp only [h, beq_iff_eq] at ha hb ⊢
    rw [Nat.add_mod, ha, hb]; simp

/-- Admitted quantities are closed under exact subtraction. -/
theorem NumericSpec.admits_sub {spec : NumericSpec} {a b : Nat}
    (ha : spec.admits a = true) (hb : spec.admits b = true) : spec.admits (a - b) = true := by
  unfold NumericSpec.admits at *
  cases h : spec.scale with
  | none => rfl
  | some s =>
    simp only [h, beq_iff_eq] at ha hb ⊢
    exact Nat.mod_eq_zero_of_dvd
      (Nat.dvd_sub (Nat.dvd_of_mod_eq_zero ha) (Nat.dvd_of_mod_eq_zero hb))

end Iroha
