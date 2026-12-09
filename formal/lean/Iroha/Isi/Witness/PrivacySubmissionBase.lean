import Iroha.Isi.Witness.PrivacyBase
import Iroha.Isi.Privacy.Submission

/-! Shared base of the `submit_proof` witnesses: a direct signed submission by the governance account
(any account may submit; account 1 is the signer), the envelope that goes with it, and a
cryptography record that accepts every hash and frame. -/

namespace Iroha.Isi.Witness.Privacy
open Iroha.Isi.Privacy Iroha.Isi.Privacy.Submission

def artifacts : Artifacts := ⟨1, 2, 3, 4, 5⟩

/-- Signed intent 7, submission hash 8, source: transaction 1, entrypoint 2, call 3, instruction 0. -/
def submissionState : Submission.State :=
  ⟨ctx, 1, some 1, storage, fun _ => none, policy, budget,
    some ⟨7, 8, false, some ⟨gov, 1, 2, 3, 0, 0⟩⟩, 0, some 1, some 2, some 3, some 0, some 0⟩

def submissionCrypto {α : Type} : Submission.Crypto α :=
  ⟨fun _ => some 8, fun _ => some 100, fun _ _ => some 11, fun _ _ => some 50, fun _ => some artifacts⟩

def submissionContext : Context := ⟨1, 0, 7, artifacts⟩

/-- An envelope for protocol `p` with a nonzero proof of 64 bytes. -/
def envelope {α : Type} (p : Protocol) (x : α) : Envelope α :=
  ⟨p, suite p, suite p, artifacts, 11, submissionContext, x, p, List.replicate 64 1⟩

end Iroha.Isi.Witness.Privacy
