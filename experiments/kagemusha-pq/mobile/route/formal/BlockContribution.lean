import BlockMask

/-!
Contribution of the aligned block to the high quotient of T X G.
No commitment oracle is used. The shift in X is s and only the first
18 coefficients in the aligned 32-word block are varied.
-/
namespace Gap.BlockMask
open Lean.Grind
variable {E : Type} [Field E]

private theorem high_row (w : Nat → E) (t p : E) (n i k : Nat) (h : k ≤ n) :
    ev (high (row (1+i,p) (reversePrefix w n k)) n) t =
      p * total (fun j => w j * t^(i-1-j)) (min k i) := by
  induction k with
  | zero => simp [high, row, reversePrefix, ev, total]; grind
  | succ k ih =>
    have ih' := ih (by omega)
    rw [reversePrefix]
    by_cases hl : k < i
    · have keep : n < 1+i+(n-1-k) := by omega
      have exp : 1+i+(n-1-k)-(n+1) = i-1-k := by omega
      rw [Nat.min_eq_left (by omega), total]
      rw [Nat.min_eq_left (by omega)] at ih'
      simp [high, row, keep, exp, ev] at ih' ⊢
      grind
    · have skip : ¬ n < 1+i+(n-1-k) := by omega
      rw [Nat.min_eq_right (by omega)]
      rw [Nat.min_eq_right (by omega)] at ih'
      simpa [high, row, skip] using ih'

def block (p : Block E) (s : Nat) (l : List (Fin 18)) : Polynomial E :=
  l.map fun j => (s+j.val, p j)

/-- Change of X(t). -/
theorem x_eval (p : Block E) (s : Nat) (t : E) (l : List (Fin 18)) :
    ev (block p s l) t = t^s * sum l (fun j => t^j.val * p j) := by
  induction l with
  | nil => simp [block, ev, sum]; grind
  | cons j l ih =>
    simp only [block, List.map_cons, ev, sum, Semiring.pow_add] at ih ⊢
    rw [ih]
    grind

omit [Field E] in
private theorem high_append (x y : Polynomial E) (n : Nat) :
    high (x ++ y) n = high x n ++ high y n := by
  simp [high]

private theorem high_eval (p : Block E) (w : Nat → E) (t : E)
    (s n : Nat) (hn : s+18 ≤ n) (l : List (Fin 18)) :
    ev (high (product (shift 1 (block p s l)) (weights w n)) n) t =
      sum l (fun j => hist w t (s+j.val) * p j) := by
  induction l with
  | nil => rfl
  | cons j l ih =>
    change ev (high (row (1+(s+j.val),p j) (reversePrefix w n n) ++
      product (shift 1 (block p s l)) (weights w n)) n) t = _
    rw [high_append, ev_append, ih, high_row _ _ _ _ _ _ (Nat.le_refl n),
      Nat.min_eq_right (by omega), sum]
    unfold hist
    grind

/-- Change of V(t) for the same polynomial shift and high cutoff
    as in Gap.Direct.body and Gap.Direct.right. -/
theorem v_eval (p : Block E) (w c : Nat → E) (t a : E) (s n : Nat)
    (hn : s+18 ≤ n) (hw : ∀ i, i < 18 → w (s+i) = a*c i) :
    ev (high (product (shift 1 (block p s all)) (weights w n)) n) t =
      hist w t s * sum all (fun j => t^j.val * p j) +
      a * sum all (fun j => hist c t j.val * p j) := by
  rw [high_eval _ _ _ _ _ hn, block_split w c a t s hw]

/-- The low coordinate bits are used first. -/
theorem split_chi (r : Nat → E) (k h i j : Nat) (hi : i < 2^h) (hj : j < 2^k) :
    chi r (k+h) (2^k*i + j) = chi (fun a => r (k+a)) h i * chi r k j := by
  induction h generalizing i with
  | zero =>
    rw [Nat.pow_zero] at hi
    rw [show i=0 by omega, Nat.mul_zero, Nat.zero_add, Nat.add_zero,
      chi]
    grind
  | succ h ih =>
    rw [Nat.add_succ, chi, chi]
    by_cases hl : i < 2^h
    · have lt : 2^k*i+j < 2^(k+h) := by
        rw [Nat.pow_add]
        have a := Nat.mul_le_mul_left (2^k) hl
        rw [Nat.mul_succ] at a
        omega
      simp only [extend, if_pos hl, if_pos lt, ih i hl]
      grind
    · have ge : 2^(k+h) ≤ 2^k*i := by
        rw [Nat.pow_add]
        exact Nat.mul_le_mul_left _ (by omega)
      have rem : 2^k*i+j-2^(k+h) = 2^k*(i-2^h)+j := by
        rw [Nat.mul_sub_left_distrib, ← Nat.pow_add]
        omega
      rw [Nat.pow_succ] at hi
      have hr : i-2^h < 2^h := by omega
      simp only [extend, if_neg hl, if_neg (show ¬ 2^k*i+j < 2^(k+h) by omega), rem,
        ih _ hr]
      grind

/-- At the deployed block address the upper index has only its low
bit clear. -/
theorem deployed (r : Nat → E) (j : Nat) (hj : j < 18) :
    chi r 20 (2^20-64+j) =
      chi (fun a => r (5+a)) 15 (2^15-2) * chi r 5 j := by
  exact split_chi r 5 15 (2^15-2) j (by decide) (by omega)

end Gap.BlockMask

#print axioms Gap.BlockMask.x_eval
#print axioms Gap.BlockMask.v_eval
#print axioms Gap.BlockMask.deployed
