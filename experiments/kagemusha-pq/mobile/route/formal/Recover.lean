import Common

/-!
Inverse interpolation for two endpoints in E and a third point outside E.
In the tower K = E[Z] with Z² = w, represent x + y Z by (x,y).
The inverse formulas below use only arithmetic in E. The first theorem
about reconstruction takes explicit multiplicative checks on the three
inverses. The final theorem derives these checks from distinct points.
-/
namespace Gap.Recover
open Lean.Grind
open Common (Extension Row eval point conjugate)

variable {E K : Type} [Field E] [Field K]

def times (w : E) (x y : E × E) : E × E :=
  (x.1*y.1 + w*x.2*y.2, x.1*y.2 + x.2*y.1)

def norm (w : E) (x : E × E) : E := x.1*x.1 - w*x.2*x.2

def denom (w u v a b : E) := times w (a-u,b) (a-v,b)

/-- Quotient of x by d, multiplying x by the conjugate of d before
    scaling both coordinates by the supplied inverse norm. -/
def divide (w : E) (x d : E × E) (inv : E) : E × E :=
  let y := times w x (d.1,-d.2)
  (y.1*inv,y.2*inv)

def line (u fu fv slopeInv : E) : E × E :=
  let m := (fv-fu)*slopeInv
  (fu-u*m,m)

def residual (a b : E) (ft l : E × E) : E × E :=
  (ft.1-l.1-a*l.2,ft.2-b*l.2)

def fromValue (a bInv : E) (q : E × E) : E × E :=
  let k := q.2*bInv
  (q.1-a*k,k)

/-- Coefficients of l(X) + k(X) (X-u)(X-v), in ascending order. -/
def assemble (u v : E) (l k : E × E) : Row E :=
  ((l.1+u*v*k.1, l.2-(u+v)*k.1+u*v*k.2),(k.1-(u+v)*k.2,k.2))

def recover (w u v a b fu fv : E) (ft : E × E) (slopeInv normInv bInv : E) : Row E :=
  let l := line u fu fv slopeInv
  let q := divide w (residual a b ft l) (denom w u v a b) normInv
  assemble u v l (fromValue a bInv q)

/-- Evaluation at an endpoint, with no tower arithmetic. -/
def here (p : Row E) (u : E) :=
  p.1.1 + u*(p.1.2 + u*(p.2.1 + u*p.2.2))

def horner (w : E) (t x : E × E) (c : E) :=
  let y := times w t x
  (c+y.1,y.2)

def there (w : E) (p : Row E) (a b : E) : E × E :=
  let t := (a,b)
  horner w t (horner w t (horner w t (p.2.2,0) p.2.1) p.1.2) p.1.1

variable (e : Extension E K)

def lift (x : E × E) : K := point e x.1 x.2

theorem multiply (x y : E × E) :
    lift e (times e.w x y) = lift e x * lift e y := by
  simp only [lift,point,times,e.add,e.mul]
  have := e.sq
  grind

theorem norm_eq (x : E × E) :
    e.up (norm e.w x) = lift e x * conjugate e x.1 x.2 := by
  simp only [norm,lift,point,conjugate,e.sub,e.mul]
  have := e.sq
  grind

theorem denominators (u v a b : E) :
    let d := denom e.w u v a b
    lift e d = (point e a b - e.up u)*(point e a b - e.up v) ∧
    conjugate e d.1 d.2 =
      (conjugate e a b - e.up u)*(conjugate e a b - e.up v) := by
  dsimp only
  constructor
  · rw [denom,multiply]
    simp only [lift,point,e.sub]
    grind
  · simp only [denom,times,conjugate,e.add,e.mul,e.sub]
    have := e.sq
    grind

private theorem nz {x y : K} (hx : x ≠ 0) (hy : y ≠ 0) : x*y ≠ 0 := by
  have := Field.mul_inv_cancel hx
  grind

