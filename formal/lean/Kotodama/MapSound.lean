import Kotodama.ArithSound

/-!
# Finite maps
-/

namespace Kotodama
namespace FMap

/-- The contributions at other keys. -/
def eraseL (k : List Rat) : List (List Rat × Rat) → List (List Rat × Rat)
  | [] => []
  | (j, v) :: rest => if j = k then eraseL k rest else (j, v) :: eraseL k rest

theorem getL_erase (k j : List Rat) (l : List (List Rat × Rat)) :
    getL j (eraseL k l) = if k = j then 0 else getL j l := by
  induction l with
  | nil => simp [eraseL, getL]
  | cons e l ih =>
    obtain ⟨i, v⟩ := e
    simp only [eraseL]
    by_cases hk : i = k
    · subst hk
      rw [if_pos rfl, ih]
      by_cases hj : i = j
      · rw [if_pos hj, if_pos hj]
      · rw [if_neg hj, if_neg hj, getL, if_neg hj]; grind
    · rw [if_neg hk, getL, ih]
      by_cases hj : k = j
      · rw [if_pos hj, if_pos hj, if_neg (by rw [← hj]; exact hk)]; grind
      · rw [if_neg hj, if_neg hj, getL]

theorem sumL_erase (k : List Rat) (l : List (List Rat × Rat)) :
    sumL l = getL k l + sumL (eraseL k l) := by
  induction l with
  | nil => show (0 : Rat) = 0 + 0; grind
  | cons e l ih =>
    obtain ⟨i, v⟩ := e
    simp only [eraseL, sumL, getL]
    by_cases hk : i = k
    · rw [if_pos hk, if_pos hk, ih]; grind
    · rw [if_neg hk, if_neg hk, sumL, ih]; grind

theorem length_erase (k : List Rat) (l : List (List Rat × Rat)) :
    (eraseL k l).length ≤ l.length := by
  induction l with
  | nil => simp [eraseL]
  | cons e l ih =>
    simp only [eraseL]
    split
    · simp; omega
    · simp; omega

/-- Induction on the number of contributions, erasing all contributions at one key at a time. -/
theorem induction {P : List (List Rat × Rat) → Prop} (nil : P [])
    (erase : ∀ k l, P (eraseL k l) → P l) (l : List (List Rat × Rat)) : P l := by
  suffices h : ∀ n, ∀ l : List (List Rat × Rat), l.length ≤ n → P l from h _ l (Nat.le_refl _)
  intro n
  induction n with
  | zero =>
    intro l hl
    cases l with
    | nil => exact nil
    | cons e l => simp at hl
  | succ n ih =>
    intro l hl
    cases l with
    | nil => exact nil
    | cons e l =>
      apply erase e.1
      apply ih
      have := length_erase e.1 l
      simp only [eraseL, if_pos]
      simp at hl
      omega

theorem sumL_nonneg {l : List (List Rat × Rat)} (h : ∀ k, 0 ≤ getL k l) : 0 ≤ sumL l := by
  induction l using induction with
  | nil => exact Rat.le_refl
  | erase k l ih =>
    rw [sumL_erase k l]
    refine Rat.add_nonneg (h k) (ih fun j => ?_)
    rw [getL_erase]
    split
    · exact Rat.le_refl
    · exact h j

theorem sumL_int {l : List (List Rat × Rat)} (h : ∀ k, IsInt (getL k l)) : IsInt (sumL l) := by
  induction l using induction with
  | nil => exact .zero
  | erase k l ih =>
    rw [sumL_erase k l]
    refine (h k).add (ih fun j => ?_)
    rw [getL_erase]
    split
    · exact .zero
    · exact h j

/-- Sum of the values at a list of keys. -/
def total (f : List Rat → Rat) : List (List Rat) → Rat
  | [] => 0
  | k :: ks => f k + total f ks

theorem total_congr {f g : List Rat → Rat} {ks : List (List Rat)} (h : ∀ k ∈ ks, f k = g k) :
    total f ks = total g ks := by
  induction ks with
  | nil => rfl
  | cons k ks ih =>
    rw [total, total, h k (by simp), ih fun j hj => h j (by simp [hj])]

