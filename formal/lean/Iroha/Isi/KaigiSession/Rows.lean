import Iroha.Isi.Game.Basic

/-! Rows of one Kaigi call that are keyed by an account: retained seats, one roster page, deposits.
The ledger keeps them in ordered tables, and a roster page is a strictly sorted vector. Both are
modelled as an association list in owner order, so that the number of rows, a sum over them and "the
first 256 rows" have their exact meaning. -/

namespace Iroha.Isi.KaigiSession
export Iroha.Isi.Game (u64Max u32Max put put_at put_other Guards checkAll Passed passed_cons
  passed_nil passed_append checkAll_ok checkAll_within ledgers ledgers_ok ledgers_within Move
  moveEvent moveEvents_allowed replay_moves_frame replay_moves_static custodyEffects conserves)

abbrev Rows (β : Type) := List (AccountId × β)

namespace Rows
variable {β : Type}

def get : Rows β → AccountId → Option β
  | [], _ => none
  | (x, v) :: r, a => if x = a then some v else get r a

/-- Replace a row, or insert it at its place in owner order. -/
def set : Rows β → AccountId → β → Rows β
  | [], a, v => [(a, v)]
  | (x, u) :: r, a, v =>
    if x = a then (a, v) :: r
    else if a.id < x.id then (a, v) :: (x, u) :: r else (x, u) :: set r a v

def del : Rows β → AccountId → Rows β
  | [], _ => []
  | (x, u) :: r, a => if x = a then r else (x, u) :: del r a

def sum (f : β → Nat) : Rows β → Nat
  | [] => 0
  | (_, v) :: r => f v + sum f r

/-- Strictly increasing owners. -/
def Sorted (r : Rows β) : Prop := r.Pairwise fun x y => x.1.id < y.1.id

theorem sorted_nil : Sorted ([] : Rows β) := List.Pairwise.nil

theorem sorted_cons {x : AccountId} {v : β} {r : Rows β} :
    Sorted ((x, v) :: r) ↔ (∀ y ∈ r, x.id < y.1.id) ∧ Sorted r := List.pairwise_cons

@[simp] theorem get_nil (a : AccountId) : get ([] : Rows β) a = none := rfl
@[simp] theorem sum_nil (f : β → Nat) : sum f [] = 0 := rfl

theorem get_mem {r : Rows β} {a : AccountId} {v : β} (h : get r a = some v) : (a, v) ∈ r := by
  induction r with
  | nil => cases h
  | cons x r ih =>
    obtain ⟨x, u⟩ := x
    unfold get at h
    split at h
    · rename_i e; cases h; rw [e]; exact List.mem_cons_self
    · exact List.mem_cons_of_mem _ (ih h)

theorem get_of_mem {r : Rows β} (hs : Sorted r) {a : AccountId} {v : β} (h : (a, v) ∈ r) :
    get r a = some v := by
  induction r with
  | nil => cases h
  | cons x r ih =>
    obtain ⟨x, u⟩ := x
    obtain ⟨hx, hr⟩ := sorted_cons.1 hs
    unfold get
    rcases List.mem_cons.1 h with h | h
    · cases h; simp
    · have := hx _ h
      rw [if_neg (by rintro rfl; exact Nat.lt_irrefl _ this)]
      exact ih hr h

theorem get_none_of_lt {r : Rows β} {a : AccountId} (h : ∀ y ∈ r, a.id < y.1.id) :
    get r a = none := by
  cases hg : get r a with
  | none => rfl
  | some v => exact absurd (h _ (get_mem hg)) (Nat.lt_irrefl _)

theorem get_set (r : Rows β) (a b : AccountId) (v : β) :
    get (set r a v) b = if b = a then some v else get r b := by
  induction r with
  | nil =>
    by_cases h : b = a
    · subst h; simp [set, get]
    · simp [set, get, h, Ne.symm h]
  | cons x r ih =>
    obtain ⟨x, u⟩ := x
    unfold set
    by_cases h : b = a
    · subst h
      split
      · simp [get]
      · split
        · simp [get]
        · rename_i hx _; simp [get, hx, ih]
    · split
      · rename_i hx; subst hx; simp [get, Ne.symm h]
      · split
        · simp [get, Ne.symm h]
        · simp only [get, ih, if_neg h]

