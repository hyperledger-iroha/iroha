import Iroha.Isi.Witness.AssetFiObsBase

/-! Success witness of the linked-FI transfer: alice (the wallet owner, acting directly) moves 5
units of definition 10 to the linked FI bob under the eligibility, attestation, binding, policy and
link rows of the observation world; the receipt is recorded in the same step. -/

namespace Iroha.Isi.Witness.Asset
open Iroha Iroha.Isi.Asset Iroha.Isi.Asset.Fi

def fiTransferObs : Fi.Observation :=
  {obs with
    receipts := fun _ => none,
    purposeEncodes := fun _ _ _ => true, policyFrameSize := fun _ => some 8,
    policyHash := fun _ => some 21, offRampFrameSize := fun _ => some 8}

def fiTransferWorld : World Numeric.State :=
  ⟨ledger0, emptyAuthz, {num0 with fi := fiTransferObs}⟩

def fiOfframp : Offramp := ⟨def1, alice, 5 * 10 ^ 28, 1, 1⟩

theorem fi_link_transfer_succeeds :
    (Transfer.exec alice fiOfframp none).succeeds fiTransferWorld = true := by decide +kernel

witness "iroha.asset.fi.link.transfer.v1" := fi_link_transfer_succeeds

end Iroha.Isi.Witness.Asset
