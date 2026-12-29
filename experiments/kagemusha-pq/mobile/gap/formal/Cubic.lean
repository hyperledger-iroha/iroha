import Roots

/-!
Four base words supply one cubic. Evaluation at two nonbase points from
different conjugacy classes is invertible. The inverse uses interpolation
in the basis 1, T, q(T), T*q(T) for the quadratic q of the first point.
-/
namespace Gap
open Lean.Grind
variable {K E : Type} [Field K] [Field E]

/-- Explicit basis hypotheses for a quadratic extension with ω² = D. -/
structure Basis (K E : Type) [Field K] [Field E] where
  up : K → E
  omega : E
  D : K
  add : ∀ a b, up (a+b) = up a + up b
  sub : ∀ a b, up (a-b) = up a - up b
  mul : ∀ a b, up (a*b) = up a * up b
  square : omega*omega = up D
  coords : E → K × K
  rebuild : ∀ z, up (coords z).1 + omega * up (coords z).2 = z
  recover : ∀ a b, coords (up a + omega * up b) = (a,b)

namespace Basis
variable (e : Basis K E)

def point (u : K × K) := e.up u.1 + e.omega * e.up u.2

def bar (u : K × K) := e.up u.1 - e.omega * e.up u.2

def affine (v : K × K) (z : E) := e.up v.1 + z * e.up v.2

def unwind (u : K × K) (y : E) : K × K :=
  let t := (e.coords y).2 / u.2
  ((e.coords y).1 - u.1*t,t)

theorem eval_unwind (u : K × K) (h : u.2 ≠ 0) (y : E) :
    e.affine (e.unwind u y) (e.point u) = y := by
  have ht : u.2 * ((e.coords y).2 / u.2) = (e.coords y).2 := by
    rw [Field.div_eq_mul_inv]
    have := Field.mul_inv_cancel h
    grind
  have h' := congrArg e.up ht
  rw [e.mul] at h'
  simp only [affine,unwind,point,e.sub,e.mul]
  have := e.rebuild y
  grind

theorem unwind_eval (u : K × K) (h : u.2 ≠ 0) (v : K × K) :
    e.unwind u (e.affine v (e.point u)) = v := by
  have hc : e.coords (e.affine v (e.point u)) = (v.1+u.1*v.2,u.2*v.2) := by
    rw [←e.recover (v.1+u.1*v.2) (u.2*v.2)]
    simp only [affine,point,e.add,e.mul]
    congr 1
    grind
  simp only [unwind,hc,Field.div_eq_mul_inv]
  have := Field.mul_inv_cancel h
  apply Prod.ext <;> dsimp <;> grind

def norm (u : K × K) := u.1*u.1 - e.D*u.2*u.2

def quad (u : K × K) (z : E) := z*z - e.up (u.1+u.1)*z + e.up (e.norm u)

theorem factor (u : K × K) (z : E) :
    e.quad u z = (z-e.point u)*(z-e.bar u) := by
  simp only [quad,norm,point,bar,e.sub,e.add,e.mul]
  have := e.square
  grind

theorem quad_zero (u : K × K) : e.quad u (e.point u) = 0 := by
  rw [factor]
  grind

theorem quad_nonzero (u v : K × K) (h : e.point v ≠ e.point u) (hb : e.point v ≠ e.bar u) :
    e.quad u (e.point v) ≠ 0 := by
  rw [factor]
  intro hz
  have := cancel_product (show e.point v - e.point u ≠ 0 by grind) hz
  grind

abbrev Pad (K : Type) := (K × K) × (K × K)

def ordinary (u : K × K) (c : Pad K) : Pad K :=
  let t := u.1+u.1
  let d := e.norm u
  ((c.1.1 + d*c.2.1,c.1.2 + d*c.2.2 - t*c.2.1),(c.2.1-t*c.2.2,c.2.2))

def newton (u : K × K) (c : Pad K) : Pad K :=
  let t := u.1+u.1
  let d := e.norm u
  let k := c.2.1+t*c.2.2
  ((c.1.1 - d*k,c.1.2 - d*c.2.2 + t*k),(k,c.2.2))

theorem ordinary_newton (u : K × K) (c : Pad K) : e.ordinary u (e.newton u c) = c := by
  simp only [ordinary,newton]
  apply Prod.ext <;> apply Prod.ext <;> dsimp <;> grind

theorem newton_ordinary (u : K × K) (c : Pad K) : e.newton u (e.ordinary u c) = c := by
  simp only [ordinary,newton]
  apply Prod.ext <;> apply Prod.ext <;> dsimp <;> grind

def cubic (c : Pad K) (z : E) :=
  e.up c.1.1 + z*(e.up c.1.2 + z*(e.up c.2.1 + z*e.up c.2.2))

theorem cubic_ordinary (u : K × K) (c : Pad K) (z : E) :
    e.cubic (e.ordinary u c) z = e.affine c.1 z + e.quad u z * e.affine c.2 z := by
  simp only [cubic,ordinary,affine,quad,e.add,e.sub,e.mul]
  grind

structure Test (e : Basis K E) where
  u : K × K
  v : K × K
  hu : u.2 ≠ 0
  hv : v.2 ≠ 0
  diff : e.point v ≠ e.point u
  other : e.point v ≠ e.bar u

variable {e} (t : Test e)

def Test.read (c : Pad K) : E × E := (e.cubic c (e.point t.u),e.cubic c (e.point t.v))

def Test.invert (y : E × E) : Pad K :=
  let a := e.unwind t.u y.1
  let b := e.unwind t.v ((y.2 - e.affine a (e.point t.v)) / e.quad t.u (e.point t.v))
  e.ordinary t.u (a,b)

theorem Test.read_invert (y : E × E) : t.read (t.invert y) = y := by
  have := Field.mul_inv_cancel (e.quad_nonzero t.u t.v t.diff t.other)
  simp only [read,invert,cubic_ordinary,quad_zero,eval_unwind e t.u t.hu,
    eval_unwind e t.v t.hv,Field.div_eq_mul_inv]
  apply Prod.ext <;> dsimp <;> grind

theorem Test.invert_read (c : Pad K) : t.invert (t.read c) = c := by
  suffices ∀ d, t.invert (t.read (e.ordinary t.u d)) = e.ordinary t.u d by
    simpa only [ordinary_newton] using this (e.newton t.u c)
  intro d
  have h1 : e.cubic (e.ordinary t.u d) (e.point t.u) = e.affine d.1 (e.point t.u) := by
    rw [cubic_ordinary,quad_zero]
    grind
  have h2 : (e.cubic (e.ordinary t.u d) (e.point t.v) - e.affine d.1 (e.point t.v)) /
      e.quad t.u (e.point t.v) = e.affine d.2 (e.point t.v) := by
    rw [cubic_ordinary,Field.div_eq_mul_inv]
    have := Field.mul_inv_cancel (e.quad_nonzero t.u t.v t.diff t.other)
    grind
  simp only [read,invert,h1,unwind_eval e t.u t.hu,h2,unwind_eval e t.v t.hv]

end Basis
end Gap
