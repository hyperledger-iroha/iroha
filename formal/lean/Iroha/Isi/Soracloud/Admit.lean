import Iroha.Isi.Soracloud.ServiceEvents
import Iroha.Isi.Soracloud.Reconcile

/-!
# Service deploy and upgrade (`admit_bundle`)

The signed precondition decides which of the two shapes can succeed: a deploy needs an absent
service, an upgrade the exact current revision. Both admit one new immutable revision.
-/

namespace Iroha.Isi.Soracloud.Admit

/-- `SoraServiceMutationPreconditionV1`. -/
inductive Precondition where
  | absent
  | exact (nonblank : Bool) (version serviceHash containerHash process config secret : Nat)

structure Args where
  bundle : Bundle
  configs : List (Nat × Nat)
  secrets : List (Nat × Nat × Encryption)
  precondition : Precondition
  signed : AccountId → Bool
  /-- Canonical text and digest checks of the stored rows. -/
  fmtOk : Bool

def Args.mergeConfigs (x : Args) (old : List (Nat × Material)) (n : Nat) : List (Nat × Material) :=
  x.configs.foldl (fun m c => mapPut m c.1 ⟨c.2, n⟩) old
def Args.mergeSecrets (x : Args) (old : List (Nat × Material)) (n : Nat) : List (Nat × Material) :=
  x.secrets.foldl (fun m c => mapPut m c.1 ⟨c.2.1, n⟩) old

/-- The generation advances exactly when the admission carries a delta. -/
def nextGen (empty : Bool) (g : Nat) : Option Nat := if empty then some g else addMax maxU64 g 1

/-- `insert_admitted_bundle` together with the new deployment row. -/
def addRevision (s : State) (b : Bundle) (d : Deployment) : State :=
  { s with svc := { s.svc with
      revisions := fun sv v => if sv = b.service ∧ v = b.version then some b
        else s.svc.revisions sv v
      deployments := putDeployment s.svc.deployments d
      runtime := if (s.deployment b.service).isSome then upd s.svc.runtime b.service none
        else s.svc.runtime } }

/-- Append one service audit event under its sequence. -/
def log (s : State) (e : ServiceEvent) : State :=
  { s with seq := e.seq, svc := { s.svc with events := e :: s.svc.events } }

/-- `carry_inrou_placement_across_revision_change`. -/
def carry (s : State) (service old new : Nat) : Option State :=
  match s.inrou.placements (service, old) with
  | none => some s
  | some r =>
    if ({ r with version := new } : PlacementRecord).valid then
      some { s with inrou := { s.inrou with
        placements := upd s.inrou.placements (service, new) (some { r with version := new }) } }
    else none

def hosted (b : Bundle) : Bool := b.runtime == .inrou && b.plane == .http

def placeDeploy (s : State) (b : Bundle) : Option State := if hosted b then s.reconcile else some s

def placeUpgrade (s : State) (b : Bundle) (old : Nat) : Option State :=
  if hosted b then (carry s b.service old b.version).bind State.reconcile else some s

/-- `build_rollout_state`. -/
def newRollout (b : Bundle) (baseline n : Nat) : Rollout :=
  let traffic := if b.canary = 0 then 100 else b.canary
  { created := n, baseline := baseline, candidate := b.version, canary := b.canary
    traffic := traffic, stage := if traffic = 100 then .promoted else .canary, failures := 0
    maxFailures := b.maxFailures, updated := n }

def deployRow (x : Args) (n cg sg : Nat) (l : Option Lease) (v : List VolumeState) : Deployment :=
  { service := x.bundle.service, version := x.bundle.version, serviceHash := x.bundle.serviceHash
    containerHash := x.bundle.containerHash, revisions := 1, process := 1, processSeq := n
    configGen := cg, secretGen := sg, configs := x.mergeConfigs [] n
    secrets := x.mergeSecrets [] n, fhe := [], active := none, last := none, lease := l
    volumes := v }

def upgradeRow (x : Args) (d : Deployment) (n p cg sg rev : Nat) (l : Option Lease)
    (v : List VolumeState) : Deployment :=
  let r := newRollout x.bundle d.version n
  { service := x.bundle.service, version := x.bundle.version, serviceHash := x.bundle.serviceHash
    containerHash := x.bundle.containerHash, revisions := rev, process := p, processSeq := n
    configGen := cg, secretGen := sg, configs := x.mergeConfigs d.configs n
    secrets := x.mergeSecrets d.secrets n, fhe := d.fhe
    active := if r.stage = .canary then some r else none, last := some r, lease := l, volumes := v }

def admitEvent (d : Deployment) (action : ServiceAction) (src : Option Nat) (n height : Nat) :
    ServiceEvent :=
  { d.event action n height with
    fromVersion := src, lease := d.lease, rollout := if action = .upgrade then d.last else none }

/-- The signed upgrade precondition names the exact current row. -/
def exactMatches (p : Precondition) (d : Deployment) : Bool :=
  match p with
  | .absent => false
  | .exact nb v sh ch pg cg sg => nb && decide (0 < pg) && d.version == v && d.serviceHash == sh &&
      d.containerHash == ch && d.process == pg && d.configGen == cg && d.secretGen == sg

def isAbsent : Precondition → Bool
  | .absent => true
  | _ => false

/-- A fresh service name requires the global grant. Scoped releases require each
material operation supplied by the same admission. -/
def authorized (upgrade : Bool) (w : W) (a : AccountId) (x : Args) : Bool :=
  if upgrade then
    serviceOp w a x.bundle.service .release &&
      (x.configs.isEmpty || serviceOp w a x.bundle.service .config) &&
      (x.secrets.isEmpty || serviceOp w a x.bundle.service .secret)
  else w.authz.holds a manage

/-- Guards shared by both actions, before the deployment is read. -/
def preflight (upgrade : Bool) (a : AccountId) (x : Args) : Prog State Unit := do
  let w ← view
  require (authorized upgrade w a x) .unauthorized
  require (x.signed a) .verification
  require (x.bundle.supported w.fam.svc.taira && x.secrets.all (·.2.2.supported w.fam.svc.taira)) .policy
  require x.bundle.admissible .malformed

def Preflight (upgrade : Bool) (a : AccountId) (x : Args) (w : W) : Prop :=
  authorized upgrade w a x = true ∧ x.signed a = true ∧ x.bundle.supported w.fam.svc.taira = true ∧
  x.secrets.all (·.2.2.supported w.fam.svc.taira) = true ∧ x.bundle.admissible = true

theorem preflight_ok (upgrade a x) (w w' : W) {u : Unit} :
    (preflight upgrade a x).run w = .ok (u, w') ↔ Preflight upgrade a x w ∧ w' = w := by
  isi_ok [preflight, Preflight]

theorem preflight_within (upgrade a x) : (preflight upgrade a x).Within Effects.tables := by
  unfold preflight; effects

end Iroha.Isi.Soracloud.Admit
