import Iroha.Isi.Runtime.Common

/-! Full-committee coverage (`checkpoint::covered`): a valid `3f+1` committee of distinct keys and
exactly one valid statement from every member. Signature checks are a parameter. -/

namespace Iroha.Isi.Runtime

/-- `is_valid_committee_size`: `3f+1` with `1 ≤ f ≤ 10`. -/
def committeeSize (n : Nat) : Bool := decide (4 ≤ n) && decide (n ≤ 31) && n % 3 == 1

def distinct : List Nat → Bool
  | [] => true
  | x :: xs => !xs.contains x && distinct xs

/-- The statement loop with its `seen` set. -/
def statementsOk {S : Type} (committee : List Nat) (who : S → Nat) (valid : S → Bool) :
    List Nat → List S → Bool
  | _, [] => true
  | seen, s :: ss => valid s && committee.contains (who s) && !seen.contains (who s) &&
      statementsOk committee who valid (who s :: seen) ss

def coverage {S : Type} (committee : List Nat) (who : S → Nat) (valid : S → Bool)
    (ss : List S) : Guards :=
  [(committeeSize committee.length, .policy), (distinct committee, .policy),
   (ss.length == committee.length, .verification),
   (statementsOk committee who valid [] ss, .verification)]

theorem distinct_nodup {l : List Nat} (h : distinct l = true) : l.Nodup := by
  induction l with
  | nil => exact List.nodup_nil
  | cons x xs ih =>
    simp only [distinct, Bool.and_eq_true, Bool.not_eq_true'] at h
    refine List.nodup_cons.2 ⟨?_, ih h.2⟩
    intro hm
    have := List.contains_iff_mem.2 hm
    rw [h.1] at this; cases this

theorem statementsOk_spec {S : Type} {committee : List Nat} {who : S → Nat} {valid : S → Bool} :
    ∀ {ss : List S} {seen : List Nat}, statementsOk committee who valid seen ss = true →
      (ss.map who).Nodup ∧ (∀ s ∈ ss, valid s = true ∧ who s ∈ committee ∧ who s ∉ seen)
  | [], _, _ => ⟨List.nodup_nil, fun _ h => by cases h⟩
  | s :: ss, seen, h => by
    simp only [statementsOk, Bool.and_eq_true, Bool.not_eq_true', and_assoc] at h
    obtain ⟨h1, h2, h3, h4⟩ := h
    obtain ⟨n, all⟩ := statementsOk_spec h4
    have ns : who s ∉ seen := by
      intro hm; rw [List.contains_iff_mem.2 hm] at h3; cases h3
    refine ⟨List.nodup_cons.2 ⟨?_, n⟩, ?_⟩
    · intro hm
      obtain ⟨t, ht, e⟩ := List.mem_map.1 hm
      exact (all t ht).2.2 (by rw [e]; exact List.mem_cons_self)
    · intro t ht
      rcases List.mem_cons.1 ht with rfl | ht
      · exact ⟨h1, List.contains_iff_mem.1 h2, ns⟩
      · obtain ⟨a, b, c⟩ := all t ht
        exact ⟨a, b, fun hm => c (List.mem_cons_of_mem _ hm)⟩

/-- Pigeonhole: distinct members, as many as the committee, are the whole committee. -/
theorem covers_all {l m : List Nat} (hl : l.Nodup) (sub : ∀ x ∈ l, x ∈ m)
    (len : m.length ≤ l.length) : ∀ x ∈ m, x ∈ l := by
  induction l generalizing m with
  | nil =>
    intro x hx
    cases m with
    | nil => exact hx
    | cons y ys => simp at len
  | cons a l ih =>
    obtain ⟨na, hl'⟩ := List.nodup_cons.1 hl
    have ham : a ∈ m := sub a List.mem_cons_self
    intro x hx
    by_cases e : x = a
    · rw [e]; exact List.mem_cons_self
    · refine List.mem_cons_of_mem _ (ih hl' (m := m.erase a) ?_ ?_ x ?_)
      · intro y hy
        have hya : y ≠ a := fun q => na (q ▸ hy)
        exact (List.mem_erase_of_ne hya).2 (sub y (List.mem_cons_of_mem _ hy))
      · rw [List.length_erase_of_mem ham]
        simp only [List.length_cons] at len; omega
      · exact (List.mem_erase_of_ne e).2 hx

/-- Every committee member made exactly one valid statement and nobody else made any. -/
theorem coverage_full {S : Type} {committee : List Nat} {who : S → Nat} {valid : S → Bool}
    {ss : List S} (h : ∀ g ∈ coverage committee who valid ss, g.1 = true) :
    committeeSize committee.length = true ∧ committee.Nodup ∧ (ss.map who).Nodup ∧
      (∀ m ∈ committee, ∃ s ∈ ss, who s = m ∧ valid s = true) ∧
      (∀ s ∈ ss, who s ∈ committee ∧ valid s = true) := by
  simp only [coverage, List.forall_mem_cons, List.not_mem_nil, false_implies, implies_true,
    and_true, beq_iff_eq] at h
  obtain ⟨h1, h2, h3, h4⟩ := h
  obtain ⟨n, all⟩ := statementsOk_spec h4
  refine ⟨h1, distinct_nodup h2, n, ?_, fun s hs => ⟨(all s hs).2.1, (all s hs).1⟩⟩
  intro m hm
  have := covers_all n (m := committee) (by
    intro x hx; obtain ⟨t, ht, rfl⟩ := List.mem_map.1 hx; exact (all t ht).2.1)
    (by simp [h3]) m hm
  obtain ⟨t, ht, e⟩ := List.mem_map.1 this
  exact ⟨t, ht, e, (all t ht).1⟩

end Iroha.Isi.Runtime
