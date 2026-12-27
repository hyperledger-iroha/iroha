import Fastpq.Security.NoritoScopeOrder

/-! Synchronous resource charging. The two words in a counter owner
hold usage, not remaining capacity. The executable store keys owners
by identity. Each atomic operation is evaluated at its linearization
point. There are no interfering writes between operations in this run. -/

-- Rust: crates/norito/src/core.rs::struct DecodeBudgetCounters {
-- Rust: crates/norito/src/core.rs::fn charge_atomic_budget(
-- Rust: crates/norito/src/core.rs::fn enforce_decode_sequence_length(
-- Rust: crates/norito/src/core.rs::fn reserve_allocation_in(
-- Rust: crates/norito/src/core/decode_attempt.rs::fn layers_in_order<'a>(
-- Rust: crates/norito/src/core/budget_scope.rs::fn get(self, index: usize)

namespace Fastpq.Security.Runtime
open NoritoScope NoritoScope.Order

structure Meter where
  used : UInt64
  limit : UInt64
  valid : used ≤ limit

def Meter.free (m : Meter) := m.limit.toNat - m.used.toNat

/-- A zero charge is a read. For positive amounts, reject a carry before
comparing the new word with the inclusive ceiling. Inputs too large for
the Rust parameter are refused before the conversion. -/
def charge (m : Meter) (amount : Nat) : Option Meter :=
  if amount = 0 then some m
  else if amount < 2^64 then
    let next := m.used + UInt64.ofNat amount
    if next < m.used then none
    else if ok : next ≤ m.limit then some ⟨next,m.limit,ok⟩ else none
  else none

private theorem wrapped (x : UInt64) (n : Nat) (width : n < 2^64) :
    (x + UInt64.ofNat n).toNat =
      if x.toNat + n < 2^64 then x.toNat + n else x.toNat + n - 2^64 := by
  have h : (UInt64.ofNat n).toNat = n := by
    change n % (2^64) = n
    exact Nat.mod_eq_of_lt width
  rw [UInt64.toNat_add,h]
  split
  · exact Nat.mod_eq_of_lt ‹_›
  · rw [Nat.mod_eq_sub_mod (by omega)]
    exact Nat.mod_eq_of_lt (by have := x.toNat_lt; omega)

theorem charge_exact (m : Meter) (n : Nat) :
    (charge m n).map (fun a => a.used.toNat) = atomic m.used.toNat n m.limit.toNat := by
  rw [atomic_exact _ _ _ m.limit.toNat_lt]
  have valid := UInt64.le_iff_toNat_le.mp m.valid
  have maxWord := m.limit.toNat_lt
  unfold charge
  split
  · next zero => subst n; rw [if_pos (by omega)]; rfl
  split
  · next width =>
    simp only [UInt64.lt_iff_toNat_lt,wrapped _ _ width]
    split
    · next noCarry =>
      rw [if_neg (by omega)]
      split
      · next ok =>
        have h := UInt64.le_iff_toNat_le.mp ok
        rw [wrapped _ _ width,if_pos noCarry] at h
        rw [if_pos h]
        simp [wrapped _ _ width,noCarry]
      · next bad =>
        rw [UInt64.le_iff_toNat_le,wrapped _ _ width,if_pos noCarry] at bad
        rw [if_neg bad]; rfl
    · rw [if_pos (by omega),if_neg (by omega)]; rfl
  · rw [if_neg (by omega)]; rfl

theorem success (m : Meter) (n : Nat) :
    (charge m n).isSome = true ↔ n ≤ m.free := by
  have eq := congrArg Option.isSome (charge_exact m n)
  rw [atomic_exact _ _ _ m.limit.toNat_lt] at eq
  simp only [Option.isSome_map] at eq
  rw [eq,Meter.free]
  have := UInt64.le_iff_toNat_le.mp m.valid
  split <;> simp <;> omega

theorem paid {m a : Meter} {n : Nat} (h : charge m n = some a) :
    a.free = m.free - n := by
  have keep : a.limit = m.limit := by
    unfold charge at h
    split at h
    · cases h; rfl
    split at h
    · dsimp only at h
      split at h
      · contradiction
      split at h
      · cases h; rfl
      · contradiction
    · contradiction
  have eq := charge_exact m n
  rw [h,Option.map_some,atomic_exact _ _ _ m.limit.toNat_lt] at eq
  split at eq
  · simp only [Meter.free,keep,Option.some.inj eq,Nat.sub_sub]
  · contradiction

/-- The caller attaches each owner's stateless limits at the entry
depth. Two active references to this owner share both mutable words. -/
structure Cell where
  sequence : Nat
  field : Nat
  depth : Nat
  elements : Meter
  bytes : Meter

abbrev Address := Nat
abbrev Store := Address → Cell

def account (k : Counter) (c : Cell) : Meter :=
  match k with
  | .elements => c.elements
  | .bytes => c.bytes

def update (k : Counter) (m : Meter) (c : Cell) : Cell :=
  match k with
  | .elements => { c with elements := m }
  | .bytes => { c with bytes := m }

def view (c : Cell) : Usage := ⟨c.sequence,c.field,c.elements.free,c.bytes.free,c.depth⟩

def write (s : Store) (addr : Address) (c : Cell) : Store :=
  fun i => if i = addr then c else s i

def snapshot (s : Store) (ids : List Address) := ids.map (fun i => view (s i))

def project (ids : List Address) (x : Bool × Store) := (x.1,snapshot x.2 ids)

/-- A refusal leaves the current counter and the unvisited suffix
untouched. Earlier writes were committed by their successful atomics. -/
def reserve (k : Counter) (n : Nat) (s : Store) : List Address → Bool × Store
  | [] => (true,s)
  | i::is =>
    match charge (account k (s i)) n with
    | none => (false,s)
    | some a => reserve k n (write s i (update k a (s i))) is

theorem untouched (k : Counter) (n : Nat) (s : Store) (ids : List Address) (j : Address)
    (outside : j ∉ ids) : (reserve k n s ids).2 j = s j := by
  induction ids generalizing s with
  | nil => rfl
  | cons i is ih =>
    rw [List.mem_cons,not_or] at outside
    rw [reserve]
    split
    · rfl
    · rw [ih _ outside.2,write,if_neg outside.1]

private theorem account_eq (c : Cell) (k : Counter) :
    (account k c).free = left k (view c) := by cases k <;> rfl

private theorem debit_eq {c : Cell} {k : Counter} {n : Nat} {a : Meter}
    (h : charge (account k c) n = some a) :
    view (update k a c) = spend k n (view c) := by
  have p := paid h
  cases k <;> simp only [view,update,spend,setLeft,left,p,account]

theorem reserve_exact (k : Counter) (n : Nat) (s : Store) (ids : List Address)
    (uniq : ids.Nodup) :
    project ids (reserve k n s ids) = debit k n (snapshot s ids) := by
  induction ids generalizing s with
  | nil => rfl
  | cons i is ih =>
    rw [List.nodup_cons] at uniq
    have admits := success (account k (s i)) n
    rw [account_eq] at admits
    rw [reserve]
    simp only [project,snapshot,List.map_cons,debit]
    cases h : charge (account k (s i)) n with
    | none =>
      rw [if_neg (fun fit => by have := admits.mpr fit; simp [h] at this)]
    | some a =>
      let t := write s i (update k a (s i))
      have tail : snapshot t is = snapshot s is := by
        apply List.map_congr_left
        intro j hj
        simp [t,write,show j ≠ i from fun eq => uniq.1 (eq ▸ hj)]
      have head : (reserve k n t is).2 i = update k a (s i) := by
        rw [untouched k n t is i uniq.1]
        simp [t,write]
      have eq := ih t uniq.2
      rw [tail] at eq
      rw [if_pos (admits.mp (by simp [h]))]
      change ((reserve k n t is).1,view ((reserve k n t is).2 i) ::
        snapshot (reserve k n t is).2 is) =
        ((debit k n (snapshot s is)).1,spend k n (view (s i)) :: (debit k n (snapshot s is)).2)
      rw [head,debit_eq h,← eq]
      rfl

end Fastpq.Security.Runtime
