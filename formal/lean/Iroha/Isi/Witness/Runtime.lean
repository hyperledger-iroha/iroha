import Iroha.Core.Witness
import Iroha.Isi.Runtime.Keepalive

/-! Success witnesses of the runtime-lifecycle instructions: the shared empty ledger and permission
base, and the carrier instructions that need no further state. -/

namespace Iroha.Isi.Witness.Runtime
open Iroha.Isi.Runtime

/-- No asset, no account, no permission. -/
def emptyLedger : Ledger := ⟨fun _ => none, fun _ => none, fun _ => 0, fun _ => false⟩
def emptyAuthz : Authz := ⟨fun _ => [], fun _ => [], fun _ => none⟩

/-- Keepalive: a direct frame armed by the binding of the executing transaction. -/
def keepaliveWorld : World Keepalive.State :=
  ⟨emptyLedger, emptyAuthz,
    ⟨true, false, some ⟨none, 1, 2, 0, 3⟩, some 1, some 2, some 0, some 3⟩⟩

theorem keepalive_succeeds : (Keepalive.exec ⟨1⟩).succeeds keepaliveWorld = true := by
  decide +kernel

witness "iroha.chain.keepalive.v1" := keepalive_succeeds

end Iroha.Isi.Witness.Runtime
