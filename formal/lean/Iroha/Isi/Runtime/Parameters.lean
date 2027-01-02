import Iroha.Isi.VotingUpgrade
import Iroha.Isi.Registry.TriggerPolicy

/-! Tables and shared checks of SetParameter. Custom payloads are naturals with typed projections;
their canonical decoding and the complete parameter-graph admission are parameters. Configuration
events are not table state. -/

namespace Iroha.Isi.Runtime.Parameters

structure Sumeragi where
  drift : Nat
  dueLag : Nat
  retry : Nat
  exec : Nat
  apply : Nat
  maxBlockBytes : Nat
  epochLength : Nat
  demotion : Nat
  cadence : Nat
  deriving DecidableEq

/-- `SumeragiParameter`; `NonZero` payloads are checked by their type. -/
inductive SumeragiKey
  | drift | dueLag | retry | exec | apply | maxBlockBytes | epochLength | demotion
  deriving DecidableEq

def Sumeragi.set (s : Sumeragi) (v : Nat) : SumeragiKey → Sumeragi
  | .drift => { s with drift := v }
  | .dueLag => { s with dueLag := v }
  | .retry => { s with retry := v }
  | .exec => { s with exec := v }
  | .apply => { s with apply := v }
  | .maxBlockBytes => { s with maxBlockBytes := v }
  | .epochLength => { s with epochLength := v }
  | .demotion => { s with demotion := v }

/-- `ExecutionOutputPolicyV1`, with the trigger capacities it carries. -/
structure Output where
  policy : Nat
  maxPipeline : Nat
  maxTime : Nat
  deriving DecidableEq

structure Block where
  maxTransactions : Nat
  maxTime : Nat
  output : Output
  fastpq : Nat
  deriving DecidableEq

inductive BlockParam
  | maxTransactions (v : Nat) | maxTime (v : Nat) | output (o : Output) | fastpq (v : Nat)

inductive TxKey
  | signatures | instructions | bytecode | txBytes | decompressed | depth | ttl | heightTtl | sequence
  deriving DecidableEq

inductive ContractKey | fuel | memory | executionDepth | outputItems | outputBytes deriving DecidableEq

/-- The committed NPoS fields that are immutable after installation. -/
structure Npos where
  xor : Nat
  evidence : Nat
  slashing : Nat
  epochLength : Nat
  deriving DecidableEq

structure Clock where
  workUnits : Nat
  lag : Nat
  deriving DecidableEq

structure FeePolicy where
  asset : Nat
  custody : Nat
  deriving DecidableEq

structure State where
  height : Nat
  /-- `block_hashes.is_empty()`. -/
  noHistory : Bool
  /-- The original signed Global genesis header, entrypoint and input index match this transaction. -/
  authenticatedGlobalInput : Bool
  sumeragi : Sumeragi
  block : Block
  transaction : TxKey → Nat
  contract : ContractKey → Nat
  executor : ContractKey → Nat
  custom : String → Option Nat
  /-- SCCP parameters exist. -/
  sccp : Bool
  /-- Signed epoch availability layout: largest payload. -/
  layoutMax : Nat
  pipelineTriggers : Nat
  timeTriggers : Nat
  /-- Retained governance locks fit a FASTPQ source policy. -/
  locksFit : Nat → Bool
  /-- Pending upload bytes per authority. -/
  uploads : List (AccountId × Nat)
  /-- The committed or genesis-default root fee scope. -/
  feeScope : Option Nat
  childFounded : Bool
  genesisChild : Option Nat
  lifecycleInstalled : Bool
  recognized : List String
  /-- One-use direct genesis source of the candidate-testing policy: payload and authority. -/
  candidate : Option (Nat × AccountId)
  callback : Bool
  /-- `asset_uid_enrollment::require_active_beneficial` on the Global bucket of an asset and account:
  enrollment does not govern the asset, or the account has an enabled enrollment. -/
  beneficial : AssetDefId → AccountId → Bool
  /-- `backs_privacy_pool`: whether the account is the reserve of a private pool, which only that pool
  can debit. `none` if the retained reserves are unreadable. -/
  poolReserve : AccountId → Option Bool

/-- Projection of the authenticated validator epoch for the executing block. -/
structure VotingEpoch where
  network : Nat
  index : Nat
  npos : Bool
  incumbent : VotingUpgrade.Suite

structure VotingInputs where
  network : Nat
  /-- The ready schedule at this height, absent if unavailable or invalid. -/
  ready : Nat → Option VotingEpoch
  /-- Closed payload decoding. Order geometry is checked separately, including for prior orders. -/
  decode : Nat → Option VotingUpgrade.Order
  /-- The unique payload token for the exact JSON string `"v1"`. -/
  pqV1 : Nat

/-- The qualified attempt latency, committed fast-pause hold, and canonical default payloads
used by `check_continuity`. Qualification against the executing world is an input. -/
structure SccpService where
  bound : Nat
  hold : Nat
  defaultPolicy : String → Nat

def SccpService.covered (q : SccpService) : Bool :=
  q.bound != 0 && decide (q.bound < u64Max) && decide (q.bound ≤ q.hold)

