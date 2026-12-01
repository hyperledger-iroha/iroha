import Iroha.Isi.Witness.AssetNumeric
import Iroha.Isi.Asset.BatchAtomic
import Iroha.Isi.Asset.BatchIndependent

/-! Success witnesses of the two transfer-batch modes: a single leg moving 5 units from alice to
bob (atomic), and two successful legs (independent; every leg is recorded with status `none`). -/

namespace Iroha.Isi.Witness.Asset
open Iroha Iroha.Isi.Asset

def batchWorld : World Batch.State := ⟨ledger0, emptyAuthz, ⟨num0, fun _ => []⟩⟩

def leg1 : Batch.Entry := ⟨"leg-1", def1, alice, bob, numericUnits5⟩
def leg2 : Batch.Entry := ⟨"leg-2", def1, alice, bob, 2 * 10 ^ 28⟩

theorem atomic_batch_succeeds : (Batch.Atomic.exec alice [leg1, leg2]).succeeds batchWorld = true := by
  decide +kernel

theorem independent_batch_succeeds :
    (Batch.Independent.exec alice [leg1, leg2]).succeeds batchWorld = true := by
  decide +kernel

witness "iroha.transfer_batch" / "Atomic" := atomic_batch_succeeds
witness "iroha.transfer_batch" / "Independent" := independent_batch_succeeds

end Iroha.Isi.Witness.Asset
