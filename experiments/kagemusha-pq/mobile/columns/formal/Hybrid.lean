import Centered
import Kernel

/-!
Hybrid over any number of columns. A single matrix is sampled outside
the product. Only the column randomizers factor given that matrix.
-/
namespace Counting
variable {A I Y Z : Type}

theorem productStep (f g u v : Int) (ng : 0 ≤ g) (nu : 0 ≤ u) :
    mag (f*g - u*v) ≤ mag (f-u)*g + u*mag (g-v) := by
  have eq : f*g - u*v = (f-u)*g + (g-v)*u := by grind
  rw [eq,Int.mul_comm u (mag _),←magScale _ g ng,←magScale _ u nu]
  exact magAdd _ _

theorem productBound (ys : List Y) (zs : List Z) (f u : Y → Int) (g v : Z → Int)
    (ng : ∀ z, 0 ≤ g z) (nu : ∀ y, 0 ≤ u y) :
    sum ys (fun y => sum zs (fun z => mag (f y*g z-u y*v z))) ≤
      sum zs g * dist ys f u + sum ys u * dist zs g v := by
  calc
    _ ≤ sum ys (fun y => sum zs (fun z =>
        mag (f y-u y) * g z + u y * mag (g z-v z))) :=
      mono ys fun y => mono zs fun z => productStep _ _ _ _ (ng z) (nu y)
    _ = _ := by
      unfold dist
      simp only [add,scale,scaleRight]
      grind

def vectors (ys : List Y) : List I → List (List Y)
  | [] => [[]]
  | _::is => cross ys (vectors ys is) List.cons

def tensor (w : I → Y → Int) : List I → List Y → Int
  | [],_ => 1
  | _::_,[] => 0
  | i::is,y::rest => w i y * tensor w is rest

theorem tensorNN (w : I → Y → Int) (nn : ∀ i y, 0 ≤ w i y) (is : List I) (l : List Y) :
    0 ≤ tensor w is l := by
  induction is generalizing l with
  | nil => exact (show (0 : Int) ≤ 1 by decide)
  | cons i is ih =>
    cases l with
    | nil => exact Int.le_refl 0
    | cons y rest => exact Int.mul_nonneg (nn i y) (ih rest)

theorem tensorTotal (ys : List Y) (w : I → Y → Int) (d : Int)
    (h : ∀ i, sum ys (w i) = d) (is : List I) :
    sum (vectors ys is) (tensor w is) = d^is.length := by
  induction is with
  | nil => simp [vectors,tensor,sum]
  | cons i is ih =>
    rw [vectors,product]
    simp only [tensor,scale,scaleRight,ih,h,List.length_cons,Int.pow_succ]
    grind

theorem tensorBound (ys : List Y) (w u : I → Y → Int) (d : Int)
    (hw : ∀ i, sum ys (w i) = d) (hu : ∀ i, sum ys (u i) = d)
    (nw : ∀ i y, 0 ≤ w i y) (nu : ∀ i y, 0 ≤ u i y) (i : I) (is : List I) :
    dist (vectors ys (i::is)) (tensor w (i::is)) (tensor u (i::is)) ≤
      d^is.length * dist ys (w i) (u i) + d * dist (vectors ys is) (tensor w is) (tensor u is) := by
  have h := productBound ys (vectors ys is) (w i) (u i) (tensor w is) (tensor u is)
    (tensorNN w nw is) (nu i)
  rw [tensorTotal ys w d hw is,hu] at h
  unfold dist
  rw [vectors,product]
  exact h

variable {mat : List A} {ys : List Y} {n : Int}
variable (h : I → Family mat ys n)

def wc (a : A) (i : I) := weighted (h i) a

def gap (is : List I) (a : A) :=
  dist (vectors ys is) (tensor (wc h a) is) (tensor (fun _ _ => n) is)

theorem recurse (nn : 0 ≤ n) (i : I) (is : List I) :
    sum mat (gap h (i::is)) ≤
      (size ys*n)^is.length * sum mat (fun a => dist ys (weighted (h i) a) (fun _ => n))
      + (size ys*n) * sum mat (gap h is) := by
  rw [←scale,←scale,←add]
  apply mono
  intro a
  exact tensorBound ys (wc h a) (fun _ _ => n) (size ys*n)
    (fun j => weightTotal (h j) a) (fun _ => const ys n)
    (fun j y => weightNN (h j) a y) (fun _ _ => nn) i is

theorem hybrid (nn : 0 ≤ n) (R : Int) (rr : 0 ≤ R)
    (ratio : R*R*(size ys-1) ≤ n) (is : List I) :
    R * sum mat (gap h is) ≤ size is * (size mat * (size ys*n)^is.length) := by
  induction is with
  | nil =>
    have z : gap h [] = fun _ => 0 := by funext a; rfl
    rw [z,const]
    simp [size]
  | cons i is ih =>
    have d := Int.mul_nonneg (sizeNN ys) nn
    have a := Int.mul_le_mul_of_nonneg_left (recurse h nn i is) rr
    have b := Int.mul_le_mul_of_nonneg_left (perColumn (h i) R nn ratio)
      (show 0 ≤ (size ys*n)^is.length from Int.pow_nonneg d)
    have c := Int.mul_le_mul_of_nonneg_left ih d
    have sz : size (i::is) = size is + 1 := by simp [size]
    rw [sz,List.length_cons,Int.pow_succ]
    grind

/-- The flattened public prefix includes the matrix itself. -/
def prefixes (mat : List A) (ys : List Y) (is : List I) :=
  cross mat (vectors ys is) Prod.mk

def real (is : List I) (p : A × List Y) := tensor (wc h p.1) is p.2
def ideal (n : Int) (is : List I) (p : A × List Y) := tensor (fun _ _ => n) is p.2
def denom (mat : List A) (ys : List Y) (n : Int) (is : List I) :=
  size mat * (size ys*n)^is.length

theorem prefixTotal (is : List I) :
    sum (prefixes mat ys is) (real h is) = denom mat ys n is ∧
    sum (prefixes mat ys is) (ideal n is) = denom mat ys n is := by
  constructor
  · unfold prefixes real denom
    rw [product,←const]
    apply cong
    intro a
    exact tensorTotal ys (wc h a) (size ys*n) (fun j => weightTotal (h j) a) is
  · unfold prefixes ideal denom
    rw [product,←const]
    apply cong
    intro _
    exact tensorTotal ys (fun _ _ => n) (size ys*n) (fun _ => const ys n) is

theorem prefixBound (nn : 0 ≤ n) (R : Int) (rr : 0 ≤ R)
    (ratio : R*R*(size ys-1) ≤ n) (is : List I) :
    R * dist (prefixes mat ys is) (real h is) (ideal n is) ≤ size is * denom mat ys n is := by
  unfold prefixes dist
  rw [product]
  exact hybrid h nn R rr ratio is

#print axioms productStep
#print axioms productBound
#print axioms tensorNN
#print axioms tensorTotal
#print axioms tensorBound
#print axioms recurse
#print axioms hybrid
#print axioms prefixTotal
#print axioms prefixBound
end Counting
