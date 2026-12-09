import Iroha.Isi.Registry.PermissionTables

/-!
# Removing inbound permission references and migrating native roles during rekey

Direct rows, role contents, role permission epochs and the original permission cache live in
the permission family's shared state. Native trigger preflight supplies pairs of current and
migrated grantees. A migrated capability is regranted only for a grantee that held the old
direct capability when that preflight ran.
-/

namespace Iroha.Isi.Account.Rekey.Permissions
open Iroha.Isi.Registry.Permissions (Tables Summary)

structure Decoder where
  /-- Canonical typed payload decoding to its account field, or none for malformed payloads.
  This includes sponsor, debited asset account, trigger authority and contract subject. -/
  account : Perm → Option AccountId
  settlement : Perm → Option (AccountId × AccountId)

def associated (c : Decoder) (old : AccountId) (p : Perm) : Bool :=
  match p.name with
  | "CanManageFeeSponsorProgram" | "CanEnrollFeeSponsorProgram" | "CanMintAssetToAccount"
  | "CanBurnAsset" | "CanTransferAsset" | "CanModifyAssetMetadata" | "CanUnregisterAccount"
  | "CanModifyAccountMetadata" | "CanReplaceAccountController" | "CanReadAccountData"
  | "CanRegisterTrigger" | "CanRegisterGlobalDataTrigger" | "CanInvokeContractEntrypoint"
  | "CanSetAssetTransferAvailability" | "CanSetAssetHoldingLimit" | "CanPrepareAmx" =>
    c.account p == some old
  | "CanExecuteSettlement" => (c.settlement p).any (fun (debit, owner) => debit == old || owner == old)
  | _ => false

def clean (c : Decoder) (old : AccountId) (z : Authz) (t : Tables) : Authz × Tables := Id.run do
  let assoc := associated c old
  let keepUnrelated : List Perm → List Perm := List.filter (fun p => !(assoc p))
  let direct := fun a => keepUnrelated (z.direct a)
  let roleContents := fun r => (z.rolePerms r).map keepUnrelated
  let dirtyRole := fun r => (z.rolePerms r).any (fun ps => ps.any assoc)
  let dirty := fun a => (z.direct a).any assoc || (z.roles a).any dirtyRole
  let table := t.dirty dirty
  return ( {z with direct := direct, rolePerms := roleContents},
    {table with
      directRow := fun a => t.directRow a && (!((z.direct a).any assoc) || !(direct a).isEmpty)
      epoch := fun r p =>
        if dirtyRole r && !((roleContents r).any (·.contains p)) then none else t.epoch r p} )

def global (a : AccountId) : Perm := ⟨"CanRegisterGlobalDataTrigger",[a.id]⟩

def migratedGrantees (old : AccountId) (z : Authz) (pairs : List (AccountId × AccountId)) :
    List AccountId :=
  ((pairs.filter fun (a,_) => (z.direct a).contains (global old)).map Prod.snd).eraseDups

def migrate (old new : AccountId) (oldRole newRole : RoleId) (z : Authz) (t : Tables) :
    Authz × Tables := Id.run do
  let oldPresent := t.directRow old
  let direct := fun a => if a = new && oldPresent then z.direct old
                          else if a = old then [] else z.direct a
  let present := fun a => if a = new && oldPresent then true else if a = old then false else t.directRow a
  let movedRole := oldRole != newRole && (z.rolePerms oldRole).isSome
  let contents := fun r => if movedRole && r == newRole then z.rolePerms oldRole
                            else if movedRole && r == oldRole then none else z.rolePerms r
  let epochs := fun r => if movedRole && r == newRole then t.epoch oldRole
                          else if movedRole && r == oldRole then fun _ => none else t.epoch r
  let roles := fun a => Id.run do
    let incoming := if a = new then z.roles old else []
    let same := if a = old then [] else z.roles a
    return ((incoming ++ same).map fun r => if r = oldRole then newRole else r).eraseDups
  return (⟨direct,roles,contents⟩,{t with directRow := present, epoch := epochs})

def restoreCapabilities (old new : AccountId) (grantees : List AccountId) (z : Authz) (t : Tables) :
    Authz × Tables :=
  let token := global new
  ({z with direct := fun a =>
    if grantees.contains a && !(z.direct a).contains token then token :: z.direct a else z.direct a},
   {t.dirty (fun a => a == old || a == new || grantees.contains a) with
      directRow := fun a => grantees.contains a || t.directRow a})

def stage (f : Authz → Tables → Authz × Tables) : Prog Tables Unit := do
  let w ← view
  let (z,t) := f w.authz w.fam
  setAuthz z
  setFam t

theorem stage_ok (f : Authz → Tables → Authz × Tables) (w w' : World Tables) :
    (stage f).run w = .ok ((),w') ↔
    w' = ⟨w.ledger,(f w.authz w.fam).1,(f w.authz w.fam).2⟩ := by
  isi_ok [stage]

theorem stage_within (f : Authz → Tables → Authz × Tables) :
    (stage f).Within {fam := true, authz := true} := by unfold stage; effects

theorem cleaned_tokens (c : Decoder) (old a : AccountId) (p : Perm) (z : Authz) (t : Tables) :
    p ∈ (clean c old z t).1.direct a ↔ p ∈ z.direct a ∧ associated c old p = false := by
  simp [clean]

theorem migrated_grantee_iff (old new : AccountId) (z : Authz) (pairs : List (AccountId × AccountId)) :
    new ∈ migratedGrantees old z pairs ↔ ∃ fromId,
      (fromId,new) ∈ pairs ∧ global old ∈ z.direct fromId := by
  simp [migratedGrantees]

end Iroha.Isi.Account.Rekey.Permissions
