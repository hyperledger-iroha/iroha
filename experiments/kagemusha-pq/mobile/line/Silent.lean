import PowerLine
/-!
A correction (X-z)(X-b)·U(X⁴) vanishes identically under the degree-n
substitution. This file proves equality of every coefficient, including
the constant, as opposed to a test at a single challenge.
-/
namespace RankTwo.Coupled
open Lean.Grind Setup RankTwo.Rows
variable {K : Type u} [Field K]

theorem plus_coeff (k : Nat) (p q : List K) :
    coeff (addPoly p q) k = coeff p k + coeff q k := by
  induction p generalizing k q with
  | nil => simp only [addPoly,coeff,List.getElem?_nil,Option.getD_none]; grind
  | cons a p ih =>
    cases q with
    | nil => simp only [addPoly,coeff,List.getElem?_nil,Option.getD_none]; grind
    | cons b q =>
      cases k with
      | zero => rfl
      | succ k => exact ih k q

theorem times_coeff (k : Nat) (a : K) (p : List K) :
    coeff (scalePoly a p) k = a*coeff p k := by
  unfold scalePoly coeff
  simp only [List.getElem?_map]
  cases p[k]? <;> simp only [Option.map,Option.getD] <;> grind

def c (n k : Nat) (z b : K) (p : Table K n) := coeff (lineCoeffs n p z b) k

def face {n : Nat} (p : Table K (n+1)) (d : Bool) : Table K n := fun x => p (d,x)

theorem c0 (n : Nat) (z b : K) (p : Table K (n+1)) :
    c (n+1) 0 z b p =
       c n 0 (z*z) (b*b) (face p false) + z*c n 0 (z*z) (b*b) (face p true) := by
  unfold face
  simp only [c,lineCoeffs,plus_coeff,times_coeff]
  rw [show ∀ q : List K, coeff (0::q) 0 = 0 from fun _ => rfl]
  grind

theorem cs (n k : Nat) (z b : K) (p : Table K (n+1)) :
    c (n+1) (k+1) z b p =
       c n (k+1) (z*z) (b*b) (face p false) + z*c n (k+1) (z*z) (b*b) (face p true) +
         (b-z)*c n k (z*z) (b*b) (face p true) := by
  unfold face
  simp only [c,lineCoeffs,plus_coeff,times_coeff]
  rw [show ∀ q : List K, coeff (0::q) (k+1) = coeff q k from fun _ => rfl, times_coeff]

theorem c_linear (n k : Nat) (z b a : K) (p q : Table K n) :
    c n k z b (fun x => p x + a * q x) = c n k z b p + a * c n k z b q := by
  induction n generalizing k z b with
  | zero =>
    cases k with
    | zero => rfl
    | succ k => simp only [c,lineCoeffs,coeff,List.getElem?_cons_succ,
        List.getElem?_nil,Option.getD_none]; grind
  | succ n ih =>
    have e (d : Bool) : face (fun x => p x + a*q x) d =
        (fun x => face p d x + a*face q d x) := rfl
    cases k with
    | zero => simp only [c0,e,ih]; grind
    | succ k => simp only [cs,e,ih]; grind

/-- Multiply any tail U(X⁴) by X²−(z+b)X+zb and add to p. -/
def adjust (n : Nat) (p : Table K (n+2)) (z b : K) (u : Table K n) :
    Table K (n+2)
  | (false,false,x) => p (false,false,x) + z*b*u x
  | (true,false,x) => p (true,false,x) + (-(z+b))*u x
  | (false,true,x) => p (false,true,x) + 1*u x
  | (true,true,x) => p (true,true,x)

theorem silent (n k : Nat) (p : Table K (n+2)) (z b : K) (u : Table K n) :
    c (n+2) k z b (adjust n p z b u) = c (n+2) k z b p := by
  have e0 : face (face (adjust n p z b u) false) false =
       (fun x => face (face p false) false x + z*b*u x) := rfl
  have e1 : face (face (adjust n p z b u) true) false =
       (fun x => face (face p true) false x + (-(z+b))*u x) := rfl
  have e2 : face (face (adjust n p z b u) false) true =
       (fun x => face (face p false) true x + 1*u x) := rfl
  have e3 : face (face (adjust n p z b u) true) true =
       face (face p true) true := rfl
  cases k with
  | zero => simp only [c0,e0,e1,e2,e3,c_linear]; grind
  | succ k =>
    cases k with
    | zero => simp only [c0,cs,e0,e1,e2,e3,c_linear]; grind
    | succ k => simp only [cs,e0,e1,e2,e3,c_linear]; grind

#print axioms plus_coeff
#print axioms times_coeff
#print axioms c_linear
#print axioms silent
end RankTwo.Coupled
