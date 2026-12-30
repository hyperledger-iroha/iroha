import Iroha.Isi.Witness.RegistryBase
import Iroha.Isi.Registry.MetadataNftRemoval
import Iroha.Isi.Registry.MetadataAccountSet

/-! Success witnesses of NFT registration, NFT metadata edits, NFT removal and account metadata
setting/removal. Alice owns domain 3 and acts as owner; the NFT (3, 9) carries the field `note`. -/

namespace Iroha.Isi.Witness.Registry
open Iroha Iroha.Isi.Registry.Metadata

def nftId : Nft.Id := ⟨3, 9⟩
def newNft : Nft.Id := ⟨3, 10⟩

def nftState : Nft.State :=
  ⟨⟨5, 3, none⟩, fun d => if d = 3 then some alice else none,
   fun i => if i = nftId then some ⟨alice, fun k => if k = "note" then some "\"old\"" else none⟩
            else none,
   fun _ => false, fun _ => false, fun _ => none, fun _ => false, fun _ _ => none, fun _ => false,
   fun _ => none, fun _ => none⟩

def nftWorld : World Nft.State := ⟨aliceLedger, emptyAuthz, nftState⟩

theorem register_nft_succeeds :
    (Nft.register alice newNft ⟨[("rarity", "\"gold\"")], by decide⟩).succeeds nftWorld = true := by
  decide +kernel

theorem set_nft_succeeds : (Nft.Set.exec alice nftId "memo" "\"new\"").succeeds nftWorld = true := by
  decide +kernel

theorem remove_nft_key_succeeds : (Nft.Remove.exec alice nftId "note").succeeds nftWorld = true := by
  decide +kernel

theorem unregister_nft_succeeds : (Nft.unregister alice nftId).succeeds nftWorld = true := by
  decide +kernel

witness "iroha.register" / "Nft" := register_nft_succeeds
witness "iroha.set_key_value" / "Nft" := set_nft_succeeds
witness "iroha.remove_key_value" / "Nft" := remove_nft_key_succeeds
witness "iroha.unregister" / "Nft" := unregister_nft_succeeds

/-! ### Account metadata -/

def acctState : Account.State :=
  ⟨⟨5, 3, none⟩, fun d k => if d = alice ∧ k = "note" then some "\"old\"" else none⟩

def acctWorld : World Account.State := ⟨aliceLedger, emptyAuthz, acctState⟩

theorem remove_account_key_succeeds : (Account.remove alice alice "note").succeeds acctWorld = true := by
  decide +kernel

witness "iroha.remove_key_value" / "Account" := remove_account_key_succeeds

end Iroha.Isi.Witness.Registry
