import Std

/-!
Simultaneous degree-below-four interpolation over the base field.
Pairs represent the basis (1,u) with u²=d. Only the indicated inverses
are needed. In particular no field structure on pairs is postulated.
-/
namespace RankTwo.Lift
open Lean.Grind
variable {K : Type u} [Field K]

abbrev Coord (K : Type u) := K × K
abbrev Four (K : Type u) := K × K × K × K

def add (x y : Coord K) := (x.1+y.1, x.2+y.2)
def sub (x y : Coord K) := (x.1-y.1, x.2-y.2)
def mul (d : K) (x y : Coord K) := (x.1*y.1 + d*x.2*y.2, x.1*y.2 + x.2*y.1)
def norm (d : K) (x : Coord K) := x.1*x.1 - d*x.2*x.2
def negTrace (x : Coord K) := -(x.1+x.1)

/-- Division by h uses its conjugate and one base-field inverse. -/
def divBy (d : K) (v h : Coord K) :=
  ((v.1*h.1-d*v.2*h.2)/(norm d h), (v.2*h.1-v.1*h.2)/(norm d h))

theorem exactDiv (d : K) (v h : Coord K) (nz : norm d h ≠ 0) :
    mul d h (divBy d v h) = v := by
  have unit : norm d h*(norm d h)⁻¹ = 1 := by grind
  apply Prod.ext <;> simp only [mul,divBy,norm] at * <;> grind

/-- The base coefficients for a linear polynomial with prescribed value at x. -/
def line (x y : Coord K) :=
  let slope := y.2/x.2
  (y.1 - slope*x.1, slope)

def value (p x : Coord K) := (p.1+p.2*x.1, p.2*x.2)

theorem through (x y : Coord K) (nz : x.2 ≠ 0) : value (line x y) x = y := by
  have unit : x.2*x.2⁻¹ = 1 := by grind
  apply Prod.ext <;> simp only [line,value] <;> grind

/-- N_z(X) = X² − Tr(z)X + Norm(z). -/
def factor (d : K) (z x : Coord K) :=
  add (value (norm d z, negTrace z) x) (mul d x x)

theorem vanishes (d : K) (z : Coord K) : factor d z z = (0,0) := by
  simp only [factor,value,norm,negTrace,add,mul,Prod.mk.injEq]
  constructor <;> grind

/-- Coefficients in ascending order, identical to the four output words of lift_pair. -/
def assemble (d : K) (z p q : Coord K) : Four K :=
  (p.1 + q.1*norm d z,
   p.2 + q.1*negTrace z + q.2*norm d z,
   q.1 + q.2*negTrace z,
   q.2)

/-- Ordinary Horner evaluation of four base-field words at an extension point. -/
def evaluate (d : K) (p : Four K) (x : Coord K) :=
  add (p.1,0) (mul d (add (p.2.1,0) (mul d (value p.2.2 x) x)) x)

theorem expand (d : K) (z p q x : Coord K) :
    evaluate d (assemble d z p q) x =
      add (value p x) (mul d (factor d z x) (value q x)) := by
  simp only [evaluate,assemble,add,mul,value,factor,Prod.mk.injEq]
  constructor <;> grind

def liftPair (d : K) (z u y w : Coord K) : Four K :=
  let p := line z y
  let q := line u (divBy d (sub w (value p u)) (factor d z u))
  assemble d z p q

/-- No denominators besides the two imaginary parts and the norm of
    the first quadratic factor at the second point are required. -/
theorem interpolate (d : K) (z u y w : Coord K)
    (hz : z.2 ≠ 0) (hu : u.2 ≠ 0) (separate : norm d (factor d z u) ≠ 0) :
    let p := liftPair d z u y w
    evaluate d p z = y ∧ evaluate d p u = w := by
  dsimp only [liftPair]
  constructor
  · rw [expand,vanishes,through z y hz]
    apply Prod.ext <;> simp only [add,mul] <;> grind
  · rw [expand,through u _ hu,exactDiv _ _ _ separate]
    apply Prod.ext <;> simp only [add,sub] <;> grind

#print axioms exactDiv
#print axioms through
#print axioms vanishes
#print axioms expand
#print axioms interpolate
end RankTwo.Lift
