import Fastpq.Security.SourceAdmission

/-! Exact outer frames of an ordinary execution-effect proof. Payloads
for the original leaf, public inputs, transitions and tape enter as
serialized bytes. Equality below does not require a property of CRC64
or collision resistance of any digest. -/

-- Rust: crates/fastpq_prover/src/backend/compact_execution_effect_batch.rs::const IDENTITY:
-- Rust: crates/fastpq_prover/src/backend/compact_execution_effect_batch.rs::struct BoundBatchContext<
-- Rust: crates/fastpq_prover/src/backend/compact_execution_effect_batch.rs::struct BoundSegmentContext<
-- Rust: crates/fastpq_prover/src/backend/compact_execution_effect_batch.rs::fn segment_context(
-- Rust: crates/fastpq_prover/src/backend/compact_execution_effect_batch.rs::fn preflight(
-- Rust: crates/fastpq_prover/src/gadgets/public_transfer_statement/execution_effect.rs::impl norito::SerializePayload for SourceExecutionEffectStatement<
-- Rust: crates/norito/src/core.rs::pub fn write_element_sequence<
-- Rust: crates/norito/src/core.rs::fn write_byte_slice(

namespace Fastpq.Security.EffectFrame
open StatementBinding DecoderRefinement
open NoritoProof (Bytes)
open SourceAdmission (Hash)
set_option maxHeartbeats 1200000
set_option maxRecDepth 4096

def identity : Bytes :=
  "fastpq:compact:v1:execution-effect-bundle-segment:v1:342cols:923slots:65536rows".toUTF8.data.toList

def batchSchema : Bytes := [135,165,48,3,33,132,0,124,99,178,83,63,132,200,6,166]
def segmentSchema : Bytes := [170,188,60,117,233,182,147,138,37,50,97,63,126,193,63,12]

structure Payload where
  inputs : Bytes
  ordering : Hash
  rows : List Bytes
  tape : Bytes
  deriving DecidableEq

structure Batch where
  count : UInt32
  leaf : Bytes
  payload : Payload
  roots : List Hash
  deriving DecidableEq

def sequence (xs : List Bytes) := writeLE 8 xs.length ++ xs.flatMap field

/-- A field declared as a literal array of 32 bytes has one prefix.
Each generic array in an element sequence frames its individual bytes. -/
def root (v : Hash) := v.toList.flatMap (fun b => field [b])

def payload (p : Payload) : Bytes :=
  field p.inputs ++ (field p.ordering.toList ++ (field (sequence p.rows) ++ field p.tape))

def batch (b : Batch) := frame batchSchema
  (field [1,0] ++ (word b.count.toNat ++ (field b.leaf ++
    (field (payload b.payload) ++ field (sequence (b.roots.map root))))))

def segment (b : Batch) (i : UInt32) := frame segmentSchema
  (field [1,0] ++ (word b.count.toNat ++ (word i.toNat ++ field (vector (batch b)))))

def select (b : Batch) (i : UInt32) : Option Bytes :=
  if i < b.count ∧ b.roots.length + 1 = b.count.toNat then some (segment b i) else none

private theorem written (n x : Nat) : (writeLE n x).length = n := by
  induction n generalizing x <;> simp [writeLE, *]

private theorem drop {a b c d : Bytes} (len : a.length = c.length)
    (eq : a ++ b = c ++ d) : b = d := by
  have h := congrArg (List.drop a.length) eq
  rw [List.drop_left,len,List.drop_left] at h
  exact h

private theorem unframe {s a b : Bytes} (h : frame s a = frame s b) : a = b := by
  unfold frame at h
  exact drop (by simp only [header,List.length_append,written]) h

private theorem last {a b : Bytes} (h : field a = field b) : a = b :=
  (split_field (r := []) (s := []) (by rw [h])).1

private theorem word_eq {x y : UInt32} (h : writeLE 4 x.toNat = writeLE 4 y.toNat) : x = y := by
  let c := NoritoProof.Codec.number 4
  have ok (t : UInt32) : c.valid t.toNat = true := decide_eq_true (show t.toNat < 256^4 from t.toNat_lt)
  have e : c.finish (c.put x.toNat) = c.finish (c.put y.toNat) :=
    congrArg c.finish h
  rw [c.complete _ (ok _),c.complete _ (ok _),Option.some.injEq] at e
  exact UInt32.toNat_inj.mp e

private theorem fields {a b : List Bytes} (h : a.flatMap field = b.flatMap field) : a = b := by
  have pos (x : Bytes) (xs : List Bytes) : field x ++ xs.flatMap field ≠ [] := by
    simp only [field,NoritoProof.digits]
    split <;> simp
  induction a generalizing b with
  | nil => cases b with
    | nil => rfl
    | cons y ys => exact False.elim (pos y ys h.symm)
  | cons x xs ih => cases b with
    | nil => exact False.elim (pos x xs h)
    | cons y ys =>
      obtain ⟨a,b⟩ := split_field (x := x) (y := y) (r := xs.flatMap field)
        (s := ys.flatMap field) h
      rw [a,ih b]

theorem sequence_eq {a b : List Bytes} (h : sequence a = sequence b) : a = b := by
  unfold sequence at h
  exact fields (drop (by rw [written,written]) h)

private theorem vec_eq {a b : Hash} (h : a.toList = b.toList) : a = b := by
  exact Vector.toList_inj.mp h

theorem roots_eq {a b : List Hash} (h : a.map root = b.map root) : a = b := by
  refine (List.map_inj_right ?_).mp h
  intro x y same
  apply vec_eq
  have eq : x.toList.map (fun b => [b]) = y.toList.map (fun b => [b]) := by
    apply fields
    simp only [List.flatMap_map]
    exact same
  exact (List.map_inj_right (by intro u v e; simpa using e)).mp eq

theorem payload_eq {a b : Payload} (h : payload a = payload b) : a = b := by
  unfold payload at h
  obtain ⟨i,h⟩ := split_field h
  obtain ⟨o,h⟩ := split_field h
  obtain ⟨r,t⟩ := split_field h
  have h₁ := vec_eq o
  have h₂ := sequence_eq r
  have h₃ := last t
  cases a; cases b; simp_all only

theorem batch_eq {a b : Batch} (h : batch a = batch b) : a = b := by
  unfold batch word at h
  obtain ⟨_,h⟩ := split_field (unframe h)
  obtain ⟨c,h⟩ := split_field h
  obtain ⟨l,h⟩ := split_field h
  obtain ⟨p,r⟩ := split_field h
  have h₁ := word_eq c
  have h₂ := payload_eq p
  have h₃ := roots_eq (sequence_eq (last r))
  cases a; cases b; simp_all only

theorem segment_eq {a b : Batch} {i j : UInt32} (h : segment a i = segment b j) :
    a = b ∧ i = j := by
  unfold segment word at h
  obtain ⟨_,h⟩ := split_field (unframe h)
  obtain ⟨_,h⟩ := split_field h
  obtain ⟨o,t⟩ := split_field h
  have v := last t
  unfold vector at v
  exact ⟨batch_eq (drop (by rw [written,written]) v),word_eq o⟩

theorem selected {a b : Batch} {i j : UInt32} {ctx : Bytes}
    (l : select a i = some ctx) (r : select b j = some ctx) :
    a = b ∧ i = j ∧ i < a.count ∧ a.roots.length + 1 = a.count.toNat := by
  unfold select at l r
  split at l <;> try contradiction
  split at r <;> try contradiction
  obtain ⟨ha,hi⟩ := segment_eq (Option.some.inj (l.trans r.symm))
  exact ⟨ha,hi,by assumption⟩

end Fastpq.Security.EffectFrame
