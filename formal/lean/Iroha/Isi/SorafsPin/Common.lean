import Iroha.Core.Catalog

/-!
# Shared vocabulary of the SoraFS pin models

Association tables, machine-integer bounds and SoraFS permission names. A table keeps one entry
per written key: `put` replaces the first entry of its key and `del` removes every one, so a table
built from the empty one never holds two entries of one key and iteration agrees with `get`.
-/

namespace Iroha.Isi.SorafsPin

/-- A keyed `World` table. -/
abbrev Table (κ α : Type) := List (κ × α)

namespace Table
variable {κ α : Type} [DecidableEq κ]

def get : Table κ α → κ → Option α
  | [], _ => none
  | (k, v) :: t, j => if k = j then some v else get t j

def put : Table κ α → κ → α → Table κ α
  | [], j, v => [(j, v)]
  | (k, u) :: t, j, v => if k = j then (j, v) :: t else (k, u) :: put t j v

/-- Remove every entry of one key. -/
def del (t : Table κ α) (j : κ) : Table κ α := t.filter (fun e => e.1 ≠ j)

@[simp] theorem get_nil (j : κ) : get ([] : Table κ α) j = none := rfl

@[simp] theorem get_put (t : Table κ α) (j k : κ) (v : α) :
    get (put t j v) k = if j = k then some v else get t k := by
  induction t with
  | nil => simp [put, get]
  | cons e t ih =>
    obtain ⟨x, u⟩ := e
    by_cases hx : x = j
    · subst hx; by_cases hk : x = k <;> simp [put, get, hk]
    · by_cases hk : x = k
      · subst hk
        have : ¬ j = x := fun h => hx h.symm
        simp [put, get, hx, this]
      · simp [put, get, hx, hk, ih]

@[simp] theorem get_del (t : Table κ α) (j k : κ) :
    get (del t j) k = if j = k then none else get t k := by
  induction t with
  | nil => simp [del]
  | cons e t ih =>
    obtain ⟨x, u⟩ := e
    by_cases hx : x = j
    · subst hx
      have : del ((x, u) :: t) x = del t x := by simp [del]
      rw [this, ih]
      by_cases hk : x = k <;> simp [get, hk]
    · have : del ((x, u) :: t) j = (x, u) :: del t j := by simp [del, hx]
      rw [this]
      by_cases hk : x = k
      · subst hk
        have : ¬ j = x := fun h => hx h.symm
        simp [get, this]
      · simp [get, hk, ih]

theorem mem_of_get (t : Table κ α) (j : κ) (u : α) (h : get t j = some u) : (j, u) ∈ t := by
  induction t with
  | nil => simp at h
  | cons e t ih =>
    obtain ⟨x, y⟩ := e
    by_cases hx : x = j
    · subst hx; simp [get] at h; subst h; simp
    · simp [get, hx] at h; exact List.mem_cons_of_mem _ (ih h)

/-- Sum of a weight over all entries. -/
def sum (f : α → Nat) : Table κ α → Nat
  | [] => 0
  | (_, v) :: t => f v + sum f t

omit [DecidableEq κ] in
theorem sum_mem_le (f : α → Nat) {t : Table κ α} {e : κ × α} (h : e ∈ t) : f e.2 ≤ sum f t := by
  induction t with
  | nil => cases h
  | cons x t ih =>
    rcases List.mem_cons.1 h with rfl | h
    · simp [sum]
    · have := ih h; simp [sum]; omega

theorem sum_put_new (f : α → Nat) (t : Table κ α) (j : κ) (v : α) (h : get t j = none) :
    sum f (put t j v) = sum f t + f v := by
  induction t with
  | nil => simp [put, sum]
  | cons e t ih =>
    obtain ⟨x, u⟩ := e
    by_cases hx : x = j
    · simp [get, hx] at h
    · simp only [get, hx, if_false] at h
      simp only [put, hx, if_false, sum, ih h]; omega

/-- Replacing one entry changes a weighted sum by exactly the difference of that entry. -/
theorem sum_put_old (f : α → Nat) (t : Table κ α) (j : κ) (u v : α) (h : get t j = some u) :
    sum f (put t j v) + f u = sum f t + f v := by
  induction t with
  | nil => simp at h
  | cons e t ih =>
    obtain ⟨x, y⟩ := e
    by_cases hx : x = j
    · simp only [get, hx, if_true, Option.some.injEq] at h; subst h
      simp only [put, hx, if_true, sum]; omega
    · simp only [get, hx, if_false] at h
      have := ih h
      simp only [put, hx, if_false, sum]; omega

