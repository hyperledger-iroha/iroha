import Iroha.Core.Catalog

/-!
# Shared pieces of the governance family

Ordered read-only checks, finite tables whose size and column sums matter, and the numeric
movement boundary.

The movement boundary stands for `execute_numeric_asset_movement`
(`crates/iroha_core/src/smartcontracts/isi/asset.rs`). Its admission reads and writes tables of
the asset family (transfer controls, UID and retail usage, scope routing, maintenance charges).
Those tables are one abstract component `P` here: `Kernel.prepare` decides admission for a typed
purpose, resolves the two balance partitions, names the maintenance charges settled before the
principal, and returns the next value of `P`. Every unit that moves, charges included, moves
through `Iroha.Core`. The asset family models the component itself.
-/

namespace Iroha.Isi.Governance

/-- Largest `u16`. -/
def u16Max : Nat := 2 ^ 16 - 1
/-- Largest `u32`. -/
def u32Max : Nat := 2 ^ 32 - 1
/-- Largest `u64`. -/
def u64Max : Nat := 2 ^ 64 - 1
/-- Largest `u128`. -/
def u128Max : Nat := 2 ^ 128 - 1
/-- `FIRST_RELEASE_MAX_EXACT_JSON_U64`. -/
def jsonMax : Nat := 2 ^ 53 - 1

/-- Ordered checks: the first failing one decides the error. -/
def checkAll {σ : Type} : List (Bool × Err) → Prog σ Unit
  | [] => pure ()
  | g :: gs => do
    require g.1 g.2
    checkAll gs

