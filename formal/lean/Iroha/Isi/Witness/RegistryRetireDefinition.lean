import Iroha.Isi.Witness.RegistryRetireBase
import Iroha.Isi.Registry.LifecycleDefinitionCatalog

/-! Success witness of `Unregister<AssetDefinition>`: alice, the owner, retires gold while bob
still holds the complete supply. The second theorem shows the effect: the balance and the supply
are destroyed, the definition is gone and alice's mint permission is revoked. -/

namespace Iroha.Isi.Witness.Registry
open Iroha Iroha.Isi.Registry

theorem unregister_definition_succeeds :
    (LifecycleUnregisterDefinition.completed alice gold).succeeds retireWorld = true := by
  decide +kernel

/-- Even the definition owner cannot retire a producer finance holding. -/
example :
    let held := {retireState with producerCustody := fun a => a == holder}
    (LifecycleUnregisterDefinition.completed alice gold).succeeds
      {retireWorld with fam := held} = false := by decide +kernel

def definitionRetired (v : World LifecycleRetirement.State) : Bool :=
  (v.ledger.spec gold).isNone && (v.ledger.bal goldKey).isNone && v.ledger.supply gold == 0 &&
    (v.fam.rows gold).isNone && v.fam.keys.isEmpty && (v.fam.count gold).isNone &&
    !v.fam.holder gold holder && !v.fam.byDomain wonderland gold && !v.authz.holds alice mintGold

theorem unregister_definition_effect :
    (match (LifecycleUnregisterDefinition.completed alice gold).run retireWorld with
      | .ok ((), v) => definitionRetired v | .error _ => false) = true := by decide +kernel

witness "iroha.unregister" / "AssetDefinition" := unregister_definition_succeeds

end Iroha.Isi.Witness.Registry
