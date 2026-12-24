import Iroha.Isi.Soracloud.LeaseRules

/-! # Service, Inrou and shared-lease tables -/

namespace Iroha.Isi.Soracloud

inductive ServiceAction where
  | deploy | upgrade | rollback | rollout | config | secret | stateMutation | fheRegister | fheRotate | fheRun | fheRevoke
  | decryption | leaseUsage | epochRollover
  deriving DecidableEq, Repr

structure ServiceEvent where
  seq : Nat
  height : Nat
  /-- `block_timestamp_ms`. -/
  atMs : Nat
  action : ServiceAction
  service : Nat
  fromVersion : Option Nat
  toVersion : Nat
  process : Nat
  configGen : Nat
  secretGen : Nat
  rollout : Option Rollout := none
  lease : Option Lease := none
  deriving DecidableEq, Repr

structure RuntimeState where
  service : Nat
  version : Nat
  health : Nat
  loadBps : Nat
  bundleHash : Nat
  deriving DecidableEq, Repr

/-- Only an admitted ciphertext or a computed output has trusted bound metadata. -/
structure FheBound where
  publicKey : Nat
  exact : Bool
  bound : Nat
  deriving DecidableEq, Repr

structure StateEntry where
  service : Nat
  binding : Nat
  key : Nat
  version : Nat
  encryption : Encryption
  bytes : Nat
  commitment : Nat
  updated : Nat
  linkage : Nat
  fheBound : Option FheBound
  deriving DecidableEq, Repr

structure DecryptionRecord where
  version : Nat
  policy : Nat
  request : Nat
  seq : Nat
  deriving DecidableEq, Repr

structure ServiceRef where
  service : Nat
  version : Nat
  serviceHash : Nat
  containerHash : Nat
  plane : Plane
  runtime : Runtime
  deriving DecidableEq, Repr

structure AppState where
  app : Nat
  version : Nat
  manifestHash : Nat
  revisions : Nat
  deployedSeq : Nat
  updatedSeq : Nat
  services : List ServiceRef
  deriving DecidableEq, Repr

structure AppEvent where
  seq : Nat
  /-- `true` for an upgrade. -/
  upgrade : Bool
  app : Nat
  fromVersion : Option Nat
  toVersion : Nat
  deriving DecidableEq, Repr

structure Receipt where
  id : Nat
  service : Nat
  version : Nat
  handler : Nat
  class_ : HandlerClass
  certified : Nat
  mailbox : Option Nat
  host : Option Nat
  emitted : Nat
  deriving DecidableEq, Repr

structure ServiceTables where
  /-- Immutable projection of `is_taira_testnet(chain_id)` and the public fixture digest.
  Neither comes from transaction arguments or the replaceable block environment. -/
  taira : Bool
  fixtureKey : Nat
  revisions : Nat → Nat → Option Bundle
  deployments : List Deployment
  events : List ServiceEvent
  runtime : Nat → Option RuntimeState
  entries : List StateEntry
  decryptions : Nat → Nat → Option DecryptionRecord
  apps : Nat → Option AppState
  appEvents : List AppEvent
  receipts : Nat → Option Receipt

/-- `SoraInrouHostCapabilityRecordV1`. -/
structure Host where
  validator : AccountId
  peer : Nat
  isas : List Nat
  artifact : Nat
  capacity : Nat
  maxCpu : Nat
  maxMemory : Nat
  maxStorage : Nat
  advertisedAt : Nat
  heartbeatExpires : Nat
  /-- Peer/account binding and artifact format checks. -/
  fmtOk : Bool
  deriving DecidableEq, Repr

/-- `SORA_INROU_HOST_ADVERT_MAX_LIFETIME_MS_V1`. -/
def maxAdvertMs : Nat := 3600000

/-- `is_withdrawn`: an ended advert keeps its signing time as the watermark for the next one. -/
def Host.withdrawn (h : Host) : Bool := h.heartbeatExpires == h.advertisedAt
/-- `withdraw`. -/
def Host.withdraw (h : Host) : Host := { h with heartbeatExpires := h.advertisedAt }
/-- `is_active_at`. -/
def Host.activeAt (h : Host) (now : Nat) : Bool := !h.withdrawn && decide (now < h.heartbeatExpires)
/-- `watermark_lapsed_at`. Its saturating sum agrees for every time below the `u64` limit. -/
def Host.lapsed (h : Host) (now : Nat) : Bool := decide (h.advertisedAt + maxAdvertMs ≤ now)

structure PlacementRecord where
  service : Nat
  version : Nat
  desired : Nat
  eligible : Nat
  placements : List Placement
  reconciledAt : Nat
  deriving DecidableEq, Repr

structure ReplicaRuntime where
  service : Nat
  version : Nat
  slot : Nat
  incarnation : Nat
  validator : AccountId
  peer : Nat
  isa : Nat
  /-- `Healthy` or `Degraded`. -/
  serving : Bool
  loadBps : Nat
  bundleHash : Nat
  epoch : Nat
  bytes : Nat
  updatedAt : Nat
  /-- Service process and configuration that the observed guest runs. -/
  process : Nat
  configGen : Nat
  deriving DecidableEq, Repr

structure InrouTables where
  hosts : List Host
  placements : Nat × Nat → Option PlacementRecord
  runtime : Nat × Nat × Nat → Option ReplicaRuntime

inductive PoolStatus where
  | active | draining | expired
  deriving DecidableEq, Repr

structure Queued where
  sponsor : AccountId
  asset : AssetDefId
  fee : Nat
  sponsoredAt : Nat
  started : Nat
  expires : Nat
  service : Nat
  apartment : Option Nat
  deriving DecidableEq, Repr

structure Pool where
  id : Nat
  source : Nat
  asset : AssetDefId
  fee : Nat
  term : Nat
  started : Nat
  expires : Nat
  members : Nat
  status : PoolStatus
  queued : Option Queued
  deriving DecidableEq, Repr

structure Member where
  pool : Nat
  source : Nat
  account : AccountId
  active : Bool
  joinedAt : Nat
  updatedAt : Nat
  paid : Nat
  refunded : Nat
  lastCharge : Nat
  services : List Nat
  apartments : List Nat
  deriving DecidableEq, Repr

inductive HfAction where
  | createWindow | join | leave | renew | activate | activationFailed
  deriving DecidableEq, Repr

structure HfEvent where
  seq : Nat
  action : HfAction
  pool : Nat
  account : AccountId
  at_ : Nat
  members : Nat
  charged : Nat
  deriving DecidableEq, Repr

structure Source where
  id : Nat
  createdAt : Nat
  updatedAt : Nat
  deriving DecidableEq, Repr

structure HfTables where
  sources : Nat → Option Source
  pools : Nat → Option Pool
  members : List Member
  events : List HfEvent

end Iroha.Isi.Soracloud
