import Std

/-!
Correctness of the monic quartic reduction in orbit.rs. Coefficients
are in E and evaluated in K, where z² = ω. The lists run from constant
term to highest coefficient. The Rust reverse fold is modeled literally.
The quotient is a mathematical witness only. These theorems do not
authenticate any input row or prove consistency with a commitment.
-/
namespace Gap.Common
open Lean.Grind
variable {E K : Type} [Field E] [Field K]

/-- The two embeddings of a quadratic extension have opposite values
on z. Evaluation preservation needs only the first six fields. -/
structure Extension (E K : Type) [Field E] [Field K] where
  up : E → K
  add : ∀ x y, up (x+y) = up x + up y
  mul : ∀ x y, up (x*y) = up x * up y
  w : E
  z : K
  sq : z*z = up w
  inject : Function.Injective up
  bar : K → K
  bar_add : ∀ x y, bar (x+y) = bar x + bar y
  bar_mul : ∀ x y, bar (x*y) = bar x * bar y
  fixes : ∀ x, bar (up x) = up x
  flips : bar z = -z
  sep : z ≠ -z

variable (e : Extension E K)

theorem Extension.zero : e.up 0 = 0 := by
  have h := e.add 0 0
  rw [show (0:E)+0=0 by grind] at h
  grind

theorem Extension.sub (x y : E) : e.up (x-y) = e.up x - e.up y := by
  have h := e.add (x-y) y
  have eq : x-y+y = x := by grind
  rw [eq] at h
  grind

theorem Extension.neg (x : E) : e.up (-x) = -e.up x := by
  have eq : -x = 0-x := by grind
  rw [eq,e.sub,e.zero]
  grind

abbrev Row (A : Type) := (A × A) × (A × A)

/-- Four lower coefficients of the monic modulus. -/
def modulus (u v a b : E) : Row E :=
  let s := -(u+v)
  let p := u*v
  let d := -(a+a)
  let r := a*a-e.w*b*b
  ((p*r,s*r+p*d),(p+s*d+r,s+d))

def eval (c : Row E) (x : K) :=
  e.up c.1.1 + x*(e.up c.1.2 + x*(e.up c.2.1 + x*e.up c.2.2))

def monic (m : Row E) (x : K) := eval e m x + x*x*x*x

def point (a b : E) := e.up a + e.z*e.up b

def conjugate (a b : E) := e.up a - e.z*e.up b

theorem factor (u v a b : E) (x : K) :
    monic e (modulus e u v a b) x =
      (x-e.up u)*(x-e.up v)*(x-point e a b)*(x-conjugate e a b) := by
  simp only [monic,modulus,eval,point,conjugate,e.add,e.mul,e.sub,e.neg]
  have := e.sq
  grind

def step (m c : Row E) (x : E) : Row E :=
  let d := c.2.2
  ((x-d*m.1.1,c.1.1-d*m.1.2),(c.1.2-d*m.2.1,c.2.1-d*m.2.2))

def reduceRow (m : Row E) (r : List E) : Row E :=
  r.reverse.foldl (step m) ((0,0),(0,0))

def readRow (r : List E) (t : K) : K :=
  r.reverse.foldl (fun a x => a*t+e.up x) 0

theorem step_eval (m c : Row E) (x : E) (t : K) :
    eval e (step m c x) t = eval e c t * t + e.up x - e.up c.2.2 * monic e m t := by
  simp only [monic,eval,step,e.sub,e.mul]
  grind

/-- The high coefficient removed at each step contributes one
coefficient to the quotient, also in increasing order. -/
def quotient (m : Row E) : List E → List E
  | [] => []
  | _::xs => (reduceRow m xs).2.2 :: quotient m xs

theorem reduce_cons (m : Row E) (x : E) (xs : List E) :
    reduceRow m (x::xs) = step m (reduceRow m xs) x := by
  simp [reduceRow]

theorem read_cons (x : E) (xs : List E) (t : K) :
    readRow e (x::xs) t = readRow e xs t * t + e.up x := by
  simp [readRow]

theorem division (m : Row E) (row : List E) (t : K) :
    readRow e row t =
      eval e (reduceRow m row) t + monic e m t * readRow e (quotient m row) t := by
  induction row with
  | nil =>
    simp only [readRow,reduceRow,eval,quotient,List.reverse_nil,List.foldl_nil,e.zero]
    grind
  | cons x xs ih =>
    rw [read_cons,reduce_cons,step_eval,quotient,read_cons,ih]
    grind

theorem at_root (m : Row E) (r : List E) (t : K) (h : monic e m t = 0) :
    eval e (reduceRow m r) t = readRow e r t := by
  rw [division e m r t,h]
  grind

/-- A single four-word remainder preserves all four evaluations,
including the conjugate of the third point. -/
theorem common (u v a b : E) (row : List E) :
    let c := reduceRow (modulus e u v a b) row
    eval e c (e.up u) = readRow e row (e.up u) ∧
    eval e c (e.up v) = readRow e row (e.up v) ∧
    eval e c (point e a b) = readRow e row (point e a b) ∧
    eval e c (conjugate e a b) = readRow e row (conjugate e a b) := by
  dsimp only
  refine ⟨?_,?_,?_,?_⟩ <;> apply at_root <;> rw [factor] <;> grind

