import Fastpq.Security.NoritoScope
import Fastpq.Security.NoritoProof

/-! Resource events for a canonical q77 DTO. Struct members are borrowed.
The vectors contain digests, field elements and records. None advertises
a built-in scalar width, so the serial reader uses the general sequence
plan. It charges the count, span array, every element's declared payload
and the typed destination before visiting the children in order. The
register sizes depend on Rust's target layout. -/

-- Rust: crates/norito/src/core.rs::fn read_sequence_source(
-- Rust: crates/norito/src/core.rs::fn read_seq_len_slice(
-- Rust: crates/norito/src/core.rs::fn plan(&self)
-- Rust: crates/norito/src/core.rs::fn read_len_from_slice_with_flags(
-- Rust: crates/norito/src/core.rs::fn read_charged_field_len(
-- Rust: crates/norito/src/core.rs::fn decode_sequence_values<
-- Rust: crates/norito/src/core.rs::fn reserve_decode_sequence_storage<
-- Rust: crates/norito/src/core.rs::fn visit_sequence_plan<
-- Rust: crates/norito/src/core.rs::fn decode_vec_from_slice_serial<
-- Rust: crates/norito/src/core.rs::fn decode_typed_sequence<
-- Rust: crates/norito/src/core.rs::const __NORITO_SCALAR_WIDTH: Option<usize> = None
-- Rust: crates/norito/src/core/scalar_sequence.rs::const fn select<
-- Rust: crates/norito/src/core.rs::fn inspect_field_len(
-- Rust: crates/norito/src/core.rs::fn decode_context_field_into(
-- Rust: crates/norito/src/core.rs::struct SequenceSpan {
-- Rust: crates/norito/src/core/collection.rs::impl<T> DecodeCollection<T> for Vec<T>
-- Rust: crates/fastpq_prover/src/backend/deep_proof.rs::struct DeepProof {
-- Rust: crates/fastpq_prover/src/backend/deep_proof.rs::struct FriRound {
-- Rust: crates/fastpq_prover/src/backend/deep_proof.rs::struct FriGroup {
-- Rust: crates/fastpq_prover/src/backend/deep_proof.rs::struct RowOpening {
-- Rust: crates/fastpq_prover/src/backend/deep_proof.rs::struct QuotientMaskOpening {
-- Rust: crates/fastpq_prover/src/backend/deep_proof.rs::fn maximum_frame_bytes()

namespace Fastpq.Security.NoritoScope
open ProofArrays
open NoritoProof (Codec)
noncomputable section

structure Layout where
  span : Nat
  digest : Nat
  fp : Nat
  row : Nat
  pair : Nat
  round : Nat
  group : Nat
  deriving DecidableEq, Repr

def native64 : Layout := ⟨16,32,32,2416,104,48,496⟩

/-- Peak depth reached within this field, relative to the root's caller.
A nonempty vector of structs also visits the fields of each struct. -/
structure Vector where
  storage : Nat
  peak : Nat
  widths : List Nat

def reserve (n : Nat) : Usage := { zero with bytes := n }

/-- The root field test subsumes the tests on all of its borrowed
subslices. Peak depth is charged once for the whole vector. -/
def events (span : Nat) (v : Vector) : List Usage :=
  let n := v.widths.length
  [⟨n,0,n,0,v.peak⟩,reserve n,reserve (n*span)] ++
    v.widths.map reserve ++ [reserve (n*v.storage)]

private theorem payloads (ws : List Nat) : total (ws.map reserve) = reserve ws.sum := by
  induction ws with
  | nil => rfl
  | cons w ws ih =>
    rw [List.map_cons,total,ih,List.sum_cons]
    rfl

def summarize (span : Nat) (v : Vector) : Usage :=
  let n := v.widths.length
  ⟨n,0,n,n*(1+span+v.storage)+v.widths.sum,v.peak⟩

theorem vector_usage (span : Nat) (v : Vector) :
    total (events span v) = summarize span v := by
  rw [events,total_append,total_append,payloads]
  simp [total,zero,reserve,join,summarize,Nat.mul_add]
  <;> omega

def vector {A : Type} (c : Codec A) (xs : List A) (storage empty nonempty : Nat) : Vector :=
  ⟨storage,if xs.isEmpty then empty else nonempty,xs.map (fun x => (c.put x).length)⟩

def fixed (n width storage peak : Nat) : Vector :=
  ⟨storage,peak,List.replicate n width⟩

/-- Every canonical element of equal width incurs the same charge,
including the one-byte metadata reservation. -/
theorem uniform_usage (span n width storage peak : Nat) :
    summarize span (fixed n width storage peak) =
      ⟨n,0,n,n*(1+span+storage+width),peak⟩ := by
  have h : (List.replicate n width).sum = n * width := by
    induction n with
    | zero => simp
    | succ n ih => rw [List.replicate_succ,List.sum_cons,ih,Nat.succ_mul,Nat.add_comm]
  simp only [summarize,fixed,List.length_replicate,h,Nat.mul_add]

/-- The root is at depth one. A group is at five, and its index and
raw fiber occupy depth six. A sibling digest ends one level earlier. -/
def roundPlan (l : Layout) (r : FriRound) : List Vector :=
  [vector NoritoProof.group r.groups l.group 4 6,
   vector NoritoProof.digest r.siblings l.digest 4 5]

def plan (l : Layout) (d : DeepProof) : List Vector :=
  [vector NoritoProof.digest d.friRoots l.digest 2 3,
   fixed 301 32 l.fp 4, fixed 301 32 l.fp 4, fixed 2 32 l.fp 4,
   vector NoritoProof.row d.rows l.row 2 4,
   vector NoritoProof.quotient d.quotients l.pair 2 4,
   vector NoritoProof.digest d.rowSiblings l.digest 2 3,
   vector NoritoProof.digest d.pairSiblings l.digest 2 3,
   vector NoritoProof.friRound d.rounds l.round 2 3] ++
  d.rounds.flatMap (roundPlan l) ++ [fixed 128 32 l.fp 3]

def trace (l : Layout) (d : DeepProof) : List Usage :=
  { zero with field := (NoritoProof.payload.put d).length, depth := 1 } ::
    (plan l d).flatMap (events l.span)

theorem flatten (span : Nat) (vs : List Vector) :
    total (vs.flatMap (events span)) = total (vs.map (summarize span)) := by
  induction vs with
  | nil => rfl
  | cons v vs ih =>
    rw [List.flatMap_cons,total_append,vector_usage,ih,List.map_cons,total]

private theorem rounds (l : Layout) (rs : List FriRound) :
    (total ((rs.flatMap (roundPlan l)).map (summarize l.span))).elements =
      (rs.map (fun r => r.groups.length + r.siblings.length)).sum := by
  induction rs with
  | nil => rfl
  | cons r rs ih =>
    rw [List.flatMap_cons,List.map_append,total_append,List.map_cons,List.sum_cons]
    change (total ((roundPlan l r).map (summarize l.span))).elements +
      (total ((rs.flatMap (roundPlan l)).map (summarize l.span))).elements = _
    rw [ih]
    simp only [roundPlan,List.map_cons,List.map_nil,total,join,summarize,vector,
      List.length_map,zero,Nat.add_zero]

/-- The total element count of the concrete traversal is the count
checked by the byte decoder. Inline rows and fibers add no vector. -/
theorem element_count (l : Layout) (d : DeepProof) :
    (total (trace l d)).elements = NoritoProof.elements d := by
  rw [trace,total,flatten,plan,List.map_append,List.map_append,total_append,total_append]
  simp only [join,rounds,List.map_cons,List.map_nil,total,summarize,vector,fixed,
    List.length_map,List.length_replicate,zero,NoritoProof.elements]
  omega

/-- Widths of the five group elements and round bodies in the linked
maximal fixture. These formulas account for compact prefixes only when
they are inside the charged element payload. -/
def fieldWidth (n : Nat) := (NoritoProof.digits 3 n).length + n

def fixtureRound (arity siblings : Nat) : Nat :=
  let group := fieldWidth 4 + fieldWidth (1 + 32*(arity-1))
  fieldWidth (8 + 77*fieldWidth group) + fieldWidth (8 + siblings*fieldWidth 32)

def maximal (l : Layout) : List Vector :=
  let specs : List (Nat × Nat) := [(16,975),(16,667),(8,436),(8,205),(4,51)]
  [fixed 6 32 l.digest 3, fixed 301 32 l.fp 4, fixed 301 32 l.fp 4,
   fixed 2 32 l.fp 4, fixed 77 (fieldWidth 4 + fieldWidth 2408) l.row 4,
   fixed 77 (fieldWidth 4 + 3*fieldWidth 32) l.pair 4,
   fixed 1283 32 l.digest 3, fixed 1283 32 l.digest 3,
   ⟨l.round,3,specs.map (fun s => fixtureRound s.1 s.2)⟩] ++
  specs.flatMap (fun s =>
    [fixed 77 (fieldWidth 4 + fieldWidth (1 + 32*(s.1-1))) l.group 6,
     fixed s.2 32 l.digest 5]) ++ [fixed 128 32 l.fp 3]

def maximumTrace (l : Layout) :=
  { zero with field := 500084-40, depth := 1 } :: (maximal l).flatMap (events l.span)

theorem maximum_usage :
    total (maximumTrace native64) = ⟨1283,500044,6182,1360572,6⟩ := by
  rw [maximumTrace,total,flatten]
  simp only [maximal,List.flatMap_cons,List.flatMap_nil,List.cons_append,List.nil_append,
    List.map_cons,List.map_nil,uniform_usage]
  decide +kernel

end
end Fastpq.Security.NoritoScope
