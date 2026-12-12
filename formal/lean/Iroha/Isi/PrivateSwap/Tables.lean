import Iroha.Isi.Privacy.SettlementGovernance

/-!
# Private priced settlement: tables, rules and shared plans

The `iroha.private_swap.v1` addition (`specs/private_swap.md`) carries a payment-versus-payment swap
between two private data spaces. Its two legs are ordinary private-settlement legs on the shared
note tables. One APX1 proof ties their hidden amounts to a liquidity provider's committed book (a
swap pool). The five handlers (`crates/iroha_core/src/smartcontracts/isi/private_swap.rs`) consume
the one-use signed carrier, then delegate to the World execution in
`crates/iroha_core/src/state/private_swap_execution.rs`, which stages the infallible write set of a
pure planner (`crates/iroha_core/src/private_swap/planner.rs`).

Every refusal of these handlers is the same redacted `InvariantViolation`, and a refused
transaction writes nothing. The models therefore have one error class, and their success
conditions are conjunctions. The planners' order of checks only selects the internal error.

What the models leave to `Rules`: canonical encodings and identifiers, digests, the APX1
swap-statement check, Prepare and Commit certificate verification, the ladder arithmetic, shape
validators, the committed admission limits, and the note relation's `apply_certified_delta`.
What is explicit: the carrier binding and its frame bound, the transaction position, the swap-pool,
head-lock, transition and priced-bundle tables, the eighteen shared resource-lock rows with the
derived owner count, the replay keys of both legs with their in-bundle uniqueness, and the
publication of a completed settlement into the shared note tables.

The shared note tables are those of `Iroha.Isi.Privacy.Settlement.State` (`notes`, of type `Notes`): governed note
pools, root provenance, the projection of locked note-pool heads, and the per-receipt leg log that
the policy rotation reads. A priced completion appends its height and both leg keys to that log,
which is how the rotation model refuses a note-pool rotation at the height of a priced completion
on that pool (`rotate_private_settlement_pool_policy_v1`).
-/

namespace Iroha.Isi.PrivateSwap

open Iroha.Isi.Privacy (putRow)
open Iroha.Isi.Privacy.Settlement (Route PoolKey Pool Governance Crypto Origin routeActive admittedNow)

/-- The shared private-settlement note tables. -/
abbrev Notes := Iroha.Isi.Privacy.Settlement.State

/-- `SwapHeadV1`: the public pool head. -/
structure Head where
  epoch : Nat
  rank : Nat
  root : Nat
  deriving DecidableEq, Inhabited

/-- `SwapAssetBindingV1`: one side's route, note pool and governed asset binding commitment. -/
structure Side where
  route : Route
  notePool : Nat
  asset : Nat
  deriving DecidableEq

/-- `SwapPoolConfigV1`. The ladder parameters are one value read only through `Rules`. -/
structure Config where
  pool : Nat
  base : Side
  quote : Side
  ladder : Nat
  deriving DecidableEq

/-- `SwapPoolRecordV1`. -/
structure PoolRecord where
  owner : AccountId
  nonce : Nat
  config : Config
  configDigest : Nat
  initial : Head
  head : Head
  deriving DecidableEq

/-- `LedgerPositionV1`: block height and entrypoint index. -/
structure Position where
  height : Nat
  index : Nat
  deriving DecidableEq

/-- The derived lexicographic order of `LedgerPositionV1`. -/
def Position.before (a b : Position) : Bool :=
  decide (a.height < b.height) || (a.height == b.height && decide (a.index < b.index))

/-- `SwapTransitionCauseV1`. -/
inductive Cause where
  | lpUpdate (transaction : Nat)
  | settlement (bundle receipt : Nat)
  deriving DecidableEq

/-- `SwapTransitionRecordV1`, keyed by pool and old epoch: at most one successor per head. -/
structure Transition where
  old : Head
  new : Head
  position : Position
  cause : Cause
  deriving DecidableEq

/-- `SwapHeadLockV1`: the registered bundle holding a swap pool. -/
structure HeadLock where
  predecessor : Head
  bundle : Nat
  prepared : Nat
  deriving DecidableEq

/-- `RegisterPrivateSwapPoolV1`. -/
structure RegisterPool where
  config : Config
  nonce : Nat
  head : Head
  deriving DecidableEq

/-- `UpdatePrivateSwapPoolV1`; `successor` is `instruction.successor()`, absent when it cannot be
formed. -/
structure UpdatePool where
  pool : Nat
  configDigest : Nat
  expected : Head
  successor : Option Head
  deriving DecidableEq

