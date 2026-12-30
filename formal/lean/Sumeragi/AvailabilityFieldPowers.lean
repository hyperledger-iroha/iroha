import Sumeragi.AvailabilityWordProduct
import Sumeragi.AvailabilityPairRecovery

/-! Multiplication of the concrete RS16 generator powers, without assuming a
field interpretation or any logarithm-table property. -/
namespace Sumeragi.Availability.FieldPowers

private theorem basis_step (a : UInt16) (i : Nat) :
    WordProduct.basis (Codec.mulX a) i = Codec.mulX (WordProduct.basis a i) := by
  induction i with
  | zero => rfl
  | succ i ih => simp only [WordProduct.basis, WordProduct.xtime_eq_mulX, ih]

private theorem contributions_step (a : UInt16) (bits : Nat → Bool) (start count : Nat) :
    WordProduct.contributions (Codec.mulX a) bits start count =
      Codec.mulX (WordProduct.contributions a bits start count) := by
  have stepZero : Codec.mulX 0 = 0 := by decide
  induction count generalizing start with
  | zero => exact stepZero.symm
  | succ n ih =>
    simp only [WordProduct.contributions, PairRecovery.mulX_xor, basis_step, ih]
    cases bits start <;> simp only [Bool.false_eq_true, ↓reduceIte, stepZero]

theorem mul_step (a b : UInt16) :
    WordProduct.mul (Codec.mulX a) b = Codec.mulX (WordProduct.mul a b) := by
  simp only [WordProduct.mul_eq_contributions, contributions_step]

/-- The bit-serial multiplier adds exponents before period reduction. -/
theorem mul_points (i j : Nat) :
    WordProduct.mul (Codec.nativePoint i) (Codec.nativePoint j) = Codec.nativePoint (i+j) := by
  induction i with
  | zero => simp only [Nat.zero_add, Codec.nativePoint, WordProduct.one_mul]
  | succ i ih => rw [Nat.succ_add, Codec.nativePoint, mul_step, ih, Codec.nativePoint]

theorem mul_zero (a : UInt16) : WordProduct.mul a 0 = 0 := by
  have h (start count : Nat) : WordProduct.contributions a (fun _ => false) start count = 0 := by
    induction count generalizing start with
    | zero => rfl
    | succ n ih => simp [WordProduct.contributions, ih]
  rw [WordProduct.mul_eq_contributions]
  exact h 0 16

theorem zero_mul (a : UInt16) : WordProduct.mul 0 a = 0 := by
  have zero (i : Nat) : WordProduct.basis 0 i = 0 := by
    induction i with
    | zero => rfl
    | succ i ih => rw [WordProduct.basis, ih]; rfl
  have h (start count : Nat) : WordProduct.contributions 0 a.toBitVec.getLsbD start count = 0 := by
    induction count generalizing start with
    | zero => rfl
    | succ n ih => simp [WordProduct.contributions, ih, zero]
  rw [WordProduct.mul_eq_contributions, h]

end Sumeragi.Availability.FieldPowers
