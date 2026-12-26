import Iroha.Core.Witness
import Iroha.Isi.Kernel

/-! Success witnesses of the kernel instructions. -/

namespace Iroha.Isi.Witness.Kernel
open Iroha.Isi.Kernel

/-- No asset, no account, no permission. -/
def emptyLedger : Ledger := ⟨fun _ => none, fun _ => none, fun _ => 0, fun _ => false⟩
def emptyAuthz : Authz := ⟨fun _ => [], fun _ => [], fun _ => none⟩

/-- The deferred fee assessment 7 is pending. -/
def pending : World State := ⟨emptyLedger, emptyAuthz, ⟨true, true, some 7⟩⟩

theorem log_succeeds : (Log.exec (.assessment 7)).succeeds pending = true := by decide +kernel

witness "iroha.log" := log_succeeds

end Iroha.Isi.Witness.Kernel