structure Env where
  /-- Admission of the complete successor parameter graph. -/
  admits : State → Bool
  outputOk : Nat → Bool
  outputTime : Nat → Nat → Bool
  fastpqOk : Nat → Nat → Bool
  npos : Nat → Option Npos
  clock : Nat → Option Clock
  codeCap : Nat → Option Nat
  cadence : Nat → Option Nat
  fee : Nat → Option FeePolicy
  /-- Decode the fee sink and the sponsor custody account of a `RootFeePolicy` payload. -/
  feeAccounts : Nat → Option (AccountId × AccountId)
  /-- Decode the canonical I105 account from the SCCP operator custom parameter. -/
  operatorAccount : Nat → Option AccountId
  /-- Decode the JSON array of canonical I105 accounts from the trigger registration parameter. Its
  length and repetitions are checked by `TriggerPolicy.read`. -/
  registrars : Nat → Option (List AccountId)
  /-- Decode the staking asset, escrow and slash sink of a `PublicLaneStakingPolicy` payload. -/
  stakingCustody : Nat → Option (AssetDefId × AccountId × AccountId)
  /-- Validate the proposed root policy in the executing selection. A signed
  private root with sponsorship selected requires distinct sink and vault accounts. -/
  feeScopeOk : Nat → Nat → Bool
  /-- Typed canonical decoding and validation of a runtime policy payload. -/
  policyOk : String → Nat → Bool
  /-- Typed decoding and transition of every other typed identity, from its committed predecessor.
  On a root founded with `runtime_private_swap_foundation_v1`, `runtime_sccp_foundation_v1`,
  `runtime_sorafs_reliability_foundation_v1`, `runtime_citizen_referenda_foundation_v1`,
  `runtime_sccp_citizen_referenda_foundation_v1`, `runtime_npos_election_foundation_v1`,
  `runtime_sccp_testnets_foundation_v1`, `runtime_sccp_testnets_citizen_referenda_foundation_v1`,
  `runtime_commission_only_foundation_v1`,
  `runtime_axt_source_receipts_foundation_v1` or any other
  name that `names_global_foundation` accepts, this includes, for that name, the original
  `genesis_runtime_foundation` transaction, Global scope, network, selection and payload checks.
  The Rust caller supplies that authenticated context. A later governed activation leaves the
  same name subject to ordinary custom parameter admission. The accounts that a staking policy
  names are checked by `stakingGuards`. -/
  typedOk : String → State → Option Nat → Nat → Bool
  /-- The private-settlement update with its schedule height set to the executing height. -/
  schedule : Nat → Nat → Nat
  voting : VotingInputs
  qualified : State → Option SccpService

/-- Genesis can assemble the signed inputs in either order. -/
def protectedService (e : Env) (s : State) : Option SccpService :=
  if s.height == 1 || !s.sccp then none else e.qualified s

def canSet : Perm := ⟨"CanSetParameters", []⟩
def canSetHijiri : Perm := ⟨"CanSetHijiriParameters", []⟩

def initialGenesis (s : State) : Bool := s.height == 1 && s.noHistory

/-- Initial-executor admission of an ordinary parameter. -/
def admission (p : Perm) (a : AccountId) (w : World State) : Guards :=
  [(initialGenesis w.fam || w.authz.holds a p, .unauthorized)]

def driftBound : Nat := 60000
def heapMax : Nat := 1048576
def sccpMinEpoch : Nat := 3600000
def portableCodeMax : Nat := 2147483647

/-- `validate_due_work_clock_policy`. -/
def clockPolicy (lag drift cadence : Nat) : Bool :=
  decide (drift ≤ driftBound) && cadence != 0 && decide (2 * drift ≤ u64Max) && decide (4 * cadence ≤ u64Max) &&
    decide (2 * drift + 4 * cadence ≤ u64Max) && decide (2 * drift + 4 * cadence ≤ lag)

/-- `ChainParamsRecord::validate` under the transport limit of 16 MiB plus two frame overheads. -/
def chainOk (s : Sumeragi) : Bool :=
  decide (s.cadence ≤ s.retry) && s.retry != 0 && decide (s.maxBlockBytes ≤ 16777216)

def sccpEpoch (epoch cadence : Nat) : Bool :=
  decide (epoch * cadence ≤ u64Max) && decide (sccpMinEpoch ≤ epoch * cadence)

/-- `GovernanceClockParametersV1::validate`. -/
def clockOk (c : Clock) (drift cadence : Nat) : Bool :=
  decide (2 * drift ≤ u64Max) && decide (4 * cadence ≤ u64Max) && decide (2 * drift + 4 * cadence ≤ u64Max) &&
    decide (43 ≤ c.workUnits) && decide (c.workUnits ≤ 4096) && decide (2 * drift + 4 * cadence ≤ c.lag)

/-- `clock_parameters`: the committed governance clock, or the release default. -/
def committedClock (e : Env) (dflt : Clock) (s : State) : Option Clock :=
  match s.custom "governance_clock_v1" with
  | some p => e.clock p
  | none => some dflt

def committedNpos (e : Env) (s : State) : Option (Option Npos) :=
  match s.custom "sumeragi_npos_parameters" with
  | some p => (e.npos p).map some
  | none => some none

end Iroha.Isi.Runtime.Parameters
