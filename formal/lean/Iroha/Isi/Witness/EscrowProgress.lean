import Iroha.Isi.Witness.EscrowBase

/-! Success witnesses of the marketplace progress instructions: a buyer accepts the open offer, marks
the payment as sent, and either party opens a dispute. -/

namespace Iroha.Isi.Witness.Escrow
open Iroha.Isi.Custody Iroha.Isi.Custody.Escrow

theorem accept_succeeds : (accept 7 buyer).succeeds (worldOf row) = true := by decide +kernel
witness "iroha.instruction.v1::escrow::AcceptAssetEscrow" := accept_succeeds

def acceptedRow : Row := {row with buyer := some buyer, status := .accepted, accepted := some 90}

theorem mark_succeeds : (mark 7 buyer).succeeds (worldOf acceptedRow) = true := by decide +kernel
witness "iroha.instruction.v1::escrow::MarkEscrowPaymentSent" := mark_succeeds

theorem dispute_succeeds : (dispute [5, 6] 7 seller).succeeds (worldOf acceptedRow) = true := by
  decide +kernel
witness "iroha.instruction.v1::escrow::OpenEscrowDispute" := dispute_succeeds

end Iroha.Isi.Witness.Escrow
