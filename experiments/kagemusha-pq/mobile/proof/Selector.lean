import Basis

/-!
The selector basis is independently transformed to formal square-free
monomials. This is a statement about coefficient arrays over any field.
-/
namespace Joint
open Lean.Grind Terminal
variable {F : Type u} [Field F]

/-- The low-bit branch extracts the constant part or first difference. -/
def convert : Nat → (Nat → F) → Nat → F
  | 0, f, _ => f 0
  | n+1, f, k =>
    if k % 2 = 0 then convert n (fun j => f (2*j)) (k/2)
    else convert n (fun j => f (2*j+1) - f (2*j)) (k/2)

theorem convert_even (n : Nat) (f : Nat → F) (k : Nat) :
    convert (n+1) f (2*k) = convert n (fun j => f (2*j)) k := by
  rw [convert, if_pos (by omega), show 2*k/2 = k by omega]

theorem convert_odd (n : Nat) (f : Nat → F) (k : Nat) :
    convert (n+1) f (2*k+1) = convert n (fun j => f (2*j+1) - f (2*j)) k := by
  rw [convert, if_neg (by omega), show (2*k+1)/2 = k by omega]

theorem convert_zero (n : Nat) (f : Nat → F) :
    (∀ k, k < 2^n → convert n f k = 0) ↔ (∀ j, j < 2^n → f j = 0) := by
  induction n generalizing f with
  | zero =>
    simp only [convert, Nat.pow_zero, Nat.lt_one_iff, forall_eq]
  | succ n ih =>
    rw [Nat.pow_succ]
    constructor
    · intro h
      have he := (ih (fun j => f (2*j))).mp
        (fun i hi => by simpa only [convert_even] using h (2*i) (by omega))
      have hd := (ih (fun j => f (2*j+1)-f (2*j))).mp
        (fun i hi => by simpa only [convert_odd] using h (2*i+1) (by omega))
      intro j hj
      have lim : j/2 < 2^n := by omega
      have e := he (j/2) lim
      have d := hd (j/2) lim
      by_cases hbit : j%2 = 0
      · rwa [show 2*(j/2) = j by omega] at e
      · rw [show 2*(j/2)+1 = j by omega] at d
        grind
    · intro h k hk
      rw [convert]
      split
      · apply (ih _).mpr _ _ (by omega)
        intro j hj
        exact h _ (by omega)
      · apply (ih _).mpr _ _ (by omega)
        intro j hj
        rw [h (2*j+1) (by omega), h (2*j) (by omega)]
        grind

/-- The exponent mask has one bit per selector coordinate. -/
def monomial : List F → Nat → F
  | [], _ => 1
  | x::xs, i => (if i%2 = 0 then 1 else x) * monomial xs (i/2)

/-- Evaluation of the degree-at-most-one polynomial in each selector. -/
def ordinary (rs : List F) (f : Nat → F) :=
  total (2^rs.length) (fun i => monomial rs i * f i)

def blend (rs : List F) (f : Nat → F) :=
  total (2^rs.length) (fun j => eqWeight rs j * f j)

/-- Evaluation after the basis conversion agrees with the equality-weight sum. -/
theorem coefficients_eval (rs : List F) (f : Nat → F) :
    ordinary rs (convert rs.length f) = blend rs f := by
  induction rs generalizing f with
  | nil =>
    simp only [ordinary, blend, List.length_nil, Nat.pow_zero, total, convert, monomial, eqWeight]
  | cons r rs ih =>
    have hx : ordinary (r::rs) (convert (r::rs).length f) =
        ordinary rs (convert rs.length (fun j => f (2*j))) +
        r * ordinary rs (convert rs.length (fun j => f (2*j+1)-f (2*j))) := by
      simp only [ordinary, List.length_cons, Nat.pow_succ]
      rw [total_pairs, ← total_mul, ← total_add]
      apply total_congr
      intro i _
      simp only [convert_even, convert_odd, monomial,
          if_pos (show (2*i)%2 = 0 by omega), if_neg (show (2*i+1)%2 ≠ 0 by omega),
          show 2*i/2 = i by omega, show (2*i+1)/2 = i by omega]
      grind
    rw [hx, ih, ih]
    simp only [blend, List.length_cons, Nat.pow_succ]
    rw [← total_mul, ← total_add, total_pairs]
    apply total_congr
    intro i _
    simp only [eqWeight,
        if_pos (show (2*i)%2 = 0 by omega), if_neg (show (2*i+1)%2 ≠ 0 by omega),
        show 2*i/2 = i by omega, show (2*i+1)/2 = i by omega]
    grind

theorem total_shift (n : Nat) (f : Nat → F) :
    total (n+1) f = f 0 + total n (fun i => f (i+1)) := by
  induction n with
  | zero => simp only [total]; grind
  | succ n ih =>
    rw [total, ih, total]
    grind

theorem expanded_eq (rs : List F) (w y : Nat → F) (base n : Nat) :
    expanded rs base ((List.range' base n).map fun j => (w j,y j)) =
      total n (fun i => eqWeight rs (base+i) * y (base+i)) := by
  induction n generalizing base with
  | zero => rfl
  | succ n ih =>
    rw [List.range'_succ, List.map_cons, expanded, ih, total_shift, Nat.add_zero]
    congr 1
    apply total_congr
    intro i _
    rw [show base+1+i = base+(i+1) by omega]

/-- Connect the public adjacent-pair fold to the formal selector. -/
theorem fold_blend (rs : List F) (w y : Nat → F) :
    ∃ last, rs.foldl next ((List.range (2^rs.length)).map (fun j => (w j,y j))) =
      [(last, blend rs y)] := by
  obtain ⟨last, h⟩ := multilinear_decision
    ((List.range (2^rs.length)).map fun j => (w j,y j)) rs (by simp)
  rw [List.range_eq_range', expanded_eq] at h
  refine ⟨last, ?_⟩
  simpa only [List.range_eq_range', blend, Nat.zero_add] using h

end Joint
