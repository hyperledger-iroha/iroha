import Iroha.Isi.Witness.RegistryBase
import Iroha.Isi.Registry.MetadataObjects
import Iroha.Isi.Registry.MetadataTrigger

/-! Success witnesses of the metadata setters and removers of domains, asset definitions and
triggers. Alice owns domain 3, definition 20 and trigger 4 and acts as owner; the removers delete
the existing key `note`, the setters write the new key `memo`. -/

namespace Iroha.Isi.Witness.Registry
open Iroha Iroha.Isi.Registry.Metadata

def ctx0 : Context := ⟨5, 3, none⟩
def goldDef : AssetDefId := ⟨20⟩

/-- A ledger holding alice's account and the definition 20. -/
def defLedger : Ledger := {aliceLedger with spec := fun d => if d = goldDef then some ⟨some 2⟩ else none}

/-! ### Domains and definitions -/

def objState : Objects.State :=
  ⟨ctx0, fun d => if d = 3 then some alice else none, fun _ => alice,
   fun t k => if k = "note" then (match t with
      | .domain 3 => some "\"old\"" | .definition d => if d = goldDef then some "\"old\"" else none
      | _ => none) else none,
   fun _ => none⟩

def objWorld : World Objects.State := ⟨defLedger, emptyAuthz, objState⟩

theorem set_domain_succeeds :
    (Objects.SetDomain.run 3 alice "memo" "\"new\"").succeeds objWorld = true := by decide +kernel
theorem remove_domain_succeeds :
    (Objects.RemoveDomain.run 3 alice "note").succeeds objWorld = true := by decide +kernel
theorem set_definition_succeeds :
    (Objects.SetAssetDefinition.run goldDef alice "memo" "\"new\"").succeeds objWorld = true := by
  decide +kernel
theorem remove_definition_succeeds :
    (Objects.RemoveAssetDefinition.run goldDef alice "note").succeeds objWorld = true := by
  decide +kernel

witness "iroha.set_key_value" / "Domain" := set_domain_succeeds
witness "iroha.remove_key_value" / "Domain" := remove_domain_succeeds
witness "iroha.set_key_value" / "AssetDefinition" := set_definition_succeeds
witness "iroha.remove_key_value" / "AssetDefinition" := remove_definition_succeeds

/-! ### Triggers -/

def trigAction : Trigger.Action :=
  ⟨alice, fun k => if k = "note" then some "\"old\"" else none, none, some 3⟩

def trigState : Trigger.State :=
  ⟨ctx0, [], fun id => if id = 4 then some .data else none,
   fun e id => if e = .data ∧ id = 4 then some trigAction else none, fun _ => none,
   fun _ _ => true, 0, fun _ => none, false, fun _ => none, fun _ => none⟩

def trigWorld : World Trigger.State := ⟨aliceLedger, emptyAuthz, trigState⟩

theorem set_trigger_succeeds : (Trigger.Set.run alice 4 "memo" "\"new\"").succeeds trigWorld = true := by
  decide +kernel
theorem remove_trigger_succeeds : (Trigger.Remove.run alice 4 "note").succeeds trigWorld = true := by
  decide +kernel

witness "iroha.set_key_value" / "Trigger" := set_trigger_succeeds
witness "iroha.remove_key_value" / "Trigger" := remove_trigger_succeeds

end Iroha.Isi.Witness.Registry
