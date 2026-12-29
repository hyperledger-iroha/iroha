import Guarded

/-!
An arithmetic union bound for two separately sampled checks.
The second fixed statement, invalid row and strategy may depend
on the first transcript. A prefix marked as a first error is charged
all possible second draws. This does not justify recursive composition.
-/
namespace TwoChecks
open Setup Lean.Grind RankTwo.Transpose.DegreeCount
open RoundCount (over)
open GateRows (Rows)
open scoped Classical

variable {A K : Type} [Field K] (d : Alphabet K)

theorem separate (prefixes : List A) (first : A → Bool)
    (rows : A → Rows K 15) (plan : A → TraceGame.Session K 15 53)
    (card : q d = TraceGame.order)
    (initial : prefixes.countP first * q d ≤ 177 * prefixes.length)
    (next : ∀ a, first a = false →
      (∃ i, (rows a i).length ≤ 41 ∧ ∃ x ∈ rows a i, x ≠ 0) ∧
        TraceGame.Consistent (rows a) (plan a) 8) :
    over (fun a => if first a then (q d - 2)^84
      else Guarded.total d (rows a) (plan a)) prefixes * q d ≤
      354 * (prefixes.length * (q d - 2)^84) := by
  let block := (q d - 2)^84
  let count := fun a => if first a then block else Guarded.total d (rows a) (plan a)
  have per (a : A) :
      count a * q d ≤ 177 * block + (if first a then 1 else 0) * (q d * block) := by
    cases h : first a with
    | true =>
      simp only [count,h,if_true,Nat.one_mul]
      rw [Nat.mul_comm block]
      exact Nat.le_add_left _ _
    | false =>
      simp [count,h]
      obtain ⟨⟨i,cap,bad⟩,consistent⟩ := next a h
      exact Guarded.full d (rows a) (plan a) i cap bad consistent card
  apply Nat.le_trans (GateRows.branch prefixes count first _ _ _ per)
  change prefixes.length * (177 * block) + _ ≤ (177+177) * (prefixes.length * block)
  rw [Nat.add_mul,Nat.mul_left_comm prefixes.length,←Nat.mul_assoc (prefixes.countP first),
    ←Nat.mul_assoc 177]
  exact Nat.add_le_add (Nat.le_refl _) (Nat.mul_le_mul_right _ initial)

/-- Plain probability comparisons for these ideal checks only. -/
theorem scales :
    177 * 2^120 < TraceGame.order ∧ TraceGame.order < 177 * 2^121 ∧
    354 * 2^119 < TraceGame.order ∧ TraceGame.order < 354 * 2^120 := by
  decide +kernel

#print axioms separate
#print axioms scales
end TwoChecks
