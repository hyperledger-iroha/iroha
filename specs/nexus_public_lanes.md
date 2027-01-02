---
title: SORA Nexus Public Lane Staking
description: NX-9 specification for permissionless validator admission, stake accounting, and automatic funded rewards.
---

# SORA Nexus Public Lane Staking (NX-9)

Status: In progress; candidate admission and reward custody are implemented, production committee rotation remains unqualified (September 2026).
Owners: Economics WG / Governance WG / Core Runtime
Roadmap ref: NX-9 – Public lane staking & reward module

This note captures the canonical data model, instruction surface, governance
controls, and operational hooks for the SORA Nexus public-lane staking program. The
goal is to let permissionless validators join the public lanes, bond stake,
service blocks, and receive rewards while governance maintains deterministic
slashing/runbook levers.

The implementation lives in:

- Data model types: `crates/iroha_data_model/src/nexus/staking.rs`
- Committed monetary policy: `crates/iroha_data_model/src/block/consensus/staking_policy.rs`
- ISI definitions: `crates/iroha_data_model/src/isi/staking.rs`
- Core instruction execution and custody:
  `crates/iroha_core/src/smartcontracts/isi/staking.rs`

Stake instructions lock the network XOR identity committed in NPoS parameters by
withdrawing from the `stake_account`/`staker` into the bonded escrow named by
`PublicLaneStakingPolicy.stake_escrow_account_id`. Slashes debit the retained
escrow and credit `PublicLaneStakingPolicy.slash_sink_account_id`, and unbonds return
funds to the originating account once both their timestamp and evidence-liability
height have elapsed. A matured pending unbond remains claimable until finalised.

Signed genesis explicitly authors the complete `public_lane_staking_v1` custom
parameter for both permissioned and NPoS roots. Execution borrows the typed policy
from the block's original parameter cut; an update in that block becomes visible
to staking operations in the next block. Genesis execution uses its authenticated
original policy source. New monetary operations use the committed canonical asset
and custody identities, while existing liabilities retain their original asset,
escrow and scope until discharged. Node configuration cannot supply monetary terms.

## 1. Ledger State & Types

### 1.1 Validator Records

`PublicLaneValidatorRecord` tracks the canonical state for each validator:

| Field | Description |
|-------|-------------|
| `lane_id: LaneId` | Lane the validator services. |
| `validator: AccountId` | Authority account used for staking, governance, and reward accounting. |
| `peer_id: PeerId` | Consensus and transport peer identity bound to the validator record. |
| `stake_account: AccountId` | Canonical self-bond account; it must equal `validator`. |
| `total_stake: Quantity` | Self stake + approved delegations. |
| `self_stake: Quantity` | Stake provided by the validator. |
| `metadata: Metadata` | Signed nomination terms and descriptive information. Omit the commission for self-only staking. |
| `status: PublicLaneValidatorStatus` | Lifecycle (pending, active, awaiting readiness, exiting, exited or slashed). The `PendingActivation` payload encodes the exact activation height. |
| `activation_height: u64` | Inclusive first height at which the validator may be elected; it is fixed when activation is scheduled. |
| `deactivation_height: Option<u64>` | Exclusive first height no longer covered by the validator binding; `None` denotes an open tenure. |

Stake and signed monetary amounts use `Quantity`, the canonical nominal non-negative decimal type. Deposits and signed staking and reward payments require positive whole multiples of 10⁻⁹ XOR. Both monetary legs use global balances of the same asset definition. Core checks that definition against committed network XOR. Funded reward accounting uses checked integer XOR minor units and retains complete `Quantity` stake weights. Signed `Numeric` values are reserved for genuine rates, ratios, and deltas and enter staking calculations only through explicit arithmetic boundaries.

`PublicLaneValidatorStatus` enumerates lifecycle phases:

- `PendingActivation(height)` — scheduled for election eligibility at the exact
  inclusive `activation_height` carried by the tuple payload.
- `Active` — participates in consensus during its exact-height tenure and can
  collect rewards.
- `AwaitingReadiness(epoch)` — excluded from fresh elections until the owner and same peer sign a renewal bound to the certified cancellation cutoff.
- `Exiting { releases_at_ms }` — unbonding; prior entitlements remain payable and
  any retained authenticated service uses its contemporaneous eligible exposure.
- `Exited` — the release timestamp has passed; the retained tenure and custody
  gates still control consensus removal and pruning.
- `Slashed { slash_id }` — governance slashing event recorded for audits.

Consensus eligibility is the half-open exact-height tenure
`[activation_height, deactivation_height)`. A missing `deactivation_height`
leaves the upper bound open. These boundaries, rather than a lifecycle label,
are authoritative for election and historical evidence checks, so a status
transition cannot rewrite an already frozen roster. Pending validators are
promoted automatically when the current block reaches `activation_height`, and
the activation metrics counter
(`nexus_public_lane_validator_activation_total`) records the promotion alongside
the status change.

