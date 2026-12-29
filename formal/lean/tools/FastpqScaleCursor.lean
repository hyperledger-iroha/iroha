import FastpqFundedScales

/-! Two-cursor compaction in `execution_effect/funded_preparation.rs`.
The initialized slice keeps its original length until the final truncate.
A duplicate updates the last retained scale. For a new key the displaced
cell is written to the read position, including self-swaps. -/
namespace Fastpq.Security.ScaleCursor
open NoritoProof (Bytes)
open FundedScales (Item combine merge compact sort table)
set_option maxHeartbeats 1200000
set_option maxRecDepth 8192

def swap (xs : List Item) (i j : Nat) : Option (List Item) := do
  let a ← xs[i]?
  let b ← xs[j]?
  return (xs.set i b).set j a

def loop : Nat → List Item → Nat → Nat → Option (List Item)
  | 0, xs, _, used => some (xs.take used)
  | left + 1, xs, pos, used => do
    let y ← xs[pos]?
    if used ≠ 0 then
      let x ← xs[used-1]?
      if x.1 = y.1 then
        return ← loop left (xs.set (used-1) (combine x y)) (pos+1) used
    let next ← swap xs used pos
    loop left next (pos+1) (used+1)

def run (xs : List Item) := loop xs.length xs 0 0

private theorem get (xs : List Item) (x : Item) (ys : List Item) :
    (xs ++ x :: ys)[xs.length]? = some x := by
  rw [List.getElem?_append_right (Nat.le_refl _)]
  simp

private theorem set (xs : List Item) (x y : Item) (ys : List Item) :
    (xs ++ x :: ys).set xs.length y = xs ++ y :: ys := by
  rw [List.set_append_right _ _ (Nat.le_refl _)]
  simp

/-- A gap separates the retained prefix from the next unread item.
After the swap its first element moves to its far end. -/
theorem moved (keep gap : List Item) (y : Item) (ys : List Item) :
    ∃ rest : List Item, rest.length = gap.length ∧
      swap ((keep ++ gap) ++ y :: ys) keep.length (keep.length + gap.length) =
      some ((keep ++ [y]) ++ rest ++ ys) := by
  have atRead : ((keep ++ gap) ++ y :: ys)[keep.length+gap.length]? = some y := by
    rw [← List.length_append]; exact get ..
  unfold swap
  cases gap with
  | nil =>
    refine ⟨[],rfl,?_⟩
    simp only [List.append_nil,List.length_nil,Nat.add_zero,get,Option.bind_eq_bind,
      Option.bind_some,set]
    simp
  | cons z zs =>
    refine ⟨zs ++ [z],by simp,?_⟩
    rw [atRead]
    have atWrite : ((keep ++ z :: zs) ++ y :: ys)[keep.length]? = some z := by
      rw [List.append_assoc,List.cons_append]; exact get ..
    simp only [atWrite,Option.bind_eq_bind,Option.bind_some,Option.pure_def]
    rw [List.append_assoc,List.cons_append,set,← List.cons_append,← List.append_assoc]
    rw [← List.length_append,show (keep ++ z :: zs).length = (keep ++ y :: zs).length by simp]
    simp

private theorem sweep (xs keep gap : List Item) (x : Item) :
    loop xs.length (((keep ++ [x]) ++ gap) ++ xs)
      (keep.length + 1 + gap.length) (keep.length + 1) = some (keep ++ merge x xs) := by
  induction xs generalizing x keep gap with
  | nil =>
    have bound : keep.length + 1 ≤ (keep ++ [x]).length := by simp
    rw [List.length_nil]
    simp only [loop,merge,List.append_nil,List.take_append_of_le_length bound]
    rw [show keep.length + 1 = (keep ++ [x]).length by simp,List.take_length]
  | cons y ys ih =>
    let used := keep ++ [x]
    have len : used.length = keep.length + 1 := by simp [used]
    have read : ((used ++ gap) ++ y :: ys)[keep.length + 1 + gap.length]? = some y := by
      rw [← len,← List.length_append]; exact get ..
    have prior : ((used ++ gap) ++ y :: ys)[keep.length]? = some x := by
      simp only [used,List.append_assoc,List.cons_append,List.nil_append,get]
    rw [List.length_cons, loop, merge]
    simp only [show keep ++ [x] = used from rfl,read,Option.bind_eq_bind,Option.bind_some,
      Nat.add_one_ne_zero,ne_eq,not_false_eq_true,↓reduceIte,Nat.add_sub_cancel,prior]
    split
    · have write : (((used ++ gap) ++ y :: ys).set keep.length (combine x y)) =
          ((keep ++ [combine x y]) ++ (gap ++ [y])) ++ ys := by
        simp only [used,List.append_assoc,List.cons_append,List.nil_append,set]
      rw [write]
      simpa [Nat.add_assoc] using ih keep (gap ++ [y]) (combine x y)
    · obtain ⟨rest,same,h⟩ := moved used gap y ys
      rw [len] at h
      rw [h,Option.bind_some]
      have pos : keep.length + 1 + gap.length + 1 = used.length + 1 + rest.length := by omega
      rw [pos,← len]
      simpa [used] using ih used rest y

theorem compacted (xs : List Item) : run xs = some (compact xs) := by
  cases xs with
  | nil => rfl
  | cons x xs =>
    rw [run,List.length_cons]
    simp only [loop,compact,List.getElem?_cons_zero,
      Option.bind_eq_bind,Option.bind_some]
    simpa [swap] using sweep xs [] [] x

theorem built (xs : List Item) : run (sort xs) = some (table xs) := compacted _

end Fastpq.Security.ScaleCursor
