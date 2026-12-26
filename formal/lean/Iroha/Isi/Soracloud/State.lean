import Iroha.Isi.Soracloud.HostingTypes
import Iroha.Isi.Soracloud.WorkTypes

/-!
# Soracloud tables

One state for the whole family. Every audit table is keyed by the global sequence; the sequence is
always fresh (`FamilyReach.lean`), so an insertion is a list append.
-/

namespace Iroha.Isi.Soracloud

structure State where
  env : Env
  /-- `soracloud_sequence_watermark`. -/
  seq : Nat
  svc : ServiceTables
  inrou : InrouTables
  hf : HfTables
  agents : AgentTables
  models : ModelTables

abbrev W := World State

inductive ServiceOperation where
  | release | config | secret | state

/-- Exact service and operation pair. Numbered verbs denote distinct canonical strings. -/
def ServiceOperation.token (op : ServiceOperation) (sv : Nat) : Perm :=
  ⟨"CanManageSoracloudService", [sv, match op with
    | .release => 0 | .config => 1 | .secret => 2 | .state => 3]⟩

/-- The global grant can be inherited. The scoped grant must be direct and active. -/
def serviceOp (w : W) (a : AccountId) (sv : Nat) (op : ServiceOperation) : Bool :=
  w.authz.holds a manage ||
    (w.fam.env.servicePermissionActive && (w.authz.direct a).contains (op.token sv))

/-- `next_soracloud_audit_sequence`. -/
def State.next (s : State) : Option Nat := addMax maxU64 s.seq 1

theorem State.next_eq {s : State} {n : Nat} (h : s.next = some n) :
    s.seq + 1 ≤ maxU64 ∧ n = s.seq + 1 := addMax_eq_some.1 h

def State.deployment (s : State) (service : Nat) : Option Deployment :=
  s.svc.deployments.find? (·.service == service)

/-- Insert or replace one deployment row. -/
def putDeployment (ds : List Deployment) (d : Deployment) : List Deployment :=
  d :: ds.filter (·.service != d.service)

theorem find_putDeployment (ds : List Deployment) (d : Deployment) (k : Nat) :
    (putDeployment ds d).find? (·.service == k) =
      if d.service = k then some d else ds.find? (·.service == k) := by
  unfold putDeployment
  by_cases h : d.service = k
  · simp [h]
  · rw [List.find?_cons_of_neg (by simp [h]), if_neg h, List.find?_filter]
    congr 1
    funext x
    by_cases hx : x.service = k <;> simp [hx, Ne.symm h]

/-- `load_active_bundle`. -/
def State.activeBundle (s : State) (d : Deployment) : Option Bundle :=
  s.svc.revisions d.service d.version

end Iroha.Isi.Soracloud
