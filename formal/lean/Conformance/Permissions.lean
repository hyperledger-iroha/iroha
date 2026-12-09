import Conformance.Vector

/-!
# Direct permission grants and revocations

Accounts: 0 owns domain 0, 1 owns definition 10 and holds `CanSetParameters` and `CanManageRoles`,
2 holds nothing unless a case says so, 3 is not registered. The cases cover the delegation rules of
the initial executor for definition-scoped, domain-scoped, holder-only and genesis-only tokens:
the owner, a holder re-delegating, anyone else, an unknown scope, an unregistered destination, a
token already held, and revocation of a held and a missing token.
-/

namespace Iroha.Conformance.Permissions
open Iroha Iroha.Conformance

def mintWith (d : Nat) : Perm := ⟨"CanMintAssetWithDefinition", [d]⟩
def setParameters : Perm := ⟨"CanSetParameters", []⟩
def manageRoles : Perm := ⟨"CanManageRoles", []⟩
def registerNft : Perm := ⟨"CanRegisterNft", [0]⟩

def base : Setup where
  accounts := [0, 1, 2]
  definitions := [{ id := 10, owner := 1 }]
  balances := [⟨1, 10, 100 * whole⟩]
  grants := [⟨1, setParameters⟩, ⟨1, manageRoles⟩]

/-- Account 2 also holds `CanMintAssetWithDefinition` for definition 10. -/
def held : Setup := { base with grants := base.grants ++ [⟨2, mintWith 10⟩] }

def cases : List Case := [
  ⟨"permission/grant-definition-owner", 1, base, .grantPermission 2 (mintWith 10)⟩,
  ⟨"permission/grant-not-owner", 2, base, .grantPermission 0 (mintWith 10)⟩,
  ⟨"permission/grant-domain-owner-for-definition", 0, base, .grantPermission 2 (mintWith 10)⟩,
  ⟨"permission/grant-holder-redelegates", 2, held, .grantPermission 0 (mintWith 10)⟩,
  ⟨"permission/grant-already-held", 1, held, .grantPermission 2 (mintWith 10)⟩,
  ⟨"permission/grant-unregistered-destination", 1, base, .grantPermission 3 (mintWith 10)⟩,
  ⟨"permission/grant-unknown-definition", 1, base, .grantPermission 2 (mintWith 99)⟩,
  ⟨"permission/grant-holder-only", 1, base, .grantPermission 2 setParameters⟩,
  ⟨"permission/grant-holder-only-not-holder", 2, base, .grantPermission 0 setParameters⟩,
  ⟨"permission/grant-genesis-only", 1, base, .grantPermission 2 manageRoles⟩,
  ⟨"permission/grant-domain-owner", 0, base, .grantPermission 2 registerNft⟩,
  ⟨"permission/grant-domain-token-not-owner", 1, base, .grantPermission 2 registerNft⟩,
  ⟨"permission/revoke-definition-owner", 1, held, .revokePermission 2 (mintWith 10)⟩,
  ⟨"permission/revoke-not-held", 1, base, .revokePermission 2 (mintWith 10)⟩,
  ⟨"permission/revoke-not-permitted", 0, held, .revokePermission 2 (mintWith 10)⟩,
  ⟨"permission/revoke-own-holder-only", 1, base, .revokePermission 1 setParameters⟩]

end Iroha.Conformance.Permissions
