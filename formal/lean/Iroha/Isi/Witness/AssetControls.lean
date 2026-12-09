import Iroha.Isi.Witness.AssetBase

/-! Success witnesses of the four native transfer-control setters. Alice owns definition 10 and
acts on her own account; no retail wallet exists, so settlement is a no-op and the control record
is persisted. -/

namespace Iroha.Isi.Witness.Asset
open Iroha Iroha.Isi.Asset Iroha.Isi.Asset.Controls

/-- Block incoming transfers (revision 0 expected, incoming flag changes). -/
theorem availability_succeeds :
    (Availability.run 0 false true (some "audit") alice alice def1).succeeds maintWorld = true := by
  decide +kernel

/-- Blacklist the account. -/
theorem blacklist_succeeds : (Blacklist.run true alice alice def1).succeeds maintWorld = true := by
  decide +kernel

/-- A weekly cap of 50 units. -/
theorem limits_succeeds :
    (Limits.run [⟨.week, some 50⟩] alice alice def1).succeeds maintWorld = true := by
  decide +kernel

/-- A holding limit of 1000 units. -/
theorem holding_succeeds :
    (Holding.run (some (1000 * 10 ^ 28)) alice alice def1).succeeds maintWorld = true := by
  decide +kernel

witness "iroha.asset.transfer.availability.set" := availability_succeeds
witness "iroha.asset.transfer.blacklist.set" := blacklist_succeeds
witness "iroha.asset.transfer.control.set" := limits_succeeds
witness "iroha.asset.holding_limit.set" := holding_succeeds

end Iroha.Isi.Witness.Asset
