import Iroha.Isi.Soracloud.ServiceTypes

/-!
# Hosted-service lease arithmetic

`SoraServiceLeaseStateV1::{remaining_balance,status_at,validate}`, `accounted_storage_bytes`,
`build_http_service_lease_state`, `build_http_service_lease_volume_states` and
`SoraServiceDeploymentStateV1::validate_against_active_bundle`.
-/

namespace Iroha.Isi.Soracloud

def maxCheckpoints : Nat := 4096
def maxReplicas : Nat := 4
def maxEgressPerBlock : Nat := 1024 * 1024 * 1024
def gib : Nat := 1024 * 1024 * 1024
def mib : Nat := 1024 * 1024

def Lease.checkpointBytes (l : Lease) : Nat := (l.checkpoints.map (·.bytes)).sum
/-- `recomputed_accounted_egress_bytes`. -/
def Lease.recomputed (l : Lease) : Option Nat := addMax maxU128 l.settled l.checkpointBytes

def Lease.billed (l : Lease) (height : Nat) : Nat := min height l.expires - l.started

/-- `remaining_balance`; `none` when the decimal domain is exceeded. -/
def Lease.remaining (l : Lease) (height storage : Nat) : Option Nat := do
  let runtime ← checkedMul l.runtimePrice (l.billed height)
  let units ← mulMax maxU128 (l.billed height) (ceilDiv storage gib)
  let disk ← checkedMul l.storagePrice units
  let egress ← checkedMul l.egressPrice (ceilDiv l.accounted mib)
  let t ← checkedAdd runtime disk
  let total ← checkedAdd t egress
  if l.prepaid ≤ total then some 0 else checkedSub l.prepaid total

/-- `status_at`. -/
def Lease.statusAt (l : Lease) (height storage : Nat) : Option LeaseStatus :=
  if l.status = .suspended then some .suspended
  else if l.expires ≤ height then some .expired
  else match l.remaining height storage with
    | none => none
    | some 0 => some .exhausted
    | some _ => some l.status

/-- Reporter order key of a checkpoint. -/
def Checkpoint.key (c : Checkpoint) : List Nat :=
  [c.epoch, c.version, c.placement.slot, c.placement.incarnation, c.placement.validator.id]

def lexLt : List Nat → List Nat → Bool
  | a :: as, b :: bs => decide (a < b) || (a == b && lexLt as bs)
  | [], _ :: _ => true
  | _, [] => false

def sortedStrict : List Checkpoint → Bool
  | a :: b :: rest => lexLt a.key b.key && sortedStrict (b :: rest)
  | _ => true

/-- `SoraServiceLeaseStateV1::validate` (numeric part). -/
def Lease.valid (l : Lease) : Bool :=
  decide (0 < l.replicas ∧ l.replicas ≤ maxReplicas) &&
  decide (0 < l.deposit ∧ 0 < l.runtimePrice ∧ 0 < l.storagePrice ∧ 0 < l.egressPrice) &&
  decide (0 < l.started ∧ 0 < l.epoch ∧ l.started < l.expires) &&
  l.checkpoints.all (fun c => c.epoch == l.epoch && decide (0 < c.placement.slot) &&
    decide (c.placement.slot ≤ l.replicas) && c.placement.leaseStarted == l.started &&
    decide (0 < c.updatedAt)) &&
  decide (l.checkpoints.length ≤ maxCheckpoints) && sortedStrict l.checkpoints &&
  l.recomputed == some l.accounted

/-- `SoraServiceRolloutStateV1::validate` (numeric part). -/
def Rollout.valid (r : Rollout) : Bool :=
  r.baseline != r.candidate && decide (r.canary ≤ 100) && decide (r.traffic ≤ 100) &&
  decide (0 < r.maxFailures) && decide (r.created ≤ r.updated) &&
  match r.stage with
  | .canary => decide (0 < r.canary ∧ r.canary < 100 ∧ r.canary ≤ r.traffic ∧ r.traffic < 100 ∧
      r.failures < r.maxFailures)
  | .promoted => decide (r.traffic = 100 ∧ r.failures = 0)
  | .rolledBack => decide (r.traffic = 0 ∧ r.maxFailures ≤ r.failures)

def Deployment.storage (d : Deployment) : Option Nat :=
  d.volumes.foldl (fun acc v => do
    let t ← acc
    let r ← mulMax maxU64 v.spec.maxBytes (match d.lease with | some l => l.replicas | none => 0)
    addMax maxU64 t r) (some 0)

/-- `hosted_service_lease_active_at`; the outer `none` is an arithmetic refusal. -/
def Deployment.leaseActive (d : Deployment) (height : Nat) : Option Bool :=
  match d.lease with
  | none => some false
  | some l => do
    let st ← d.storage
    let status ← l.statusAt height st
    return status == .active

/-- `SoracloudFhePolicyRecordV1::validate`: consecutive versions from one; either the latest is the
sole active version or the latest is revoked; every older version is superseded. -/
def FhePolicy.valid (p : FhePolicy) : Bool :=
  let n := p.versions.length
  decide (0 < n) && p.versions.map (·.version) == List.range' 1 n &&
  p.versions.all (fun v => (v.lifecycle == 0) == v.deactivatedBy.isNone) &&
  (p.active == none || p.active == some n) &&
  p.versions.all (fun v => v.lifecycle ==
    if v.version = n then (if p.active.isSome then 0 else 2) else 1)

