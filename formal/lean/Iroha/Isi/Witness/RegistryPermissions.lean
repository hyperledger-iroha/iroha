import Iroha.Isi.Witness.RegistryPermBase
import Iroha.Isi.Registry.PermissionGrants
import Iroha.Isi.Registry.PermissionRoles

/-! Success witnesses of permission and role instructions on the non-genesis path (height 5):
alice holds `CanSetParameters`, `CanManageVerifyingKeys` and `CanManageRoles` directly and is a
member of role 1 (which holds `CanSetParameters`); each instruction delegates exactly what alice
holds. -/

namespace Iroha.Isi.Witness.Registry
open Iroha Iroha.Isi.Registry.Permissions

def verifyingKeys : Perm := ⟨"CanManageVerifyingKeys", []⟩
def role1 : RoleId := ⟨1⟩
def role2 : RoleId := ⟨2⟩

def pAuthz : Authz :=
  ⟨fun a => if a = alice then [setParams, verifyingKeys, manageRoles] else [],
   fun a => if a = alice then [role1] else [], fun r => if r = role1 then some [setParams] else none⟩

def pWorld : World Iroha.Isi.Registry.Permissions.State := ⟨permLedger, pAuthz, permState⟩

/-- Bob already holds the permission and the role membership (for the revocations). -/
def pWorldBob : World Iroha.Isi.Registry.Permissions.State :=
  {pWorld with authz := {pAuthz with
    direct := fun a => if a = alice then [setParams, verifyingKeys, manageRoles]
      else if a = bob then [setParams] else [],
    roles := fun a => if a = alice || a = bob then [role1] else []}}

theorem grant_permission_succeeds :
    (GrantPermission.exec alice bob setParams).succeeds pWorld = true := by decide +kernel
theorem revoke_permission_succeeds :
    (RevokePermission.exec alice bob setParams).succeeds pWorldBob = true := by decide +kernel
theorem grant_role_succeeds : (GrantRole.exec alice bob role1).succeeds pWorld = true := by decide +kernel
theorem revoke_role_succeeds : (RevokeRole.exec alice bob role1).succeeds pWorldBob = true := by decide +kernel
theorem grant_role_permission_succeeds :
    (GrantRolePermission.exec alice role1 verifyingKeys).succeeds pWorld = true := by decide +kernel
theorem revoke_role_permission_succeeds :
    (RevokeRolePermission.exec alice role1 setParams).succeeds pWorld = true := by decide +kernel
theorem register_role_succeeds :
    (RegisterRole.exec alice role2 bob [setParams]).succeeds pWorld = true := by decide +kernel
theorem unregister_role_succeeds : (UnregisterRole.exec alice role1).succeeds pWorld = true := by
  decide +kernel

/-- Alice inherits global SoraCloud management through a live role. The service
permission is selected and declared. Service 9 exists and Revoke is executable. -/
def serviceWorld : World Iroha.Isi.Registry.Permissions.State :=
  {pWorld with
   authz := {pAuthz with rolePerms := fun r =>
     if r = role1 then some [unitToken "CanManageSoracloud"] else none}
   fam := {permState with
     special := {permSpecial with active := [1,2,3], binding := fun _ => some 3}
     reads := {permState.reads with revokeInterface := some 2}
     serviceExists := (· == 9)
     declared := (· == "CanManageSoracloudService")}}

def serviceRelease : Perm := ⟨"CanManageSoracloudService", [9,0]⟩

theorem service_direct_only :
    (GrantPermission.exec alice bob serviceRelease).succeeds serviceWorld = true ∧
    (GrantRolePermission.exec alice role1 serviceRelease).succeeds serviceWorld = false ∧
    (RegisterRole.exec alice role2 bob [serviceRelease]).succeeds serviceWorld = false := by
  decide +kernel

theorem service_requires_canonical_revocable_grant :
    (GrantPermission.exec alice bob ⟨serviceRelease.name,[9,4]⟩).succeeds serviceWorld = false ∧
    (GrantPermission.exec alice bob ⟨serviceRelease.name,[8,0]⟩).succeeds serviceWorld = false ∧
    (GrantPermission.exec alice bob serviceRelease).succeeds
      {serviceWorld with fam.reads.disabled := [3]} = false ∧
    (GrantPermission.exec alice bob serviceRelease).succeeds
      {serviceWorld with fam.special.restrictions := [1]} = false := by
  decide +kernel

/-- Without a manager, the parameter authority can still remove a restricted grant.
Holding the grant itself never authorizes a second grant. -/
theorem service_cleanup_only :
    let cleanup := {serviceWorld with authz := {pAuthz with
      direct := fun a => if a = alice then [setParams] else [serviceRelease]}}
    (GrantPermission.exec alice bob serviceRelease).succeeds
      {serviceWorld with authz := pAuthz} = false ∧
    (GrantPermission.exec bob alice serviceRelease).succeeds cleanup = false ∧
    (RevokePermission.exec alice bob serviceRelease).succeeds
      {cleanup with fam.special.restrictions := [1]} = true := by
  decide +kernel

witness "iroha.grant" / "Permission" := grant_permission_succeeds
witness "iroha.revoke" / "Permission" := revoke_permission_succeeds
witness "iroha.grant" / "Role" := grant_role_succeeds
witness "iroha.revoke" / "Role" := revoke_role_succeeds
witness "iroha.grant" / "RolePermission" := grant_role_permission_succeeds
witness "iroha.revoke" / "RolePermission" := revoke_role_permission_succeeds
witness "iroha.register" / "Role" := register_role_succeeds
witness "iroha.unregister" / "Role" := unregister_role_succeeds

end Iroha.Isi.Witness.Registry
