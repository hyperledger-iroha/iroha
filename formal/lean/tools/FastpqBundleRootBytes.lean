import FastpqIteratorLoop

/-! A verified child returns the first digest of the submitted DeepProof.
The commitment is an opaque 32-byte string. Its little-endian natural
number in the model preserves all bits, including trailing zero bytes. -/

-- Rust: crates/fastpq_prover/src/backend/deep_proof.rs::struct DeepProof {
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_bound(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::const fn row_root(
-- Rust: crates/iroha_data_model/src/fastpq/commitment.rs::struct FastpqCommitmentV1(
namespace Fastpq.Security.BundleRootBytes
open FieldRealization FixedAirInputs
open NoritoProof (Bytes payload digest frame encode body_of_frame)
open DecoderRefinement (writeLE)
set_option maxRecDepth 8192
set_option maxHeartbeats 1400000

/-- The 40-byte header ends just before the one-byte compact field
length. The next 32 bytes in the frame are the unchanged row commitment. -/
theorem encoded (d : ProofArrays.DeepProof) :
    writeLE 32 d.rowRoot = ((encode d).drop 41).take 32 := by
  have first (a b : Bytes) :
      writeLE 32 d.rowRoot = (((digest.field.put d.rowRoot ++ a) ++ b).drop 1).take 32 := by
    have width : (writeLE 32 d.rowRoot).length = 32 := by rfl
    have field : digest.field.put d.rowRoot = [32] ++ writeLE 32 d.rowRoot := by rfl
    rw [field,List.append_assoc,List.append_assoc]
    exact List.take_left.symm.trans
      (congrArg (fun n => (writeLE 32 d.rowRoot ++ (a ++ b)).take n) width)
  rw [encode, show 41 = 40+1 from rfl, ← List.drop_drop,body_of_frame]
  simp only [payload,NoritoProof.Codec.convert,NoritoProof.Codec.pair]
  exact first _ _

/-- The root appended by the caller comes from this segment's own bytes,
irrespective of the statement template or oracle table. -/
theorem accepted {v : Verifier.Profile Base Extension} {ctx : Nat → IteratorLoop.Context}
    {l : Codegen.Segment} {i : Nat} {bs : Bytes} {receipt : Nat × VerifierSchedule.Receipt}
    (ok : IteratorLoop.decision v ctx l i bs = some receipt) :
    (IteratorLoop.report v ctx l i bs receipt).1 = receipt.1 ∧
    receipt.1 < 2^256 ∧ writeLE 32 receipt.1 = (bs.drop 41).take 32 := by
  obtain ⟨root,q⟩ := receipt
  unfold IteratorLoop.decision at ok
  rw [Implementation.decision_eq,NoritoScope.decision,CompiledVerifier.decision] at ok
  refine ⟨rfl,(ReturnWidth.wire v _ _ _ ok).1,?_⟩
  obtain ⟨d,⟨_,bytes,_,_⟩,same,_⟩ := (ByteVerifier.characterization _ _ _ _ _ _).mp ok
  change bs = encode d at bytes
  change writeLE 32 root = _
  rw [bytes,← same,encoded]

end Fastpq.Security.BundleRootBytes
