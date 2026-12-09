import Iroha.Core.Witness

/-! A kernel-reducible equal of `List.mergeSort`, whose merge is defined by well-founded recursion
and is therefore stuck on two or more elements. A witness unfolds the model functions that sort and
rewrites with `mergeSort_eq` before `decide +kernel`; the models keep `List.mergeSort`. -/

namespace Iroha.Isi.Witness.AccountRekey

/-- `List.merge` by structural recursion, first on the left list, then on the right one. -/
def mergeRec (le : α → α → Bool) : List α → List α → List α
  | [], ys => ys
  | x :: xs, ys => go x (mergeRec le xs) ys
where
  go (x : α) (rest : List α → List α) : List α → List α
  | [] => x :: rest []
  | y :: ys => if le x y then x :: rest (y :: ys) else y :: go x rest ys

theorem mergeRec_nil (le : α → α → Bool) (xs : List α) : mergeRec le xs [] = xs := by
  induction xs with
  | nil => rfl
  | cons x xs ih => simp [mergeRec, mergeRec.go, ih]

theorem mergeRec_eq (le : α → α → Bool) (xs ys : List α) : List.merge xs ys le = mergeRec le xs ys := by
  induction xs generalizing ys with
  | nil => simp [mergeRec]
  | cons x xs ih =>
    induction ys with
    | nil => rw [mergeRec_nil]; simp
    | cons y ys ihy =>
      rw [List.cons_merge_cons]
      show _ = mergeRec.go le x (mergeRec le xs) (y :: ys)
      unfold mergeRec.go
      rw [ih, ihy]
      rfl

/-- `List.mergeSort` with the recursion depth as fuel. -/
def sortRec (le : α → α → Bool) : Nat → List α → List α
  | 0, xs => xs
  | _ + 1, [] => []
  | _ + 1, [a] => [a]
  | n + 1, a :: b :: xs =>
    let l := a :: b :: xs
    mergeRec le (sortRec le n (l.take ((l.length + 1) / 2))) (sortRec le n (l.drop ((l.length + 1) / 2)))

theorem sortRec_eq (le : α → α → Bool) (n : Nat) (xs : List α) (h : xs.length ≤ n) :
    xs.mergeSort le = sortRec le n xs := by
  induction n generalizing xs with
  | zero => cases xs with
    | nil => simp [sortRec]
    | cons a xs => simp at h
  | succ n ih =>
    match xs, h with
    | [], _ => simp [sortRec]
    | [a], _ => simp [sortRec]
    | a :: b :: xs, h =>
      simp only [List.length_cons] at h
      rw [List.mergeSort]
      simp only [sortRec, mergeRec_eq, List.MergeSort.Internal.splitInTwo_fst,
        List.MergeSort.Internal.splitInTwo_snd]
      rw [ih _ (by simp; omega), ih _ (by simp; omega)]

theorem mergeSort_eq (le : α → α → Bool) (xs : List α) :
    xs.mergeSort le = sortRec le xs.length xs := sortRec_eq le _ xs (Nat.le_refl _)

example : [2,1,3,0].mergeSort (fun a b : Nat => decide (a ≤ b)) = [0,1,2,3] := by
  rw [mergeSort_eq]
  decide +kernel

end Iroha.Isi.Witness.AccountRekey
