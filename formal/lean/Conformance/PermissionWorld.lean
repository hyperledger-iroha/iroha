import Iroha.Isi.Witness.RegistryPermBase

/-! Concrete retained contract and declaration catalog for scoped permission replay. -/

namespace Iroha.Conformance
open Iroha Iroha.Isi.Registry.Permissions Iroha.Isi.Witness.Registry

/-- Contract 1 has immutable subject 201 and account owner 1. An unactivated subject has no
retained hash. A suspended contract preserves its hash and declaration catalog. -/
inductive ContractFixture where
  | active | suspended | noManifest | unactivated
  deriving BEq

def ContractFixture.name : ContractFixture → String
  | .active => "active"
  | .suspended => "suspended"
  | .noManifest => "no_manifest"
  | .unactivated => "unactivated"

def permissionSpecial (fixture : Option ContractFixture) : Special :=
  let subject : AccountId := ⟨201⟩
  let owner : AccountId := ⟨1⟩
  let active := fixture == some .active || fixture == some .noManifest
  let retained := fixture.isSome && fixture != some .unactivated
  { permSpecial with
    contracts := {
      bindings := fun n => if n != 1 then none else fixture.map fun f =>
        { subject, lifecycle := {
            version := 1, origin := .direct (if f == .unactivated then owner else subject),
            owner := .account owner, pending := none, delegated := false,
            active := if active then some 1 else none, retained := if retained then some 1 else none,
            revision := if f == .unactivated then 1 else if active then 3 else 4, hold := none } }
      instances := fun n => if n == 1 && active then some 1 else none
      subjectId := fun n => ⟨200 + n⟩ }
    addressSpace := fun _ => some 0
    baseline := fun k => if k == (0,1) && (fixture == some .active || fixture == some .suspended)
      then some { declarations := [(1,true),(2,false)], entries := [⟨"update", true, .named 1⟩] } else none
    contractPayload := fun p => match p.scope with
      | [addr, decl] => some (addr, decl)
      | _ => none
    codeManagerPayload := fun p => p.scope.isEmpty
    encodeInstancePermission := fun addr decl => ⟨"CanUseContractPermission", [addr,decl]⟩
    subjectAddresses := fun a => if a == subject && fixture.isSome then some 1 else none }

/-- Role 90 is the exact reserved namespace, 91 is a reserved descendant. -/
def roleName (r : RoleId) : String :=
  match r.id with
  | 90 => "MULTISIG_SIGNATORY"
  | 91 => "MULTISIG_SIGNATORY/test"
  | n => s!"r{n}"

end Iroha.Conformance
