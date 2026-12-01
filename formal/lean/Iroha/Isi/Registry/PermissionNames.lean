import Iroha.Isi.Registry.ControllerAuthority

/-! Namespace and identity reads used by DPN enrollment and asset-definition alias grants. -/

namespace Iroha.Isi.Registry.Permissions
open Iroha.Isi.Registry.LifecycleNamespace (Directory Row ensureE someE)

structure AliasBinding where
  name : Nat
  expires : Option Nat
  grace : Option Nat

def AliasBinding.live (b : AliasBinding) (now : Nat) : Bool :=
  match b.expires,b.grace with
  | none,none => true
  | none,some _ => false
  | some expiry,none => now < expiry
  | some expiry,some endMs => expiry ≤ endMs && now ≤ endMs

structure Names where
  /-- Canonical JSON text of the full permission payload used by Rust's derived Ord. -/
  payloadText : Perm → String
  accountAliases : Controller.AuthorityState
  primary : AccountId → Option Controller.Alias
  uaid : AccountId → Option Nat
  uaidAccount : Nat → Option AccountId
  /-- Canonical DomainId constructed from name and textual data space. -/
  domainId : String → String → Option Nat
  domainSelector : Nat → Option String
  domainLease : Nat → Option (Option Row)
  assetAliasSpaceName : Nat → String
  /-- Canonical parsing of the optional parent domain of the asset alias. -/
  assetAliasDomain : Nat → Option (Option Nat)
  assetAliasBindings : AssetDefId → Option AliasBinding
  assetAliases : Nat → Option AssetDefId

/-- A Rust permission set iterates by permission name, then by canonical payload text. -/
def Names.ordered (s : Names) (ps : List Perm) : List Perm :=
  ps.mergeSort (fun p q => p.name < q.name || (p.name == q.name && s.payloadText p ≤ s.payloadText q))

@[simp] theorem Names.mem_ordered (s : Names) (p : Perm) (ps : List Perm) :
    p ∈ s.ordered ps ↔ p ∈ ps := by simp [Names.ordered]

def Names.domainOwner (s : Names) (d : Directory) (id : Nat) : Except Err (Option AccountId) := do
  let name ← someE (s.domainSelector id) .malformed
  let key := d.selectorHash 1 0x1002 name
  let some raw := s.domainLease key | return none
  let r ← someE raw .malformed
  ensureE (r.version == 1 && r.suffixId == 0x1002 && r.label == name && r.nameHash == key) .malformed
  return if LifecycleNamespace.isActive d r then some r.owner else none

def Names.canEnroll (s : Names) (dir : Directory) (ledger : Ledger) (authz : Authz)
    (a target : AccountId) : Except Err Bool := do
  if !ledger.account target then return false
  let some id := s.uaid target | return false
  if s.uaidAccount id != some target then return false
  ensureE (ledger.account a) .notFound
  let ctx := {s.accountAliases with directory := dir}
  let bound := ctx.aliasIndex target
  let aliases := bound ++ ((s.primary target).filter (fun x => !bound.contains x)).toList
  for perm in s.ordered (authz.direct a) do
    if perm.name == "CanGrantDpnUserForAccountDomain" then
      let [domain] := perm.scope | throw .malformed
      for alias in aliases do
        let aliasDom := do
          let d ← alias.domainPart
          let space ← dir.spaces.find? (·.id == alias.space)
          s.domainId d space.alias
        if aliasDom == some domain then
          if let some account ← Controller.leaseOwner ctx alias then
            if ctx.bound alias == some account && ((ctx.rekeys alias).map Controller.History.active) == some account &&
                ledger.account account && account == target then return true
  return false

def Names.catalogMatch (s : Names) (d : Directory) (name id : Nat) : Bool :=
  (d.spaces.find? (·.alias == s.assetAliasSpaceName name)).any (·.id == id)

def Names.activeBinding (s : Names) (dir : Directory) (l : Ledger) (p : Perm) : Bool :=
  if p.name != "CanManageAssetDefinitionAlias" then true else
  match p.scope with
  | [2, name, space, defn] =>
    s.catalogMatch dir name space && (s.assetAliasDomain name).isSome &&
    (s.assetAliasBindings ⟨defn⟩).any (fun b => b.name == name && b.live dir.now) &&
    (l.spec ⟨defn⟩).isSome
  | [tag,_] => tag == 0 || tag == 1
  | _ => false

end Iroha.Isi.Registry.Permissions
