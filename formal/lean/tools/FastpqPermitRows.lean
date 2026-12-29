import FastpqPermitMir

/-! Core's write array and its two slice implementations on a 64-bit host.
Cells carry typed values at byte offsets relative to the first element.
The proof starts with a live, aligned region of the requested layout,
exclusively owned during construction and shared for the reads. A vacant
cell models uninitialized storage. No zero-sized type is used for a port.

The inline counter follows arrayvec 0.7.8, ArrayVecImpl::push_unchecked.
The heap path follows ChargedBuffer and Rust 1.99.1 Vec::push_mut.
The as_slice branches of PortRows borrow these initialized prefixes.
TODO: derive the allocation, provenance and value representation directly
from native instructions, including the lifetime of nested objects. -/
-- Rust: crates/iroha_core/src/state/fastpq_quantity_write_plan.rs::fn try_push(&mut self, item: T) -> Result<(), T> {
-- Rust: crates/iroha_core/src/state/fastpq_quantity_write_plan.rs::fn as_slice(&self) -> &[T] {
-- Rust: crates/iroha_allocation/src/allocation/buffer.rs::pub fn try_push(&mut self, value: T) -> Result<(), T> {
-- Rust: crates/iroha_allocation/src/allocation/buffer.rs::pub fn as_slice(&self) -> &[T] {
namespace Fastpq.Security.PermitRows
set_option maxHeartbeats 500000

inductive Backing where
  | inlinePair
  | many
  deriving DecidableEq

/-- A logical limit of 0 or 1 still leaves two physical inline slots.
An allocated Vec has exactly the requested nonzero capacity. -/
structure Rows (α : Type) where
  backing : Backing
  limit : Nat
  size : Nat
  used : Nat
  cells : Nat → Option α

variable {α : Type} {r t : Rows α} {ws : List α} {size : Nat}

def choose (n : Nat) : Backing := if n > 2 then .many else .inlinePair

def capacity (r : Rows α) : Nat :=
  match r.backing with
  | .inlinePair => 2
  | .many => r.limit

def modulus : Backing → Nat
  | .inlinePair => 2^32
  | .many => 2^64

/-- A slice is a pointer to typed cells plus the widened length.
The element type fixes the stride. No capacity is copied into metadata. -/
structure Slice (α : Type) where
  base : Nat → Option α
  count : Nat

def asSlice (r : Rows α) : Slice α :=
  match r.backing with
  | .inlinePair => ⟨r.cells,r.used % 2^32⟩
  | .many => ⟨r.cells,r.used % 2^64⟩

def length (r : Rows α) := (asSlice r).count

def read (r : Rows α) (i : Nat) : Option α :=
  let s := asSlice r
  if i < s.count then s.base ((r.size*i) % 2^64) else none

/-- The initialized-prefix invariant describes the stores made by push.
It also constrains all future slot addresses to be vacant. -/
structure Represents (r : Rows α) (ws : List α) : Prop where
  owner : r.backing = choose r.limit
  positive : 0 < r.size
  bytes : r.size * r.limit < 2^63
  count : r.used = ws.length
  bounded : r.used ≤ r.limit
  stored : ∀ i, r.cells (r.size*i) = ws[i]?

theorem physical (h : Represents r ws) :
    r.limit ≤ capacity r ∧ capacity r < modulus r.backing := by
  have le := Nat.le_mul_of_pos_left r.limit h.positive
  have fit := h.bytes
  unfold capacity
  rw [h.owner]
  unfold choose
  by_cases useHeap : r.limit > 2 <;> simp only [useHeap,↓reduceIte,modulus] <;> omega

theorem width (h : Represents r ws) : ws.length < 2^64 := by
  have le := Nat.le_mul_of_pos_left r.limit h.positive
  have fit := h.bytes
  have n := h.count
  have k := h.bounded
  omega

theorem exact_slice (h : Represents r ws) : asSlice r = ⟨r.cells,ws.length⟩ := by
  have fit := Nat.lt_of_le_of_lt (Nat.le_trans h.bounded (physical h).1) (physical h).2
  unfold asSlice
  cases tag : r.backing <;> rw [tag] at fit <;> simp only [modulus] at fit <;>
    rw [Nat.mod_eq_of_lt fit,h.count]

theorem length_eq (h : Represents r ws) : length r = ws.length := by
  rw [length,exact_slice h]

theorem in_allocation (h : Represents r ws) {i : Nat} (lt : i < r.limit) :
    r.size*i + r.size ≤ r.size*r.limit ∧ r.size*i < 2^63 := by
  have le := Nat.mul_le_mul_left r.size lt
  rw [Nat.mul_succ] at le
  have fit := h.bytes
  omega

theorem read_eq (h : Represents r ws) (i : Nat) : read r i = ws[i]? := by
  simp only [read,exact_slice h]
  split
  next valid =>
    have lt := Nat.lt_of_lt_of_le valid (h.count ▸ h.bounded)
    have off := (in_allocation h lt).2
    rw [Nat.mod_eq_of_lt (show r.size*i < 2^64 by omega)]
    exact h.stored i
  next invalid => exact (List.getElem?_eq_none (Nat.le_of_not_lt invalid)).symm

/-- ptr::write precedes publication of the narrowed counter in both branches. -/
def write (r : Rows α) (x : α) : Rows α :=
  let offset := (r.size*r.used) % 2^64
  let cells := fun addr => if addr = offset then some x else r.cells addr
  {r with cells,used := (r.used+1) % modulus r.backing}

/-- The first test belongs to PortRows or ChargedBuffer. The second is
the library check that would trigger an ArrayVec panic or Vec growth. -/
def tryPush (r : Rows α) (x : α) : Option (Rows α) :=
  if length r ≥ r.limit then none else
  match r.backing with
  | .inlinePair => if length r < 2 then some (write r x) else none
  | .many => if length r = r.limit then none else some (write r x)

theorem no_growth (h : Represents r ws) (lt : r.used < r.limit) (x : α) :
    r.used < capacity r ∧ tryPush r x = some (write r x) := by
  have spare := Nat.lt_of_lt_of_le lt (physical h).1
  refine ⟨spare,?_⟩
  rw [tryPush,length_eq h,← h.count]
  simp only [Nat.not_le.mpr lt,↓reduceIte]
  unfold capacity at spare
  cases tag : r.backing <;> rw [tag] at spare <;>
    simp only [spare,Nat.ne_of_lt lt,↓reduceIte]

theorem full (h : Represents r ws) (eq : r.used = r.limit) (x : α) :
    tryPush r x = none := by
  rw [tryPush,length_eq h,← h.count,eq]
  simp only [Nat.le_refl,↓reduceIte]

theorem written (h : Represents r ws) (lt : r.used < r.limit) (x : α) :
    Represents (write r x) (ws ++ [x]) := by
  have spare := (no_growth h lt x).1
  have count : r.used + 1 < modulus r.backing :=
    Nat.lt_of_le_of_lt spare (physical h).2
  have off := (in_allocation h lt).2
  have store : r.size * r.used < 2^64 := by omega
  refine ⟨h.owner,h.positive,h.bytes,?_,?_,?_⟩
  · simp only [write,Nat.mod_eq_of_lt count]
    rw [h.count,List.length_append,List.length_singleton]
  · simpa only [write,Nat.mod_eq_of_lt count] using (show r.used+1 ≤ r.limit from lt)
  · intro i
    simp only [write,Nat.mod_eq_of_lt store]
    by_cases eq : i = r.used
    · subst i
      simp only [↓reduceIte]
      rw [h.count,List.getElem?_append_right (Nat.le_refl _),Nat.sub_self]
      rfl
    · have ne : r.size*i ≠ r.size*r.used := fun beq => eq (Nat.mul_left_cancel h.positive beq)
      simp only [ne,↓reduceIte,h.stored]
      by_cases old : i < ws.length
      · exact (List.getElem?_append_left old).symm
      · have ct := h.count
        rw [List.getElem?_eq_none (by omega),List.getElem?_eq_none]
        simp only [List.length_append,List.length_singleton]
        omega

def empty (size n : Nat) : Rows α := ⟨choose n,n,size,0,fun _ => none⟩

theorem initial {n : Nat} (pos : 0 < size) (fit : size*n < 2^63) :
    Represents (empty size n : Rows α) [] :=
  ⟨rfl,pos,fit,rfl,Nat.zero_le _,by intro i; simp [empty]⟩

def fill (r : Rows α) : List α → Option (Rows α)
  | [] => some r
  | x::xs => (tryPush r x).bind fun p => fill p xs

theorem filled (h : Represents r ws) (xs : List α) (ok : fill r xs = some t) :
    Represents t (ws ++ xs) ∧ t.limit = r.limit ∧ t.size = r.size := by
  induction xs generalizing r ws with
  | nil =>
    cases ok
    rw [List.append_nil]
    exact ⟨h,rfl,rfl⟩
  | cons x xs ih =>
    rcases Nat.eq_or_lt_of_le h.bounded with eq|lt
    · rw [fill,full h eq] at ok
      contradiction
    · rw [fill,(no_growth h lt x).2,Option.bind_some] at ok
      have recd := ih (written h lt x) ok
      rw [List.append_assoc,List.singleton_append] at recd
      exact recd

theorem enough (h : Represents r ws) (xs : List α) (space : r.used+xs.length ≤ r.limit) :
    ∃ t, fill r xs = some t := by
  induction xs generalizing r ws with
  | nil => exact ⟨r,rfl⟩
  | cons x xs ih =>
    rw [List.length_cons] at space
    have lt : r.used < r.limit := by omega
    rw [fill,(no_growth h lt x).2,Option.bind_some]
    have ok := written h lt x
    apply ih ok
    rw [ok.count,List.length_append,List.length_singleton,← h.count]
    change r.used + 1 + xs.length ≤ r.limit
    omega

/-- The preflight supplies an admitted layout and successful backing grant.
Later calls cannot change this limit or charge. -/
def build (size : Nat) (ws : List α) : Option (Rows α) :=
  if 0 < size ∧ size*ws.length < 2^63 then fill (empty size ws.length) ws else none

theorem built (h : build size ws = some r) : Represents r ws := by
  unfold build at h
  split at h
  next ok =>
    have p := (filled (initial ok.1 ok.2) ws h).1
    rw [List.nil_append] at p
    exact p
  · contradiction

theorem available (pos : 0 < size) (fit : size * ws.length < 2^63) :
    ∃ r, build size ws = some r := by
  simp only [build,pos,fit,and_self,↓reduceIte]
  exact enough (initial pos fit) ws (by simp [empty])

/-- Captured arm64 layout of ExpectedQuantityWrite<QuantityWriteKey, Quantity>. -/
def stride : Nat := 168

theorem fits (few : ws.length ≤ 2*(2^32-1)) : stride * ws.length < 2^63 := by
  unfold stride
  omega

theorem prepared (few : ws.length ≤ 2*(2^32-1)) :
    ∃ r, build stride ws = some r := available (by decide) (fits few)

end Fastpq.Security.PermitRows
