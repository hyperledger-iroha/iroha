import Fastpq.Security.RuntimeVerifier

/-! Storage admission for the ordinary, serial q77 element sequences.
Norito debits count × stride before calling Vec::try_reserve on an
empty vector. The actual allocation request can be larger. The 64-bit
capacity rules below specialize Rust 1.99.1 alloc/src/raw_vec/mod.rs
(min_non_zero_cap, needs_to_grow and grow_amortized) to this call site.
The allocator's decisions are explicit inputs indexed by reservation
site in the event stream. No assumption of infallible allocation. -/

-- Rust: crates/norito/src/core.rs::fn try_decode_vec_with_capacity<
-- Rust: crates/norito/src/core.rs::fn reserve_decode_sequence_storage<
-- Rust: crates/norito/src/core.rs::fn plan(&self)
-- Rust: crates/norito/src/core.rs::fn decode_sequence_values<
-- Rust: crates/norito/src/core/collection.rs::fn reserve_capacity<C: Default>(
-- Rust: crates/norito/src/core/collection.rs::impl<T> DecodeCollection<T> for Vec<T>
-- Rust: crates/fastpq_prover/src/backend/deep_proof.rs::struct DeepProof {

namespace Fastpq.Security.Runtime.Vec
open NoritoScope

def minimum (stride : Nat) : Nat :=
  if stride = 1 then 8 else if stride ≤ 1024 then 4 else 1

def capacity (count stride : Nat) : Nat :=
  if stride = 0 then 2^64-1
  else if count = 0 then 0 else max (minimum stride) count

/-- At every push there is a free slot from the initial reservation. -/
theorem no_regrowth (count stride : Nat) (width : count < 2^64)
    (i : Nat) (hi : i < count) : i < capacity count stride := by
  unfold capacity
  split
  · omega
  split
  · omega
  · exact Nat.lt_of_lt_of_le hi (Nat.le_max_right _ _)

/-- Layout::array for a valid Rust element type. The stride is already
a multiple of its alignment. The empty and zero-sized cases skip the
allocator. A reservation past isize::MAX cannot reach it. -/
def allocate (grant : Nat → Bool) (count stride : Nat) : Bool :=
  let bytes := capacity count stride * stride
  if bytes = 0 then true
  else if bytes < 2^63 then grant bytes else false

theorem two_fields (grant : Nat → Bool) :
    capacity 2 32 = 4 ∧ 2 * 32 = (64 : Nat) ∧ allocate grant 2 32 = grant 128 := by
  exact ⟨rfl,rfl,rfl⟩

/-- The first guard is the usize checked multiplication. The byte
reservation runs before the allocator, so its failure still leaves the
successfully visited prefix charged. -/
inductive Action where
  | check (u : Usage)
  | storage (count stride : Nat)

def cost : Action → Usage
  | .check u => u
  | .storage n w => NoritoScope.reserve (n*w)

def representable : Action → Bool
  | .check _ => true
  | .storage n w => decide (n < 2^64 ∧ w < 2^64 ∧ n*w < 2^64)

def allocated (grant : Nat → Bool) : Action → Bool
  | .check _ => true
  | .storage n w => allocate grant n w

def step (grant : Nat → Bool) (ids : List Address) (s : Store) (a : Action) :
    Bool × Store :=
  if representable a then
    let r := Runtime.event ids s (cost a)
    if r.1 then (allocated grant a,r.2) else r
  else (false,s)

theorem overflow (grant : Nat → Bool) (ids : List Address) (s : Store) (n w : Nat)
    (large : 2^64 ≤ n*w) : step grant ids s (.storage n w) = (false,s) := by
  simp [step,representable,Nat.not_lt.mpr large]

theorem allocator_failure (grant : Nat → Bool) (ids : List Address)
    (s after : Store) (n w : Nat) (width : representable (.storage n w) = true)
    (debit : Runtime.event ids s (NoritoScope.reserve (n*w)) = (true,after))
    (failure : allocate grant n w = false) :
    step grant ids s (.storage n w) = (false,after) := by
  simp [step,width,cost,debit,allocated,failure]

abbrev Allocator := Nat → Nat → Bool

def execute (alloc : Allocator) (i : Nat) (ids : List Address) (s : Store) :
    List Action → Bool × Store
  | [] => (true,s)
  | a :: tail =>
    let r := step (alloc i) ids s a
    if r.1 then execute alloc (i+1) ids r.2 tail else r

def available (alloc : Allocator) (i : Nat) : List Action → Bool
  | [] => true
  | a :: tail =>
    representable a && allocated (alloc i) a && available alloc (i+1) tail

/-- Factor the success path into physical allocation decisions and
cumulative resource checks, without constraining the former. -/
theorem execute_exact (alloc : Allocator) (i : Nat) (ids : List Address) (s : Store)
    (ops : List Action) :
    (execute alloc i ids s ops).1 =
      ((Runtime.run ids s (ops.map cost)).1 && available alloc i ops) := by
  induction ops generalizing i s with
  | nil => rfl
  | cons a tail ih =>
    rw [execute,available,List.map_cons,Runtime.run,step]
    cases shape : representable a
    · simp
    · cases h : Runtime.event ids s (cost a) with
      | mk pass after =>
        cases pass <;> cases permit : allocated (alloc i) a <;> simp [ih]

/-- The field decoder first reserves the span vector, checks declared
payload widths and then reserves the typed output. -/
def vector (span : Nat) (v : NoritoScope.Vector) : List Action :=
  let n := v.widths.length
  [.check ⟨n,0,n,0,v.peak⟩,.check (NoritoScope.reserve n),.storage n span] ++
    v.widths.map (fun w => .check (NoritoScope.reserve w)) ++ [.storage n v.storage]

theorem vector_exact (span : Nat) (v : NoritoScope.Vector) :
    (vector span v).map cost = events span v := by
  simp [vector,events,List.map_map,Function.comp_def,cost]

noncomputable section

def requests (l : Layout) (d : ProofArrays.DeepProof) : List Action :=
  .check { zero with field := (NoritoProof.payload.put d).length, depth := 1 } ::
    (plan l d).flatMap (vector l.span)

theorem requests_exact (l : Layout) (d : ProofArrays.DeepProof) :
    (requests l d).map cost = trace l d := by
  rw [requests,trace,List.map_cons,cost]
  congr 1
  generalize plan l d = vs
  induction vs with
  | nil => rfl
  | cons v vs ih =>
    rw [List.flatMap_cons,List.flatMap_cons,List.map_append,vector_exact,ih]

def storage (alloc : Allocator) (t : Thread) (n allocation start : Nat) (ops : List Action) :=
  let d := enterDecode t n allocation
  let r := execute alloc 0 (layers d.scope.head start) d.store ops
  (r.1,restore t.scope { d with store := r.2 })

theorem restored (alloc : Allocator) (t : Thread) (n allocation start : Nat) (ops : List Action) :
    (storage alloc t n allocation start ops).2.scope = t.scope := rfl

/-- Acceptance with the allocator's actual decisions implies the
original byte verifier's admission. The reverse implication needs
exactly the requested allocations, including spare capacity. -/
theorem admission (alloc : Allocator) (t : Thread) (l : Layout)
    (archive start : Nat) (metered : Bool) (s : Submission) (d : ProofArrays.DeepProof) :
    (s.bytes = NoritoProof.encode d ∧ ProofArrays.preflight d = true ∧
      NoritoProof.limits s.policy.proof d = true) ∧
      s.bytes.length - 40 ≤ archive ∧
      (storage alloc t s.bytes.length s.policy.allocation start (requests l d)).1 = true ↔
    decode (environment t l archive metered) s = some d ∧
      available alloc 0 (requests l d) = true := by
  rw [Runtime.acceptance t l archive start metered s d]
  unfold storage scopedRun
  dsimp only
  rw [execute_exact,requests_exact,Bool.and_eq_true]
  simp only [and_assoc]

end
end Fastpq.Security.Runtime.Vec
