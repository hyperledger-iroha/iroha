import Fastpq.PolynomialBounds

/-! Exclusive coefficient widths for the complete ordered SMT numerator. Literal
packing weights and public digest limbs are constant polynomials. Each selector
multiplies at most one masked row value or linear combination of row values. -/

-- Rust: crates/fastpq_prover/src/backend/compact_smt_quotient.rs::fn numerators<
-- Rust: crates/fastpq_prover/src/backend/compact_smt_quotient.rs::fn input_bit<
-- Rust: crates/fastpq_prover/src/backend/compact_smt_quotient.rs::fn input_limb<
-- Rust: crates/fastpq_prover/src/backend/compact_smt_quotient.rs::fn numerator_degree_bounds(

namespace Fastpq.SmtSlotDegree
open Lean.Grind Fastpq.AirEvaluator Fastpq.GraphDegree
attribute [local instance] Semiring.natCast

/-- Width of the field expression using the q77 prepared row and selector bounds. -/
private def width : Expr → Nat
  | .literal _ => 1
  | .cur _ | .next _ => 65698
  | .phase _ => 65409
  | .known _ => 65536
  | .plus a b | .minus a b => max (width a) (width b)
  | .times a b => productWidth (width a) (width b)

private theorem widthAdd (a b : Expr) : width (a+b) = max (width a) (width b) := rfl
private theorem widthMul (a b : Expr) : width (a*b) = productWidth (width a) (width b) := rfl

private theorem limbBitWidth (o : Fin 24) (b : Fin 32) : width (limbBit o b) = 65698 := by
  simp only [limbBit, inputBit]
  split <;> rfl

private theorem inputLimbWidth (o : Fin 24) : width (inputLimb o) ≤ 65698 := by
  have loop (bs : List (Fin 32)) (e : Expr) (w : Nat) (lim : width e ≤ 65698) :
      width ((bs.foldl (pack o) (e,w)).1) ≤ 65698 := by
    induction bs generalizing e w with
    | nil => exact lim
    | cons b bs ih =>
      apply ih
      simpa only [widthAdd, widthMul, limbBitWidth, width, productWidth, Nat.max_le] using
        (show width e ≤ 65698 ∧ 65698 ≤ 65698 from ⟨lim, Nat.le_refl _⟩)
  exact loop _ _ _ (by decide : width (.literal 0) ≤ 65698)

private theorem executingWidth :
    width ((List.finRange 408).foldl
      (fun e p => e + Expr.phase ⟨p.val, by omega⟩) (.literal 0)) ≤ 65409 := by
  have loop (ps : List (Fin 408)) (e : Expr) (lim : width e ≤ 65409) :
      width (ps.foldl (fun e p => e + Expr.phase ⟨p.val, by omega⟩) e) ≤ 65409 := by
    induction ps generalizing e with
    | nil => exact lim
    | cons p ps ih => exact ih _ (Nat.max_le.mpr ⟨lim, Nat.le_refl _⟩)
  exact loop _ _ (by decide : width (.literal 0) ≤ 65409)

private theorem portWidth (p : Fin 2) (l : Fin 8) : width (portConstraint p l) ≤ 131233 := by
  unfold portConstraint
  simp only [width, Nat.max_le]
  have limb := inputLimbWidth (⟨(19+32*p.val+4*l.val)%24, by omega⟩ : Fin 24)
  have first := productWidth_mono (Nat.le_refl 65409) limb
  exact ⟨⟨⟨Nat.le_trans first (by decide), by decide⟩, by decide⟩, by decide⟩

/-- Uniform bound on the exact 243-slot program for all public roots and slot
indices, including the cross-row 32-bit windows in the two input ports. -/
private theorem slot_width (s : Statement) (i : Fin 243) : width (smtExpr s i) ≤ 131233 := by
  by_cases zero : i.val = 0
  · rw [smtExpr, if_pos zero]
    exact Nat.le_trans (productWidth_mono executingWidth (Nat.le_refl 65698)) (by decide)
  rw [smtExpr, if_neg zero]
  by_cases tag : i.val < 153
  · rw [dif_pos tag]
    exact (by decide : productWidth 65409 (max 65698 1) ≤ 131233)
  rw [dif_neg tag]
  by_cases marker : i.val < 155
  · rw [if_pos marker]
    exact (by decide : productWidth 65409 (max 65698 1) ≤ 131233)
  rw [if_neg marker]
  by_cases port : i.val < 171
  · rw [dif_pos port]
    exact portWidth _ _
  rw [dif_neg port]
  dsimp only
  repeat' split
  all_goals
    simp only [width]
    decide

variable {F : Type u} [Field F]

/-- Every expression has a polynomial representative at its computed width. -/
private theorem interpretWidth (s : F → Inputs F) (cur next : F → Fin 342 → F)
    (hc : ∀ i, Represented 65698 (fun x => cur x i))
    (hn : ∀ i, Represented 65698 (fun x => next x i))
    (hp : ∀ i, Represented 65409 (fun x => (s x).phases i))
    (hk : ∀ i, Represented 65536 (fun x => (s x).sparse i)) (e : Expr) :
    Represented (width e) (fun x => interpret (s x) (cur x) (next x) e) := by
  induction e with
  | literal n => exact PolynomialBounds.constant (n : F)
  | cur i => exact hc i
  | next i => exact hn i
  | phase i => exact hp i
  | known i => exact hk i
  | plus _ _ a b => exact PolynomialBounds.add a b
  | minus _ _ a b => exact PolynomialBounds.sub a b
  | times _ _ a b => exact PolynomialBounds.mul a b

/-- All masked SMT slots have degree at most 131232. This holds for arbitrary
public roots, masked current and next rows, periodic phases and sparse columns
satisfying the stated individual coefficient bounds. -/
theorem slot_represented (statement : Statement) (s : F → Inputs F) (cur next : F → Fin 342 → F)
    (hc : ∀ i, Represented 65698 (fun x => cur x i))
    (hn : ∀ i, Represented 65698 (fun x => next x i))
    (hp : ∀ i, Represented 65409 (fun x => (s x).phases i))
    (hk : ∀ i, Represented 65536 (fun x => (s x).sparse i)) (i : Fin 243) :
    Represented 131233 (fun x => interpret (s x) (cur x) (next x) (smtExpr statement i)) := by
  exact PolynomialBounds.mono (interpretWidth s cur next hc hn hp hk _) (slot_width statement i)

end Fastpq.SmtSlotDegree
