import Iroha.Isi.Finance.OracleReportTypes
import Iroha.Isi.Finance.OracleCertificate
import Iroha.Isi.Asset.ControlsMonthly

/-! Policy and Parliament records read when retaining an authenticated reference observation.
Hash, certificate and serialization operations have explicit inputs. -/
namespace Iroha.Isi.Finance.Oracle.Fee

structure Contract where
  address : Nat
  subject : AccountId
  deriving DecidableEq
structure Custody where
  wrapper : Contract
  treasury : AccountId
  asset : AssetDefId
  xor : AssetDefId
  reward : AccountId
  lane : UInt32
  deriving DecidableEq

structure Payout where
  custody : Custody
  codeHash : Digest
  entrypoint : String
  poolContract : Contract
  poolHash : Digest
  vault : AccountId
  feed : String
  version : UInt32
  providers : List AccountId
  maxAttempt : UInt64
  maxDaily : UInt64
  minInterval : UInt64
  maxAge : UInt64
  maxSlip : UInt16
  minClaim : UInt64
  deriving DecidableEq
structure Pricing where
  schema : UInt16
  network : Digest
  revision : UInt64
  previous : Option Digest
  asset : AssetDefId
  scale : UInt8
  included : UInt32
  overage : UInt64
  tiers : List (UInt64 × UInt64)
  effective : UInt64
  notice : UInt64
  fee : Nat
  treasury : AccountId
  exemptions : List String
  custody : Custody
  deriving DecidableEq
structure Authorization where
  operator : AccountId
  fingerprint : Digest
  certificateId : Digest
  certificate : Cert
  enacted : UInt64
  deriving DecidableEq
structure Conversion where
  revision : UInt64
  id : Digest
  lifecycleSeal : Digest
  binding : Payout
  auth : Authorization
  deriving DecidableEq
structure Tariff where
  policy : Pricing
  hash : Digest
  auth : Authorization
  deriving DecidableEq
structure Checkpoint where
  archivedAt : UInt64
  registryHash : Digest
  genesis : Option Digest
  retired : UInt64
  previous : Option Digest
  retiredPayout : UInt64
  deriving DecidableEq
structure Registry where
  history : Option Checkpoint
  pricing : List Tariff
  payouts : List Conversion
  deriving DecidableEq
inductive Kind where
  | pricing (operator : AccountId) (p : Pricing)
  | payout (operator : AccountId) (p : Payout)
  deriving DecidableEq
structure Proposal where
  kind : Kind
  proposer : AccountId
  enacted : Bool

structure Attempt where
  /-- Canonical encoder result for the complete retained attempt frame. -/
  frameSize : Option Nat
  id : Digest
  seq : UInt32
  proposal : Digest
  effect : Digest
  subject : Digest
  version : UInt64
  risk : Tier
  head : Option (UInt64 × Digest)
  pulseDelay : UInt64
  pulseEpoch : UInt64
  before : UInt32
  electionSlots : List (Digest × UInt64)
  capacitySlots : List (Digest × UInt64)
  ballotSequences : List UInt32
  candidateSnapshots : List (List AccountId)
  riskLocked : Bool
  electionRoles : List Body
  failedSortitions : List Body
  bindings : List (Body × BodyBinding)
  pipeline : List (Body × Bool)
  enactmentStage : Bool
  supersedingHead : Option (Digest × Option (UInt64 × Digest))
  executionFailure : Option Digest
  enacted : Bool
  terminal : Option UInt64
  certificate : Option Cert

/-- Decoded signed network policy. Id numbers preserve the on-chain asset byte identity. -/
structure NetworkPolicy where
  xor : AssetDefId
  epochSeed : Digest
  validators : UInt32
  minSelf : Nat
  minNomination : Nat
  finality : UInt64
  horizon : UInt64
  lag : UInt64
  delay : UInt64
  epoch : Pos64

def NetworkPolicy.valid (p : NetworkPolicy) : Bool :=
  p.xor.id != 0x5ecd1e80ac7d4d18b22772091a73fc13 && p.epochSeed != 0 &&
  4 ≤ p.validators && p.validators ≤ 31 && p.validators % 3 == 1 &&
  p.minSelf != 0 && p.minNomination != 0 && p.finality != 0 && p.horizon != 0 &&
  p.lag != 0 && p.delay != 0 && p.horizon.toNat + p.delay.toNat < 2^64 &&
  3*p.epoch.val.toNat < 2^64 && p.horizon.toNat+p.delay.toNat ≤ 3*p.epoch.val.toNat

structure State where
  /-- The parameter table retains its independent key and the ID in the value. -/
  parameters : Table String (String × List UInt8)
  proposals : Table Digest Proposal
  attempts : Table Digest Attempt
  smartContracts : Table String (List UInt8)
structure Codec where
  decodeRegistry : List UInt8 → Option Registry
  registryLen : Registry → Option Nat
  singleKey : AccountId → Option (List UInt8)
  identityLength : AccountId → Option Nat
  certHashes : CertificateHashes
  snapshotBytes : List AccountId → Option Nat
  certificateHash : Cert → Digest
  lifecycleSeal : Payout → Option Digest
  policyHash : Pricing → Option Digest
  fingerprint : Kind → Digest
  effect : Kind → Digest
  subject : Kind → Option Digest
  decodeNetworkPolicy : List UInt8 → Option NetworkPolicy
  recordBytes : Money.Observation → UInt64 → UInt64 → Option (List UInt8)
  /-- Parse the canonical path with hashed contract, custody tuple and provider string. -/
  rewardKey : Custody → AccountId → Option String

def Codec.networkXor (c : Codec) (name : String) (payload : List UInt8) : Option AssetDefId := do
  guard (name == "sumeragi_npos_parameters")
  let p ← c.decodeNetworkPolicy payload
  guard p.valid
  return p.xor

end Iroha.Isi.Finance.Oracle.Fee
