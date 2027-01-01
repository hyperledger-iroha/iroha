import FastpqSignatureCursor

/-! Byte positions in the versioned, single Ed25519 envelope. Each of the
64 signature bytes has its own one-byte length. The variable payload
starts immediately after its compact length. The key occupies the final
32 bytes. All offsets are zero-based and refer to the original input. -/
namespace Fastpq.Security.DeployWire
open NoritoProof (Bytes digits lengthReader)
open SignedWire (Envelope)
set_option maxHeartbeats 500000
set_option maxRecDepth 8192

/-- The signature ends at byte 140. The payload length starts at 141. -/
def offset (n : Nat) := 141 + (digits 10 n).length

def slice (raw : Bytes) (n : Nat) := (raw.drop (offset n)).take n

private theorem digits_bound (k n : Nat) : (digits k n).length ≤ k := by
  induction k generalizing n with
  | zero => exact Nat.le_refl 0
  | succ k ih =>
    rw [digits]
    split
    · exact Nat.succ_le_succ (Nat.zero_le k)
    · exact Nat.succ_le_succ (ih _)

theorem offset_bounds (n : Nat) : 142 ≤ offset n ∧ offset n ≤ 151 := by
  have pos : 0 < (digits 10 n).length := by
    rw [digits]
    split <;> exact Nat.zero_lt_succ _
  have lim := digits_bound 10 n
  unfold offset
  omega

/-- The pair at each index remains in place for every possible suffix. -/
private theorem atPair (sig rest : Bytes) (i : Nat) (hi : i < sig.length) :
    (SignedWire.pairs sig ++ rest)[2*i]? = some 1 ∧
    (SignedWire.pairs sig ++ rest)[1 + 2*i]? = sig[i]? := by
  induction sig generalizing i with
  | nil => cases hi
  | cons b xs ih =>
    cases i with
    | zero => exact ⟨rfl,rfl⟩
    | succ i =>
      rw [Nat.mul_succ,← Nat.add_assoc]
      exact ih i (Nat.lt_of_succ_lt_succ hi)

structure Layout (raw : Bytes) (e : Envelope) : Prop where
  valid : SignedWire.Valid e
  range : 142 ≤ offset e.payload.length ∧ offset e.payload.length ≤ 151
  extent : raw.length = offset e.payload.length + e.payload.length + 21 + 32
  header : raw.take 13 = SignedWire.header
  marker : ∀ i, i < 64 → raw[13 + 2*i]? = some 1
  signature : ∀ i, i < 64 → raw[14 + 2*i]? = e.signature[i]?
  compact : (raw.drop 141).take (digits 10 e.payload.length).length = digits 10 e.payload.length
  length : lengthReader 10 (raw.drop 141) =
    some (e.payload.length, raw.drop (offset e.payload.length))
  payload : slice raw e.payload.length = e.payload
  body : ∀ i, i < e.payload.length → raw[offset e.payload.length + i]? = e.payload[i]?
  footer : (raw.drop (offset e.payload.length + e.payload.length)).take 21 = SignedWire.footer
  suffix : raw.drop (raw.length - 32) = e.key
  key : ∀ i, i < 32 → raw[raw.length - 32 + i]? = e.key[i]?

theorem layout {raw : Bytes} {e : Envelope} (wire : SignedWire.decode raw = some e) :
    Layout raw e := by
  obtain ⟨valid,eq⟩ := SignedWire.decode_iff.mp wire
  let after := e.payload ++ (SignedWire.footer ++ e.key)
  let tail := digits 10 e.payload.length ++ after
  have extent : raw.length = offset e.payload.length + e.payload.length + 21 + 32 := by
    rw [eq]
    simp only [SignedWire.encode,List.length_append,SignatureCursor.pairs_length,
      valid.1,valid.2.2,show SignedWire.header.length = 13 by rfl,
      show SignedWire.footer.length = 21 by rfl,offset]
    omega
  have first : raw.drop 13 = SignedWire.pairs e.signature ++ tail := by
    rw [eq]
    exact List.drop_left (l₁ := SignedWire.header)
  have second : raw.drop 141 = tail := by
    have width : (SignedWire.pairs e.signature).length = 128 := by
      rw [SignatureCursor.pairs_length,valid.1]
    rw [show 141 = 13 + 128 by rfl,← List.drop_drop,first,← width,List.drop_left]
  have third : raw.drop (offset e.payload.length) = after := by
    rw [offset,← List.drop_drop,second]
    exact List.drop_left (l₁ := digits 10 e.payload.length)
  have last : raw.drop (offset e.payload.length + e.payload.length) =
      SignedWire.footer ++ e.key := by
    rw [← List.drop_drop,third]
    exact List.drop_left (l₁ := e.payload)
  have suffix : raw.drop (raw.length - 32) = e.key := by
    rw [extent,Nat.add_sub_cancel,← List.drop_drop,last]
    exact List.drop_left (l₁ := SignedWire.footer)
  refine ⟨valid,offset_bounds _,extent,?_,?_,?_,?_,?_,?_,?_,?_,suffix,?_⟩
  · rw [eq]
    exact List.take_left (l₁ := SignedWire.header)
  · intro i hi
    rw [← List.getElem?_drop,first]
    exact (atPair e.signature tail i (by rw [valid.1]; exact hi)).1
  · intro i hi
    rw [show 14 + 2*i = 13 + (1 + 2*i) by omega,← List.getElem?_drop,first]
    exact (atPair e.signature tail i (by rw [valid.1]; exact hi)).2
  · rw [second]
    exact List.take_left (l₁ := digits 10 e.payload.length)
  · rw [second,third]
    exact NoritoProof.length_roundtrip 10 _ (by decide) (by have := valid.2.1; omega) _
  · rw [slice,third]
    exact List.take_left (l₁ := e.payload)
  · intro i hi
    rw [← List.getElem?_drop,third]
    exact List.getElem?_append_left hi
  · rw [last]
    exact List.take_left (l₁ := SignedWire.footer)
  · intro i _
    rw [← List.getElem?_drop,suffix]

#print axioms offset_bounds
#print axioms layout
end Fastpq.Security.DeployWire
