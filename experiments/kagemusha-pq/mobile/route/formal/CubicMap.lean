import Common

/-!
The four columns and one binary join from middle.rs. Every identity
is pointwise at an arbitrary root of the monic quartic. No division
in a quotient ring or extraction of a coefficient from a value is used.
-/
namespace Gap.CubicMap
open Lean.Grind
open Common (Extension Row eval monic)

variable {E K : Type} [Field E] [Field K]

def zero : Row E := ((0,0),(0,0))
def indeterminate : Row E := ((0,1),(0,0))

def add (x y : Row E) : Row E :=
  ((x.1.1+y.1.1,x.1.2+y.1.2),(x.2.1+y.2.1,x.2.2+y.2.2))

def scaled (x : Row E) (r : E) : Row E :=
  ((x.1.1*r,x.1.2*r),(x.2.1*r,x.2.2*r))

def shift (m f : Row E) : Row E :=
  let d := f.2.2
  ((-d*m.1.1,f.1.1-d*m.1.2),(f.1.2-d*m.2.1,f.2.1-d*m.2.2))

def applyMap (m f x : Row E) : Row E :=
  let a := shift m f
  let b := shift m a
  let c := shift m b
  add (add (add (add zero (scaled f x.1.1)) (scaled a x.1.2))
    (scaled b x.2.1)) (scaled c x.2.2)

variable (e : Extension E K) (m : Row E) (t : K)

private theorem one : e.up 1 = 1 := by
  have ne : e.up 1 ≠ 0 := by
    intro h
    have := e.inject (h.trans e.zero.symm)
    grind
  have inv := Field.mul_inv_cancel ne
  have h := e.mul 1 1
  rw [show (1:E)*1 = 1 by grind] at h
  grind

theorem shift_eval (f : Row E) (root : monic e m t = 0) :
    eval e (shift m f) t = eval e f t * t := by
  have eq : shift m f = Common.step m f 0 := by
    simp only [shift,Common.step,Prod.mk.injEq]
    grind
  rw [eq,Common.step_eval,root,e.zero]
  grind

private theorem add_eval (x y : Row E) :
    eval e (add x y) t = eval e x t + eval e y t := by
  simp only [eval,add,e.add]
  grind

private theorem scaled_eval (x : Row E) (r : E) :
    eval e (scaled x r) t = eval e x t * e.up r := by
  simp only [eval,scaled,e.mul]
  grind

theorem map_eval (root : monic e m t = 0) (f x : Row E) :
    eval e (applyMap m f x) t = eval e f t * eval e x t := by
  have step (v : Row E) := shift_eval e m t v root
  have z : eval e zero t = 0 := by simp only [eval,zero,e.zero]; grind
  simp only [applyMap,add_eval,scaled_eval,step,z]
  unfold eval
  grind

structure Split (E : Type) where
  x : Row E
  l : Row E
  h : Row E
  y : E

def mix (r : E) (x y : Row E) := add (scaled x (1-r)) (scaled y r)

def join (w g : Row E) (r : E) (a b : Split E) : Split E where
  x := add a.x (applyMap m w b.x)
  l := add (applyMap m (scaled (applyMap m indeterminate g) r) a.x)
    (applyMap m w (mix r a.l b.l))
  h := add (applyMap m (scaled g (1-r)) b.x) (mix r a.h b.h)
  y := (1-r)*a.y + r*b.y

def nextG (w g : Row E) (r : E) :=
  add (scaled g r) (applyMap m w (scaled g (1-r)))

/-- In a length-h subproblem w represents T^h. The separator y is
    tracked independently. The identity alone does not identify y. -/
def holds (w g : Row E) (s : Split E) :=
  t * eval e s.x t * eval e g t =
    eval e s.l t + eval e w t * (e.up s.y + t * eval e s.h t)

private theorem algebra (t w g r x l h y X L H Y : K)
    (a : t*x*g = l+w*(y+t*h)) (b : t*X*g = L+w*(Y+t*H)) :
    t*(x+w*X)*(g*r+w*(g*(1-r))) =
      (t*g*r*x+w*(l*(1-r)+L*r)) +
      w*w*((1-r)*y+r*Y+t*(g*(1-r)*X+(h*(1-r)+H*r))) := by
  have left := congrArg (fun z => w*(1-r)*z) a
  have right := congrArg (fun z => w*r*z) b
  dsimp only at left right
  grind

/-- One layer squares the power, updates the weight product, and
    preserves the split identity at this same root. -/
theorem join_eval (root : monic e m t = 0) (w g : Row E) (r : E) (a b : Split E)
    (ha : holds e t w g a) (hb : holds e t w g b) :
    holds e t (applyMap m w w) (nextG m w g r) (join m w g r a b) := by
  have ind : eval e indeterminate t = t := by
    simp only [eval,indeterminate,e.zero,one]
    grind
  simp only [holds,join,nextG,mix,add_eval,scaled_eval,map_eval e m t root,
    ind,e.add,e.mul,e.sub,one]
  exact algebra t (eval e w t) (eval e g t) (e.up r)
    (eval e a.x t) (eval e a.l t) (eval e a.h t) (e.up a.y)
    (eval e b.x t) (eval e b.l t) (eval e b.h t) (e.up b.y) ha hb

end Gap.CubicMap

#print axioms Gap.CubicMap.shift_eval
#print axioms Gap.CubicMap.map_eval
#print axioms Gap.CubicMap.join_eval
