import Iroha.Isi.Witness.SorafsPinCustodyBase
import Iroha.Isi.SorafsPin.DisputeReach

/-! Success witnesses of the capacity dispute instructions: the recorder files a dispute about a
declared provider (for an existing order) and then resolves it. -/

namespace Iroha.Isi.Witness.SorafsPin.Dispute
open Iroha Iroha.Isi.SorafsPin Iroha.Isi.SorafsPin.Dispute Iroha.Isi.Witness.SorafsPin.Custody

def recorder : AccountId := ⟨3⟩
def owner : AccountId := ⟨20⟩

/-- Time 5000 s; provider 5 is declared and owned by an existing account; order 9 exists; the
recording policy is active. -/
def state0 : State where
  nowMs := 5000000
  declared := fun p => p = 5
  owners := fun p => if p = 5 then some owner else none
  orders := fun o => o = 9
  policy := some ⟨3, recorder, 1000⟩
  disputes := fun _ => none
  opened := fun _ => none
  terminal := fun _ => none
  sequence := 0

def authz : Authz where
  direct := fun a => if a = recorder then [filePerm, resolvePerm] else []
  roles := fun _ => []
  rolePerms := fun _ => none

def ledger : Ledger := { emptyLedger with account := fun a => a = owner }

def world0 : World State := ⟨ledger, authz, state0⟩

def env : Env := ⟨fun _ => true, fun _ => true⟩

def payload : Payload := ⟨600, 5, 8, some 9, 2, 5000, 700, 0, true⟩
def claim : Claim := ⟨600, 5, 8, some 9⟩

theorem register_succeeds : (Register.exec env recorder payload claim).succeeds world0 = true := by
  decide +kernel

witness "iroha.instruction.v1::sorafs::RegisterCapacityDispute" := register_succeeds

def decision : Decision := ⟨600, 3, 1, 1, 2, true⟩

theorem resolve_succeeds :
    (Resolve.exec env recorder decision).succeeds (adv (Register.exec env recorder payload claim) world0)
      = true := by
  decide +kernel

witness "iroha.instruction.v1::sorafs::ResolveSorafsCapacityDispute" := resolve_succeeds

end Iroha.Isi.Witness.SorafsPin.Dispute