For stake-elected public lanes the validator authority account and live peer
identity are intentionally decoupled. `validator` remains the staking/governance
identity, while `peer_id` is the authoritative routing and consensus identity.
Torii and stake-derived roster selection read the stored `peer_id` directly and
must not infer a peer from `validator` account signatories.

### 1.2 Stake Shares & Unbonding

Delegators (and validators topping up their own bond) are modelled via
`PublicLaneStakeShare`:

- `bonded: Quantity` — live bonded amount.
- `lots: BTreeMap<u64, Quantity>` records inclusive first liable root heights.
  Registration starts at activation. A top-up starts at the later of the next
  root height and activation, with initial genesis deposits effective at genesis.
  The oldest lots move into each withdrawal. Each position and each withdrawal
  retains at most 64 starts. At capacity, a deposit can merge the newest
  contiguous group of two or more mature starts that no retained lane or SCCP
  assignment distinguishes. The group moves to its last start. An assignment
  that separates the two most recent starts still permits an earlier safe merge.
  If every mature gap is protected, a deposit requiring a new start fails.
- `pending_unbonds: BTreeMap<Hash, PublicLaneUnbonding>` — pending withdrawals keyed by a
  client-supplied `request_id`.
- `metadata` includes the nominator’s acceptance of the registered terms.

Consensus work is explicitly bounded: one validator may retain at most
`PublicLaneStakingPolicy.max_stake_shares_per_validator` stake-share rows, and one share
may retain at most `PublicLaneStakingPolicy.max_pending_unbonds_per_share` pending
requests. Bond and unbond scheduling reject an operation before mutation when
it would exceed the corresponding bound. The explicit default genesis recipe
authors 256 shares and 8 pending requests per share, bounding one validator to
2,048 pending requests; execution requires the committed values.

Admission uses the parent block's limits. A lower limit can take effect only
if the invocation's final state fits it, including outstanding withdrawals and
one slot for each operator. This check runs after callbacks. Later invocations
in the same block must keep the affected validators within the new limits.
The complete genesis batch, the sealed block carrying a reduction and each
restored state are checked before their stake can feed the next penalty snapshot.
Genesis and every restored state above height zero, including the retained
predecessor, must carry their own signed staking policy even with no deposits.

`PublicLaneUnbonding` holds the deterministic withdrawal schedule (`amount`, `lots`,
`release_at_ms`, `slashable_through_height`, and `liability_release_height`).
`GET /v1/nexus/public-lanes/{lane}/stake` returns `lots` on both the bonded
share and each pending withdrawal, in increasing `liability_start_height` order.
Each lot has a positive decimal `amount` string. Its height is the inclusive
first root height at which the principal is liable. Wallets can rebuild the
ordered height-to-quantity map and compare `public_lane_unbonding_commitment`
with the request hash of the prepared withdrawal. A matured request remains
claimable until finalisation.

`slashable_through_height` is inclusive. At schedule time the canonical
liability high-water is
`slashable_through_height + evidence_horizon_blocks + slashing_delay_blocks`.
Snapshot restore rejects a stored liability height below this signed formula.
Consensus effects run before ordinary transactions. Withdrawal at the liability
release height therefore follows that height's effects; it still requires the
scheduled timestamp and authenticated committee-obligation release.
Certified retention extends pending operator liability for accepted service.
A nominator’s cutoff is fixed at scheduling, through already frozen service.
Later elections and later lane or SCCP assignments cannot extend it. Original
lane and SCCP obligations and unresolved evidence still protect affected lots.
Authenticated consensus penalties debit liable principal before release.

Lifecycle hooks (runtime enforced):

- `PendingActivation(height)` entries automatically flip to `Active` once the
  current block reaches the exact `activation_height`. Explicit
  `ActivatePublicLaneValidator` calls before that height are rejected.
- Scheduling the last self-bond for withdrawal requests election exit automatically.
  For global seats the actual tenure ends only after certified release of current
  and frozen duties. The exit timestamp, tenure and custody checks all apply.
  Pruning frees the peer and registry slot after all retained positions settle.
  Once a validator is exited or slashed and its tenure has ended, any account may
  schedule the complete refund of a remaining position and finalize matured
  requests. The signed transfer always credits the retained stake owner. No absent
  operator or nominator can therefore hold one of the lane's finite slots.
- Reward entitlement follows authenticated service and historical exposure.
  Later lifecycle labels cannot revoke an already earned entitlement.

### 1.3 Automatic funded rewards

The finalized-service and funded-conversion path is the sole production reward
publisher. `process_finalized_service` preserves the existing gross allocation
by authenticated validator service counts in each Honiara calendar earning month.
`reserve_conversion` reserves only the actual XOR received by the authenticated
conversion, then queues automatic materialization of beneficiary entitlements.
Validators and treasury operators do not supply nominator payout lists.