/-- A nonbase third point has nonzero differences from both endpoints,
    as does its conjugate. This also proves nonvanishing of the norm. -/
theorem invertible (u v a b : E) (diff : u ≠ v) (high : b ≠ 0) :
    norm e.w (denom e.w u v a b) ≠ 0 := by
  obtain ⟨_,ut,uc,vt,vc,_⟩ := Common.distinct e u v a b diff high
  obtain ⟨d,c⟩ := denominators e u v a b
  intro bad
  have eq := congrArg e.up bad
  rw [norm_eq,d,c,e.zero] at eq
  exact nz (nz (by grind) (by grind)) (nz (by grind) (by grind)) eq

theorem quotient (x d : E × E) (inv : E) (check : norm e.w d * inv = 1) :
    lift e d * lift e (divide e.w x d inv) = lift e x := by
  rw [←multiply]
  have h : times e.w d (divide e.w x d inv) = x := by
    simp only [times,divide]
    unfold norm at check
    grind
  rw [h]

theorem assemble_eval (u v : E) (l k : E × E) (t : K) :
    eval e (assemble u v l k) t =
      e.up l.1 + t*e.up l.2 + (e.up k.1 + t*e.up k.2)*(t-e.up u)*(t-e.up v) := by
  simp only [eval,assemble,e.add,e.sub,e.mul]
  grind

private theorem slope (u v fu fv inv : E) (check : (v-u)*inv = 1) :
    let l := line u fu fv inv
    l.1+u*l.2 = fu ∧ l.1+v*l.2 = fv := by
  dsimp only [line]
  grind

private theorem slope_at (a b inv : E) (q : E × E) (check : b*inv = 1) :
    let k := fromValue a inv q
    e.up k.1 + point e a b * e.up k.2 = lift e q := by
  have h : b * (q.2 * inv) = q.2 := by grind
  dsimp only [fromValue]
  rw [e.sub,e.mul]
  have ht := congrArg e.up h
  rw [e.mul] at ht
  unfold lift point
  grind

private theorem residual_at (a b : E) (ft l : E × E) :
    lift e (residual a b ft l) = lift e ft - (e.up l.1 + point e a b * e.up l.2) := by
  simp only [lift,point,residual,e.sub,e.mul]
  grind

/-- The interpolation algorithm fits arbitrary data at the three points.
    These are the exact three inverse checks. -/
theorem interpolate (u v a b fu fv : E) (ft : E × E) (iv id ib : E)
    (cv : (v-u)*iv = 1) (cd : norm e.w (denom e.w u v a b)*id = 1)
    (cb : b*ib = 1) :
    let c := recover e.w u v a b fu fv ft iv id ib
    eval e c (e.up u) = e.up fu ∧ eval e c (e.up v) = e.up fv ∧
    eval e c (point e a b) = lift e ft := by
  let l := line u fu fv iv
  let d := denom e.w u v a b
  let q := divide e.w (residual a b ft l) d id
  let k := fromValue a ib q
  have l1 : e.up l.1 + e.up u * e.up l.2 = e.up fu := by
    rw [←e.mul,←e.add,(slope u v fu fv iv cv).1]
  have l2 : e.up l.1 + e.up v * e.up l.2 = e.up fv := by
    rw [←e.mul,←e.add,(slope u v fu fv iv cv).2]
  have k1 : e.up k.1 + point e a b * e.up k.2 = lift e q := slope_at e a b ib q cb
  have mul : lift e d * lift e q = lift e (residual a b ft l) :=
    quotient e _ d id cd
  rw [(denominators e u v a b).1,residual_at] at mul
  change eval e (assemble u v l k) _ = _ ∧ eval e (assemble u v l k) _ = _ ∧
    eval e (assemble u v l k) _ = _
  simp only [assemble_eval,k1]
  grind

/-- For an input polynomial of any length, correct evaluations give
    its exact remainder. The evaluation equalities are hypotheses. -/
