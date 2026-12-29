import Std

/-!
Placement-specific field identities used by the 92-coordinate right inverse.
These proofs concern the algebraic map at fixed, guarded challenges.
They give no cryptographic binding, transcript simulation or acceptance rule.
-/
namespace TerminalAnchor
open Lean.Grind
variable {E : Type} [Field E]

def mix (x y t : E) := (1-t)*x + t*y

def atPoint (x y c t : E) := mix x y t + t*(t-1)*c

/-- Splitting a target a + ω b into two base coordinates at c + ω d.
Coordinates live in the base field in this lemma. -/
theorem splitPair (a b c d : E) (hd : d ≠ 0) :
    let s := b*d⁻¹
    let l := a-c*s
    let h := l+s
    mix l h c = a ∧ d*(h-l) = b := by
  have inv := Field.mul_inv_cancel hd
  unfold mix
  grind

/-- Every backward lift of a nonfirst ordinary round can use only its even slot. -/
theorem liftEven (x t : E) (ht : 1-t ≠ 0) :
    mix (x*(1-t)⁻¹) 0 t = x := by
  have inv := Field.mul_inv_cancel ht
  unfold mix
  grind

/-- Two fresh directions on a folded row leave both of its cells fixed. -/
theorem perturb (x y h t : E) :
    mix (x-t*h) (y+(1-t)*h) t = mix x y t := by
  unfold mix
  grind

/-- Cramer's rule with the two even weights as its first row. -/
theorem solveTwo (a b c d x y : E) (h : a*d-c*b ≠ 0) :
    let p := (d*x-c*y)*(a*d-c*b)⁻¹
    let q := (a*y-b*x)*(a*d-c*b)⁻¹
    a*p+c*q = x ∧ b*p+d*q = y := by
  have inv := Field.mul_inv_cancel h
  grind

/-- Correct both endpoint errors while preserving the preceding two-cell lift. -/
theorem solveErrors (a b c d x y t : E) (h : a*d-c*b ≠ 0)
    (ht : t ≠ 0) (hs : 1-t ≠ 0) :
    ∃ p q : E,
      (-t*p)*a + (-t*q)*c = x ∧
      ((1-t)*p)*b + ((1-t)*q)*d = y ∧
      (∀ l r : E, mix (l-t*p) (r+(1-t)*p) t = mix l r t) ∧
      (∀ l r : E, mix (l-t*q) (r+(1-t)*q) t = mix l r t) := by
  let u := -x*t⁻¹
  let v := y*(1-t)⁻¹
  let p := (d*u-c*v)*(a*d-c*b)⁻¹
  let q := (a*v-b*u)*(a*d-c*b)⁻¹
  have he : a*p+c*q = u ∧ b*p+d*q = v := solveTwo a b c d u v h
  refine ⟨p, q, ?_, ?_, fun l r => perturb l r p t, fun l r => perturb l r q t⟩
  · have inv := Field.mul_inv_cancel ht
    calc
      _ = -t * (a*p+c*q) := by grind
      _ = x := by rw [he.1]; unfold u; grind
  · have inv := Field.mul_inv_cancel hs
    calc
      _ = (1-t) * (b*p+d*q) := by grind
      _ = y := by rw [he.2]; unfold v; grind

/-- The two endpoints and interpolation value determine the sent coefficient. -/
theorem quadraticUnique (a b c c' t : E) (ht : t*(t-1) ≠ 0)
    (he : atPoint a b c t = atPoint a b c' t) : c = c' := by
  have inv := Field.mul_inv_cancel ht
  unfold atPoint at he
  have e : t*(t-1)*c = t*(t-1)*c' := by grind
  calc
    _ = (t*(t-1))⁻¹*(t*(t-1)*c) := by grind
    _ = c' := by rw [e]; grind

/-- Reconstruction of the second endpoint at the last round. -/
theorem closeLast (a b x y : E) (hb : b ≠ 0) :
    a*x + b*((y-a*x)*b⁻¹) = y := by
  have inv := Field.mul_inv_cancel hb
  grind

/-- On each quartet, the second pair can erase its contribution after round 1. -/
theorem eraseGroup (l v : E) (hv : v ≠ 0) :
    mix l (-(1-v)*l*v⁻¹) v = 0 := by
  have inv := Field.mul_inv_cancel hv
  unfold mix
  grind

/-- One free coefficient suffices for the weighted low endpoint in round 1. -/
theorem correction (a b u : E) (hu : u*(1-u) ≠ 0) :
    let t := -((1-u)*(1-u)*a+u*u*b)*(u*(1-u))⁻¹
    (1-u)*(1-u)*a + u*(1-u)*t + u*u*b = 0 := by
  have inv := Field.mul_inv_cancel hu
  grind

/-- The first pairs of the four groups have weights
(C,0), (0,C), (ωC,0), (0,ωC). The other pairs have zero weights.
The first two equations establish both initial endpoint errors and
the third checks their joint low endpoint after applying u. -/
theorem fourGroups (C w u a0 a1 b0 b1 t0 t1 : E)
    (ht : (1-u)*(1-u)*(a0+w*a1) + u*(1-u)*(t0+w*t1) + u*u*(b0+w*b1) = 0) :
    a0*C + t0*0 + a1*(w*C) + t1*0 = C*(a0+w*a1) ∧
    0*0 + b0*C + 0*0 + b1*(w*C) = C*(b0+w*b1) ∧
    mix a0 0 u * mix C 0 u +
      mix t0 b0 u * mix 0 C u +
      mix a1 0 u * mix (w*C) 0 u +
      mix t1 b1 u * mix 0 (w*C) u = 0 := by
  unfold mix
  refine ⟨by grind, by grind, ?_⟩
  calc
    _ = C*((1-u)*(1-u)*(a0+w*a1) + u*(1-u)*(t0+w*t1) + u*u*(b0+w*b1)) := by grind
    _ = 0 := by rw [ht]; grind

/-- The two weighted anchor sums vanish jointly whenever the initial
difference of the two product sums vanishes. Independence is expressed
by the hypothesis on x,y, which are embedded base-field elements. -/
theorem anchors (w C x y : E) (hC : C ≠ 0) (hsum : C*x + (w*C)*y = 0)
    (hbasis : x+w*y = 0 → x = 0 ∧ y = 0) : x = 0 ∧ y = 0 := by
  have inv := Field.mul_inv_cancel hC
  apply hbasis
  calc
    _ = C⁻¹ * (C*x + (w*C)*y) := by grind
    _ = 0 := by rw [hsum]; grind

end TerminalAnchor
