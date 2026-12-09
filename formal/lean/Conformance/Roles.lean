import Conformance.Vector

/-!
# Role membership

Accounts: 0 owns the domain, 1 holds `CanSetParameters` directly and is the member of role 1
(holding `CanSetParameters`) and of role 2 (holding the genesis-only `CanManageRoles`), 2 is a
member of nothing unless a case says so, 3 is not registered. Granting a membership needs the
granter's own membership and the right to delegate every permission of the role.
-/

namespace Iroha.Conformance.Roles
open Iroha Iroha.Conformance

def base : Setup where
  accounts := [0, 1, 2]
  definitions := []
  grants := [⟨1, ⟨"CanSetParameters", []⟩⟩]
  roles := [⟨1, [⟨"CanSetParameters", []⟩], [1]⟩, ⟨2, [⟨"CanManageRoles", []⟩], [1]⟩]

/-- Account 2 is also a member of role 1. -/
def joined : Setup :=
  { base with roles := [⟨1, [⟨"CanSetParameters", []⟩], [1, 2]⟩, ⟨2, [⟨"CanManageRoles", []⟩], [1]⟩] }

def cases : List Case := [
  ⟨"role/grant-member", 1, base, .grantRole 2 1⟩,
  ⟨"role/grant-not-member", 2, base, .grantRole 0 1⟩,
  ⟨"role/grant-already-member", 1, joined, .grantRole 2 1⟩,
  ⟨"role/grant-unknown-role", 1, base, .grantRole 2 9⟩,
  ⟨"role/grant-unregistered-account", 1, base, .grantRole 3 1⟩,
  ⟨"role/grant-undelegable-permission", 1, base, .grantRole 2 2⟩,
  ⟨"role/revoke-member", 1, joined, .revokeRole 2 1⟩,
  ⟨"role/revoke-not-member", 1, base, .revokeRole 2 1⟩,
  ⟨"role/revoke-by-non-member", 2, joined, .revokeRole 1 2⟩]

end Iroha.Conformance.Roles
