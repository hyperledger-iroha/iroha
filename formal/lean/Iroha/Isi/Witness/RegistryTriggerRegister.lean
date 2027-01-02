import Iroha.Isi.Witness.RegistryBase
import Iroha.Isi.Registry.TriggerRegistration

/-! Success witness of baseline trigger registration: alice registers a pipeline trigger (a
one-shot transaction-approved hook with one ordinary instruction) for herself; the deferred-consent
service is not selected, so no capture is recorded, and the output policy has room for the
terminal rows. -/

namespace Iroha.Isi.Witness.Registry
open Iroha Iroha.Isi.Registry Iroha.Isi.Registry.TriggerRegistration

def selection0 : DeferredCapture.Selection := ⟨0, 0, 0, [], [], [], [], []⟩
def regCodec : Codec :=
  ⟨fun _ => none, fun _ => none, fun _ => none, fun _ => "acct", fun _ => none, fun n => n, fun n => n,
   fun _ => none, fun _ => some 1, some (10, 10, 10)⟩
def regState : TriggerRegistration.State :=
  { consentContext := ⟨selection0, selection0, [], 5, fun _ => some [], 0, ⟨7, 2, 3⟩⟩,
    createdMs := 100, depth := 0,
    metadataBound := none, cadence := 1, cycleBound := 1000,
    output := ⟨10, 1, 10, 1, 100, 1000, 2000⟩, registrars := .absent, ironwoodGroups := [], codec := regCodec,
    proposals := [], instances := fun _ => none, domain := fun _ => none, definition := fun _ => none,
    nft := fun _ => none, rwa := fun _ => none, ids := fun _ => none, rows := fun _ => {},
    c10 := fun _ => none, candidates := {}, active := fun _ _ => false, postings := fun _ _ => false,
    generation := 0, generations := fun _ => none, eligibility := fun _ => none, blobs := fun _ => none,
    consents := fun _ => none, permissions := ⟨fun _ => false, fun _ _ => none, fun _ => none⟩ }
def regWorld : World TriggerRegistration.State := ⟨aliceLedger, emptyAuthz, regState⟩
def newTrigger : Action :=
  ⟨4, alice, some 1, {}, none, .pipeline .txApproved, 0,
   .instructions (.cons .ordinary (some "w") 1 .nil .nil)⟩

theorem register_trigger_succeeds :
    (TriggerRegistration.register alice newTrigger).succeeds regWorld = true := by decide +kernel

/-- At height five a committed list admits only its accounts, also for a trigger of their own. The empty
list and an unreadable value admit nobody. -/
theorem register_trigger_list :
    let accepts := fun (p : TriggerPolicy.Registrars) =>
      (TriggerRegistration.register alice newTrigger).succeeds
        ⟨aliceLedger, emptyAuthz, {regState with registrars := p}⟩
    accepts (.listed [alice]) = true ∧ accepts (.listed [⟨99⟩]) = false ∧
    accepts (.listed []) = false ∧ accepts .unreadable = false := by decide +kernel

witness "iroha.register" / "Trigger" := register_trigger_succeeds

end Iroha.Isi.Witness.Registry
