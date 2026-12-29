import Cubic

/-!
The four transmitted extension words consist of F(z₁), F(z₂), A(z₁), A(z₂).
For fixed points and fixed inputs these values have an explicit inverse to
the eight pad words. The proof makes no assertion about commitments.
-/
namespace Gap
open Lean.Grind
variable {K E : Type} [Field K] [Field E]

theorem power_nonzero {z : E} (h : z ≠ 0) (k : Nat) : z^k ≠ 0 := by
  induction k with
  | zero =>
    rw [Semiring.pow_zero]
    intro h'
    have : z = 0 := by grind
    exact h this
  | succ k ih =>
    rw [Semiring.pow_succ]
    exact fun he => h (cancel_product ih he)

theorem recover_high {f g a b y z : E} {m : Nat} (hz : z ≠ 0)
    (h : f*g = a + z^m*y + z^(m+1)*b) :
    (f*g-a-z^m*y)/z^(m+1) = b := by
  have := Field.mul_inv_cancel (power_nonzero hz (m+1))
  rw [Field.div_eq_mul_inv]
  grind

namespace Basis
variable (e : Basis K E)

def liftPad (c : Pad K) (i : Nat) : E :=
  match i with
  | 0 => e.up c.1.1
  | 1 => e.up c.1.2
  | 2 => e.up c.2.1
  | _ => e.up c.2.2

theorem lift_cubic (c : Pad K) (z : E) :
    ev (words (e.liftPad c) 4) z = e.cubic c z := by
  simp only [words,ev,liftPad,cubic]
  rw [Semiring.pow_succ z 2,Semiring.pow_succ z 1,Semiring.pow_succ z 0,Semiring.pow_zero]
  grind

theorem point_ne (u : K × K) (hu : u.2 ≠ 0) : e.point u ≠ 0 := by
  have h : e.up 0 = 0 := by
    have := e.add 0 0
    have hz : (0:K)+0=0 := by grind
    rw [hz] at this
    grind
  have hz : e.point (0,0) = 0 := by simp only [point,h]; grind
  intro hf
  have he := congrArg e.coords (Eq.trans hf hz.symm)
  simp only [point,e.recover] at he
  exact hu (congrArg Prod.snd he)

/-- A single point contributes a pair ordered as F then A. -/
def atPoint (n : Nat) (x w : Nat → E) (z : E) (p q : E) : E × E :=
  (p + z^4 * ev (words x n) z + z^(4+n)*q,
    p * ev (weights w n) z + ev (low (core x w n) (n+3)) z)

def undoPoint (n : Nat) (x w : Nat → E) (z : E) (fa : E × E) : E × E :=
  let p := (fa.2 - ev (low (core x w n) (n+3)) z) / ev (weights w n) z
  (p, (fa.1 - p - z^4 * ev (words x n) z) / z^(4+n))

theorem as_sent (n : Nat) (x w : Nat → E) (z : E) (p q : Pad K) :
    (ev (padded (e.liftPad p) x (e.liftPad q) n) z,
      ev (leftPart (e.liftPad p) x w n) z) =
    atPoint n x w z (e.cubic p z) (e.cubic q z) := by
  unfold atPoint leftPart padded pad
  rw [ev_append,ev_append,ev_shift,ev_shift,ev_append,ev_product,lift_cubic,lift_cubic]

theorem at_undo (n : Nat) (x w : Nat → E) (z : E) (hz : z ≠ 0)
    (hg : ev (weights w n) z ≠ 0) (fa : E × E) :
    atPoint n x w z (undoPoint n x w z fa).1 (undoPoint n x w z fa).2 = fa := by
  have := Field.mul_inv_cancel hg
  have := Field.mul_inv_cancel (power_nonzero hz (4+n))
  simp only [atPoint,undoPoint,Field.div_eq_mul_inv]
  apply Prod.ext <;> dsimp <;> grind

theorem undo_at (n : Nat) (x w : Nat → E) (z : E) (hz : z ≠ 0)
    (hg : ev (weights w n) z ≠ 0) (p q : E) :
    undoPoint n x w z (atPoint n x w z p q) = (p,q) := by
  have := Field.mul_inv_cancel hg
  have := Field.mul_inv_cancel (power_nonzero hz (4+n))
  simp only [atPoint,undoPoint,Field.div_eq_mul_inv]
  apply Prod.ext <;> dsimp <;> grind

namespace Test
variable {e} (t : Test e) (n : Nat) (x w : Nat → E)

/-- Grouping the four values by evaluation point is a fixed permutation. -/
def view (pq : Pad K × Pad K) : (E × E) × (E × E) :=
  (atPoint n x w (e.point t.u) (t.read pq.1).1 (t.read pq.2).1,
   atPoint n x w (e.point t.v) (t.read pq.1).2 (t.read pq.2).2)

def unview (s : (E × E) × (E × E)) : Pad K × Pad K :=
  let a := undoPoint n x w (e.point t.u) s.1
  let b := undoPoint n x w (e.point t.v) s.2
  (t.invert (a.1,b.1),t.invert (a.2,b.2))

theorem view_unview (hu : ev (weights w n) (e.point t.u) ≠ 0)
    (hv : ev (weights w n) (e.point t.v) ≠ 0) (s : (E × E) × (E × E)) :
    t.view n x w (t.unview n x w s) = s := by
  simp only [view,unview,read_invert,at_undo n x w _ (e.point_ne _ t.hu) hu,
    at_undo n x w _ (e.point_ne _ t.hv) hv]

theorem unview_view (hu : ev (weights w n) (e.point t.u) ≠ 0)
    (hv : ev (weights w n) (e.point t.v) ≠ 0) (pq : Pad K × Pad K) :
    t.unview n x w (t.view n x w pq) = pq := by
  simp only [view,unview,undo_at n x w _ (e.point_ne _ t.hu) hu,
    undo_at n x w _ (e.point_ne _ t.hv) hv]
  change (t.invert (t.read pq.1), t.invert (t.read pq.2)) = pq
  rw [invert_read,invert_read]

theorem unique_pads (hu : ev (weights w n) (e.point t.u) ≠ 0)
    (hv : ev (weights w n) (e.point t.v) ≠ 0) (s : (E × E) × (E × E)) :
    ∃ pq, t.view n x w pq = s ∧ ∀ pq', t.view n x w pq' = s → pq' = pq := by
  refine ⟨t.unview n x w s,t.view_unview n x w hu hv s,?_⟩
  intro pq' h'
  rw [←h',unview_view t n x w hu hv]

end Test
end Basis
end Gap
