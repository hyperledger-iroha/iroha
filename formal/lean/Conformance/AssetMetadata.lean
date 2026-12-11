import Conformance.Vector

/-!
# Asset metadata

Accounts: 0 owns the domain, 1 owns definitions 10 and 11 and holds 100 of 10 with the entry
`note = "1"`, 2 holds 7 of 10 and none of 11. The cases cover the authority rule (holder, definition
owner, each grant, domain owner, anyone else), a missing balance, an unknown definition, insertion,
replacement and removal, and removal of a key or row that is not there.
-/

namespace Iroha.Conformance.AssetMetadata
open Iroha Iroha.Conformance

def base : Setup where
  accounts := [0, 1, 2]
  definitions := [{ id := 10, owner := 1 }, { id := 11, owner := 1 }]
  balances := [⟨1, 10, 100 * whole⟩, ⟨2, 10, 7 * whole⟩]
  metadata := [⟨1, 10, "note", "\"1\""⟩]

def grant (name : String) (scope : List Nat) : Setup :=
  { base with grants := [⟨2, ⟨name, scope⟩⟩] }

def cases : List Case := [
  ⟨"metadata/set-holder", 1, base, .setMeta 1 10 "memo" "\"hello\""⟩,
  ⟨"metadata/set-replaces", 1, base, .setMeta 1 10 "note" "{\"n\":2}"⟩,
  ⟨"metadata/set-definition-owner", 1, base, .setMeta 2 10 "memo" "true"⟩,
  ⟨"metadata/set-not-permitted", 2, base, .setMeta 1 10 "memo" "1"⟩,
  ⟨"metadata/set-domain-owner", 0, base, .setMeta 1 10 "memo" "1"⟩,
  ⟨"metadata/set-exact-grant", 2, grant "CanModifyAssetMetadata" [1, 10], .setMeta 1 10 "memo" "1"⟩,
  ⟨"metadata/set-exact-grant-elsewhere", 2, grant "CanModifyAssetMetadata" [1, 11],
    .setMeta 1 10 "memo" "1"⟩,
  ⟨"metadata/set-definition-grant", 2, grant "CanModifyAssetMetadataWithDefinition" [10],
    .setMeta 1 10 "memo" "1"⟩,
  ⟨"metadata/set-no-balance", 2, base, .setMeta 2 11 "memo" "1"⟩,
  ⟨"metadata/set-unknown-definition", 2, base, .setMeta 1 99 "memo" "1"⟩,
  ⟨"metadata/remove-holder", 1, base, .removeMeta 1 10 "note"⟩,
  ⟨"metadata/remove-definition-owner", 1,
    { base with metadata := base.metadata ++ [⟨2, 10, "tag", "\"x\""⟩] }, .removeMeta 2 10 "tag"⟩,
  ⟨"metadata/remove-missing-key", 1, base, .removeMeta 1 10 "memo"⟩,
  ⟨"metadata/remove-no-row", 2, base, .removeMeta 2 10 "note"⟩,
  ⟨"metadata/remove-not-permitted", 2, base, .removeMeta 1 10 "note"⟩,
  ⟨"metadata/remove-no-balance", 2, base, .removeMeta 2 11 "note"⟩]

end Iroha.Conformance.AssetMetadata