For every authenticated service height `H`, exposure is the eligible bonded stake
in the committed state at the end of `H`, sampled from the pre-block state of
`H + 1`. Consecutive equal stake maps and rates coalesce into chronological cohorts with
service counts, held in bounded historical pages. Capture seeks the serviced
validator prefixes in both current and undo storage; unrelated staking positions
do not increase the number of rows visited. A validator's gross reward
`G` and total service `T` assign a cohort spanning prior cumulative service `P`
through cumulative service `C` exactly `floor(G*C/T) - floor(G*P/T)` XOR minor
units. Pay the validator `floor(cohort_units * operator_commission_bps / 10000)`
first. Split the balance between self-stake and nominations using complete exact
`Quantity` values: floor each exact ratio, then assign remaining minor units by
largest fractional remainder, with canonical account order breaking ties.
The operator's self-stake and commission use the same original beneficiary
after account recovery and count once against the 256-recipient page limit.
Beneficiary amounts are merged across cohorts and validators. Constant eligible
stakes of 20 / 30 / 50 receive
20 / 30 / 50 from 100 XOR at a zero rate. At 1,000 bps the operator with 20%
self-stake earns 28 XOR and the nominators earn 27 and 45 XOR. A service cohort with zero eligible stake
assigns its entire reward to the validator that earned that service.

A pending unbond does not earn for its scheduling block or later blocks,
independently of its continuing slash liability or committee-retention obligation. A slash
changes eligible exposure from its application block onward; it never rewrites
an earlier earning cohort. A later deposit first earns for its own committed
block and cannot capture prior service. Exit, binding changes, delayed funding
and beneficiary recovery preserve captured exposure and historical beneficiary
identities. Funded rewards remain separate from staking principal and never
implicitly mint XOR. Replayed finalized service and conversion allocations do
not create a second credit.

On restart, the current snapshot and the rollback snapshot each use their own
committed height. If the parent is above genesis and has an active payout
policy, the last processed service height must equal that parent's height,
even when no validator earned service. Before the first eligible parent, this
height must be zero.

All fee credits and service summaries use the UTC instant of midnight on the
first day of the Honiara earning month. After complete parent service capture,
settlement inspects only the earliest queued month per binding per block.
If the calendar month has ended without authenticated service, settlement moves
its SBD from `Pending` to `Unserved` without changing the treasury reserve.
Late credits join that same row until the wallet frontier seals the month.
These funds cannot pay another month's validators or block later conversions.

Conversion reserves its entire funded XOR output and enqueues one durable
allocation cursor. Before customer instructions, each committed block advances
at most one funded exposure page per retained payout binding. A subsequent
conversion for that binding waits until its cursor is exhausted. Reward cursors
create no blocks or transactions: a completely idle chain waits for ordinary
submitted Network work or certified lane merges to produce the next block. Page size
bounds allocation work without limiting the number of stake changes in an earning
month or blocking mandatory slashing. Sealed exposure pages and monetary receipts
remain in the authenticated original blockchain archive. Live state retains
bounded page tails, compact history heads and reconciliation checkpoints, and
unpaid balances. Once a month has ended, its tail body may also leave live state
before delayed funding arrives; accrual reads the original authenticated archive.
The remaining month heads are retired only after the month is fully converted,
every funded credit is materialized, and the durable unsettled-wallet frontier
permits the reward-history closure watermark to pass that month. The frontier
includes open wallets and closed wallets with unsettled active time; queued
original-month fee credits must also be flushed before closure. An empty
pending-conversion balance alone never authorizes retiring month heads. The
watermark rejects later credits and wallet state referring to closed earning
history. Missing archive data defers processing atomically without expiring
entitlements. Original archived receipts remain available for restart
reconciliation and independent verification.

History maintenance examines a fixed number of month candidates with a persistent
round-robin cursor. A month awaiting funding does not prevent retirement of later
completed months. Superseded recovery revisions leave hot state only after the
original recovery block authenticates both predecessor and successor, alongside
compaction of its claims. Current owners and aliases remain available for delayed
entitlements. Signed policy prefixes similarly retire behind an authenticated
registry checkpoint, preserving every schedule still needed by unsettled wallets.
Admission checks the binary evidence budget and canonical JSON parameter limit
independently. Parameter encoding is fallible: an oversized append is rejected
atomically, while a local resource refusal retains its original deferral.

An allocation stays live while its cursor needs it and through the block that
credits the last page. That page's entitlement still needs the allocation for
verification after the cursor disappears. The next compaction retires both.
Restart checks the retained allocation against these references and requires
the full service summary and exposure heads for every unfinished allocation.

