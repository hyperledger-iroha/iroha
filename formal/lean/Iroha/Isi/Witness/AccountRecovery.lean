import Iroha.Isi.Witness.AccountRecoveryBase
import Iroha.Isi.Account.RecoveryPolicy
import Iroha.Isi.Account.RecoveryVotes

/-! Success witnesses of the recovery policy, proposal, approval and cancellation instructions
(world in `AccountRecoveryBase`). Alice installs and clears her policy; she proposes the
candidate account 9 (generation 1); the guardian bob approves the pending request; alice cancels
it. -/

namespace Iroha.Isi.Witness.Account
open Iroha Iroha.Isi.Account.Recovery

def candidate : AccountId := ⟨9⟩

def pendingRequest : Request :=
  ⟨aliceName, 1, alice, candidate, fun _ => false, fun _ => false, [], alice, 3610, .pending⟩

def withPolicy : World Iroha.Isi.Account.Recovery.State :=
  {recoveryWorld with fam := {recoveryState with
    policies := fun n => if n = aliceName then some guardianPolicy else none}}

def withRequest : World Iroha.Isi.Account.Recovery.State :=
  {withPolicy with fam := {withPolicy.fam with
    requests := fun n => if n = aliceName then some pendingRequest else none}}

theorem set_recovery_policy_succeeds :
    (Set.exec alice alice guardianPolicy).succeeds recoveryWorld = true := by decide +kernel
theorem clear_recovery_policy_succeeds :
    (Clear.exec alice alice).succeeds withPolicy = true := by decide +kernel
theorem propose_recovery_succeeds :
    (Propose.exec alice aliceName candidate 1).succeeds withPolicy = true := by decide +kernel
theorem approve_recovery_succeeds :
    (Approve.exec bob aliceName 1).succeeds withRequest = true := by decide +kernel
theorem cancel_recovery_succeeds :
    (Cancel.exec alice aliceName 1).succeeds withRequest = true := by decide +kernel

witness "iroha.account.recovery.policy.set" := set_recovery_policy_succeeds
witness "iroha.account.recovery.policy.clear" := clear_recovery_policy_succeeds
witness "iroha.account.recovery.propose" := propose_recovery_succeeds
witness "iroha.account.recovery.approve" := approve_recovery_succeeds
witness "iroha.account.recovery.cancel" := cancel_recovery_succeeds

end Iroha.Isi.Witness.Account
