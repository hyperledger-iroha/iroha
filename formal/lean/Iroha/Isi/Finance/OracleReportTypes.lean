import Iroha.Isi.Finance.OracleTypes

/-! Signed observation, window, dispute and economic purpose types. -/
namespace Iroha.Isi.Finance.Oracle.Money

inductive ResultKind where
  | upheld | reduced | frivolous
  deriving DecidableEq
structure Dispute where
  id : UInt64
  feed : String
  slot : UInt64
  request : Digest
  challenger : AccountId
  target : AccountId
  bond : Nat
  evidence : List Digest
  reason : String
  resolved : Option ResultKind := none
  deriving DecidableEq

structure Economics where
  rewardAsset : AssetDefId
  pool : AccountId
  reward : Nat
  slashAsset : AssetDefId
  receiver : AccountId
  outlier : Nat
  error : Nat
  noShow : Nat
  bondAsset : AssetDefId
  defaultBond : Nat
  disputeReward : Nat
  frivolous : Nat

inductive Class where | inlier | outlier | error | noShow | badSignature | dispute deriving DecidableEq
structure Stats where
  inliers : UInt64 := 0
  outliers : UInt64 := 0
  errors : UInt64 := 0
  noShows : UInt64 := 0
  rewards : UInt64 := 0
  slashes : UInt64 := 0
  deriving DecidableEq, Inhabited

structure Observation where
  feed : String
  version : UInt32
  slot : UInt64
  provider : AccountId
  connector : String
  connectorVersion : UInt32
  request : Digest
  outcome : Sum Value ErrorCode
  timestamp : Option UInt64
  signature : List UInt8
  deriving DecidableEq

structure WindowKey where
  feed : String
  version : UInt32
  slot : UInt64
  request : Digest
  deriving DecidableEq
structure Window where
  version : UInt32
  request : Digest
  slot : UInt64
  /-- BTreeMap traversal before the secondary sort by the provider in the observation body. -/
  observations : List (AccountId × Observation)
  deriving DecidableEq

inductive Purpose where
  | bond (id : UInt64)
  | reward (feed : String) (version : UInt32) (slot : UInt64) (request : Digest) (a : AccountId) (qty : Nat)
  | penalty (feed : String) (version : UInt32) (slot : UInt64) (request : Digest) (a : AccountId) (cls : Class) (qty : Nat)
  | escrow (id : UInt64) (src dst : AssetKey) (qty : Nat)
  deriving DecidableEq
structure Codec where
  binding : Purpose → Option (List UInt8)
  directHash : Purpose → List UInt8 → AccountId → AssetKey → AssetKey → Nat → Option Nat
  disputeId : String → UInt64 → Digest → AccountId → AccountId → UInt64
  observationHash : Observation → Digest
  encodedLength : Value → Option Nat

end Iroha.Isi.Finance.Oracle.Money
