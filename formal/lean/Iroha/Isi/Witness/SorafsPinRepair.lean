import Iroha.Isi.Witness.SorafsPinCustodyBase
import Iroha.Isi.SorafsPin.RepairCatalog

/-! Success witnesses of the repair ledger instructions: an auditor files a task, a worker claims
it, renews, completes, fails or escalates it, and the provider's owner appeals a slash. Each world
is reached by running the earlier instructions at a later time. -/

namespace Iroha.Isi.Witness.SorafsPin.Repair
open Iroha Iroha.Isi.SorafsPin Iroha.Isi.SorafsPin.Repair Iroha.Isi.Witness.SorafsPin.Custody

def auditor : AccountId := ⟨3⟩
def owner : AccountId := ⟨20⟩

def env : Env := ⟨fun _ => true, fun _ => true⟩

def state0 : State where
  nowMs := 1000000
  genesis := false
  tasks := []
  sources := fun _ => none
  status := none
  journal := 0
  owners := fun p => if p = 5 then some owner else none

def authz : Authz where
  direct := fun a => if a = auditor then [worker 5] else []
  roles := fun _ => []
  rolePerms := fun _ => none

def ledger : Ledger := { emptyLedger with account := fun a => a = auditor || a = owner }

def world0 : World State := ⟨ledger, authz, state0⟩

def at_ (ms : Nat) (w : World State) : World State := { w with fam := { w.fam with nowMs := ms } }

def report : Report := ⟨11, 21, auditor, 5, 31, 900, true⟩

theorem submit_succeeds : (Submit.exec env auditor 1 report).succeeds world0 = true := by decide +kernel

witness "iroha.instruction.v1::sorafs::SubmitSorafsRepairTask" := submit_succeeds

def world1 : World State := adv (Submit.exec env auditor 1 report) world0

def claimReq : Request := ⟨21, true, 1, 100, 1⟩

theorem claim_succeeds :
    (claim env 60000 auditor claimReq).succeeds (at_ 1010000 world1) = true := by decide +kernel

witness "iroha.instruction.v1::sorafs::ApplySorafsRepairTaskAction" / "Claim" := claim_succeeds

/-- Claimed at 1 010 000 ms: generation 1, lease until 1 070 000, task revision 2. -/
def world2 : World State := adv (claim env 60000 auditor claimReq) (at_ 1010000 world1)

def next (key : Nat) : Request := ⟨21, true, key, 100 + key, 2⟩

theorem renew_succeeds :
    (renew env 1 60000 auditor (next 2)).succeeds (at_ 1020000 world2) = true := by decide +kernel

witness "iroha.instruction.v1::sorafs::ApplySorafsRepairTaskAction" / "Renew" := renew_succeeds

theorem complete_succeeds :
    (complete env 1 77 auditor (next 3)).succeeds (at_ 1030000 world2) = true := by decide +kernel

witness "iroha.instruction.v1::sorafs::ApplySorafsRepairTaskAction" / "Complete" := complete_succeeds

theorem fail_succeeds :
    (failTask env 1 78 auditor (next 4)).succeeds (at_ 1030000 world2) = true := by decide +kernel

witness "iroha.instruction.v1::sorafs::ApplySorafsRepairTaskAction" / "Fail" := fail_succeeds

/-- A slash proposal for the same ticket, provider and manifest, dated inside the lease. -/
def proposal : Proposal := ⟨55, 21, 5, 31, auditor, false, 950, true⟩

theorem escalate_succeeds :
    (escalate env 1 proposal auditor (next 5)).succeeds (at_ 1030000 world2) = true := by decide +kernel

witness "iroha.instruction.v1::sorafs::ApplySorafsRepairTaskAction" / "Escalate" := escalate_succeeds

def world3 : World State := adv (escalate env 1 proposal auditor (next 5)) (at_ 1030000 world2)

theorem appeal_succeeds :
    (Appeal.exec env owner ⟨21, true, 9, 109, 3⟩ 5 ⟨8, true⟩).succeeds (at_ 1040000 world3) = true := by
  decide +kernel

witness "iroha.instruction.v1::sorafs::SubmitSorafsRepairAppeal" := appeal_succeeds

end Iroha.Isi.Witness.SorafsPin.Repair
