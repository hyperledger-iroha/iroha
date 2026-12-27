import Conformance.Permissions

/-! Post-genesis role registration and deletion. Accounts 1 and 2 can manage roles directly and
through role 8 respectively. Role 7 has two members and one permission. An unrelated balance,
role, and direct grant remain visible when the new role is installed or the old one deleted. -/

namespace Iroha.Conformance.RoleRegistry
open Iroha Iroha.Conformance
open Iroha.Conformance.Permissions (manageRoles setParameters mintWith)

def base : Setup := { Permissions.base with
  roles := [⟨7, [setParameters], [1, 2]⟩, ⟨8, [manageRoles], [2]⟩] }

def manageCode : Perm := ⟨"CanManageSmartContractCode", []⟩

def codeDeployer : Setup :=
  { base with grants := base.grants ++ [⟨1, ⟨"CanGrantSmartContractCodeManagement", []⟩⟩] }

def codeRole : Setup :=
  { base with roles := base.roles ++ [⟨9, [manageCode], [2]⟩] }

def cases : List Case := [
  ⟨"role/register-empty-to-self", 1, base, .registerRole 9 1 []⟩,
  ⟨"role/register-multiple-permissions-to-other", 1, base,
    .registerRole 9 2 [setParameters, mintWith 10]⟩,
  ⟨"role/register-role-manager-and-permission-through-membership", 2, base,
    .registerRole 9 0 [setParameters]⟩,
  ⟨"role/register-domain-owner-without-management", 0, base, .registerRole 9 0 []⟩,
  ⟨"role/register-unregistered-authority", 3, base, .registerRole 9 1 []⟩,
  ⟨"role/register-unknown-grantee", 1, base, .registerRole 9 3 []⟩,
  ⟨"role/register-existing-role", 1, base, .registerRole 7 0 []⟩,
  ⟨"role/register-duplicate-precedes-missing-grantee", 1, base, .registerRole 7 3 []⟩,
  ⟨"role/register-code-management-needs-grant-authority", 1, base, .registerRole 9 2 [manageCode]⟩,
  ⟨"role/register-code-management-with-grant-authority", 1, codeDeployer,
    .registerRole 9 2 [manageCode]⟩,
  ⟨"role/register-genesis-only-permission", 1, base, .registerRole 9 2 [manageRoles]⟩,
  ⟨"role/register-undelegable-definition", 2, base, .registerRole 9 0 [mintWith 10]⟩,
  ⟨"role/register-reserved-name", 1, base, .registerRole 90 2 []⟩,
  ⟨"role/register-reserved-descendant", 1, base, .registerRole 91 2 []⟩,
  ⟨"role/unregister-removes-all-memberships", 1, base, .unregisterRole 7⟩,
  ⟨"role/unregister-inherited-manager-removes-own-role", 2, base, .unregisterRole 8⟩,
  ⟨"role/unregister-role-manager-without-membership", 1, base, .unregisterRole 8⟩,
  ⟨"role/unregister-code-management-needs-grant-authority", 1, codeRole, .unregisterRole 9⟩,
  ⟨"role/unregister-code-management-with-grant-authority", 1,
    { codeRole with grants := codeDeployer.grants }, .unregisterRole 9⟩,
  ⟨"role/unregister-missing-role", 2, base, .unregisterRole 9⟩,
  ⟨"role/unregister-domain-owner-without-management", 0, base, .unregisterRole 7⟩,
  ⟨"role/unregister-unregistered-authority", 3, base, .unregisterRole 7⟩]

end Iroha.Conformance.RoleRegistry
