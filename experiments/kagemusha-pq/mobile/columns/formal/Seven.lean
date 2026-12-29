import Std

/-!
Field-to-ring correctness identities only. The terms below do not specify
a commitment or a proof system. Here t stands for X^k in the chosen ring.
-/
namespace Seven
open Lean.Grind

theorem goldilocks : (2^48 : Nat)^2 + 1 = (2^64 - 2^32 + 1) * (2^32 + 1) ∧
    (2^64 - 2^32 + 2 : Nat) % 7 = 0 := by decide

variable {R : Type} [CommRing R]

def phi (t : R) := t^6 - t^5 + t^4 - t^3 + t^2 - t + 1
def omega (t i : R) := i*(1-2*t+2*t^2+2*t^4)

/-- The square is exactly seven after reduction. -/
theorem square (t i : R) (ring : phi t = 0) (root : i*i = -1) :
    omega t i * omega t i = 7 := by
  have cert : omega t i * omega t i =
      i*i * ((8+4*t+4*t^2)*phi t - 7) := by
    unfold omega phi
    grind
  rw [cert,ring,root]
  grind

theorem hom (t i a b c d : R) (ring : phi t = 0) (root : i*i = -1) :
    (a + b*omega t i) * (c + d*omega t i) =
      (a*c+7*b*d) + (a*d+b*c)*omega t i := by
  have mul := square t i ring root
  grind

/-- The degree-three relation with its coefficients in the image. -/
theorem cubic (t i h : R) (ring : phi t = 0) (root : i*i = -1)
    (half : 2*h = 1) :
    let eta := (-i*omega t i - 1)*h
    t^3 + eta*t^2 - (1+eta)*t + 1 = 0 := by
  have eq : (-i*omega t i - 1)*h = -t+t^2+t^4 := by
    unfold omega
    grind
  dsimp only
  rw [eq]
  unfold phi at ring
  grind

/-- Expansion of three adjacent levels, which represent a fixed
    residue class modulo k. Only the degree-six term needs reducing. -/
theorem levels (t i a b c d e f : R) (ring : phi t = 0) :
    (a+b*t+c*t^2) + omega t i*(d+e*t+f*t^2) =
    (a+i*(d-2*f)) + (b+i*(e-2*d+2*f))*t +
    (c+i*(2*d-2*e-f))*t^2 + (2*i*e)*t^3 +
    (2*i*d)*t^4 + (2*i*(e+f))*t^5 := by
  have cert : (a+b*t+c*t^2) + omega t i*(d+e*t+f*t^2) =
    (a+i*(d-2*f)) + (b+i*(e-2*d+2*f))*t +
    (c+i*(2*d-2*e-f))*t^2 + (2*i*e)*t^3 +
    (2*i*d)*t^4 + (2*i*(e+f))*t^5 + 2*i*f*phi t := by
    unfold omega phi
    grind
  rw [cert,ring]
  grind

/-- Recover the real and extension parts at the middle level. -/
theorem middle (b d e f i h : R) (root : i*i = -1) (half : 2*h = 1) :
    let x := b+i*(e-2*d+2*f)
    let u := 2*i*e
    let v := 2*i*d
    let w := 2*i*(e+f)
    x + v + h*u - w = b ∧ -i*h*u = e := by
  dsimp only
  grind

/-- The exponent 2k-1 is reached by reversed factors exactly on the
    diagonal. -/
theorem diagonal (k a b : Nat) (pos : 0 < k) (small : b < 2*k) :
    a + (2*k-1-b) = 2*k-1 ↔ a = b := by omega

/-- A term that requires a degree-3k reduction has degree 3k+r with
    r < k-1. Each of the three possible output levels misses 2k-1. -/
theorem outside (k r j : Nat) (pos : 0 < k) (degree : 3*k+r+2 ≤ 4*k) (level : j ≤ 2) :
    j*k + r ≠ 2*k-1 := by
  have split : j = 0 ∨ j = 1 ∨ j = 2 := by omega
  rcases split with h|h|h <;> rw [h] <;> omega

#print axioms goldilocks
#print axioms square
#print axioms hom
#print axioms cubic
#print axioms levels
#print axioms middle
#print axioms diagonal
#print axioms outside
end Seven