/-- One encrypted output: its recipient and the rest of its body. -/
structure Output where
  recipient : Nat
  payload : Nat
  deriving DecidableEq

/-- `PrivateSettlementDeltaV1` as the ledger reads it. `body` is everything else that
`apply_certified_delta` reads. -/
structure Delta where
  route : Route
  pool : Nat
  oldEpoch : Nat
  oldRoot : Nat
  nullifiers : List Nat
  outputs : List Nat
  encrypted : List Output
  body : Nat
  deriving DecidableEq

/-- The swap term of the priced intent: pool, configuration digest and predecessor head. -/
structure Swap where
  pool : Nat
  configDigest : Nat
  predecessor : Head
  deriving DecidableEq

/-- `PricedPrepareBarrierV1` as the ledger reads it. `successor` is
`swap_statement.successor()`; `legs` are the manifest's leg routes; `evidence` is the manifest,
the swap statement and its digest and both Prepare certificates, read only through `Rules`. -/
structure Barrier where
  bundle : Nat
  prepared : Nat
  network : Nat
  sponsor : AccountId
  context : Nat
  expiry : Nat
  swap : Swap
  successor : Option Head
  legs : List Route
  deltas : List Delta
  evidence : Nat
  deriving DecidableEq

/-- `PricedPhaseCertificateV1`: the bundle and network of its body, the rest through `Rules`. -/
structure Cert where
  bundle : Nat
  network : Nat
  evidence : Nat
  deriving DecidableEq

/-- `PricedCommitRecordV1`. -/
structure Record where
  cert : Cert
  position : Position
  deriving DecidableEq

/-- The two Commit slots of a registration, by leg ordinal. -/
abbrev Slots := Option Record × Option Record

def Slots.get (s : Slots) (i : Nat) : Option Record := if i == 0 then s.1 else s.2

def Slots.set (s : Slots) (i : Nat) (r : Record) : Slots :=
  if i == 0 then (some r, s.2) else (s.1, some r)

/-- `PricedRegistrationV1`; `revisions` are the note pools' governance digests at registration. -/
structure Registration where
  barrier : Barrier
  registeredAt : Position
  recorded : Slots
  revisions : List Nat
  deriving DecidableEq

/-- `PricedSettlementReceiptV1`. -/
structure Receipt where
  barrier : Barrier
  registeredAt : Position
  commits : Record × Record
  finalizedAt : Position
  successor : Head
  revisions : List Nat
  deriving DecidableEq

/-- `PricedSettlementReleaseV1`. -/
structure Release where
  barrier : Barrier
  registeredAt : Position
  recorded : Slots
  releasedAt : Position
  revisions : List Nat
  deriving DecidableEq

/-- `PricedBundleStateV1`. -/
inductive Bundle where
  | registered (r : Registration)
  | completed (r : Receipt)
  | released (r : Release)
  deriving DecidableEq

/-- `PrivateSettlementStagedLockKeyV1`: the shared resource-lock table of both settlement kinds. -/
inductive LockKey where
  | bundle (id : Nat)
  | poolHead (key : PoolKey) (epoch root : Nat)
  | nullifier (key : PoolKey) (nullifier : Nat)
  | output (key : PoolKey) (commitment : Nat)
  | recipient (id : Nat)
  deriving DecidableEq

/-- `PrivateSettlementStagedLockRecordV1`. An ordinary barrier row is not read by this family. -/
inductive LockRec where
  | barrier (digest : Nat)
  | resource (bundle prepared ordinal : Nat)
  deriving DecidableEq

/-- `PrivateSettlementFinalizationReferenceV1`. -/
structure Ref where
  bundle : Nat
  receipt : Nat
  ordinal : Nat
  height : Nat
  deriving DecidableEq

/-- `PrivateSwapCarrierKindV1`. -/
inductive Kind where
  | registerPool
  | updatePool
  | registerPrepare
  | recordCommit
  | releaseExpired
  deriving DecidableEq

/-- `PrivateSwapCarrierBindingV1`: the exact signed instruction, its frame size and use. -/
structure Carrier where
  kind : Kind
  instruction : Nat
  bytes : Nat
  consumed : Bool
  deriving DecidableEq

