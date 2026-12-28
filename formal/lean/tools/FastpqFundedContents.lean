import FastpqFundedTree

/-! Rotation, insertion and deletion preserve the interval inventory.
The deletion of a node with two children copies both endpoints from
its successor, then removes exactly that successor from the right. -/
namespace Fastpq.Security.FundedContents
open FundedTree
set_option maxHeartbeats 1500000
set_option maxRecDepth 8192

theorem left (t : Tree) : items (rotL t) = items t := by
  cases t with
  | nil => rfl
  | node a x r => cases r <;> simp [rotL,items]

theorem right (t : Tree) : items (rotR t) = items t := by
  cases t with
  | nil => rfl
  | node l x c => cases l <;> simp [rotR,items]

theorem rotated (l : Tree) (x : Span) (r : Tree) :
    items (rebalance l x r) = items (.node l x r) := by
  unfold rebalance
  split
  · cases l with
    | nil => rfl
    | node a z b => dsimp only; split <;> simp only [right,items,left]
  split
  · cases r with
    | nil => rfl
    | node a z b => dsimp only; split <;> simp only [left,items,right]
  rfl

theorem node {l x r} : Ordered (.node l x r) ↔ Ordered l ∧ Ordered r ∧
    (∀ y ∈ items l, y.lo < x.lo) ∧ (∀ y ∈ items r, x.lo < y.lo) := by
  simp only [Ordered,items,List.pairwise_append,List.pairwise_cons]
  constructor
  · rintro ⟨a,⟨b,c⟩,d⟩
    exact ⟨a,c,fun y hy => d y hy x (by simp),b⟩
  · rintro ⟨a,c,d,b⟩
    refine ⟨a,⟨b,c⟩,fun y hy z hz => ?_⟩
    rcases List.mem_cons.mp hz with rfl | hz
    · exact d y hy
    exact Nat.lt_trans (d y hy) (b z hz)

theorem balance {l x r} : Ordered (rebalance l x r) ↔ Ordered (.node l x r) := by
  unfold Ordered
  rw [rotated]

theorem member {l x r y} :
    y ∈ items (.node l x r) ↔ y ∈ items l ∨ y = x ∨ y ∈ items r := by
  simp only [items,List.mem_append,List.mem_cons]

theorem key {t : Tree} (ok : Ordered t) {x y : Span} (a : x ∈ items t)
    (b : y ∈ items t) (same : x.lo = y.lo) : x = y := by
  induction t with
  | nil => contradiction
  | node l z r il ir =>
    obtain ⟨ol,orr,lt,gt⟩ := node.mp ok
    rcases member.mp a with ax|rfl|ax <;> rcases member.mp b with by'|rfl|by'
    · exact il ol ax by'
    · have := lt _ ax; omega
    · have := lt _ ax; have := gt _ by'; omega
    · have := lt _ by'; omega
    · rfl
    · have := gt _ by'; omega
    · have := gt _ ax; have := lt _ by'; omega
    · have := gt _ ax; omega
    · exact ir orr ax by'

theorem head (t : Tree) : minimum t = (items t).head? := by
  induction t with
  | nil => rfl
  | node l x r ih _ => rw [minimum,items,List.head?_append,ih]; rfl

theorem least {r : Tree} {y} (ok : Ordered r) (first : minimum r = some y) :
    y ∈ items r ∧ ∀ z ∈ items r, z = y ∨ y.lo < z.lo := by
  rw [head,List.head?_eq_some_iff] at first
  obtain ⟨xs,h⟩ := first
  unfold Ordered at ok
  rw [h,List.pairwise_cons] at ok
  rw [h]
  exact ⟨by simp,fun z hz => (List.mem_cons.mp hz).imp_right (ok.1 z)⟩

theorem added {t : Tree} (ok : Ordered t) (x : Span)
    (fresh : ∀ z ∈ items t, z.lo ≠ x.lo) :
    Ordered (add t x) ∧ ∀ z, z ∈ items (add t x) ↔ z = x ∨ z ∈ items t := by
  induction t with
  | nil => simp [add,Ordered,items]
  | node l y r il ir =>
    obtain ⟨ol,orr,lt,gt⟩ := node.mp ok
    have ne := fresh y (member.mpr (.inr (.inl rfl)))
    rw [add]
    split
    · rename_i before
      obtain ⟨a,b⟩ := il ol fun z hz => fresh z (member.mpr (.inl hz))
      refine ⟨balance.mpr (node.mpr ⟨a,orr,fun z hz => ?_,gt⟩),fun z => ?_⟩
      · rcases (b z).mp hz with rfl|old
        · exact before
        exact lt _ old
      rw [rotated,member,member,b]
      exact or_assoc
    split
    · omega
    obtain ⟨a,b⟩ := ir orr fun z hz => fresh z (member.mpr (.inr (.inr hz)))
    refine ⟨balance.mpr (node.mpr ⟨ol,a,lt,fun z hz => ?_⟩),fun z => ?_⟩
    · rcases (b z).mp hz with rfl|old
      · omega
      exact gt _ old
    rw [rotated,member,member,b]
    grind only

