import Series

/-!
A low-digit fold of a polynomial uses each consecutive group of w
coefficients. Its evaluation on a fixed next-layer point Y agrees with a
degree-below-w polynomial in beta which gives the original value at every
X with X^w = Y. This section has no domain, permutation or hash assumptions.
-/
namespace Coverage
open Lean.Grind
variable {F : Type u} [Field F]

theorem pow_product (x : F) (m n : Nat) : x^(m*n) = (x^m)^n := by
  induction n with
  | zero => rw [Nat.mul_zero, Semiring.pow_zero, Semiring.pow_zero]
  | succ n ih => rw [Nat.mul_succ, Semiring.pow_add, ih, Semiring.pow_succ]

theorem eval_zero (n : Nat) (x : F) : eval n (fun _ => 0) x = 0 := by
  induction n with
  | zero => rfl
  | succ n ih => rw [eval, ih]; grind

theorem eval_split (m n : Nat) (p : Coeff F) (x : F) :
    eval (m+n) p x = eval m p x + x^m * eval n (fun i => p (m+i)) x := by
  induction n with
  | zero => simp only [Nat.add_zero, eval]; grind
  | succ n ih =>
    rw [← Nat.add_assoc, eval, ih, Semiring.pow_add]
    conv => rhs; rhs; rhs; rw [eval]
    grind

/-- A low-digit fold at beta. -/
def fold (w : Nat) (beta : F) (p : Coeff F) : Coeff F :=
  fun j => eval w (fun i => p (w*j+i)) beta

theorem fold_difference (w : Nat) (beta c : F) (p q : Coeff F) :
    fold w beta (difference c p q) =
      difference c (fold w beta p) (fold w beta q) := by
  funext j
  exact eval_difference w c (fun i => p (w*j+i)) (fun i => q (w*j+i)) beta

theorem recombine (w m : Nat) (p : Coeff F) (x : F) :
    eval m (fold w x p) (x^w) = eval (w*m) p x := by
  induction m with
  | zero => rw [Nat.mul_zero]; rfl
  | succ m ih =>
    rw [eval, ih, Nat.mul_succ, eval_split, pow_product]
    unfold fold
    grind

theorem exchange (m n : Nat) (p : Nat → Nat → F) (x y : F) :
    eval m (fun j => eval n (p j) x) y =
      eval n (fun i => eval m (fun j => p j i) y) x := by
  induction m with
  | zero => simp only [eval, eval_zero]
  | succ m ih =>
    simp only [eval, ih]
    clear ih
    induction n with
    | zero => simp only [eval]; grind
    | succ n ih =>
      simp only [eval]
      grind

def restriction (w m : Nat) (p : Coeff F) (y : F) : Coeff F :=
  fun i => eval m (fun j => p (w*j+i)) y

theorem fold_restriction (w m : Nat) (p : Coeff F) (y beta : F) :
    eval m (fold w beta p) y = eval w (restriction w m p y) beta := by
  exact exchange m w (fun j i => p (w*j+i)) beta y

theorem restriction_on_coset (w m : Nat) (p : Coeff F) (y x : F) (hy : x^w = y) :
    eval w (restriction w m p y) x = eval (w*m) p x := by
  rw [← fold_restriction, ← hy, recombine]

theorem chunk_index (w m j i : Nat) (hj : j < m) (hi : i < w) :
    w*j+i < w*m ∧ w*m-1-(w*j+i) = w*(m-1-j) + (w-1-i) := by
  have upper := Nat.mul_le_mul_left w hj
  rw [Nat.mul_succ] at upper
  rw [Nat.mul_sub_left_distrib, Nat.mul_sub_left_distrib, Nat.mul_one]
  omega

theorem factor_cell (w m j i : Nat) (a : F) (hj : j < m) (hi : i < w) :
    powers (w*m) a (w*j+i) = powers m (a^w) j * powers w a i := by
  unfold powers
  rw [(chunk_index w m j i hj hi).2, Semiring.pow_add, pow_product]

theorem fold_coefficient (w m : Nat) (a beta : F) (j : Nat) (hj : j < m) :
    fold w beta (powers (w*m) a) j =
      series w a beta * powers m (a^w) j := by
  unfold fold series
  have swap : eval w (powers w a) beta * powers m (a^w) j =
      powers m (a^w) j * eval w (powers w a) beta := by grind
  rw [swap, ← eval_scale]
  apply eval_congr
  intro i hi
  exact factor_cell w m j i a hj hi

theorem fold_eval (w m : Nat) (a beta y : F) :
    eval m (fold w beta (powers (w*m) a)) y =
      series w a beta * series m (a^w) y := by
  unfold series
  rw [← eval_scale]
  apply eval_congr
  exact fold_coefficient w m a beta

theorem two_fold_coefficient (w m : Nat) (a beta gamma : F) (j : Nat) (hj : j < m) :
    fold w gamma (fold w beta (powers (w*(w*m)) a)) j =
      (series w a beta * series w (a^w) gamma) * powers m ((a^w)^w) j := by
  calc
    _ = eval w (fun i => series w a beta * powers (w*m) (a^w) (w*j+i)) gamma := by
      apply eval_congr
      intro i hi
      exact fold_coefficient w (w*m) a beta _ (chunk_index w m j i hj hi).1
    _ = _ := by
      rw [eval_scale]
      have h := fold_coefficient w m (a^w) gamma j hj
      unfold fold at h
      rw [h]
      grind

theorem two_fold_eval (w m : Nat) (a beta gamma y : F) :
    eval m (fold w gamma (fold w beta (powers (w*(w*m)) a))) y =
      (series w a beta * series w (a^w) gamma) * series m ((a^w)^w) y := by
  have e := eval_scale m (series w a beta * series w (a^w) gamma)
    (powers m ((a^w)^w)) y
  refine Eq.trans ?_ e
  apply eval_congr
  exact two_fold_coefficient w m a beta gamma

end Coverage