/-- The keys of the table, in storage order. -/
def keys (t : Table κ α) : List κ := t.map Prod.fst

theorem get_none_of_not_mem {t : Table κ α} {j : κ} (h : j ∉ t.keys) : get t j = none := by
  induction t with
  | nil => rfl
  | cons e t ih =>
    simp only [keys, List.map_cons, List.mem_cons, not_or] at h
    have : ¬ e.1 = j := fun he => h.1 he.symm
    obtain ⟨x, u⟩ := e
    simp only [get]; rw [if_neg this]; exact ih h.2

theorem keys_put (t : Table κ α) (j : κ) (v : α) :
    (put t j v).keys = if j ∈ t.keys then t.keys else t.keys ++ [j] := by
  induction t with
  | nil => simp [put, keys]
  | cons e t ih =>
    obtain ⟨x, u⟩ := e
    by_cases hx : x = j
    · subst hx; simp [put, keys]
    · have hj : ¬ j = x := fun h => hx h.symm
      by_cases hm : j ∈ keys t
      · simp [put, hx, keys] at ih ⊢
        simp [keys] at hm; simp [hm] at ih; simp [ih, hm]
      · simp [put, hx, keys] at ih ⊢
        simp [keys] at hm; simp [hm] at ih; simp [ih, hm, hj]

theorem nodup_put {t : Table κ α} (h : t.keys.Nodup) (j : κ) (v : α) : (put t j v).keys.Nodup := by
  rw [keys_put]
  split
  · exact h
  · rename_i hj
    rw [List.nodup_append]
    refine ⟨h, by simp, ?_⟩
    intro a ha b hb hab
    simp at hb
    exact hj (hb ▸ hab ▸ ha)

theorem nodup_del {t : Table κ α} (h : t.keys.Nodup) (j : κ) : (del t j).keys.Nodup :=
  List.Nodup.sublist ((List.filter_sublist).map _) h

theorem get_of_mem {t : Table κ α} (hn : t.keys.Nodup) {j : κ} {v : α} (h : (j, v) ∈ t) :
    get t j = some v := by
  induction t with
  | nil => cases h
  | cons e t ih =>
    obtain ⟨x, u⟩ := e
    simp only [keys, List.map_cons, List.nodup_cons] at hn
    rcases List.mem_cons.1 h with he | h
    · cases he; simp [get]
    · have : ¬ x = j := fun hx => hn.1 (hx ▸ List.mem_map_of_mem (f := Prod.fst) h)
      simp [get, this]; exact ih hn.2 h

theorem sum_del (f : α → Nat) {t : Table κ α} (hn : t.keys.Nodup) {j : κ} {u : α}
    (h : get t j = some u) : sum f (del t j) + f u = sum f t := by
  induction t with
  | nil => simp at h
  | cons e t ih =>
    obtain ⟨x, y⟩ := e
    simp only [keys, List.map_cons, List.nodup_cons] at hn
    by_cases hx : x = j
    · subst hx
      simp only [get, if_true, Option.some.injEq] at h; subst h
      have hs : del ((x, y) :: t) x = t := by
        simp only [del, List.filter_cons, ne_eq, decide_not, decide_true, Bool.not_true,
          Bool.false_eq_true, if_false]
        rw [List.filter_eq_self]
        intro a ha
        have : ¬ a.1 = x := fun he => hn.1 (he ▸ List.mem_map_of_mem (f := Prod.fst) ha)
        simp [this]
      rw [hs]; simp only [sum]; omega
    · simp only [get, hx, if_false] at h
      have hd : del ((x, y) :: t) j = (x, y) :: del t j := by simp [del, hx]
      rw [hd]
      have := ih hn.2 h
      simp only [sum]; omega

end Table

def u8Max : Nat := 255
def u16Max : Nat := 65535
def u32Max : Nat := 4294967295
def u64Max : Nat := 18446744073709551615

/-- Saturating machine addition. -/
def satAdd (m a b : Nat) : Nat := if a + b ≤ m then a + b else m

/-- A unit-payload permission token (`has_sorafs_permission`). -/
def unitPerm (name : String) : Perm := { name := name }

/-- The handler's guard on the Initial executor: the instruction is admitted at genesis only. -/
def genesisOnly {σ : Type} (genesis : Bool) (p : Prog σ Unit) : Prog σ Unit := do
  require genesis .unauthorized
  p

theorem genesisOnly_post {σ : Type} (p : Prog σ Unit) (w : World σ) :
    (genesisOnly false p).run w = .error .unauthorized := by
  simp [genesisOnly]

end Iroha.Isi.SorafsPin
