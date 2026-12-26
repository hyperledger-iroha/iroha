import Radix

/-!
Formal coefficients are functions on the naturals with an explicit upper
bound. All identities in this file concern a single coefficient column.
-/
namespace Interleave
open Lean.Grind Coverage
variable {F : Type u} [Field F]

/-- Degree strictly below n. This convention also represents the zero polynomial. -/
def Bound (n : Nat) (p : Coeff F) : Prop := ∀ k, n ≤ k → p k = 0

def tail (p : Coeff F) (k : Nat) : Coeff F := fun i => p (k+i)

/-- Synthetic division, written as an evaluation of each remaining suffix. -/
def quotient (n : Nat) (p : Coeff F) (z : F) : Coeff F :=
  fun k => eval (n-(k+1)) (tail p (k+1)) z

theorem quotient_bound (n : Nat) (p : Coeff F) (z : F) :
    Bound (n-1) (quotient n p z) := by
  intro k hk
  rw [quotient, show n-(k+1) = 0 by omega]
  rfl

theorem head_eval (n : Nat) (p : Coeff F) (z : F) :
    eval (n+1) p z = p 0 + z * eval n (tail p 1) z := by
  rw [Nat.add_comm n 1, eval_split]
  have e : eval 1 p z = p 0 := by
    rw [eval, eval, Semiring.pow_zero]
    grind
  rw [e, Semiring.pow_succ, Semiring.pow_zero]
  unfold tail
  grind

theorem suffix_recurrence (n : Nat) (p : Coeff F) (z : F) (bp : Bound n p) (k : Nat) :
    eval (n-k) (tail p k) z = p k + z * quotient n p z k := by
  unfold quotient
  by_cases h : k < n
  · rw [show n-k = n-(k+1)+1 by omega, head_eval]
    have e : tail (tail p k) 1 = tail p (k+1) := by
      funext i
      unfold tail
      rw [Nat.add_assoc]
    rw [e, show tail p k 0 = p k by simp [tail]]
  · rw [show n-k = 0 by omega, show n-(k+1) = 0 by omega, bp k (by omega)]
    simp only [eval]
    grind

theorem first_coefficient (n : Nat) (p : Coeff F) (z : F) (bp : Bound n p) :
    eval n p z = p 0 + z * quotient n p z 0 := by
  have e : tail p 0 = p := by funext i; simp [tail]
  simpa only [Nat.sub_zero, e] using suffix_recurrence n p z bp 0

theorem next_coefficient (n : Nat) (p : Coeff F) (z : F) (bp : Bound n p) (k : Nat) :
    quotient n p z k = p (k+1) + z * quotient n p z (k+1) := by
  exact suffix_recurrence n p z bp (k+1)

/-- Coefficients of P(T)−y = (T−z)q(T), including all zero positions. -/
def ColumnEq (p : Coeff F) (y z : F) (q : Coeff F) : Prop :=
  p 0 - y = 0 - z*q 0 ∧ ∀ k, p (k+1) = q k - z*q (k+1)

theorem canonical (n : Nat) (p : Coeff F) (z : F) (bp : Bound n p) :
    ColumnEq p (eval n p z) z (quotient n p z) := by
  constructor
  · have h := first_coefficient n p z bp
    grind
  · intro k
    have h := next_coefficient n p z bp k
    grind

/-- Descend from a common zero bound. No division by z is necessary. -/
theorem unique_suffix (n : Nat) (p q : Coeff F) (z y : F)
    (bp : Bound n p) (bq : Bound (n-1) q) (e : ColumnEq p y z q) :
    q = quotient n p z := by
  have h (m k : Nat) (hk : n-1 ≤ k+m) : q k = quotient n p z k := by
    induction m generalizing k with
    | zero =>
      rw [bq k (by omega), quotient_bound n p z k (by omega)]
    | succ m ih =>
      have step := ih (k+1) (by omega)
      have hq := e.2 k
      have hp := next_coefficient n p z bp k
      grind
  funext k
  exact h n k (by omega)

theorem column_iff (n : Nat) (p q : Coeff F) (z y : F)
    (bp : Bound n p) (bq : Bound (n-1) q) :
    ColumnEq p y z q ↔ y = eval n p z ∧ q = quotient n p z := by
  constructor
  · intro e
    have uq := unique_suffix n p q z y bp bq e
    refine ⟨?_,uq⟩
    rw [first_coefficient n p z bp, ← uq]
    have low := e.1
    grind
  · rintro ⟨hy,hq⟩
    rw [hy,hq]
    exact canonical n p z bp

theorem eval_sub_scale (n : Nat) (p q : Coeff F) (z x : F) :
    eval n (fun i => p i - z*q i) x = eval n p x - z*eval n q x := by
  induction n with
  | zero => simp only [eval]; grind
  | succ n ih => simp only [eval, ih]; grind

theorem column_eval (n : Nat) (p q : Coeff F) (y z x : F)
    (bp : Bound n p) (bq : Bound (n-1) q) (e : ColumnEq p y z q) :
    eval n p x - y = (x-z) * eval (n-1) q x := by
  have low := e.1
  cases n with
  | zero =>
    have a := bp 0 (by decide)
    have b := bq 0 (by decide)
    simp only [eval]
    grind
  | succ n =>
    rw [show n+1-1=n by omega] at bq ⊢
    have h : tail p 1 = fun i => q i - z*tail q 1 i := by
      funext i
      unfold tail
      rw [Nat.add_comm 1 i, e.2]
    have padded : eval (n+1) q x = eval n q x := by
      rw [eval, bq n (by omega)]
      grind
    rw [head_eval] at padded
    rw [head_eval, h, eval_sub_scale]
    grind

theorem quotient_eval (n : Nat) (p : Coeff F) (x z : F) (bp : Bound n p) :
    eval n p x - eval n p z = (x-z) * eval (n-1) (quotient n p z) x := by
  exact column_eval n _ _ _ _ _ bp (quotient_bound _ _ _) (canonical _ _ _ bp)

theorem slope_eval (n : Nat) (p : Coeff F) (x z : F) (bp : Bound n p) (ne : x ≠ z) :
    (eval n p x - eval n p z)/(x-z) = eval (n-1) (quotient n p z) x := by
  rw [quotient_eval n p x z bp]
  grind

end Interleave
