import Iroha.Isi.Soracloud.Base

/-!
# Service, lease and placement records

Rust: `crates/iroha_data_model/src/soracloud/{schema,deployment,hosting}.rs`.
-/

namespace Iroha.Isi.Soracloud

inductive Plane where
  | deterministic | http
  deriving DecidableEq, Repr
inductive Runtime where
  | ivm | inrou
  deriving DecidableEq, Repr
inductive Encryption where
  | plaintext | client | fhe
  deriving DecidableEq, Repr
inductive Mutability where
  | readOnly | appendOnly | readWrite
  deriving DecidableEq, Repr
inductive HandlerClass where
  | asset | query | update
  deriving DecidableEq, Repr
inductive Stage where
  | canary | promoted | rolledBack
  deriving DecidableEq, Repr
inductive LeaseStatus where
  | active | exhausted | expired
  deriving DecidableEq, Repr

/-- `require_fhe_support` only waives the FHE availability error on Taira.
Other validation stays in the caller. -/
def Encryption.supported (e : Encryption) (taira : Bool) : Bool :=
  match e with
  | .fhe => taira
  | _ => true

structure Volume where
  name : Nat
  kind : Nat
  perReplica : Bool
  class_ : Nat
  mount : Nat
  maxBytes : Nat
  deriving DecidableEq, Repr

structure Binding where
  name : Nat
  encryption : Encryption
  mutability : Mutability
  keyPrefix : Nat
  maxItem : Nat
  maxTotal : Nat
  deriving DecidableEq, Repr

structure Handler where
  name : Nat
  class_ : HandlerClass
  /-- `certified_response`; zero is `None`. -/
  certified : Nat
  deriving DecidableEq, Repr

structure Economics where
  quota : Nat
  deposit : Nat
  prepaid : Nat
  runtimePrice : Nat
  storagePrice : Nat
  egressPrice : Nat
  duration : Nat
  deriving DecidableEq, Repr

/-- `SoraRouteTargetV1`. `target` identifies the exact `(host, path_prefix)` pair and `rest` the
remaining fields. -/
structure Route where
  isPublic : Bool
  target : Nat
  rest : Nat
  deriving DecidableEq, Repr

/-- `SoraDeploymentBundleV1` (container and service manifest). -/
structure Bundle where
  service : Nat
  version : Nat
  plane : Plane
  runtime : Runtime
  route : Option Route
  volumes : List Volume
  bindings : List Binding
  replicas : Nat
  /-- Operator-preseeded `(validator, peer)` placement targets. -/
  targets : List (AccountId × Nat)
  /-- Inrou guest images: `(guest ISA, published artifact)`. -/
  guests : List (Nat × Nat)
  inrouManifest : Nat
  economics : Economics
  /-- Identities of the complete resources and capabilities descriptors. -/
  resourcesId : Nat
  capabilitiesId : Nat
  maxUnavailable : Nat
  canary : Nat
  /-- `health_window_secs`. -/
  healthWindow : Nat
  maxFailures : Nat
  requiredConfigs : List Nat
  requiredSecrets : List Nat
  /-- Some config export writes a file into the workload. -/
  fileExports : Bool
  training : Bool
  inference : Bool
  handlers : List Handler
  bundleHash : Nat
  serviceHash : Nat
  containerHash : Nat
  /-- `checked_inrou_host_cpu_millis`. -/
  cpuCost : Option Nat
  /-- `checked_inrou_host_memory_bytes`. -/
  memoryCost : Option Nat
  ephemeral : Nat
  /-- Remaining structural checks of `validate_for_admission`. -/
  structOk : Bool
  deriving DecidableEq, Repr

/-- The public `(host, prefix)` pair that this revision claims. -/
def Bundle.publicRoute (b : Bundle) : Option Nat := (b.route.filter (·.isPublic)).map (·.target)

/-- Minimum for the whole term, with storage rounded once across all replicas. -/
def Bundle.funded (b : Bundle) : Bool :=
  let bytes := (b.volumes.map (·.maxBytes)).sum * b.replicas
  let units := ceilDiv bytes (1024 * 1024 * 1024)
  let e := b.economics
  let fixed := (e.runtimePrice + units * e.storagePrice) * e.duration
  decide (bytes ≤ maxU128 ∧ units * e.duration ≤ maxU128 ∧
    fixed + e.egressPrice ≤ e.prepaid)

/-- `validate_for_admission`: plane/runtime agreement and the single-revision rule are explicit.
No host delivers secrets or exported files to an Inrou guest, so a hosted revision declares neither. -/
def Bundle.admissible (b : Bundle) : Bool :=
  b.structOk && decide (b.canary ≤ 100) && decide (0 < b.healthWindow) &&
  decide (0 < b.maxFailures) && decide (0 < b.replicas) &&
  decide (0 < b.economics.duration) &&
    match b.plane with
    | .deterministic => b.runtime == .ivm && b.targets.isEmpty
    | .http => b.funded && b.runtime == .inrou && !(decide (0 < b.canary) && decide (b.canary < 100)) &&
        !b.targets.isEmpty && decide (b.replicas ≤ b.targets.length) &&
        b.requiredSecrets.isEmpty && !b.fileExports

