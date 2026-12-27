import Selector

/-!
A joint commitment can be compared pointwise against separately evaluated
columns. The formal polynomial and its coefficients depend only on the two
tables. Quantifiers over points are separate from coefficient equality.
-/
namespace Joint
open Lean.Grind Terminal Terminal.Columns
variable {F : Type u} [Field F] {n : Nat}

abbrev Table (F : Type u) (n : Nat) := Nat → Columns F n

/-- Coefficient of z^k times the square-free monomial with bitmask i. -/
def formal (m : Nat) (p q : Table F n) (k i : Nat) :=
  convert m (fun j => coeff (p j) k - coeff (q j) k) i

/-- Formal coefficients are restricted to the declared rectangular bounds. -/
def Identical (m : Nat) (p q : Table F n) :=
  ∀ k, k < 2^n → ∀ i, i < 2^m → formal m p q k i = 0

theorem coefficient_identity (m : Nat) (p q : Table F n) :
    Identical m p q ↔ ∀ j, j < 2^m → p j = q j := by
  constructor
  · intro h j hj
    apply coeff_ext
    intro k hk
    have d := (convert_zero m (fun j => coeff (p j) k - coeff (q j) k)).mp (h k hk) j hj
    grind
  · intro h k _
    apply (convert_zero m (fun j => coeff (p j) k - coeff (q j) k)).mpr
    intro j hj
    rw [h j hj]
    grind

/-- The two finite sums are ordinary formal polynomial evaluation. -/
def discrepancy (p q : Table F n) (z : F) (rs : List F) :=
  total (2^n) (fun k => z^k * ordinary rs (formal rs.length p q k))

theorem discrepancy_eval (p q : Table F n) (z : F) (rs : List F) :
    discrepancy p q z rs = blend rs (fun j => eval z (p j) - eval z (q j)) := by
  let d := fun k j => coeff (p j) k - coeff (q j) k
  calc
    _ = total (2^n) (fun k => total (2^rs.length)
        (fun j => eqWeight rs j * (z^k * d k j))) := by
      apply total_congr
      intro k _
      unfold formal
      rw [coefficients_eval]
      unfold blend
      rw [← total_mul]
      apply total_congr
      intro j _
      unfold d
      grind
    _ = _ := by
      rw [total_exchange _ _ (fun k j => eqWeight rs j * (z^k * d k j))]
      apply total_congr
      intro j _
      dsimp only
      rw [total_mul, eval_coeff, eval_coeff, ← total_sub]
      congr 1
      apply total_congr
      intro k _
      unfold d
      grind

theorem blend_sub (rs : List F) (f h : Nat → F) :
    blend rs (fun i => f i - h i) = blend rs f - blend rs h := by
  unfold blend
  rw [← total_sub]
  apply total_congr
  intro i _
  grind

theorem blend_scale (rs : List F) (f : Nat → F) (s : F) :
    s * blend rs f = blend rs (fun i => s * f i) := by
  unfold blend
  rw [← total_mul]
  apply total_congr
  intro i _
  grind

theorem scale_ne (z : F) (valid : squarePow z n ≠ 1) : scale z n ≠ 0 := by
  have h := geometric z n
  grind

/-- A row point evaluated in low-bit-first order. -/
def rowPoint (z : F) : Nat → List F
  | 0 => []
  | t+1 => z/(1+z) :: rowPoint (z*z) t

theorem rowPoint_length (z : F) (t : Nat) : (rowPoint z t).length = t := by
  induction t generalizing z with
  | zero => rfl
  | succ t ih => rw [rowPoint, List.length_cons, ih]

theorem blend_step (x : F) (xs : List F) (a : Nat → F) :
    blend (x::xs) a = lerp (blend xs (fun i => a (2*i)))
      (blend xs (fun i => a (2*i+1))) x := by
  unfold blend lerp
  rw [List.length_cons, Nat.pow_succ, total_pairs, ← total_sub, ← total_mul, ← total_add]
  apply total_congr
  intro i _
  simp only [eqWeight, if_pos (show (2*i)%2 = 0 by omega),
    if_neg (show (2*i+1)%2 ≠ 0 by omega),
    show 2*i/2 = i by omega, show (2*i+1)/2 = i by omega]
  grind

