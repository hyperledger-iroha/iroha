import Std

/-!
Formal ascending coefficients. A cubic, a quadratic and a sextic have
degree at most 3, 2 and 6 respectively, allowing leading zeros.
The reconstruction theorem compares coefficient vectors directly.
-/
namespace Residue
open Lean.Grind

structure Cubic (F : Type u) where
  a0 : F
  a1 : F
  a2 : F
  a3 : F

structure Quadratic (F : Type u) where
  q0 : F
  q1 : F
  q2 : F

structure Sextic (F : Type u) where
  c0 : F
  c1 : F
  c2 : F
  c3 : F
  c4 : F
  c5 : F
  c6 : F

variable {F : Type u} [CommRing F]

def reverse (b : Cubic F) : Cubic F := ⟨b.a3, b.a2, b.a1, b.a0⟩

def dot (a b : Cubic F) : F :=
  a.a0*b.a0 + a.a1*b.a1 + a.a2*b.a2 + a.a3*b.a3

def mul (a b : Cubic F) : Sextic F :=
  ⟨a.a0*b.a0,
   a.a0*b.a1 + a.a1*b.a0,
   a.a0*b.a2 + a.a1*b.a1 + a.a2*b.a0,
   a.a0*b.a3 + a.a1*b.a2 + a.a2*b.a1 + a.a3*b.a0,
   a.a1*b.a3 + a.a2*b.a2 + a.a3*b.a1,
   a.a2*b.a3 + a.a3*b.a2,
   a.a3*b.a3⟩

def high (c : Sextic F) : Quadratic F := ⟨c.c4, c.c5, c.c6⟩

def remainder (z : F) (c : Sextic F) : Cubic F :=
  ⟨c.c0 + z*c.c4, c.c1 + z*c.c5, c.c2 + z*c.c6, c.c3⟩

/-- Coefficients of R + (X⁴ - z)Q. -/
def compose (z : F) (r : Cubic F) (q : Quadratic F) : Sextic F :=
  ⟨r.a0 - z*q.q0, r.a1 - z*q.q1, r.a2 - z*q.q2, r.a3, q.q0, q.q1, q.q2⟩

theorem reconstruct (z : F) (c : Sextic F) :
    compose z (remainder z c) (high c) = c := by
  cases c
  simp only [compose, remainder, high, AddCommGroup.add_sub_cancel]

theorem unique (z : F) (r : Cubic F) (q : Quadratic F) :
    remainder z (compose z r q) = r ∧ high (compose z r q) = q := by
  cases r
  cases q
  simp only [compose, remainder, high, AddCommGroup.sub_add_cancel, and_self]

/-- Reversing the second factor places the four equal-index products
in degree three. Reduction cannot contribute a term of degree seven. -/
theorem coefficient_three (z : F) (a b : Cubic F) :
    (remainder z (mul a (reverse b))).a3 = dot a b := rfl

def Cubic.eval (a : Cubic F) (x : F) :=
  a.a0 + x*a.a1 + x^2*a.a2 + x^3*a.a3

def Quadratic.eval (q : Quadratic F) (x : F) := q.q0 + x*q.q1 + x^2*q.q2

def Sextic.eval (c : Sextic F) (x : F) :=
  c.c0 + x*c.c1 + x^2*c.c2 + x^3*c.c3 + x^4*c.c4 + x^5*c.c5 + x^6*c.c6

theorem mul_eval (a b : Cubic F) (x : F) :
    (mul a b).eval x = a.eval x * b.eval x := by
  simp only [mul, Sextic.eval, Cubic.eval]
  grind

theorem compose_eval (z x : F) (r : Cubic F) (q : Quadratic F) :
    (compose z r q).eval x = r.eval x + (x^4-z)*q.eval x := by
  simp only [compose, Sextic.eval, Cubic.eval, Quadratic.eval]
  grind

theorem divmod_eval (z x : F) (c : Sextic F) :
    c.eval x = (remainder z c).eval x + (x^4-z)*(high c).eval x := by
  rw [← compose_eval, reconstruct]

theorem product_identity (z x : F) (a b : Cubic F) :
    a.eval x * (reverse b).eval x = (remainder z (mul a (reverse b))).eval x
      + (x^4-z)*(high (mul a (reverse b))).eval x := by
  rw [← mul_eval, divmod_eval z x]