theorem remainder (u v a b fu fv : E) (ft : E × E) (iv id ib : E)
    (diff : u ≠ v) (high : b ≠ 0)
    (cv : (v-u)*iv = 1) (cd : norm e.w (denom e.w u v a b)*id = 1)
    (cb : b*ib = 1) (xs : List E)
    (hu : e.up fu = Common.readRow e xs (e.up u))
    (hv : e.up fv = Common.readRow e xs (e.up v))
    (ht : lift e ft = Common.readRow e xs (point e a b)) :
    recover e.w u v a b fu fv ft iv id ib = Common.reduceRow (Common.modulus e u v a b) xs := by
  obtain ⟨eu,ev,et⟩ := interpolate e u v a b fu fv ft iv id ib cv cd cb
  exact Common.unique e u v a b diff high xs _ (eu.trans hu) (ev.trans hv) (et.trans ht)

private theorem at_here (p : Row E) (x : E) :
    e.up (here p x) = eval e p (e.up x) := by
  simp only [here,eval,e.add,e.mul]

private theorem at_horner (x y : E × E) (c : E) :
    lift e (horner e.w x y c) = e.up c + lift e x * lift e y := by
  rw [←multiply]
  simp only [lift,point,horner,e.add]
  grind

private theorem at_there (p : Row E) (a b : E) :
    lift e (there e.w p a b) = eval e p (point e a b) := by
  simp only [there,at_horner]
  simp only [eval,lift,point,e.zero]
  grind

private theorem same (p : Row E) (t : K) :
    eval e p t = Common.readRow e [p.1.1,p.1.2,p.2.1,p.2.2] t := by
  simp only [Common.readRow,List.reverse_cons,List.reverse_nil,List.nil_append,
    List.cons_append,List.foldl_cons,List.foldl_nil,eval]
  grind

/-- Given all three evaluations of a cubic, recovery returns the exact
    four coefficients, for any inverse witnesses satisfying the checks. -/
theorem checked (u v a b : E) (p : Row E) (iv id ib : E)
    (diff : u ≠ v) (high : b ≠ 0)
    (cv : (v-u)*iv = 1) (cd : norm e.w (denom e.w u v a b)*id = 1)
    (cb : b*ib = 1) :
    recover e.w u v a b (here p u) (here p v) (there e.w p a b) iv id ib = p := by
  have h := interpolate e u v a b (here p u) (here p v) (there e.w p a b) iv id ib cv cd cb
  simp only [at_here,at_there] at h
  obtain ⟨hu,hv,ht⟩ := h
  let row := [p.1.1,p.1.2,p.2.1,p.2.2]
  have eq := Common.unique e u v a b diff high row p (same e p _) (same e p _) (same e p _)
  exact (Common.unique e u v a b diff high row _
    (hu.trans (same e p _)) (hv.trans (same e p _)) (ht.trans (same e p _))).trans eq.symm

/-- Distinct u,v and b nonzero suffice for the closed inverse formula. -/
theorem inverse (u v a b : E) (p : Row E) (diff : u ≠ v) (high : b ≠ 0) :
    recover e.w u v a b (here p u) (here p v) (there e.w p a b)
      (v-u)⁻¹ (norm e.w (denom e.w u v a b))⁻¹ b⁻¹ = p := by
  exact checked e u v a b p _ _ _ diff high
    (Field.mul_inv_cancel (show v-u ≠ 0 by grind))
    (Field.mul_inv_cancel (invertible e u v a b diff high))
    (Field.mul_inv_cancel high)

end Gap.Recover

#print axioms Gap.Recover.norm_eq
#print axioms Gap.Recover.invertible
#print axioms Gap.Recover.quotient
#print axioms Gap.Recover.assemble_eval
#print axioms Gap.Recover.interpolate
#print axioms Gap.Recover.remainder
#print axioms Gap.Recover.checked
#print axioms Gap.Recover.inverse
