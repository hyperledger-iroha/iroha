import FastpqDeployNormalWire

/-! Successful Norito writes into the payload hash. On the pinned arm64
target, the counting adapter saturates its usize at 2^64−1. It adds
the length returned by the inner writer. The returned digest below is
the raw finalizer output, before Hash::prehashed sets the last bit. -/

-- Rust: crates/norito/src/lib.rs::impl<W: Write> Write for CountingWriter<'_, W>
-- Rust: crates/norito/src/lib.rs::fn encode_adaptive_into_with_flags<
-- Rust: crates/iroha_crypto/src/hash.rs::impl std::io::Write for HashWriter
-- Rust: crates/iroha_crypto/src/hash.rs::fn finalize_blake2b(
namespace Fastpq.Security.PayloadStream
open NoritoProof (Bytes)
open SourceAdmission (Hash)
open PaymentDigest (payment)
set_option maxRecDepth 18000
set_option maxHeartbeats 600000

abbrev Writer := Nat × HashWriter.State BlakeCore.Digest

/-- The successful return is the new adapter state and the count
reported back to the serializer, including for an empty write. -/
def write (w : Writer) (b : Bytes) : Writer × Nat :=
  let r := HashWriter.write payment w.2 b
  ((min (2^64-1) (w.1+r.2),r.1),r.2)

def stream (chunks : List Bytes) : Writer :=
  chunks.foldl (fun w b => (write w b).1) (0,HashWriter.initial payment)

def consume (chunks : List Bytes) : Nat × Hash :=
  let w := stream chunks
  (w.1,payment.output (HashWriter.finish payment w.2))

theorem written (w : Writer) (b : Bytes) :
    write w b = ((min (2^64-1) (w.1+b.length),HashWriter.update payment w.2 b),b.length) := by
  dsimp only [write]
  rw [(HashWriter.write_full payment w.2 b).1]
  rfl

private theorem accumulated (chunks : List Bytes) (n : Nat) (s : HashWriter.State BlakeCore.Digest)
    (fit : n < 2^64) :
    chunks.foldl (fun w b => (write w b).1) (n,s) =
      (min (2^64-1) (n+chunks.flatten.length),
       chunks.foldl (fun u b => (HashWriter.write payment u b).1) s) := by
  induction chunks generalizing n s with
  | nil =>
    simp only [List.foldl_nil,List.flatten_nil,List.length_nil,Nat.add_zero]
    rw [Nat.min_eq_right (by omega)]
  | cons b bs ih =>
    simp only [List.foldl_cons,written (n,s) b,List.flatten_cons,List.length_append]
    rw [ih _ _ (by omega)]
    exact Prod.ext (by dsimp only;omega) rfl

/-- The saturated counter and the streaming digest advance together. -/
theorem measured (chunks : List Bytes) :
    stream chunks = (min (2^64-1) chunks.flatten.length,HashWriter.feed payment chunks) := by
  simpa only [stream,HashWriter.feed,Nat.zero_add] using
    accumulated chunks 0 (HashWriter.initial payment) (by decide)

/-- Every write boundary retains the exact count, including the partial
or full block still pending. The final compression at that boundary
would use the same count as the adapter. -/
theorem prefixes (chunks : List Bytes) (fits : chunks.flatten.length < 2^64) (i : Nat) :
    let part := chunks.take i
    let w := stream part
    w.1 = part.flatten.length ∧ w.1 < 2^64 ∧ w.2 = HashWriter.feed payment part ∧
      (w.2.count+w.2.pending.length).toUInt64.toNat = w.1 ∧
      (HashWriter.pad w.2.pending).length = 128 := by
  have bound : (chunks.take i).flatten.length < 2^64 := by
    have total := congrArg (fun xs : List Bytes => xs.flatten.length) (List.take_append_drop i chunks)
    simp only [List.flatten_append,List.length_append] at total
    omega
  dsimp only
  rw [measured,Nat.min_eq_right (by omega)]
  obtain ⟨exactCount,full,_⟩ := HashWriter.final_count payment (chunks.take i) bound
  exact ⟨rfl,bound,rfl,exactCount,full⟩

theorem consumed (chunks : List Bytes) (fits : chunks.flatten.length < 2^64) :
    consume chunks =
      (chunks.flatten.length,HashWriter.oneShot PaymentDigest.payment chunks.flatten) := by
  have h := prefixes chunks fits chunks.length
  simp only [List.take_length] at h
  unfold consume
  dsimp only
  rw [h.1,h.2.2.1]
  exact congrArg (fun digest => (chunks.flatten.length,digest)) (HashWriter.streaming payment chunks)

#print axioms written
#print axioms measured
#print axioms prefixes
#print axioms consumed
end Fastpq.Security.PayloadStream
