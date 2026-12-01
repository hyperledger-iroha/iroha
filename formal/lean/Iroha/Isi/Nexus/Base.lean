import Iroha.Core.Catalog

/-!
# Shared vocabulary of the Nexus, Musubi and identity models

Association tables (`put` replaces the first row of a key, `del` removes every row of it), machine
bounds and ordered guard lists.
-/

namespace Iroha.Isi.Nexus

/-- A keyed `World` table, in iteration order. -/
abbrev Table (κ α : Type) := List (κ × α)

namespace Table
variable {κ α : Type} [DecidableEq κ]

def get : Table κ α → κ → Option α
  | [], _ => none
  | (k, v) :: t, j => if k = j then some v else get t j

def put : Table κ α → κ → α → Table κ α
  | [], j, v => [(j, v)]
  | (k, u) :: t, j, v => if k = j then (j, v) :: t else (k, u) :: put t j v

def del (t : Table κ α) (j : κ) : Table κ α := t.filter (fun e => e.1 ≠ j)

/-- Sum of a weight over all rows. -/
def sum (f : κ → α → Nat) : Table κ α → Nat
  | [] => 0
  | (k, v) :: t => f k v + sum f t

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

theorem get_put_same (t : Table κ α) (j : κ) (v : α) : get (put t j v) j = some v := by simp

theorem get_put_ne (t : Table κ α) {j k : κ} (v : α) (h : j ≠ k) :
    get (put t j v) k = get t k := by simp [h]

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

theorem mem_of_get {t : Table κ α} {j : κ} {u : α} (h : get t j = some u) : (j, u) ∈ t := by
  induction t with
  | nil => simp at h
  | cons e t ih =>
    obtain ⟨x, y⟩ := e
    by_cases hx : x = j
    · subst hx; simp [get] at h; subst h; simp
    · simp [get, hx] at h; exact List.mem_cons_of_mem _ (ih h)

/-- Every row of an updated table is the new row or an old one. -/
theorem mem_put {t : Table κ α} {j : κ} {v : α} {e : κ × α} (h : e ∈ put t j v) :
    e = (j, v) ∨ e ∈ t := by
  induction t with
  | nil => simp [put] at h; exact Or.inl h
  | cons x t ih =>
    obtain ⟨k, u⟩ := x
    by_cases hk : k = j
    · simp only [put, hk, if_true, List.mem_cons] at h
      rcases h with h | h
      · exact Or.inl h
      · exact Or.inr (List.mem_cons_of_mem _ h)
    · simp only [put, hk, if_false, List.mem_cons] at h
      rcases h with rfl | h
      · exact Or.inr List.mem_cons_self
      · rcases ih h with h | h
        · exact Or.inl h
        · exact Or.inr (List.mem_cons_of_mem _ h)

/-- Writing one row changes a weighted sum by exactly the difference of that row. -/
theorem sum_put (f : κ → α → Nat) (t : Table κ α) (j : κ) (v : α) :
    sum f (put t j v) + (match get t j with | some u => f j u | none => 0) = sum f t + f j v := by
  induction t with
  | nil => simp [put, sum, get]
  | cons e t ih =>
    obtain ⟨x, u⟩ := e
    by_cases hx : x = j
    · subst hx; simp [put, sum, get]; omega
    · simp only [put, get, sum, hx, if_false]
      omega

theorem sum_del_le (f : κ → α → Nat) (t : Table κ α) (j : κ) :
    sum f (del t j) + (match get t j with | some u => f j u | none => 0) ≤ sum f t := by
  induction t with
  | nil => simp [del, sum, get]
  | cons e t ih =>
    obtain ⟨x, u⟩ := e
    by_cases hx : x = j
    · subst hx
      have : del ((x, u) :: t) x = del t x := by simp [del]
      rw [this]
      simp only [get, sum, if_true]
      omega
    · have : del ((x, u) :: t) j = (x, u) :: del t j := by simp [del, hx]
      rw [this]
      simp only [get, sum, hx, if_false]
      omega

theorem le_sum (f : κ → α → Nat) {t : Table κ α} {j : κ} {u : α} (h : get t j = some u) :
    f j u ≤ sum f t := by
  have := sum_del_le f t j
  rw [h] at this
  simp only at this
  omega

end Table

def u16Max : Nat := 65535
def u32Max : Nat := 4294967295
def u64Max : Nat := 18446744073709551615

/-- `checked_add` of unsigned machine integers with an inclusive maximum. -/
def addMax (m a b : Nat) : Option Nat := if a + b ≤ m then some (a + b) else none

theorem addMax_some {m a b c : Nat} : addMax m a b = some c ↔ a + b ≤ m ∧ c = a + b := by
  unfold addMax; split <;> simp [*, eq_comm]

/-- An ordered list of rejections. -/
abbrev Guards := List (Bool × Err)

def Guards.hold (gs : Guards) : Prop := ∀ g ∈ gs, g.1 = true

instance (gs : Guards) : Decidable gs.hold := by unfold Guards.hold; infer_instance

/-- Refuse with the error of the first failing guard. -/
def checkAll {σ : Type} : Guards → Prog σ Unit
  | [] => pure ()
  | (ok, e) :: rest => do require ok e; checkAll rest

theorem checkAll_ok {σ : Type} {gs : Guards} {w w' : World σ} {u : Unit} :
    (checkAll gs).run w = .ok (u, w') ↔ gs.hold ∧ w' = w := by
  cases u
  unfold Guards.hold
  induction gs generalizing w w' with
  | nil =>
    simp only [checkAll, pure_ok_iff, true_and, List.not_mem_nil, false_implies, implies_true]
  | cons g rest ih =>
    rcases g with ⟨b, e⟩
    cases b <;> simp [checkAll, ih]

theorem checkAll_within {σ : Type} (gs : Guards) (c : Effects) :
    (checkAll (σ := σ) gs).Within c := by
  induction gs with
  | nil => exact Prog.Within.pure ()
  | cons g rest ih => exact Prog.Within.bind (Prog.Within.require _ _) (fun _ => ih)

theorem Guards.hold.of {gs : Guards} (h : gs.hold) {b : Bool} {e : Err} (m : (b, e) ∈ gs) : b = true :=
  h _ m

/-- The `i`-th guard held. -/
theorem Guards.hold.nth {gs : Guards} (h : gs.hold) (i : Nat) {b : Bool} {e : Err}
    (m : gs[i]? = some (b, e)) : b = true := h _ (List.mem_of_getElem? m)

end Iroha.Isi.Nexus
