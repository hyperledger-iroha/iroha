import FastpqDeployDalekAbstract

/-! Packed register and stack slots use an 80-bit radix. Replacing a
range preserves the lower remainder and the quotient above the range.
The initialization mask works in byte coordinates instead. -/
namespace Fastpq.Security.DeployDalekAbstract

private theorem low (a b k i : Nat) (h : i < k) :
    slot (a % unit^k + unit^k * b) i = slot a i := by
  have div : unit^i * unit ∣ unit^k := by
    rw [← Nat.pow_succ]
    exact Nat.pow_dvd_pow unit h
  have eq : (a % unit^k + unit^k * b) % unit^k = a % unit^k := by
    rw [Nat.add_mul_mod_self_left,Nat.mod_mod]
  have small : (a % unit^k + unit^k * b) % unit^k % (unit^i*unit) = a % unit^k % (unit^i*unit) :=
    congrArg (fun t => t % (unit^i*unit)) eq
  rw [Nat.mod_mod_of_dvd _ div,Nat.mod_mod_of_dvd _ div] at small
  rw [slot,slot,← Nat.mod_mul_right_div_self,← Nat.mod_mul_right_div_self a,small]

private theorem high (a b k i : Nat) (h : k ≤ i) :
    slot (a % unit^k + unit^k * b) i = slot b (i-k) := by
  have pos : 0 < unit^k := Nat.pow_pos (by decide)
  have scale : unit^i = unit^k * unit^(i-k) := by rw [← Nat.pow_add,Nat.add_sub_of_le h]
  rw [slot,slot,scale,← Nat.div_div_eq_div_mul,Nat.add_mul_div_left _ _ pos,
    Nat.div_eq_of_lt (Nat.mod_lt _ pos),Nat.zero_add]

theorem slot_patch (a lo n x i : Nat) (h : x < unit^n) :
    slot (patch a lo n x) i = if i < lo ∨ lo+n ≤ i then slot a i else slot x (i-lo) := by
  unfold patch
  by_cases left : i < lo
  · rw [low _ _ _ _ left]
    simp only [left,true_or,↓reduceIte]
  have fit : x + unit^n * (a / unit^(lo+n)) = x % unit^n + unit^n * (a / unit^(lo+n)) := by
    rw [Nat.mod_eq_of_lt h]
  rw [high _ _ _ _ (by omega),fit]
  by_cases right : lo+n ≤ i
  · simp only [right,or_true,↓reduceIte]
    rw [high _ _ _ _ (by omega),slot,slot,Nat.div_div_eq_div_mul,
      ← Nat.pow_add,show lo+n+(i-lo-n) = i by omega]
  · simp only [left,right,or_self,↓reduceIte]
    exact low _ _ _ _ (by omega)

theorem slot_set (a i x j : Nat) (h : x < unit) :
    slot (patch a i 1 x) j = if i = j then x else slot a j := by
  rw [slot_patch _ _ _ _ _ (by rw [Nat.pow_one];exact h)]
  by_cases hi : i = j
  · subst j
    simp only [Nat.lt_irrefl,show ¬ i+1 ≤ i by omega,or_self,↓reduceIte,Nat.sub_self,
      slot,Nat.pow_zero,Nat.div_one,Nat.mod_eq_of_lt h]
  · simp only [show j < i ∨ i+1 ≤ j by omega,hi,↓reduceIte]

theorem marked (p n i : Nat) :
    (mask p n).testBit i = decide (p ≤ i ∧ i < p+n) := by
  rw [mask,← Nat.shiftLeft_eq,Nat.testBit_shiftLeft,Nat.testBit_two_pow_sub_one]
  apply Bool.eq_iff_iff.mpr
  simp only [Bool.and_eq_true,decide_eq_true_eq]
  omega

theorem mark (a p n i : Nat) :
    (a ||| mask p n).testBit i = (a.testBit i || decide (p ≤ i ∧ i < p+n)) := by
  rw [Nat.testBit_or,marked]

theorem covered (a p n : Nat) (h : field a p n = 2^n-1) (i : Nat) (hi : i < n) :
    a.testBit (p+i) = true := by
  have e := congrArg (fun t => t.testBit i) h
  simp only [field,Nat.testBit_mod_two_pow,Nat.testBit_div_two_pow,Nat.testBit_two_pow_sub_one,
    hi,decide_true,Bool.true_and] at e
  rw [Nat.add_comm]
  exact e

#print axioms low
#print axioms high
#print axioms slot_patch
#print axioms slot_set
#print axioms marked
#print axioms mark
#print axioms covered
end Fastpq.Security.DeployDalekAbstract
