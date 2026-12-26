import Std

/-!
Arithmetic for a two-point quotient and a masked single MLE endpoint.
Parameters are field elements, with nonzero denominators where required.
No theorem here replaces a polynomial commitment opening.
-/
namespace Endpoint
open Lean.Grind
variable {K : Type u} [Field K]

/-- One descending synthetic division step. -/
theorem longDiv (a x z q t : K) :
    a+x*((x-z)*q+t) = (x-z)*(x*q+t)+(a+z*t) := by
  grind

/-- A combined quotient sampled after the two statement values. -/
theorem quotient (x z w a b u v l m : K)
    (A : a = u+(x-z)*l) (B : b = v+(x-w)*m)
    (hz : x-z ≠ 0) (hw : x-w ≠ 0) :
    a/(x-z) + b/(x-w) - (l+m) = u/(x-z) + v/(x-w) := by
  have i : (x-z)*(x-z)⁻¹ = 1 := by grind
  have j : (x-w)*(x-w)⁻¹ = 1 := by grind
  grind

/-- Evaluate a cleared-denominator identity at both roots. No individual
    quotient values are needed when the two roots are distinct. -/
theorem specialize (z w u v : K) (a b h : K → K) (hne : z ≠ w)
    (identity : ∀ x, (x-z)*(x-w)*h x = (x-w)*(a x-u)+(x-z)*(b x-v)) :
    a z = u ∧ b w = v := by
  have hz := identity z
  have hw := identity w
  constructor <;> grind

/-- For fixed r outside the base field its imaginary coordinate is
    nonzero. Any correction pair (u,v) can be provided by a degree-one
    polynomial with base coefficients. -/
theorem affineLift (x y u v : K) (nz : y ≠ 0) :
    let slope := v/y
    let offset := u-slope*x
    offset+slope*x = u ∧ slope*y = v := by
  have h : y*y⁻¹ = 1 := by grind
  dsimp
  constructor <;> grind

def blend (a b t : K) := a+t*(b-a)

/-- The same correction on each weighted coordinate preserves the dot
    product of masks whenever the weighted change sums to zero. -/
theorem translate (y m d t : K) (nz : t ≠ 0) :
    blend (y+d) (m + ((t-1)/t)*d) t = blend y m t := by
  have h : t*t⁻¹ = 1 := by grind
  unfold blend
  grind

def dot {I : Type v} (w m : I → K) : List I → K
  | [] => 0
  | i :: is => w i * m i + dot w m is

theorem dot_add {I : Type v} (w m d : I → K) (a : K) (is : List I) :
    dot w (fun i => m i + a*d i) is = dot w m is + a*dot w d is := by
  induction is with
  | nil => simp only [dot]; grind
  | cons i is ih => simp only [dot, ih]; grind

/-- The transcript prior to the six quadratic rounds agrees and the
    entire vector entering them agrees. All later deterministic messages
    therefore agree for fixed challenges. -/
theorem translatedView {I : Type v} (w y m d : I → K) (t : K) (is : List I)
    (nz : t ≠ 0) (res : dot w d is = 0) :
    let m' := fun i => m i + ((t-1)/t)*d i
    dot w m' is = dot w m is ∧
      ∀ i, blend (y i+d i) (m' i) t = blend (y i) (m i) t := by
  dsimp
  constructor
  · rw [dot_add, res]
    grind
  · exact fun _ => translate _ _ _ _ nz

/-- Adding the fixed correction is a bijection, for any finite table.
    It acts on uniform field entries and says nothing about RNG seeds. -/
theorem bijection {I : Type v} (x d : I → K) :
    (fun i => (x i + d i) - d i) = x ∧ (fun i => (x i - d i) + d i) = x := by
  constructor <;> funext i <;> grind

/-- A single left value suffices for the last two entries. -/
theorem lastPair (s l r x y t : K) (h : s=l*x+r*y) (nz : r ≠ 0) :
    blend x ((s-l*x)/r) t = blend x y t := by
  have i : r*r⁻¹ = 1 := by grind
  have e : (s-l*x)/r = y := by grind
  rw [e]

/-- Geometric normalization for one MLE bit. -/
theorem geometricStep (a b r : K) (nz : 1+r ≠ 0) :
    (1+r)*blend a b (r/(1+r)) = a+r*b := by
  have h : (1+r)*(1+r)⁻¹ = 1 := by grind
  unfold blend
  grind

/-- Binary coefficient tree, lowest row bit first. -/
def Rows (K : Type u) : Nat → Type u
  | 0 => K
  | n+1 => Rows K n × Rows K n

def coeff : (n : Nat) → Rows K n → K → K
  | 0, y, _ => y
  | n+1, (a,b), r => coeff n a (r*r) + r * coeff n b (r*r)

def multilinear : (n : Nat) → Rows K n → K → K
  | 0, y, _ => y
  | n+1, (a,b), r => blend (multilinear n a (r*r))
       (multilinear n b (r*r)) (r/(1+r))

def scale : Nat → K → K
  | 0, _ => 1
  | n+1, r => (1+r) * scale n (r*r)

def regular : Nat → K → Prop
  | 0, _ => True
  | n+1, r => (1+r ≠ 0) ∧ regular n (r*r)

theorem geometric (n : Nat) (y : Rows K n) (r : K) (ok : regular n r) :
    scale n r * multilinear n y r = coeff n y r := by
  induction n generalizing r with
  | zero => simp only [scale, multilinear, coeff]; grind
  | succ n ih =>
    obtain ⟨a,b⟩ := y
    rw [regular] at ok
    rw [scale, multilinear, coeff, ← ih a (r*r) ok.2, ← ih b (r*r) ok.2]
    have h := geometricStep (multilinear n a (r*r)) (multilinear n b (r*r)) r ok.1
    grind

#print axioms longDiv
#print axioms quotient
#print axioms specialize
#print axioms affineLift
#print axioms translate
#print axioms dot_add
#print axioms translatedView
#print axioms bijection
#print axioms lastPair
#print axioms geometricStep
#print axioms geometric
end Endpoint