theorem checkAll_ok {σ : Type} (gs : List (Bool × Err)) (w w' : World σ) (u : Unit) :
    (checkAll gs).run w = .ok (u, w') ↔ (∀ g ∈ gs, g.1 = true) ∧ w' = w := by
  induction gs with
  | nil =>
    cases u
    simp only [checkAll, pure_ok_iff, true_and]
    exact ⟨fun h => ⟨fun g hg => absurd hg List.not_mem_nil, h⟩, fun h => h.2⟩
  | cons g gs ih =>
    simp only [checkAll, bind_ok_iff, require_ok_iff, List.forall_mem_cons]
    constructor
    · rintro ⟨_, m, ⟨hg, rfl⟩, hr⟩
      obtain ⟨hs, rfl⟩ := ih.1 hr
      exact ⟨⟨hg, hs⟩, rfl⟩
    · rintro ⟨⟨hg, hs⟩, rfl⟩
      exact ⟨(), _, ⟨hg, rfl⟩, ih.2 ⟨hs, rfl⟩⟩

theorem checkAll_within {σ : Type} {c : Effects} (gs : List (Bool × Err)) :
    (checkAll gs : Prog σ Unit).Within c := by
  induction gs with
  | nil => exact Prog.Within.pure _
  | cons g gs ih => exact Prog.Within.bind (Prog.Within.require _ _) (fun _ => ih)

/-- A handler that only checks and then replaces its own tables. -/
def writes {σ : Type} (checks : World σ → List (Bool × Err)) (after : World σ → σ) :
    Prog σ Unit := do
  let w ← view
  checkAll (checks w)
  setFam (after w)

theorem writes_ok {σ : Type} (checks : World σ → List (Bool × Err)) (after : World σ → σ)
    (w w' : World σ) : (writes checks after).run w = .ok ((), w') ↔
      (∀ g ∈ checks w, g.1 = true) ∧ w' = { w with fam := after w } := by
  isi_ok [writes, checkAll_ok]

theorem writes_within {σ : Type} (checks : World σ → List (Bool × Err)) (after : World σ → σ) :
    (writes checks after).Within Effects.tables := by
  unfold writes; effects [checkAll_within]

/-- Function update of one row. -/
def put {κ α : Type} [DecidableEq κ] (f : κ → α) (k : κ) (v : α) : κ → α :=
  fun k' => if k' = k then v else f k'

@[simp] theorem put_same {κ α : Type} [DecidableEq κ] (f : κ → α) (k : κ) (v : α) :
    put f k v k = v := by simp [put]

theorem put_ne {κ α : Type} [DecidableEq κ] (f : κ → α) {k k' : κ} (v : α) (h : k' ≠ k) :
    put f k v k' = f k' := by simp [put, h]

/-! ## Tables -/

/-- A finite table in storage order. -/
abbrev Table (κ α : Type) := List (κ × α)

namespace Table
variable {κ α : Type} [DecidableEq κ]

def get : Table κ α → κ → Option α
  | [], _ => none
  | (k, v) :: t, x => if x = k then some v else get t x

def del : Table κ α → κ → Table κ α
  | [], _ => []
  | (k, v) :: t, x => if x = k then del t x else (k, v) :: del t x

def set (t : Table κ α) (k : κ) (v : α) : Table κ α := (k, v) :: del t k

def sum (f : κ → α → Nat) : Table κ α → Nat
  | [] => 0
  | (k, v) :: t => f k v + sum f t

/-- Every key is stored once. -/
def Keyed : Table κ α → Prop
  | [] => True
  | (k, _) :: t => get t k = none ∧ Keyed t

/-- The stored row's contribution, zero when absent. -/
def at' (f : κ → α → Nat) (t : Table κ α) (k : κ) : Nat := ((get t k).map (f k)).getD 0

theorem get_del (t : Table κ α) (k x : κ) :
    get (del t k) x = if x = k then none else get t x := by
  induction t with
  | nil => simp [del, get]
  | cons e t ih =>
    obtain ⟨k', v⟩ := e
    by_cases h : k = k' <;> by_cases h' : x = k' <;> by_cases h'' : x = k <;>
      simp_all [del, get]

theorem get_set (t : Table κ α) (k x : κ) (v : α) :
    get (set t k v) x = if x = k then some v else get t x := by
  by_cases h : x = k <;> simp [set, get, get_del, h]

theorem keyed_del {t : Table κ α} (h : Keyed t) (k : κ) : Keyed (del t k) := by
  induction t with
  | nil => exact h
  | cons e t ih =>
    obtain ⟨k', v⟩ := e
    simp only [del]
    split
    · exact ih h.2
    · refine ⟨?_, ih h.2⟩
      rw [get_del, h.1]; split <;> rfl

theorem keyed_set {t : Table κ α} (h : Keyed t) (k : κ) (v : α) : Keyed (set t k v) :=
  ⟨by rw [get_del]; simp, keyed_del h k⟩

theorem del_absent {t : Table κ α} {k : κ} (h : get t k = none) : del t k = t := by
  induction t with
  | nil => rfl
  | cons e t ih =>
    obtain ⟨k', v⟩ := e
    by_cases hk : k = k'
    · simp [get, hk] at h
    · simp only [get, hk, if_false] at h
      simp [del, hk, ih h]

theorem sum_del (f : κ → α → Nat) {t : Table κ α} (h : Keyed t) (k : κ) :
    sum f (del t k) + at' f t k = sum f t := by
  induction t with
  | nil => simp [del, sum, at', get]
  | cons e t ih =>
    obtain ⟨k', v⟩ := e
    by_cases hk : k = k'
    · subst hk
      simp [del, sum, at', get, del_absent h.1]; omega
    · have := ih h.2
      simp only [at'] at this
      simp only [del, hk, if_false, sum, at', get]
      omega

theorem sum_set (f : κ → α → Nat) {t : Table κ α} (h : Keyed t) (k : κ) (v : α) :
    sum f (set t k v) + at' f t k = sum f t + f k v := by
  have := sum_del f h k
  simp only [set, sum]; omega

theorem at_le_sum (f : κ → α → Nat) {t : Table κ α} (h : Keyed t) (k : κ) :
    at' f t k ≤ sum f t := by
  have := sum_del f h k; omega

end Table

end Iroha.Isi.Governance
