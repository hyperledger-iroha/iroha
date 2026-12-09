import Conformance.Vector

/-!
# NFT metadata

Accounts: 0 owns domain 0, 1 holds NFT 9 (field `note = "old"`), 2 holds nothing, 3 is not
registered. The cases cover the authority rule of the initial executor (the domain owner, the exact
`CanModifyNftMetadata` grant, the NFT's own holder, anyone else, an unregistered authority), an
unknown NFT, insertion, replacement, and removal of a present and a missing key.
-/

namespace Iroha.Conformance.NftMetadata
open Iroha Iroha.Conformance

def base : Setup where
  accounts := [0, 1, 2]
  definitions := []
  nfts := [⟨9, 1⟩]
  nftContent := [(9, "note", "\"old\"")]

def cases : List Case := [
  ⟨"nft-metadata/set-domain-owner", 0, base, .setNftMeta 9 "memo" "\"new\""⟩,
  ⟨"nft-metadata/set-replaces", 0, base, .setNftMeta 9 "note" "1"⟩,
  ⟨"nft-metadata/set-holder", 1, base, .setNftMeta 9 "memo" "1"⟩,
  ⟨"nft-metadata/set-grant", 2, { base with grants := [⟨2, ⟨"CanModifyNftMetadata", [0, 9]⟩⟩] },
    .setNftMeta 9 "memo" "1"⟩,
  ⟨"nft-metadata/set-not-permitted", 2, base, .setNftMeta 9 "memo" "1"⟩,
  ⟨"nft-metadata/set-unregistered-authority", 3, base, .setNftMeta 9 "memo" "1"⟩,
  ⟨"nft-metadata/set-unknown-nft", 0, base, .setNftMeta 77 "memo" "1"⟩,
  ⟨"nft-metadata/remove-domain-owner", 0, base, .removeNftMeta 9 "note"⟩,
  ⟨"nft-metadata/remove-missing-key", 0, base, .removeNftMeta 9 "memo"⟩,
  ⟨"nft-metadata/remove-not-permitted", 2, base, .removeNftMeta 9 "note"⟩]

end Iroha.Conformance.NftMetadata
