import Std

/-!
The public projection circuit uses normalized binary interpolation.
This model checks the factorization for any ordered table, separation
of row-independent terms and local corrections of the regular part.
Index assignment and sharing in the Rust compiler are separate checks.
-/
namespace Projection
open Lean.Grind
variable {E : Type} [Field E]

def scale : List E → E
  | [] => 1
  | x :: xs => (1-x)*scale xs

def dense : List E → (List Bool → E) → E
  | [], f => f []
  | x :: xs, f =>
      (1-x)*dense xs (fun p => f (false::p)) + x*dense xs (fun p => f (true::p))

def sparse : List E → (List Bool → E) → E
  | [], f => f []
  | x :: xs, f =>
      sparse xs (fun p => f (false::p)) +
      x*(1-x)⁻¹*sparse xs (fun p => f (true::p))

theorem restore (xs : List E) (f : List Bool → E) (ok : ∀ x ∈ xs, 1-x ≠ 0) :
    scale xs * sparse xs f = dense xs f := by
  induction xs generalizing f with
  | nil => simp [scale,sparse,dense] <;> grind
  | cons x xs ih =>
    have h : 1-x ≠ 0 := ok x (by simp)
    have sub : ∀ y ∈ xs, 1-y ≠ 0 := by
      intro y hy
      exact ok y (List.mem_cons_of_mem x hy)
    have inv := Field.mul_inv_cancel h
    rw [dense, ← ih (fun p => f (false::p)) sub, ← ih (fun p => f (true::p)) sub,
        scale, sparse]
    grind

theorem emptyHigh (x a : E) : a + x*(1-x)⁻¹*0 = a := by grind

theorem scales (r z : List E) : scale (r++z) = scale r * scale z := by
  induction r with
  | nil => simp [scale] <;> grind
  | cons x xs ih =>
    simp only [List.cons_append, scale, ih]
    grind

/-- The low 19 address bits weight both summands. Only the routing
    table includes the row index. The regular part uses dense factors. -/
theorem assembly (r z : List E) (body tail : List Bool → E) (regular : E)
    (ok : ∀ x ∈ r ++ z, 1-x ≠ 0) :
    scale z * (scale r * sparse (r++z) body + sparse z tail) + regular =
      dense (r++z) body + dense z tail + regular := by
  have oz : ∀ x ∈ z, 1-x ≠ 0 := by
    intro x hx
    exact ok x (by simp [hx])
  rw [← restore (r++z) body ok, ← restore z tail oz, scales]
  grind

theorem correction (w actual proposed : E) :
    w*proposed + (w*actual - w*proposed) = w*actual := by grind

#print axioms restore
#print axioms emptyHigh
#print axioms scales
#print axioms assembly
#print axioms correction
end Projection
