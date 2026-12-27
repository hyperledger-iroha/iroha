import Iroha.Isi.Witness.AccountEnsureBase

/-! Success witnesses of the declarative alias setup. Alice pays the rent of a fresh one-year lease
in each case: she registers the data space `dsp` (88) for herself, then the domain `wonder.dsp`
inside it, and as its manager she sets up `carol@wonder.dsp` for carol, whose account is created
with that primary alias. -/

namespace Iroha.Isi.Witness.Account
open Iroha Iroha.Isi.Account Iroha.Isi.Account.Alias Iroha.Isi.Account.Alias.Ensure

def carol : AccountId := ⟨3⟩

/-- 5 units per year, paid in definition 10 to the collector (bob). -/
def setupPolicy (suffix : Nat) (name : String) : Alias.Policy :=
  ⟨suffix, name, 1, [⟨0, some acceptAll, 1, 5, 5 * 10 ^ 28, "xor", false, none⟩], true, 1, 5, "xor",
   bob, 30, 60, []⟩

def setupPolicies (s : Nat) : Option (Option Alias.Policy) :=
  if s = ds then some (some (setupPolicy ds "dataspace"))
  else if s = dom then some (some (setupPolicy dom "domain"))
  else if s = acct then some (some (setupPolicy acct "account-alias"))
  else none

def setupHash (s : Selector) : Nat :=
  if s = ⟨1, ds, "dsp"⟩ then 88 else if s = ⟨1, dom, "wonder.dsp"⟩ then 77 else 66

def setupDirectory (rows : List (Key × Option Record)) : Directory :=
  ⟨10, [], rows, setupHash, fun n => ⟨n⟩, fun s => some s, fun _ => true⟩

def setupRent (rows : List (Key × Option Record)) : Rent.State :=
  ⟨⟨setupDirectory rows, setupPolicies, fun _ => none, fun s => if s = "xor" then some ⟨10⟩ else none,
    fun _ => "xor", some ⟨10⟩, none, false⟩, Iroha.Isi.Witness.Asset.num0, fun _ l => some l⟩

/-- Keys of algorithm 1 are admitted; nothing is registered with extensions. -/
def setupRegistration : Registration :=
  ⟨⟨2, 1, none⟩, 0, none, some [1], some [1], none, fun _ => .singleKey (some 1), false, ⟨[], []⟩,
   fun _ => false, none,
   0, fun _ _ _ => ⟨0⟩, [], fun _ => none, fun _ => none, fun _ => [], fun _ => none,
   fun _ _ => false, fun _ => none⟩

def setupReopen : Iroha.Isi.Account.Reopen.PolicySource :=
  ⟨none, ⟨fun _ => alice, fun _ => none⟩, fun _ => true, 2, 5⟩

def setupBindings : Bindings := {noBindings with owner := fun _ => none, validDomain := fun _ => true}

def setupState (rows : List (Key × Option Record)) (domains : Alias.Domain → Option DomainRow) :
    Ensure.State :=
  ⟨setupRent rows, setupBindings, setupRegistration, setupReopen, [alice, bob], domains,
   fun _ => [], [], fun _ => none, 0, fun _ => none, fun _ => none,
   fun a => some a.id, false, fun _ => false⟩

def setupWorld (authz : Authz) (rows : List (Key × Option Record))
    (domains : Alias.Domain → Option DomainRow) : World Ensure.State :=
  ⟨Iroha.Isi.Witness.Asset.ledger0, authz, setupState rows domains⟩

/-- One year, any tier; at most 5 units of definition 10 under policy version 1 until time 10. -/
def oneYear : Acquisition := ⟨1, none⟩
def rentGuard : Rent.Guard := ⟨10, 1, ⟨10⟩, 5 * 10 ^ 28⟩

/-! ### Data space -/

def dataspaceWorld : World Ensure.State := setupWorld emptyAuthz [] (fun _ => none)

theorem ensure_dataspace_succeeds :
    (Dataspace.apply alice "dsp" ⟨88⟩ alice oneYear rentGuard).succeeds dataspaceWorld = true :=
  succeeds_created rfl (by decide +kernel) (by decide +kernel)

witness "iroha.alias.ensure" / "Dataspace" := ensure_dataspace_succeeds

/-! ### Domain -/

/-- Lease rows of the data space and of the domain, both owned by alice (account key 1). -/
def spaceRow : Record :=
  ⟨⟨1, ds, "dsp"⟩, 88, alice, 1, [1], .active, 0, 0, 1000, 2000, 3000, some (some ⟨88⟩), [], none⟩
def domainRow : Record :=
  ⟨⟨1, dom, "wonder.dsp"⟩, 77, alice, 1, [1], .active, 0, 0, 1000, 2000, 3000, none, [], none⟩

def domainWorld : World Ensure.State :=
  setupWorld emptyAuthz [((ds, 88), some spaceRow)] (fun _ => none)

theorem ensure_domain_succeeds :
    (DomainIntent.apply alice "wonder" "dsp" ⟨88⟩ alice oneYear rentGuard).succeeds domainWorld = true :=
  succeeds_created rfl (by decide +kernel) (by decide +kernel)

witness "iroha.alias.ensure" / "Domain" := ensure_domain_succeeds

/-! ### Account alias -/

def carolAlias : Resolved := ⟨⟨"carol", some "wonder", ⟨88⟩⟩, "dsp"⟩

/-- Alice manages the aliases of `wonder.dsp`. -/
def managerAuthz : Authz :=
  {emptyAuthz with direct := fun a =>
    if a = alice then [⟨"CanManageAccountAlias", carolAlias.target.scope⟩] else []}

def accountAliasWorld : World Ensure.State :=
  setupWorld managerAuthz [((dom, 77), some domainRow), ((ds, 88), some spaceRow)]
    (fun k => if k = ("wonder", "dsp") then some ⟨alice, [], none⟩ else none)

theorem ensure_account_alias_succeeds :
    (AccountAlias.apply alice carolAlias carol true true oneYear rentGuard).succeeds accountAliasWorld
      = true :=
  succeeds_created rfl (by decide +kernel) (by decide +kernel)

witness "iroha.alias.ensure" / "AccountAlias" := ensure_account_alias_succeeds

/-- On an existing account with no primary, an additional alias keeps the universal
scope. Setting the same alias as primary removes that fallback in the live directory. -/
theorem repaired_alias_scope :
    let ledger := accountAliasWorld.ledger
    let w := {accountAliasWorld with
      ledger := {ledger with account := Alias.put ledger.account carol true}}
    let spaces := fun primary =>
      match repairAccount w carolAlias carol primary with
      | .ok s => (s.bindings.scopeDirectory carol).map ScopeEntry.spaces
      | .error _ => none
    spaces false = some [⟨88⟩, ⟨0⟩] ∧ spaces true = some [⟨88⟩] := by
  decide +kernel

end Iroha.Isi.Witness.Account