def add (c d : Sextic F) : Sextic F :=
  ⟨c.c0+d.c0, c.c1+d.c1, c.c2+d.c2, c.c3+d.c3,
   c.c4+d.c4, c.c5+d.c5, c.c6+d.c6⟩

abbrev Groups (F : Type u) := List (Cubic F × Cubic F)

def products : Groups F → Sextic F
  | [] => ⟨0,0,0,0,0,0,0⟩
  | (a,b) :: gs => add (mul a (reverse b)) (products gs)

def claims : Groups F → F
  | [] => 0
  | (a,b) :: gs => dot a b + claims gs

def evaluations (x : F) : Groups F → F
  | [] => 0
  | (a,b) :: gs => a.eval x * (reverse b).eval x + evaluations x gs

theorem group_eval (x : F) (gs : Groups F) :
    (products gs).eval x = evaluations x gs := by
  have add_eval (c d : Sextic F) : (add c d).eval x = c.eval x + d.eval x := by
    simp only [Sextic.eval, add]
    grind
  induction gs with
  | nil =>
    simp only [products, Sextic.eval, evaluations]
    grind
  | cons p gs ih =>
    rcases p with ⟨a,b⟩
    rw [products, add_eval, mul_eval, ih, evaluations]

theorem group_coefficient (z : F) (gs : Groups F) :
    (remainder z (products gs)).a3 = claims gs := by
  induction gs with
  | nil => rfl
  | cons p gs ih =>
    rcases p with ⟨a,b⟩
    change dot a b + (remainder z (products gs)).a3 = dot a b + claims gs
    rw [ih]

/-- Reduce local and shifted products at their own points. -/
theorem two_points (z w x : F) (localGroups shiftedGroups : Groups F) :
    let a := products localGroups
    let b := products shiftedGroups
    (remainder z a).a3 + (remainder w b).a3 = claims localGroups + claims shiftedGroups ∧
    evaluations x localGroups + evaluations x shiftedGroups =
      (remainder z a).eval x + (remainder w b).eval x
      + (x^4-z)*(high a).eval x + (x^4-w)*(high b).eval x := by
  dsimp only
  constructor
  · rw [group_coefficient, group_coefficient]
  · rw [← group_eval, ← group_eval, divmod_eval z x (products localGroups),
        divmod_eval w x (products shiftedGroups)]
    grind

/-- The pre-reduction lane polynomials may have any finite length.
Lists are in ascending coefficient order. -/
def horner (x : F) : List F → F
  | [] => 0
  | a :: as => a + x * horner x as

def divided (x z : F) : List F → F
  | [] => 0
  | _ :: as => horner z as + x * divided x z as

theorem lane_identity (x z : F) (p : List F) :
    horner x p = horner z p + (x-z)*divided x z p := by
  induction p with
  | nil => simp only [horner, divided]; grind
  | cons a as ih =>
    simp only [horner, divided, ih]
    grind

def lanes (p : Cubic (List F)) (f : List F → F) : Cubic F :=
  ⟨f p.a0, f p.a1, f p.a2, f p.a3⟩

/-- The actual interleaving is A(X) = ∑ Xⁱ pᵢ(X⁴), for i from 0 to 3. -/
theorem interleaving (z x : F) (p : Cubic (List F)) :
    (lanes p (horner (x^4))).eval x =
      (lanes p (horner z)).eval x + (x^4-z)*(lanes p (divided (x^4) z)).eval x := by
  simp only [lanes, Cubic.eval]
  rw [lane_identity (x^4) z p.a0, lane_identity (x^4) z p.a1,
      lane_identity (x^4) z p.a2, lane_identity (x^4) z p.a3]
  grind

theorem packed_product (z x : F) (p : Cubic (List F)) (b : Cubic F) :
    let a := lanes p (horner z)
    let c := mul a (reverse b)
    (remainder z c).a3 = dot a b ∧
    (lanes p (horner (x^4))).eval x * (reverse b).eval x =
      (remainder z c).eval x + (x^4-z) *
        ((high c).eval x + (lanes p (divided (x^4) z)).eval x * (reverse b).eval x) := by
  dsimp only
  constructor
  · exact coefficient_three _ _ _
  · have distrib (s t u : F) : (s + t)*u = s*u + t*u := by grind
    rw [interleaving z x p, distrib, product_identity z x]
    grind

end Residue
