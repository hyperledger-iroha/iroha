import Fastpq.Security.CodegenMachine

/-! Validate both native wrappers for every tag of the body's Result.
Exposing individual words makes the four-word root, the nine work
counters and the caller-supplied policy distinguishable. -/

-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_committed(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::struct VerificationWork {
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::impl VerifiedDeepProof {
-- Rust: crates/fastpq_prover/src/backend/compact_public_api.rs::fn verify_frame_committed(
-- Rust: crates/fastpq_prover/src/backend/air/q77.rs::pub const fn for_segment(segment: VerifyLimits,

namespace Fastpq.Security.Codegen
open Native Native.Abi Native.Abi.Word

def inputs : List Word :=
  [arg 1,arg 2,arg 3,num 65536,num 22413312,num 923,field 4 8,num 8888692,num 29751,
   field 4 16,field 4 24,field 4 32,field 4 40,field 4 48,field 4 56,field 4 64,arg 0]

def notified : Bool → List Word
  | true => [arg 1,num 1]
  | false => arg 1 :: num 0 :: (List.range 9).map (fun i => produced .body (5+i))

set_option maxRecDepth 24576
set_option maxHeartbeats 12000000

theorem image_eq (r : Abi.Relation) : image r = image .transfer := by
  funext o
  cases r <;> cases o <;> rfl

theorem lowered (r : Abi.Relation) (err : Bool) :
    trace (image r) err =
      some ⟨[(.body,inputs),(.observe,notified err)],bodyWords err⟩ := by
  rw [image_eq r]
  cases err <;> rfl

end Fastpq.Security.Codegen
