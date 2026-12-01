import Iroha.Isi.Witness.PrivacyWalletPack
import Iroha.Isi.Witness.AssetNumBase
import Iroha.Isi.Privacy.WalletRegister

/-! Success witness of registering a KAGEMUSHA reserve bucket: the reserve account 2 (holding
`CanManageKagemushaWallet`) registers scheme 5 and asset 6, nothing else custodies the bucket. -/

namespace Iroha.Isi.Witness.WalletRegister
open Iroha.Isi.Privacy Iroha.Isi.Privacy.Wallet Iroha.Isi.Privacy.Wallet.Registry
open Iroha.Isi.Witness

def codec : Codec :=
  { Wallet.hashes with
    decodeScheme := fun _ => some Wallet.scheme, decodeAsset := fun _ => some Wallet.asset,
    encodeRegistration := fun _ => some 1, reserveKey := fun _ => some 31, accountKey := fun _ => some 32,
    definitionKey := fun _ => some 33, privacyKey := fun _ => some 34, encodeOwner := fun _ => true,
    encodeCount := fun _ => true }

def start : Registry.State :=
  ⟨{ Wallet.state with registrations := fun _ => none }, Asset.custody0, ⟨fun _ => none⟩, fun _ => none,
    fun _ => none, fun _ => none⟩

theorem register_succeeds :
    (Registry.exec codec ⟨2⟩ ⟨5, [1], [2], ⟨2⟩, .global⟩).succeeds ⟨Wallet.ledger, Wallet.managerAuthz, start⟩ = true := by
  decide +kernel
witness "iroha.kagemusha.wallet.ledger.v1" / "Register" := register_succeeds

end Iroha.Isi.Witness.WalletRegister
