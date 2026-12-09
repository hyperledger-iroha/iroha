import Sumeragi.Committee

/-! Within one height, views rotate over the non-demoted members (§2.1).
The authenticated permutation and demotion process supply this list and its first slot.
The bounds hold for every such order and every starting slot. -/
namespace Sumeragi

structure Rotation (c : Committee) where
  active : List Nat
  unique : active.Nodup
  subset : active ⊆ c.members
  /-- Demotion removes at most f members. -/
  retained : c.q ≤ active.length
  firstSlot : Nat

private theorem Rotation.moreThanFaults {c : Committee} (r : Rotation c) :
    c.f < r.active.length := by
  have h := r.retained
  have hn := c.nonempty
  unfold Committee.q Committee.f at *
  omega

def Rotation.leader {c : Committee} (r : Rotation c) (view : Nat) : Nat :=
  r.active[(r.firstSlot + view) % r.active.length]'(Nat.mod_lt _ (by have := r.moreThanFaults; omega))

/-- Cyclic addition is injective on offsets shorter than one rotation. -/
private theorem offset_injective {a b n start : Nat} (ha : a < n) (hb : b < n)
    (same : (start + a) % n = (start + b) % n) : a = b := by
  have hs := Nat.mod_lt start (by omega : 0 < n)
  rw [Nat.add_mod_eq_ite, Nat.add_mod_eq_ite, Nat.mod_eq_of_lt ha, Nat.mod_eq_of_lt hb] at same
  split at same <;> split at same <;> omega

private theorem length_of_distinct_subset {xs ys : List Nat} (distinct : xs.Nodup)
    (subset : xs ⊆ ys) : xs.length ≤ ys.length := by
  induction xs generalizing ys with
  | nil => simp
  | cons x xs ih =>
    obtain ⟨absent, tailUnique⟩ := List.nodup_cons.mp distinct
    have hx : x ∈ ys := subset (by simp)
    have tail : xs ⊆ ys.erase x := by
      intro y hy
      apply (List.mem_erase_of_ne (by rintro rfl; exact absent hy)).2
      exact subset (by simp [hy])
    have shorter := ih tailUnique tail
    rw [List.length_erase_of_mem hx] at shorter
    have positive := List.length_pos_of_mem hx
    simp only [List.length_cons]
    omega

theorem Rotation.hitsQuorum {c : Committee} (r : Rotation c) (live : Quorum c) (base : Nat) :
    ∃ k ≤ c.f, r.leader (base + k) ∈ live := by
  classical
  apply Classical.byContradiction
  intro misses
  let turns := (List.range (c.f + 1)).map (fun k => r.leader (base + k))
  have distinct : turns.Nodup := by
    apply List.pairwise_map.mpr
    apply List.Pairwise.imp_of_mem (l := List.range (c.f + 1)) _ List.pairwise_lt_range
    intro a b ma mb lt eq
    have bound := r.moreThanFaults
    have ha := List.mem_range.mp ma
    have hb := List.mem_range.mp mb
    have same := (List.getElem_inj r.unique).mp eq
    simp only [← Nat.add_assoc] at same
    have := offset_injective (by omega : a < r.active.length) (by omega : b < r.active.length) same
    omega
  let missing := c.members.filter (fun p => !live.bitmap p)
  have subset : turns ⊆ missing := by
    intro p hp
    obtain ⟨k, hk, rfl⟩ := List.mem_map.mp hp
    have mem := r.subset (List.getElem_mem (l := r.active) (n := (r.firstSlot + (base+k)) % r.active.length)
      (Nat.mod_lt _ (by have := r.moreThanFaults; omega)))
    apply List.mem_filter.mpr
    refine ⟨mem, ?_⟩
    cases h : live.bitmap (r.leader (base + k)) with
    | false => rfl
    | true => exact False.elim (misses ⟨k, Nat.le_of_lt_succ (List.mem_range.mp hk), mem, h⟩)
  have size := length_of_distinct_subset distinct subset
  have total := List.length_eq_countP_add_countP live.bitmap (l := c.members)
  rw [live.exactSize] at total
  simp only [turns, missing, List.length_map, List.length_range, ← List.countP_eq_length_filter] at size
  unfold Committee.q at total
  have complement : (fun p => decide (¬ live.bitmap p = true)) = (fun p => !live.bitmap p) := by
    funext p
    cases live.bitmap p <;> rfl
  rw [complement] at total
  omega

/-- Every eligible work holder has a turn within one complete rotation. -/
theorem Rotation.visits {c : Committee} (r : Rotation c) (base p : Nat) (hp : p ∈ r.active) :
    ∃ k < r.active.length, r.leader (base + k) = p := by
  obtain ⟨i, hi, atIndex⟩ := List.mem_iff_getElem.mp hp
  let n := r.active.length
  let start := r.firstSlot + base
  let s := start % n
  have hs : s < n := Nat.mod_lt _ (by have := r.moreThanFaults; exact Nat.zero_lt_of_lt this)
  have hi' : i < n := hi
  let k := if s ≤ i then i - s else n - s + i
  have hk : k < n := by dsimp [k]; split <;> omega
  have index : (start + k) % n = i := by
    rw [Nat.add_mod_eq_ite, Nat.mod_eq_of_lt hk]
    change (if n ≤ s + k then s + k - n else s + k) = i
    dsimp [k]
    split <;> split <;> omega
  refine ⟨k, hk, ?_⟩
  unfold leader
  simp only [← Nat.add_assoc]
  exact (List.getElem_inj r.unique).mpr index |>.trans atIndex

end Sumeragi
