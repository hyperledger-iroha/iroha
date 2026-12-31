import Iroha.Isi.Witness.RegistryRetireBase
import Iroha.Isi.Registry.AccountRemovalCatalog

/-! Success witness of `Unregister<Account>`: alice, who holds `CanUnregisterAccount` of bob,
removes bob's account while it still holds the complete gold supply, an NFT, an IVM data trigger,
the primary label `bob@wonderland` with its continuity record, the universal account id 1000 with
a data space membership, an opaque identifier, a direct permission and a role. The second theorem
shows that all of it is gone, that alice's right over bob is revoked and that alice remains. -/

namespace Iroha.Isi.Witness.Registry
open Iroha Iroha.Isi.Registry Iroha.Isi.Account

def emptyRemoval : AccountRemoval.State := by fill_state

def space5 : DataSpaceId := ⟨5⟩
def holderLabel : Alias.Label := ⟨"bob", some "wonderland", space5⟩
def holderHistory : Alias.History := ⟨holderLabel, holder, [], []⟩
def holderManifest : Rekey.Directory.Manifest := ⟨1000, space5, 500, 500, 2, some 2, none, none⟩

def removalBindings : Alias.Bindings :=
  {emptyRemoval.dir.bindings with
    primaryLabel := fun a => if a = holder then some holderLabel else none,
    owner := fun k => if k = holderLabel then some holder else none,
    byOwner := fun a => if a = holder then [holderLabel] else [],
    history := fun k => if k = holderLabel then some holderHistory else none,
    byHistory := fun a => if a = holder then [holderLabel] else [],
    uaid := fun a => if a = holder then some 1000 else none,
    uaidSpaces := fun u => if u = 1000 then [(space5, [holder])] else [],
    scopeDirectory := fun a =>
      if a = holder then some ⟨[space5], [(space5, "wonderland")]⟩ else none,
    scopeAccounts := fun k a => k = (space5, "wonderland") ∧ a = holder,
    scopeCounts := fun k => if k = (space5, "wonderland") then some 1 else none}

def removalDirectory : Rekey.Directory.State :=
  {emptyRemoval.dir with
    bindings := removalBindings, accounts := fun a => a = alice || a = holder,
    uaidAccounts := fun u => if u = 1000 then some holder else none, boundKeys := [1000],
    manifests := [(1000, [(space5, holderManifest)])], time := 10000, slotLength := 1000}

/-- The pinned fee and staking accounts of both policy cuts are other accounts. -/
def feeCut : AccountRemoval.Cut :=
  ⟨some ⟨⟨91⟩, ⟨92⟩, []⟩, some ⟨⟨93⟩, ⟨94⟩, "stake"⟩, none, none⟩

def holderTrigger : Trigger.Action := ⟨holder, .ivm 8, .absent, .data, 0⟩

def removalTriggers : Trigger.State :=
  {emptyRemoval.triggers with
    height := 5, committedHashes := [1],
    ids := fun id => if id = 4 then some .data else none,
    rows := fun k id => if k = .data ∧ id = 4 then some holderTrigger else none,
    active := fun k id => k = .data ∧ id = 4,
    contracts := fun h => if h = 8 then some (3, 4, 1) else none}

def holderNft : LifecycleDomainObjects.Nft := ⟨wonderland, "cat"⟩

def removalObjects : LifecycleDomainObjects.State :=
  {emptyRemoval.objects with
    nfts := fun n => if n = holderNft then some (holder, "content") else none, nftKeys := [holderNft],
    ownerNfts := fun a n => a = holder ∧ n = holderNft,
    domainNfts := fun d n => d = wonderland ∧ n = holderNft}

/-- Account-scoped permissions name their account by its number. -/
def removalRights : AccountRemovalRights.Decoders :=
  {emptyRemoval.rights with accountField := fun _ p => p.scope.head?.map AccountId.mk}

def removalState : AccountRemoval.State :=
  {emptyRemoval with
    context := ⟨5, 3, none⟩, voted := ⟨some [], 0, ⟨7⟩⟩, kagemushaKey := fun a => some a.id,
    dir := removalDirectory,
    economic := EconomicRetention.vacant,
    references := {emptyRemoval.references with monetary := ⟨"header", none, feeCut, feeCut⟩},
    details := fun a => if a = holder then some ⟨holder, [("note", "merchant")], some 1000, [55]⟩ else none,
    quantity := retireState, triggers := removalTriggers, baselineKeys := [4],
    objects := removalObjects, rights := removalRights,
    sequence := fun a => if a = holder then some 3 else none,
    opaqueUaid := fun k => if k = 55 then some 1000 else none}

def removeHolder : Perm := AccountRemoval.token holder

def removalAuthz : Authz :=
  ⟨fun a => if a = alice then [removeHolder] else if a = holder then [⟨"CanReadAccountData", [1]⟩] else [],
   fun a => if a = holder then [⟨1⟩] else [], fun r => if r = ⟨1⟩ then some [] else none⟩

def removalWorld : World AccountRemoval.State := ⟨retireLedger, removalAuthz, removalState⟩

theorem unregister_account_succeeds :
    (AccountRemoval.exec alice holder).succeeds removalWorld = true := by decide +kernel

def accountRemoved (v : World AccountRemoval.State) : Bool :=
  let b := v.fam.dir.bindings
  !v.ledger.account holder && v.ledger.account alice && (v.ledger.bal goldKey).isNone &&
    v.ledger.supply gold == 0 && (v.ledger.spec gold).isSome && (v.fam.details holder).isNone &&
    (b.owner holderLabel).isNone && (b.history holderLabel).isNone && (b.primaryLabel holder).isNone &&
    (b.scopeCounts (space5, "wonderland")).isNone && (b.uaidSpaces 1000).isEmpty &&
    (v.fam.dir.uaidAccounts 1000).isNone && (v.fam.opaqueUaid 55).isNone &&
    (v.fam.objects.nfts holderNft).isNone && (v.fam.triggers.rows .data 4).isNone &&
    (v.fam.triggers.contracts 8).isNone && (v.fam.sequence holder).isNone &&
    (v.authz.direct holder).isEmpty && (v.authz.roles holder).isEmpty &&
    !v.authz.holds alice removeHolder

theorem unregister_account_effect :
    (match (AccountRemoval.exec alice holder).run removalWorld with
      | .ok ((), v) => accountRemoved v | .error _ => false) = true := by decide +kernel

witness "iroha.unregister" / "Account" := unregister_account_succeeds

end Iroha.Isi.Witness.Registry
