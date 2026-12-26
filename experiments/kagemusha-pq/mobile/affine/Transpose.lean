import Std

/-!
The algebra of the affine wallet experiment. These are field identities.
The public challenge order, statistical privacy and oracle authentication
are separate obligations.
-/
namespace AffineWallet
open Lean.Grind
variable {K : Type u} [Field K]

def cubic (a b c d x : K) := a + x*(b+x*(c+x*d))

/-- Three lower coefficients are free remainders. The fourth is the
    actual affine test. Multiples of X^4-z change only the quotient. -/
theorem transpose (a b c d u v w r x z : K) :
    cubic a b c d x * cubic r w v u x =
    cubic (a*r + z*(b*u+c*v+d*w))
          (a*w+b*r + z*(c*u+d*v))
          (a*v+b*w+c*r + z*d*u)
          (a*u+b*v+c*w+d*r) x
    + (x^4-z) * (b*u+c*v+d*w + x*(c*u+d*v+x*d*u)) := by
  unfold cubic
  grind

/-- The synthetic division recurrence in opening.rs, one block of four at a time. -/
theorem divideStep (x z p q r : K) :
    p + x^4 * ((x^4-z)*q+r) = (x^4-z)*(x^4*q+r)+(p+z*r) := by
  grind

/-- Two independent denominators share the composition without requiring
    the prover to evaluate at a fourth root of either challenge. -/
theorem rational (t z s a b u v q r m g : K)
    (ha : a = u+(t-z)*q) (hb : b = v+(t-s)*r)
    (left : t-z ≠ 0) (right : t-s ≠ 0) :
    g+(a-u)/(t-z)+m*((b-v)/(t-s)) = g+q+m*r := by
  have l : (t-z)*(t-z)⁻¹ = 1 := by grind
  have h : (t-s)*(t-s)⁻¹ = 1 := by grind
  have first : (a-u)/(t-z) = q := by grind
  have second : (b-v)/(t-s) = r := by grind
  rw [first, second]

/-- In each of the two permutations the last term is the evaluation
    at gz. It moves to the known side of the equality. -/
theorem permutation (z p q r s next l a b c d e f g h i j : K) :
    l*(z-1) + (z*a-p*b) + (p*c-q*d) + (q*e-r*f) + (r*g-s*h) + (s*i-next*j)
      = z*(l+a)+p*(c-b)+q*(e-d)+r*(g-f)+s*(i-h) - (l+next*j) := by
  grind

/-- For fixed errors, varying a single batch coordinate with nonzero
    residual admits at most one accepting field element. -/
theorem uniqueCoin (x y residual rest : K)
    (live : residual ≠ 0) (ha : x*residual+rest = 0)
    (hb : y*residual+rest = 0) : x=y := by
  grind

/-- The rank condition checked on the last two guard coefficients gives
    a unique correction in the two base-field mask polynomials. -/
theorem correct (a b c d u v : K) (det : a*d-b*c ≠ 0) :
    let i := (a*d-b*c)⁻¹
    let l := (c*v-d*u)*i
    let r := (b*u-a*v)*i
    (u+a*l+c*r=0 ∧ v+b*l+d*r=0) ∧
      ∀ x y, u+a*x+c*y=0 → v+b*x+d*y=0 → x=l ∧ y=r := by
  have h : (a*d-b*c)*(a*d-b*c)⁻¹ = 1 := by grind
  dsimp
  constructor
  · constructor <;> grind
  · intro x y _ _
    constructor <;> grind

#print axioms transpose
#print axioms divideStep
#print axioms rational
#print axioms permutation
#print axioms uniqueCoin
#print axioms correct
end AffineWallet
