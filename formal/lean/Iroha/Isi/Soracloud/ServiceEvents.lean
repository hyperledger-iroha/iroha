import Iroha.Isi.Soracloud.State

/-! # Service audit events and deployment writes (`record_audit_event`, `record_deployment_state`) -/

namespace Iroha.Isi.Soracloud

/-- `SoraServiceAuditEventV1::validate` (counters, version transition and rollout attribution). -/
def ServiceEvent.valid (e : ServiceEvent) : Bool :=
  decide (0 < e.seq) && decide (0 < e.height) && decide (0 < e.atMs) && decide (0 < e.process) &&
  (match e.rollout with | some r => r.valid | none => true) &&
  (match e.action, e.rollout with
    | .upgrade, some r => e.fromVersion == some r.baseline && e.toVersion == r.candidate &&
        r.created == e.seq && r.updated == e.seq && r.stage != .rolledBack
    | .upgrade, none => false
    | .rollback, some r => e.fromVersion == some r.candidate && e.toVersion == r.baseline &&
        r.updated == e.seq && r.stage == .rolledBack && e.lease.isNone
    | .rollback, none => e.fromVersion.isSome && e.fromVersion != some e.toVersion
    | .rollout, some r => e.fromVersion == some e.toVersion && r.updated == e.seq &&
        e.toVersion == r.candidate && r.stage != .rolledBack
    | .rollout, none => false
    | .leaseUsage, r => e.fromVersion == some e.toVersion && r.isNone
    | .epochRollover, r => e.fromVersion == some e.toVersion && r.isNone
    | _, r => e.fromVersion.isNone && r.isNone)

/-- Store a deployment and its audit event under the next sequence. -/
def State.commitService (s : State) (d : Deployment) (e : ServiceEvent) : State :=
  { s with
    seq := e.seq
    svc := { s.svc with
      deployments := putDeployment s.svc.deployments d
      runtime := if e.action = .rollback then upd s.svc.runtime d.service none else s.svc.runtime
      events := e :: s.svc.events } }

/-- The audit event of a transition that keeps the active version. -/
def Deployment.event (d : Deployment) (action : ServiceAction) (n : Nat) (env : Env) : ServiceEvent :=
  { seq := n, height := env.height, atMs := env.nowMs, action := action, service := d.service
    fromVersion := none
    toVersion := d.version, process := d.process, configGen := d.configGen
    secretGen := d.secretGen }

/-- `require_canary_baseline_materials`: an active canary can always return to its baseline. -/
def State.baselineReady (s : State) (d : Deployment) : Bool :=
  match d.active with
  | none => true
  | some r => match s.svc.revisions d.service r.baseline with
    | none => false
    | some b => b.materialsOk d.configs d.secrets

/-- Every runtime row names the active revision of a deployed service. -/
def RuntimeCurrent (s : State) : Prop := ∀ sv r, s.svc.runtime sv = some r →
  ∃ d, s.deployment sv = some d ∧ d.version = r.version

@[simp] theorem commitService_seq (s d e) : (State.commitService s d e).seq = e.seq := rfl

theorem deployment_commit (s : State) (d : Deployment) (e : ServiceEvent) (k : Nat) :
    (s.commitService d e).deployment k = if d.service = k then some d else s.deployment k :=
  find_putDeployment _ _ _

end Iroha.Isi.Soracloud
