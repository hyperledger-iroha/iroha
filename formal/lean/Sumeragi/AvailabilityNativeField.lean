import Sumeragi.AvailabilityFieldCycle
import Sumeragi.AvailabilityKernelRow

/-! XOR and the native polynomial word product form the concrete 65,536-element
field. The generator cycle supplies representations of every nonzero word. -/
namespace Sumeragi.Availability.NativeField

open WordProduct (mul)
open Lean.Grind

private theorem comm (a b : UInt16) : mul a b = mul b a := by
  by_cases ha : a = 0
  · subst a; rw [FieldPowers.zero_mul, FieldPowers.mul_zero]
  by_cases hb : b = 0
  · subst b; rw [FieldPowers.zero_mul, FieldPowers.mul_zero]
  obtain ⟨i, _, rfl⟩ := FieldCycle.covers ha
  obtain ⟨j, _, rfl⟩ := FieldCycle.covers hb
  rw [FieldPowers.mul_points, FieldPowers.mul_points, Nat.add_comm]

private theorem assoc (a b c : UInt16) : mul (mul a b) c = mul a (mul b c) := by
  by_cases ha : a = 0
  · subst a; simp only [FieldPowers.zero_mul]
  by_cases hb : b = 0
  · subst b; simp only [FieldPowers.zero_mul, FieldPowers.mul_zero]
  by_cases hc : c = 0
  · subst c; simp only [FieldPowers.mul_zero]
  obtain ⟨i, _, rfl⟩ := FieldCycle.covers ha
  obtain ⟨j, _, rfl⟩ := FieldCycle.covers hb
  obtain ⟨k, _, rfl⟩ := FieldCycle.covers hc
  simp only [FieldPowers.mul_points, Nat.add_assoc]

private theorem basis_xor (a b : UInt16) (i : Nat) :
    WordProduct.basis (a ^^^ b) i = WordProduct.basis a i ^^^ WordProduct.basis b i := by
  induction i with
  | zero => rfl
  | succ i ih => simp only [WordProduct.basis, WordProduct.xtime_eq_mulX, ih, PairRecovery.mulX_xor]

private theorem distribute (a b c : UInt16) : mul (a ^^^ b) c = mul a c ^^^ mul b c := by
  have rearrange (p q r s : UInt16) : (p ^^^ q) ^^^ (r ^^^ s) = (p ^^^ r) ^^^ (q ^^^ s) := by
    ac_rfl
  have window (bits : Nat → Bool) (i n : Nat) :
      WordProduct.contributions (a ^^^ b) bits i n =
        WordProduct.contributions a bits i n ^^^ WordProduct.contributions b bits i n := by
    induction n generalizing i with
    | zero => simp [WordProduct.contributions]
    | succ n ih =>
      simp only [WordProduct.contributions, ih, basis_xor]
      cases bits i <;> simp [rearrange]
  rw [WordProduct.mul_eq_contributions, WordProduct.mul_eq_contributions, WordProduct.mul_eq_contributions]
  apply window

private theorem mul_one (a : UInt16) : mul a 1 = a := (comm a 1).trans (WordProduct.one_mul a)

private def power (a : UInt16) : Nat → UInt16
  | 0 => 1
  | n+1 => mul (power a n) a

private theorem power_point (i n : Nat) :
    power (Codec.nativePoint i) n = Codec.nativePoint (n*i) := by
  induction n with
  | zero => simp [power, Codec.nativePoint]
  | succ n ih => rw [power, ih, FieldPowers.mul_points, Nat.succ_mul]

/-- Inversion is the native word product raised to 65,534, including zero at zero. -/
private def inverse (a : UInt16) := power a 65534

private theorem inverse_zero : inverse 0 = 0 := FieldPowers.mul_zero _

private theorem mul_inverse {a : UInt16} (h : a ≠ 0) : mul a (inverse a) = 1 := by
  obtain ⟨i, _, rfl⟩ := FieldCycle.covers h
  rw [inverse, power_point, FieldPowers.mul_points, ← FieldCycle.periodic_mod]
  have total : i + 65534 * i = i * 65535 := by omega
  rw [total, Nat.mul_mod_left]
  rfl

private theorem inverse_one : inverse 1 = 1 :=
  (WordProduct.one_mul _).symm.trans (mul_inverse (by decide))

private theorem inverse_inverse (a : UInt16) : inverse (inverse a) = a := by
  by_cases h : a = 0
  · subst a; rw [inverse_zero, inverse_zero]
  have nonzero : inverse a ≠ 0 := by
    intro zero
    have eq := mul_inverse h
    rw [zero, FieldPowers.mul_zero] at eq
    contradiction
  calc
    inverse (inverse a) = mul 1 (inverse (inverse a)) := (WordProduct.one_mul _).symm
    _ = mul (mul a (inverse a)) (inverse (inverse a)) := by rw [mul_inverse h]
    _ = mul a (mul (inverse a) (inverse (inverse a))) := assoc _ _ _
    _ = a := by rw [mul_inverse nonzero, mul_one]