/-- `PrivateSwapEventV1`, journaled in the producing transaction. -/
inductive Event where
  | poolRegistered (pool configDigest : Nat) (head : Head)
  | poolUpdated (pool : Nat) (old new : Head)
  | prepareRegistered (bundle prepared pool expiry : Nat)
  | commitRecorded (bundle ordinal body : Nat)
  | completed (bundle receipt pool : Nat) (successor : Head)
  | released (bundle prepared : Nat)
  deriving DecidableEq

/-- The tables the five handlers read and write. -/
structure State where
  /-- Shared note tables: context, policy, lanes, governance, note pools, root provenance, the
  locked note-pool heads projected from `staged`, and the per-receipt leg log. -/
  notes : Notes
  /-- `state_transaction.network_id`. -/
  network : Nat
  /-- `current_entrypoint_index`. -/
  index : Option Nat
  /-- `tx_call_hash`. -/
  transaction : Option Nat
  /-- `private_swap_carrier_binding`. -/
  carrier : Option Carrier
  /-- `validate_private_settlement_committee_authority_v1` on the committed world, by authority
  and authority-context height. -/
  committees : Nat → Nat → Bool
  /-- `world.private_settlement_nullifiers`. -/
  nullifiers : PoolKey × Nat → Option Ref
  /-- `world.private_settlement_outputs`. -/
  outputs : PoolKey × Nat → Option (Ref × Output)
  /-- `world.private_settlement_recipient_index`. -/
  recipients : Nat → Option Ref
  /-- `world.private_settlement_staged_locks`, shared with ordinary settlement. -/
  staged : List (LockKey × LockRec)
  /-- `world.private_settlement_lock_counts`: the derived per-owner row count. -/
  counts : Nat → Option Nat
  /-- An ordinary receipt or abort exists under this identifier. -/
  terminals : Nat → Bool
  /-- `world.private_swap_pools`. -/
  pools : Nat → Option PoolRecord
  /-- `world.priced_settlement_bundles`. -/
  bundles : Nat → Option Bundle
  /-- `world.private_swap_head_locks`. -/
  headLocks : Nat → Option HeadLock
  /-- `world.private_swap_transitions`, keyed by pool and old epoch. -/
  transitions : Nat × Nat → Option Transition
  /-- `private_swap_events` of the executing transaction. -/
  events : List Event

/-- Encodings, digests, verifiers and validators the handlers call. -/
structure Rules where
  crypto : Crypto
  /-- `private_swap_carrier_instruction_identity_v1` of each kind; encoding can fail. -/
  poolIdentity : RegisterPool → Option Nat
  updateIdentity : UpdatePool → Option Nat
  prepareIdentity : Barrier → Option Nat
  commitIdentity : Cert → Option Nat
  releaseIdentity : Nat → Nat → Option Nat
  /-- `current_limits.max_carrier_bytes` of the committed private-settlement policy, when readable. -/
  carrierBytes : Notes → Option Nat
  /-- `ensure_private_settlement_continuation_v1`: the profile and a structurally valid committed
  policy, so a later admission closure cannot strand a registered bundle. -/
  continuation : Notes → Bool
  /-- `RegisterPrivateSwapPoolV1::validate`. -/
  registerValid : RegisterPool → Bool
  /-- `private_swap_pool_id_v1` of network, owner and nonce; encoding can fail. -/
  poolId : Nat → AccountId → Nat → Option Nat
  /-- `ladder_config_is_admitted_v1`. -/
  ladder : Config → Bool
  /-- `SwapPoolConfigV1::digest`. -/
  configDigest : Config → Nat
  /-- `SwapPoolRecordV1::validate` for the network. -/
  recordValid : Nat → PoolRecord → Bool
  /-- `UpdatePrivateSwapPoolV1::validate`. -/
  updateValid : UpdatePool → Bool
  /-- `SwapHeadV1::validate_for` the configuration. -/
  successorValid : Config → Head → Bool
  /-- `verify_priced_prepare_barrier_v1`: structure and both Prepare certificates. -/
  barrierVerified : Barrier → Bool
  /-- `validate_private_settlement_sponsor_v1`. -/
  sponsorValid : AccountId → Bool
  /-- The committed private-settlement policy is readable and its `validate_admission` admits two
  legs with the barrier's context and expiry at the block height, under the pending deadline. -/
  admits : Notes → Barrier → Bool
  /-- `PricedPrivateSettlementV1::validate_against_config`. -/
  manifestAgrees : Barrier → Config → Bool
  /-- `check_private_swap_statement_digest_v1` with the linked APX1 proof system. -/
  statementOk : Barrier → Config → Bool
  /-- `authority_for_leg`. -/
  authority : Barrier → Nat → Option Nat
  /-- `quorum_equivalent_to`. -/
  quorumEquivalent : Barrier → Barrier → Bool
  /-- `PricedRegistrationV1::validate_shape`. -/
  registrationValid : Registration → Bool
  /-- `apply_certified_delta(delta, governance, context, expiry, height)`: the successor note pool
  derived from the current one; the delta's own new root is not trusted. -/
  apply : Pool → Governance → Delta → Nat → Nat → Nat → Option Pool
  /-- `PricedPhaseCertificateV1::validate_shape`. -/
  certShape : Cert → Bool
  /-- `verify_priced_commit_certificate_v1`: the leg ordinal of a verified Commit certificate. -/
  commitOrdinal : Barrier → Cert → Option Nat
  /-- The certificate body digest. -/
  bodyDigest : Cert → Option Nat
  /-- `PricedSettlementReceiptV1::validate_shape`. -/
  receiptValid : Receipt → Bool
  /-- `PricedSettlementReceiptV1::digest`. -/
  receiptDigest : Receipt → Option Nat
  /-- `PricedSettlementReleaseV1::validate_shape`. -/
  releaseValid : Release → Bool
  /-- Encoding of a finalization reference in the root provenance. -/
  reference : Ref → Nat

