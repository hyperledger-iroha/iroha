import Conformance.Vector

/-!
# NFT transfer

Accounts: 0 owns domain 0, 1 owns NFT 9 and holds 100 of definition 10, 2 owns NFT 8, 3 is not
registered. The cases cover the authority rule (holder, domain owner, the exact `CanTransferNft`
grant, anyone else), a source that does not hold the NFT, an unknown NFT, unregistered source and
destination accounts, the order of the source and authority checks, and self-transfer. The funded
balance tests that an NFT transfer moves no value.
-/

namespace Iroha.Conformance.Nft
open Iroha Iroha.Conformance

def base : Setup where
  accounts := [0, 1, 2]
  definitions := [{ id := 10, owner := 1 }]
  balances := [⟨1, 10, 100 * whole⟩]
  nfts := [⟨9, 1⟩, ⟨8, 2⟩]

def cases : List Case := [
  ⟨"nft/holder", 1, base, .transferNft 9 1 2⟩,
  ⟨"nft/domain-owner", 0, base, .transferNft 9 1 2⟩,
  ⟨"nft/not-holder", 2, base, .transferNft 9 1 2⟩,
  ⟨"nft/unregistered-authority", 3, base, .transferNft 9 1 2⟩,
  ⟨"nft/grant", 2, { base with grants := [⟨2, ⟨"CanTransferNft", [0, 9]⟩⟩] }, .transferNft 9 1 2⟩,
  ⟨"nft/grant-for-other-nft", 2, { base with grants := [⟨2, ⟨"CanTransferNft", [0, 8]⟩⟩] },
    .transferNft 9 1 2⟩,
  ⟨"nft/source-is-not-holder", 2, base, .transferNft 9 2 1⟩,
  ⟨"nft/unknown", 1, base, .transferNft 77 1 2⟩,
  ⟨"nft/unregistered-destination", 1, base, .transferNft 9 1 3⟩,
  ⟨"nft/unregistered-source", 0, base, .transferNft 9 3 2⟩,
  ⟨"nft/unregistered-source-not-holder", 2, base, .transferNft 9 3 1⟩,
  ⟨"nft/self", 1, base, .transferNft 9 1 1⟩]

end Iroha.Conformance.Nft
