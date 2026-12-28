import FoldCost

/-!
After the four rank rounds only 552 bytes remain. This layout-specific
test grants a response of a−1 extension words for every arity-a fold,
even if the weights are not proportional. Recover one terminal word
for free. All commitment handling, masking and framing have zero cost.
-/
namespace RankWidth
open FoldCost

def words (s : List Nat) (m : Nat) := units s + (m-1)

/-- Mixed arities, terminal width m and ragged padding. -/
theorem optimistic (n : Nat) (s : List Nat) (m : Nat)
    (fit : n ≤ capacity s * m) : n ≤ 2 ^ words s m := by
  rw [words,Nat.pow_add]
  exact Nat.le_trans fit (Nat.mul_le_mul (mixed s) (perArity m))

theorem stage (s : List Nat) (m : Nat) (fit : slots/2 ≤ capacity s * m) :
    35 ≤ words s m := by
  apply Classical.byContradiction
  intro h
  have b : words s m ≤ 34 := by omega
  have d : slots/2 ≤ 2^34 :=
    Nat.le_trans (optimistic _ _ _ fit) (Nat.pow_le_pow_right (by decide) b)
  exact (by decide : ¬ slots/2 ≤ 2^34) d

theorem unpacked (s : List Nat) (m : Nat) (fit : slots ≤ capacity s * m) :
    36 ≤ words s m := by
  apply Classical.byContradiction
  intro h
  have b : words s m ≤ 35 := by omega
  have d : slots ≤ 2^35 :=
    Nat.le_trans (optimistic _ _ _ fit) (Nat.pow_le_pow_right (by decide) b)
  exact (by decide : ¬ slots ≤ 2^35) d

theorem matrix (s : List Nat) (m : Nat) (fit : 2^28*256 ≤ capacity s * m) :
    576 ≤ 16 * words s m := by
  have h := unpacked s m (Nat.le_trans (by decide : slots ≤ 2^28*256) fit)
  omega

/-- An unrestricted block of 35 extension words has more values
than the number of byte strings of length at most 559, even allowing
different byte lengths and no explicit length header. -/
def order : Nat := (0xffffffff00000001)^2

def sizes : Nat → Nat
  | 0 => 0
  | k+1 => 256^k + sizes k

theorem geometric (k : Nat) : 255*sizes k + 1 = 256^k := by
  induction k with
  | zero => decide
  | succ k ih =>
    rw [sizes,Nat.mul_add,Nat.pow_succ]
    omega

theorem fullAlphabet : sizes 560 < order^35 := by
  have bound : 256^560 < 255*order^35 := by decide +kernel
  have := geometric 560
  omega

theorem budget :
    4*2*16 = 128 ∧ 680-128 = 552 ∧ 16*35 = 560 ∧ 16*36 = 576 ∧
    552 < 560 ∧ 552 < 576 ∧ 2^28*256 = 2^36 := by decide

#print axioms optimistic
#print axioms stage
#print axioms unpacked
#print axioms matrix
#print axioms geometric
#print axioms fullAlphabet
#print axioms budget
end RankWidth
