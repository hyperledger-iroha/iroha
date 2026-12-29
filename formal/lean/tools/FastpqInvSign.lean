import FastpqInvMatrix
import FastpqInvOperands

/-! Graviola 0.4.5, arm64 edwards25519_scalarmuldouble.rs, words 2024–2047.
The last divstep block produces a signed unit for nonzero inputs. Its
unshifted numerator is ±2^59, so the low word determines the sign. -/
namespace Fastpq.Security.InvSign
open InvMatrix InvOperands
set_option maxHeartbeats 900000
set_option maxRecDepth 8192

/-- MUL, MADD and ASR #63 use only the lowest word of each input. -/
def flag (r : InvMatrix.Row) (x y : Int) : BitVec 64 :=
  let lo := BitVec.ofInt 64 x * BitVec.ofInt 64 r.a
  let sum := BitVec.ofInt 64 y * BitVec.ofInt 64 r.b + lo
  sum.sshiftRight 63

theorem low (r : InvMatrix.Row) (x y : Int) :
    flag r x y = (BitVec.ofInt 64 (dot r x y)).sshiftRight 63 := by
  simp only [flag,← BitVec.ofInt_mul,← BitVec.ofInt_add,dot,
    Int.mul_comm x r.a,Int.mul_comm y r.b,Int.add_comm (r.b*y)]

private theorem masks (w : BitVec 64) :
    w.sshiftRight 63 = 0 ∨ w.sshiftRight 63 = BitVec.allOnes 64 := by
  have lo := BitVec.le_toInt w
  have hi := BitVec.toInt_lt (x := w)
  rw [BitVec.sshiftRight_eq,Int.shiftRight_eq_div_pow]
  by_cases h : w.toInt < 0
  · right
    rw [show w.toInt / ↑(2^63 : Nat) = -1 by omega]
    rfl
  · left
    rw [show w.toInt / ↑(2^63 : Nat) = 0 by omega]
    rfl

def flip (r : InvMatrix.Row) (x y : Int) : Bool := flag r x y != 0

/-- The mask used by prepare is exactly the result of ASR. -/
theorem mask_eq (r : InvMatrix.Row) (x y : Int) :
    mask (flip r x y) = (flag r x y).toNat := by
  rw [flip,low]
  rcases masks (BitVec.ofInt 64 (dot r x y)) with h|h <;> rw [h] <;> decide

/-- CMP, CSETM MI, CNEG MI and EOR. Both rows receive the same mask.
Only the first row feeds the final product. -/
def adjusted (f : Bool) (r : InvMatrix.Row) : InvMatrix.Row :=
  ⟨value (prepare f r.a),value (prepare f r.b)⟩

def correct (r : InvMatrix.Row) (x y : Int) : InvMatrix.Row := adjusted (flip r x y) r

theorem adjusted_eq (f : Bool) (r : InvMatrix.Row) (h : r.a.natAbs + r.b.natAbs ≤ 2^59) :
    adjusted f r = (if f then ⟨-r.a,-r.b⟩ else r) := by
  have a := (prepared f r.a (by omega)).2
  have b := (prepared f r.b (by omega)).2
  cases f <;> simp only [adjusted,a,b,Bool.false_eq_true,↓reduceIte]

theorem signs (r : InvMatrix.Row) (x y : Int) (h : r.a.natAbs + r.b.natAbs ≤ 2^59) :
    correct r x y = r ∨ correct r x y = ⟨-r.a,-r.b⟩ := by
  rw [correct,adjusted_eq _ _ h]
  split <;> simp

theorem positive (r : InvMatrix.Row) (x y : Int) (h : r.a.natAbs + r.b.natAbs ≤ 2^59)
    (eq : dot r x y = 2^59) : correct r x y = r := by
  rw [correct,adjusted_eq _ _ h,flip,low,eq]
  rfl

theorem negative (r : InvMatrix.Row) (x y : Int) (h : r.a.natAbs + r.b.natAbs ≤ 2^59)
    (eq : dot r x y = -(2^59)) : correct r x y = ⟨-r.a,-r.b⟩ := by
  rw [correct,adjusted_eq _ _ h,flip,low,eq]
  rfl

theorem zero (r : InvMatrix.Row) (x y : Int) (h : r.a.natAbs + r.b.natAbs ≤ 2^59)
    (eq : dot r x y = 0) : correct r x y = r := by
  rw [correct,adjusted_eq _ _ h,flip,low,eq]
  rfl

/-- AND selects the magnitudes whose complemented products need
compensation. ADD places the initial carry in X9. -/
def seed (r : InvMatrix.Row) (x y : Int) : BitVec 64 :=
  let f := flip r x y
  BitVec.ofInt 64 (carry (prepare f r.a)) + BitVec.ofInt 64 (carry (prepare f r.b))

private theorem carry_eq (c : Coeff) (h : Valid c) :
    carry c = ((-value c).toNat : Int) := by
  rw [carry,selected c h _ h.2.2,value]
  unfold Valid at h
  split <;> omega

theorem seed_eq (r : InvMatrix.Row) (x y : Int)
    (h : r.a.natAbs + r.b.natAbs ≤ 2^59) :
    (seed r x y).toNat = (-(correct r x y).a).toNat + (-(correct r x y).b).toNat := by
  let f := flip r x y
  have a := (prepared f r.a (by omega)).1
  have b := (prepared f r.b (by omega)).1
  have m := carry_bound _ a
  have n := carry_bound _ b
  simp only [seed,← BitVec.ofInt_add,BitVec.toNat_ofInt]
  rw [Int.emod_eq_of_lt (by unfold f at m n; omega) (by unfold f at m n; omega)]
  rw [carry_eq _ a,carry_eq _ b,correct,adjusted]
  dsimp only [f]
  omega

def Checked : Prop := ∀ (r : InvMatrix.Row) (x y : Int), r.a.natAbs + r.b.natAbs ≤ 2^59 →
  mask (flip r x y) = (flag r x y).toNat ∧
  (dot r x y = 0 → correct r x y = r) ∧
  (dot r x y = 2^59 → correct r x y = r) ∧
  (dot r x y = -(2^59) → correct r x y = ⟨-r.a,-r.b⟩) ∧
  (correct r x y = r ∨ correct r x y = ⟨-r.a,-r.b⟩) ∧
  (seed r x y).toNat = (-(correct r x y).a).toNat + (-(correct r x y).b).toNat

theorem checked : Checked := by
  intro r x y h
  exact ⟨mask_eq r x y,zero r x y h,positive r x y h,negative r x y h,
    signs r x y h,seed_eq r x y h⟩

end Fastpq.Security.InvSign