/-- `PrivateSettlementPoolKeyV1::new`: the zero lane incarnation (`Hash::prehashed([0; 32])`, here
one) and the zero pool id are refused. -/
def keyOf (route : Route) (pool : Nat) : Option PoolKey :=
  if route.incarnation == 1 || pool == 0 then none else some ⟨route, pool⟩

/-- `priced_execution_context_v1`: the block height and the `u32` entrypoint index. -/
def position (s : State) : Option Position :=
  s.index.bind fun i => if i < 2 ^ 32 then some ⟨s.notes.ctx.height, i⟩ else none

/-- `PRICED_SETTLEMENT_MAX_CONTINUATION_TRANSACTION_BYTES_V1`. -/
def continuationBytes : Nat := 64 * 1024

/-- `consume_private_swap_carrier_binding_v1`: never in genesis; the bound is the committed carrier
limit for a priced registration and the continuation frame for the other four kinds; the exact
signed instruction, once. -/
def consume (r : Rules) (s : State) (kind : Kind) (identity : Option Nat) : Option Carrier := do
  let id ← identity
  if s.notes.ctx.height ≤ 1 then none else
  let c ← s.carrier
  let bound ← if c.kind == .registerPrepare then r.carrierBytes s.notes else some continuationBytes
  if c.kind != kind || c.instruction != id || bound == 0 || decide (bound < c.bytes) || c.consumed then
    none else
  some {c with consumed := true}

def lookup (rows : List (LockKey × LockRec)) (k : LockKey) : Option LockRec :=
  (rows.find? (fun row => row.1 == k)).map Prod.snd

/-- Note-pool keys of the pool-head rows: the projection the rotation model reads. -/
def heads (rows : List (LockKey × LockRec)) : List PoolKey :=
  rows.filterMap fun row => match row.1 with
    | .poolHead key _ _ => some key
    | _ => none

/-- Replace the staged rows and their head projection together. -/
def State.withRows (s : State) (rows : List (LockKey × LockRec)) : State :=
  {s with staged := rows, notes := {s.notes with lockedHeads := heads rows}}

/-- One leg's rows: its note-pool head, nullifiers, outputs and recipients, owned by the bundle with
the prepared digest and the leg ordinal. -/
def legRows (b : Barrier) (d : Delta) (i : Nat) : Option (List (LockKey × LockRec)) := do
  let key ← keyOf d.route d.pool
  let owner := LockRec.resource b.bundle b.prepared i
  return ((LockKey.poolHead key d.oldEpoch d.oldRoot :: d.nullifiers.map (LockKey.nullifier key)) ++
    d.outputs.map (LockKey.output key) ++ d.encrypted.map (fun o => LockKey.recipient o.recipient)).map
      (·, owner)

/-- `PRICED_SETTLEMENT_RESOURCE_LOCKS_V1`: two legs of nine rows. -/
def resourceLocks : Nat := 18

/-- `priced_staged_lock_records_v1`: distinct keys and exactly eighteen rows. -/
def lockRows (b : Barrier) : Option (List (LockKey × LockRec)) := do
  let rows := (← b.deltas.zipIdx.mapM fun (d, i) => legRows b d i).flatten
  if decide (rows.map Prod.fst).Nodup && rows.length == resourceLocks then some rows else none

