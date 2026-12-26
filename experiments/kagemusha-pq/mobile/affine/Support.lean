import Std

/-!
Conditional support for fixed coins and fixed query positions.
Newton form expresses a polynomial of degree strictly less than n as a
chain of n linear steps ending in zero. These statements do not model
Merkle commitments, transcript sampling or quantum access.
-/
namespace LaneMask
open Lean.Grind
variable {K : Type u} [Field K]

inductive Newton (K : Type u) [Field K] : Nat → (K → K) → Prop where
  | zero : Newton K 0 (fun _ => 0)
  | step {n : Nat} {p : K → K} (root value : K) (prev : Newton K n p) :
    Newton K (n+1) (fun x => value + (x-root) * p x)

/-- Arbitrary prescribed values at distinct points are met with one
    coefficient per point. Apply over the extension with conjugate pairs. -/
theorem interpolate (xs : List K) (distinct : xs.Nodup) (y : K → K) :
    ∃ p : K → K, Newton K xs.length p ∧ ∀ x ∈ xs, p x = y x := by
  induction xs generalizing y with
  | nil => exact ⟨_, Newton.zero, by simp⟩
  | cons z xs ih =>
    obtain ⟨outside, rest⟩ := List.nodup_cons.mp distinct
    obtain ⟨p, degree, hp⟩ := ih rest (fun x => (y x - y z)/(x-z))
    refine ⟨_, Newton.step z (y z) degree, ?_⟩
    intro x hx
    rcases List.mem_cons.mp hx with rfl | h
    · grind
    · have nz : x-z ≠ 0 := by grind
      have inv : (x-z)*(x-z)⁻¹ = 1 := by grind
      rw [hp x h]
      grind

/-- Each of the three wire group masks contributes an extension
    coordinate to each of the three free local remainder coefficients. -/
theorem minor (a b c d e f g h i u v w : K)
    (rank : a*(e*i-f*h)-b*(d*i-f*g)+c*(d*h-e*g) ≠ 0) :
    ∃ x y z : K, a*x+b*y+c*z = u ∧ d*x+e*y+f*z = v ∧ g*x+h*y+i*z = w := by
  let det := a*(e*i-f*h)-b*(d*i-f*g)+c*(d*h-e*g)
  let x := u*(e*i-f*h) - b*(v*i-f*w) + c*(v*h-e*w)
  let y := a*(v*i-f*w) - u*(d*i-f*g) + c*(d*w-v*g)
  let z := a*(e*w-v*h) - b*(d*w-v*g) + u*(d*h-e*g)
  have inv : det*det⁻¹=1 := by grind
  have hx : a*x+b*y+c*z=u*det := by unfold x y z det; grind
  have hy : d*x+e*y+f*z=v*det := by unfold x y z det; grind
  have hz : g*x+h*y+i*z=w*det := by unfold x y z det; grind
  exact ⟨x*det⁻¹, y*det⁻¹, z*det⁻¹, by grind, by grind, by grind⟩

/-- Once queried rows and both remainders agree, the change of the
    entire pre-mask composition vanishes at each queried point. -/
theorem vanishes (a b r s x u v scale guard : K)
    (atRow : a=r) (atShift : b=s) (atGuard : guard=0) :
    guard + (a-r)/(x-u) + scale*((b-s)/(x-v)) = 0 := by
  grind

/-- Correction polynomials are zero at all queried points because the
    guard matrix is invertible. -/
theorem preserve (a b c d x y : K) (rank : a*d-b*c ≠ 0)
    (left : a*x+c*y=0) (right : b*x+d*y=0) : x=0 ∧ y=0 := by
  grind

/-- For a fixed difference the translation is a bijection on mask vectors. -/
theorem translation {I : Type v} (m d : I → K) :
    (fun j => (m j + d j) - d j) = m ∧ (fun j => (m j - d j) + d j) = m := by
  constructor <;> funext j <;> grind

#print axioms interpolate
#print axioms minor
#print axioms vanishes
#print axioms preserve
#print axioms translation
end LaneMask
