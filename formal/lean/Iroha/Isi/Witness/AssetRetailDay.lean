import Iroha.Isi.Witness.AssetRetailDayBase

/-! Success witnesses of the four retail DAY monetary movements (world in `AssetRetailDayBase`):
mint and burn act on the reserve, credit moves reserve funds to carol, defund moves them back;
every operation uses a fresh digest. -/

namespace Iroha.Isi.Witness.Asset
open Iroha Iroha.Isi.Asset Iroha.Isi.Asset.RetailDay

theorem retail_mint_succeeds :
    (MintToReserve.run alice dayDef none units5 101).succeeds dWorld = true := by decide +kernel

theorem retail_burn_succeeds :
    (BurnReserve.run alice dayDef none units5 102).succeeds dWorld = true := by decide +kernel

theorem retail_credit_succeeds :
    (CreditRetail.run bob dayDef (some carol) units5 103).succeeds dWorld = true := by decide +kernel

theorem retail_defund_succeeds :
    (DefundRetail.run carol dayDef (some carol) units5 104).succeeds dWorld = true := by decide +kernel

witness "iroha.asset.retail_day.monetary_movement.v1" / "MintToReserve" := retail_mint_succeeds
witness "iroha.asset.retail_day.monetary_movement.v1" / "BurnReserve" := retail_burn_succeeds
witness "iroha.asset.retail_day.monetary_movement.v1" / "CreditRetail" := retail_credit_succeeds
witness "iroha.asset.retail_day.monetary_movement.v1" / "DefundRetail" := retail_defund_succeeds

end Iroha.Isi.Witness.Asset
