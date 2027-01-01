import Iroha.Core.Witness
import Iroha.Isi.Governance.FeeProposals
import Iroha.Isi.Governance.HoldProposals
import Iroha.Isi.Governance.RuntimeProposals

/-! Success witnesses of the typed governance proposals: contracts, emergency holds, data triggers,
Parliament delegation, validation fees, runtime upgrades and direct SCCP enactment. Account 1 is a bonded citizen (60 of the
50 required) and the direct owner of contract 9, whose code 123 is live at revision 1. -/

namespace Iroha.Isi.Witness.GovernanceProposals
open Iroha Iroha.Isi.Governance Iroha.Isi.Governance.Proposal

def alice : AccountId := ⟨1⟩
def bob : AccountId := ⟨2⟩

/-- Fingerprint 4242 stands for every canonical encoding. -/
def codec : Codec := ⟨fun _ => 4242, fun _ => true⟩

def contract : Contract := ⟨true, bob, .account alice, none, false, some 123, 1, none⟩

def base {R : Type} (r : R) : State R where
  height := 100
  bondAmount := 50
  citizens := fun a => if a = alice then some 60 else none
  proposals := fun _ => none
  feeIndex := fun _ => false
  standalone := fun _ => false
  contracts := fun x => if x = 9 then some contract else none
  instances := fun x => if x = 9 then some 123 else none
  abiKnown := fun _ => true
  network := 1
  votingAsset := ⟨1⟩
  assets := fun _ => some ⟨true, some 2⟩
  xorAsset := fun d => decide (d = ⟨2⟩)
  stakingLane := fun l => l == 4
  fees := some (some ⟨some 777, none⟩)
  runtime := r

def authz : Authz :=
  ⟨fun a => if a = alice then [ProposeDeployContract.permission 10, canPropose] else [],
   fun _ => [], fun _ => none⟩

def mk {R : Type} (r : R) : World (State R) :=
  ⟨⟨fun _ => none, fun _ => none, fun _ => 0, fun _ => true⟩, authz, base r⟩

def w : World (State Unit) := mk ()

theorem deploy_succeeds :
    (ProposeDeployContract.exec codec alice ⟨10, 500, 1, 1, 8, true⟩).succeeds w = true := by
  decide +kernel
witness "iroha.instruction.v1::governance::ProposeDeployContract" := deploy_succeeds

/-- The owner proposes to deactivate the live code 123. -/
theorem lifecycle_succeeds :
    (ProposeContractLifecycleGovernance.exec codec alice ⟨alice, 9, 1, .deactivate 123 0⟩).succeeds w
      = true := by decide +kernel
witness "iroha.instruction.v1::governance::ProposeContractLifecycleGovernance" := lifecycle_succeeds

theorem hold_succeeds :
    (ProposeContractEmergencyHold.exec codec alice ⟨9, 1, 123, 5, 600, some 1⟩).succeeds w = true := by
  decide +kernel
witness "iroha.instruction.v1::governance::ProposeContractEmergencyHold" := hold_succeeds

/-- Account 2 holds no data-trigger permission, so granting it is a needed change. -/
theorem trigger_succeeds :
    (ProposeGlobalDataTriggerPermissionGovernance.exec codec alice bob true).succeeds w = true := by
  decide +kernel
witness "iroha.instruction.v1::governance::ProposeGlobalDataTriggerPermissionGovernance" :=
  trigger_succeeds

/-- The owner delegates contract 9 to Parliament. -/
theorem delegation_succeeds : (SetContractParliamentDelegation.exec alice 9 1 true).succeeds w = true := by
  decide +kernel
witness "iroha.instruction.v1::smart_contract_code::SetContractParliamentDelegation" := delegation_succeeds

/-- The first pricing policy: version 1, no predecessor, over the protected custody 777. -/
theorem feePolicy_succeeds :
    (ProposeValidationFeePolicy.exec codec alice
      ⟨true, 1, 1, none, 200, 2, ⟨3⟩, ⟨2⟩, bob, 777, 31⟩).succeeds w = true := by decide +kernel
witness "iroha.instruction.v1::governance::ProposeValidationFeePolicy" := feePolicy_succeeds

theorem feePayout_succeeds :
    (ProposeValidationFeePayoutLifecycle.exec codec alice
      ⟨true, true, ⟨3⟩, ⟨2⟩, 4, bob, bob, alice, 9, 123, 777, 32⟩).succeeds w = true := by
  decide +kernel

/-- The same proposal over a lane that no stake-elected committee owns is refused. -/
theorem feePayout_unowned_lane_refused :
    (ProposeValidationFeePayoutLifecycle.exec codec alice
      ⟨true, true, ⟨3⟩, ⟨2⟩, 5, bob, bob, alice, 9, 123, 777, 32⟩).succeeds w = false := by
  decide +kernel
witness "iroha.instruction.v1::governance::ProposeValidationFeePayoutLifecycle" := feePayout_succeeds

/-! ## Runtime upgrades -/

def changeSet : ChangeSet := ⟨some 55, 1, true, 200, false, [], []⟩

def rt : RT :=
  ⟨some (⟨10, 0⟩, ⟨20, 0⟩), some (some ([1, 2, 3], 2)), fun _ => false, fun rule _ => rule == .committed,
   10800, fun _ => false, fun _ => [], fun _ => none, 5000⟩

def rc : RuntimeCodec := ⟨fun _ => 1, fun _ => 2⟩

