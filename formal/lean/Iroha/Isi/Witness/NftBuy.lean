import Iroha.Isi.Witness.Nft
import Iroha.Isi.Witness.NumericBase
import Iroha.Isi.Custody.NftMarketReachable

/-! Success witness of an NFT purchase. The offer of `Witness.Nft` is listed (the NFT sits in
custody); account 3 buys it for 5 units of asset 7 from its balance of 9, the payment moving through
the shared numeric transfer at block time 9. -/

namespace Iroha.Isi.Witness.Nft
open Iroha.Isi.Custody Iroha.Isi.Custody.Nft

def buyer : AccountId := ⟨3⟩

def buyerLedger : Ledger where
  spec d := if d = payment then some ⟨none⟩ else none
  bal k := if k = ⟨buyer, payment, .global⟩ then some 9 else none
  supply d := if d = payment then 9 else 0
  account a := a == seller || a == buyer || a == custodyAccount

def terms : Terms := ⟨offer, 1, seller, 3⟩

def buyWorld : World Market.Full :=
  ⟨buyerLedger, ⟨fun _ => [], fun _ => [], fun _ => none⟩, ⟨listedWorld.fam, numericAt 9⟩⟩

theorem buy_succeeds : (Market.exec ctx buyer terms).succeeds buyWorld = true := by decide +kernel
witness "iroha.instruction.v1::nft_market::BuyNftV1" := buy_succeeds

end Iroha.Isi.Witness.Nft
