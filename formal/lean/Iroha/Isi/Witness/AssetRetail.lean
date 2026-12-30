import Iroha.Isi.Witness.RegistryBase
import Iroha.Isi.Witness.AssetBase
import Iroha.Isi.Asset.RetailDayActivation

/-! Success witness of retail DAY activation: the policy and marker are encoded, the definition is
registered through the ordinary handler in the partitioned domain `wonderland@dsp` (data space 5),
both issuers exist and the definition is not retained anywhere. -/

namespace Iroha.Isi.Witness.Asset
open Iroha Iroha.Isi.Asset Iroha.Isi.Asset.RetailDay Iroha.Isi.Asset.RetailDay.Activate
open Iroha.Isi.Registry.LifecycleDefinition

def goldDay : AssetDefId := ⟨30⟩

/-- Two existing accounts, no assets. -/
def twoAccounts : Ledger := {ledger0 with spec := fun _ => none, bal := fun _ => none}

def dayRegistry : Iroha.Isi.Registry.LifecycleDefinition.State :=
  {Iroha.Isi.Witness.Registry.defState with
    geometry := {Iroha.Isi.Witness.Registry.geometry0 with txRoute := some 5, worldRoute := some 5}
    domains := fun d => if d = ("wonderland", "dsp") then some alice else none}

def dayTables : Tables :=
  ⟨some ⟨5⟩, some ⟨5⟩, fun _ => none, fun _ => false, fun _ => none, 5, fun _ => .absent, [],
    fun _ => true, fun _ => 0, fun _ _ => false⟩

def dayWorld : World (RetailDay.State Iroha.Isi.Registry.LifecycleDefinition.State) :=
  ⟨twoAccounts, emptyAuthz, ⟨dayTables, dayRegistry⟩⟩

def dayInput : Input :=
  ⟨goldDay, "Digital Yen", none, none, ⟨some 2⟩, 0, none, [], true, some ("wonderland", "dsp")⟩

def dayPolicy : Policy :=
  ⟨goldDay, ⟨5⟩, 1, 1000 * 10 ^ 28, alice, 0, alice, bob, []⟩

def dayMarker : Marker := ⟨goldDay, ⟨5⟩, 0, 10, 86400000⟩

theorem name_no_hash : "Digital Yen".contains '#' = false := by simp
theorem name_no_at : "Digital Yen".contains '@' = false := by simp

theorem ok_of_beq (x : Except Err Marker) (m : Marker)
    (h : (match x with | .ok y => y == m | .error _ => false) = true) : x = .ok m := by
  cases x <;> simp_all

theorem retail_activate_succeeds :
    ∃ w', (Activate.exec alice dayInput dayPolicy).run dayWorld = .ok ((), w') := by
  refine ⟨_, (Activate.exec_ok_iff ..).mpr ⟨dayMarker, ?_, ?_, rfl⟩⟩
  · exact ok_of_beq _ _ (by decide +kernel)
  · simp only [canRegister, guards, storageGuards, bindGuards, base, dayInput, human, name_no_hash, name_no_at]
    decide +kernel

witness "iroha.asset.retail_day.activate.v1" := retail_activate_succeeds

end Iroha.Isi.Witness.Asset
