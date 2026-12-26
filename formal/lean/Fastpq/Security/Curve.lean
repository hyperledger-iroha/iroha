import Std

/-! The coding interface for Appendix C. No path weights, random tapes,
or probability model occur in this statement. A single exceptional set
works for every candidate polynomial and every choice of matching rows.
The coefficient order is constant first. -/

-- Rust: crates/fastpq_prover/src/backend/deep_geometry.rs::const FRI_DEGREES:
-- Rust: crates/fastpq_prover/src/backend/deep_geometry.rs::const FRI_LENGTHS:
-- Rust: crates/fastpq_prover/src/backend/deep_geometry.rs::const FRI_ARITIES:

namespace Fastpq.Security.Curve

/-- An unweighted curve with M + 1 coefficient words, evaluated using
Horner's rule. The code contains polynomials of degree less than b,
represented with at most b coefficients. -/
def Exact {K : Type u} (eval : List K → K → K) : Prop :=
  ∀ (D : List K) (b : Nat) (words : List (K → K)) (M : Nat),
    D.Nodup → words.length = M+1 →
    0 < b-1 → D.length ≤ 128*(b-1) → 64*(b-1) < D.length → D.length ≤ 8388608 →
    ∃ ex : List K, ex.length ≤ M * (16384 * D.length) ∧
      ∀ z ∉ ex, ∀ (cs A : List K), cs.length ≤ b → A.Nodup → A ⊆ D →
        D.length ≤ 6*A.length →
        (∀ x ∈ A, eval (words.map (fun w => w x)) z = eval cs x) →
        ∃ ps : List (K → K), ps.length = words.length ∧
          (∀ p ∈ ps, ∃ c : List K, c.length ≤ b ∧ ∀ x, eval c x = p x) ∧
          ∀ x ∈ A, words.map (fun w => w x) = ps.map (fun p => p x)

end Fastpq.Security.Curve