theorem total_le_sumL {l : List (List Rat × Rat)} (h : ∀ k, 0 ≤ getL k l) {ks : List (List Rat)}
    (hk : ks.Pairwise (· ≠ ·)) : total (getL · l) ks ≤ sumL l := by
  induction ks generalizing l with
  | nil => exact sumL_nonneg h
  | cons k ks ih =>
    rw [List.pairwise_cons] at hk
    rw [total, sumL_erase k l]
    have h' : ∀ j, 0 ≤ getL j (eraseL k l) := by
      intro j
      rw [getL_erase]
      split
      · exact Rat.le_refl
      · exact h j
    have ht : total (getL · l) ks = total (getL · (eraseL k l)) ks :=
      total_congr fun j hj => by rw [getL_erase, if_neg (hk.1 j hj)]
    have := ih h' hk.2
    rw [ht]
    grind

theorem sumL_zero {l : List (List Rat × Rat)} (h : ∀ k, getL k l = 0) : sumL l = 0 := by
  induction l using induction with
  | nil => rfl
  | erase k l ih =>
    rw [sumL_erase k l, h k, ih]
    · grind
    · intro j; rw [getL_erase]; split <;> simp [h]

/-- The sum of a map is the sum of its values: over any keys without repetition outside which every
value is zero. In particular it depends only on the values. -/
theorem sum_eq (m : FMap) (ks : List (List Rat)) (hk : ks.Pairwise (· ≠ ·))
    (h : ∀ k, k ∉ ks → m.get k = 0) : m.sum = total m.get ks := by
  obtain ⟨l⟩ := m
  show sumL l = total (getL · l) ks
  induction ks generalizing l with
  | nil =>
    show sumL l = 0
    replace h : ∀ k, getL k l = 0 := fun k => h k (by simp)
    exact sumL_zero h
  | cons k ks ih =>
    rw [List.pairwise_cons] at hk
    rw [total, sumL_erase k l, ih hk.2 (eraseL k l)]
    · congr 1
      exact total_congr fun j hj => by rw [getL_erase, if_neg (hk.1 j hj)]
    · intro j hj
      show getL j (eraseL k l) = 0
      rw [getL_erase]
      split
      · rfl
      · rename_i hne
        exact h j (by simp [hj]; exact fun e => hne e.symm)

/-- Maps with the same values have the same sum. -/
theorem sum_ext (m n : FMap) (h : ∀ k, m.get k = n.get k) : m.sum = n.sum := by
  obtain ⟨l⟩ := m
  obtain ⟨r⟩ := n
  show sumL l = sumL r
  replace h : ∀ k, getL k l = getL k r := h
  have hl : sumL l = sumL r := by
    induction l using induction generalizing r with
    | nil =>
      show (0 : Rat) = sumL r
      have h0 : ∀ k, getL k r = 0 := fun k => (h k).symm
      rw [show sumL r = (FMap.mk r).sum from rfl,
        sum_eq ⟨r⟩ [] List.Pairwise.nil fun k _ => h0 k]
      rfl
    | erase k l ih =>
      rw [sumL_erase k l, sumL_erase k r, h k, ih (eraseL k r)]
      intro j
      rw [getL_erase, getL_erase, h j]
  exact hl

/-! ## The map operations -/

theorem get_empty (k : List Rat) : FMap.empty.get k = 0 := rfl

theorem sum_empty : FMap.empty.sum = 0 := rfl

theorem get_store_same (m : FMap) (k : List Rat) (v : Rat) : (m.store k v).get k = v := by
  show (if k = k then v - m.get k else 0) + m.get k = v
  rw [if_pos rfl]; grind

theorem get_store_other (m : FMap) {k j : List Rat} (v : Rat) (h : k ≠ j) :
    (m.store k v).get j = m.get j := by
  show (if k = j then v - m.get k else 0) + m.get j = m.get j
  rw [if_neg h]; grind

theorem sum_store (m : FMap) (k : List Rat) (v : Rat) :
    (m.store k v).sum + m.get k = m.sum + v := by
  show v - m.get k + m.sum + m.get k = m.sum + v
  grind

theorem get_store_int {m : FMap} (hm : ∀ k, IsInt (m.get k)) {k : List Rat} {v : Rat}
    (hv : IsInt v) (j : List Rat) : IsInt ((m.store k v).get j) := by
  by_cases h : k = j
  · rw [← h, get_store_same]; exact hv
  · rw [get_store_other m v h]; exact hm j

end FMap
end Kotodama
