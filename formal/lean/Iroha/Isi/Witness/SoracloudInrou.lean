import Iroha.Core.Witness
import Iroha.Isi.Soracloud.Witness
import Iroha.Isi.Soracloud.Deploy
import Iroha.Isi.Soracloud.ReplicaRuntime
import Iroha.Isi.Soracloud.LeaseUsage

/-! Success witnesses of the Inrou host and hosted-service instructions of Soracloud: validator 30
(peer 3) advertises a host, withdraws it, or has its placements reconciled; its replica of the
hosted HTTP service 9 reports lease usage and sets and clears its runtime state. Service 9 is
deployed by alice through the model's own `DeploySoracloudService`; placement digests and
incarnation hashes are the constants 0 and 77. -/

namespace Iroha.Isi.Witness.SoracloudInrou
open Iroha Iroha.Isi.Soracloud Iroha.Isi.Soracloud.Witness

def after {σ : Type} (p : Prog σ Unit) (w : World σ) : World σ :=
  match p.run w with
  | .ok (_, w') => w'
  | .error _ => w

def validator : AccountId := ⟨30⟩

def irEnv : Env :=
  { env with
    validators := [⟨validator, 3, true, fun _ => true, true⟩]
    placementDigest := fun _ _ _ _ => 0, incarnationHash := fun _ _ _ _ => 77 }

/-- One replica of an HTTP service on validator 30 (peer 3), ISA 0 with guest artifact 5. -/
def hosted : Bundle :=
  { bundle 1 with
    service := 9, plane := .http, runtime := .inrou, targets := [(validator, 3)], guests := [(0, 5)]
    inrouManifest := 1, cpuCost := some 260, memoryCost := some 402653184, ephemeral := 100
    economics := ⟨0, 1, 100, 1, 1, 1, 10⟩, training := false }

def host : Host := ⟨validator, 3, [0], 5, 1, 300, 500000000, 10000, 1, 100000, true⟩

def deployHosted : Admit.Args :=
  { bundle := hosted, configs := [], secrets := [], precondition := .absent
    signed := fun _ => true, fmtOk := true }

/-- Service 9 is the only deployment (the model sorts deployments with a well-founded `mergeSort`,
which the kernel evaluates only on lists of at most one element) and no host exists yet. -/
def served : W :=
  after (Deploy.exec alice deployHosted)
    { world with fam := { state with env := irEnv, svc := { state.svc with deployments := [] } } }

/-- The same, with validator 30's host registered but not yet placed. -/
def hostKnown : W :=
  { served with fam := { served.fam with inrou := { served.fam.inrou with hosts := [host] } } }

theorem reconcile_succeeds : (InrouHost.Reconcile.exec alice).succeeds hostKnown = true := by
  decide +kernel
witness "soracloud::ReconcileSoracloudInrouPlacements" := reconcile_succeeds

theorem advertise_succeeds : (InrouHost.Advertise.exec validator ⟨host, fun _ => true⟩).succeeds served = true := by
  decide +kernel
witness "soracloud::AdvertiseSoracloudInrouHost" := advertise_succeeds

def placed : W := after (InrouHost.Advertise.exec validator ⟨host, fun _ => true⟩) served

theorem heartbeat_eligibility :
    InrouHost.Advertise.refreshOnly placed.fam
      { host with advertisedAt := 1000, heartbeatExpires := 101000 } = true ∧
    InrouHost.Advertise.refreshOnly placed.fam { host with heartbeatExpires := 99999 } = false ∧
    InrouHost.Advertise.refreshOnly placed.fam { host with maxCpu := 301 } = false := by
  decide +kernel

theorem withdraw_succeeds : (InrouHost.Withdraw.exec validator ⟨validator, fun _ => true⟩).succeeds placed = true := by
  decide +kernel
witness "soracloud::WithdrawSoracloudInrouHost" := withdraw_succeeds

/-- The replica opens its first usage checkpoint of lease epoch 1. -/
def report : Usage.Report := ⟨9, 1, 1, 77, 1, 5, 0, false, true, true⟩

theorem leaseUsage_succeeds : (LeaseUsage.exec validator report).succeeds placed = true := by
  decide +kernel
witness "soracloud::ReportSoracloudServiceLeaseUsage" := leaseUsage_succeeds

def reported : W := after (LeaseUsage.exec validator report) placed

def replica : ReplicaRuntime := ⟨9, 1, 1, 77, validator, 3, 0, true, 100, 1, 1, 0, 1⟩

theorem setRuntime_succeeds : (Replica.SetRuntime.exec validator ⟨replica, true⟩).succeeds reported = true := by
  decide +kernel
witness "soracloud::SetSoracloudInrouReplicaRuntimeState" := setRuntime_succeeds

def running : W := after (Replica.SetRuntime.exec validator ⟨replica, true⟩) reported

theorem clearRuntime_succeeds : (Replica.ClearRuntime.exec validator ⟨9, 1, 1, 77, true⟩).succeeds running = true := by
  decide +kernel
witness "soracloud::ClearSoracloudInrouReplicaRuntimeState" := clearRuntime_succeeds

end Iroha.Isi.Witness.SoracloudInrou
