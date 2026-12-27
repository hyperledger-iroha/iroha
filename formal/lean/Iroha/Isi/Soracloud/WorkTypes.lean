import Iroha.Isi.Soracloud.LeaseRules

/-! # Apartment, training and model tables -/

namespace Iroha.Isi.Soracloud

structure SpendLimit where
  asset : Nat
  perTx : Nat
  perDay : Nat
  deriving DecidableEq, Repr

/-- `AgentApartmentManifestV1`. -/
structure Manifest where
  name : Nat
  capabilities : List Nat
  limits : List SpendLimit
  quota : Nat
  hash : Nat
  deriving DecidableEq, Repr

structure WalletRequest where
  id : Nat
  asset : AssetDefId
  amount : Nat
  created : Nat
  deriving DecidableEq, Repr

structure DaySpend where
  asset : AssetDefId
  day : Nat
  spent : Nat
  deriving DecidableEq, Repr

structure Mail where
  id : Nat
  sender : Nat
  channel : Nat
  payload : Nat
  seq : Nat
  deriving DecidableEq, Repr

structure AllowRule where
  artifact : Nat
  provenance : Option Nat
  added : Nat
  deriving DecidableEq, Repr

structure Run where
  id : Nat
  artifact : Nat
  provenance : Option Nat
  budget : Nat
  label : Nat
  process : Nat
  approved : Nat
  deriving DecidableEq, Repr

/-- `SoraAgentApartmentRecordV1`. -/
structure Apartment where
  manifest : Manifest
  deployedSeq : Nat
  leaseStarted : Nat
  leaseExpires : Nat
  lastRenewed : Nat
  restarts : Nat
  lastRestart : Option Nat
  process : Nat
  processSeq : Nat
  lastActive : Nat
  lastCheckpoint : Option Nat
  checkpoints : Nat
  totalBytes : Nat
  keySizes : List (Nat × Nat)
  revoked : List Nat
  pending : List WalletRequest
  spend : List DaySpend
  mailbox : List Mail
  ceiling : Nat
  remaining : Nat
  allowlist : List AllowRule
  runs : List Run
  deriving DecidableEq, Repr

inductive AgentAction where
  | deploy | leaseRenew | restart | policyRevoked | walletRequested | walletApproved
  | messageEnqueued | messageAcked | artifactAllowed | runApproved | runExecuted
  deriving DecidableEq, Repr

structure AgentEvent where
  seq : Nat
  height : Nat
  action : AgentAction
  apartment : Nat
  requestId : Option Nat := none
  asset : Option AssetDefId := none
  amount : Option Nat := none
  /-- The limit bound with the resolved asset in the wallet payload hash. -/
  walletLimit : Option SpendLimit := none
  run : Option Nat := none
  receipt : Option Nat := none
  deriving DecidableEq, Repr

structure AgentTables where
  apartments : Nat → Option Apartment
  events : List AgentEvent

inductive JobStatus where
  | running | retryPending | completed | exhausted
  deriving DecidableEq, Repr

structure Job where
  service : Nat
  version : Nat
  model : Nat
  id : Nat
  status : JobStatus
  workers : Nat
  target : Nat
  completed : Nat
  interval : Nat
  lastCheckpoint : Option Nat
  checkpoints : Nat
  retries : Nat
  maxRetries : Nat
  stepUnits : Nat
  computeBudget : Nat
  computeUsed : Nat
  storageBudget : Nat
  storageUsed : Nat
  created : Nat
  updated : Nat
  deriving DecidableEq, Repr

structure JobEvent where
  seq : Nat
  service : Nat
  job : Nat
  status : JobStatus
  completed : Nat
  deriving DecidableEq, Repr

/-- Model provenance: a training job or a user upload. -/
inductive Provenance where
  | training (job : Nat)
  | upload (model : Nat)
  deriving DecidableEq, Repr

/-- The five provenance digests bound by an artifact and by its weight version. -/
structure WeightHashes where
  artifact : Nat
  dataset : Nat
  config : Nat
  reproducibility : Nat
  attestation : Nat
  deriving DecidableEq, Repr

structure Artifact where
  service : Nat
  version : Nat
  model : Nat
  id : Nat
  weight : Option Nat
  source : Provenance
  hashes : WeightHashes
  registered : Nat
  consumed : Option Nat
  chunkRoot : Option Nat
  deriving DecidableEq, Repr

structure ArtifactEvent where
  seq : Nat
  service : Nat
  version : Nat
  model : Nat
  artifact : Nat
  consumed : Option Nat
  deriving DecidableEq, Repr

structure Weight where
  service : Nat
  version : Nat
  model : Nat
  weight : Nat
  parent : Option Nat
  source : Provenance
  hashes : WeightHashes
  registered : Nat
  promoted : Option Nat
  deriving DecidableEq, Repr

inductive WeightAction where
  | register | promote | rollback
  deriving DecidableEq, Repr

structure WeightEvent where
  seq : Nat
  action : WeightAction
  service : Nat
  model : Nat
  target : Nat
  current : Option Nat
  deriving DecidableEq, Repr

structure Registry where
  version : Nat
  current : Option Nat
  updated : Nat
  deriving DecidableEq, Repr

structure Upload where
  service : Nat
  model : Nat
  weight : Nat
  root : Nat
  chunkRoot : Nat
  chunks : Nat
  plaintext : Nat
  ciphertext : Nat
  manifest : Nat
  price : Nat
  deriving DecidableEq, Repr

structure ModelTables where
  jobs : Nat × Nat → Option Job
  jobEvents : List JobEvent
  artifacts : List Artifact
  artifactEvents : List ArtifactEvent
  weights : List Weight
  weightEvents : List WeightEvent
  registries : Nat × Nat → Option Registry
  uploads : Nat × Nat × Nat → Option Upload

end Iroha.Isi.Soracloud
