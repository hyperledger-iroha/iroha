import Shifted

/-!
The compact quotient is stored in increasing order after omitting an initial
run of zeros. The two remainder equations and the descending coefficient
recurrence characterize formal division completely.
-/
namespace Gap.Auth
open Lean.Grind
variable {E : Type} [Field E]

theorem shift_same {p q : Polynomial E} (h : same p q) (s : Nat) :
    same (shift s p) (shift s q) := by
  intro j
  by_cases hj : j<s
  · rw [coeff_shift hj,coeff_shift hj]
  · rw [show j=s+(j-s) by omega,coeff_shift_add,coeff_shift_add,h]

theorem times_shift (u : E) (s : Nat) (p : Polynomial E) :
    times u (shift s p) = shift s (times u p) := by
  unfold times shift neg scale row
  simp only [List.map_append,List.map_map,Function.comp_def,Nat.zero_add]
  have h (i : Nat) : 1+(s+i) = s+(1+i) := by omega
  simp only [h]

theorem quadratic_shift (u v : E) (s : Nat) (q : Polynomial E) :
    quadratic u v (shift s q) = shift s (quadratic u v q) := by
  unfold quadratic
  rw [times_shift,times_shift]

theorem compact_iff (c : Claim E) (d h : Nat)
    (u v : E) (hu : u ≠ 0) (hv : v ≠ 0) (huv : u ≠ v) :
    c.valid (d+2) u v ↔ ∃ q, below q d ∧
      same (c.left h u v) (quadratic u v (shift h q)) := by
  constructor
  · intro hc
    have he : bounded (minus c.p (interpolant u v c.a c.b)) (d+2) := by
      apply (minus_degree (below_mono (interp_bound _ _ _ _) (by omega))).mpr
      exact hc.1
    have hu' : ev (minus c.p (interpolant u v c.a c.b)) u = 0 := by
      rw [minus_ev,hc.2.1,interp_left]
      grind
    have hv' : ev (minus c.p (interpolant u v c.a c.b)) v = 0 := by
      rw [minus_ev,hc.2.2,interp_right _ _ _ _ huv]
      grind
    obtain ⟨q,hq,h⟩ := (divide_iff _ d u v huv).mp ⟨he,hu',hv'⟩
    refine ⟨q,hq,?_⟩
    rw [quadratic_shift]
    exact shift_same h _
  · rintro ⟨q,hq,hs⟩
    apply (c.shifted_iff (d+2) h (h+d) (by omega) (by omega) u v hu hv huv).mpr
    exact ⟨shift h q,below_shift hq (by omega),hs⟩

theorem quadratic_coeff_zero (u v : E) (q : Polynomial E) :
    coeff (quadratic u v q) 0 = u*v * coeff q 0 := by
  unfold quadratic
  rw [coeff_times,if_pos rfl,coeff_times,if_pos rfl]
  grind

theorem quadratic_coeff_one (u v : E) (q : Polynomial E) :
    coeff (quadratic u v q) 1 = -(u+v)*coeff q 0 + u*v*coeff q 1 := by
  unfold quadratic
  rw [coeff_times,if_neg (by omega),show 1-1=0 by omega,coeff_times,if_pos rfl,
    coeff_times,if_neg (by omega),show 1-1=0 by omega]
  grind

theorem quadratic_coeff_next (u v : E) (q : Polynomial E) (k : Nat) :
    coeff (quadratic u v q) (k+2) =
      coeff q k - (u+v)*coeff q (k+1) + u*v*coeff q (k+2) := by
  unfold quadratic
  rw [coeff_times,if_neg (by omega),show k+2-1=k+1 by omega,coeff_times,
    if_neg (by omega),Nat.add_sub_cancel,coeff_times,if_neg (by omega),
    show k+2-1=k+1 by omega]
  grind

def affine (c d : E) : Polynomial E := [(0,c),(1,d)]

def recurrence (p q : Polynomial E) (u v c d : E) :=
  c = coeff p 0 - u*v*coeff q 0 ∧
  d = coeff p 1 + (u+v)*coeff q 0 - u*v*coeff q 1 ∧
  ∀ k, coeff q k = coeff p (k+2) + (u+v)*coeff q (k+1) - u*v*coeff q (k+2)

theorem recurrence_iff (p q : Polynomial E) (u v c d : E) :
    recurrence p q u v c d ↔ same (minus p (affine c d)) (quadratic u v q) := by
  have h0 : coeff (minus p (affine c d)) 0 = coeff p 0 - c := by
    rw [minus,coeff_append,coeff_neg]
    simp [affine,coeff]
    grind
  have h1 : coeff (minus p (affine c d)) 1 = coeff p 1 - d := by
    rw [minus,coeff_append,coeff_neg]
    simp [affine,coeff]
    grind
  have h2 (k : Nat) : coeff (minus p (affine c d)) (k+2) = coeff p (k+2) := by
    have hl : below (affine c d) 2 := by simp [below,affine]
    rw [minus,coeff_append,coeff_neg,degree_of_below hl _ (by omega)]
    grind
  constructor
  · rintro ⟨hc,hd,hk⟩ j
    match j with
    | 0 => rw [h0,quadratic_coeff_zero]; grind
    | 1 => rw [h1,quadratic_coeff_one]; grind
    | k+2 => rw [h2,quadratic_coeff_next,hk k]; grind
  · intro he
    have hc := he 0
    have hd := he 1
    rw [h0,quadratic_coeff_zero] at hc
    rw [h1,quadratic_coeff_one] at hd
    refine ⟨by grind,by grind,?_⟩
    intro k
    have hk := he (k+2)
    rw [h2,quadratic_coeff_next] at hk
    grind

/-- The loop has d iterations. The higher equations follow from the two
array widths because both sides vanish outside the arrays. -/
theorem finite_recurrence (p q : Polynomial E) (d : Nat) (u v c s : E)
    (hp : below p (d+2)) (hq : below q d)
    (hc : c = coeff p 0 - u*v*coeff q 0)
    (hs : s = coeff p 1 + (u+v)*coeff q 0 - u*v*coeff q 1)
    (hk : ∀ k, k<d →
      coeff q k = coeff p (k+2) + (u+v)*coeff q (k+1) - u*v*coeff q (k+2)) :
    recurrence p q u v c s := by
  refine ⟨hc,hs,?_⟩
  intro k
  by_cases h : k<d
  · exact hk k h
  · rw [degree_of_below hq k (by omega),degree_of_below hp (k+2) (by omega),
      degree_of_below hq (k+1) (by omega),degree_of_below hq (k+2) (by omega)]
    grind

theorem remainder_matches (r : Claim E) (q : Polynomial E) (h : Nat) (u v c s : E)
    (huv : u ≠ v) (hc : c+u*s=r.a) (hs : c+v*s=r.b)
    (hk : recurrence r.p q u v c s) :
    same (r.left h u v) (quadratic u v (shift h q)) := by
  have he : slope u v r.a r.b = s := by
    have := Field.mul_inv_cancel (show v-u ≠ 0 by grind)
    rw [slope,Field.div_eq_mul_inv]
    grind
  have hh : interpolant u v r.a r.b = affine c s := by
    rw [interpolant,he,show r.a-u*s=c by grind]
    rfl
  rw [Claim.left,hh,quadratic_shift]
  exact shift_same ((recurrence_iff _ _ _ _ _ _).mp hk) h

end Gap.Auth
