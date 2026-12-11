import Iroha.Isi.Witness.RegistryBase
import Iroha.Isi.Registry.TriggerRemoval

/-! Success witness of trigger removal: alice owns the data trigger 4 (an IVM action over blob 8,
referenced once) and removes it after genesis (height 5); her permissions scoped to the trigger
are cleaned up. -/

namespace Iroha.Isi.Witness.Registry
open Iroha Iroha.Isi.Registry.Trigger

def trigAction4 : Action := ⟨alice, .ivm 8, .absent, .data, 0⟩

def triggerRemovalState : Iroha.Isi.Registry.Trigger.State :=
  ⟨5, [1], [], fun id => if id = 4 then some .data else none,
   fun k id => if k = .data ∧ id = 4 then some trigAction4 else none, fun _ _ => true,
   fun _ => none, fun h => if h = 8 then some (3, 4, 1) else none, fun _ => none, fun _ => none,
   fun _ => none, fun _ => none, false, none, 0, fun _ => none,
   ⟨fun _ => false, fun _ _ => none, fun _ => none⟩⟩

def triggerRemovalWorld : World Iroha.Isi.Registry.Trigger.State :=
  ⟨aliceLedger, {emptyAuthz with direct := fun a => if a = alice then [⟨"CanExecuteTrigger", [4]⟩] else []},
   triggerRemovalState⟩

theorem unregister_trigger_succeeds : (unregister alice 4).succeeds triggerRemovalWorld = true := by
  decide +kernel

witness "iroha.unregister" / "Trigger" := unregister_trigger_succeeds

end Iroha.Isi.Witness.Registry
