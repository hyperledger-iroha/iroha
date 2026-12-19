import Iroha.Isi.Musubi.Types

/-! # Musubi archives, locations, releases and the family state -/

namespace Iroha.Isi.Musubi
open Iroha.Isi.Nexus

/-- `MusubiArchiveCommitmentV1`; `id` is its derived `ArchiveId`. -/
structure Commitment where
  id : Nat
  root : Nat
  chunker : Nat
  chunkPlan : Nat
  porRoot : Nat
  length : Nat
  car : Nat
  carSize : Nat
  bundle : Nat
  descriptor : Nat
  source : Nat
  files : Nat
  chunks : Nat
  deriving DecidableEq

def maxCarBytes : Nat := 96 * 1024 * 1024

/-- Numeric bounds of `MusubiArchiveCommitmentV1::validate`. -/
def Commitment.bounded (c : Commitment) : Bool :=
  c.length != 0 && decide (c.length ≤ maxCarBytes) && c.carSize != 0 && decide (c.carSize ≤ maxCarBytes) &&
  c.files != 0 && decide (c.files ≤ 4096) && c.chunks != 0 && decide (c.chunks ≤ 16384)

/-- `MusubiSeedIngressReceiptV1`: binding fields, validity and signature. -/
structure Receipt where
  network : Nat
  publisher : AccountId
  archive : Nat
  carBody : Nat
  carLength : Nat
  seedProvider : Nat
  broker : AccountId
  semantic : Nat
  issuedAt : Nat
  expiresAt : Nat
  signature : Nat
  deriving DecidableEq

def maxReceiptLifetime : Nat := 24 * 60 * 60 * 1000

/-- Numeric bounds of `MusubiSeedIngressReceiptPayloadV1::validate`. -/
def Receipt.bounded (r : Receipt) : Bool :=
  r.seedProvider != 0 && r.semantic != 0 && r.archive != 0 && r.carBody != 0 && r.carLength != 0 &&
  decide (r.carLength ≤ maxCarBytes) && r.issuedAt != 0 && decide (r.issuedAt < r.expiresAt) &&
  decide (r.expiresAt - r.issuedAt ≤ maxReceiptLifetime)

/-- `MusubiArchiveRecordV1`. -/
structure Archive where
  commitment : Commitment
  receipt : Receipt
  registeredBy : AccountId
  registeredAt : Nat
  revision : Nat
  locations : List Nat
  deriving DecidableEq

def Archive.id (a : Archive) : Nat := a.commitment.id

def ascendingNats : List Nat → Bool
  | a :: b :: t => decide (a < b) && ascendingNats (b :: t)
  | _ => true

inductive Storage where | selectable | belowQuorum | unavailable
  deriving DecidableEq, Repr

/-- `MusubiArchiveAvailabilityV1`. -/
structure Availability where
  archive : Nat
  storage : Storage
  healthy : Nat
  active : Nat
  height : Nat
  hash : Nat
  index : Nat
  deriving DecidableEq

def minReplicas : Nat := 3
def maxLocations : Nat := 4
def maxProviders : Nat := 64
def maxReleases : Nat := 1024

def classify (healthy active : Nat) : Storage :=
  if minReplicas ≤ healthy then .selectable
  else if 0 < active ∧ 0 < healthy then .belowQuorum else .unavailable

def Availability.valid (a : Availability) : Bool :=
  a.archive != 0 && decide (a.active ≤ maxLocations ∧ a.healthy ≤ a.active * maxProviders) &&
  a.height != 0 && a.index != 0 && a.hash != 0 && a.storage == classify a.healthy a.active

/-- Finalized completion fields that an attestation repeats. -/
structure Completion where
  provider : Nat
  completedBy : AccountId
  signer : AccountId
  owner : AccountId
  authorityRest : Nat
  revision : Nat
  epoch : Nat
  anchorHeight : Nat
  anchorHash : Nat
  deriving DecidableEq

/-- `MusubiProviderBundleVerificationAttestationV1` payload binding and signatures. -/
structure Attestation where
  network : Nat
  archive : Nat
  order : Nat
  completion : Completion
  bundle : Nat
  descriptor : Nat
  semantic : Nat
  source : Nat
  lock : Nat
  digest : Nat
  signatures : Nat
  deriving DecidableEq

structure AttRecord where
  attestation : Attestation
  digest : Nat
  registeredBy : AccountId
  registeredAt : Nat
  deriving DecidableEq

/-- Key: archive, replication order, provider. -/
abbrev AttKey := Nat × Nat × Nat
abbrev LocKey := Nat × Nat

def Attestation.key (a : Attestation) : AttKey := (a.archive, a.order, a.completion.provider)

inductive LocState where | healthy | degraded | retired
  deriving DecidableEq, Repr

/-- `MusubiArchiveLocationV1`. -/
structure Location where
  id : Nat
  archive : Nat
  pin : Nat
  order : Nat
  providers : List Nat
  setDigest : Nat
  renewAfter : Nat
  expires : Nat
  height : Nat
  revision : Nat
  state : LocState
  deriving DecidableEq

def Location.key (l : Location) : LocKey := (l.archive, l.id)

def Location.valid (l : Location) : Bool :=
  l.id != 0 && l.archive != 0 && l.pin != 0 && !l.providers.isEmpty &&
  decide (l.providers.length ≤ maxProviders) && l.setDigest != 0 && decide (l.renewAfter < l.expires) &&
  l.height != 0 && l.revision != 0 && ascendingNats l.providers

inductive OrderLife where
  | preLocation
  | active (k : LocKey)
  | retired (k : LocKey) (providers : List Nat)
  deriving DecidableEq

/-- Consensus binding of a replication order to one archive. -/
structure OrderRef where
  order : Nat
  commitment : Commitment
  life : OrderLife
  deriving DecidableEq

