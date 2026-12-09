import Iroha.Isi.Witness.PrivacyVerifyingKeys
import Iroha.Isi.Privacy.WorldProofVerify

/-! Success witness of the generic `VerifyProof`: at height 10 a proof envelope for the active,
registered transfer key is decoded, matched with the key's circuit, schema and commitment, verified
and recorded as `Verified`. -/

namespace Iroha.Isi.Witness.Privacy.Keys
open Iroha Iroha.Isi.Privacy Iroha.Isi.Privacy.WorldKeys Iroha.Isi.Privacy.WorldProofs

def proofEnvelope : Envelope :=
  ⟨.native, transferCircuit, digestOf [7, 1], schemaBytes transferCircuit, [42, 43], []⟩

/-- The canonical encoding of `proofEnvelope`; every other byte string is an invalid encoding. -/
def proofBytes : List UInt8 := [1, 42, 43]

def proofVerification : Verification :=
  { toVerifier := verifier
    decode := fun bytes => some (if bytes = proofBytes then some proofEnvelope else none)
    decodeStarkProof := fun _ => none
    schemaBytes := schemaBytes
    hashBytes := digestOf
    hashProof := fun _ bytes => digestOf bytes
    verifies := fun backend bytes key =>
      some (backend == "pipa-r/pasta" && bytes == proofBytes && key.bytes == [7, 1]) }

def attachment : Attachment :=
  ⟨"pipa-r/pasta", "pipa-r/pasta", proofBytes, transferKey, some (digestOf [7, 1]), none⟩

/-- Limits: 64 bytes per proof, two calls per transaction, four per block. -/
def proofQuota : Quota := ⟨0, 0, 0, 0, 1, 10, 64, 2, 8, 4, 1000⟩

def proofState : WorldProofs.State :=
  { height := 10, registry := keyWorld.fam, quota := proofQuota, limits := fun _ => ⟨true, 1024, 1024⟩,
    cap := 10, grace := 100, batch := 4, proofs := {}, byStatus := fun _ => false, tags := fun _ => none,
    byTag := fun _ => false }

def proofWorld : World WorldProofs.State := ⟨emptyLedger, managerAuthz, proofState⟩

theorem verify_proof_succeeds :
    (verify proofVerification alice attachment).succeeds proofWorld = true := by decide +kernel

/-- The proof is stored as verified at height 10 and one call with three bytes is charged. -/
def verified (w : World WorldProofs.State) : Bool :=
  (match w.fam.proofs.get? (pid proofVerification attachment) with
    | some r => r.status == .verified && r.height == some 10 && r.key == some transferKey &&
        r.commitment == some (digestOf [7, 1])
    | none => false) && w.fam.quota.calls == 1 && w.fam.quota.bytes == 3

theorem verify_proof_effect :
    (match (verify proofVerification alice attachment).run proofWorld with
      | .ok ((), w) => verified w | .error _ => false) = true := by decide +kernel

witness "iroha.instruction.v1::zk::VerifyProof" := verify_proof_succeeds

end Iroha.Isi.Witness.Privacy.Keys
