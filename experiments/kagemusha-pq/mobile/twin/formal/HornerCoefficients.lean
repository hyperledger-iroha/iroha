import QuadraticPair

/-!
Formal coefficient identity for the descending remainder loop. The output
quotient is zero-padded at the high end to preserve the input length.
-/
namespace Twin
open Lean.Grind
variable {E : Type} [Field E]

def entry : List E → Nat → E
  | [], _ => 0
  | a :: _, 0 => a
  | _ :: xs, k+1 => entry xs k

def quotient (u v : E) : List E → List E
  | [] => []
  | _ :: xs => (horner u v xs).2 :: quotient u v xs

theorem quotient_length (u v : E) (xs : List E) : (quotient u v xs).length = xs.length := by
  induction xs with
  | nil => rfl
  | cons a xs ih => rw [quotient,List.length_cons,List.length_cons,ih]

theorem quotient_eval (u v z : E) (xs : List E) :
    evaluate z (quotient u v xs) = quotientValue u v z xs := by
  induction xs with
  | nil => rfl
  | cons a xs ih =>
    change (horner u v xs).2 + z*evaluate z (quotient u v xs) = _
    rw [ih,quotientValue]

theorem quotient_bound (u v : E) (xs : List E) (k : Nat) (h : xs.length ≤ k+2) :
    entry (quotient u v xs) k = 0 := by
  induction xs generalizing k with
  | nil => rfl
  | cons a xs ih =>
    cases k with
    | zero =>
      cases xs with
      | nil => rfl
      | cons b ys =>
        cases ys with
        | nil =>
          simp only [quotient,entry,horner,List.foldr_cons,List.foldr_nil,step,scalar]
          grind
        | cons c zs => simp at h
    | succ k =>
      rw [quotient,entry]
      rw [List.length_cons] at h
      exact ih k (by omega)

theorem low_zero (u v : E) (xs : List E) :
    entry xs 0 = (horner u v xs).1 + u*v*entry (quotient u v xs) 0 := by
  cases xs with
  | nil => simp only [entry,quotient,horner,List.foldr_nil,scalar]; grind
  | cons a xs =>
    change a = (step u v a (horner u v xs)).1 + u*v*(horner u v xs).2
    simp only [step]
    grind

theorem low_one (u v : E) (xs : List E) :
    entry xs 1 = (horner u v xs).2 - (u+v)*entry (quotient u v xs) 0 +
      u*v*entry (quotient u v xs) 1 := by
  cases xs with
  | nil => simp only [entry,quotient,horner,List.foldr_nil,scalar]; grind
  | cons a xs =>
    change entry xs 0 = (step u v a (horner u v xs)).2 -
      (u+v)*(horner u v xs).2 + u*v*entry (quotient u v xs) 0
    rw [low_zero u v]
    simp only [step]
    grind

theorem high (u v : E) (xs : List E) (k : Nat) :
    entry xs (k+2) = entry (quotient u v xs) k -
      (u+v)*entry (quotient u v xs) (k+1) + u*v*entry (quotient u v xs) (k+2) := by
  induction xs generalizing k with
  | nil => simp only [entry,quotient]; grind
  | cons a xs ih =>
    cases k with
    | zero => exact low_one u v xs
    | succ k => exact ih k

/-- All coefficients of H = remainder + (T−u)(T−v) quotient. -/
theorem division (u v : E) (xs : List E) :
    let q := quotient u v xs
    let r := horner u v xs
    entry xs 0 = r.1 + u*v*entry q 0 ∧
    entry xs 1 = r.2 - (u+v)*entry q 0 + u*v*entry q 1 ∧
    ∀ k, entry xs (k+2) =
      entry q k - (u+v)*entry q (k+1) + u*v*entry q (k+2) :=
  ⟨low_zero u v xs,low_one u v xs,high u v xs⟩

end Twin
