import Conformance.Permissions

/-! Direct grants and revocations of an instance permission. The contract at address 1 has
subject 201, account owner 1, an instance declaration (1), and an imported chain declaration (2).
Address 2 and declaration 3 do not exist. Each success also observes the other direct grants,
role contents and memberships, and an unrelated balance. -/

namespace Iroha.Conformance.ContractPermissions
open Iroha Iroha.Conformance
open Iroha.Conformance.Permissions (manageRoles setParameters)

def token (address declaration : Nat) : Perm := ⟨"CanUseContractPermission", [address, declaration]⟩

def writeToken : Perm := token 1 1

def base : Setup := { Permissions.base with
  accounts := [0,1,2,201], contract := some .active, roles := [⟨7, [setParameters], [0]⟩] }

def withGrant (s : Setup) (a : Nat) (p : Perm) : Setup :=
  { s with grants := s.grants ++ [⟨a,p⟩] }

def held : Setup := withGrant base 2 writeToken

def inherited : Setup := { base with roles := base.roles ++ [⟨8, [writeToken], [2]⟩] }

def cases : List Case := [
  ⟨"contract-permission/owner-grants-instance", 1, base, .grantPermission 2 writeToken⟩,
  ⟨"contract-permission/holder-redelegates", 2, held, .grantPermission 0 writeToken⟩,
  ⟨"contract-permission/role-holder-redelegates", 2, inherited, .grantPermission 0 writeToken⟩,
  ⟨"contract-permission/domain-owner-without-token", 0, base, .grantPermission 2 writeToken⟩,
  ⟨"contract-permission/subject-without-token", 201, base, .grantPermission 2 writeToken⟩,
  ⟨"contract-permission/code-manager-without-token", 2,
    withGrant base 2 ⟨"CanManageSmartContractCode", []⟩, .grantPermission 0 writeToken⟩,
  ⟨"contract-permission/other-address-token", 2, withGrant base 2 (token 2 1),
    .grantPermission 0 writeToken⟩,
  ⟨"contract-permission/other-declaration-token", 2, withGrant base 2 (token 1 3),
    .grantPermission 0 writeToken⟩,
  ⟨"contract-permission/unregistered-authority", 3, base, .grantPermission 2 writeToken⟩,
  ⟨"contract-permission/unregistered-destination", 1, base, .grantPermission 3 writeToken⟩,
  ⟨"contract-permission/duplicate-direct-grant", 1, held, .grantPermission 2 writeToken⟩,
  ⟨"contract-permission/add-direct-beside-role-grant", 1, inherited, .grantPermission 2 writeToken⟩,
  ⟨"contract-permission/unknown-address", 1, base, .grantPermission 2 (token 2 1)⟩,
  ⟨"contract-permission/unknown-declaration", 1, base, .grantPermission 2 (token 1 3)⟩,
  ⟨"contract-permission/chain-import", 1, base, .grantPermission 2 (token 1 2)⟩,
  ⟨"contract-permission/malformed-payload", 1, base,
    .grantPermission 2 ⟨"CanUseContractPermission", []⟩⟩,
  ⟨"contract-permission/no-retained-code", 1, {base with contract := some .unactivated},
    .grantPermission 2 writeToken⟩,
  ⟨"contract-permission/no-retained-manifest", 1, {base with contract := some .noManifest},
    .grantPermission 2 writeToken⟩,
  ⟨"contract-permission/suspended-owner-grants", 1, {base with contract := some .suspended},
    .grantPermission 2 writeToken⟩,
  ⟨"contract-permission/owner-revokes", 1, held, .revokePermission 2 writeToken⟩,
  ⟨"contract-permission/holder-revokes-own", 2, held, .revokePermission 2 writeToken⟩,
  ⟨"contract-permission/role-holder-revokes-other", 2, withGrant inherited 0 writeToken,
    .revokePermission 0 writeToken⟩,
  ⟨"contract-permission/revoke-leaves-inherited-token", 1, withGrant inherited 2 writeToken,
    .revokePermission 2 writeToken⟩,
  ⟨"contract-permission/revoke-absent-direct-role-token", 1, inherited, .revokePermission 2 writeToken⟩,
  ⟨"contract-permission/unrelated-revocation", 0, held, .revokePermission 2 writeToken⟩,
  ⟨"contract-permission/suspended-owner-revokes", 1, {held with contract := some .suspended},
    .revokePermission 2 writeToken⟩,
  ⟨"contract-permission/owner-registers-scoped-role", 1, base, .registerRole 9 2 [writeToken]⟩,
  ⟨"contract-permission/role-manager-needs-instance-authority", 2, withGrant base 2 manageRoles,
    .registerRole 9 0 [writeToken]⟩]

end Iroha.Conformance.ContractPermissions
