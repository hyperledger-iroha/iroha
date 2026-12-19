import Iroha.Isi.Witness.AssetFiObsBase

/-! Success witnesses of the FI observation instructions (world in `AssetFiObsBase`). -/

namespace Iroha.Isi.Witness.Asset
open Iroha Iroha.Isi.Asset Iroha.Isi.Asset.Fi

theorem context_approval_succeeds :
    (assertApproval alice oLink 1 oCurrent).succeeds obsWorld = true := by decide +kernel

theorem context_transfer_succeeds :
    (assertTransfer alice oOff bob 5 1 1 oCurrent).succeeds obsWorld = true := by decide +kernel

theorem history_succeeds :
    (assertHistory alice ⟨(def1, alice, 7, 0), oFloor, 3, 33⟩).succeeds obsWorld = true := by
  decide +kernel

/-- One escrow record of definition 10 is counted by the new completeness anchor. -/
theorem escrow_scope_succeeds :
    (initializeScope alice (def1, 3) 0).succeeds ⟨ledger0, emptyAuthz, obs.toState⟩ = true := by decide +kernel

witness "iroha.asset.fi.context.assert.v1" / "LinkApproval" := context_approval_succeeds
witness "iroha.asset.fi.context.assert.v1" / "Transfer" := context_transfer_succeeds
witness "iroha.asset.fi.transfer_receipt.assert.v1" := history_succeeds
witness "iroha.asset.escrow.read_scope.initialize.v1" := escrow_scope_succeeds

end Iroha.Isi.Witness.Asset
