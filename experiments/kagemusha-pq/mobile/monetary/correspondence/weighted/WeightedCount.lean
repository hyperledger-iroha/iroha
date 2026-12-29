import WeightedDegree
import WeightedGame

/-!
Count actual verifier equalities in the independent field-coin experiment.
At the final comparison the exact wire and pad values are an assumption.
-/
namespace Weighted
open Setup Lean.Grind RankTwo.Rows RankTwo.Transpose.DegreeCount
open WireGame (Last Plan)
open RoundCount (over)
open scoped Classical

variable {K : Type} [Field K] (α : Alphabet K) {w : Nat}

def aggregate : (n : Nat) → (Vec K n → Nat) → Nat
  | 0, g => g PUnit.unit
  | n+1, g => over (fun x => aggregate n (fun r => g (x,r))) α.elems

noncomputable def count (n w : Nat) (eq : Vec K n → Vec K w → Prop) :=
  aggregate α n (fun r => (grid α w).countP (fun γ => decide (eq r γ)))

theorem represents (n : Nat) (p : Plan K w n) (z : K) :
    count α n w (passes n p z) = WireGame.wins α n p z := by
  induction n generalizing z with
  | zero => cases p; rfl
  | succ n ih =>
    cases p with
    | ask v next =>
      rw [WireGame.wins]
      change over (fun x => count α n w (passes n (next x) (horner x v))) α.elems = _
      simp only [ih]

def accepted (d n : Nat) (β : Vec K n) (m : Strategy K d n) (a : Tape K d n)
    (l : Vec K n → Last K w) (r : Vec K n) (γ : Vec K w) : Prop :=
  pads d n β r a + JointQuery.linear w (l r).actual γ =
    run d n β r (stream d n m r) 0 - (l r).gate (l r).claimed +
      JointQuery.linear w (l r).claimed γ

noncomputable def decisions (n : Nat) (m : K → Vec K n → Strategy K 8 n)
    (a : Tape K 8 n) (l : K → Vec K n → Vec K n → Last K w) :=
  over (fun t => over (fun β => count α n w (accepted 8 n β (m t β) a (l t β)))
    (grid α n)) α.elems

theorem exactCount (n L : Nat) (rows : GateRows.Rows K n)
    (f : K → Vec K n → K) (shape : ∀ t, Selected n (f t))
    (vertices : ∀ t i, f t (vertex n i) = horner t (rows i))
    (m : K → Vec K n → Strategy K 8 n) (a : Tape K 8 n)
    (l : K → Vec K n → Vec K n → Last K w)
    (eq : ∀ t β r, (l t β r).gate (l t β r).actual = f t r)
    (i : Bits n) (cap : (rows i).length ≤ L+1) (bad : ∃ u ∈ rows i, u ≠ 0) :
    decisions α n m a l * q α ≤ ((8*n+1)+(n+L))*q α^(n+1+(n+w)) := by
  have reductionAt (t : K) (β : Vec K n) :=
    sameDecision (w := w) 8 n β (f t) (bounded n _ (shape t))
  let s := fun t β => Classical.choose (reductionAt t β)
  let p := session 8 n f s m a l
  have per (t : K) (β : Vec K n) :
      count α n w (accepted 8 n β (m t β) a (l t β)) = TraceGame.wins α rows p t β := by
    have e : passes n (p t β) (avg n (f t) β) = accepted 8 n β (m t β) a (l t β) := by
      funext r γ
      exact propext (Classical.choose_spec (reductionAt t β) a (m t β) (l t β) r γ (eq t β r))
    have g : gridVals n (f t) = GateRows.table n rows t := funext (vertices t)
    rw [← e,represents,avg,g]
    rfl
  have align : decisions α n m a l = TraceGame.total α rows p := by
    simp only [decisions,per,TraceGame.total]
  rw [align]
  exact TraceGame.adaptive α rows p L 8 i cap bad (consistent 8 n f rows vertices s m a l)

/-- 1+15+15+53 draws. The event is the complete terminal test with exact
    reads, for a fixed nonzero residual before any of the 84 draws. -/
theorem exact84 (rows : GateRows.Rows K 15) (f : K → Vec K 15 → K)
    (shape : ∀ t, Selected 15 (f t)) (vertices : ∀ t i, f t (vertex 15 i) = horner t (rows i))
    (m : K → Vec K 15 → Strategy K 8 15) (a : Tape K 8 15)
    (l : K → Vec K 15 → Vec K 15 → Last K 53)
    (eq : ∀ t β r, (l t β r).gate (l t β r).actual = f t r)
    (i : Bits 15) (cap : (rows i).length ≤ 41) (bad : ∃ u ∈ rows i, u ≠ 0) :
    decisions α 15 m a l * q α ≤ 176 * q α^84 :=
  exactCount α 15 40 rows f shape vertices m a l eq i cap bad

#print axioms represents
#print axioms exactCount
#print axioms exact84
end Weighted
