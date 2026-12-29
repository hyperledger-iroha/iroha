import Division

/-!
For two distinct nonzero points, a shift raises the quotient degree by
exactly the selected amount without changing the roots of interest.
-/
namespace Gap.Auth
open Lean.Grind
variable {E : Type} [Field E]

def slope (u v a b : E) := (b-a)/(v-u)

def interpolant (u v a b : E) : Polynomial E :=
  [(0,a-u*slope u v a b),(1,slope u v a b)]

theorem interp_bound (u v a b : E) : below (interpolant u v a b) 2 := by
  simp [interpolant,below]

theorem interp_ev (u v a b z : E) :
    ev (interpolant u v a b) z = a+(z-u)*slope u v a b := by
  simp only [interpolant,ev]
  rw [Semiring.pow_succ,Semiring.pow_zero]
  grind

theorem interp_left (u v a b : E) : ev (interpolant u v a b) u = a := by
  rw [interp_ev]
  grind

theorem interp_right (u v a b : E) (huv : u ≠ v) : ev (interpolant u v a b) v = b := by
  have := Field.mul_inv_cancel (show v-u ≠ 0 by grind)
  rw [interp_ev,slope,Field.div_eq_mul_inv]
  grind

def minus (p l : Polynomial E) := p ++ neg l

theorem minus_ev (p l : Polynomial E) (z : E) : ev (minus p l) z = ev p z - ev l z := by
  unfold minus
  rw [ev_append,ev_neg]
  grind

theorem minus_degree {p l : Polynomial E} {D : Nat} (h : below l D) :
    bounded (minus p l) D ↔ bounded p D := by
  have hc (j) (hj : D ≤ j) : coeff (minus p l) j = coeff p j := by
    unfold minus
    rw [coeff_append,coeff_neg,degree_of_below h _ hj]
    grind
  exact ⟨fun h' j hj => Eq.trans (hc j hj).symm (h' j hj),
    fun h' j hj => Eq.trans (hc j hj) (h' j hj)⟩

theorem nzpow (u : E) (hu : u ≠ 0) (h : Nat) : u^h ≠ 0 := by
  induction h with
  | zero =>
    rw [Semiring.pow_zero]
    intro h'
    have : u = 0 := by grind
    exact hu this
  | succ h ih =>
    rw [Semiring.pow_succ]
    exact fun he => hu (cancel_product ih he)

theorem shifted_root (h : Nat) (p l : Polynomial E) (z : E) (hz : z ≠ 0) :
    ev (shift h (minus p l)) z = 0 ↔ ev p z = ev l z := by
  rw [ev_shift,minus_ev]
  constructor
  · intro h'
    have := cancel_product (nzpow z hz h) h'
    grind
  · intro h'
    rw [h']
    grind

structure Claim (E : Type) where
  p : Polynomial E
  a : E
  b : E

namespace Claim
variable (c : Claim E)

def valid (D : Nat) (u v : E) :=
  bounded c.p D ∧ ev c.p u = c.a ∧ ev c.p v = c.b

def left (h : Nat) (u v : E) :=
  shift h (minus c.p (interpolant u v c.a c.b))

theorem shifted_iff (D h L : Nat) (hD : 2 ≤ D) (hL : h+D=L+2)
    (u v : E) (hu : u ≠ 0) (hv : v ≠ 0) (huv : u ≠ v) :
    c.valid D u v ↔ ∃ q, below q L ∧ same (c.left h u v) (quadratic u v q) := by
  have hb := below_mono (interp_bound u v c.a c.b) hD
  unfold valid left
  rw [←divide_iff _ L u v huv,←hL,shift_iff,minus_degree hb,
    shifted_root _ _ _ u hu,shifted_root _ _ _ v hv,interp_left,interp_right _ _ _ _ huv]

def residual (h : Nat) (u v : E) (q : Polynomial E) :=
  minus (c.left h u v) (quadratic u v q)

theorem residual_ev (h : Nat) (u v : E) (q : Polynomial E) (t : E) :
    ev (c.residual h u v q) t =
      t^h * (ev c.p t - (c.a+(t-u)*slope u v c.a c.b)) -
      (t-u)*(t-v)*ev q t := by
  unfold residual left
  rw [minus_ev,ev_shift,minus_ev,interp_ev,quadratic_ev]

theorem bad (D h L : Nat) (hD : 2 ≤ D) (hL : h+D=L+2)
    (u v : E) (hu : u ≠ 0) (hv : v ≠ 0) (huv : u ≠ v)
    (q : Polynomial E) (hq : below q L) (hbad : ¬c.valid D u v) :
    ∃ j, coeff (c.residual h u v q) j ≠ 0 := by
  apply Classical.byContradiction
  intro h'
  apply hbad
  apply (c.shifted_iff D h L hD hL u v hu hv huv).mpr
  refine ⟨q,hq,?_⟩
  intro j
  have hz : coeff (c.residual h u v q) j = 0 := Classical.byContradiction fun hn => h' ⟨j,hn⟩
  unfold residual minus at hz
  rw [coeff_append,coeff_neg] at hz
  grind

theorem source_iff (u v : E) (hu : u ≠ 0) (hv : v ≠ 0) (huv : u ≠ v) :
    c.valid (2^20+8) u v ↔
      ∃ q, below q (2^21) ∧ same (c.left 1048570 u v) (quadratic u v q) :=
  c.shifted_iff _ _ _ (by decide) (by decide) u v hu hv huv

theorem split_iff (u v : E) (hu : u ≠ 0) (hv : v ≠ 0) (huv : u ≠ v) :
    c.valid (2^20+3) u v ↔
      ∃ q, below q (2^21) ∧ same (c.left 1048575 u v) (quadratic u v q) :=
  c.shifted_iff _ _ _ (by decide) (by decide) u v hu hv huv

end Claim
end Gap.Auth
