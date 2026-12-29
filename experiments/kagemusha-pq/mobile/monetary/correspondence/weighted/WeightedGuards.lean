import WeightedCount
import Guarded

/-!
Subsequence count of the actual decision after excluding zero and one
at all 84 draws. An excluded challenge aborts the interactive run.
-/
namespace Weighted
open Setup Lean.Grind RankTwo.Rows RankTwo.Transpose.DegreeCount
open WireGame (Last)
open RoundCount (over)
open scoped Classical

variable {K : Type} [Field K] (α : Alphabet K)

noncomputable def restricted : (n : Nat) → (Vec K n → Nat) → Nat
  | 0, g => g PUnit.unit
  | n+1, g => over (fun x => restricted n (fun r => g (x,r))) (Guarded.coins α)

theorem fewer (n : Nat) (f g : Vec K n → Nat) (h : ∀ r, f r ≤ g r) :
    restricted α n f ≤ aggregate α n g := by
  induction n with
  | zero => exact h PUnit.unit
  | succ n ih =>
    rw [restricted,aggregate]
    exact Guarded.sumSub (Guarded.coinsSub α) _ _ (fun x =>
      ih (fun r => f (x,r)) (fun r => g (x,r)) (fun r => h (x,r)))

noncomputable def kept (n w : Nat) (m : K → Vec K n → Strategy K 8 n)
    (a : Tape K 8 n) (l : K → Vec K n → Vec K n → Last K w) :=
  over (fun t => over (fun β => restricted α n (fun r =>
    (Guarded.cube α w).countP (fun γ => decide (accepted 8 n β (m t β) a (l t β) r γ))))
    (Guarded.cube α n)) (Guarded.coins α)

theorem fewerDecisions (n w : Nat) (m : K → Vec K n → Strategy K 8 n)
    (a : Tape K 8 n) (l : K → Vec K n → Vec K n → Last K w) :
    kept α n w m a l ≤ decisions α n m a l := by
  apply Guarded.sumSub (Guarded.coinsSub α)
  intro t
  apply Guarded.sumSub (Guarded.sub α n)
  intro β
  apply fewer α n
  intro r
  exact List.Sublist.countP_le (Guarded.sub α w)

theorem guarded84 (rows : GateRows.Rows K 15) (f : K → Vec K 15 → K)
    (shape : ∀ t, Selected 15 (f t)) (vertices : ∀ t i, f t (vertex 15 i) = horner t (rows i))
    (m : K → Vec K 15 → Strategy K 8 15) (a : Tape K 8 15)
    (l : K → Vec K 15 → Vec K 15 → Last K 53)
    (eq : ∀ t β r, (l t β r).gate (l t β r).actual = f t r)
    (i : Bits 15) (cap : (rows i).length ≤ 41) (bad : ∃ u ∈ rows i, u ≠ 0)
    (card : q α = TraceGame.order) :
    kept α 15 53 m a l * q α ≤ 177 * (q α - 2)^84 := by
  apply Nat.le_trans (Nat.mul_le_mul_right _ (fewerDecisions α _ _ m a l))
  apply Nat.le_trans (exact84 α rows f shape vertices m a l eq i cap bad)
  rw [card]
  exact TraceGame.guards.2.1

#print axioms fewer
#print axioms fewerDecisions
#print axioms guarded84
end Weighted
