import Iroha.Core.Witness
import Iroha.Isi.Custody.NftMarket

/-! Success witnesses of NFT offer listing and cancellation.

Account 1 owns NFT `(1,1)` and lists it for 5 units of asset 7 until height 100 (the block height is
10). The deterministic custody account is 50, hashes are identities and the offer commitment is the
constant 77. Cancellation runs on the world the listing produced, as the seller. -/

namespace Iroha.Isi.Witness.Nft
open Iroha.Isi.Custody.Nft

def seller : AccountId := ⟨1⟩
def custodyAccount : AccountId := ⟨50⟩
def nft : Id := ⟨1, 1⟩
def payment : AssetDefId := ⟨7⟩

def ctx : Context := ⟨10, 1, fun _ _ _ => custodyAccount, fun h => h, fun _ => 77⟩
def offer : Offer := ⟨4, nft, payment, 5, 100, none⟩

def state : State where
  items := fun n => if n = nft then some ⟨seller, 3⟩ else none
  byOwner := fun a n => a == seller && n == nft
  reservations := fun _ => none
  byNft := fun _ => none
  ownerRefs := fun _ => none
  domainRefs := fun _ => none
  offers := fun _ => none

def ledger : Ledger :=
  ⟨fun d => if d = payment then some ⟨none⟩ else none, fun _ => none, fun _ => 0,
    fun a => a == seller⟩

def world : World State := ⟨ledger, ⟨fun _ => [], fun _ => [], fun _ => none⟩, state⟩

theorem list_succeeds : (listOffer ctx seller offer).succeeds world = true := by decide +kernel
witness "iroha.instruction.v1::nft_market::OfferNftV1" := list_succeeds

/-- The world after the listing: the NFT sits in custody and the offer is open. -/
def listedWorld : World State := afterList ctx seller offer world ⟨seller, 3⟩

theorem cancel_succeeds : (cancel ctx seller 4 77).succeeds listedWorld = true := by decide +kernel
witness "iroha.instruction.v1::nft_market::CancelNftOfferV1" := cancel_succeeds

end Iroha.Isi.Witness.Nft
