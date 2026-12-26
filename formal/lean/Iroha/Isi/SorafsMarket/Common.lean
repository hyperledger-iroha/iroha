import Iroha.Core.Catalog

/-!
# Shared vocabulary of the SoraFS market models

Association tables, machine-integer bounds and nano-XOR arithmetic. The tables keep one entry per
written key; the first entry for a key is the current one, exactly as `put` maintains it.
-/

namespace Iroha.Isi.SorafsMarket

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

/-- Sum of a weight over all entries. -/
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

/-- Writing one entry changes a weighted sum by exactly the difference of that entry. -/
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

theorem sum_put_new (f : κ → α → Nat) (t : Table κ α) (j : κ) (v : α) (h : get t j = none) :
    sum f (put t j v) = sum f t + f j v := by
  have := sum_put f t j v; rw [h] at this; simpa using this

theorem sum_put_old (f : κ → α → Nat) (t : Table κ α) (j : κ) (u v : α) (h : get t j = some u) :
    sum f (put t j v) + f j u = sum f t + f j v := by
  have := sum_put f t j v; rw [h] at this; simpa using this

theorem le_sum (f : κ → α → Nat) (t : Table κ α) (j : κ) (u : α) (h : get t j = some u) :
    f j u ≤ sum f t := by
  induction t with
  | nil => simp at h
  | cons e t ih =>
    obtain ⟨x, y⟩ := e
    by_cases hx : x = j
    · subst hx; simp [get] at h; subst h; simp [sum]
    · simp [get, hx] at h; have := ih h; simp [sum]; omega

theorem mem_of_get (t : Table κ α) (j : κ) (u : α) (h : get t j = some u) : (j, u) ∈ t := by
  induction t with
  | nil => simp at h
  | cons e t ih =>
    obtain ⟨x, y⟩ := e
    by_cases hx : x = j
    · subst hx; simp [get] at h; subst h; simp
    · simp [get, hx] at h; exact List.mem_cons_of_mem _ (ih h)

theorem get_del (t : Table κ α) (j k : κ) :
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

end Table

/-! ## Machine integers -/

@[irreducible] def u16Max : Nat := 65535
@[irreducible] def u32Max : Nat := 4294967295
@[irreducible] def u64Max : Nat := 18446744073709551615

/-- `checked_add` with an inclusive maximum. -/
def addMax (m a b : Nat) : Option Nat := if a + b ≤ m then some (a + b) else none

/-- `checked_sub`. -/
def subNat (a b : Nat) : Option Nat := if b ≤ a then some (a - b) else none

@[simp] theorem addMax_some {m a b c : Nat} : addMax m a b = some c ↔ a + b ≤ m ∧ c = a + b := by
  unfold addMax; split <;> simp [*, eq_comm]

@[simp] theorem subNat_some {a b c : Nat} : subNat a b = some c ↔ b ≤ a ∧ c = a - b := by
  unfold subNat; split <;> simp [*, eq_comm]

/-! ## Nano-XOR quantities -/

/-- One nano-XOR (`XOR_QUANTITY_SCALE = 9`) in `10^-28` units. -/
@[irreducible] def nano : Nat := 10 ^ 19

/-- `XorQuantity::try_from_quantity` on a canonical quantity. -/
def xor? (q : Nat) : Option Nat := if representable q && q % nano == 0 then some q else none

def xadd (a b : Nat) : Option Nat := xor? (a + b)
def xsub (a b : Nat) : Option Nat := if b ≤ a then xor? (a - b) else none
def xmul (a n : Nat) : Option Nat := xor? (a * n)

/-- `checked_mul_ratio`: exact product and quotient, truncated to nine fractional digits. -/
def xratio (a n d : Nat) : Option Nat := xor? (a / nano * n / d * nano)

theorem xor?_some {q r : Nat} : xor? q = some r ↔
    representable q = true ∧ q % nano = 0 ∧ r = q := by
  unfold xor?
  generalize representable q = b
  generalize q % nano = m
  cases b <;> by_cases h : m = 0 <;> simp [h]
  exact eq_comm

theorem xadd_some {a b c : Nat} : xadd a b = some c ↔
    representable (a + b) = true ∧ (a + b) % nano = 0 ∧ c = a + b := xor?_some

theorem xsub_some {a b c : Nat} : xsub a b = some c ↔
    b ≤ a ∧ representable (a - b) = true ∧ (a - b) % nano = 0 ∧ c = a - b := by
  unfold xsub; split <;> simp [*, xor?_some]

/-- Every integer number of units up to the mantissa bound is canonical. -/
theorem representable_le {q : Nat} (h : q ≤ maxMantissa) : representable q = true := by
  unfold representable
  rw [List.any_eq_true]
  refine ⟨maxScale, List.mem_range.2 (Nat.lt_succ_self _), ?_⟩
  unfold fitsAt
  rw [Nat.sub_self, Nat.pow_zero, Nat.mod_one, Nat.div_one, Nat.ble_eq_true_of_le h]
  rfl

set_option exponentiation.threshold 600 in
theorem representable_small {q : Nat} (h : q ≤ 10 ^ 40) : representable q = true := by
  refine representable_le (Nat.le_trans h ?_)
  unfold maxMantissa
  exact Nat.le_of_ble_eq_true rfl

theorem nano_pos : 0 < nano := by unfold nano; exact Nat.pow_pos (by omega)

theorem nano_le : nano ≤ 10 ^ 20 := by
  unfold nano
  exact Nat.pow_le_pow_right (by omega) (by omega)

/-- Small multiples of one nano-XOR are XOR quantities. -/
theorem xor?_nano {k : Nat} (h : k ≤ 10 ^ 20) : xor? (k * nano) = some (k * nano) := by
  refine xor?_some.2 ⟨representable_small ?_, Nat.mul_mod_left _ _, rfl⟩
  have h1 : k * nano ≤ 10 ^ 20 * 10 ^ 20 := Nat.mul_le_mul h nano_le
  rwa [← Nat.pow_add] at h1

/-! ## Permissions -/

/-- `transaction_account_has_permission` for a unit token. -/
def unit (name : String) : Perm := { name := name }

/-! ## Validation in `Option` -/

/-- Refuse unless the condition holds. -/
def chk (b : Bool) : Option Unit := if b then some () else none

@[simp] theorem chk_some {b : Bool} {u : Unit} : chk b = some u ↔ b = true := by
  cases b <;> simp [chk]

/-- Committed block context of one execution. -/
structure Block where
  /-- `_curr_block.height()`. -/
  height : Nat
  /-- `block_hashes().len()`. -/
  parents : Nat
  /-- `block_unix_timestamp_ms()`. -/
  nowMs : Nat

/-- Whole seconds of the block time. -/
def Block.now (b : Block) : Nat := b.nowMs / 1000

end Iroha.Isi.SorafsMarket
