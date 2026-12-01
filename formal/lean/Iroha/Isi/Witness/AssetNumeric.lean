import Iroha.Isi.Witness.AssetNumBase

/-! Success witnesses of the numeric asset instructions: alice (owner of definition 10, holding
100 units) transfers 5 units to bob, mints 5 units to bob, and burns 5 units of her own. -/

namespace Iroha.Isi.Witness.Asset
open Iroha Iroha.Isi.Asset Iroha.Isi.Asset.Numeric

def units5 : Nat := 5 * 10 ^ 28
def aliceKey : AssetKey := ⟨alice, def1, .global⟩
def bobKey : AssetKey := ⟨bob, def1, .global⟩

theorem transfer_succeeds : (Transfer.exec alice aliceKey bob units5).succeeds numWorld = true := by
  decide +kernel

theorem mint_succeeds : (Mint.exec alice bobKey units5).succeeds numWorld = true := by
  decide +kernel

theorem burn_succeeds : (Burn.exec alice aliceKey units5).succeeds numWorld = true := by
  decide +kernel

witness "iroha.transfer" / "Asset" := transfer_succeeds
witness "iroha.mint" / "Asset" := mint_succeeds
witness "iroha.burn" / "Asset" := burn_succeeds

end Iroha.Isi.Witness.Asset
