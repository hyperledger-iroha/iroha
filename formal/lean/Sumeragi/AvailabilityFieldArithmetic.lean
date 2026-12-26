import Sumeragi.AvailabilityFieldPowers
import Sumeragi.AvailabilityFieldCycle
import Sumeragi.AvailabilityFieldTableBuild
import Sumeragi.AvailabilityNativeField

/-! The three checked RS16 table readers. An outer `none` denotes an invalid
array access. The inner `none` of inversion is Rust's result for zero. -/
namespace Sumeragi.Availability.FieldArithmetic

open FieldTableBuild (Tables Correct)

def mul (t : Tables) (a b : UInt16) : Option UInt16 := do
  if FieldRules.mulZero a b then return 0
  let la ← t.log[a.toNat]?
  let lb ← t.log[b.toNat]?
  t.exp[FieldRules.mulIndex la.toNat lb.toNat]?

def inv (t : Tables) (a : UInt16) : Option (Option UInt16) := do
  if FieldRules.invZero a then return none
  let la ← t.log[a.toNat]?
  let v ← t.exp[FieldRules.invIndex la.toNat]?
  return some v

def pow (t : Tables) (i : Nat) : Option UInt16 := t.exp[FieldRules.powIndex i]?

private theorem indexWord {i : Nat} (hi : i < 65535) : (UInt16.ofNat i).toNat = i :=
  UInt16.toNat_ofNat_of_lt' (by change i < 65536; omega)

/-- Every product lookup is in range in the initialized table, including sums
of exponents that cross into the copied second half. -/
theorem mul_correct {t : Tables} (ok : Correct t) (a b : UInt16) :
    mul t a b = some (WordProduct.mul a b) := by
  by_cases ha : a = 0
  · subst a; simp [mul, FieldRules.mulZero, FieldPowers.zero_mul]
  by_cases hb : b = 0
  · subst b; simp [mul, FieldRules.mulZero, FieldPowers.mul_zero]
  obtain ⟨i, hi, rfl⟩ := FieldCycle.covers ha
  obtain ⟨j, hj, rfl⟩ := FieldCycle.covers hb
  have address : i+j < 131070 := by omega
  simp [mul, FieldRules.mulZero, ha, hb, ok.logAt i hi, ok.logAt j hj, indexWord hi,
    indexWord hj, FieldRules.mulIndex, ok.expAt _ address, FieldCycle.periodic_mod,
    FieldPowers.mul_points]

/-- The table rejects inversion of zero. -/
theorem inv_zero (t : Tables) : inv t 0 = some none := by simp [inv, FieldRules.invZero]

/-- For every nonzero native word the returned inverse multiplies to one under
the independent polynomial multiplier. The inverse of one reads slot 65,535. -/
theorem inv_correct {t : Tables} (ok : Correct t) {a : UInt16} (nz : a ≠ 0) :
    ∃ b, inv t a = some (some b) ∧ WordProduct.mul a b = 1 := by
  obtain ⟨i, hi, rfl⟩ := FieldCycle.covers nz
  have address : 65535-i < 131070 := by omega
  refine ⟨Codec.nativePoint (65535-i), ?_, ?_⟩
  · simp [inv, FieldRules.invZero, nz, ok.logAt i hi, indexWord hi, FieldRules.invIndex,
      show FieldRules.period = 65535 by decide, ok.expAt _ address, FieldCycle.periodic_mod]
  · rw [FieldPowers.mul_points, show i + (65535-i) = 65535 by omega]
    exact FieldCycle.periodic 0

/-- The exponent reader reduces arbitrary natural exponents to the actual
period. This includes every Rust `usize` exponent. -/
theorem pow_correct {t : Tables} (ok : Correct t) (i : Nat) :
    pow t i = some (Codec.nativePoint i) := by
  have low := Nat.mod_lt i (by decide : 0 < 65535)
  simp [pow, FieldRules.powIndex, show FieldRules.period = 65535 by decide,
    ok.expAt (i%65535) (by omega), Nat.mod_eq_of_lt low, FieldCycle.periodic_mod]

/-- Construction of both arrays and all reader proofs use the concrete orbit
of the Rust reduction polynomial. -/
theorem initialized : ∃ t, FieldTableBuild.build = some t ∧ Correct t :=
  FieldTableBuild.build_correct (fun _ hi _ hj => FieldCycle.injective hi hj)
    (fun i _ => FieldCycle.nonzero i)

/-- Substituting the table readers for field operations preserves every word.
Rust represents the undefined reciprocal of zero by its inner Option. -/
theorem field_mul {t : Tables} (ok : Correct t) (a b : UInt16) :
    (mul t a b).map NativeField.Word.mk = some (NativeField.Word.mk a * NativeField.Word.mk b) := by
  rw [mul_correct ok]; rfl

theorem field_inv {t : Tables} (ok : Correct t) (a : UInt16) :
    (inv t a).map (Option.map NativeField.Word.mk) =
      some (if a = 0 then none else some (NativeField.Word.mk a)⁻¹) := by
  by_cases nz : a = 0
  · subst a; rw [inv_zero]; rfl
  obtain ⟨b, read, unit⟩ := inv_correct ok nz
  have same : NativeField.Word.mk b = (NativeField.Word.mk a)⁻¹ := by
    apply Lean.Grind.Field.eq_inv_of_mul_eq_one
    rw [Lean.Grind.CommRing.mul_comm]
    exact congrArg NativeField.Word.mk unit
  simp [read, nz, same]

theorem field_pow {t : Tables} (ok : Correct t) (i : Nat) :
    (pow t i).map NativeField.Word.mk = some (NativeField.interpretation.x ^ i) := by
  rw [pow_correct ok, Option.map_some]
  exact congrArg some (NativeField.point_power i)

end Sumeragi.Availability.FieldArithmetic
