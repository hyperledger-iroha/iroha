import Iroha.Isi.Witness.PrivacyWalletBase
import Iroha.Isi.Privacy.WalletPackInstall
import Iroha.Isi.Privacy.WalletRegister

/-! Shared pack material and the success witness of installing a verifier pack. One step artifact is
shared by the eleven selectors and one lineage artifact closes the pack; descriptors are the smallest
that the suitability and size rules accept, and every frame decoder returns the same fixed object. -/

namespace Iroha.Isi.Witness.Wallet
open Iroha.Isi.Privacy.Wallet Iroha.Isi.Privacy.Wallet.Packs

def stepDescriptor : Descriptor :=
  ⟨1, false, 12, true, true, true, [1], some [true], [], ⟨1, 1, 1, 1, 1, 1, 1, 1⟩⟩
def lineageDescriptor : Descriptor :=
  ⟨1, true, 16, true, true, true, [1, 2, 16], some [true, false, true], [], ⟨1, 1, 1, 1, 1, 1, 1, 1⟩⟩

def stepEntry : Entry := ⟨66, stepDescriptor.proofBytes false⟩
def lineageEntry : Entry := ⟨77, lineageDescriptor.proofBytes true⟩

def stepOriginal : Original := ⟨[1], [2]⟩
def lineageOriginal : Original := ⟨[3], [4]⟩

def pack : Pack :=
  ⟨1, [1], [2], [3], [4], catalog.map (fun s => (s, stepOriginal)), lineageOriginal, 5⟩

def signer : Certificate := ⟨1, 5, 3, 7, 21, 3⟩
def manifest : Manifest := ⟨1, 3, 8, ⟨21, 22, 23, 24, 88⟩, 9, 21, 3⟩
def allowlist : Allowlist := ⟨1, catalog.map (fun s => (s, stepEntry)), lineageEntry⟩

def original : Bytes := [9]
def installation : Installation := ⟨1, 5, 6, 51, original⟩

def codec : Codec :=
  { toHashes := hashes
    packFrame := fun _ => some pack, schemeFrame := fun _ => some scheme,
    signerFrame := fun _ => some signer, manifestFrame := fun _ => some manifest,
    allowlistFrame := fun _ => some allowlist, rowFrame := fun _ => some installation,
    encodeRow := fun _ => some original, manifestId := fun _ => 51, relationId := fun _ => 8,
    signManifest := fun _ _ => true, keysId := fun _ => 24,
    descriptor := fun b => if b = [3] then some lineageDescriptor else some stepDescriptor,
    nativeKey := fun _ k => some (if k = [4] then 77 else 66), descriptorId := fun _ => 1, sha := fun _ => 1,
    eqProtocolId := some 21, epProtocolId := some 22, inventoryId := fun _ _ _ _ _ _ _ _ => some 88,
    params := fun _ _ => true }


/-- The manager (the reserve account 2) holds `CanManageKagemushaWallet` for the definition. -/
def managerAuthz : Authz :=
  ⟨fun a => if a = ⟨2⟩ then [Registry.management registration] else [], fun _ => [], fun _ => none⟩

def packWorld : World Packs.State :=
  ⟨ledger, managerAuthz, ⟨state, false, fun _ => false, fun _ => none⟩⟩

theorem pack_succeeds : (Packs.install codec ⟨2⟩ 5 6 51 original).succeeds packWorld = true := by
  decide +kernel
witness "iroha.kagemusha.wallet.ledger.v1" / "InstallVerifierPack" := pack_succeeds

end Iroha.Isi.Witness.Wallet
