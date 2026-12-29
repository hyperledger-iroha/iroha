import FastpqFundedStorage

/-! Interval indices in the initialized prefix of the funded path arena.
Live child links follow the tree view. A vacant slot stores the next
free index in its left field and the sentinel in its right field. -/
namespace Fastpq.Security.FundedPointers
open FundedArena (Arena Interval sentinel chain first)
open FundedTree (Tree)
open FundedRotations (View)
open FundedStorage (Holds)

def Link (a : Arena) (i : Nat) : Prop := i = sentinel ∨ i < a.nodes.length

private theorem root_link {a i t ids} (v : View a i t ids) : Link a i := by
  cases v with
  | nil => exact .inl rfl
  | node _ read => exact .inr (List.getElem?_eq_some_iff.mp read).choose

private theorem free_link {a : Arena} {fs} (c : chain a.nodes fs) :
    Link a (first fs) := by
  cases fs with
  | nil => exact .inl rfl
  | cons j js => exact .inr (List.getElem?_eq_some_iff.mp c.1).choose

private theorem live_links {a j t ids} (v : View a j t ids)
    {i : Nat} {n : Interval} (r : a.nodes[i]? = some n) (mem : i ∈ ids) :
    Link a n.left ∧ Link a n.right := by
  induction v with
  | nil => contradiction
  | @node k m l x u ls rs _ read _ _ _ vl vr il ir =>
    rcases List.mem_append.mp mem with left | rest
    · exact il left
    rcases List.mem_cons.mp rest with rfl | right
    · cases Option.some.inj (read.symm.trans r)
      exact ⟨root_link vl,root_link vr⟩
    exact ir right

private theorem free_links {a : Arena} {i fs} {n : Interval}
    (c : chain a.nodes fs) (r : a.nodes[i]? = some n) (mem : i ∈ fs) :
    Link a n.left ∧ n.right = sentinel := by
  induction fs with
  | nil => contradiction
  | cons j js ih =>
    rcases List.mem_cons.mp mem with rfl | tail
    · cases Option.some.inj (c.1.symm.trans r)
      exact ⟨free_link c.2,rfl⟩
    exact ih c.2 tail

theorem links {a : Arena} {t : Tree} {i : Nat} {n : Interval}
    (h : Holds a t) (r : a.nodes[i]? = some n) : Link a n.left ∧ Link a n.right := by
  obtain ⟨fs,ids,ok,v⟩ := h.stored
  by_cases free : i ∈ fs
  · obtain ⟨left,right⟩ := free_links ok.links r free
    exact ⟨left,.inl right⟩
  exact live_links v r ((FundedStorage.exact_slots ok v h.live i).mp
    ⟨n,r,ok.occupied i n r free⟩)

theorem head_links {a : Arena} {t : Tree} (h : Holds a t) :
    Link a a.root ∧ Link a a.free := by
  obtain ⟨fs,ids,ok,v⟩ := h.stored
  rw [ok.head]
  exact ⟨root_link v,free_link ok.links⟩

theorem fits {a : Arena} {t : Tree} {i : Nat} (h : Holds a t)
    (p : Link a i) : i < 2^64 := by
  obtain ⟨_,_,ok,_⟩ := h.stored
  have size := Nat.le_trans ok.cap ok.limit
  have last : sentinel < 2^64 := by decide
  rcases p with rfl | inside
  · exact last
  exact Nat.lt_trans inside (Nat.lt_of_le_of_lt size last)

theorem fields {a : Arena} {t : Tree} {i : Nat} {n : Interval}
    (h : Holds a t) (r : a.nodes[i]? = some n) : n.left < 2^64 ∧ n.right < 2^64 :=
  ⟨fits h (links h r).1,fits h (links h r).2⟩

theorem heads {a : Arena} {t : Tree} (h : Holds a t) :
    a.root < 2^64 ∧ a.free < 2^64 :=
  ⟨fits h (head_links h).1,fits h (head_links h).2⟩

end Fastpq.Security.FundedPointers
