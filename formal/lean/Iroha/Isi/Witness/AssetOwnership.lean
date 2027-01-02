import Iroha.Isi.Witness.AssetNumBase
import Iroha.Isi.Asset.Metadata
import Iroha.Isi.Asset.Ownership
import Iroha.Isi.Asset.OwnershipNftFee
import Iroha.Isi.Asset.OwnershipTrigger

/-! Success witnesses of the ownership transfers (domain, asset definition, NFT), the numeric
asset metadata setters and the trigger repetition mint/burn. -/

namespace Iroha.Isi.Witness.Asset
open Iroha Iroha.Isi.Asset

/-! ### Domain and definition ownership -/

def owners0 : Ownership.State :=
  ⟨⟨fun k => if k = 3 then some alice else none, fun a k => a == alice && k == 3⟩,
   ⟨fun d => if d = def1 then some alice else none, fun a d => a == alice && d == def1⟩,
   fun _ => none, none⟩

def ownerWorld : World Ownership.State := ⟨ledger0, emptyAuthz, owners0⟩

theorem definition_transfer_succeeds :
    (Ownership.Definition.exec alice alice bob def1).succeeds ownerWorld = true := by decide +kernel

theorem domain_transfer_succeeds :
    (Ownership.Domain.exec alice alice bob 3).succeeds ownerWorld = true := by decide +kernel

witness "iroha.transfer" / "AssetDefinition" := definition_transfer_succeeds
witness "iroha.transfer" / "Domain" := domain_transfer_succeeds

/-! ### NFT transfer -/

def nftState : Ownership.Nft.State Numeric.State :=
  ⟨⟨fun k => if k = (3, 9) then some alice else none, fun _ _ => false⟩,
   fun _ => false, fun n => if n = 3 then some alice else none, fun _ => false, fun _ => false, num0⟩

def nftWorld : World (Ownership.Nft.State Numeric.State) := ⟨ledger0, emptyAuthz, nftState⟩

theorem nft_transfer_succeeds :
    (Ownership.Nft.Native.exec (3, 9) alice alice bob).succeeds nftWorld = true := by decide +kernel

witness "iroha.transfer" / "Nft" := nft_transfer_succeeds

/-! ### Asset metadata -/

def metaState : Metadata.State :=
  ⟨5, 3, fun d => if d = def1 then some alice else none,
   fun k => if k = ⟨alice, def1, .global⟩ then some [("note", "1")] else none, none, 2 ^ 64 - 1⟩

def metaWorld : World Metadata.State := ⟨ledger0, emptyAuthz, metaState⟩

theorem set_asset_key_value_succeeds :
    (Metadata.Set.exec alice ⟨alice, def1, .global⟩ "memo" "\"hello\"").succeeds metaWorld = true := by
  decide +kernel

theorem remove_asset_key_value_succeeds :
    (Metadata.Remove.exec alice ⟨alice, def1, .global⟩ "note").succeeds metaWorld = true := by
  decide +kernel

witness "iroha.instruction.v1::transparent::SetAssetKeyValue" := set_asset_key_value_succeeds
witness "iroha.instruction.v1::transparent::RemoveAssetKeyValue" := remove_asset_key_value_succeeds

/-! ### Trigger repetitions -/

open Repetitions in
def trigRow : Row :=
  ⟨.data, .exact, some 3, .bool true, alice, none, none⟩

open Repetitions in
def trigState : State :=
  ⟨5, [1], .absent, [], fun id => if id = 4 then some trigRow else none, fun _ => none, fun _ => none,
   fun _ => false, fun _ => none, fun _ _ => false, fun _ => none, 0, fun _ => none, fun _ => none,
   false, none, 0, fun _ => none, fun _ _ => none, fun _ => false⟩

def trigWorld : World Repetitions.State := ⟨ledger0, emptyAuthz, trigState⟩

theorem trigger_mint_succeeds : (Repetitions.Mint.exec alice 4 2).succeeds trigWorld = true := by
  decide +kernel

theorem trigger_burn_succeeds : (Repetitions.Burn.exec alice 4 1).succeeds trigWorld = true := by
  decide +kernel

/-- The owner mints repeats at height five only if a committed list names them. Burning stays open. -/
theorem trigger_repeats_list :
    let mints := fun (p : Registry.TriggerPolicy.Registrars) =>
      (Repetitions.Mint.exec alice 4 2).succeeds ⟨ledger0, emptyAuthz, {trigState with registrars := p}⟩
    let burns := fun (p : Registry.TriggerPolicy.Registrars) =>
      (Repetitions.Burn.exec alice 4 1).succeeds ⟨ledger0, emptyAuthz, {trigState with registrars := p}⟩
    mints (.listed [alice]) = true ∧ mints (.listed []) = false ∧ mints .unreadable = false ∧
    burns (.listed []) = true := by decide +kernel

witness "iroha.mint" / "TriggerRepetitions" := trigger_mint_succeeds
witness "iroha.burn" / "TriggerRepetitions" := trigger_burn_succeeds

end Iroha.Isi.Witness.Asset