structure PinRef where
  location : LocKey
  active : Bool
  deriving DecidableEq

/-- SoraFS rows read here: a pin manifest, a replication order. -/
structure Pin where
  active : Bool
  root : Nat
  chunker : Nat
  chunkPlan : Nat
  porRoot : Nat
  length : Nat
  minReplicas : Nat
  retention : Nat
  deriving DecidableEq

structure Order where
  id : Nat
  manifest : Nat
  root : Nat
  deadline : Nat
  completed : Bool
  completions : List Completion
  deriving DecidableEq

structure Arc where
  archives : Table Nat Archive
  availability : Table Nat Availability
  refs : Table Nat (List ReleaseId)
  attestations : Table AttKey AttRecord
  locations : Table LocKey Location
  byPin : Table Nat PinRef
  byOrder : Table Nat OrderRef
  byProvider : Table (Nat × LocKey) Unit
  shortfall : Nat
  pins : Nat → Option Pin
  orders : Nat → Option Order
  providerOwners : Nat → Option AccountId

structure Yank where
  release : ReleaseId
  yanked : Bool
  reason : Nat
  by_ : AccountId
  height : Nat
  revision : Nat
  deriving DecidableEq

/-- `MusubiReleaseManifestV1`. -/
structure Manifest where
  release : ReleaseId
  archive : Nat
  interface : Nat
  abi : Nat
  dependencies : List (Nat × PackageId × Nat)
  lock : Nat
  semantic : Nat
  metadata : Nat
  body : Nat
  deriving DecidableEq

structure Release where
  manifest : Manifest
  digest : Nat
  publishedBy : AccountId
  publishedAt : Nat
  yank : Yank
  /-- `MusubiArtifactGovernanceStateV1::Available`. -/
  available : Bool
  governanceRev : Nat
  deriving DecidableEq

/-- `MusubiResolverReleaseRowV1`. -/
structure Row where
  release : ReleaseId
  digest : Nat
  archive : Nat
  source : Nat
  interface : Nat
  abi : Nat
  dependencies : List (Nat × PackageId × Nat)
  yank : Yank
  storage : Availability
  available : Bool
  index : Nat
  deriving DecidableEq

def Row.selectable (r : Row) : Bool := !r.yank.yanked && r.storage.storage == .selectable && r.available

structure Directory where
  package : PackageId
  latest : Option Nat
  metaRev : Nat
  index : Nat
  deriving DecidableEq

/-- `MusubiPackageMetadataRecordV1`. -/
structure Metadata where
  package : PackageId
  metadata : Nat
  revision : Nat
  by_ : AccountId
  height : Nat
  deriving DecidableEq

structure Idx where
  releases : Table ReleaseId Release
  rows : Table ReleaseId Row
  revision : Nat
  /-- Resolver revision checkpoints: revision to (finalized height, hash), by ascending revision. -/
  checkpoints : List (Nat × Nat × Nat)
  directory : Table (Namespace × Nat) Directory
  metadata : Table PackageId Metadata

structure Alias where
  target : PackageId
  by_ : AccountId
  pricing : Nat
  paid : Nat
  height : Nat
  history : Nat
  deriving DecidableEq

structure History where
  alias : Nat
  revision : Nat
  target : PackageId
  height : Nat
  deriving DecidableEq

structure State where
  height : Nat
  timeMs : Nat
  network : Nat
  blockHash : Nat
  /-- Canonical finalized block hashes, oldest first. -/
  hashes : List Nat
  /-- `resolve_active_dataspace_id_by_alias`. -/
  aliasSpace : Nat → Option Nat
  /-- Owner and ownership generation of a namespace's domain or data space root. -/
  nsOwner : Namespace → Option (AccountId × Nat)
  accountSpaces : AccountId → Option (List Nat)
  feeAsset : AssetDefId
  treasury : AccountId
  policy : Policy
  namespaces : Table Namespace Binding
  gov : Gov
  arc : Arc
  idx : Idx
  aliases : Table Nat Alias
  history : Table (Nat × Nat) History
  assetTables : Nat

abbrev W := World State

structure Crypto where
  /-- Canonical alias text and its length. -/
  aliasOk : Nat → Bool
  aliasLength : Nat → Nat
  bindingDigest : Binding → Nat
  /-- Nonzero digests and the canonical chunker handle. -/
  commitmentOk : Commitment → Bool
  /-- Network marker, nonce, account identities and approval list. -/
  receiptShape : Receipt → Bool
  receiptOk : Receipt → Bool
  attestationShape : Attestation → Bool
  attestationOk : Attestation → Bool
  /-- `musubi_provider_bundle_attestation_set_digest_v1` over (provider, digest) pairs. -/
  setDigest : Nat → Nat → List (Nat × Nat) → Option Nat
  releaseDigest : Manifest → Nat
  manifestOk : Manifest → Bool
  metadataOk : Nat → Bool

def Commitment.valid (C : Crypto) (c : Commitment) : Bool := c.bounded && C.commitmentOk c
def Receipt.valid (C : Crypto) (r : Receipt) : Bool := r.bounded && C.receiptShape r

/-- `MusubiArchiveRecordV1::validate`. -/
def Archive.valid (C : Crypto) (a : Archive) : Bool :=
  a.commitment.valid C && a.receipt.valid C && a.receipt.archive == a.commitment.id &&
  a.receipt.carBody == a.commitment.car && a.receipt.carLength == a.commitment.carSize &&
  a.receipt.publisher == a.registeredBy && a.registeredAt != 0 && a.revision != 0 &&
  decide (a.locations.length ≤ maxLocations) && a.locations.all (· != 0) && ascendingNats a.locations

end Iroha.Isi.Musubi
