import Std

/-!
Fixed-weight, fixed-coin coupling of the sparse first two axes in reduce.rs.
No assumption here links the distribution of commitments or Fiat-Shamir
coins in two executions. The statements concern only the linear messages.
-/
namespace SparseMask
open Lean.Grind
variable {F : Type u} [Field F]

/-- Given the two coordinates of d and an inverse to the nonzero extension
coordinate of r, solve (1-r) a + r b = d over the base field. -/
theorem basis (r₀ r₁ inv d₀ d₁ : F) (hi : r₁ * inv = 1) :
    ∃ a b : F, (1-r₀)*a + r₀*b = d₀ ∧ r₁*(b-a) = d₁ := by
  let k := d₁*inv
  refine ⟨d₀ - r₀*k, d₀ - r₀*k + k, ?_, ?_⟩
  · unfold k
    grind
  · unfold k
    grind

def cell (r s x a b c : F) :=
  (1-s)*((1-r)*x + r*a) + s*((1-r)*b + r*c)

/-- Translate only the two masks used by the second fold. -/
theorem folded (r s x a b c h m n : F)
    (cancel : (1-s)*(1-r) + s*((1-r)*m + r*n) = 0) :
    cell r s (x+h) a (b+m*h) (c+n*h) = cell r s x a b c := by
  have zero : ((1-s)*(1-r) + s*((1-r)*m + r*n))*h = 0 := by
    rw [cancel]
    grind
  unfold cell
  grind

theorem inverse_shift (h m n b c : F) :
    ((b+m*h)-m*h, (c+n*h)-n*h) = (b,c) ∧
    ((b-m*h)+m*h, (c-n*h)+n*h) = (b,c) := by
  constructor <;> apply Prod.ext <;> dsimp <;> grind

def dot : (k : Nat) → (Fin k → F) → (Fin k → F) → F
  | 0, _, _ => 0
  | k+1, w, v => w 0 * v 0 + dot k (fun i => w i.succ) (fun i => v i.succ)

theorem axpy {k : Nat} (w v h : Fin k → F) (m : F) :
    dot k w (fun i => v i + m*h i) = dot k w v + m*dot k w h := by
  induction k with
  | zero => simp only [dot]; grind
  | succ k ih =>
    simp only [dot]
    rw [ih (fun i => w i.succ) (fun i => v i.succ) (fun i => h i.succ)]
    grind

/-- All four dot products used to form the first two messages agree
whenever the real tables have the same total weighted value. -/
theorem first_two {k : Nat} (w x a b c h : Fin k → F) (m n : F)
    (same : dot k w h = 0) :
    (dot k w (fun i => x i + 1*h i), dot k w a,
     dot k w (fun i => b i + m*h i), dot k w (fun i => c i + n*h i)) =
    (dot k w x, dot k w a, dot k w b, dot k w c) := by
  rw [axpy w x h, axpy w b h, axpy w c h, same]
  apply Prod.ext <;> dsimp
  · grind
  apply Prod.ext <;> dsimp
  apply Prod.ext <;> dsimp <;> grind

#print axioms basis
#print axioms folded
#print axioms inverse_shift
#print axioms axpy
#print axioms first_two
end SparseMask
