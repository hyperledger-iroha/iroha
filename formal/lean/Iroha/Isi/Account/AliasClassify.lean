import Iroha.Isi.Account.AliasAcquire
import Iroha.Isi.Account.AliasReachable
import Iroha.Isi.Account.Reopen
import Iroha.Isi.Registry.LifecycleAccount

/-! Classification of declarative alias setup, including the live namespace pair, parent,
governed bootstrap reservation, ownership, initial metadata, exact permissions, forward
and reverse alias indexes, scope-directory rows and continuity record. -/
namespace Iroha.Isi.Account.Alias.Ensure

abbrev Registration := Iroha.Isi.Registry.LifecycleAccount.State

structure Grant where
  version : Nat
  text : String
  space : DataSpaceId
  owner : AccountId
  hash : Nat

structure DomainRow where
  owner : AccountId
  metadata : List (String × Nat)
  logo : Option String

structure ContractBinding where
  name : String
  domain : Option String
  space : String
  expiry : Option Nat
  grace : Option Nat

structure State where
  rent : Rent.State
  bindings : Bindings
  registration : Registration
  reopenSource : Iroha.Isi.Account.Reopen.PolicySource
  /-- All keys in accounts or in the account-alias reverse index. The classifier scans both
  tables. Extra absent keys have no bearing on its checks. -/
  accountKeys : List AccountId
  domains : Domain → Option DomainRow
  domainOwners : Domain → List AccountId
  contractBindings : List ContractBinding
  endorsementPolicy : Domain → Option Bool
  defaultEndorsementQuorum : Nat
  grantKey : String → Option String
  grants : String → Option (String × Option Grant)
  controller : AccountId → Option Nat
  blockHashesEmpty : Bool
  dirtyPermissions : AccountId → Bool

inductive Intent
  | dataspace (text : String) (space : DataSpaceId) (owner : AccountId)
  | domain (name text : String) (space : DataSpaceId) (owner : AccountId)
  | account (alias : Resolved) (owner : AccountId) (create primary : Bool)

def Intent.target : Intent → Target
  | .dataspace s id _ => ⟨s,id,.dataspace⟩
  | .domain n s id _ => ⟨s,id,.domain n⟩
  | .account k .. => k.target

def Intent.owner : Intent → AccountId
  | .dataspace _ _ a | .domain _ _ _ a | .account _ a _ _ => a

def bundle (i : Intent) : List Perm :=
  let scope := match i with | .account .. => i.target.exactScope | _ => i.target.scope
  ["CanManageAccountAlias","CanDelegateAccountAliasResolution","CanResolveAccountAlias"].map
    fun n => ⟨n,scope⟩

def State.dir (s : State) := s.rent.leases.directory

def State.bindingView (s : State) : Bindings :=
  {s.bindings with directory := s.dir, domainExists := fun k => (s.domains k).isSome}

def parentLease (s : State) (t : Target) : Check Unit := do
  let r ← need (← s.dir.record (← s.dir.selector t))
  check (r.effective s.dir.now == .active)

def validateParent (s : State) (t : Target) : Check Unit := do
  match t.kind with
  | .dataspace => pure ()
  | .domain _ | .account _ none => parentLease s {t with kind := .dataspace}
  | .account _ (some d) =>
    parentLease s {t with kind := .domain d}
    check ((s.domains (d,t.space)).isSome) .notFound

def bootstrap (s : State) (t : Target) (sel : Selector) (owner : AccountId) : Check Unit := do
  let grant := (s.grantKey sel.label).bind s.grants
  let some (key,bytes) := grant | check ((s.dir.byId t.id).isNone)
  check (key.startsWith "alias_dataspace_bootstrap_grant_v1_") .malformed
  let g ← need bytes .malformed
  check (g.version == 1)
  let actualKey ← need (s.grantKey g.text) .malformed
  check (g.text != "universal" && g.space.id != 0)
  let name ← need (s.dir.canonicalLabel g.text) .malformed
  check (s.dir.hash ⟨1,ds,name⟩ == g.hash && s.dir.fromHash g.hash == g.space)
  check (key == actualKey)
  check (g.text == t.space && g.space == t.id && g.owner == owner)

def domainRepair (s : State) (key : Domain) (owner : AccountId) : Check Bool := do
  let indexed := s.domainOwners key
  check (indexed.all (· == owner))
  let some row := s.domains key | do
    check (!(s.endorsementPolicy key).getD (s.defaultEndorsementQuorum > 0))
    return true
  check (row.owner == owner)
  check row.metadata.isEmpty
  return !indexed.contains owner

def accountRepair (w : World State) (k : Label) (owner : AccountId) (create primary : Bool) :
    Check Bool := do
  let b := w.fam.bindings
  let existsAccount := w.ledger.account owner
  check (existsAccount || create) .notFound
  check ((b.owner k).all (· == owner))
  if existsAccount then
    if primary then check ((b.primaryLabel owner).all (· == k))
    else check (b.primaryLabel owner != some k)
  check (w.fam.accountKeys.all (fun a => a == owner || !(b.byOwner a).contains k))
  check (w.fam.accountKeys.all (fun a => !w.ledger.account a || a == owner || b.primaryLabel a != some k))
  if let some h := b.history k then
    check (h.label == k)
    check (h.active == owner)
  let directory := (b.scopeDirectory owner).any (fun e =>
    e.spaces.contains k.space && k.domain.all (fun d => e.keys.contains (k.space,d)))
  let index := k.domain.all (fun d => b.scopeAccounts (k.space,d) owner)
  return !existsAccount || (b.owner k).isNone || !(b.byOwner owner).contains k ||
    (b.history k).isNone || (primary && (b.primaryLabel owner).isNone) || !directory || !index

inductive Disposition | exact | repair | create deriving DecidableEq

def classify (w : World State) (i : Intent) : Check Disposition := do
  let t := i.target
  let owner := i.owner
  let createAccount := match i with | .account _ _ c _ => c | _ => false
  check (createAccount || w.ledger.account owner) .notFound
  let _ ← w.fam.dir.validate t
  validateParent w.fam t
  let sel ← w.fam.dir.selector t
  let existing ← w.fam.dir.record sel
  if let some row := existing then
    check (row.effective w.fam.dir.now == .active)
    check (row.owner == owner)
    let controller ← need (w.fam.controller owner) .malformed
    check (row.controllers == [controller])
    check (row.otherMetadata.isEmpty && row.spaceMeta == (if t.kind = .dataspace then some (some t.id) else none))
  if existing.isNone && t.kind == .dataspace then bootstrap w.fam t sel owner
  let repair ← match i with
    | .dataspace .. => pure false
    | .domain n s _ a => domainRepair w.fam (n,s) a
    | .account r a create primary => accountRepair w r.label a create primary
  if existing.isNone then return .create
  if repair || !(bundle i).all ((w.authz.direct owner).contains ·) then return .repair
  return .exact

end Iroha.Isi.Account.Alias.Ensure
