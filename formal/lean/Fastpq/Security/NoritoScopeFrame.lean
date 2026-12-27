import Fastpq.Security.NoritoProof

/-! Exact canonical output comparison in the two Norito writer branches.
The state is the unread expected suffix. A mismatch is sticky, so it
can be represented by none even when the Rust serializer keeps running.
The comparisons concern completed writes. A failed writer never accepts. -/

-- Rust: crates/norito/src/core/encode_writers.rs::fn compare(&mut self, bytes:
-- Rust: crates/norito/src/core/encode_writers.rs::fn finish_exact(
-- Rust: crates/norito/src/core/encode_writers.rs::fn skip_matched(
-- Rust: crates/norito/src/core/encode_frames.rs::fn compare_typed_frame_with_payload<
-- Rust: crates/norito/src/lib.rs::fn verify_exact_frame_with_layout_code<
-- Rust: crates/norito/src/lib.rs::fn decode_canonical_with_scopes_into_slot<

namespace Fastpq.Security.NoritoScope
open NoritoProof (Bytes header frame encode)
open ProofArrays (DeepProof)

def compareChunk (expected chunk : Bytes) : Option Bytes :=
  if chunk.length ≤ expected.length ∧ expected.take chunk.length = chunk
  then some (expected.drop chunk.length) else none

theorem chunk_exact (bs xs rest : Bytes) :
    compareChunk bs xs = some rest ↔ bs = xs ++ rest := by
  constructor
  · intro ok
    unfold compareChunk at ok
    split at ok
    · next h =>
      cases ok
      exact (List.take_append_drop xs.length bs).symm.trans
        (congrArg (fun v => v ++ bs.drop xs.length) h.2)
    · contradiction
  · rintro rfl
    simp [compareChunk]

def compareChunks (expected : Bytes) : List Bytes → Option Bytes
  | [] => some expected
  | x::xs => (compareChunk expected x).bind fun rest => compareChunks rest xs

theorem chunks_exact (bs : Bytes) (chunks : List Bytes) (rest : Bytes) :
    compareChunks bs chunks = some rest ↔ bs = chunks.flatten ++ rest := by
  induction chunks generalizing bs with
  | nil => simp [compareChunks]
  | cons x xs ih =>
    simp only [compareChunks,Option.bind_eq_some_iff,chunk_exact,ih,List.flatten_cons,
      List.append_assoc]
    constructor
    · rintro ⟨_,e,rfl⟩; exact e
    · intro ok; exact ⟨_,ok,rfl⟩

/-- The comparison of a complete frame requires both a successful
serializer and consumption of the entire original byte slice. -/
def finishExact (bs : Bytes) (chunks : List Bytes) (ok : Bool) :=
  ok && (compareChunks bs chunks == some [])

theorem finish_exact (bs : Bytes) (chunks : List Bytes) (ok : Bool) :
    finishExact bs chunks ok = true ↔ ok = true ∧ bs = chunks.flatten := by
  simp only [finishExact,Bool.and_eq_true,beq_iff_eq,chunks_exact,List.append_nil]

/-- In the ordinary branch the writer checks payload bytes first.
Only the matched prefix contributes to the CRC and declared length.
The final cursor advances by the matched length after the header. -/
def compareFrame (metered : Bool) (bs : Bytes) (chunks : List Bytes) : Bool :=
  if metered then finishExact bs (header chunks.flatten :: chunks) true
  else
    let expected := bs.drop 40
    match compareChunks expected chunks with
    | none => false
    | some rest =>
      let n := expected.length - rest.length
      let matched := expected.take n
      match compareChunk bs (header matched) with
      | none => false
      | some tail => n == tail.length

private theorem ordinary (bs : Bytes) (chunks : List Bytes) :
    compareFrame false bs chunks = true ↔ bs = frame chunks.flatten := by
  constructor
  · intro ok
    simp only [compareFrame,Bool.false_eq_true,if_false] at ok
    cases h : compareChunks (bs.drop 40) chunks with
    | none => rw [h] at ok; contradiction
    | some rest =>
      rw [h] at ok
      have eq := (chunks_exact _ _ _).mp h
      have len : (bs.drop 40).length - rest.length = chunks.flatten.length := by
        rw [eq,List.length_append,Nat.add_sub_cancel]
      have same : (bs.drop 40).take ((bs.drop 40).length - rest.length) = chunks.flatten := by
        rw [len,eq,List.take_left]
      simp only [same] at ok
      rw [len] at ok
      cases b : compareChunk bs (header chunks.flatten) with
      | none => rw [b] at ok; contradiction
      | some tail =>
        rw [b] at ok
        have width := beq_iff_eq.mp ok
        have head := (chunk_exact _ _ _).mp b
        have extra : tail = chunks.flatten ++ rest := by
          rw [← eq,head,← NoritoProof.header_width chunks.flatten,List.drop_left]
        have empty : rest = [] := by
          rw [extra,List.length_append] at width
          exact List.eq_nil_of_length_eq_zero (by omega)
        rw [head,extra,empty,List.append_nil,frame]
  · rintro rfl
    have ok := (chunks_exact chunks.flatten chunks []).mpr (List.append_nil _).symm
    have head := (chunk_exact (frame chunks.flatten) (header chunks.flatten)
      chunks.flatten).mpr rfl
    simp only [compareFrame,Bool.false_eq_true,if_false,NoritoProof.body_of_frame,ok,
      List.length_nil,Nat.sub_zero,List.take_length,head,beq_self_eq_true]

theorem compare_exact (metered : Bool) (bs : Bytes) (chunks : List Bytes) :
    compareFrame metered bs chunks = true ↔ bs = frame chunks.flatten := by
  cases metered with
  | false => exact ordinary bs chunks
  | true =>
    simp only [compareFrame,if_true,finish_exact,true_and,List.flatten_cons,frame]

/-- For every split of the serializer's output, both paths agree on
the unique registered q77 byte representation. -/
theorem canonical (metered : Bool) (bs : Bytes) (chunks : List Bytes) (d : DeepProof)
    (writes : chunks.flatten = NoritoProof.payload.put d) :
    compareFrame metered bs chunks = true ↔ bs = encode d := by
  rw [compare_exact,writes,encode]

end Fastpq.Security.NoritoScope
