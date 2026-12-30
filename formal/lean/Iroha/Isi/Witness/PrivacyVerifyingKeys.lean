import Iroha.Core.Witness
import Iroha.Isi.Privacy.WorldKeys

/-! Success witnesses of verifying key registration and update. Alice, the key manager, registers the
compiled key of the native confidential transfer relation (version 1, with inline bytes, a content
URI and an activation window) and then replaces it by version 2 of the same relation. Hashes and
the compiled key material, which the model leaves open, are concrete functions. -/

namespace Iroha.Isi.Witness.Privacy.Keys
open Iroha Iroha.Isi.Privacy Iroha.Isi.Privacy.WorldKeys

def alice : AccountId := ⟨1⟩
def emptyLedger : Ledger := ⟨fun _ => none, fun _ => none, fun _ => 0, fun _ => false⟩
def managerAuthz : Authz := ⟨fun a => if a = alice then [manage] else [], fun _ => [], fun _ => none⟩

def transferCircuit : String := "pipa-r/pasta/confidential-transfer-v1"

/-- Base-256 reading with a leading one, injective on short byte strings. -/
def digestOf (bytes : List UInt8) : Digest :=
  ⟨bytes.foldl (fun n b => 256 * n + b.toNat) 1 % 2 ^ 256, Nat.mod_lt _ (by decide)⟩

def schemaBytes (circuit : String) : List UInt8 := if circuit = transferCircuit then [1, 2, 3] else []

/-- The compiled transfer key is `[7, 1]` or its successor `[7, 2]`. -/
def verifier : Verifier :=
  { hashKey := fun k => digestOf k.bytes
    schemaHash := fun c => digestOf (schemaBytes c)
    canonicalKey := fun id c k => id.backend == "pipa-r/pasta" && c == transferCircuit &&
      (k.bytes == [7, 1] || k.bytes == [7, 2])
    decodeStark := fun _ => none }

def transferKey : KeyId := ⟨"pipa-r/pasta", "transfer-v1"⟩

def transferRecord (version : UInt32) (bytes : List UInt8) : Record :=
  { version, circuit := transferCircuit, ownerManifest := some "core", namespaceName := "zk",
    engine := .native, curve := "vesta", schema := digestOf (schemaBytes transferCircuit),
    commitment := digestOf bytes, length := UInt32.ofNat bytes.length, maxProofBytes := 4096,
    gas := some "pipa-r.transfer", metadataUri := some "ipfs://QmSchema1/transfer.json", keyUri := none,
    activation := some 5, withdrawal := some 500, key := some ⟨"pipa-r/pasta", bytes⟩, status := .active }

def record1 : Record := transferRecord 1 [7, 1]
def record2 : Record := transferRecord 2 [7, 2]

def emptyRegistry : Registry := ⟨fun _ => none, fun _ => none⟩

def emptyWorld : World Registry := ⟨emptyLedger, managerAuthz, emptyRegistry⟩

/-- The registry after the registration of version 1. -/
def keyWorld : World Registry := {emptyWorld with fam := inserted transferKey record1 emptyRegistry}

theorem register_key_succeeds : (register verifier alice transferKey record1).succeeds emptyWorld = true := by
  decide +kernel

theorem register_key_effect :
    (register verifier alice transferKey record1).run emptyWorld = .ok ((), keyWorld) :=
  (register_ok ..).mpr ⟨by unfold WorldChecks.Pass; decide +kernel, rfl⟩

/-- Version 2 replaces version 1, whose circuit index entry is cleared. -/
theorem update_key_succeeds : (update verifier alice transferKey record2).succeeds keyWorld = true := by
  decide +kernel

witness "iroha.instruction.v1::verifying_keys::RegisterVerifyingKey" := register_key_succeeds
witness "iroha.instruction.v1::verifying_keys::UpdateVerifyingKey" := update_key_succeeds

end Iroha.Isi.Witness.Privacy.Keys
