import MoneyGuards

/-!
The affine graph, field selectors, 32+2 monetary split and 32+32
authorization split. The list is in least-significant-first order.
-/
namespace MoneyBits
open Monetary Lean.Grind
variable {K : Type} [Field K]

def zeroTest (x b inv : K) : Prop :=
  x*b = 0 ∧ x*inv = 1-b ∧ b*inv = 0

theorem exactTest (x b inv : K) : zeroTest x b inv ↔
    (x = 0 ∧ b = 1 ∧ inv = 0) ∨ (x ≠ 0 ∧ b = 0 ∧ inv = x⁻¹) := by
  unfold zeroTest
  by_cases hx : x = 0
  · grind
  · have := Field.mul_inv_cancel hx
    grind

theorem exactBit (b : K) : b*b = b ↔ b = 0 ∨ b = 1 := by
  grind

theorem switch [DecidableEq K] (x y t : K) (h : t*t = t) :
    (x + t*(y-x),y - t*(y-x)) = if t = 0 then (x,y) else (y,x) := by
  classical
  rcases (exactBit t).mp h with h0|h1 <;> grind

def pack : List Bool → Nat
  | [] => 0
  | b::bs => 2 * pack bs + b.toNat

theorem bound (bits : List Bool) : pack bits < 2^bits.length := by
  induction bits with
  | nil => simp [pack]
  | cons b bs ih =>
    rw [pack,List.length_cons,Nat.pow_succ]
    cases b <;> simp only [Bool.toNat_true,Bool.toNat_false] <;> omega

theorem concat (a b : List Bool) : pack (a++b) = pack a + 2^a.length * pack b := by
  induction a with
  | nil => simp [pack]
  | cons c cs ih =>
    rw [List.cons_append,pack,pack,ih,List.length_cons,Nat.pow_succ',Nat.mul_assoc]
    omega

theorem fixedLength {x y : List Bool} (len : x.length = y.length) (eq : pack x = pack y) : x = y := by
  induction x generalizing y with
  | nil => simpa using len.symm
  | cons a s ih =>
    cases y with
    | nil => simp at len
    | cons b t =>
      rw [pack,pack] at eq
      simp only [List.length_cons,Nat.succ.injEq] at len
      cases a <;> cases b <;> simp only [Bool.toNat_true,Bool.toNat_false] at eq
      all_goals first | omega | exact congrArg _ (ih len (by omega))

theorem split34 (low high : List Bool) (l : low.length = 32) (h : high.length = 2) :
    let total := pack (low++high) % P
    total < 2^34 ∧ total % R = pack low ∧ total / R = pack high := by
  have lb := bound low
  have hb := bound high
  rw [l] at lb
  rw [h] at hb
  have small : pack (low++high) < P := by
    have q := bound (low++high)
    rw [List.length_append,l,h] at q
    exact Nat.lt_trans q (by decide)
  dsimp
  rw [Nat.mod_eq_of_lt small,concat,l]
  unfold R
  omega

theorem canonical64 (low high : List Bool) (l : low.length = 32) (h : high.length = 32) :
    (pack high = R-1 → pack low = 0) ↔ pack (low++high) < P := by
  have lb := bound low
  have hb := bound high
  rw [l] at lb
  rw [h] at hb
  rw [concat,l]
  exact canonical _ _ lb hb

theorem binding (x y r s : List Bool) (a : x.length = 32) (b : y.length = 32)
    (c : r.length = 32) (d : s.length = 32)
    (lg : pack y = R-1 → pack x = 0) (rg : pack s = R-1 → pack r = 0)
    (eq : pack (x++y) % P = pack (r++s) % P) : x++y = r++s := by
  rw [Nat.mod_eq_of_lt ((canonical64 _ _ a b).mp lg),
      Nat.mod_eq_of_lt ((canonical64 _ _ c d).mp rg)] at eq
  exact fixedLength (by simp [a,b,c,d]) eq

#print axioms exactTest
#print axioms exactBit
#print axioms switch
#print axioms bound
#print axioms concat
#print axioms fixedLength
#print axioms split34
#print axioms canonical64
#print axioms binding
end MoneyBits