theorem mem_set {r : Rows β} {a : AccountId} {v : β} {y : AccountId × β} (h : y ∈ set r a v) :
    y = (a, v) ∨ y ∈ r := by
  induction r with
  | nil => simpa [set] using h
  | cons x r ih =>
    obtain ⟨x, u⟩ := x
    unfold set at h
    split at h
    · rcases List.mem_cons.1 h with h | h
      · exact .inl h
      · exact .inr (List.mem_cons_of_mem _ h)
    · split at h
      · rcases List.mem_cons.1 h with h | h
        · exact .inl h
        · exact .inr h
      · rcases List.mem_cons.1 h with h | h
        · exact .inr (h ▸ List.mem_cons_self)
        · exact (ih h).imp_right (List.mem_cons_of_mem _)

theorem sorted_set {r : Rows β} (hs : Sorted r) (a : AccountId) (v : β) : Sorted (set r a v) := by
  induction r with
  | nil => simp [set, Sorted]
  | cons x r ih =>
    obtain ⟨x, u⟩ := x
    obtain ⟨hx, hr⟩ := sorted_cons.1 hs
    unfold set
    split
    · rename_i e; subst e; exact sorted_cons.2 ⟨hx, hr⟩
    · split
      · rename_i hlt
        refine sorted_cons.2 ⟨fun y hy => ?_, hs⟩
        rcases List.mem_cons.1 hy with rfl | hy
        · exact hlt
        · exact Nat.lt_trans hlt (hx y hy)
      · rename_i hne hlt
        refine sorted_cons.2 ⟨fun y hy => ?_, ih hr⟩
        rcases mem_set hy with rfl | hy
        · have : x.id ≠ a.id := fun e => hne (by cases x; cases a; simp_all)
          show x.id < a.id
          omega
        · exact hx y hy

theorem mem_del {r : Rows β} {a : AccountId} {y : AccountId × β} (h : y ∈ del r a) : y ∈ r := by
  induction r with
  | nil => cases h
  | cons x r ih =>
    obtain ⟨x, u⟩ := x
    unfold del at h
    split at h
    · exact List.mem_cons_of_mem _ h
    · rcases List.mem_cons.1 h with rfl | h
      · exact List.mem_cons_self
      · exact List.mem_cons_of_mem _ (ih h)

theorem sorted_del {r : Rows β} (hs : Sorted r) (a : AccountId) : Sorted (del r a) := by
  induction r with
  | nil => exact hs
  | cons x r ih =>
    obtain ⟨x, u⟩ := x
    obtain ⟨hx, hr⟩ := sorted_cons.1 hs
    unfold del
    split
    · exact hr
    · exact sorted_cons.2 ⟨fun y hy => hx y (mem_del hy), ih hr⟩

theorem get_del {r : Rows β} (hs : Sorted r) (a b : AccountId) :
    get (del r a) b = if b = a then none else get r b := by
  induction r with
  | nil => simp [del]
  | cons x r ih =>
    obtain ⟨x, u⟩ := x
    obtain ⟨hx, hr⟩ := sorted_cons.1 hs
    unfold del
    split
    · rename_i e; subst e
      by_cases h : b = x
      · subst h; rw [if_pos rfl]; exact get_none_of_lt hx
      · rw [if_neg h]; simp [get, Ne.symm h]
    · rename_i hne
      by_cases h : b = a
      · subst h; simp [get, hne, ih hr]
      · rw [if_neg h]; simp only [get, ih hr, if_neg h]

/-- Writing a row replaces its old contribution to a sum. -/
theorem sum_set {r : Rows β} (hs : Sorted r) (f : β → Nat) (a : AccountId) (v : β) :
    sum f (set r a v) + ((get r a).map f).getD 0 = sum f r + f v := by
  induction r with
  | nil => simp [set, sum]
  | cons x r ih =>
    obtain ⟨x, u⟩ := x
    obtain ⟨hx, hr⟩ := sorted_cons.1 hs
    unfold set
    split
    · rename_i e; subst e; simp [get, sum]; omega
    · rename_i hne
      split
      · rename_i hlt
        have : get r a = none := get_none_of_lt fun y hy => Nat.lt_trans hlt (hx y hy)
        simp [get, hne, this, sum]; omega
      · have := ih hr
        simp only [get, if_neg hne, sum]; omega