/-- `SoraDeploymentBundleV1::require_production_support`. -/
def Bundle.supported (b : Bundle) (taira : Bool) : Bool :=
  b.bindings.all (·.encryption.supported taira)

/-- `SoraInrouReplicaPlacementV1`. -/
structure Placement where
  slot : Nat
  leaseStarted : Nat
  incarnation : Nat
  available : Bool
  validator : AccountId
  peer : Nat
  isa : Nat
  deriving DecidableEq, Repr

structure Checkpoint where
  epoch : Nat
  version : Nat
  placement : Placement
  reconciledAt : Nat
  bytes : Nat
  updatedAt : Nat
  final : Bool
  deriving DecidableEq, Repr

/-- `SoraServiceLeaseStateV1`. -/
structure Lease where
  status : LeaseStatus
  quota : Nat
  replicas : Nat
  deposit : Nat
  prepaid : Nat
  runtimePrice : Nat
  storagePrice : Nat
  egressPrice : Nat
  started : Nat
  expires : Nat
  epoch : Nat
  settled : Nat
  checkpoints : List Checkpoint
  accounted : Nat
  deriving DecidableEq, Repr

structure VolumeState where
  spec : Volume
  started : Nat
  expires : Nat
  generation : Nat
  deriving DecidableEq, Repr

structure Rollout where
  /-- Creation sequence; the handle is `<service>:rollout:<created>`. -/
  created : Nat
  baseline : Nat
  candidate : Nat
  canary : Nat
  traffic : Nat
  stage : Stage
  /-- `health_window_secs`. -/
  window : Nat
  failures : Nat
  maxFailures : Nat
  updated : Nat
  deriving DecidableEq, Repr

/-- Projection of the authenticated BFV material. Its digest binds all fields.
`validated` includes the material digest, policy/parameter compatibility, and key proofs.
`refreshOk` checks the public refresh fixture and transcript when refresh-only keys occur. -/
structure FheMaterial where
  publicKey : Nat
  exactLift : Bool
  fixtureRelin : Bool
  refreshOk : Bool
  registeredBfv : Bool
  validated : Bool
  maxCiphertextBytes : Nat
  deriving DecidableEq, Repr

structure FheVersion where
  version : Nat
  digest : Nat
  material : FheMaterial
  admittedBy : Nat
  /-- 0 active, 1 superseded, 2 revoked. -/
  lifecycle : Nat
  deactivatedBy : Option Nat
  deriving DecidableEq, Repr

structure FhePolicy where
  name : Nat
  active : Option Nat
  versions : List FheVersion
  deriving DecidableEq, Repr

structure Material where
  value : Nat
  updated : Nat
  deriving DecidableEq, Repr

/-- `SoraServiceDeploymentStateV1`. -/
structure Deployment where
  service : Nat
  version : Nat
  serviceHash : Nat
  containerHash : Nat
  revisions : Nat
  process : Nat
  processSeq : Nat
  configGen : Nat
  secretGen : Nat
  configs : List (Nat × Material)
  secrets : List (Nat × Material)
  fhe : List FhePolicy
  active : Option Rollout
  last : Option Rollout
  lease : Option Lease
  volumes : List VolumeState
  deriving DecidableEq, Repr

/-- Finite maps stored as association lists. -/
def mapGet {β : Type} (m : List (Nat × β)) (k : Nat) : Option β :=
  (m.find? (·.1 == k)).map (·.2)
def mapDel {β : Type} (m : List (Nat × β)) (k : Nat) : List (Nat × β) := m.filter (·.1 != k)
def mapPut {β : Type} (m : List (Nat × β)) (k : Nat) (v : β) : List (Nat × β) :=
  (k, v) :: mapDel m k

/-- `validate_required_service_materials`. -/
def Bundle.materialsOk (b : Bundle) (configs secrets : List (Nat × Material)) : Bool :=
  b.requiredConfigs.all (fun c => (mapGet configs c).isSome) &&
    b.requiredSecrets.all (fun c => (mapGet secrets c).isSome)

/-- `validate_soracloud_service_revision_identity`. -/
def Bundle.sameIdentity (cur cand : Bundle) : Bool :=
  cand.service == cur.service && cand.plane == cur.plane && cand.runtime == cur.runtime &&
  cand.route == cur.route && cand.volumes == cur.volumes && cand.bindings == cur.bindings &&
  (cur.runtime != .inrou || (cand.replicas == cur.replicas && cand.targets == cur.targets &&
    cand.inrouManifest == cur.inrouManifest && cand.guests == cur.guests))

end Iroha.Isi.Soracloud
