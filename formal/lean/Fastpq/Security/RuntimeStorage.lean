import Fastpq.Security.RuntimeVec

/-! The serial Fields decoder reserves a Vec before feeding its callback.
A slot represents ownership of an initialized T, including T's nested
allocations. The backing store is accounted separately in bytes. This
models Rust 1.99.1 Vec::push_mut, slice drop and RawVecInner::deallocate
for a valid element layout on a 64-bit target. A fallible visitor supplies
one result per planned position. Later results are ignored after a refusal.
The callback and destructors return normally, without unwinding. -/

-- Rust: crates/norito/src/core.rs::fn reserve_decode_sequence_storage<
-- Rust: crates/norito/src/core.rs::fn try_decode_vec_with_capacity<
-- Rust: crates/norito/src/core.rs::fn plan(&self)
-- Rust: crates/norito/src/core.rs::fn visit_sequence_plan<
-- Rust: crates/norito/src/core.rs::fn decode_sequence_values<
-- Rust: crates/norito/src/core/collection.rs::fn reserve_capacity<C: Default>(
-- Rust: crates/norito/src/core/collection.rs::impl<T> DecodeCollection<T> for Vec<T>
-- Rust: crates/fastpq_prover/src/backend/deep_proof.rs::struct DeepProof {

namespace Fastpq.Security.Runtime.Storage

variable {α : Type}

structure Buffer (α : Type) where
  len : Nat
  slot : Nat → Option α

def image (xs : List α) : Buffer α := ⟨xs.length,fun i => xs[i]?⟩

/-- The capacity branch requests a grow. Otherwise ptr::write addresses
the first uninitialized slot, then the length increases by one. -/
def push (cap : Nat) (b : Buffer α) (x : α) : Option (Buffer α) :=
  if b.len = cap then none
  else some ⟨b.len+1,fun i => if i = b.len then some x else b.slot i⟩

theorem push_exact (cap : Nat) (xs : List α) (x : α) (free : xs.length < cap) :
    push cap (image xs) x = some (image (xs ++ [x])) := by
  simp only [push,image,Nat.ne_of_lt free,↓reduceIte,
    List.length_append,List.length_singleton,Option.some.injEq,Buffer.mk.injEq,true_and]
  funext i
  by_cases lt : i < xs.length
  · rw [List.getElem?_append_left lt]
    simp [Nat.ne_of_lt lt]
  · rw [List.getElem?_append_right (Nat.le_of_not_lt lt)]
    by_cases eq : i = xs.length
    · simp [eq]
    · rw [List.getElem?_eq_none (by omega),List.getElem?_eq_none (by simp; omega)]
      simp [eq]

/-- The initialized slice is the entire domain passed to drop_in_place. -/
def slice (b : Buffer α) := List.ofFn (fun i : Fin b.len => b.slot i.val)

theorem slice_exact (xs : List α) : slice (image xs) = xs.map some := by
  apply List.ext_getElem
  · simp [slice,image]
  · intro i hi _
    simp [slice,image] at hi ⊢

def initial : List (Option α) → List α
  | [] | none :: _ => []
  | some x :: xs => x :: initial xs

def fill (cap : Nat) : Buffer α → List (Option α) → Option (Bool × Buffer α)
  | b, [] => some (true,b)
  | b, none :: _ => some (false,b)
  | b, some x :: xs => (push cap b x).bind fun next => fill cap next xs

theorem fill_exact (cap : Nat) (done : List α) (xs : List (Option α))
    (room : done.length + xs.length ≤ cap) :
    fill cap (image done) xs =
      some (xs.all Option.isSome,image (done ++ initial xs)) := by
  induction xs generalizing done with
  | nil => simp [fill,initial]
  | cons v vs ih =>
    cases v with
    | none => simp [fill,initial]
    | some x =>
      simp only [List.length_cons] at room
      rw [fill,push_exact _ _ _ (by omega),Option.bind_some]
      rw [ih _ (by simp; omega)]
      simp [initial]

theorem reserved_fill (stride : Nat) (xs : List (Option α)) (width : xs.length < 2^64) :
    fill (Vec.capacity xs.length stride) (image []) xs =
      some (xs.all Option.isSome,image (initial xs)) := by
  have room : 0 + xs.length ≤ Vec.capacity xs.length stride := by
    by_cases h : xs.length = 0
    · simp [h]
    · have := Vec.no_regrowth xs.length stride width (xs.length - 1) (by omega)
      omega
  exact fill_exact _ [] xs room

/-- Distinct elements have disjoint storage unless they are zero-sized.
The end offset cannot leave the allocation or exceed isize::MAX. -/
theorem slot_bounds (grant : Nat → Bool) (n stride i j : Nat) (width : n < 2^64)
    (ok : Vec.allocate grant n stride = true) (order : i < j) (last : j < n) :
    (i+1)*stride ≤ j*stride ∧
    (j+1)*stride ≤ Vec.capacity n stride * stride ∧ Vec.capacity n stride * stride < 2^63 := by
  refine ⟨Nat.mul_le_mul_right _ order,
    Nat.mul_le_mul_right _ (Vec.no_regrowth n stride width j last),?_⟩
  unfold Vec.allocate at ok
  dsimp only at ok
  split at ok
  · omega
  · split at ok <;> simp_all

/-- Empty RawVec::try_reserve. Empty and zero-sized requests bypass the
allocator. A successful allocation records the requested capacity. -/
def raw (grant : Nat → Bool) (n stride : Nat) : Option Nat :=
  if stride = 0 then some (2^64-1)
  else if n = 0 then some 0
  else
    let cap := max (Vec.minimum stride) n
    if cap * stride < 2^63 then
      if grant (cap * stride) then some cap else none
    else none

theorem raw_exact (grant : Nat → Bool) (n stride : Nat) :
    raw grant n stride = if Vec.allocate grant n stride then
        some (Vec.capacity n stride) else none := by
  by_cases z : stride = 0
  · simp [raw,Vec.allocate,Vec.capacity,z]
  by_cases e : n = 0
  · simp [raw,Vec.allocate,Vec.capacity,e,z]
  have nz : max (Vec.minimum stride) n * stride ≠ 0 :=
    Nat.mul_ne_zero (by omega) z
  simp [raw,Vec.allocate,Vec.capacity,z,e,nz]
  split <;> simp_all <;> omega

inductive Status where
  | length
  | budget
  | allocation (reportedBytes : Nat)
  | growth
  | visitor
  | returned
  deriving DecidableEq

/-- Every element in a moved or dropped slice records its prior slot.
The byte fields describe only the backing allocation of this Vec. -/
structure Receipt (α : Type) where
  status : Status
  after : Store
  acquired : Nat
  released : Nat
  moved : List (Option α)
  dropped : List (Option α)

def refused (why : Status) (s : Store) : Receipt α := ⟨why,s,0,0,[],[]⟩

/-- RawVec has no current_memory for dangling storage. -/
def deallocate (cap stride : Nat) : Nat :=
  if cap = 0 ∨ stride = 0 then 0 else cap * stride

theorem release_exact (cap stride : Nat) : deallocate cap stride = cap * stride := by
  by_cases z : stride = 0 <;> by_cases e : cap = 0 <;> simp [deallocate,e,z]

def visit (s : Store) (cap stride : Nat) (xs : List (Option α)) : Receipt α :=
  match fill cap (image []) xs with
  | none => refused .growth s
  | some (true,b) => ⟨.returned,s,cap*stride,0,slice b,[]⟩
  | some (false,b) => ⟨.visitor,s,cap*stride,deallocate cap stride,[],slice b⟩

def bytes (xs : List (Option α)) (stride : Nat) := Vec.capacity xs.length stride * stride

/-- Complete consumption moves the vector to the caller. Early return
drops exactly the successfully initialized prefix and frees all requested
capacity, including the unused tail. -/
theorem visit_exact (s : Store) (stride : Nat) (xs : List (Option α))
    (width : xs.length < 2^64) :
    visit s (Vec.capacity xs.length stride) stride xs =
      if xs.all Option.isSome then
        ⟨.returned,s,bytes xs stride,0,xs,[]⟩
      else
        ⟨.visitor,s,bytes xs stride,bytes xs stride,[],(initial xs).map some⟩ := by
  have all : xs.all Option.isSome = true → (initial xs).map some = xs := by
    clear width
    induction xs with
    | nil => simp [initial]
    | cons v vs ih => cases v <;> simp [initial] at * <;> grind
  rw [visit,reserved_fill stride xs width]
  cases h : xs.all Option.isSome with
  | false => simp [release_exact,bytes,slice_exact]
  | true => simp [slice_exact,all h,bytes]

/-- A visitor result describes the produced value only. Effects of nested
decoders on other allocations and counters are outside this projection. -/
def run (grant : Nat → Bool) (ids : List Address) (s : Store) (stride : Nat)
    (xs : List (Option α)) : Receipt α :=
  let n := xs.length
  if n * stride ≥ 2^64 then refused .length s
  else
    let r := Runtime.event ids s (NoritoScope.reserve (n * stride))
    if r.1 then
      match raw grant n stride with
      | none => refused (.allocation (n * stride)) r.2
      | some cap => visit r.2 cap stride xs
    else refused .budget r.2

/-- Exact status and counter snapshot at each failure point. The requested
byte count in AllocationFailed is the nominal charge, even when spare
capacity made the actual request larger. -/
theorem run_exact (grant : Nat → Bool) (ids : List Address) (s : Store) (stride : Nat)
    (xs : List (Option α)) (width : xs.length < 2^64) :
    run grant ids s stride xs =
      let charge := xs.length * stride
      let r := Runtime.event ids s (NoritoScope.reserve charge)
      if charge ≥ 2^64 then refused .length s
      else if !r.1 then refused .budget r.2
      else if !Vec.allocate grant xs.length stride then refused (.allocation charge) r.2
      else if xs.all Option.isSome then
        ⟨.returned,r.2,bytes xs stride,0,xs,[]⟩
      else
        ⟨.visitor,r.2,bytes xs stride,bytes xs stride,[],(initial xs).map some⟩ := by
  unfold run
  dsimp only
  rw [raw_exact]
  cases (Runtime.event ids s (NoritoScope.reserve (xs.length * stride))).1 <;>
    cases Vec.allocate grant xs.length stride <;> simp [visit_exact _ _ _ width]

/-- Project the slot machine onto the original storage action. In
particular, cleanup never rolls the counters back after a failed visit. -/
theorem refinement (grant : Nat → Bool) (ids : List Address) (s : Store) (stride : Nat)
    (xs : List (Option α)) (width : xs.length < 2^64) (layout : stride < 2^64) :
    let r := run grant ids s stride xs
    let a := Vec.step grant ids s (.storage xs.length stride)
    r.after = a.2 ∧ (r.status = .returned ↔ a.1 = true ∧ xs.all Option.isSome = true) ∧
      r.status ≠ .growth ∧ (r.status ≠ .returned → r.acquired = r.released) := by
  rw [run_exact _ _ _ _ _ width]
  simp only [Vec.step,Vec.representable,Vec.allocated,Vec.cost,width,layout,true_and,
    decide_eq_true_eq]
  by_cases h : xs.length * stride < 2^64
  · by_cases gate : (Runtime.event ids s (NoritoScope.reserve (xs.length * stride))).1 = true <;>
      by_cases memory : Vec.allocate grant xs.length stride = true <;>
      by_cases complete : xs.all Option.isSome = true <;>
      simp [h,Nat.not_le_of_lt h,refused,gate,memory,complete]
  · simp [h,Nat.le_of_not_lt h,refused]

end Fastpq.Security.Runtime.Storage