theorem row_eval (p : Columns F n) (z : F) :
    blend (rowPoint z n) (coeff p) = multilinear z p := by
  induction p generalizing z with
  | leaf a =>
    simp only [blend, rowPoint, List.length_nil, Nat.pow_zero, total, eqWeight, coeff, multilinear]
    grind
  | node l r ihl ihr =>
    rw [rowPoint, blend_step, multilinear]
    simp only [coeff_even, coeff_odd, ihl, ihr]

/-- A single flat low-bit-first evaluation, at the row point followed
by the selector, can be evaluated per column first. -/
theorem split_axes (us rs : List F) (a : Nat → F) :
    blend (us ++ rs) a =
      blend rs (fun j => blend us (fun k => a (k + 2^us.length*j))) := by
  induction us generalizing a with
  | nil =>
    simp only [List.nil_append, List.length_nil, Nat.pow_zero]
    apply total_congr
    intro j _
    simp only [blend, List.length_nil, Nat.pow_zero, total, eqWeight, Nat.one_mul, Nat.zero_add]
    grind
  | cons x us ih =>
    rw [List.cons_append, blend_step, ih, ih]
    have commute (u v : Nat → F) :
        lerp (blend rs u) (blend rs v) x = blend rs (fun j => lerp (u j) (v j) x) := by
      unfold lerp blend
      rw [← total_sub, ← total_mul, ← total_add]
      apply total_congr
      intro i _
      grind
    rw [commute]
    apply total_congr
    intro j _
    dsimp only
    rw [blend_step, List.length_cons, Nat.pow_succ]
    have inter (k : Nat) : 2*(k + 2^us.length*j) = 2*k + (2^us.length*2)*j := by
      rw [Nat.mul_add, ← Nat.mul_assoc, Nat.mul_comm 2 (2^us.length)]
    simp only [inter, Nat.add_right_comm (2*_) _ 1]

/-- WHIR-side value at u(z) followed by r, with low row bits first. -/
def jointAnswer (p : Table F n) (z : F) (rs : List F) : F :=
  blend rs (fun j => blend (rowPoint z n) (coeff (p j)))

theorem flat_joint (p : Table F n) (z : F) (rs : List F) (flat : Nat → F)
    (layout : ∀ j, j < 2^rs.length → ∀ k, k < 2^n → flat (k + 2^n*j) = coeff (p j) k) :
    blend (rowPoint z n ++ rs) flat = jointAnswer p z rs := by
  rw [split_axes, rowPoint_length]
  apply total_congr
  intro j hj
  congr 1
  apply total_congr
  intro k hk
  rw [rowPoint_length] at hk
  dsimp only
  rw [layout j hj k hk]

theorem scaled_joint (p : Table F n) (z : F) (rs : List F) (valid : squarePow z n ≠ 1) :
    scale z n * jointAnswer p z rs = blend rs (fun j => eval z (p j)) := by
  unfold jointAnswer
  rw [blend_scale]
  apply total_congr
  intro j _
  dsimp only
  rw [row_eval, normalize _ z valid]

/-- The normalized answer is checked at one point. Only this evaluation is
asserted by agreement. No distribution of z or r is presumed. -/
theorem pointwise (p q : Table F n) (z : F) (rs : List F) (y : Nat → F) (answer : F)
    (valid : squarePow z n ≠ 1)
    (verified : answer = jointAnswer p z rs)
    (opened : ∀ j, j < 2^rs.length → y j = eval z (q j)) :
    scale z n * (answer - blend rs y / scale z n) = discrepancy p q z rs ∧
      (answer = blend rs y / scale z n ↔ discrepancy p q z rs = 0) := by
  have s := scale_ne z valid
  have h : blend rs y = blend rs (fun j => eval z (q j)) := by
    apply total_congr
    intro j hj
    rw [opened j hj]
  have e : discrepancy p q z rs = scale z n * answer - blend rs y := by
    rw [discrepancy_eval, blend_sub, verified, scaled_joint p z rs valid, h]
  have cancel : blend rs y / scale z n * scale z n = blend rs y := by grind
  constructor
  · grind
  · grind

end Joint
