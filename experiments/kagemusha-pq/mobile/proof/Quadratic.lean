import Uniform

/-!
Two-dimensional coordinate changes and the evaluation identity for coefficients
fixed by a field involution. The field embedding and basis are hypotheses.
-/

namespace UniformMask
open Lean.Grind

variable {F : Type u} [Field F]

/-- Rows (a,b), (c,d), with the input stored as a column. -/
def mix (a b c d : F) (x : F × F) : F × F :=
  (a*x.1 + b*x.2, c*x.1 + d*x.2)

/-- Adjugate divided by the determinant. -/
def unmix (a b c d : F) (y : F × F) : F × F :=
  ((a*d-b*c)⁻¹ * (d*y.1 - b*y.2), (a*d-b*c)⁻¹ * (a*y.2 - c*y.1))

theorem unmix_mix {a b c d : F} (h : a*d-b*c ≠ 0) (x : F × F) :
    unmix a b c d (mix a b c d x) = x := by
  have hi := Field.inv_mul_cancel h
  apply Prod.ext <;> simp only [unmix, mix] <;> grind

theorem mix_unmix {a b c d : F} (h : a*d-b*c ≠ 0) (y : F × F) :
    mix a b c d (unmix a b c d y) = y := by
  have hi := Field.inv_mul_cancel h
  apply Prod.ext <;> simp only [unmix, mix] <;> grind

/-- An invertible coordinate map followed by the chosen two-word encoding. -/
def coefficient {E : Type v} (basis : Bijection (F × F) E)
    {a b c d : F} (h : a*d-b*c ≠ 0) : Bijection (F × F) E where
  forward x := basis.forward (mix a b c d x)
  backward y := unmix a b c d (basis.backward y)
  left x := by rw [basis.left, unmix_mix h]
  right y := by rw [mix_unmix h, basis.right]

/-- Two independent uniform base words give exactly one preimage of each
extension word. A bijective coordinate encoding for the extension is required. -/
theorem uniform_coefficient {E : Type v} [DecidableEq E]
    (basis : Bijection (F × F) E) (s : Enumeration F)
    {a b c d : F} (h : a*d-b*c ≠ 0) (y : E) :
    ((s.product s).values.map (fun x => basis.forward (mix a b c d x))).count y = 1 := by
  let e := (s.product s).transport (coefficient basis h)
  change e.values.count y = 1
  rw [e.once.count, if_pos (e.all y)]

/-- Polynomial coefficients are stored in ascending order. -/
def eval (z : F) : List F → F
  | [] => 0
  | x :: xs => x + z * eval z xs

/-- The properties of conjugation used in the identity. -/
structure Conjugation (F : Type u) [Field F] where
  σ : F → F
  zero : σ 0 = 0
  plus : ∀ x y, σ (x+y) = σ x + σ y
  times : ∀ x y, σ (x*y) = σ x * σ y
  twice : ∀ x, σ (σ x) = x

namespace Conjugation
variable (s : Conjugation F)

/-- Coefficients in the fixed subfield. -/
def fixed (A : List F) := ∀ x ∈ A, s.σ x = x

theorem eval_conj (A : List F) (hA : s.fixed A) (z : F) :
    s.σ (eval (s.σ z) A) = eval z A := by
  induction A with
  | nil => exact s.zero
  | cons x xs ih =>
    have hx : s.σ x = x := hA x (by simp)
    have hs : s.fixed xs := fun y hy => hA y (List.mem_cons_of_mem _ hy)
    rw [eval, s.plus, s.times, s.twice, hx, ih hs, eval]

/-- Given the values of a A + b B at z and σ(z), conjugating the second
observation gives the second row of an ordinary nonsingular system. -/
theorem paired_values (A B : List F) (hA : s.fixed A) (hB : s.fixed B)
    (a b z : F) (h : a*s.σ b - b*s.σ a ≠ 0) :
    unmix a b (s.σ a) (s.σ b)
      (a * eval z A + b * eval z B,
       s.σ (a * eval (s.σ z) A + b * eval (s.σ z) B)) =
      (eval z A, eval z B) := by
  rw [s.plus, s.times, s.times, s.eval_conj A hA, s.eval_conj B hB]
  exact unmix_mix h (eval z A, eval z B)

end Conjugation
end UniformMask
