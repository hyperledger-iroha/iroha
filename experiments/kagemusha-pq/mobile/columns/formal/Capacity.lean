import Std

/-!
Exact counts for one explicit column protocol. This concerns a lossless
encoding of all accepted pairs for a fixed statement, with the stated
lower bound on the successful draws. No computational assumption is used.
-/
namespace ColumnCapacity

def wordsBelow : Nat → Nat
  | 0 => 0
  | n+1 => wordsBelow n + 256^n

theorem strings (n : Nat) : 255 * wordsBelow n + 1 = 256^n := by
  induction n with
  | zero => rfl
  | succ n ih =>
    rw [wordsBelow, Nat.mul_add, Nat.pow_succ]
    omega

theorem binomial (n w j : Nat) (h : j ≤ w) :
    w^(n+1) ≤ w * (w-j)^n + n*j*w^n := by
  induction n with
  | zero => simp
  | succ n ih =>
    have mono : (w-j)^n ≤ w^n := Nat.pow_le_pow_left (Nat.sub_le w j) n
    have mul := Nat.mul_le_mul_left (w*j) mono
    have hx := Nat.mul_le_mul_left w ih
    have hs : w = (w-j)+j := by omega
    calc
      w^(n+1+1) = w*w^(n+1) := by rw [Nat.pow_succ']
      _ ≤ w*(w*(w-j)^n+n*j*w^n) := hx
      _ = w*(w-j)^(n+1) + n*j*w^(n+1) + w*j*(w-j)^n := by
        rw [Nat.mul_add, Nat.pow_succ (w-j), Nat.pow_succ w]
        conv => lhs; lhs; rhs; lhs; rw [hs]
        simp only [Nat.add_mul,Nat.mul_add]
        ac_rfl
      _ ≤ w*(w-j)^(n+1) + n*j*w^(n+1) + w*j*w^n := Nat.add_le_add_left mul _
      _ = w*(w-j)^(n+1) + (n+1)*j*w^(n+1) := by
        rw [Nat.add_mul n 1 j, Nat.one_mul, Nat.add_mul, Nat.pow_succ w]
        ac_rfl

theorem inner (n w j : Nat) (pos : 0<w) (h : j ≤ w) (small : 2*(n*j) ≤ w) :
    w^n ≤ 2*(w-j)^n := by
  have hb := binomial n w j h
  have h2 := Nat.mul_le_mul_right (w^n) small
  rw [Nat.pow_succ'] at hb
  rw [Nat.mul_assoc 2] at h2
  apply Nat.le_of_mul_le_mul_left _ pos
  rw [Nat.mul_left_comm w 2]
  omega

theorem count (n w j k dropped pairs : Nat) (pos : 0<w) (h : j ≤ w)
    (small : 2*(n*j) ≤ w) (width : w^n = 256^k)
    (failed : 4*dropped ≤ w^n)
    (retained : (w-j)^n ≤ pairs + dropped) :
    wordsBelow k < pairs := by
  have a := inner n w j pos h small
  have b := strings k
  omega

theorem parameters :
    2 * (149504 * 66585600 : Nat) ≤ 2^48 ∧ 149504 * 6 = 897024 ∧
    897024 > 610 ∧ (256 : Nat)^6 = 2^48 := by decide

#print axioms strings
#print axioms binomial
#print axioms inner
#print axioms count
#print axioms parameters
end ColumnCapacity
