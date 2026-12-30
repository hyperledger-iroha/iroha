import Iroha.Isi.Witness.RegistryRetireBase
import Iroha.Isi.Registry.LifecycleDomainCatalog

/-! Success witness of `Unregister<Domain>`: alice retires the domain `wonderland`, which still
contains a held asset definition (gold), an NFT, an endorsement and one account label. The second
theorem shows the effects. -/

namespace Iroha.Isi.Witness.Registry
open Iroha Iroha.Isi.Registry

def emptyDomain : LifecycleUnregisterDomain.State := by fill_state

/-- The additional label `bob@wonderland.universal` of the surviving account (no primary label). -/
def bobLabel : LifecycleDomainLabels.Label := ⟨"bob", 0, some "wonderland"⟩

def domainLabels : LifecycleDomainLabels.State :=
  {emptyDomain.world.labels with
    domains := fun d => if d = wonderland then some ⟨alice, [], ""⟩ else none,
    byOwner := fun a d => a = alice ∧ d = wonderland,
    accounts := fun a => if a = holder then some ⟨none, none, ""⟩ else none,
    aliases := fun k => if k = bobLabel then some holder else none,
    reverse := fun a => if a = holder then some [bobLabel] else none,
    scope := fun a => if a = holder then some ⟨[0], [(0, "wonderland")]⟩ else none,
    members := fun k => if k = (0, "wonderland") then [holder] else [],
    counts := fun k => if k = (0, "wonderland") then some 1 else none,
    spaceName := fun n => if n = 0 then some "universal" else none,
    spaceId := fun s => if s = "universal" then some 0 else none,
    nameCodec := some, dnsCodec := some}

def catNft : LifecycleDomainObjects.Nft := ⟨wonderland, "cat"⟩

def domainObjects : LifecycleDomainObjects.State :=
  {emptyDomain.world.objects with
    decode := fun p => if p = mintGold then some (.defn gold) else none,
    policies := fun d => if d = wonderland then some "committee" else none,
    byDomain := fun d => if d = wonderland then some [70] else none,
    endorsements := fun h => if h = 70 then some (wonderland, "endorsement") else none,
    endorsementKeys := [70],
    nfts := fun n => if n = catNft then some (alice, "content") else none, nftKeys := [catNft],
    ownerNfts := fun a n => a = alice ∧ n = catNft, domainNfts := fun d n => d = wonderland ∧ n = catNft}

def retireDomainState : LifecycleUnregisterDomain.State :=
  {emptyDomain with
    world := ⟨retireState, domainObjects, domainLabels, ⟨[gold], [goldKey], [alice, holder], fun _ _ => false⟩⟩,
    accounts := {emptyDomain.accounts with
      worldSpaceName := domainLabels.spaceName, worldSpaceId := domainLabels.spaceId},
    bondEscrow := ⟨8⟩, slashReceiver := ⟨9⟩}

def retireDomainWorld : World LifecycleUnregisterDomain.State :=
  ⟨retireLedger, retireAuthz, retireDomainState⟩

theorem unregister_domain_succeeds :
    (LifecycleUnregisterDomain.completed alice wonderland).succeeds retireDomainWorld = true := by
  decide +kernel

def domainRetired (v : World LifecycleUnregisterDomain.State) : Bool :=
  let s := v.fam.world
  (v.ledger.spec gold).isNone && (v.ledger.bal goldKey).isNone && v.ledger.supply gold == 0 &&
    v.ledger.account holder && (s.labels.domains wonderland).isNone &&
    (s.labels.aliases bobLabel).isNone && (s.labels.members (0, "wonderland")).isEmpty &&
    (s.objects.nfts catNft).isNone && (s.objects.endorsements 70).isNone &&
    (s.objects.policies wonderland).isNone && !v.authz.holds alice mintGold

theorem unregister_domain_effect :
    (match (LifecycleUnregisterDomain.completed alice wonderland).run retireDomainWorld with
      | .ok ((), v) => domainRetired v | .error _ => false) = true := by decide +kernel

witness "iroha.unregister" / "Domain" := unregister_domain_succeeds

end Iroha.Isi.Witness.Registry
