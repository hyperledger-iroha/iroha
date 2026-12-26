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

/-- Reconciliation also sweeps hosts when there are no hosted services. -/
def sweep (rule : Option Bool) (h : Host) (now : Nat) : Option (List Host) :=
  let s := { state with env := { irEnv with inrouWatermarks := rule, rawMs := now }
                        svc := { state.svc with deployments := [] }
                        inrou := { state.inrou with hosts := [h] } }
  s.reconcile.map (·.inrou.hosts)

theorem expiry_follows_selection :
    sweep none host 1000 = none ∧
    sweep (some false) host 99999 = some [host] ∧
    sweep (some false) host 100000 = some [] ∧
    sweep (some true) host 100000 = some [host] ∧
    sweep (some true) host 3600000 = some [host] ∧
    sweep (some true) host 3600001 = some [] := by
  decide +kernel

theorem rotation_and_withdrawal :
    let unbound := { host with peer := 4 }
    sweep (some false) unbound 1000 = some [] ∧
    sweep (some true) unbound 1000 = some [unbound.withdraw] ∧
    sweep (some false) unbound.withdraw 3600000 = some [unbound.withdraw] ∧
    sweep (some true) unbound.withdraw 3600000 = some [unbound.withdraw] ∧
    sweep (some false) unbound.withdraw 3600001 = some [] ∧
    sweep (some true) unbound.withdraw 3600001 = some [] := by
  decide +kernel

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

theorem withdraw_succeeds : (InrouHost.Withdraw.exec validator ⟨validator, 1, fun _ => true⟩).succeeds placed = true := by
  decide +kernel
witness "soracloud::WithdrawSoracloudInrouHost" := withdraw_succeeds

def withdrawn : W :=
  after (InrouHost.Withdraw.exec validator ⟨validator, 1, fun _ => true⟩) placed

def advert (h : Host) : Prog State Unit := InrouHost.Advertise.exec validator ⟨h, fun _ => true⟩

/-- After a withdrawal the delayed original advert and a repeated withdrawal are refused, and a newer
advert is accepted. An expired advert and one with too long a life are refused as well. -/
theorem withdrawal_fences :
    (advert host).succeeds withdrawn = false ∧
    (advert { host with advertisedAt := 2 }).succeeds withdrawn = true ∧
    (advert { host with advertisedAt := 2, heartbeatExpires := 1000 }).succeeds withdrawn = false ∧
    (advert { host with advertisedAt := 900000, heartbeatExpires := 3601001 }).succeeds withdrawn =
      false ∧
    (InrouHost.Withdraw.exec validator ⟨validator, 1, fun _ => true⟩).succeeds withdrawn = false ∧
    (InrouHost.Withdraw.exec validator ⟨validator, 2, fun _ => true⟩).succeeds placed = false := by
  decide +kernel

/-- A validator's advert at the supplied block time, with no other deployments. -/
def sweepInput (selected : Option Bool) (now : Nat) (bound : Bool) (h : Host) : W :=
  { world with fam := { state with
      env := { irEnv with
        inrouWatermarks := selected, rawMs := now
        validators := if bound then irEnv.validators else [] }
      svc := { state.svc with deployments := [] }
      inrou := { state.inrou with hosts := [h] } } }

def swept (retain : Bool) (now : Nat) (bound : Bool) (h : Host) : Option (List Host) :=
  match (InrouHost.Reconcile.exec alice).run (sweepInput (some retain) now bound h) with
  | .ok (_, w) => some w.fam.inrou.hosts
  | .error _ => none

/-- The original binding prunes expired or unbound adverts. The adopted one keeps the signing
time until the last possible expiry. Both owners keep an explicit withdrawal for that interval. -/
theorem selected_sweep :
    swept false 282000 true host = some [] ∧
    swept true 282000 true host = some [host] ∧
    swept false 1000 false host = some [] ∧
    swept true 1000 false host = some [host.withdraw] ∧
    swept false 282000 false host.withdraw = some [host.withdraw] ∧
    swept true 282000 false host.withdraw = some [host.withdraw] ∧
    swept true 3600001 true host = some [] ∧
    swept false 3600001 true host.withdraw = some [] ∧
    (InrouHost.Reconcile.exec alice).succeeds (sweepInput none 1000 true host) = false := by
  decide +kernel

/-- The replica opens its first usage checkpoint of lease epoch 1. -/
def report : Usage.Report := ⟨9, 1, 1, 77, 1, 5, 0, false, true, true⟩

theorem leaseUsage_succeeds : (LeaseUsage.exec validator report).succeeds placed = true := by
  decide +kernel
witness "soracloud::ReportSoracloudServiceLeaseUsage" := leaseUsage_succeeds

def reported : W := after (LeaseUsage.exec validator report) placed

def replica : ReplicaRuntime := ⟨9, 1, 1, 77, validator, 3, 0, true, 100, 1, 1, 0, 1, 1, 0⟩

theorem setRuntime_succeeds : (Replica.SetRuntime.exec validator ⟨replica, true⟩).succeeds reported = true := by
  decide +kernel
witness "soracloud::SetSoracloudInrouReplicaRuntimeState" := setRuntime_succeeds

def running : W := after (Replica.SetRuntime.exec validator ⟨replica, true⟩) reported

theorem clearRuntime_succeeds : (Replica.ClearRuntime.exec validator ⟨9, 1, 1, 77, 1, 1, true⟩).succeeds running = true := by
  decide +kernel
witness "soracloud::ClearSoracloudInrouReplicaRuntimeState" := clearRuntime_succeeds

def observe (r : ReplicaRuntime) : Prog State Unit := Replica.SetRuntime.exec validator ⟨r, true⟩

/-- Repeated, stale-process, future and unknown-configuration observations are refused, and a clear
that names another observation leaves the row alone. -/
theorem replica_fences :
    (observe replica).succeeds running = false ∧
    (observe { replica with updatedAt := 2 }).succeeds running = true ∧
    (observe { replica with updatedAt := 2, process := 2 }).succeeds running = false ∧
    (observe { replica with updatedAt := 1001 }).succeeds running = false ∧
    (observe { replica with updatedAt := 2, configGen := 1 }).succeeds running = false ∧
    (Replica.ClearRuntime.exec validator ⟨9, 1, 1, 77, 1, 2, true⟩).succeeds running = false ∧
    (Replica.ClearRuntime.exec validator ⟨9, 1, 1, 77, 2, 1, true⟩).succeeds running = false := by
  decide +kernel

end Iroha.Isi.Witness.SoracloudInrou