theorem sum_del {r : Rows β} (hs : Sorted r) (f : β → Nat) (a : AccountId) :
    sum f (del r a) + ((get r a).map f).getD 0 = sum f r := by
  induction r with
  | nil => simp [del]
  | cons x r ih =>
    obtain ⟨x, u⟩ := x
    obtain ⟨_, hr⟩ := sorted_cons.1 hs
    unfold del
    split
    · rename_i e; simp [get, e, sum]; omega
    · rename_i hne
      have := ih hr
      simp only [get, if_neg hne, sum]; omega

theorem length_eq_sum (r : Rows β) : r.length = sum (fun _ => 1) r := by
  induction r with
  | nil => rfl
  | cons x r ih => obtain ⟨x, u⟩ := x; simp [sum, ih]; omega

theorem length_set {r : Rows β} (hs : Sorted r) (a : AccountId) (v : β) :
    (set r a v).length = if (get r a).isSome then r.length else r.length + 1 := by
  have := sum_set hs (fun _ => 1) a v
  rw [← length_eq_sum, ← length_eq_sum] at this
  cases h : get r a <;> simp [h] at this ⊢ <;> omega

theorem length_del {r : Rows β} (hs : Sorted r) (a : AccountId) :
    (del r a).length = if (get r a).isSome then r.length - 1 else r.length := by
  have := sum_del hs (fun _ => 1) a
  rw [← length_eq_sum, ← length_eq_sum] at this
  cases h : get r a <;> simp [h] at this ⊢ <;> omega

/-- A row that `get` finds counts for itself. -/
theorem le_sum {r : Rows β} {f : β → Nat} {a : AccountId} {v : β} (h : get r a = some v) :
    f v ≤ sum f r := by
  induction r with
  | nil => cases h
  | cons x r ih =>
    obtain ⟨x, u⟩ := x
    unfold get at h
    split at h
    · cases h; simp [sum]
    · have := ih h; simp only [sum]; omega

theorem sum_le_length {r : Rows β} {f : β → Nat} (h : ∀ v, f v ≤ 1) : sum f r ≤ r.length := by
  induction r with
  | nil => simp
  | cons x r ih => obtain ⟨x, u⟩ := x; have := h u; simp only [sum, List.length_cons]; omega

theorem sorted_drop {r : Rows β} (hs : Sorted r) (n : Nat) : Sorted (r.drop n) :=
  List.Pairwise.sublist (List.drop_sublist n r) hs

theorem get_drop {r : Rows β} (hs : Sorted r) {n : Nat} {a : AccountId} {v : β}
    (h : get (r.drop n) a = some v) : get r a = some v :=
  get_of_mem hs (List.mem_of_mem_drop (get_mem h))

theorem length_pos_of_get {r : Rows β} {a : AccountId} {v : β} (h : get r a = some v) :
    0 < r.length := List.length_pos_of_mem (get_mem h)

/-- Sorted lists of rows with the same content are equal. -/
theorem set_get_same {r : Rows β} {a : AccountId} {v : β} (hs : Sorted r) (h : get r a = some v) :
    set r a v = r := by
  induction r with
  | nil => cases h
  | cons x r ih =>
    obtain ⟨x, u⟩ := x
    obtain ⟨hx, hr⟩ := sorted_cons.1 hs
    unfold get at h
    unfold set
    split
    · rename_i e; subst e; rw [if_pos rfl] at h; cases h; rfl
    · rename_i hne
      rw [if_neg hne] at h
      rw [if_neg (fun hlt => ?_), ih hr h]
      exact absurd (hx _ (get_mem h)) (Nat.not_lt.2 (Nat.le_of_lt hlt))

/-- `get_mut`: change a row that exists. -/
def modify (r : Rows β) (a : AccountId) (f : β → β) : Rows β :=
  match get r a with
  | some v => set r a (f v)
  | none => r

theorem get_modify (r : Rows β) (a b : AccountId) (f : β → β) :
    get (modify r a f) b = if b = a then (get r a).map f else get r b := by
  unfold modify
  cases h : get r a with
  | none => by_cases e : b = a <;> simp [e, h]
  | some v => simp [get_set]

theorem sorted_modify {r : Rows β} (hs : Sorted r) (a : AccountId) (f : β → β) :
    Sorted (modify r a f) := by
  unfold modify
  split
  · exact sorted_set hs _ _
  · exact hs

theorem length_modify {r : Rows β} (hs : Sorted r) (a : AccountId) (f : β → β) :
    (modify r a f).length = r.length := by
  unfold modify
  split
  · rename_i h; simp [length_set hs, h]
  · rfl

end Rows
end Iroha.Isi.KaigiSession