/-- A field element with the exact bits of an RS16 symbol. -/
structure Word where
  val : UInt16
  deriving DecidableEq

private def numeral : Nat → Word
  | 0 => ⟨0⟩
  | n+1 => ⟨(numeral n).val ^^^ 1⟩

instance (n : Nat) : OfNat Word n := ⟨numeral n⟩
instance : NatCast Word := ⟨numeral⟩
instance : IntCast Word := ⟨fun i => numeral i.natAbs⟩
instance : Add Word := ⟨fun a b => ⟨a.val ^^^ b.val⟩⟩
instance : Neg Word := ⟨id⟩
instance : Sub Word := ⟨(· + ·)⟩
instance : Mul Word := ⟨fun a b => ⟨mul a.val b.val⟩⟩
instance : Inv Word := ⟨fun a => ⟨inverse a.val⟩⟩
instance : Div Word := ⟨fun a b => a * b⁻¹⟩
instance : SMul Nat Word := ⟨fun n a => numeral n * a⟩
instance : SMul Int Word := ⟨fun i a => numeral i.natAbs * a⟩
instance : HPow Word Nat Word := ⟨fun a n => ⟨power a.val n⟩⟩
instance : HPow Word Int Word := ⟨fun a n => match n with
  | .ofNat k => a ^ k
  | .negSucc k => (a ^ (k+1))⁻¹⟩

instance : Field Word where
  add_zero := fun a => congrArg Word.mk (@UInt16.xor_zero a.val)
  add_comm := fun a b => congrArg Word.mk (UInt16.xor_comm a.val b.val)
  add_assoc := fun a b c => congrArg Word.mk (UInt16.xor_assoc a.val b.val c.val)
  mul_assoc := fun a b c => congrArg Word.mk (assoc a.val b.val c.val)
  mul_one := fun a => congrArg Word.mk (mul_one a.val)
  one_mul := fun a => congrArg Word.mk (WordProduct.one_mul a.val)
  mul_comm := fun a b => congrArg Word.mk (comm a.val b.val)
  left_distrib := fun a b c => congrArg Word.mk (by
    change mul a.val (b.val ^^^ c.val) = mul a.val b.val ^^^ mul a.val c.val
    rw [comm a.val, distribute, comm b.val, comm c.val])
  right_distrib := fun a b c => congrArg Word.mk (distribute a.val b.val c.val)
  zero_mul := fun a => congrArg Word.mk (FieldPowers.zero_mul a.val)
  mul_zero := fun a => congrArg Word.mk (FieldPowers.mul_zero a.val)
  pow_zero := by intros; rfl
  pow_succ := by intros; rfl
  neg_add_cancel := fun a => congrArg Word.mk (@UInt16.xor_self a.val)
  sub_eq_add_neg := by intros; rfl
  intCast_neg := fun i => congrArg numeral (Int.natAbs_neg i)
  neg_zsmul := fun i a => congrArg (fun n => numeral n * a) (Int.natAbs_neg i)
  div_eq_mul_inv := by intros; rfl
  zero_ne_one := by decide
  inv_zero := congrArg Word.mk inverse_zero
  mul_inv_cancel := by
    intro a h
    apply congrArg Word.mk
    apply mul_inverse
    exact fun zero => h (congrArg Word.mk zero)
  zpow_zero := by intros; rfl
  zpow_succ := by intros; rfl
  zpow_neg := by
    intro a n
    cases n with
    | ofNat k =>
      cases k with
      | zero => exact congrArg Word.mk inverse_one.symm
      | succ k => rfl
    | negSucc k => exact congrArg Word.mk (inverse_inverse _).symm

/-- The row kernel's ground field has its native word as the canonical representative. -/
def interpretation : KernelRow.Interpretation Word where
  embed := Word.mk
  x := ⟨Codec.nativePoint 1⟩
  one := rfl
  addition := by intros; rfl
  generator := fun a => congrArg Word.mk (by
    change Codec.mulX a = mul (Codec.mulX 1) a
    rw [FieldPowers.mul_step, WordProduct.one_mul])

theorem embed_injective {a b : UInt16} (h : interpretation.embed a = interpretation.embed b) :
    a = b := congrArg Word.val h

theorem charTwo (a : Word) : a + a = 0 := congrArg Word.mk (@UInt16.xor_self a.val)

/-- Each native evaluation point equals the corresponding power in the word field. -/
theorem point_power (i : Nat) : Word.mk (Codec.nativePoint i) = interpretation.x ^ i := by
  induction i with
  | zero => rfl
  | succ i ih =>
    rw [Semiring.pow_succ, CommRing.mul_comm, ← ih]
    exact interpretation.generator _

end Sumeragi.Availability.NativeField