/-- `expected_head_lock_v1`. -/
def headLockOf (b : Barrier) : HeadLock := ⟨b.swap.predecessor, b.bundle, b.prepared⟩

/-- `exact_priced_lock_keys_v1`: every expected row with its exact value, the derived count equal
to the expected count (so no extra row), no ordinary bundle row, and this registration's swap-pool
lock. -/
def exactLocks (s : State) (b : Barrier) : Option (List LockKey) := do
  let rows ← lockRows b
  if s.counts b.bundle == some rows.length && rows.all (fun row => lookup s.staged row.1 == some row.2) &&
      (lookup s.staged (.bundle b.bundle)).isNone && s.headLocks b.swap.pool == some (headLockOf b) then
    some (rows.map Prod.fst) else none

/-- One planned note leg: the successor pool, its root key, the finalization reference and every
replay key, with the note pool's governance digest. -/
structure Leg where
  key : PoolKey
  next : Pool
  root : PoolKey × Nat × Nat
  ref : Ref
  nullifiers : List (PoolKey × Nat)
  outputs : List ((PoolKey × Nat) × Output)
  revision : Nat

def Leg.recipients (l : Leg) : List Nat := l.outputs.map (·.2.recipient)

/-- `plan_note_leg_v1` against the tables: the governed pool, its independently derived successor,
a vacant root and vacant replay keys. -/
def planLeg (r : Rules) (s : State) (b : Barrier) (height digest : Nat) (d : Delta) (i : Nat) :
    Option Leg := do
  let key ← keyOf d.route d.pool
  let g ← s.notes.governance key
  let p ← s.notes.pools key
  let next ← r.apply p g d b.context b.expiry height
  let root := (key, next.epoch, next.root)
  let outs := (d.outputs.zip d.encrypted).map fun (v, o) => ((key, v), o)
  if (s.notes.origins root).isSome || d.nullifiers.any (fun n => (s.nullifiers (key, n)).isSome) ||
      outs.any (fun (k, o) => (s.outputs k).isSome || (s.recipients o.recipient).isSome) then none else
  some ⟨key, next, root, ⟨b.bundle, digest, i, height⟩, d.nullifiers.map (key, ·), outs, g.current.digest⟩

/-- `plan_note_legs_v1`: every leg, with pools, nullifiers, outputs and recipients distinct across
the bundle (the planner's `seen` sets). -/
def planLegs (r : Rules) (s : State) (b : Barrier) (height digest : Nat) : Option (List Leg) := do
  let legs ← b.deltas.zipIdx.mapM fun (d, i) => planLeg r s b height digest d i
  if decide (legs.map Leg.key).Nodup && decide (legs.flatMap Leg.nullifiers).Nodup &&
      decide ((legs.flatMap Leg.outputs).map Prod.fst).Nodup &&
      decide (legs.flatMap Leg.recipients).Nodup then some legs else none

/-- Publish one leg: successor pool, settlement provenance of its root, and every replay key. -/
def publish (r : Rules) (s : State) (l : Leg) : State :=
  {s with
    notes := {s.notes with
      pools := putRow s.notes.pools l.key (some l.next)
      origins := putRow s.notes.origins l.root (some (.settlement (r.reference l.ref)))}
    nullifiers := fun k => if l.nullifiers.contains k then some l.ref else s.nullifiers k
    outputs := fun k => match l.outputs.find? (·.1 == k) with
      | some (_, o) => some (l.ref, o)
      | none => s.outputs k
    recipients := fun k => if l.recipients.contains k then some l.ref else s.recipients k}

/-- `release_priced_locks_v1`: exactly the registered rows, the owner count and the pool lock. -/
def releaseLocks (s : State) (bundle pool : Nat) (keys : List LockKey) : State :=
  {s.withRows (s.staged.filter (fun row => !keys.contains row.1)) with
    counts := putRow s.counts bundle none
    headLocks := putRow s.headLocks pool none}

/-- `note_binding_is_governed_v1`: a native route, an existing note pool, and its governance binds
the configured asset and is active at the block height. -/
def governed (s : State) (side : Side) : Bool :=
  match keyOf side.route side.notePool with
  | none => false
  | some key => routeActive s.notes side.route && (s.notes.pools key).isSome &&
      (s.notes.governance key).any (fun g => g.asset == side.asset && g.current.active s.notes.ctx.height)

end Iroha.Isi.PrivateSwap
