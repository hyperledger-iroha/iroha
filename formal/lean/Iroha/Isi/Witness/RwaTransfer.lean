import Iroha.Isi.Witness.Rwa
import Iroha.Isi.Witness.NumericBase
import Iroha.Isi.Finance.RwaMovement

/-! Success witnesses of the two RWA transfer instructions on the lot table of `Witness.Rwa` plus the
shared numeric asset state (block time 9). Every account exists, so the receiving account is
admitted without fee. The owner splits 3 of its 10 units (4 are held, 6 available) to account 4;
the controller of a lot with the force-transfer control moves 3 units the same way. -/

namespace Iroha.Isi.Witness.Rwa
open Iroha.Isi.Finance.Rwa

def dest : AccountId := ⟨4⟩
def split3 : Split.Args := ⟨lotId, dest, q3⟩

def lotWorld (t : Tables) : World State :=
  ⟨world.ledger, world.authz, ⟨t, Witness.numericAt 9⟩⟩

theorem transfer_succeeds :
    (Transfer.exec owner owner split3).succeeds (lotWorld tables) = true := by decide +kernel
witness "iroha.rwa" / "Transfer" := transfer_succeeds

def forcible : Tables :=
  {tables with rows := fun i =>
    if i = lotId then some {lot with controls := {allControls with forceTransfer := true}} else none}

theorem forceTransfer_succeeds :
    (ForceTransfer.exec ctrl split3).succeeds (lotWorld forcible) = true := by decide +kernel
witness "iroha.rwa" / "ForceTransfer" := forceTransfer_succeeds

end Iroha.Isi.Witness.Rwa
