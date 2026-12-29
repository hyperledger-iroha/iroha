import FastpqFundedRotations
import FastpqFundedSize
import FastpqFundedCover

/-! At each allocator boundary the root reaches exactly the live slots.
A detached slot is allowed inside a recursive edit, never between calls. -/
namespace Fastpq.Security.FundedStorage
open FundedTree
open FundedArena (Arena Valid Edits Active)
open FundedRotations (View)
open FundedBalance (AVL)
set_option maxHeartbeats 1400000
set_option maxRecDepth 8192

structure Holds (a : Arena) (t : Tree) : Prop where
  stored : ∃ fs ids, Valid a fs ∧ View a a.root t ids
  live : a.live = (items t).length
  avl : AVL t
  ordered : Ordered t

variable {a b : Arena} {t : Tree}

theorem rooted {fs ids j} (valid : Valid b fs) (view : View b j t ids)
    (live : b.live = (items t).length) (avl : AVL t) (ord : Ordered t) :
    Holds {b with root := j} t := by
  have h : Valid {b with root := j} fs :=
    ⟨valid.limit,valid.held,valid.layout,valid.cap,valid.count,valid.head,valid.links,
      valid.unique,valid.occupied⟩
  exact ⟨⟨fs,ids,h,FundedRotations.transported view (fun _ _ => rfl)⟩,live,avl,ord⟩

theorem initial {budget pool count credits loc rem}
    (hold : FundedArena.reserve budget pool count credits loc = .ready a rem) :
    Holds a .nil := by
  have valid := (FundedArena.prepaid hold).1
  have base : a.live = 0 ∧ a.root = FundedArena.sentinel := by
    unfold FundedArena.reserve at hold
    dsimp only at hold
    split at hold
    · contradiction
    split at hold
    · contradiction
    split at hold
    · contradiction
    split at hold
    · cases hold; exact ⟨rfl,rfl⟩
    split at hold
    · contradiction
    cases hold; exact ⟨rfl,rfl⟩
  exact ⟨⟨[],[],valid,by rw [base.2];exact .nil⟩,base.1,FundedBalance.empty,by simp [Ordered,items]⟩

private theorem cardinal {xs : List Nat} (nd : xs.Nodup) (n : Nat)
    (bound : ∀ k ∈ xs, k < n) : xs.length ≤ n := by
  suffices h : ∀ ys : List Nat, xs ⊆ ys → xs.length ≤ ys.length from
    by simpa using h (List.range n) (fun k hk => List.mem_range.mpr (bound k hk))
  clear bound
  induction xs with
  | nil => exact fun _ _ => Nat.zero_le _
  | cons x xs ih =>
    obtain ⟨ne,nodup⟩ := List.nodup_cons.mp nd
    intro ys h
    have here : x ∈ ys := h List.mem_cons_self
    have smaller := ih nodup (ys.erase x) (by
      intro j hj
      apply (List.mem_erase_of_ne (by rintro rfl; exact ne hj)).mpr
      exact h (List.mem_cons_of_mem x hj))
    rw [List.length_erase_of_mem here] at smaller
    cases ys <;> simp_all

theorem exact_slots {fs ids} (valid : Valid a fs) (view : View a a.root t ids)
    (live : a.live = (items t).length) (k : Nat) : Active a k ↔ k ∈ ids := by
  obtain ⟨nd,len,active⟩ := FundedRotations.ownership view
  refine ⟨fun hk => ?_,active k⟩
  obtain ⟨bound,busy⟩ := (FundedArena.partition valid).mp hk
  by_cases h : k ∈ ids
  · exact h
  have disj : (ids ++ fs).Nodup := by
    refine List.nodup_append.mpr ⟨nd,valid.unique,?_⟩
    intro i hi j hj eq
    exact ((FundedArena.partition valid).mp (active i hi)).2 (eq.symm ▸ hj)
  have all : (k :: (ids ++ fs)).Nodup := List.nodup_cons.mpr (And.intro (by simp [h,busy]) disj)
  have cap := cardinal all a.nodes.length (by
    intro i hi
    rcases List.mem_cons.mp hi with rfl|inside
    · exact bound
    rcases List.mem_append.mp inside with hv|hf
    · exact ((FundedArena.partition valid).mp (active _ hv)).1
    have aux : ∀ ns : List FundedArena.Interval, ∀ gs, FundedArena.chain ns gs →
        i ∈ gs → i < ns.length := by
      intro ns gs
      induction gs with
      | nil => simp
      | cons j js ih =>
        intro link mem
        rcases List.mem_cons.mp mem with rfl|tail
        · exact (List.getElem?_eq_some_iff.mp link.1).choose
        exact ih link.2 tail
    exact aux _ _ valid.links hf)
  have count := valid.count
  rw [List.length_cons,List.length_append] at cap
  omega

end Fastpq.Security.FundedStorage