The reward ledger verifies the signed sequence of the original beneficiary
and assigns a global receipt number at execution. No public instruction accepts
arbitrary-recipient reward publication. Restart reconciliation and additive
reserve checks cover staking principal and validation-fee custody together.

The public [staking rewards guide](https://docs.iroha.tech/blockchain/staking-rewards.html)
describes earning, automatic accrual and authenticated withdrawal.

## 2. Instruction Catalog

All instructions live under `iroha_data_model::isi::staking`. They derive Norito
encoders/decoders so SDKs can submit the payloads without bespoke codecs.

### 2.0 Exact signed monetary effects

Registration (including candidate registration), bond, final unbond and manual
slash carry a required `PublicLaneMonetaryPlanV1`. Its signature covers the exact
source and destination `AssetId` (including dataspace scope), quantity, validity
height and operation-specific retained state. Registration binds the scheduled
activation height; bond binds activation height and peer; final unbond binds
activation height and the complete pending-request commitment; slash binds
activation height and current slashable exposure. Core recomputes every field
before movement. The instruction fixes reserve direction and quantity.

`network_scope` is either `Network(NetworkId)` or `Genesis`. Genesis is accepted
only during authenticated initial genesis execution. For a committed epoch length
`L` and current height `H`, `H <= valid_until_height <= H + L`; missing parameters
or arithmetic overflow reject. There is no unsigned monetary layout.

DS validation-fee admission collects these signed principal transfers and charges
the active policy per positive transfer. Native staking principal cannot serve as
the fee-coordinate payment. Authenticated funded conversion creates reward
reserves automatically. Opaque VM/deferred code cannot manufacture native
DS staking effects, including zero-payment claims;
signed multisig and proved overlays remain subject to execution-time checks.
Authenticated consensus slashing retains its separate finality-owned capability.

### 2.1 `RegisterPublicLaneValidator`

Registers a validator and bonds an initial stake. The required fields are
`lane_id`, `validator`, `peer_id`, `stake_account`, `initial_stake`, `metadata`,
and `monetary_plan` as defined above. Candidate consent covers this complete
registration, including its exact monetary plan.

Preparation of a registration, candidate application or additional bond checks
the active staking owner at the assumed execution height. A static public lane
that shares its data space with a lower-numbered active stake-elected lane
must use that owner for deposits. Admin-managed lanes cannot accept deposits.
Withdrawals and reward claims keep their original custody bindings.

Validation rules:

- `initial_stake` ≥ `min_self_stake` (governance parameter).
- `peer_id` MUST resolve to a registered world-state peer. Lane `0` requires
  an unbounded `Validator` consensus key and current global topology membership
  for the current tenure. A fresh global peer enters as a candidate through
  `RegisterPublicLaneCandidate` instead. A non-zero participant lane
  requires an unbounded `Committee` key live at the scheduled
  `activation_height`; participant admission never confers global committee
  membership.
- A public lane cannot bind the same `peer_id` to multiple retained validator
  records. Exited records continue to reserve both their validator-capacity
  slot and peer identity while any slashable custody remains.
- The stake-owning validator authorizes registration. Binding a distinct peer
  through this instruction additionally requires peer-management authority;
  ordinary operators use signed `RegisterPublicLaneCandidate` consent.
- Until activation the status is
  `PendingActivation(height)`. Genesis bootstrap registration targets the
  genesis block height. Every non-genesis registration targets the next
  unfrozen election height. A registration executed in an epoch-ending block
  targets the following election, not the immediate successor height, because
  that successor roster was frozen from the block's pre-state.

`RegisterPublicLaneCandidate` is the consented atomic admission form. Its exact
fields are `registration: RegisterPublicLaneValidator`, `activation_height: u64`,
`proof_of_possession: Vec<u8>`, and
`peer_signature: SignatureOf<PublicLaneCandidateAuthorization>`. The peer signs
the protocol domain `iroha.staking.public_lane_candidate.v1`, the genesis-derived
network identity, the complete registration, and the planned activation height.
Core recomputes that boundary from the committed NPoS schedule and the ordinary
consensus-key activation lead; a stale or different boundary fails. Consent
therefore cannot be reused for a later validator tenure.

Fresh identities use BLS-normal PoP and the lane's required consensus-key role.
Admission prepares that key without mutation, checks registration and transfers
initial stake into escrow, then publishes the peer/key and candidate together.
An instruction rejected for insufficient funds cannot leave an unbonded peer,
even before its transaction overlay is discarded. Pre-registered peers retain
their existing lifecycle and must provide the exact PoP of a live, unbounded key.

On lane 0 this admits a fresh peer to the election pool only. It votes after an
election has selected it, its committee has completed beacon preparation and
the incumbent quorum has certified the activation. An identity that is already
registered but outside the current committee is rejected before any custody
write, with `prepared epoch key transition` in the error, so an operator that
left the committee applies again with a fresh peer identity. Fresh committee peers
of an independent nonzero stake-elected lane gain no global voting rights.

An exit records the election from which the validator leaves the pool. It does
not end a seat. While the peer holds a current or frozen committee seat, its
binding, tenure and slashing liability stay in force until a certified boundary
releases that seat. Scheduled withdrawals keep the principal liable for the
same period, and authenticated slashing stays available throughout. If the
remaining pool or an unready target cannot supply the next committee, the
incumbent quorum certifies retention of the current one.

### 2.2 `RebindPublicLaneValidatorPeer`

Repairs a pending `validator -> peer_id` binding or renews a global validator's
readiness after a missed proof.

Validation rules:

- Authority MUST be the `validator` account itself.
- An identity-changing rebind at non-genesis execution height `h` is allowed
  only while the validator is `PendingActivation` and before the pre-state
  freeze: `h + 1 < activation_height`. After this point the peer identity stays
  fixed so evidence resolves against one voting tenure.
- Every rebind MUST carry a replacement-peer signature bound to the exact
  network, validator, lane, activation height, previous peer, and replacement
  peer. This includes a same-peer idempotent request; account or peer-management
  authority cannot substitute for the replacement peer's consent. A distinct
  replacement `peer_id` MUST also satisfy the registration checks (registered
  peer, an unbounded lane-appropriate consensus key live at the scheduled
  activation height, and no duplicate retained lane binding).
- The required `peer_signature` signs `PublicLanePeerBindingAuthorization`.
  Ordinary binding uses the domain `iroha.staking.public_lane_peer_binding.v1`.
  Renewing `AwaitingReadiness(epoch)` requires the same peer and the domain
  `iroha.staking.renew_readiness.v1:<cutoff_hash>`. Core derives the hash from
  the certified cancellation block. Earlier consent cannot renew a later attempt.
- Lane-0 replacements require current membership for the current tenure;
  new global peers enter through a certified epoch transition.
- A valid same-peer renewal changes `AwaitingReadiness` to `Active` for future
  elections. It preserves the cancelled outcome, tenure and custody. Other
  valid same-peer requests leave the record unchanged.

### 2.3 `BondPublicLaneStake`

Bonds additional stake (validator self-bond or delegator contribution).

A validator accepts nominations without an aggregate amount limit by signing
`operator_commission_bps` at registration. The value is an unsigned JSON integer
from 0 through 10,000. Zero opens nominations without commission. At 10,000
the validator receives all service rewards. Omission allows self-bonds only.
The rate stays fixed for that registration. Every third-party bond must sign
the same rate. Quoted numbers and mismatched rates fail.
On `register`, `register-candidate` and `bond`, the CLI encodes
`--operator-commission-bps 500` as a 5% commission. Supply the rate once,
either via the flag or via metadata.

A signature over a bounded amount cannot authorize unlimited nominations.
Restoration rejects registrations and nominations carrying obsolete limits.
A network with such registrations needs a governed transition with renewed
consent or settlement before adopting this contract.

Every nonzero nomination after a voluntary bond or withdrawal must meet
`min_nomination_bond`. A full exit remains possible after a penalty or a floor
increase.
New stake is accepted only for `PendingActivation` and `Active` validators;
terminal or exiting records cannot reacquire custody.
Preparation checks the observed status and whether a new position fits the
validator's share limit. A pending-only position keeps its slot. If the
operator loses its entire self bond, one slot remains reserved for the operator.
Existing positions can receive top-ups at the share limit. For third-party
bonds, preparation checks the registered commission and resulting active
balance. Pending withdrawals do not count toward the minimum. A top-up can be
smaller than the floor when the resulting active balance meets it. Preparation
reserves no slots. Execution independently checks admission and requires the
staker to sign the registered commission.

### 2.4 `SchedulePublicLaneUnbond`

Starts the unbonding timer. Submitters provide a deterministic `request_id`
(recommendation: `blake2b(invoice)`), `amount`, and `release_at_ms`. Runtime verifies the amount ≤ bonded stake and enforces the configured
unbonding period. The timestamp can exceed the minimum delay by at most one
nominal epoch: `epoch_length_blocks` times the block cadence of the committed
`SumeragiParameters`. The same limit applies to `release_at_ms` of
`ExitPublicLaneValidator`. It bounds the time a request can hold a registration,
because a committed release cannot be moved earlier.

A validator's self bond that stays after a withdrawal must meet
`min_validator_stake`, and on lane 0 also `min_self_bond`. Withdraw all of it
otherwise. A smaller remainder could hold a registry slot without election rights.

### 2.5 `FinalizePublicLaneUnbond`

After the timer and evidence-liability height expire, this ISI unlocks the
pending stake and returns it to `staker`. The executor validates the request id,
ensures both release gates are in the past, emits a `PublicLaneStakeShare`
update, and records telemetry. A valid matured request has no claim deadline.

### 2.6 `SlashPublicLaneValidator`

Governance uses this instruction to debit stake and eject validators.

- `offence_height` is the exact non-zero consensus height whose custody remains
  liable; it cannot be in the future or outside the validator's retained tenure.
  A manual debit must occur no later than the offence plus the signed evidence
  horizon and slashing delay. Pending unbonds whose `slashable_through_height`
  is earlier are excluded.
- `slash_id` ties the event to telemetry + incident docs.
- `reason_code` is a stable enum string (e.g., `double_sign`, `downtime`,
  `safety_violation`).
- `metadata` stores hashes of evidence bundles, runbook pointers, or regulator IDs.

Use only principal liable at the authenticated root offence height, original
lane creation or SCCP generation start. The operator absorbs losses first.
Allocate excess losses proportionally among liable nominators in 10⁻⁹ XOR
units by differencing cumulative floors in canonical staker order. Subsequent deposits
cannot absorb older losses. Reward entitlements never authorize slashing.

### 2.7 `ClaimPublicLaneRewards`

The recipient signs a required `PublicLaneRewardClaimPlanV1` containing network
scope, expiry and one mandatory `fee_claim`. The exact global XOR payment binds
the lifecycle seal, beneficiary identity and revision, source and recipient
assets, complete positive claimable credit and the beneficiary’s next claim sequence. Missing,
null, stale and no-op claims reject before funds move. Neither validators nor
operators choose recipients or amounts for accrual.

Each claim performs bounded point reads and pays one authenticated entitlement.
Amounts below the enacted fee policy's payment threshold remain reserved and
accumulate automatically; they are never forfeited. A failed payment restores
its reserve, claimable balance and sequence. Global receipt order is assigned
at execution, so a different beneficiary’s payment cannot stale a signed plan. Pending queries report the
current recovered owner, exact funded amount and whether the payment threshold
has been reached.

Pinned custody records retain each validator's exact scoped escrow asset and
held quantity (bonded plus pending unbond). The aggregate stake reserve and funded validation-fee custody
obligations are additive balance floors for
ordinary and native debits.
Deposits reserve real available funds; an escrow account cannot repeatedly bond
its own already-reserved balance. Matured unbond and verified slash owners release
only their authenticated quantity, restoring reserve preimages if transfer fails.
Withdrawals retain their source across configuration and alias changes, while
new deposits must match existing custody. Snapshot current/predecessor cuts,
account migration and entity deletion preserve these obligations.

### 2.8 Gas charges

The meter sees an instruction but not State, so each staking instruction pays a
fixed charge for the largest work it can cause at the default limits: 32
validators in a lane and 256 positions for one validator.

| Instruction | Gas |
| --- | --- |
| Claim rewards | 308 |
| Activate, exit, schedule unbond | 896 |
| Register validator, finalize unbond | 1,076 |
| Bond, slash | 3,124 |
| Rebind peer | 32,896 |
| Register candidate | 65,076 |

The last two rows cover ML-DSA-65 peer signatures. A root that raises either limit
must review these charges first. A charge is part of every block that paid it: the
numbers stand in the program and do not follow a default of the configuration.

## 3. Operations, lifecycle, and tooling

- **Lifecycle + modes:** stake-elected lanes are enabled via
  `nexus.staking.public_validator_mode = stake_elected` while restricted lanes
  stay admin-managed (`nexus.staking.restricted_validator_mode = admin_managed`).
  For stake-elected lanes, `RegisterPublicLaneValidator` now binds an explicit
  `peer_id`. Lane `0` requires a registered peer with a live, unbounded
  `Validator` key in the current topology. Fresh global candidates outside the
  frozen topology are refused until a prepared, certified epoch transition
  activates them. Non-zero participant lanes require a live, unbounded
  `Committee` key and do not add that peer to global quorum.
  A global validator proposed for an autoscaled participant lane needs both
  role records: its `Validator` key does not satisfy the lane's `Committee`
  authority check. Provision the Committee record before scale-out.
  Stake-elected operators can repair a stale
  binding with `RebindPublicLaneValidatorPeer` only before the pre-state freeze
  for its `activation_height`; an activated tenure must exit and release
  custody before a different peer identity can register. While a validator
  tenure remains open, or the current height is below its scheduled exclusive
  `deactivation_height`, the bound consensus key cannot be rotated or disabled.
  Admin-managed lanes now declare explicit manifest
  validator bindings of the form `{ "validator": "<i105-account-id>",
  "peer_id": "<peer-id>" }`; both lane modes route against stored `peer_id`
  bindings and neither derives authoritative peers from account signatories.
- **Activation/exit operations:** genesis bootstrap registrations use the
  genesis block height. Every non-genesis registration is assigned the next
  unfrozen election height and auto-promotes when that exact height is reached.
  If registration executes in an epoch-ending block, the successor roster is
  already frozen from pre-state, so activation targets the following election.
  Operators can also call `ActivatePublicLaneValidator` at or after the exact
  boundary. Exits move validators to `Exiting(release_at_ms)` and schedule the
  next unfrozen election height as the exclusive end of the half-open tenure
  `[activation_height, deactivation_height)`. Reaching the release timestamp
  records `Exited` but does not rewrite that tenure or immediately release the
  validator-capacity slot or peer reservation. Lane or dataspace reset, peer
  removal, consensus-key rotation or disablement, and canonical record pruning
  must wait until the current height reaches `deactivation_height`. Exiting and
  peer unregistration preserve all stake custody. The retained record is
  canonically pruned only after every bonded and pending-unbond position is
  finalised; that pruning alone frees
  capacity and the peer for reuse. Capacity checks use
  `nexus.staking.max_validators` and count every retained record.
- **Lane retirement:** lifecycle and scale-in transitions fail closed while a
  lane retains a validator whose exclusive `deactivation_height` has not been
  reached or any bonded or pending-unbond stake. A lane may be retired or reset
  only after the tenure boundary has passed and its staking custody has been
  explicitly drained; retirement never serves as an implicit withdrawal or
  deletion path.
- **Monetary policy:** `PublicLaneStakingPolicy` owns `min_validator_stake`,
  `stake_asset_id`, `stake_escrow_account_id`, `slash_sink_account_id`,
  `unbonding_delay_ms`, `max_stake_shares_per_validator`,
  `max_pending_unbonds_per_share`, and `max_slash_bps`. Genesis recipes carry
  the entire typed policy, and authorized committed updates preserve existing
  custody and SCCP liabilities. `nexus.staking` contains only `max_validators`
  and the validator-mode switches above, which remain in the genesis-pinned
  Nexus consensus projection.
  `SumeragiNposParameters.reconfig.epoch_length_blocks` defines the election
  boundary grid. It, `evidence_horizon_blocks`, and
  `slashing_delay_blocks` are immutable after the initial NPoS parameter
  installation; horizon plus delay cannot exceed three epoch lengths.
  These values belong to the committed parameter owner; local startup settings
  cannot replace them.
- **Torii/CLI quickstart:**
  - `iroha --operator-private-key-file /absolute/runtime/operator.key app nexus lane-report --summary`
    summarizes each lane's governance module, manifest readiness, validator
    roster, quorum, and protected namespaces. Add `--only-missing
    --fail-on-sealed` in rollout gates to reject a required lane-governance
    manifest that remains sealed.
  - The staking CLI requires `--peer-id` on validator registration.
    `staking rebind` requires `--lane-id`, `--validator`, `--network-id`,
    `--activation-height`, `--previous-peer-id`, `--peer-id` and
    `--peer-private-key-file`. For readiness renewal on lane 0 supply the same
    peer in both fields and add `--readiness-cutoff-hash`.
  - `iroha_cli app nexus public-lane validators --lane <id> [--summary]`
    surfaces lifecycle/tenure markers (pending target height,
    `activation_height`, exclusive `deactivation_height`, exit release, slash
    id) alongside bonded/self stake and the bound `peer_id`. `peer_id` is
    non-null for both stake-elected and admin-managed lanes.
    `iroha_cli app nexus public-lane stake --lane <id> [--validator <i105-account-id>] [--summary]`
    mirrors the `/stake` endpoint with pending-unbond hints per `(validator, staker)` pair.
  - Torii snapshots for dashboards and SDKs:
    - `GET /v1/nexus/public-lanes/{lane}/validators` – metadata, authoritative
      `peer_id`, status
      (`PendingActivation`/`Active`/`Exiting`/`Exited`/`Slashed`), activation
      height, exclusive deactivation height, release timers, bonded stake, and
      exact tenure boundaries.
      Optional `canonical I105 literal rendering` controls the literal rendering
      (canonical I105 output only).
    - `GET /v1/nexus/public-lanes/{lane}/stake` – stake shares (`validator`,
      `staker`, bonded amount) plus pending unbond timers. Optional
      `?validator=<i105-account-id>` filters the response for dashboards that focus
      on a single validator; `canonical I105 rendering` applies to all literals.
    - `GET /v1/nexus/public-lanes/{lane}/rewards/pending` – the requested
      account's automatic funded XOR entitlement, including amounts below the
      payment threshold. Requires `account=<i105-account-id>` and accepts an
      optional exact `asset_id` filter for the source custody balance-bucket
      `AssetId`. The response uses canonical I105 account literals and includes
      beneficiary identity and revision, the next claim sequence, the lifecycle
      seal, the exact amount and a `claimable` threshold flag.
  - Lifecycle ISIs use the standard transaction path (Torii
    `/v1/pipeline/transactions` or the CLI instruction pipeline). Example Norito JSON
    payloads:

    ```jsonc
    [
      { "ActivatePublicLaneValidator": { "lane_id": 1, "validator": "<i105-account-id>" } },
      {
        "ExitPublicLaneValidator": {
          "lane_id": 1,
          "validator": "<i105-account-id>",
          "release_at_ms": 1730000000000
        }
      }
    ]
    ```
- **Torii authoritative routing:** routed public-lane proxy requests use only
  the authoritative peer set resolved from explicit manifest validator bindings
  (admin-managed lanes) or stored validator `peer_id` bindings (stake-elected
  lanes). Torii does not spray unrelated online peers for routed public-lane
  traffic. If authoritative bindings are missing, stale, or all authoritative
  peers are offline, Torii returns deterministic `503 route_unavailable`
  instead of probing non-authoritative peers and timing out.
- **Telemetry + runbooks:** metrics expose validator counts, bonded and pending
  stake, and slash counters under the
  `nexus_public_lane_*` family. Wire dashboards to the same data set used by
  NX-9 acceptance tests so validator deltas and reward/slash evidence remain
  auditable. Manual slashing remains governed. Native evidence has a distinct penalty path. Automatic reward
  allocation retains authenticated funding and historical exposure evidence.

## 4. Roadmap alignment

- ✅ Runtime and WSV storages implement the NX-9 validator lifecycle; regressions
  cover activation timing, explicit peer bindings, peer prerequisites, delayed
  exits, custody-preserving peer removal, retirement refusal with live custody,
  and re-registration after every retained position is finalised.
- ✅ Torii exposes `/v1/nexus/public-lanes/{lane}/{validators,stake,rewards/pending}` with
  Norito JSON so SDKs and dashboards can monitor lane state without custom RPCs.
- ✅ Torii public-lane proxying now fails closed on missing authoritative peer
  bindings instead of spraying generic online peers.
- ✅ Pending stake-elected registrations can repair authoritative peer drift
  with `RebindPublicLaneValidatorPeer`, while admin-managed lanes publish explicit
  `{ validator, peer_id }` bindings and expose non-null `peer_id` values
  through Torii snapshots.
- ✅ Config and telemetry knobs are documented; mixed deployments keep
  stake-elected and admin-managed lanes isolated so validator rosters stay
  deterministic.

## Candidate admission and conserved rewards

`RegisterPublicLaneCandidate` carries the ordinary registration, a BLS proof of
possession, an exact activation-height target, and a peer signature over the
network-bound registration and target. Core verifies account ownership and peer
consent, installs a fresh peer/key when required, and bonds funds in the same
transaction overlay. The key activation lead time and next unfrozen election
boundary determine eligibility. Failed transactions leave no peer, key or stake
behind. Existing registered peers can consent through the same instruction.
Candidate consent cannot be reused at a different tenure. Fresh global peers
enter the future election pool only against an authenticated NPoS schedule,
with the required BLS proof of possession, key activation lead time and funded
stake. Registration does not alter the frozen voting roster: authority changes
only through the certified epoch transition. Signed fresh candidate admission
also serves independent nonzero stake-elected lanes; serving those lanes grants
no global vote. See the explicit protocol dependency below.

Activation, exit, bonding and withdrawals authorize the account that owns the
respective state. Raw peer administration retains its separate permission gate.
See the [CLI commands](../crates/iroha_cli/README.md#public-lane-staking-commands).

Reward accrual uses authenticated service and historical eligible stake as
specified in §1.3. Funded conversion reserves the exact global XOR source and
credits nominators automatically. Numeric transfer and burn admission protects
additive stake and funded fee reserves, including aggregate batch debits.
Neither bonded nor pending-unbond custody is distributable reward funding.

A recipient's claim releases only its paid entitlement. Replay cannot pay it
twice, and amounts below the payment threshold remain owed until enough
accumulates. A failed payment restores its reserve and claim sequence. Immutable
funding receipts and captured beneficiary history remain authoritative through
delayed conversion, exits and recovery. Snapshot restoration reconciles current
and predecessor reserves with funded allocations, page receipts, claimable
balances and exact claim sequences.

TODO: close the protocol and deployment outcomes in
[validator staking completion](staking_validator_completion.md) before claiming
permissionless production validator rotation.

TODO: qualify automatic funded conversion and positive signed claims by multiple
nominators on a real four-peer network, with authenticated reference observations,
a controllable earning-month boundary, delayed funding and restart. The retained
committee-transition scenario covers principal custody and withdrawal; its former
manual treasury-distribution block does not establish automatic reward qualification.
