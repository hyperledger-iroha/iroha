import Degree

/-!
Multiplication and exact division by monic linear factors, with coefficient
bounds in both directions. These work over arbitrary fields.
-/
namespace Gap.Auth
open Lean.Grind
variable {E : Type} [Field E]

def scale (u : E) (p : Polynomial E) := row (0,u) p

theorem coeff_scale (u : E) (p : Polynomial E) (j : Nat) :
    coeff (scale u p) j = u * coeff p j := by
  induction p with
  | nil => change 0 = u*0; grind
  | cons t p ih =>
    simp only [scale,row,List.map_cons,coeff,Nat.zero_add] at *
    rw [ih]
    split <;> grind

theorem ev_scale (u : E) (p : Polynomial E) (z : E) :
    ev (scale u p) z = u * ev p z := by
  unfold scale
  rw [ev_row]
  dsimp
  rw [Semiring.pow_zero]
  grind

def times (u : E) (p : Polynomial E) := shift 1 p ++ neg (scale u p)

theorem ev_times (u : E) (p : Polynomial E) (z : E) :
    ev (times u p) z = (z-u) * ev p z := by
  unfold times
  rw [ev_append,ev_shift,ev_neg,ev_scale,Semiring.pow_succ,Semiring.pow_zero]
  grind

theorem coeff_times (u : E) (p : Polynomial E) (j : Nat) :
    coeff (times u p) j = (if j=0 then 0 else coeff p (j-1)) - u * coeff p j := by
  unfold times
  rw [coeff_append,coeff_neg,coeff_scale]
  cases j with
  | zero => rw [coeff_shift (Nat.lt_succ_self _),if_pos rfl]; grind
  | succ k =>
    have h : coeff (shift 1 p) (k+1) = coeff p k := by
      rw [Nat.add_comm,coeff_shift_add]
    rw [if_neg (Nat.succ_ne_zero _),h,Nat.add_sub_cancel]
    grind

theorem times_degree (d : Nat) (u : E) (p : Polynomial E) :
    bounded (times u p) (d+1) ↔ bounded p d := by
  constructor
  · intro h
    obtain ⟨k,hk⟩ := has_bound p
    have init := degree_of_below hk
    suffices ∀ t j : Nat, d ≤ j → k ≤ t+j → coeff p j = 0 from
      fun j hj => this k j hj (by omega)
    intro t
    induction t with
    | zero => exact fun j _ hj => init j (by omega)
    | succ t ih =>
      intro j hj ht
      have hc := h (j+1) (by omega)
      rw [coeff_times,if_neg (by omega),Nat.add_sub_cancel,ih (j+1) (by omega)
        (by omega)] at hc
      grind
  · intro h j hj
    rw [coeff_times,if_neg (by omega),h _ (by omega),h _ (by omega)]
    grind

theorem times_same {p q : Polynomial E} (h : same p q) (u : E) :
    same (times u p) (times u q) := by
  intro j
  rw [coeff_times,coeff_times,h,h]

theorem deflate {p : Polynomial E} {u : E} (h : ev p u = 0) :
    same p (times u (divided p u)) := by
  intro j
  rw [coeff_times,divided_coeff p u j,h]

def quadratic (u v : E) (q : Polynomial E) := times u (times v q)

theorem quadratic_ev (u v : E) (q : Polynomial E) (z : E) :
    ev (quadratic u v q) z = (z-u)*(z-v)*ev q z := by
  unfold quadratic
  rw [ev_times,ev_times]
  grind

theorem quadratic_degree (d : Nat) (u v : E) (q : Polynomial E) :
    bounded (quadratic u v q) (d+2) ↔ bounded q d := by
  unfold quadratic
  rw [times_degree,times_degree]

theorem same_degree {p q : Polynomial E} (h : same p q) (d : Nat) :
    bounded p d ↔ bounded q d := by
  unfold bounded
  exact ⟨fun hb j hj => Eq.trans (h j).symm (hb j hj),fun hb j hj => Eq.trans (h j) (hb j hj)⟩

theorem divide_iff (p : Polynomial E) (d : Nat) (u v : E) (huv : u ≠ v) :
    (bounded p (d+2) ∧ ev p u = 0 ∧ ev p v = 0) ↔
    ∃ q, below q d ∧ same p (quadratic u v q) := by
  constructor
  · rintro ⟨hp,h1,h2⟩
    have h3 := divided_ev p u v
    rw [h1,h2] at h3
    have hv : ev (divided p u) v = 0 :=
      cancel_product (show v-u ≠ 0 by grind) (by grind)
    let q := divided (divided p u) v
    have eq : same p (quadratic u v q) :=
      fun j => Eq.trans (deflate h1 j) (times_same (deflate hv) u j)
    have hd := (quadratic_degree d u v q).mp ((same_degree eq _).mp hp)
    exact ⟨canon q d,below_words _ _,fun j => Eq.trans (eq j)
      (times_same (times_same (canonical hd) v) u j)⟩
  · rintro ⟨q,hq,he⟩
    refine ⟨(same_degree he _).mpr ((quadratic_degree d u v q).mpr
      (degree_of_below hq)),?_,?_⟩
    · rw [same_eval he,quadratic_ev]; grind
    · rw [same_eval he,quadratic_ev]; grind

end Gap.Auth
