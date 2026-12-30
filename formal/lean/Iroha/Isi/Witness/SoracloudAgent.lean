import Iroha.Core.Witness
import Iroha.Isi.Soracloud.Witness
import Iroha.Isi.Soracloud.AgentEntry
import Iroha.Isi.Soracloud.AgentApprove
import Iroha.Isi.Soracloud.AgentExecution
import Iroha.Isi.Soracloud.AppInfra
import Iroha.Isi.Soracloud.Receipts

/-! Success witnesses of the agent-apartment and application instructions of Soracloud. Alice deploys
apartment 50 (capabilities: wallet signing, mailbox send and receive, governance audit, autonomy
allow and run; a spend limit of 100 per transaction and 500 per day of asset 1) and then uses it.
The world is the base of `Iroha.Isi.Soracloud.Witness` with a handler on service 7, a funded
asset 1 and a resolvable asset literal; every world is the model's own successor of the previous
instruction. -/

namespace Iroha.Isi.Witness.SoracloudAgent
open Iroha Iroha.Isi.Soracloud Iroha.Isi.Soracloud.Witness Iroha.Isi.Soracloud.Agent

def after {σ : Type} (p : Prog σ Unit) (w : World σ) : World σ :=
  match p.run w with
  | .ok (_, w') => w'
  | .error _ => w

def sig : AccountId → Bool := fun _ => true
def usd : AssetDefId := ⟨1⟩

def withHandler : Bundle := { bundle 1 with handlers := [⟨10, .query, 3⟩] }

def agentEnv : Env := { env with resolveAsset := fun a => if a = 1 then some usd else none }

def agentLedger : Ledger :=
  ⟨fun d => if d = usd then some ⟨none⟩ else none, fun _ => none, fun _ => 0, fun _ => true⟩

def base : W :=
  { world with
    ledger := agentLedger
    fam := { state with
      env := agentEnv
      svc := { state.svc with revisions := fun s v => if s = 7 ∧ v = 1 then some withHandler else none } } }

def manifest : Manifest := ⟨50, [0, 2, 3, 4, 5, 6], [⟨1, 100, 500⟩], 1000, 1⟩

theorem deploy_succeeds : (Deploy.exec alice ⟨manifest, 1000, 100, sig, true⟩).succeeds base = true := by
  decide +kernel
witness "soracloud::DeploySoracloudAgentApartment" := deploy_succeeds

def deployed : W := after (Deploy.exec alice ⟨manifest, 1000, 100, sig, true⟩) base

theorem renew_succeeds : (Renew.exec alice ⟨50, 500, sig, true⟩).succeeds deployed = true := by decide +kernel
witness "soracloud::RenewSoracloudAgentLease" := renew_succeeds

theorem restart_succeeds : (Restart.exec alice ⟨50, sig, true⟩).succeeds deployed = true := by decide +kernel
witness "soracloud::RestartSoracloudAgentApartment" := restart_succeeds

theorem revoke_succeeds : (Revoke.exec alice ⟨50, 4, sig, true⟩).succeeds deployed = true := by decide +kernel
witness "soracloud::RevokeSoracloudAgentPolicy" := revoke_succeeds

/-! ## Wallet: a request of 10 stays pending, then is approved -/

theorem request_succeeds : (Request.exec alice ⟨50, 1, 1, 10, sig, true⟩).succeeds deployed = true := by
  decide +kernel
witness "soracloud::RequestSoracloudAgentWalletSpend" := request_succeeds

def requested : W := after (Request.exec alice ⟨50, 1, 1, 10, sig, true⟩) deployed

theorem approve_succeeds : (Approve.exec alice ⟨50, 1, sig, true⟩).succeeds requested = true := by
  decide +kernel
witness "soracloud::ApproveSoracloudAgentWalletSpend" := approve_succeeds

/-- When literal 2 starts resolving to the same asset, its earlier, stricter
limit applies to the already pending request. -/
theorem rebound_limit_blocks_approval :
    let policy := { manifest with limits := [⟨2, 5, 500⟩, ⟨1, 100, 500⟩] }
    let installed := after (Deploy.exec alice ⟨policy, 1000, 100, sig, true⟩) base
    let pending := after (Request.exec alice ⟨50, 1, 1, 10, sig, true⟩) installed
    let approve := Approve.exec alice ⟨50, 1, sig, true⟩
    approve.succeeds pending = true ∧
      approve.succeeds {pending with fam.env.resolveAsset := fun _ => some usd} = false := by
  decide +kernel

/-! ## Mailbox: the apartment writes to its own mailbox, then acknowledges the message -/

def toSelf : Enqueue.Args := ⟨50, 50, 1, 77, 16, sig, true⟩

theorem enqueue_succeeds : (Enqueue.exec alice toSelf).succeeds deployed = true := by decide +kernel
witness "soracloud::EnqueueSoracloudAgentMessage" := enqueue_succeeds

def enqueued : W := after (Enqueue.exec alice toSelf) deployed

/-- The message id is the audit sequence of the enqueue. -/
theorem ack_succeeds : (Ack.exec alice ⟨50, deployed.fam.seq + 1, sig, true⟩).succeeds enqueued = true := by
  decide +kernel
witness "soracloud::AcknowledgeSoracloudAgentMessage" := ack_succeeds

/-! ## Autonomy: allow artifact 7, run it with budget 10, record a successful execution -/

theorem allow_succeeds : (Allow.exec alice ⟨50, 7, none, sig, true⟩).succeeds deployed = true := by
  decide +kernel
witness "soracloud::AllowSoracloudAgentAutonomyArtifact" := allow_succeeds

def allowed : W := after (Allow.exec alice ⟨50, 7, none, sig, true⟩) deployed

def runArgs : Run.Args := ⟨50, 7, none, 10, 1, 5, sig, true⟩

theorem run_succeeds : (Run.exec alice runArgs).succeeds allowed = true := by decide +kernel
witness "soracloud::RunSoracloudAgentAutonomy" := run_succeeds

def running : W := after (Run.exec alice runArgs) allowed

/-- A handler receipt that the execution cites; the run id is the audit sequence of the run. -/
def receipted : W :=
  after (Receipts.RecordReceipt.exec alice ⟨⟨1, 7, 1, 10, .query, 3, none, none, 0⟩, true, true⟩) running

theorem execution_succeeds : (Execution.exec alice
    ⟨50, running.fam.seq, 1, true, false, some (7, 1, 10), some 1, true, true, sig, true⟩).succeeds
    receipted = true := by decide +kernel
witness "soracloud::RecordSoracloudAgentAutonomyExecution" := execution_succeeds

/-! ## Application topologies -/

def ref : ServiceRef := ⟨7, 1, 1, 1, .deterministic, .ivm⟩

theorem deployApp_succeeds : (AppInfra.DeployApp.exec alice ⟨60, 1, 5, [ref], .absent, sig, true⟩).succeeds
    base = true := by decide +kernel
witness "iroha.instruction.v1::soracloud::DeploySoracloudAppInfra" := deployApp_succeeds

def appDeployed : W := after (AppInfra.DeployApp.exec alice ⟨60, 1, 5, [ref], .absent, sig, true⟩) base

theorem upgradeApp_succeeds : (AppInfra.UpgradeApp.exec alice
    ⟨60, 2, 6, [ref], .exact true 1 5 1, sig, true⟩).succeeds appDeployed = true := by decide +kernel
witness "iroha.instruction.v1::soracloud::UpgradeSoracloudAppInfra" := upgradeApp_succeeds

end Iroha.Isi.Witness.SoracloudAgent
