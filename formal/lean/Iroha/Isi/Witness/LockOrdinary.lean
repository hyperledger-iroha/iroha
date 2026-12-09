import Iroha.Isi.Witness.LockBase

/-! Success witnesses of the four ordinary asset-lock instructions: open, draw down, cancel and
expire. Lock 7 holds one unit; the draw-down and expiry move it out of custody. -/

namespace Iroha.Isi.Witness.Lock
open Iroha.Isi.Custody Iroha.Isi.Custody.Locks Iroha.Isi.Custody.Locks.Native
open Iroha.Isi.Witness.Escrow

def args : OpenArgs := ⟨8, ⟨0⟩, buyer, 1, none, some 50, []⟩

theorem open_succeeds : (OrdinaryOpen.exec seller args).succeeds (worldOf lock sellerLedger) = true := by
  decide +kernel
witness "iroha.instruction.v1::escrow::OpenAssetLock" := open_succeeds

/-- The beneficiary draws the single remaining unit. -/
theorem drawdown_succeeds : (OrdinaryDrawdown.exec buyer 7 1 1).succeeds (worldOf lock) = true := by
  decide +kernel
witness "iroha.instruction.v1::escrow::DrawdownAssetLock" := drawdown_succeeds

theorem cancel_succeeds : (OrdinaryCancel.exec seller 7 1).succeeds (worldOf lock) = true := by
  decide +kernel
witness "iroha.instruction.v1::escrow::CancelAssetLock" := cancel_succeeds

theorem expire_succeeds : (OrdinaryExpire.exec ⟨9⟩ 7).succeeds (worldOf lock) = true := by
  decide +kernel
witness "iroha.instruction.v1::escrow::ExpireAssetLock" := expire_succeeds

end Iroha.Isi.Witness.Lock
