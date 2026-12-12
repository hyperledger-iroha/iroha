import Iroha.Core.Catalog

/-! `List.mergeSort` with explicit fuel.

`List.merge` and `List.mergeSort` are defined by well-founded recursion, which Lean's kernel does not
unfold on two or more elements. `sortK` computes by structural recursion on the fuel and equals
`List.mergeSort` on every list and every order (`sortK_eq`): where the fuel runs out, it falls back to
the library function. -/

namespace Iroha.Isi.Witness.SortFuel

def mergeFuel {α : Type} (le : α → α → Bool) : Nat → List α → List α → List α
  | _, [], ys => ys
  | _, xs, [] => xs
  | 0, xs, ys => List.merge xs ys le
  | n+1, x :: xs, y :: ys =>
    if le x y then x :: mergeFuel le n xs (y :: ys) else y :: mergeFuel le n (x :: xs) ys

theorem mergeFuel_eq {α : Type} (le : α → α → Bool) (n : Nat) (xs ys : List α) :
    mergeFuel le n xs ys = List.merge xs ys le := by
  induction n generalizing xs ys with
  | zero => cases xs <;> cases ys <;> simp [mergeFuel]
  | succ n ih =>
    match xs, ys with
    | [], ys => simp [mergeFuel]
    | x :: xs, [] => simp [mergeFuel]
    | x :: xs, y :: ys => rw [mergeFuel, List.merge, ih, ih]

def sortFuel {α : Type} (le : α → α → Bool) : Nat → List α → List α
  | _, [] => []
  | _, [a] => [a]
  | 0, l => l.mergeSort le
  | n+1, a :: b :: xs =>
    let l := a :: b :: xs
    let r := l.splitAt ((l.length + 1) / 2)
    mergeFuel le l.length (sortFuel le n r.1) (sortFuel le n r.2)

theorem sortFuel_eq {α : Type} (le : α → α → Bool) (n : Nat) (l : List α) :
    sortFuel le n l = l.mergeSort le := by
  induction n generalizing l with
  | zero => match l with
    | [] => simp [sortFuel]
    | [a] => simp [sortFuel]
    | a :: b :: xs => rfl
  | succ n ih => match l with
    | [] => simp [sortFuel]
    | [a] => simp [sortFuel]
    | a :: b :: xs =>
      rw [sortFuel, List.mergeSort]
      simp only [mergeFuel_eq, ih]
      rfl

/-- Kernel-evaluable on lists of at most `2 ^ 12` elements. -/
def sortK {α : Type} (l : List α) (le : α → α → Bool) : List α := sortFuel le 12 l

theorem sortK_eq {α : Type} (l : List α) (le : α → α → Bool) : sortK l le = l.mergeSort le :=
  sortFuel_eq le 12 l

example : sortK [5, 1, 4, 2, 3] (fun a b => decide (a ≤ b)) = [1, 2, 3, 4, 5] := by decide +kernel

end Iroha.Isi.Witness.SortFuel
