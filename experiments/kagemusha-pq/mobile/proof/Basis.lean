import Terminal

/-!
A finite-coefficient polynomial model using only the Lean standard library.
All recursive splits consume the least significant bit first.
-/
namespace Joint
open Lean.Grind Terminal Terminal.Columns
variable {F : Type u} [Field F]

/-- Sum indexed by precisely the first n natural numbers. -/
def total : Nat → (Nat → F) → F
  | 0, _ => 0
  | n+1, f => total n f + f n

theorem total_congr {n : Nat} {f h : Nat → F}
    (e : ∀ i, i < n → f i = h i) : total n f = total n h := by
  induction n with
  | zero => rfl
  | succ n ih =>
    rw [total, total, ih (fun i hi => e i (by omega)), e n (by omega)]

theorem total_linear (n : Nat) (f h : Nat → F) (a b : F) :
    total n (fun i => a*f i + b*h i) = a*total n f + b*total n h := by
  induction n with
  | zero => simp only [total]; grind
  | succ n ih => simp only [total, ih]; grind

theorem total_add (n : Nat) (f h : Nat → F) :
    total n (fun i => f i + h i) = total n f + total n h := by
  induction n with
  | zero => simp only [total]; grind
  | succ n ih => simp only [total, ih]; grind

theorem total_mul (n : Nat) (a : F) (f : Nat → F) :
    total n (fun i => a*f i) = a*total n f := by
  induction n with
  | zero => simp only [total]; grind
  | succ n ih => simp only [total, ih]; grind

theorem total_sub (n : Nat) (f h : Nat → F) :
    total n (fun i => f i - h i) = total n f - total n h := by
  induction n with
  | zero => simp only [total]; grind
  | succ n ih => simp only [total, ih]; grind

theorem total_pairs (n : Nat) (f : Nat → F) :
    total (n*2) f = total n (fun i => f (2*i) + f (2*i+1)) := by
  induction n with
  | zero => rfl
  | succ n ih =>
    rw [show (n+1)*2 = n*2+1+1 by omega, total, total, ih, total]
    rw [Nat.mul_comm n 2]
    grind

theorem total_exchange (m n : Nat) (f : Nat → Nat → F) :
    total m (fun i => total n (f i)) =
      total n (fun j => total m (fun i => f i j)) := by
  induction m with
  | zero =>
    simp only [total]
    induction n with
    | zero => rfl
    | succ n ih => rw [total, ← ih]; grind
  | succ m ih =>
    simp only [total, ih, total_add]

/-- Coefficient number k of a binary tree of depth n, for k below 2^n. -/
def coeff : {n : Nat} → Columns F n → Nat → F
  | _, .leaf a, _ => a
  | _, .node l r, i =>
    if i % 2 = 0 then coeff l (i/2) else coeff r (i/2)

omit [Field F] in
theorem coeff_even {n : Nat} (l r : Columns F n) (i : Nat) :
    coeff (.node l r) (2*i) = coeff l i := by
  rw [coeff, if_pos (by omega), show 2*i/2 = i by omega]

omit [Field F] in
theorem coeff_odd {n : Nat} (l r : Columns F n) (i : Nat) :
    coeff (.node l r) (2*i+1) = coeff r i := by
  rw [coeff, if_neg (by omega), show (2*i+1)/2 = i by omega]

theorem double_pow (x : F) (i : Nat) : x^(2*i) = (x*x)^i := by
  induction i with
  | zero => simp only [Nat.mul_zero, Semiring.pow_zero]
  | succ i ih =>
    rw [show 2*(i+1) = 2*i+1+1 by omega, Semiring.pow_succ, Semiring.pow_succ x, ih,
        Semiring.pow_succ]
    grind

theorem eval_coeff {n : Nat} (p : Columns F n) (x : F) :
    eval x p = total (2^n) (fun i => x^i * coeff p i) := by
  induction p generalizing x with
  | leaf a =>
    simp only [eval, total, coeff, Semiring.pow_zero]
    grind
  | @node k l r ihl ihr =>
    rw [eval, ihl, ihr, Nat.pow_succ, total_pairs]
    rw [← total_mul, ← total_add]
    apply total_congr
    intro i _
    rw [coeff_even, coeff_odd, Semiring.pow_succ x (2*i), double_pow]
    grind

theorem coeff_twist {n : Nat} (p : Columns F n) (c g : F) (i : Nat) (hi : i < 2^n) :
    coeff (twist c g p) i = c * g^i * coeff p i := by
  induction p generalizing c g i with
  | leaf a =>
    have : i = 0 := by simp at hi; omega
    rw [this, twist, coeff, coeff, Semiring.pow_zero]
    grind
  | @node k l r ihl ihr =>
    rw [Nat.pow_succ] at hi
    have h : i/2 < 2^k := by omega
    rw [twist, coeff, coeff]
    split
    · rw [ihl _ _ _ h, ← double_pow, show 2*(i/2) = i by omega]
    · rw [ihr _ _ _ h, ← double_pow]
      have hg : g^i = g^(2*(i/2))*g := by
        rw [← Semiring.pow_succ, show 2*(i/2)+1 = i by omega]
      rw [hg]
      grind

omit [Field F] in
theorem coeff_ext {n : Nat} (p q : Columns F n)
    (h : ∀ i, i < 2^n → coeff p i = coeff q i) : p = q := by
  induction p with
  | leaf a =>
    cases q with
    | leaf b =>
      have e : a = b := h 0 (by decide)
      rw [e]
  | @node k l r ihl ihr =>
    cases q with
    | node a b =>
      simp only [Nat.pow_succ] at h
      have el := ihl a (fun i hi => by simpa only [coeff_even] using h (2*i) (by omega))
      have er := ihr b (fun i hi => by simpa only [coeff_odd] using h (2*i+1) (by omega))
      rw [el, er]

end Joint
