import Iroha.Isi.Witness.RegistryBase

/-! Success witnesses of asset-definition registration (ordinary in a domain, and direct in a
data space). -/

namespace Iroha.Isi.Witness.Registry
open Iroha Iroha.Isi.Registry.LifecycleDefinition

def gold : AssetDefId := ⟨20⟩

/-- A two-decimal asset definition in the domain `wonderland`. -/
def goldInput : Input :=
  ⟨gold, "Gold", some "Gold coin", none, ⟨some 2⟩, 0, none, [], false,
    some ("wonderland", "universal")⟩

/-- `String.contains` is well-founded and does not reduce in the kernel: the two name guards are
discharged by `simp`, the remaining guard lists are decided by the kernel. -/
theorem gold_no_hash : "Gold".contains '#' = false := by simp
theorem gold_no_at : "Gold".contains '@' = false := by simp

theorem register_definition_succeeds : ∃ w', (ordinary alice goldInput).run defWorld = .ok ((), w') := by
  refine ⟨_, (ordinary_ok ..).mpr ⟨?_, rfl⟩⟩
  simp only [accepted, before, human, goldInput, gold_no_hash, gold_no_at]
  decide +kernel

/-- A definition registered directly in data space 5 (no domain), partitioned. -/
def directInput : Input :=
  ⟨⟨21⟩, "Silver", none, none, ⟨some 2⟩, 0, none, [], true, none⟩

theorem silver_no_hash : "Silver".contains '#' = false := by simp
theorem silver_no_at : "Silver".contains '@' = false := by simp

theorem register_direct_succeeds : ∃ w', (direct alice directInput 5).run directWorld = .ok ((), w') := by
  refine ⟨_, (direct_ok ..).mpr ⟨?_, rfl⟩⟩
  simp only [accepted, before, human, directInput, silver_no_hash, silver_no_at]
  decide +kernel

witness "iroha.register" / "AssetDefinition" := register_definition_succeeds
witness "iroha.asset_definition.dataspace.register.v1" := register_direct_succeeds

end Iroha.Isi.Witness.Registry
