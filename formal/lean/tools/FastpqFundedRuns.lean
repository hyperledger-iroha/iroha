import FastpqFundedOrder

/-! The two passes in `execution_effect/funded_preparation.rs` compare
complete byte keys. The first pass remembers the previous row, the
second pass reads the last key it actually appended. Both skip exactly
the same adjacent repeats for any nondecreasing projection. -/
namespace Fastpq.Security.FundedRuns
open NoritoProof (Bytes)

def unique (prev : Option Bytes) : List Bytes → List Bytes
  | [] => []
  | x :: xs =>
    if prev = some x then unique (some x) xs else x :: unique (some x) xs

/-- Key projection of the allocation loop when its operations succeed. -/
def push (out : List Bytes) : List Bytes → List Bytes
  | [] => out
  | x :: xs =>
    if out.getLast? = some x then push out xs else push (out ++ [x]) xs

theorem appended (out xs : List Bytes) :
    push out xs = out ++ unique out.getLast? xs := by
  induction xs generalizing out with
  | nil => simp [push,unique]
  | cons x xs ih =>
    by_cases same : out.getLast? = some x
    · simp [push,unique,same,ih]
    · simp [push,unique,same,ih]

/-- After a key change, sortedness excludes the previous key from the
whole suffix. Thus the adjacent test removes every copy of that key. -/
private theorem tail {x : Bytes} {xs : List Bytes} (sorted : (x :: xs).Pairwise (· ≤ ·)) :
    unique (some x) xs = (xs.filter fun y => !y == x).eraseDups := by
  induction xs generalizing x with
  | nil => simp [unique]
  | cons y ys ih =>
    obtain ⟨first,rest⟩ := List.pairwise_cons.mp sorted
    by_cases same : x = y
    · subst x
      simpa [unique] using ih rest
    have keep : (y :: ys).filter (fun z => !z == x) = y :: ys := by
      apply List.filter_eq_self.mpr
      intro z mem
      have le : y ≤ z := by
        rcases List.mem_cons.mp mem with rfl | h
        · exact Std.le_refl _
        exact (List.pairwise_cons.mp rest).1 _ h
      have ne : z ≠ x := by
        intro eq
        subst z
        exact same (Std.le_antisymm (first y List.mem_cons_self) le)
      simp [ne]
    rw [keep,List.eraseDups_cons]
    simp [unique,same,ih rest]

theorem ordered {xs : List Bytes} (sorted : xs.Pairwise (· ≤ ·)) :
    unique none xs = FundedDictionary.ordered xs := by
  unfold FundedDictionary.ordered
  rw [List.mergeSort_of_pairwise (by simpa using sorted)]
  cases xs with
  | nil => rfl
  | cons x xs =>
    rw [List.eraseDups_cons,← tail sorted]
    simp [unique]

theorem agree {xs ys : List Bytes} (left : xs.Pairwise (· ≤ ·))
    (right : ys.Pairwise (· ≤ ·)) (same : ∀ k, k ∈ xs ↔ k ∈ ys) :
    unique none xs = unique none ys := by
  rw [ordered left,ordered right,FundedOrder.ordered_eq same]

/-- The two sorts may break ties differently and still agree on the
complete sequence of keys to charge and allocate. -/
theorem allocated {xs ys : List Bytes} (left : xs.Pairwise (· ≤ ·))
    (right : ys.Pairwise (· ≤ ·)) (same : ∀ k, k ∈ xs ↔ k ∈ ys) :
    push [] ys = unique none xs := by
  simpa only [appended,List.getLast?_nil,List.nil_append] using (agree left right same).symm

end Fastpq.Security.FundedRuns
