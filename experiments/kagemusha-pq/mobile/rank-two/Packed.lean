import RankTwo

/-!
Packed polynomials as finite lists in ascending degree order. The four
entries of rem4 are the coefficients modulo X^4-t. No fourth roots are
needed. A polynomial equality between lists is an equality of all
coefficients, with harmless trailing zeros handled by normalizing terms.
-/
namespace RankTwo.Packed
open Lean.Grind
variable {K : Type u} [Field K]

structure Four (K : Type u) where
  c0 : K
  c1 : K
  c2 : K
  c3 : K

def plus (a b : Four K) : Four K := ⟨a.c0+b.c0, a.c1+b.c1, a.c2+b.c2, a.c3+b.c3⟩
def scale (w : K) (a : Four K) : Four K := ⟨w*a.c0,w*a.c1,w*a.c2,w*a.c3⟩
def rem4 (t : K) : List K → Four K
  | [] => ⟨0,0,0,0⟩
  | a :: p =>
    let b := rem4 t p
    ⟨a+t*b.c3,b.c0,b.c1,b.c2⟩

def add : List K → List K → List K
  | [], q => q
  | x::p, [] => x::p
  | x::p, y::q => (x+y)::add p q

def smul (w : K) (p : List K) := p.map (fun x => w*x)

theorem rem_add (t : K) (p q : List K) :
    rem4 t (add p q) = plus (rem4 t p) (rem4 t q) := by
  induction p generalizing q with
  | nil => simp only [add,rem4,plus]; cases rem4 t q; congr 1 <;> grind
  | cons a p ih =>
    cases q with
    | nil => simp only [add,rem4,plus]; congr 1 <;> grind
    | cons b q => simp only [add,rem4,ih,plus]; congr 1 <;> grind

theorem rem_smul (t w : K) (p : List K) :
    rem4 t (smul w p) = scale w (rem4 t p) := by
  unfold smul
  induction p with
  | nil => simp only [List.map,rem4,scale]; grind
  | cons a p ih => simp only [List.map,rem4,ih,scale]; congr 1 <;> grind

def eval (t : K) : List K → K
  | [] => 0
  | a::p => a+t*eval t p

/-- Coefficients of f(X^4). -/
def lift4 : List K → List K
  | [] => []
  | x::p => x::0::0::0::lift4 p

theorem rem_lift (t : K) (p : List K) :
    rem4 t (lift4 p) = ⟨eval t p,0,0,0⟩ := by
  induction p with
  | nil => rfl
  | cons a p ih => simp only [lift4,rem4,ih,eval]; congr 1 <;> grind

def pack (m f g h : List K) :=
  add (lift4 m) (add (0::lift4 f) (add (0::0::lift4 g) (0::0::0::lift4 h)))

theorem rem_pack (t : K) (m f g h : List K) :
    rem4 t (pack m f g h) = ⟨eval t m,eval t f,eval t g,eval t h⟩ := by
  simp only [pack,rem_add,rem4,rem_lift,plus]
  congr 1 <;> grind

/-- Multiply P(X) by a X² + b X + c. -/
def weight (a b c : K) (p : List K) :=
  add (smul a (0::0::p)) (add (smul b (0::p)) (smul c p))

theorem rem_weight (t a b c : K) (p : List K) :
    (rem4 t (weight a b c p)).c3 =
      a * (rem4 t p).c1 + (b * (rem4 t p).c2 + c * (rem4 t p).c3) := by
  simp only [weight,rem_add,rem_smul,rem4,plus,scale]

/-- No part of the lane-zero polynomial contributes to the projection. -/
theorem lane (t a b c : K) (m f g h : List K) :
    (rem4 t (weight a b c (pack m f g h))).c3 =
      a * eval t f + (b * eval t g + c * eval t h) := by
  rw [rem_weight, rem_pack]

/-- Multiply by the factor X^4 - a. -/
def factor (a : K) (p : List K) := add (0::0::0::0::p) (smul (-a) p)

theorem rem_factor (t a : K) (p : List K) :
    (rem4 t (factor a p)).c3 = (t-a) * (rem4 t p).c3 := by
  simp only [factor,rem_add,rem_smul,rem4,plus,scale]
  grind

/-- Equality of polynomial lists up to trailing zeros. -/
inductive EqPoly (K : Type u) [Field K] : List K → List K → Prop where
  | same (p : List K) : EqPoly K p p
  | pad (p : List K) : EqPoly K p (p ++ [0])
  | flip {p q : List K} : EqPoly K p q → EqPoly K q p
  | chain {p q r : List K} : EqPoly K p q → EqPoly K q r → EqPoly K p r

theorem rem_pad (t : K) (p : List K) : rem4 t (p ++ [0]) = rem4 t p := by
  induction p with
  | nil => simp only [List.nil_append,rem4]; congr 1 <;> grind
  | cons a p ih => simp only [List.cons_append,rem4,ih]

theorem rem_eq (t : K) {p q : List K} (h : EqPoly K p q) : rem4 t p = rem4 t q := by
  induction h with
  | same => rfl
  | pad => exact (rem_pad t _).symm
  | flip _ ih => exact ih.symm
  | chain _ _ ih jh => exact ih.trans jh

/-- A quotient certificate at both factors determines the cubic
    projection at either point. The order of the two factors is fixed. -/
theorem project (a b t : K) (c q : List K) (r s : Four K) (ht : t = a ∨ t = b)
    (h : EqPoly K c (add (factor a (factor b q))
      [r.c0,r.c1,r.c2,r.c3,s.c0,s.c1,s.c2,s.c3])) :
    (rem4 t c).c3 = r.c3 + t*s.c3 := by
  rw [rem_eq t h, rem_add]
  simp only [plus,rem_factor,rem4]
  grind

#print axioms rem_add
#print axioms rem_smul
#print axioms rem_lift
#print axioms rem_pack
#print axioms rem_weight
#print axioms lane
#print axioms rem_factor
#print axioms rem_pad
#print axioms rem_eq
#print axioms project
end RankTwo.Packed
