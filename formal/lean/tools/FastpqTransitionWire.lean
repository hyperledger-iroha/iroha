import FastpqFundedLeaf
import Fastpq.Security.TransferWire

/-! State transitions in the funded execution-effect path. The sort ranks
are 0–3, while the wire tags are 32, 33, 34 and 37. Retirement emits
MetaSet. Neither role-permission operation arises on this path. Ordering
commits to the whole vector frame, preserving duplicates and their order. -/

-- Rust: crates/iroha_data_model/src/fastpq.rs::pub struct FastpqStateTransition {
-- Rust: crates/iroha_data_model/src/fastpq.rs::pub enum FastpqOperationKind {
-- Rust: crates/fastpq_prover/src/gadgets/public_transfer_statement/execution_effect.rs::fn operation_rank(
-- Rust: crates/fastpq_prover/src/gadgets/public_transfer_statement/execution_effect.rs::fn bounded_canonical_digest<
-- Rust: crates/fastpq_prover/src/gadgets/public_transfer_statement/execution_effect/funded_preparation.rs::pub(super) fn prepare(
namespace Fastpq.Security.TransitionWire
open NoritoProof (Bytes)
open SourceAdmission (Hash)
open StatementBinding (field vector header)
open TransferWire (splitField split_append triple untriple untriple_eq written)
open DecoderRefinement (little writeLE)
open PaymentDigest (payment)
set_option maxHeartbeats 1500000
set_option maxRecDepth 8192

inductive Operation where
  | transfer | mint | burn | metaSet
  deriving DecidableEq, Repr

def operation : Effects.Kind → Operation
  | .transfer => .transfer
  | .mint => .mint
  | .burn => .burn
  | .retire => .metaSet

def rank : Operation → Nat
  | .transfer => 0
  | .mint => 1
  | .burn => 2
  | .metaSet => 3

def tag : Operation → Nat
  | .transfer => 32
  | .mint => 33
  | .burn => 34
  | .metaSet => 37

structure Transition where
  key : Bytes
  pre : Bytes
  post : Bytes
  operation : Operation
  deriving DecidableEq, Repr

def rowSchema : Bytes := [77,97,197,169,93,84,228,212,141,199,250,150,60,194,196,115]
def schema : Bytes := [149,120,161,169,203,188,9,108,150,25,139,100,207,195,105,249]

def body (x : Transition) : Bytes :=
  field (vector x.key) ++ triple (vector x.pre) (vector x.post) (writeLE 4 (tag x.operation))

def rowFrame (x : Transition) : Bytes := StatementBinding.frame rowSchema (body x)

def records : List Transition → Bytes
  | [] => []
  | x :: xs => field (body x) ++ records xs

def sequence (xs : List Transition) : Bytes := writeLE 8 xs.length ++ records xs

/-- The borrowed TransitionSequence declares the root schema of
alloc::vec::Vec<iroha_data_model::fastpq::FastpqStateTransition>. -/
def frame (xs : List Transition) : Bytes := StatementBinding.frame schema (sequence xs)

def domain : Bytes := "fastpq:execution-effects:v1:ordering|".toUTF8.data.toList

def digest (xs : List Transition) : Hash := HashWriter.new payment (domain ++ frame xs)

/-- On a 64-bit host the encoded length must fit usize. The public
byte maximum includes the entire frame and excludes the hash domain. -/
def bounded (xs : List Transition) (max : Nat) : Option (Hash × Nat) :=
  let n := (frame xs).length
  if n < 2^64 ∧ n ≤ max then some (digest xs,n) else none

def readTag : Nat → Option Operation
  | 32 => some .transfer
  | 33 => some .mint
  | 34 => some .burn
  | 37 => some .metaSet
  | _ => none

def project (raw : Bytes) : Option Transition := do
  let first := splitField raw
  let (pre,post,op) := untriple first.2
  let k ← readTag (little op)
  return ⟨first.1.drop 8,pre.drop 8,post.drop 8,k⟩

def read (raw : Bytes) : Option Transition := do
  let x ← project raw
  if raw = body x then some x else none

def readRowFrame (raw : Bytes) : Option Transition := do
  let x ← read (raw.drop 40)
  if raw = rowFrame x then some x else none

def readMany : Nat → Bytes → Option (List Transition)
  | 0,bs => if bs.isEmpty then some [] else none
  | n+1,bs => do
    let (first,rest) := splitField bs
    let x ← read first
    let xs ← readMany n rest
    return x :: xs

def readSequence (raw : Bytes) : Option (List Transition) := do
  let n := little (raw.take 8)
  let bs := raw.drop 8
  if n ≤ bs.length then
    let xs ← readMany n bs
    if xs.length < 2^64 ∧ raw = sequence xs then some xs else none
  else none

def readFrame (raw : Bytes) : Option (List Transition) := do
  let xs ← readSequence (raw.drop 40)
  if raw = frame xs then some xs else none

theorem rank_eq {a b : Operation} : rank a = rank b ↔ a = b := by
  cases a <;> cases b <;> decide

theorem read_tag (op : Operation) :
    readTag (little (writeLE 4 (tag op))) = some op := by
  cases op <;> rfl

theorem contents (x : Bytes) : (vector x).drop 8 = x :=
  written 8 x.length ▸ List.drop_left (l₁ := writeLE 8 x.length) (l₂ := x)

theorem recover (x : Transition) : read (body x) = some x := by
  simp only [read,project,body,split_append,untriple_eq,read_tag,contents,
    Option.bind_eq_bind,Option.bind_some,Option.pure_def,↓reduceIte]

theorem read_iff {raw : Bytes} {x : Transition} :
    read raw = some x ↔ raw = body x := by
  constructor
  · intro ok
    obtain ⟨_,_,keep⟩ := Option.bind_eq_some_iff.mp ok
    split at keep
    · cases keep;assumption
    · contradiction
  · rintro rfl
    exact recover x

theorem body_eq {x y : Transition} : body x = body y ↔ x = y := by
  constructor
  · intro eq
    exact Option.some.inj ((recover x).symm.trans ((congrArg read eq).trans (recover y)))
  · rintro rfl
    rfl

private theorem header_size {s : Bytes} (size : s.length = 16) (b : Bytes) :
    (header s b).length = 40 := by
  simp only [header,List.length_append,written,size]
  rfl

private theorem inner {s : Bytes} (size : s.length = 16) (b : Bytes) :
    (StatementBinding.frame s b).drop 40 = b := by
  rw [StatementBinding.frame,← header_size size b,List.drop_left]

theorem row_iff {raw : Bytes} {x : Transition} :
    readRowFrame raw = some x ↔ raw = rowFrame x := by
  constructor
  · intro ok
    obtain ⟨_,_,keep⟩ := Option.bind_eq_some_iff.mp ok
    split at keep
    · cases keep;assumption
    · contradiction
  · rintro rfl
    have drop : (rowFrame x).drop 40 = body x := inner (s := rowSchema) rfl _
    simp [readRowFrame,drop,recover]

/-- Total cost of one compact field of the specified payload length. -/
def fieldSize (n : Nat) := (NoritoProof.digits (n+1) n).length + n

def rowSize (x : Transition) :=
  fieldSize (8+x.key.length) + (fieldSize (8+x.pre.length) +
    (fieldSize (8+x.post.length) + 5))

def dataSize : List Transition → Nat
  | [] => 0
  | x :: xs => fieldSize (rowSize x) + dataSize xs

def size (xs : List Transition) := 48 + dataSize xs

private theorem size_field (b : Bytes) : (field b).length = fieldSize b.length := by
  rw [field,List.length_append,fieldSize]

theorem size_body (x : Transition) : (body x).length = rowSize x := by
  simp only [body,triple,List.length_append,size_field,vector,written]
  rfl

theorem size_records (xs : List Transition) : (records xs).length = dataSize xs := by
  induction xs with
  | nil => rfl
  | cons x xs ih =>
    rw [records,List.length_append,size_field,size_body,ih,dataSize]

theorem size_frame (xs : List Transition) : (frame xs).length = size xs := by
  rw [frame,StatementBinding.frame,List.length_append,header_size (s := schema) rfl,
    sequence,List.length_append,written,size_records,size,← Nat.add_assoc]

theorem available (xs : List Transition) : xs.length ≤ dataSize xs := by
  induction xs with
  | nil => exact Nat.zero_le _
  | cons x xs ih =>
    rw [List.length_cons,dataSize,fieldSize,rowSize]
    omega

theorem many (xs : List Transition) : readMany xs.length (records xs) = some xs := by
  induction xs with
  | nil => rfl
  | cons x xs ih => simp [readMany,records,split_append,recover,ih]

theorem recover_sequence {xs : List Transition} (small : xs.length < 2^64) :
    readSequence (sequence xs) = some xs := by
  have head : (sequence xs).take 8 = writeLE 8 xs.length :=
    written 8 xs.length ▸ List.take_left (l₁ := writeLE 8 xs.length) (l₂ := records xs)
  have tail : (sequence xs).drop 8 = records xs :=
    written 8 xs.length ▸ List.drop_left (l₁ := writeLE 8 xs.length) (l₂ := records xs)
  have fit : xs.length < 256^8 := by omega
  simp [readSequence,head,tail,TransferWire.load _ _ fit,size_records,available,many,small]

theorem sequence_iff {raw : Bytes} {xs : List Transition} :
    readSequence raw = some xs ↔ xs.length < 2^64 ∧ raw = sequence xs := by
  constructor
  · intro pass
    unfold readSequence at pass
    dsimp only at pass
    split at pass
    · obtain ⟨_,_,keep⟩ := Option.bind_eq_some_iff.mp pass
      split at keep
      · cases keep;assumption
      · contradiction
    · contradiction
  · rintro ⟨small,rfl⟩
    exact recover_sequence small

theorem unframe (xs : List Transition) : (frame xs).drop 40 = sequence xs :=
  inner (s := schema) rfl _

theorem frame_iff {raw : Bytes} {xs : List Transition} :
    readFrame raw = some xs ↔ xs.length < 2^64 ∧ raw = frame xs := by
  constructor
  · intro pass
    obtain ⟨_,seq,keep⟩ := Option.bind_eq_some_iff.mp pass
    split at keep
    · cases keep;exact ⟨(sequence_iff.mp seq).1,by assumption⟩
    · contradiction
  · rintro ⟨small,rfl⟩
    simp [readFrame,unframe,recover_sequence small]

/-- Compact row lengths separate adjacent records, so equality of the
record streams already fixes every element in order, including duplicates. -/
theorem records_eq {xs ys : List Transition} (same : records xs = records ys) : xs = ys := by
  induction xs generalizing ys with
  | nil =>
    cases ys with
    | nil => rfl
    | cons y ys =>
      have long := available (y :: ys)
      rw [← size_records,← same] at long
      simp [records] at long
  | cons x xs ih =>
    cases ys with
    | nil =>
      have long := available (x :: xs)
      rw [← size_records,same] at long
      simp [records] at long
    | cons y ys =>
      rw [records,records] at same
      obtain ⟨head,tail⟩ := StatementBinding.split_field same
      rw [body_eq.mp head,ih tail]

theorem sequence_eq {xs ys : List Transition} : sequence xs = sequence ys ↔ xs = ys := by
  constructor
  · intro eq
    apply records_eq
    have drop (zs : List Transition) : (sequence zs).drop 8 = records zs :=
      written 8 zs.length ▸ List.drop_left (l₁ := writeLE 8 zs.length) (l₂ := records zs)
    rw [← drop xs,← drop ys,eq]
  · rintro rfl
    rfl

theorem frame_eq {xs ys : List Transition} : frame xs = frame ys ↔ xs = ys := by
  constructor
  · intro eq
    exact sequence_eq.mp ((unframe xs).symm.trans ((congrArg (List.drop 40) eq).trans (unframe ys)))
  · rintro rfl
    rfl

theorem row_bound {xs : List Transition} {x : Transition} (mem : x ∈ xs) :
    rowSize x ≤ dataSize xs := by
  induction xs with
  | nil => contradiction
  | cons y ys ih =>
    rw [dataSize,fieldSize]
    rcases List.mem_cons.mp mem with rfl | tail
    · omega
    · have := ih tail
      omega

/-- One frame bound also covers the sequence count and the three byte
vector counts on each row. -/
theorem counts {xs : List Transition} (fit : (frame xs).length < 2^64) :
    xs.length < 2^64 ∧ ∀ x ∈ xs, x.key.length < 2^64 ∧ x.pre.length < 2^64 ∧
      x.post.length < 2^64 := by
  rw [size_frame,size] at fit
  refine ⟨by have := available xs; omega,?_⟩
  intro x mem
  have h := row_bound mem
  unfold rowSize fieldSize at h
  omega

/-- The hash callback writes the domain once, then the canonical frame
in any number of chunks. A failed callback returns no hash. -/
theorem ordered {ε : Type} {xs : List Transition} {parts : List Bytes}
    (emitted : parts.flatten = frame xs) (finish : Except ε Unit) :
    HashWriter.newFromWriter payment (domain :: parts) finish =
      finish.map (fun _ => digest xs) := by
  cases finish with
  | error err => rfl
  | ok done =>
    cases done
    rw [HashWriter.writer_success,List.flatten_cons,emitted]
    rfl

theorem chunks (xs : List Transition) :
    HashWriter.newFromChunks payment [domain,frame xs] = digest xs := by
  rw [HashWriter.marked]
  simp only [List.flatten_cons,List.flatten_nil,List.append_nil,digest]

theorem bounded_iff {xs : List Transition} {max n : Nat} {h : Hash} :
    bounded xs max = some (h,n) ↔
    (frame xs).length < 2^64 ∧ (frame xs).length ≤ max ∧
    h = digest xs ∧ n = (frame xs).length := by
  unfold bounded
  dsimp only
  split
  · next fit =>
    exact ⟨fun eq => ⟨fit.1,fit.2,(Prod.mk.inj (Option.some.inj eq)).1.symm,
      (Prod.mk.inj (Option.some.inj eq)).2.symm⟩,by rintro ⟨_,_,rfl,rfl⟩;rfl⟩
  · next no =>
    exact ⟨fun _ => by contradiction,fun ok => (no ⟨ok.1,ok.2.1⟩).elim⟩

theorem measured (xs : List Transition) (max : Nat) :
    bounded xs max = if size xs < 2^64 ∧ size xs ≤ max then some (digest xs,size xs) else none := by
  rw [bounded,size_frame]

theorem refused {xs : List Transition} {max : Nat} :
    bounded xs max = none ↔ max < size xs ∨ 2^64 ≤ size xs := by
  rw [measured]
  split
  · exact ⟨fun _ => by contradiction,fun _ => by omega⟩
  · exact ⟨fun _ => by omega,fun _ => rfl⟩

theorem boundary {xs : List Transition} (fit : size xs < 2^64) :
    bounded xs (size xs) = some (digest xs,size xs) ∧ bounded xs (size xs - 1) = none := by
  refine ⟨by simp [measured,fit],refused.mpr (.inl ?_)⟩
  unfold size
  omega

theorem decoded {xs : List Transition} {max n : Nat} {h : Hash}
    (pass : bounded xs max = some (h,n)) :
    readFrame (frame xs) = some xs ∧ readSequence (sequence xs) = some xs := by
  have fit := (counts (bounded_iff.mp pass).1).1
  exact ⟨frame_iff.mpr ⟨fit,rfl⟩,recover_sequence fit⟩

end Fastpq.Security.TransitionWire