private theorem cancel {x y : K} (hx : x ≠ 0) (h : x*y = 0) : y = 0 := by
  have := Field.mul_inv_cancel hx
  grind

/-- Quadratic conjugation fixes each embedded coefficient. -/
theorem bar_point (a b : E) : e.bar (point e a b) = conjugate e a b := by
  simp only [point,conjugate,e.bar_add,e.bar_mul,e.fixes,e.flips]
  grind

theorem bar_conjugate (a b : E) : e.bar (conjugate e a b) = point e a b := by
  have h : conjugate e a b = point e a (-b) := by
    simp only [point,conjugate,e.neg]
    grind
  rw [h,bar_point]
  simp only [conjugate,point,e.neg]
  grind

theorem bar_eval (a b : E) (p : Row E) :
    e.bar (eval e p (point e a b)) = eval e p (conjugate e a b) := by
  simp only [eval,e.bar_add,e.bar_mul,e.fixes,bar_point]

theorem distinct (u v a b : E) (diff : u ≠ v) (high : b ≠ 0) :
    let s := point e a b
    let t := conjugate e a b
    e.up u ≠ e.up v ∧ e.up u ≠ s ∧ e.up u ≠ t ∧
    e.up v ≠ s ∧ e.up v ≠ t ∧ s ≠ t := by
  have h : point e a b ≠ conjugate e a b := by
    intro eq
    have hn : e.up b ≠ 0 := by
      intro hz
      exact high (e.inject (hz.trans e.zero.symm))
    unfold point conjugate at eq
    have := cancel hn (show e.up b*(e.z - -e.z) = 0 by grind)
    exact e.sep (by grind)
  have outside (x : E) : e.up x ≠ point e a b := by
    intro eq
    have he := congrArg e.bar eq
    rw [e.fixes,bar_point] at he
    exact h (eq.symm.trans he)
  have other (x : E) : e.up x ≠ conjugate e a b := by
    intro eq
    have he := congrArg e.bar eq
    rw [e.fixes,bar_conjugate] at he
    exact outside x he
  exact ⟨fun eq => diff (e.inject eq),outside u,other u,outside v,other v,h⟩

private theorem agree (p q : Row E) {a b c d : K}
    (ab : a ≠ b) (ac : a ≠ c) (ad : a ≠ d) (bc : b ≠ c) (bd : b ≠ d) (cd : c ≠ d)
    (ha : eval e p a = eval e q a) (hb : eval e p b = eval e q b)
    (hc : eval e p c = eval e q c) (hd : eval e p d = eval e q d) : p = q := by
  let b₁ := e.up p.1.2 - e.up q.1.2
  let b₂ := e.up p.2.1 - e.up q.2.1
  let b₃ := e.up p.2.2 - e.up q.2.2
  let first := fun x => b₁ + (a+x)*b₂ + (a*a+a*x+x*x)*b₃
  have slope (x : K) (h : a ≠ x) (hx : eval e p x = eval e q x) : first x = 0 := by
    apply cancel (show a-x ≠ 0 by grind)
    dsimp only [first,b₁,b₂,b₃]
    unfold eval at ha hx
    grind
  have sb := slope b ab hb
  have next (x : K) (h : b ≠ x) (hx : first x = 0) : b₂ + (a+b+x)*b₃ = 0 := by
    apply cancel (show b-x ≠ 0 by grind)
    dsimp only [first] at sb hx
    grind
  have sc := next c bc (slope c ac hc)
  have sd := next d bd (slope d ad hd)
  have h₃ := cancel (show c-d ≠ 0 by grind) (show (c-d)*b₃ = 0 by grind)
  have h₂ : b₂ = 0 := by grind
  have h₁ : b₁ = 0 := by dsimp only [first] at sb; grind
  dsimp only [b₁,b₂,b₃] at h₁ h₂ h₃
  unfold eval at ha
  apply Prod.ext <;> apply Prod.ext <;> apply e.inject <;> grind

/-- Two distinct embedded endpoints and one point outside their field
determine an E-coefficient cubic. The fourth value follows by conjugation. -/
theorem unique (u v a b : E) (diff : u ≠ v) (high : b ≠ 0)
    (row : List E) (c : Row E)
    (hu : eval e c (e.up u) = readRow e row (e.up u))
    (hv : eval e c (e.up v) = readRow e row (e.up v))
    (ht : eval e c (point e a b) = readRow e row (point e a b)) :
    c = reduceRow (modulus e u v a b) row := by
  obtain ⟨ab,ac,ad,bc,bd,cd⟩ := distinct e u v a b diff high
  obtain ⟨h₁,h₂,h₃,_⟩ := common e u v a b row
  have eq := ht.trans h₃.symm
  refine agree e _ _ ab ac ad bc bd cd (hu.trans h₁.symm) (hv.trans h₂.symm) eq ?_
  simpa only [bar_eval] using congrArg e.bar eq

end Gap.Common

#print axioms Gap.Common.factor
#print axioms Gap.Common.step_eval
#print axioms Gap.Common.division
#print axioms Gap.Common.common
#print axioms Gap.Common.distinct
#print axioms Gap.Common.unique