private theorem eraseRoot (l : Tree) (x : Span) (r : Tree)
    (ok : Ordered (.node l x r))
    (ir : ∀ k, Ordered (erase r k) ∧ ∀ z, z ∈ items (erase r k) ↔ z.lo ≠ k ∧ z ∈ items r) :
    let out := match l, minimum r with
      | .nil, _ => r
      | _, none => l
      | _, some y => rebalance l y (erase r y.lo)
    Ordered out ∧ ∀ z, z ∈ items out ↔ z.lo ≠ x.lo ∧ z ∈ items (.node l x r) := by
  obtain ⟨ol,orr,lt,gt⟩ := node.mp ok
  cases l with
  | nil =>
    refine ⟨orr, fun z => ?_⟩
    rw [member]; simp only [items,List.not_mem_nil,false_or]
    exact ⟨fun h => ⟨Nat.ne_of_gt (gt z h),.inr h⟩,fun ⟨ne,h⟩ => h.resolve_left (by rintro rfl; exact ne rfl)⟩
  | node a v b =>
    cases first : minimum r with
    | none =>
      have empty : items r = [] := by simpa only [head,List.head?_eq_none_iff] using first
      refine ⟨ol, fun z => ?_⟩
      rw [member (x := x),empty]
      simp only [List.not_mem_nil,or_false]
      exact ⟨fun h => ⟨Nat.ne_of_lt (lt z h),.inl h⟩,fun ⟨ne,h⟩ => h.resolve_right (by rintro rfl; exact ne rfl)⟩
    | some y =>
      obtain ⟨here,low⟩ := least orr first
      obtain ⟨ordered,remaining⟩ := ir y.lo
      refine ⟨balance.mpr (node.mpr ⟨ol,ordered,fun z hz => Nat.lt_trans (lt z hz) (gt y here),
        fun z hz => ?_⟩),fun z => ?_⟩
      · obtain ⟨ne,old⟩ := (remaining z).mp hz
        exact (low z old).resolve_left (by rintro rfl; exact ne rfl)
      dsimp only
      rw [rotated,member,remaining,member (x := x)]
      constructor
      · rintro (h|rfl|⟨_,h⟩)
        · exact ⟨Nat.ne_of_lt (lt z h),.inl h⟩
        · exact ⟨Nat.ne_of_gt (gt _ here),.inr (.inr here)⟩
        exact ⟨Nat.ne_of_gt (gt z h),.inr (.inr h)⟩
      · rintro ⟨ne,h|rfl|h⟩
        · exact .inl h
        · exact False.elim (ne rfl)
        rcases low z h with he|after
        · exact .inr (.inl he)
        exact .inr (.inr ⟨Nat.ne_of_gt after,h⟩)

theorem erased {t : Tree} (ok : Ordered t) (k : Nat) :
    Ordered (erase t k) ∧ ∀ z, z ∈ items (erase t k) ↔ z.lo ≠ k ∧ z ∈ items t := by
  induction t generalizing k with
  | nil => simp [Ordered,erase,items]
  | node l x r il ir =>
    obtain ⟨ol,orr,lt,gt⟩ := node.mp ok
    by_cases before : k < x.lo
    · simp only [erase,before,↓reduceIte]
      obtain ⟨ord,rest⟩ := il ol k
      refine ⟨balance.mpr (node.mpr ⟨ord,orr,fun z h => lt _ ((rest z).mp h).2,gt⟩),fun z => ?_⟩
      rw [rotated,member,member,rest]
      have safe : z ∈ items r → z.lo ≠ k := fun hz => Nat.ne_of_gt (Nat.lt_trans before (gt z hz))
      grind only
    by_cases after : x.lo < k
    · simp only [erase,before,after,↓reduceIte]
      obtain ⟨ord,rest⟩ := ir orr k
      refine ⟨balance.mpr (node.mpr ⟨ol,ord,lt,fun z h => gt _ ((rest z).mp h).2⟩),fun z => ?_⟩
      rw [rotated,member,member,rest]
      have safe : z ∈ items l → z.lo ≠ k := fun hz => Nat.ne_of_lt (Nat.lt_trans (lt z hz) after)
      grind only
    have e : k = x.lo := by omega
    subst k
    have root := eraseRoot _ _ _ ok (ir orr)
    unfold erase
    simp only [Nat.lt_irrefl,↓reduceIte]
    cases l <;> cases h : minimum r <;> simp only [h] at root <;> exact root

end Fastpq.Security.FundedContents