/-- `SoraServiceDeploymentStateV1::validate` (numeric part). -/
def Deployment.valid (d : Deployment) : Bool :=
  decide (0 < d.revisions ∧ 0 < d.process ∧ 0 < d.processSeq) &&
  (match d.active with
    | some r => r.valid && r.stage == .canary && r.candidate == d.version && d.last == some r
    | none => match d.last with
      | some r => r.stage != .canary
      | none => true) &&
  (match d.last with | some r => r.valid | none => true) &&
  d.fhe.all (·.valid) &&
  (match d.lease with
    | some l => l.valid && d.volumes.all (fun v => v.started == l.started && v.expires == l.expires)
    | none => d.volumes.isEmpty) &&
  d.storage.isSome

/-- `validate_against_active_bundle`. -/
def Deployment.matches (d : Deployment) (b : Bundle) : Bool :=
  d.valid && b.admissible && d.service == b.service && d.version == b.version &&
  d.serviceHash == b.serviceHash && d.containerHash == b.containerHash &&
  !(b.runtime == .inrou && d.active.isSome) &&
  match b.plane, d.lease with
  | .deterministic, none => d.volumes.isEmpty
  | .deterministic, some _ => false
  | .http, none => false
  | .http, some l => l.replicas == b.replicas && l.quota == b.economics.quota &&
      l.runtimePrice == b.economics.runtimePrice && l.storagePrice == b.economics.storagePrice &&
      l.egressPrice == b.economics.egressPrice && d.volumes.length == b.volumes.length &&
      b.volumes.all (fun v => d.volumes.any (fun s => s.spec == v))

/-- `build_http_service_lease_state`: the outer option is the refusal. -/
def buildLease (b : Bundle) (old : Option Deployment) (height : Nat) (extend : Bool) :
    Option (Option Lease) :=
  if b.plane ≠ .http then some none else
  let e := b.economics
  match old.bind (·.lease) with
  | none => do
    let expires ← addMax maxU64 height e.duration
    some (some { status := if expires ≤ height then .expired else .active, quota := e.quota
                 replicas := b.replicas, deposit := e.deposit, prepaid := e.prepaid
                 runtimePrice := e.runtimePrice, storagePrice := e.storagePrice
                 egressPrice := e.egressPrice, started := height, expires := expires
                 epoch := 1, settled := 0, checkpoints := [], accounted := 0 })
  | some l =>
    if l.runtimePrice ≠ e.runtimePrice ∨ l.storagePrice ≠ e.storagePrice ∨
        l.egressPrice ≠ e.egressPrice then none else do
    let prepaid ← if extend then checkedAdd l.prepaid e.prepaid else some l.prepaid
    let expires ← if extend then addMax maxU64 (max l.expires height) e.duration else some l.expires
    some (some { l with
      status := if l.status = .suspended then .suspended
        else if expires ≤ height then .expired else .active
      quota := e.quota, replicas := b.replicas, deposit := max l.deposit e.deposit
      prepaid := prepaid, expires := expires })

/-- One entry of `build_http_service_lease_volume_states`. -/
def buildVolume (l : Lease) (old : Option Deployment) (v : Volume) : Option VolumeState :=
  match old.bind (fun d => d.volumes.find? (fun s => s.spec.name == v.name)) with
  | none => some ⟨v, l.started, l.expires, 1⟩
  | some s =>
    if s.spec = v then some ⟨v, l.started, l.expires, s.generation⟩
    else (addMax maxU64 s.generation 1).map (fun g => ⟨v, l.started, l.expires, g⟩)

/-- `build_http_service_lease_volume_states`. -/
def buildVolumes (b : Bundle) (lease : Option Lease) (old : Option Deployment) :
    Option (List VolumeState) :=
  if b.plane ≠ .http then some [] else
  match lease with
  | none => some []
  | some l => b.volumes.mapM (buildVolume l old)

/-- An existing lease never restarts: its incarnation, epoch, settled usage and checkpoints survive
every rebuild, and its prepaid balance and expiry never shrink. -/
theorem buildLease_keeps {b : Bundle} {d : Deployment} {l : Lease} {h : Nat} {x : Bool}
    {r : Option Lease} (hl : d.lease = some l) (hp : b.plane = .http)
    (hb : buildLease b (some d) h x = some r) :
    ∃ l', r = some l' ∧ l'.started = l.started ∧ l'.epoch = l.epoch ∧ l'.settled = l.settled ∧
      l'.checkpoints = l.checkpoints ∧ l'.accounted = l.accounted ∧ l.prepaid ≤ l'.prepaid ∧
      l.expires ≤ l'.expires ∧ l.deposit ≤ l'.deposit := by
  have e : (some d : Option Deployment).bind (·.lease) = some l := hl
  unfold buildLease at hb
  simp only [hp, ne_eq, not_true_eq_false, if_false, e] at hb
  split at hb; · cases hb
  cases x
  · simp only [Bool.false_eq_true, if_false, Option.bind_eq_bind, Option.bind_some,
      Option.some.injEq] at hb
    exact ⟨_, hb.symm, rfl, rfl, rfl, rfl, rfl, Nat.le_refl _, Nat.le_refl _, Nat.le_max_left _ _⟩
  · simp only [if_true, Option.bind_eq_bind, Option.bind_eq_some_iff, checkedAdd_eq_some,
      addMax_eq_some, Option.some.injEq] at hb
    obtain ⟨_, ⟨_, rfl⟩, _, ⟨_, rfl⟩, rfl⟩ := hb
    exact ⟨_, rfl, rfl, rfl, rfl, rfl, rfl, Nat.le_add_right _ _,
      Nat.le_trans (Nat.le_max_left _ _) (Nat.le_add_right _ _), Nat.le_max_left _ _⟩

end Iroha.Isi.Soracloud
