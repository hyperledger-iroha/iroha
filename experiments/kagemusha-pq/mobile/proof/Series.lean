import Std

/-!
Exact series and Lagrange difference quotients over an arbitrary field.
Only the coefficients at indices below the supplied length are read.
-/
namespace Coverage
open Lean.Grind
attribute [local instance] Semiring.natCast
variable {F : Type u} [Field F]
abbrev Coeff (F : Type u) := Nat → F

/-- Evaluation in ascending coefficient order. -/
def eval : Nat → Coeff F → F → F
  | 0, _, _ => 0
  | n+1, p, x => eval n p x + p n * x^n

theorem eval_congr (n : Nat) (p q : Coeff F) (x : F)
    (e : ∀ k, k < n → p k = q k) : eval n p x = eval n q x := by
  induction n with
  | zero => rfl
  | succ n ih =>
    rw [eval, eval, ih (fun k hk => e k (by omega)), e n (by omega)]

theorem eval_scale (n : Nat) (c : F) (p : Coeff F) (x : F) :
    eval n (fun i => c * p i) x = c * eval n p x := by
  induction n with
  | zero => simp only [eval]; grind
  | succ n ih => simp only [eval, ih]; grind

def difference (c : F) (p q : Coeff F) : Coeff F := fun i => c * (p i - q i)

theorem eval_difference (n : Nat) (c : F) (p q : Coeff F) (x : F) :
    eval n (difference c p q) x = c * (eval n p x - eval n q x) := by
  induction n with
  | zero => simp only [eval]; grind
  | succ n ih => simp only [eval, ih]; unfold difference; grind

def powers (n : Nat) (a : F) : Coeff F := fun i => a^(n-1-i)
def series (n : Nat) (a x : F) := eval n (powers n a) x

theorem series_succ (n : Nat) (a x : F) :
    series (n+1) a x = a * series n a x + x^n := by
  have e : eval n (powers (n+1) a) x = eval n (fun i => a * powers n a i) x := by
    apply eval_congr
    intro i hi
    unfold powers
    rw [show n+1-1-i = n-1-i+1 by omega, Semiring.pow_succ]
    grind
  have last : powers (n+1) a n = 1 := by
    unfold powers
    rw [show n+1-1-n = 0 by omega, Semiring.pow_zero]
  unfold series
  rw [eval, e, eval_scale, last]
  grind

theorem telescoping (n : Nat) (a x : F) :
    (x-a) * series n a x = x^n - a^n := by
  induction n with
  | zero =>
    simp only [series, eval, Semiring.pow_zero]
    grind
  | succ n ih =>
    rw [series_succ, Semiring.pow_succ x, Semiring.pow_succ a]
    grind

theorem off_diagonal (n : Nat) (a x : F) (distinct : x ≠ a) :
    series n a x = (x^n - a^n)/(x-a) := by
  rw [← telescoping]
  grind

theorem diagonal (n : Nat) (x : F) :
    series n x x = Nat.cast n * x^(n-1) := by
  induction n with
  | zero =>
    simp only [series, eval, Semiring.natCast_zero]
    grind
  | succ n ih =>
    rw [series_succ, ih, Semiring.natCast_succ, show n+1-1 = n by omega]
    cases n with
    | zero => simp only [Semiring.natCast_zero, Semiring.pow_zero]; grind
    | succ n =>
      rw [show n+1-1 = n by omega, Semiring.pow_succ x]
      grind

theorem series_symmetric (n : Nat) (x z : F) : series n x z = series n z x := by
  by_cases e : z = x
  · rw [e]
  · have a := telescoping n x z
    have b := telescoping n z x
    grind

def scale (n : Nat) (h : F) := h / Nat.cast n
def lagrange (n : Nat) (h x : F) := scale n h * series n h x

theorem cardinal_at_node (n : Nat) (h : F) (positive : 0 < n)
    (nonzero : (Nat.cast n : F) ≠ 0) (root : h^n = 1) :
    lagrange n h h = 1 := by
  have exponent : h^(n-1)*h = 1 := by
    rw [← Semiring.pow_succ, show n-1+1 = n by omega, root]
  have cancel : h / Nat.cast n * Nat.cast n = h := by grind
  rw [lagrange, diagonal, scale]
  grind

theorem cardinal_elsewhere (n : Nat) (h x : F) (hh : h^n = 1) (hx : x^n = 1)
    (distinct : x ≠ h) : lagrange n h x = 0 := by
  rw [lagrange, off_diagonal _ _ _ distinct, hh, hx]
  grind

/-- A polynomial identity before division. It holds at x=z as well. -/
theorem divided_identity (n : Nat) (h z x : F) :
    (x-z) * (series n z x - series n h x) =
      (z-h) * (series n h x - series n h z) := by
  have a := telescoping n z x
  have b := telescoping n h x
  have c := telescoping n h z
  grind

/-- Coefficients with one high zero, retained for exact radix folding. -/
def divided (n : Nat) (h z : F) : Coeff F :=
  difference (scale n h / (z-h)) (powers n z) (powers n h)

theorem divided_eval (n : Nat) (h z x : F) :
    eval n (divided n h z) x =
      scale n h / (z-h) * (series n z x - series n h x) := by
  unfold divided series
  rw [eval_difference]

theorem high_zero (n : Nat) (h z : F) : divided (n+1) h z n = 0 := by
  unfold divided difference powers
  rw [show n+1-1-n = 0 by omega, Semiring.pow_zero, Semiring.pow_zero]
  grind

theorem quotient_identity (n : Nat) (h z x : F) (distinct : z ≠ h) :
    (x-z) * eval n (divided n h z) x = lagrange n h x - lagrange n h z := by
  rw [divided_eval, lagrange, lagrange]
  have cancel : scale n h / (z-h) * (z-h) = scale n h := by grind
  have d := divided_identity n h z x
  calc
    _ = scale n h / (z-h) * ((x-z)*(series n z x - series n h x)) := by grind
    _ = _ := by rw [d]; grind

theorem quotient_off_node (n : Nat) (h z x : F) (distinct : z ≠ h) (hx : x ≠ z) :
    eval n (divided n h z) x = (lagrange n h x - lagrange n h z) / (x-z) := by
  rw [← quotient_identity _ _ _ _ distinct]
  grind

/-- The same coefficient quotient at its removable singularity. -/
theorem quotient_on_node (n : Nat) (h z : F) :
    eval n (divided n h z) z =
      scale n h / (z-h) * (Nat.cast n * z^(n-1) - series n h z) := by
  rw [divided_eval, diagonal]

end Coverage
