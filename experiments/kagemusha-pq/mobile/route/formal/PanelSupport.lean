import Panel
import Support

/-!
Connect the panel identities to the physical scatter of the compact source.
The only layout hypotheses are the existing rank rule and the occupied
prefix bound. Ordinary entries, labels, their anchor corrections and the
eighteen free mask entries all miss the reserved interval.
-/
namespace Gap.Panel
open Lean.Grind
open Support (Spot Cell Layout spots free raw compact expand)
variable {K : Type} [Field K]

/-- Both the positive entry and its possible subtraction miss index i. -/
private def misses (i : Nat) (s : Spot) := i ≠ s.1 ∧ ∀ a ∈ s.2, i ≠ a

set_option maxRecDepth 8000 in
set_option maxHeartbeats 2000000 in
private theorem label_bounds :
    ∀ s ∈ spots, (s.1 < base ∨ base + 64 ≤ s.1) ∧ ∀ a ∈ s.2, a < base := by
  decide +kernel

private theorem ordinary {pos : Nat → Nat} (ok : Layout pos) (k : Nat) (hk : k < Support.words) :
    pos k < base := by
  have h := (ok k hk).1
  have n : Support.before (pos k) ≤ 92 := by
    rw [← Support.labels.2.1]
    exact List.countP_le_length
  unfold base
  unfold Support.words at hk
  omega

omit [Field K] in
private theorem all_miss {pos : Nat → Nat} (ok : Layout pos) (o : Nat)
    (v p b : Nat → K) (small : o ≤ Support.core) (j : Nat) (hj : j < 64) :
    ∀ z ∈ compact pos o v p b, misses (base+j) z.1 := by
  have bound (s n : Nat) (lim : s+n ≤ Support.words) :
      ∀ z ∈ raw pos v s n, misses (base+j) z.1 := by
    intro z hz
    obtain ⟨i,hi,rfl⟩ := List.mem_map.mp hz
    obtain ⟨k,hk,e⟩ := List.mem_range'.mp hi
    have lt := ordinary ok i (by omega)
    change misses (base+j) (pos i,none)
    exact ⟨by dsimp; omega, by simp⟩
  intro z hz
  simp only [compact,List.mem_append] at hz
  rcases hz with (h|h)|h
  · exact bound 0 o (by unfold Support.core at small; omega) z h
  · exact bound Support.core (Support.words-Support.core) (by unfold Support.core; omega) z h
  · rcases List.mem_append.mp h with h|h
    · obtain ⟨s,hs,rfl⟩ := List.mem_map.mp h
      obtain ⟨l,r⟩ := label_bounds s hs
      change misses (base+j) s
      exact ⟨by omega,fun a ha => by have := r a ha; omega⟩
    · obtain ⟨i,_,rfl⟩ := List.mem_map.mp h
      change misses (base+j) (free+i,none)
      have bound : base + 64 = free := layout.2.1
      exact ⟨by dsimp; omega,by simp⟩

private theorem empty_entry (s : Spot) (v : K) (i : Nat) (h : misses i s) :
    Support.entry s v i = 0 := by
  obtain ⟨p,_|a⟩ := s
  · simp only [Support.entry,Support.bump,if_neg h.1]
  · have ne : i ≠ a := h.2 a (by simp)
    simp only [Support.entry,Support.bump,if_neg h.1,if_neg ne]
    grind

private theorem empty_sum (xs : List (Cell K)) (i : Nat)
    (h : ∀ z ∈ xs, misses i z.1) : expand xs i = 0 := by
  induction xs with
  | nil => rfl
  | cons z xs ih =>
    obtain ⟨s,v⟩ := z
    rw [expand,empty_entry s v i (h _ List.mem_cons_self),
      ih (fun t ht => h t (List.mem_cons_of_mem _ ht))]
    grind

/-- In particular no extra zero hypothesis on the compact witness is needed. -/
theorem compact_vacant {pos : Nat → Nat} (ok : Layout pos) (o : Nat)
    (v p b : Nat → K) (small : o ≤ Support.core) :
    vacant (expand (compact pos o v p b)) :=
  fun j hj => empty_sum _ _ (all_miss ok o v p b small j hj)

private theorem dot_order (x w : Nat → K) (n : Nat) :
    Gap.dot x w n = Support.dot w x n := by
  induction n with
  | zero => rfl
  | succ n ih => rw [Gap.dot,Support.dot,ih]; grind

/-- The compact projection includes subtraction at both physical anchors. -/
theorem compact_packing {pos : Nat → Nat} (ok : Layout pos) (o : Nat)
    (v p b A L R w c : Nat → K) (small : o ≤ Support.core) :
    let xs := compact pos o v p b
    Gap.dot (Y (expand xs) A L R) (W w c) (2^20) =
      Support.project w xs + Gap.dot A c 29 := by
  dsimp only
  rw [packing _ _ _ _ _ _ (compact_vacant ok o v p b small),dot_order]
  exact congrArg (fun t => t + Gap.dot A c 29)
    (Support.transpose w _ (Support.compact_range ok o v p b small))

end Gap.Panel
#print axioms Gap.Panel.compact_vacant
#print axioms Gap.Panel.compact_packing