def wr : World (State RT) := mk rt

/-- A change set scheduled for height 200, more than the 10 blocks of notice after height 100. -/
theorem runtime_succeeds :
    (ProposeRuntimeUpgradeProposal.exec codec rc alice (.schedule changeSet)).succeeds wr = true := by
  decide +kernel
witness "iroha.instruction.v1::governance::ProposeRuntimeUpgradeProposal" := runtime_succeeds

/-- The last eligible height can be the penultimate u64 even on a one-block cutover. -/
theorem runtime_window_end :
    let last := { changeSet with effective := 18446744073709551614 }
    validProposalWindow rt last = false ∧
    validProposalWindow { rt with spartan := fun _ => true } last = true ∧
    validProposalWindow { rt with spartan := fun _ => true }
      { last with effective := 18446744073709551615 } = false := by decide +kernel

/-- Two of the three trusted signers endorse the change set. -/
theorem endorsed_succeeds :
    (ProposeEndorsedRuntimeUpgradeProposal.exec codec rc alice (.schedule changeSet)
      [⟨55, 1, true⟩, ⟨55, 2, true⟩]).succeeds wr = true := by decide +kernel
witness "iroha.instruction.v1::governance::ProposeEndorsedRuntimeUpgradeProposal" := endorsed_succeeds

/-- An initialized route with a genesis-bound operator and a valid SetTairaPaused action,
encoded here as table action 7. The ledger and its captured route value remain unchanged. -/
def pauseEnv : ProposeSccpRouteGovernance.Env where
  validPayload := fun i => i.bases == [(1, 0)] && i.actions == [.updateTables 7]
  subject := fun _ => 1
  sourceChain := id
  fingerprint := fun _ => 17
  operatorCertificate := fun _ _ _ => 29
  timestampMs := 5000
  tableAction := fun _ action tables _ =>
    if action == .updateTables 7 && tables == 0 then some 1 else none
  opensRoute := fun _ _ _ => none
  release := fun _ _ _ _ => none
  capture := fun _ _ => some 0
  balanced := fun _ _ _ => true

def operatorWorld : World (State Unit) :=
  { w with fam := { w.fam with sccp := { initialized := true, operator := some (some bob) } } }

def pauseRoute : ProposeSccpRouteGovernance.Input := ⟨1, [(1, 0)], [.updateTables 7]⟩

theorem sccp_operator_succeeds :
    (ProposeSccpRouteGovernance.exec pauseEnv bob pauseRoute).succeeds operatorWorld = true := by
  decide +kernel

witness "iroha.instruction.v1::governance::ProposeSccpRouteGovernance" := sccp_operator_succeeds

/-- The same proposal and state refuse an ordinary bonded citizen at the ballot gate. -/
theorem sccp_citizen_closed :
    (ProposeSccpRouteGovernance.exec pauseEnv alice pauseRoute).run operatorWorld =
      .error .closed := rfl

/-- Both table kernels succeed individually. The two distinct subjects are the light client of
network `n` and the forgery hold of route 2. Routes 2 and 5 share the source chain 2. -/
def progressEnv : ProposeSccpRouteGovernance.Env :=
  { pauseEnv with
    validPayload := fun _ => true
    subject := fun
      | .changeClient n _ => n
      | .attestProgress n _ => 10 + n
      | _ => 0
    sourceChain := fun n => if n = 5 then 2 else n
    tableAction := fun _ _ tables _ => some (tables + 1) }

def progressBatch (n : Nat) : ProposeSccpRouteGovernance.Input :=
  ⟨1, [(n, 0), (12, 0)], [.changeClient n 1, .attestProgress 2 7]⟩

example :
    let p := progressBatch 2
    (ProposeSccpRouteGovernance.exec progressEnv bob p).run operatorWorld = .error .policy ∧
    (ProposeSccpRouteGovernance.exec progressEnv bob
      { p with actions := p.actions.reverse }).run operatorWorld = .error .policy := by
  exact ⟨rfl, rfl⟩

example : (ProposeSccpRouteGovernance.exec progressEnv bob (progressBatch 3)).succeeds
    operatorWorld = true := by decide +kernel

/-- The first profile of network 8 registers its escrow, which no other client change does. -/
example :
    let e := { progressEnv with opensRoute := fun n _ t => if n = 8 ∧ t = 0 then some ⟨208⟩ else none }
    let before := { operatorWorld with
      ledger := { operatorWorld.ledger with account := fun a => decide (a ≠ ⟨208⟩) } }
    let opened (n : Nat) := (ProposeSccpRouteGovernance.exec e bob (progressBatch n)).run before
      |>.toOption.map fun r => r.2.ledger.account ⟨208⟩
    opened 8 = some true ∧ opened 3 = some false := by
  decide +kernel

/-- A progress attestation of route 5 cannot join a change to the client it shares with route 2,
but can join one to an unrelated client. -/
def sharedClientBatch (n : Nat) : ProposeSccpRouteGovernance.Input :=
  ⟨1, [(n, 0), (15, 0)], [.changeClient n 1, .attestProgress 5 7]⟩

example :
    (ProposeSccpRouteGovernance.exec progressEnv bob (sharedClientBatch 2)).run operatorWorld =
      .error .policy ∧
    (ProposeSccpRouteGovernance.exec progressEnv bob (sharedClientBatch 3)).succeeds
      operatorWorld = true := ⟨rfl, by decide +kernel⟩

end Iroha.Isi.Witness.GovernanceProposals
