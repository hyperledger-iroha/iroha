# Validator staking completion

This is the source-coupled implementation and qualification plan for validator staking.
It separates instruction implementation from production validator qualification.
No live deployment or release readiness is established by this record.

## Active implementation goal

The complete first-release implementation and qualification goal is active.
Implementation and validation use only the `optimizations` branch of this
repository. Results from another checkout or branch do not qualify this
candidate; all outstanding gates must run against this source.
The selected design replaces retired layouts and paths; backward-compatible
decoders, aliases, shims and parallel implementations are prohibited.

The baseline registration owner requires a signed positive nomination capacity
and a commission below 10,000 basis points when opting into delegation.
The `iroha.staking.commission.v1` addition rebinds the registration policy for
both direct and candidate registrations. Its new tenures may opt in with
a commission alone, including 10,000 basis points. Both owners accept
self-staking without delegation fields. Each bond must match the retained
tenure exactly. Preparation, execution and restored custody enforce its
capacity across active and pending nominations. Neither activation nor
rollback changes outstanding signed limits or reprices service.

The staking candidate changes the pinned stake-share and validator-status
layouts, historical reward cohorts and claim accounting. A running root needs
a governed successor and an authenticated cutover. Reconstruct deposit heights,
pending liability, historical commission, reserved months and beneficiary
counters from authenticated history, including compacted claims. Existing
delegations require recorded consent or settlement before the switch. Aggregate
balances alone cannot establish those facts. If the history is unavailable,
settle the affected obligations before switching. Verify current and predecessor
restoration and escrow conservation before adoption.

The candidate also refuses an account rekey that would strand a monetary
policy's own account, a staking policy successor without registered and enabled
custody, and disabling the staking currency's enrollment while it holds custody.
It lets an issuer's retail enrollment reach its native check. It refuses a payout
lifecycle whose reward lane has no staking owner, and refuses to retire or move
that lane once the lifecycle is enacted: the first conversion of either root
would have stopped the chain. Conversion now uses the reference observations
published with its offer, so a report admitted later in the same block cannot
change the funded terms. These rules change no block of a root that never
carried such an instruction. All validators of a root must run the same release,
and a root whose history contains one needs a governed successor.

It also changes who can hold a registry slot, what staking costs and where
slashed stake goes:

- An exit or withdrawal can be scheduled for at most one nominal epoch past the
  unbonding delay. A self bond that stays must meet the registration minimums.
  After a validator's tenure has ended, any account may return a remaining
  position to its owner ([rules](nexus_public_lanes.md#24-schedulepubliclaneunbond)).
- Lookups of one validator's or one lane's rows read only that key range.
- Each staking instruction pays a fixed charge for its largest work
  ([gas](nexus_public_lanes.md#28-gas-charges)).
- The shipped templates, Kagami's default policy and every compiled profile put
  the stake escrow and the slash sink in a keyless protocol account. With the
  published sample key there, anyone could spend slashed stake.
- Registration preparation counts every validator that still holds stake, as
  execution does, so it no longer quotes a plan for a slot that cannot be free.

Two restart rules follow from the election's own inputs:

- The last block B of an epoch with an ML-DSA beacon elects from the rows of both
  B−2 and B−1. The snapshot writer skips B−1, and startup passes over a retained
  checkpoint at that height and restores an older generation
  ([beacon recovery](../docs/source/sumeragi_pq_beacon.md)).
- A seat that resumes its key ceremony keeps the expiry its first attempt signed.
  A restart cannot extend it.

TODO: refuse, or make restorable, an NPoS genesis whose founding voters have no
matching bond. Such a root executes, but its snapshots cannot be restored
because every committee seat needs a recorded owner, so its nodes replay from
genesis on each restart. `kagami` writes these bonds itself, so this affects only
a hand-written genesis.

| Milestone | Completion gate | Current state |
| --- | --- | --- |
| Custody and lifecycle | All focused staking, reserve, snapshot and restoration controls pass | Focused Core staking custody, rollback, reward, penalty and lane-evidence controls pass on current source; the shared beacon custody API and typed restoration errors still await their own runtime checks, followed by unchanged-candidate network qualification |
| Canonical XOR | Genesis-pinned network XOR funds bonds, rewards and withdrawals; no synthetic staking definition or implicit production minting | Immutable network XOR pin, global scale-nine genesis/operator validation and early staking/reward custody checks implemented; production implicit minting removed; current-candidate component and integration validation pending |
| Authority and election | Separate key generations and scheduling epochs; freeze E+2 membership at E and prepare through E+1 | Generation/authorization, authenticated native epoch graph and pristine E+2 boundary capture are integrated; current Core, runtime and network qualification remains open |
| Atomic transition | All target seats ready; current exact quorum certifies activation or retention and cancellation; restart preserves both sessions | Native prepare/activate/retain source capture, BLS-authenticated control, atomic application barrier and current/predecessor restore join are integrated; snapshot chain/network identity is checked before typed restore, and the disposable networks exercise activation, retention and restart. Release qualification remains open |
| Monetary fees | Exact signed effects, bounded claims with retained dust, and principal distinct from assessed fees | Monetary plans and native effect checks are present. Required explicit fee-reward claim bindings and additive shared custody are implemented; canonical reward-currency admission, current-policy integration, multisig/proved execution and paid network coverage remain under validation |
| Production progress | One funded original execution reaches durable Apply; native lane runner is the sole production owner | Native execution/context retention, deterministic history and Kura's fail-stop gate are integrated. Complete original-pool funding through World/DA/proof graphs, publication, replay and retained-generation reclamation remains open |
| Operator/client delivery | Canonical signing, provisioning, status, SDK and fixture workflows | Candidate and credential commands and native evidence readers are present. Same-source native artifacts, regenerated fixtures, complete SDK consumers and operator network qualification remain open |
| Unchanged network qualification | Real 4→7→4 network, faults, replay, restart, penalties and withdrawal, funded rewards on an aged network and maintained formal, DA, workspace and SDK gates | Seven scenarios passed on [the pinned staking candidate](../status.md#remaining-production-risks), including a separate gas asset, all-seat restart and two-store proof verification. The [current runner](../scripts/validator_staking_network.py) also requires onboarding with three and four unlisted observers and two Parliament enactments. Qualification of all ten together and the aged-network reward gate remain open. |

Rewards automatically accrue from authenticated funded XOR conversion using
historical validator and nominator exposure. Committee preparation
takes one full epoch. Every boundary advances the scheduling epoch; certified
retention keeps the current key generation without claiming forward security.
Missing target readiness cannot change the frozen roster in place. Missing the
current quorum does not authorize weakened voting rules.

The Iroha payout fixture uses geometric bin prices, directional placement and
separate fee custody.
The SoraSwap production pool shares the accounting rules and includes its
launchpad entrypoints and instance permissions. The two artifacts have
different public interfaces.
Seven codec, three allocation and two compiler controls pass for CS1, together
with both JavaScript tape controls. Complete genuine native outputs are recorded;
mandatory reproduction rejects the obsolete captures, whose replacement awaits
the public schema format before canonical publication. The earlier full compiler
library run passed 1,241 controls and failed one spill-shape fixture that still
expected removed zero instructions. Its exact correction preserves reload
registers, lifetimes, operand order and independent original-zero comparisons;
a fresh full run with regenerated fixtures is pending.
The current IVM run passed seven of eight local cases; the map recorder's exact
diagnostic allocation was underfunded before execution and its repaired fixture
awaits a fresh run. Full compiler and VM candidate qualification remain open.

The signed wrapper test exercises the default 4,000,000 gas block budget.
The separate unapplied diagnostic
`measure_complete_native_production_wrapper_gas_without_publishing_preview`
uses an 8,000,000 gas preview limit. Its 54,612-byte pool fixture costs
3,495,168 gas to load at 64 gas per byte. The measured total including execution
is 3,608,349 gas. Regenerate the measurement whenever the compiled pool or
wrapper changes. Both checks preserve the three ordered transfers that convert
10 SBD into 9.960034988 XOR and fund the reward reserve. Four-peer network
qualification remains open.
The strict workspace source inventory refuses an unsafe nested checkout path;
component measurements do not establish candidate or network qualification.
TODO: qualify the enacted payout under the default policy on an aged network,
including all original byte and execution charges. The real-network reward gate
below describes the required earning history.

Canonical XOR means the asset authenticated for the particular network, not a
second token named XOR. Taira's public identity and an operator-provisioned SORA Nexus
identity are not interchangeable. Disposable-network allocations are explicit
genesis test allocations and are not claims of mainnet monetary value.

Kagami generation and profile verification require global scale-nine XOR for
both Taira and an operator-provisioned SORA Nexus identity. Core's shared
`state/network_xor.rs` guard binds the committed currency before staking deposits,
reward claims and fee-policy use. Retained custody and current/predecessor
stake/reward restoration reject incompatible definitions and scoped asset IDs
without rewriting the source. Positive, substitution, scope, precision and actual
transaction-rollback controls are implemented; their current-candidate gates
remain open.

Earlier focused Core compilation and custody/lifecycle checks passed. Repairs to
canonical DKG frame geometry, prepared credential funding, obsolete custody
fixtures and operator proof transport await complete combined Core and daemon checks. Complete
resource funding and unchanged-candidate real-network transition/monetary
qualification remain open.

## Implemented candidate under validation

The production owners are `lanes::LaneRunner` and `SumeragiLaneMerge`, specified in
[the lane specification](sumeragi_lanes.md). Custody and execution tests must
exercise these owners. The canonical execution proof/archive and strict
current/predecessor snapshots use complete
`SumeragiLaneState` in the integrated source. Native routing uses the same
committed policy for direct inputs and merged suffixes. Shared lane evidence
verification reproduces admission and checks the actual native quorum. The
current compiler/runtime gates and complete resource funding remain open.

Canonical executed blocks now use one `SharedSignedBlock` control admitted from
the original allocation pool. Certification moves the existing block graph into
that reserved control; publication, Kura and authenticated readers retain the same
handle. Local history allocation refusals remain typed through lane anchors,
restoration and DA reconstruction. A refused DA reconstruction publishes no
partial index and caches no invalid verdict. The control-owner regressions do not
qualify funding of nested decoded graphs or the full Validate-to-Apply path;
those obligations and current-candidate Core/network execution remain open.

Release waits use reusable registrations prepaid from the original pool;
there is no zero-argument or first-poll allocation path. The driver retains each
prepare, append, commit, payload, witness and control refusal with its exact work
and source. Its fixed 1,024-sender input bank and waiter controls are prepaid;
inline control values retain their complete context and a local occurrence token
through worker moves. Context cancellation and shutdown unlink affected waiters
before releasing original resources. Pending wire admission retains partially
admitted bytes and its typed refusal, and defers original-pool refund callbacks
until ingress mutexes release. Source-less failures use bounded backoff. The
charged wake unparks the driver without allocating a channel message.

Completed replay keeps its exact receipt through encoding refusal. The serialized
executor and startup replay error preserve original storage and publication
refusals instead of converting them to strings. Cold World-root verification
retains the actual storage refusal separately from a stored-root mismatch.
Native beacon readiness, attestation, driver and subscription startup failures
also retain their concrete errors through the serialized worker and node boundary.
Committed-history startup assembly preserves original cold-read refusal for both
global and lane callers; absent or corrupt history remains a separate completed
failure.
Verifier-key inverse validation also preserves the actual current/predecessor
storage reader refusal through snapshot decoding and daemon startup. Local
publication contention or reader poisoning cannot authorize empty-State fallback;
completed inverse inconsistencies still reject the snapshot. Startup relation-work
admission and the new connected reader regressions remain under qualification.
Connected regressions exercise
retirement after success, actual archive failure and post-publication unwind.
These implementations require current-candidate compilation, regression and
mutation qualification; component passes do not qualify the whole driver or network.

The immutable validated beacon session now owns its complete canonical graph,
shared control and verifier workspaces through one original-pool admission.
World current and undo rows, runtime signers and prepared credentials retain that
same seal; restore validates both generations before installation. Credential
registries use an explicit configured aggregate bound, exported in the sole
canonical provider catalog. Native provisioning commands use one explicit
operation budget. These connected changes are integrated but await Rust
compilation and runtime qualification.

Borrowed credential, lifecycle and broker encoders forward the canonical field
payloads without duplicating retained graphs. Provisioning retains its verified
session in the original caller pool. Snapshot beacon and lane custody failures
retain their typed causes and cannot select an empty-State recovery fallback.
Each broker operation retains its original authenticated beacon session across
request validation, signer dispatch and response validation. Reuse checks the
complete session record and the external binding; it cannot substitute a graph
with matching identifiers. Resource-saturation controls and the maximum-committee
socket deadline still require execution. Raw decoder and encoder backing remain
separate funding obligations. These repairs require the same pending compilation
and runtime gates.

The Rust client's shared canonical response decoder retains the original typed
decode attempt, including local resource refusal. Committee readers also preserve
the native finality decoder cause through query and transport boundaries. Stable
operation IDs identify these errors; the top-level SDK error moves its source
instead of cloning or flattening it. All affected consumers and their canonical
fixtures still require current-source compilation and runtime qualification.

TODO: complete original-pool funding of nested execution, proof and startup graphs,
including broker decoding, native-journal artifact and block graphs, and the
outer World/registry containers. Prepared DKG input banks and retained transport
frames are integrated but still require their runtime gates. Polling, rearming, cancellation
and release must remain allocation-free after admission. Physical-history and State
readers must retain actual release owners, with callbacks outside enclosing fences.

- The global native scheduler, signed-genesis committee builder and historical
  committee reader now require the exact `3f + 1` geometry (4 through 31).
  Restored windows also validate retained entries and canonical signer order.
  The schedule retains the original authenticated proofs and roster after genesis;
  mutable candidate registrations and key expiry cannot change voting authority.
  The native epoch graph, pristine election capture, BLS-authenticated control paths
  and boundary barrier require current-candidate component and real transition
  qualification.
- Account-owned lifecycle and signed peer consent: `isi/staking.rs` in the data
  model and Core, initial executor dispatch, canonical instruction
  registry and generated record fixtures. Consent binds network and exact
  activation tenure; rebind also binds the previous peer. Ordinary peer
  administration retains its permission gate. Fresh candidates enter the future
  election pool with exact funded XOR custody. The native scheduler now retains
  the authenticated roster and original proofs instead of promoting live
  Validator-role registrations; its candidate-pool and retention tests await Core
  validation. The integrated pristine boundary producer freezes the exact E+2
  target for a complete E+1 preparation interval; its BLS-authenticated control and
  network gates remain open. Requested election exit and actual end of service are distinct fields;
  retention extends operator liability. Nominations leaving the pool keep the
  duties frozen at scheduling. Historical lots exclude later deposits from an
  earlier loss. Losses beyond operator principal are proportional at XOR precision.
  Scheduling checks duplicate requests, capacity and principal against borrowed
  rows before preparing edits. A full withdrawal moves the draft's lot map only
  after every oldest-first subtraction succeeds in the V1 quantity domain.
  Finalization leaves the original request in place through the escrow transfer.
  On success it removes only that request from the transaction's private row.
  A pending-only position keeps its slot until the last withdrawal succeeds.
  The scheduling draft, World edits and rollback images still need original-pool admission.
- CLI candidate registration, signed rebinding, bond/delegation, scheduled and
  finalized unbond and authenticated reward claiming. Runtime peer signing inputs
  use the existing owner-private file loader and remain outside the repository.
- Automatic funded validator/nominator rewards use authenticated service and
  historical eligible exposure with the signed operator commission. Chronological exposure
  pages are bounded to 128 KiB, 256 recipients, 1,024 cohorts and
  4,096 stake entries. Each earning month admits at most 4,096 distinct validator
  beneficiary roots. Capture creates at most one new page per serviced validator
  per block, bounded by the global committee ceiling of 31; adjacent identical
  exposure only increments its existing cohort. Capture seeks the current and
  undo trees by the policy's staking-owner lane and each authenticated validator's
  exact prefix. It does not scan unrelated retained validators or shares. Each
  validator has at most 256 retained parent positions; current-block touches to
  that same prefix remain bounded by admitted block work. An inactive policy
  traverses no staking rows. Staking participant and recovered
  reward-owner identities
  must fit 256 canonical Norito bytes; this does not limit the general account
  identity model. Account recovery while reward custody is retained must fit
  that bound for both the old beneficiary identity and the new owner.
  Registration, nomination, recovery and payout-lifecycle admission
  enforce that bound before creating an obligation. A full page rolls over even
  during mandatory slashing, without limiting the number of earning changes.
  Payout custody/provider identities have the same 256-byte cap. The complete
  hot signed fee-policy registry is limited to 1 MiB in its binary evidence
  representation and independently in its canonical JSON custom parameter.
  Fallible parameter encoding rejects an oversized append atomically and preserves
  original typed resource deferral. Native maintenance removes
  superseded pricing and payout prefixes only after authenticating their exact
  original committed corpus. Its checkpoint binds the source height, registry
  hash, immutable genesis-policy hash and contiguous retired revision floors.
  Pricing retains the schedule at the earliest unsettled-wallet month, policies
  referenced by current-block settlement receipts and every later scheduled revision; payout
  retains the parent-service policy and later revisions. An append exceeding the
  remaining hot-state budget is still refused atomically. Settled historical
  revisions consume archive storage rather than the hot registry budget. Restore
  validates the checkpoint against one certified source, and historical policy
  proofs read the exact original registry rather than reconstructing it from
  current state.
  Retained signed oracle reports are limited to 16 KiB each and a funded
  allocation to 3 MiB before conversion mutates any reserves. Together with the
  identity, registry and page limits, these bounds keep a mandatory page and
  its independent evidence sources within the 8 MiB block corpus. Mandatory
  accrual runs before the optional idle-wallet sweep, whose complete selected batch
  rolls back when its additional receipts exceed the remaining evidence budget.
  Collected retail receipts share the unchanged finite native FASTPQ pool with
  SNS renewals. Retail admits at most half; the odd slot alternates by block
  height, including a one-entry policy. Each wallet retains its unsettled months
  after an exact admitted boundary, with at most twelve months and 128 scanned
  wallets per sweep. Only actually processed wallet keys advance the cursor.
  Original quota transaction identity, receipt frames and moved deltas bind the
  native permit; State, source quota and witness publish or roll back together.
  The actual Time owner selects SNS renewals only from the remaining native E;
  pool contention does not advance unselected records or count as payment failure.
  Each renewal's child witness rolls back before genuine payment-failure retry
  metadata is committed, including a late fee-evidence refusal.
  Before customer instructions, each committed block advances at most one funded
  exposure page per retained payout binding. Reward cursors create no blocks or
  transactions; a completely idle chain waits for ordinary submitted Network
  work or certified lane merges to produce the next block.
  Each changed tail also enters the original block's independent native archive
  projection. At most 31 tails, each with a bounded predecessor reference, fit
  within 4 MiB alongside the monetary corpus inside the 16 MiB native archive
  budget. World retains at most one mutable tail and a fixed-size head per outstanding
  validator/month. Rollover removes the previous tail body after its original
  certified archive is available. Every predecessor link binds the complete
  canonical archive wrapper. Accrual follows those links newest first while
  preserving each page's exact chronological service offsets and cumulative
  quotient allocation. An unavailable original archive defers the complete
  transaction; it cannot erase a source or change an entitlement.
  Closed-month maintenance authenticates and cools resident tails to their head
  references, including months awaiting delayed funding. After all original-month
  wallet fees are settled, its closure seal forbids new credits; with no pending
  funding or active allocation, bounded round-robin maintenance retires the month
  summary and heads. It examines at most 64 candidates per block even while an
  allocation advances, so an older delayed conversion does not pin unrelated
  completed months. Restore requires an unfinished allocation's original
  service summary and every validator head, even after the wallet frontier
  seals the month. The cursor must agree with the credited service interval.
  Page zero starts at service offset zero. Predecessor indices, offsets and
  recording heights strictly decrease toward that first page.
  A native monetary checkpoint compacts funded allocations, entitlements and
  claims into exact lifetime totals and outstanding original-beneficiary
  balances. The last compacted allocation remains live only while referenced
  by the active cursor or a still-uncompacted entitlement. This covers restart
  immediately after the last page removes the cursor. The next compaction
  retires that page's receipt and the completed allocation together.
  On restore, the checkpoint must precede the restored block and all pending
  retirement entries must belong to that block. The same checks apply separately
  to the undo state. Every retained exposure head and beneficiary authorization
  must already exist at its own cut, including owners who have never claimed.
  Retirement requires the original authenticated evidence.
  Superseded beneficiary revisions enter the recovery block's retirement journal.
  A claim may precede recovery in that block. Later claims must use the new
  owner. Compaction verifies the original predecessor and successor evidence
  before retiring them alongside that block's claims. The current owner and
  every alias needed by delayed exposure remain live.
  Restore checks the original alias, one additional alias per recovery
  revision and the predecessor links of retained revisions, including for
  beneficiaries with zero outstanding credit. Original native archives retain
  the audit trail. These bounds limit resident bodies and work per block;
  cold chain custody and outstanding month or beneficiary roots have no fixed
  lifetime disk cap. Entitlements never expire.
  Exact source-asset reserves
  protect unpaid rewards through transfers, burns, aggregate batches and
  snapshot current/predecessor restoration. Per-validator custody pins the exact
  scoped source asset; an aggregate index reserves all bonded and pending-unbond
  funds in addition to rewards. Only authenticated deposits, matured withdrawals
  and verified slashes change those reserves. Generic debits cannot consume
  bonded escrow, including a shared fee/stake account. Restore validates both
  ledger reconciliation and combined backing; deletion and account migration
  preserve the retained source. Configuration and alias drift cannot redirect a
  withdrawal, and incompatible new deposits are rejected. Funded balances below
  the current claim threshold remain accrued, and exit preserves captured
  entitlements. Changing fee policy cannot change an existing entitlement's source.
- Beacon startup authenticates the exact installed session and checks the local
  provider's non-signing capability for its actual seat. A present provider
  handle alone does not establish usable custody. Before requesting a target
  share, readiness checks the signed DKG attempt and nonzero generation against
  the frozen seat context. Restore rejects service attributed to a pending or
  cancelled attempt, including a record with an invented retirement height.
- The selection digest streams the bare V1 preparation into its original hash
  domain. Proposal clones share the original penalty array, evidence frames,
  nested charges and funded controls until the last owner drops. Validation
  checks the decoded evidence owner on lend and return. Canonical pair comparison
  charges both exact Norito frames to the active pool during observation,
  admission, prepared block decoding and restoration. Pending root and lane
  observations retain the final canonical wire in its original pool. Root
  verification reserves the exact demotion interval before history I/O and
  moves the original header owners without copying their nested fields. Pair
  ordering borrows the signed artifacts, including boxed fields, in either
  order. Lane restoration reads the same retained bytes it later authenticates.
  Snapshot restore rejects native proof arrays above the wire cap before
  allocating the frame. Slash planning and application charge the exact
  live share array to the execution pool, skipping rows already exhausted by
  an earlier ordered penalty. The planner sums bonded and pending principal
  separately in bounded arithmetic at the original liability height. The
  debit retains the exact charge for the combined exposure through movement
  binding. Whole liable lots debit inline in their original order. A split
  admits the debit before editing the lot. Bonded and pending observation
  amounts keep their original digit charges through block publication or
  discard. The transaction preflights both its list and any block growth
  before transferring funds. Apply merges the original rows in order
  without allocating. Withdrawal checks both release clocks and the signed commitment
  before copying the stake position. The canonical transfer binding borrows
  its verified fields. The evidence table funds current and undo nodes
  from the original execution pool. Its values share the immutable proof and
  copy only lifecycle fields. Refusal while pruning, admitting a report or
  marking it applied survives child rollback. Snapshot recovery streams both
  ordered maps, including absent preimages, before publishing either one.
  Recovery rejects a native terminal record still present after the first
  mandatory prune. The prune plan reserves backing only for keys due on
  that cut. An evidence-free successor can release obsolete lane reads
  after publication without waiting for the cache or cancelling a current read.
  Penalty and proposal capture first reclaim obsolete reads so that their
  own allocations can make progress when the preparation pool is full.
  Staking and asset storage, semantic proof decoding,
  nested history, share contents, quotient and row results and the
  post-publication status updates still need original-pool coverage.
- Authority fee admission and debit apply the same reserve floor to each exact
  asset and scope. Bonded and pending stake, unpaid rewards and retained fee
  proceeds cannot supply available capacity for Nexus fees or pipeline gas.
- The disposable scenarios in
  `integration_tests/tests/sumeragi_npos_committee_transition.rs` define pools of
  five, seven, eight and eleven candidates, missing incumbent keys, missing target
  custody, real-XOR 4→7 and 4→7→4 transitions and a four-seat self-bond with a
  separate gas asset. The 4→7 cases start three or four observers after height five,
  omit their addresses from the founders’ trusted peers and authenticate
  the first paid seven-seat block through a newly admitted voter. The three-observer
  expansion and missing-incumbent draw exercise the baseline seed order. The other
  committee scenarios sign `runtime_npos_election_foundation_v1` into genesis.
  The four-observer test requires overlapping funded nominations to decide which
  three observers win seats. Run all ten with
  `python3 scripts/validator_staking_network.py` from the chosen checkout.
  The runner builds the daemon, ceremony, broker and harness with the locked
  dependencies and requires an exact passing result for every named case.
  It checks executable identity before and after execution. For a dedicated
  candidate checkout, add `--require-commit` with the full lowercase Git SHA.
  This checks the clean revision at build and suite boundaries, checks Cargo
  target paths and reports the four binary digests on success. The macOS test
  harness tolerates a change to lock-file change time alone when another
  application opens a lease. It still verifies the original file, private
  permissions, owner, link count, length and modification time.
  The gas case starts with insufficient gas funds despite adequate free XOR.
  After funding the operator it checks the two signed limits, principal in
  escrow, the XOR burn and the gas receiver's credit. All four peers must
  agree on balances and issuance after restart. Two stopped validators then
  export the independent anchor and fee proof described below. The proof
  must contain no retail payment receipt, reward allocation or paid claim.
  The committee scenarios use the native finality journal and restart peers
  while provisioning pending credentials. Setup without an actual network
  fails the qualification. The slashing scenarios sign one staking
  policy with a slash sink distinct from the stake escrow and a one-tenth slash
  fraction. In the complete rotation a departing seven-seat voter schedules its
  full bond for release and its operator then double-signs (below); the
  remainder is withdrawn after replacement and retained liability expiry, with
  separately settled native fees. The same owner separately nominates one XOR
  to a returning validator under the same signed commission. The same
  validator accepts treasury previews and new nomination previews while
  the original nomination is active, pending withdrawal and paid out.
  The exiting operator must refuse a new self bond for the expected reason.
  At the seven-voter restart, both withdrawals and a new nomination preview
  must identify the same certified tip. Only the plans' expiry may change.
  An expired plan must fail before the fresh plan pays the retained request.
  Every subsequent preview of that bond must match the original request,
  peer, activation height, amounts and custody accounts. Only its expiry
  may advance with the observed height.
  Once the liability and time holds expire, a current withdrawal of the
  slashed remainder with the pre-slash lot commitment must fail. The exact
  current plan must still pay the full remainder. Freshly signed retries of
  both paid withdrawals must fail before and after the final restart, within
  each original plan's validity window. The final post-restart history must
  contain exactly one offence and one penalty.
  Before pruning, the restarted ingress must return the identical applied
  record to its own operator. After withdrawal, all eight processes must report
  the same slash sink, escrow, reserves and supply at the certified restart tip
  and refuse to prepare the consumed nomination before any further transaction.
  The final authenticated prefix must match the original signed first
  successor of the return boundary and every later liability-period
  boundary. Match by height even when the progress window ends mid-epoch.
  Each finalized monetary interval checks the signed fee limit, actual burn,
  balances, reserves and supply.
  The history reader joins each disposition to its preceding selection. It checks
  the ordered target and beacon on activation and unchanged authority on
  cancellation. Across peers the certified result ID and block hash must agree.
  The selecting certificate must match the reporting peer's verified history
  byte for byte, since exact quorums can have different signers. The first
  paid successor remains a separate check. The rotation and SCCP fixtures
  retain the signed transaction submitted for each preparation and activation
  successor. A previous submission or a height already reached supplies no
  receipt for that checkpoint. They compare the signed input and its actual
  XOR debit with the certified block. The SCCP key-change case also checks
  the same selection attachment. SCCP and AMX check the activated
  roster and beacon against the frozen target and actual DKG transcript.
  SCCP checks both generation records against the certified handoff, each
  ordered seat's staking registration and the liability clock replayed from
  genesis. Each SCCP capability, pause and historical certificate read
  retries only a typed busy refusal on its original route and deadline.
  AMX binds the pending dispatch to both ledger identity hashes
  and checks the route's signed fee asset and maximum before funding.
  A missing dispatch may become ready. An invalid journal ends the read.
  AMX checks the ordered handoffs on both banks and the rejected replay
  through final proof verification within the original deadlines. Both
  owners approve the same 300-second expiry set before Begin. The final
  Global prefix must contain the original epoch-zero Commit header and
  result at or below the signed height and strictly before the signed time.
  Later delivery after restart authenticates that decision without renewing
  its expiry. The prefix must contain the same three imported handoffs. At heights
  65, 129 and 193 it must authenticate each original signed payment as the
  sole customer input, its successful result and its receipt under the
  exact successor authority. Final idle observations include all eight Global processes and both banks.
  AMX debit-approval and fee-audit reads present the relay's and auditor's
  respective signing keys alongside the canonical account signatures. The
  listener credential remains separate. Authentication failures are terminal.
  After restart and readiness renewal, the selecting and latest attachments
  must match the reporting peer's certified history at both observed heights.
  Committee, stake, reward and witness observations must finish within their
  original deadlines, including the final poll returning a typed refusal.
  Waiting for the withdrawal time uses one deadline across ledger reads and
  the paid work needed to advance ledger time. Following
  retention and restart the missing operator renews readiness against the exact
  certified cancellation hash. Replay must fail without altering either draw.
  The connected Parliament
  helper requests and consumes a genuine sortition pulse during E+1 while current
  and pending credentials coexist; it separately verifies the fresh epoch-boundary
  scheduling pulse and rejects early activation. These scenarios require compilation
  and execution on one unchanged candidate.
- The governance scenario enacts the payout lifecycle and then the retail price
  through all nine Parliament bodies on four peers, with ordinary paid
  transactions only. It checks what must hold before the price activates:
  payments in the policy currency cost no validation fee, neither the wallet
  nor its issuer can enroll an allowance, and unrelated deposits to the fee
  treasury and reward pool create no earned credit. All four peers must agree
  after restart. Charging and rewards need the later activation month: see
  "Resumable ledger qualification" below.
- Real-peer double-sign (`support/committee_equivocation.rs`). Consensus evidence
  enters only through the authenticated consensus peer path
  ([evidence API](sumeragi_evidence_api.md)); there is no HTTP, CLI or
  instruction entry and none is added. The fixture is the offending validator's
  operator. It stops one separately running, never-seated candidate process and
  runs the unchanged P2P stack under that process's own transport identity and
  effective configuration, with handshake capabilities derived from the signed
  genesis. Through it every other current voter receives two Prepare votes for
  the next uncommitted height, both signed with the offender's real consensus
  key; the offender's own daemon keeps running, as with a duplicated signer.
  The votes name the view the voters report once the transport is authenticated:
  an uncommitted height keeps rotating views through timeout certificates even
  without work, and a core pools a vote only within one view of its own.
  Exactly one pair is signed, and each witness must report the retained conflict
  before the borrowed process is restarted. No daemon has a fault control: the
  honest cores report `VoteEquivocation`, an honest leader admits the proof with
  ordinary paid work, and the mandatory penalty follows the signed
  `slashing_delay_blocks`.
  `double_signing_voter_is_slashed_to_the_signed_sink_after_the_signed_delay`
  requires this on four bonded genesis voters: the committed record names the
  one signer under root scope, escrow balance and stake reserve fall by one
  tenth of the bond, the sink rises by the same quantity, supply changes only by
  authenticated fee burns, the same exact quorum keeps finalizing, and no second
  penalty follows. In the complete rotation the slash must reduce the pending
  unbond in place: the request keeps its identity and liability horizon, the
  node prepares withdrawal of exactly the remainder and refuses it until
  replacement and expiry. Both cases pass on real peers on one candidate,
  including the typed refusal of an absent reward entitlement. The fixture reads
  committed evidence through the reading node's own client: the evidence list is
  operator-signed, and a node accepts only its own key.
- The finality-owned lane penalty component
  `native_lane_original_genesis_escrow_is_debited_only_by_delayed_authenticated_admission`
  now covers signed full-unbond scheduling, a delayed physical XOR transfer to a
  distinct slash sink, reduced pending liability, and repeated original-chain
  replay. Its exact remaining withdrawal is rejected while the unchanged global
  and lane seats retain custody. The connected `lane/tests/replacement.rs` extension
  then certifies a replacement, releases both seat obligations, waits for height
  and time maturity, withdraws the remaining XOR, and checks a freshly signed replay
  with exact fees, balances and reserves. The extension passes; it is a
  deterministic native component, not a real-peer slashing result; the real-peer
  double-sign above is that gate.
  Torii exposes evidence reads, not an external evidence-submission endpoint;
  the Initial executor admits manual slashing only in genesis. Keep
  mandatory-slash simulator and component evidence separate from network
  qualification; do not add a manual authority, a submission endpoint or a node
  fault switch to make that gate pass.
- Candidate keys require BLS peer consent and the exact BLS proof of possession
  bound into the validator generation. Every prepared seat additionally proves
  custody of its exact beacon share under the finalized DKG transcript and complete transition context. A
  lifecycle certificate finalizes a pending beacon; only certified committee
  activation retires the old key and activates the new one. Genesis bootstrap
  requires the exact current genesis authority.
- The seven-seat Core fixture exercises fresh dealer commitments, distinct
  private shares, transcript validation, native custody import and real
  threshold signatures with the signed-genesis network XOR. It constructs
  dealer secrets centrally for deterministic testing only. The first-release
  DKG data model and reducer instead carry signed attempt-bound recipient keys,
  dealer commitments, encrypted dealer-to-recipient edges and signed recipient
  acceptances; no public complaint or private-share reveal record remains.
  The daemon's per-seat command path still needs independent broker custody,
  genesis orchestration, restart and network qualification. The Core fixture
  does not establish a 4→7→4 network transition.
- Current and predecessor restoration require the exact authenticated preparation
  and terminal boundary history, including missing-row detection and exact beacon
  activation state. A snapshot without the required retained finality is rejected;
  authenticated snapshot-bootstrap history delivery remains to be qualified.

## Execution inputs on the Sumeragi node

Staking, committee preparation and threshold-key lifecycle instructions execute
inside blocks, so they read only committed state that every node shares, never a
node's own certificates (certificates are per node, `specs/sumeragi.md` §12.7):

- The scheduling epochs are the committed NPoS epochs `[e·L + 1, (e + 1)·L]`,
  with `L` the signed, immutable `SumeragiNposParameters.epoch_length_blocks`.
  Frozen preparations in World fix their own target intervals after the current
  epoch and must follow it (selection at the preceding epoch's end, contiguous
  start). Global-lane tenure uses these intervals; other lanes use the epochs
  alone.
- The initial validator generation is the ordered BLS committee and original
  proofs of possession in the signed genesis, bound to the network. The native
  schedule carries the complete validator-generation and epoch-authorization
  graph; certified boundary application advances that graph atomically. The
  shared proof reader and BLS-authenticated transition integration remain under
  qualification.
- A threshold-key lifecycle certificate at height `h` is signed by the committee
  World's lag-2 consensus schedule holds for `h` (committed in `R_{h−2}`), in the
  core's canonical order; Torii admission checks the next height against the
  same entry.

## Outstanding protocol and runtime outcomes

| Outcome | Exact dependency and completion criterion | Owners |
| --- | --- | --- |
| Dynamic validator election | The native E+2 selector/producer, retained epoch graph, BLS-authenticated control paths and immediate next-epoch application barrier are integrated. TODO: qualify complete preparation and certified retention with the exact authenticated BLS committee on actual networks. Registration alone must never add voting authority. | Core/data model, Sumeragi and deployment |
| Prepared beacon transition | The signed encrypted all-edge DKG model and reducer bind the frozen exact roster and fail closed before finalization if an edge or acceptance is absent. The deterministic Core fixture still constructs secrets centrally; daemon per-seat custody, authenticated exchange, genesis orchestration, current/pending session restart and atomic activation need qualification. Parliament creates no pulse demand: its sortition waits governance-locally for the consensus-native epoch-end pulse ([ballot design](parliament_private_ballot_design.md) section 9). Do not bypass finalized pulse or certificate checks. | Beacon, Parliament, Sumeragi and daemon |
| Staking under the enacted validation-fee policy | `RetailMonthlyAllowance` covers calendar maintenance, included payments, overage and institutional per-payment fees. Certified-chain fixtures pair signed nominations with institutional and retail payments, including stale quotes, rollback and replay. The disposable governance scenario stops before activation. TODO: qualify payer bounds and distinct fee-asset custody on peers after activation, including retail allowances, bounded claims and multisig/proved overlays. Staking principal cannot satisfy a fee obligation. | Core/native execution and fees |
| Production liveness | Complete the original Validate-to-Apply owner, admitted resources, durable publication and autonomous lane runner together. TODO: qualify silent authors, saturation, final-transaction progress and retirement/restart cuts, with named deterministic regressions and mutation controls. | Core/Sumeragi, Queue, Kura and formal owners |
| Reward allocation | Funded canonical-XOR conversion preserves validator service-count gross rewards and automatically divides them using historical eligible stake and commission cohorts. TODO: qualify monthly funding, signed claims by a validator and two distinct original nominators, replay refusal and restart together on the aged ledger. | Core finalized service, fee conversion and staking custody |
| Network qualification | The paid rotation covers nomination and self-bond exits, a slash during unbonding, withdrawal of the remainder, Parliament sortition, all-seat restarts, replay rejection and refusal of an unfunded claim. The retention cases cover five, eight and eleven candidates, withheld incumbent and target custody, readiness renewal and replay. The gas case checks a second asset and cross-peer replay. TODO: qualify faults, DA, formal and workspace gates on the same candidate as all ten peer scenarios, including both onboarding elections and governance. | Integration, release and subsystem owners |

The current fee owners are `iroha_data_model::validation_fee`,
`iroha_core::retail_fee` and the common numeric-asset mutation path. The native
payment recorder returns without assessment when a transfer's asset differs
from the enacted policy's `ds_asset_id`. An XOR staking transfer therefore does
not by itself establish payment of a distinct fee asset. The signed monetary
plan still binds exact custody and effects; `deferred_authority` rejects opaque
contract-generated monetary staking and resolves multisig approvals against the
execution overlay. Retained multisig rows must reproduce the exact approved body
hash and physical account/hash key in execution, queue admission, migration and
restoration. Cancellation and expiry preserve unfinished local decoder reads
before recording terminal state or pruning. The certified-chain regression in
`validation_fee/runtime_staking_fee_tests.rs` combines an XOR nomination with
an institutional payment in the enacted policy's distinct currency. It checks
the signed Nexus cap, the signed retail assessment and the available balance
of each asset. Paid business rejections must roll back both transfers while
preserving the inclusion burn. A bond alone incurs no retail payment fee.
A node quotes for the block it expects next: the later of its last block's time
and its own clock, because an idle chain's last block can be older than a quote
may live. The quote expires ten seconds before the protocol's limit, which leaves
room for a proposer whose clock runs behind. Execution decides from the time of
the block that carries the payment.
The retail case uses all 50 included payments, rejects a stale zero-fee quote
and retries with a fresh overage quote. Recovery must reproduce the two bond
lots, separate fee balances and treasury reserve. The recovered node exports
a certified window pinned to the original chain. All 51 successful payment
receipts must match the original wallet history and the paid rejection must
leave a gap at its block height. The policy, enrollment and contracts use
component fixtures. Network qualification still requires actual enactment.

### Fee evidence from stopped peers

Use two independently operated, stopped stores from the same network. Choose
inclusive heights with `2 <= OPENING < CLOSING`. For funded rewards the opening
must precede pricing enactment. The closing block must include or follow the
rejected claim retry. Each store must retain the original evidence and replay
at least one block through its stored tip. Use fresh absolute output directories
under a private parent outside both nodes' configuration and storage paths.

```sh
iroha3d --config "$TRUSTED_CONFIG" --check-replay \
  --fee-evidence-anchor-range "$OPENING:$CLOSING" --fee-evidence-output "$TRUSTED"
iroha3d --config "$PEER_CONFIG" --check-replay \
  --fee-evidence-anchor "$TRUSTED/trust-anchor.nrt" \
  --fee-evidence-anchor-sha256 "$ANCHOR_SHA256" --fee-evidence-output "$WINDOW"
validation_fee_rewards_evidence_verify --network-id "$NETWORK_ID" \
  --trust-anchor "$TRUSTED/trust-anchor.nrt" --trust-anchor-sha256 "$ANCHOR_SHA256" \
  --proof "$WINDOW/proof.nrt" --proof-sha256 "$PROOF_SHA256" \
  --require-staking-fees --require-staking-funding \
  --pool-artifact "$POOL" --pool-sha256 "$POOL_SHA256" \
  --wrapper-artifact "$WRAPPER" --wrapper-sha256 "$WRAPPER_SHA256"
```

Each exporter writes a `manifest.json` identifying the file, size, SHA-256,
network and both certified endpoints. A range that exceeds one window's bounds
is written in the same replay as `proof.nrt`, `proof-2.nrt` and so on, and the
manifest lists the later files in order under `continuation`. Pass each file to
the verifier in that order with its own `--proof` and `--proof-sha256`. Obtain
the expected network ID and anchor digest independently of the proof producer.
Pin the proof and both release artifacts before verification. Use lowercase hex
for all digests.

Every report names the network, both checkpoints and the complete accounting
window as checked. It names a further check, such as receipt, conversion or claim
inclusion, only if the window holds a record of that kind. A window without one
proves nothing about it.

For an active pricing policy before the first conversion, use
`--require-staking-fees` alone with the network, anchor, proof and their pins.
The verifier requires a successful post-opening signed bond and direct payment
in the same transaction. The payment legs must reproduce the signed assessment.
The signer pays both a capped XOR burn and a positive institutional fee or
retail overage in the policy's separate asset. A free included payment, gas
transfer or bond alone cannot qualify. The check reports
`signed_staking_bond_with_distinct_paid_validation_fee`. The funding check
independently follows the earning month's collections and claims.

### Real-network reward gate

A staking reward exists only as funded XOR conversion of collected retail fees.
On a real network that requires, in order:

1. a Parliament-enacted payout lifecycle (wrapper contract, DLMM pool, reference
   feed and providers); per-block validator service and nominator exposure
   capture start with it;
2. a Parliament-enacted pricing policy. Enactment checks the activation time
   against the actual finalized enactment block: at least thirty days later, at
   a Honiara month boundary. Backdated notice metadata cannot shorten this
   interval, and signed genesis cannot carry the registry;
3. fee collection under the active policy in an earning month;
4. the end of that month: only a closed earning month converts;
5. fresh reference observations, the scheduled conversion, automatic accrual
   and a signed claim of at least the binding's claim threshold.

The earliest positive reward is therefore about 58 to 92 days of real ledger
time after pricing enactment. Block time is the proposer's clock within the
signed drift bound, so no disposable network can reach it in one run. The
notice interval is a consumer-protection rule and is not a test parameter. Do
not seed an enacted registry or pending credit, shorten the notice, or
substitute a fabricated chain clock for this gate.

The paid rotation runs without a validation-fee registry. After genuine service,
a slash and a pending withdrawal, the node refuses to prepare a reward claim.
`POST /v1/nexus/staking/prepare` answers
HTTP 409 with the error code `staking_preparation_refused` and the reason "no
funded reward entitlement is available to claim". Principal and slashed stake
can therefore never be paid out as a reward. A refused preparation is a typed
conflict carrying the reason execution would reject with; a server error never
counts as a refusal. Conversion,
accrual, claims, replay and recovery are covered by the deterministic Core
suites (`validation_fee/runtime_rewards_tests.rs`,
`runtime_reward_history_tests.rs`, `runtime_reward_crash_tests.rs`,
`validation_fee_rewards/automatic_tests.rs`, `signed_claim_tests.rs`,
`exposure_lifecycle_tests.rs`). The production pool fixture also exercises two
validators and two nominators through certified recovery and signed claims.
The component fixture signs genesis registration with eligible self-bonds and
uses two owner-signed nominations. It checks the original lots, stake escrow
and issued XOR and SBD against all holdings through conversion, claims and
crash recovery. The registry and earning-month inputs are component fixtures.
TODO: qualify a positive funded conversion and
signed validator and nominator claims on an authentically aged network; this is
the one staking gate a disposable run cannot close.

### Resumable ledger qualification

For each new proposal the harness waits for global confirmation and then
for the reading validator to apply the same transaction. Both waits share
one deadline. The next release key uses that validator’s next block height.
A local timeout stops the session without submitting the proposal again.

`scripts/validator_staking_ledger.py` carries one private four-validator ledger
through the gate above while real time passes. `init` builds and pins every
executable and records the source manifest. This includes building the Core
evidence verifier with `dev-tools`. The first `advance` must enact both policies
on this ledger even if a disposable network already passed the governance test.
For each new proposal the harness waits for global confirmation and then
for the reading validator to apply the same transaction. Both waits share
one deadline. The next release key uses that validator’s next block height.
A local timeout stops the session without submitting the proposal again.

The [price proposal](../integration_tests/tests/support/committee_ledger.rs)
selects the first Honiara month boundary at least 32 days after proposal
creation. This reserves two days for voting. For a given boundary, create the
proposal at least 32 days beforehand and finalize enactment at least 30 days
beforehand. A later proposal targets a later month even if voting is quick.

`advance` starts the peers from
their durable stores and does whatever the certified blocks show is still
undone: both enactments, the payments before activation, every charge and
refusal, the settlement, and the claims with their refused replays. It records
the next step in `status.json` before checking restart and clean shutdown.
Require a successful session result as well as the expected status. The
ledger needs no process while it waits, because an idle chain creates no block.
`repin` builds a newer release for the next sessions and keeps the record of
each earlier one. `verify` runs the evidence verifier with all four staking
requirements and the pool and wrapper artifacts.

The ledger refuses to start over when foundation, status or contract files
survive a missing network directory. A new process checks every validator’s
saved run number and Kura hash journal before provisioning custody or
starting a peer. The replay and finality checks still determine whether
the original stores agree.

The Rust harness replays the certified blocks from genesis to determine
which step comes next. An interrupted charging check can submit fresh
payments while it completes the missing evidence. Ballot
secrets live only in memory. If a session stops during a ballot, that attempt
ends under the protocol’s own rules. The next session starts a new attempt.

Before activation, the [fee checks](../integration_tests/tests/support/committee_ledger/fees.rs)
require the inactive-policy conflict on both quotes and wallet status. They
also require certified enrollment refusals from the wallet and the issuer.
After activation, a refused self-enrollment must leave the wallet without
an allowance. Each payment receipt must match the billing month and policy
revision in the signed assessment. One billing month and policy revision must cover
both institutional payments and the wallet’s included, crossing and overage
payments. A later block must refuse a new transaction with the same wallet,
overage quote and transfer intent as stale. Expiry, changed transfers and
refusals from another month leave the check open.

After a conversion, the [claim checks](../integration_tests/tests/support/committee_ledger/rewards.rs)
finish any interrupted replay before waiting up to one epoch for unpaid
stakers to receive their allocations. Only a later certified refusal of
the exact paid plan, while still valid, counts as a replay. The reason
must identify missing reserved credit or a stale monetary plan. If the
plan expires before that proof is obtained, replay qualification stays open.

The ledger is a private loopback network. One operator holds the genesis key,
all four validator seats, every juror key and all release-key shares, and the
reference price is a fixed one-to-one quote from five private reporters. It
qualifies the software path on real peers with real elapsed time. It is no
evidence of independent governance, independent custody or a market price.

For an existing native fee evidence window, run
`validation_fee_rewards_evidence_verify` (Core feature `dev-tools`) with
`--require-staking-claims` in addition to the proof, independent checkpoint
anchor, both SHA-256 pins and network ID. This requires a conversion after
the opening checkpoint and funded claims for a validator and two distinct
original nominators of that validator from the same conversion. A recovered
payee does not create another beneficiary. The window verifier follows the
native archive from each validator's newest exposure page to page zero.
An unfinished allocation requires one page in the next certified block.
The last page may precede a new conversion in that block. When a window
starts mid-allocation, its outstanding pages and visible unpaid entitlements
remain reserved. A full claim drains the original beneficiary's balance
across account recovery. Only newly accrued credits can fund a later claim.
The window binds attempts, service records and claims to their exact custody
paths and checks claim times against the certified block, including the opening
checkpoint. With the four pool and wrapper artifact flags, both code hashes
must match the policy effective at the qualifying conversion and at the close.

Use `--require-staking-replay` to include the staking accounting check and to
require a direct, single-instruction signed transaction for each qualifying
payment. The verifier matches the network, lane, recipient, beneficiary and
revision, lifecycle, asset and exact scale-nine amount to certified execution.
A later block must reject a different signed transaction carrying one of those
same still-valid plans for consumed credit or a stale monetary plan. Expired
plans, unrelated rejections and reuse of the same transaction do not qualify.
Global receipt numbers are distinct from per-beneficiary claim counters.
The production-pool regression exports the window from replayed State after
receipt compaction and checks four payments and a rejected retry. Its policy
and fee inputs remain fixtures.

Every native window preserves enacted pricing and payout revisions across
successive certified blocks. Compaction must authenticate the exact parent
registry. New prices must satisfy the Honiara activation boundary and notice
interval measured from their actual enactment block. Each receipt must match
its billing context and form a continuous sequence under the original wallet
ID. The final receipt hash in each affected block must match its wallet head,
including across account recovery. Collections credit their original billing
month, even on late settlement. Each conversion uses that
month's collections first. Only the remaining shortfall can draw from the
single pending SBD balance at opening. Waived charges supply no credit.

Use `--require-staking-funding` for a window starting **before pricing
enactment** and ending after the rejected replay. This includes both preceding
checks. The qualifying conversion must be fully covered by observed collections
under that month's enacted price and custody. The verifier counts settled
maintenance and direct payments with a successful signed payer transaction
and matching assessment. It deducts every intervening conversion from the
same month's available credit. Opening balances and deferred multisig payments
cannot establish this stronger result. Each qualifying claim and the retry
must carry an authority-paid XOR burn within its signed cap on the validator
lane in the universal data space. The projection reports
`staking_conversion_from_enacted_fee_collections` and
`staking_claims_and_replay_authority_xor_burns` only when both checks succeed.
For a release result, supply all four pool and wrapper artifact flags together
with the funding flag. One window holds 2 to 65,536 certified blocks in a proof
of up to 128 MiB, and its JSON projection may take 256 MiB. An ordered chain of
windows covers a longer period. Neighbours share their boundary block, and the
anchor pins only the first opening and the final closing. Each window must open
at the exact height, hash and retained finality decision where the previous one
closed, and its accounting state must verify under that same decision. The
verifier carries receipt cursors, monthly collections, exposure progress and
unclaimed credit across the boundary, all derived from blocks it has already
verified. After any refusal it accepts no further window. Windows that do not
join this way cannot be combined. The projection is returned only for a single
window. Real ledger age, independent checkpoint provenance and peer restart
history still require separate operational evidence.

The canonical reward plan requires one positive `fee_claim` with exact lifecycle,
beneficiary identity and revision, global XOR source and destination, amount
and the original beneficiary's next claim sequence. Network scope and expiry
are authenticated. Absent or null claims and stale signed state reject before
payment. Global receipt order is assigned at execution. Restore reconciles
each beneficiary's sequence against compacted and outstanding receipts.
One bounded claim consumes only its funded entitlement. Additive custody
preserves all remaining fee and stake obligations.

After parent service capture, each block can remove one elapsed month without
service from the head of the conversion queue. Its SBD and later credits remain
reserved under the same Honiara month. Restore requires canonical month starts,
disjoint pending and unserved rows, no service in unserved months and exact
agreement of their combined SBD total with `pending_sbd_total`. Current
execution, restoration, client and fixture qualification must establish this
behavior together.

The beacon producer shares the validated session and its original allocation
ledger. Readiness and local signing borrow the exact one-based seat from the
authenticated epoch. Ingress checks the full sender key at that seat on each
attempt before admitting a partial. The round keeps no second roster.
TODO: complete original-pool admission for transient transcript verification
and cryptographic scratch before production resource qualification.

### Native epoch boundary contract

The selected integration changes the native lag-2 membership contract directly.
If B ends epoch E, the B+1 configuration is explicitly unavailable until the
incumbent exact quorum certifies B and its original execution is applied. The core
must not propose, vote, time out, or establish signing authority under B+1 before
that application. Ordinary chain-parameter scheduling retains its lag-2 rule.
Restart and catch-up must preserve the same pending boundary and reject a
conflicting replacement. No provisional B−1 election authorizes a transition.

B captures its election and activation inputs before transactions, including the
authenticated beacon pulse, exact custody and the complete frozen target. That
checked view guards stake obligations throughout the same original execution;
transactions in B cannot remove selected custody or rescue a missed preparation
cutoff. Applying B publishes the E+1 authorization, complete authority and beacon
disposition together, and first inserts the immutable E+2 preparation. Missing
target readiness produces certified retention and cancellation; a later attempt
uses a new transition and transcript. Missing the current quorum remains a halt.

Each preparation must freeze the exact network-pinned XOR definition, global
balance scope, scale-nine precision, positive self-bond and nomination floors,
maximum committee size and target epoch length. Later configuration changes
govern subsequent selections. Current custody and complete credentials still
must satisfy the frozen attempt at activation. Mandatory finality-authorized
slashing remains executable; voluntary withdrawals and rebinding cannot release
the boundary's retained obligations. The baseline ranks eligible candidates by
network, selection epoch, target epoch, authenticated seed and canonical peer
identity. A signed genesis recipe or a governed activation of
`iroha.npos.election.v1` selects [sequential Phragmén](npos_election.md) on
self-bonds and nomination lots, with the same seeded rank breaking ties.
Both rules freeze the largest allowed exact `3f+1` committee. Every elected
validator has one vote. Target BLS credentials and beacon shares are prepared
during E+1.

If credentials were available, a target missing its proof at certified cancellation
must renew with the same peer and the certified cutoff hash. If no credentials
were produced, skip nonincumbent targets for one draw without attributing blame.
Current voting authority and every required readiness proof remain unchanged.

Fresh global registrations require the greater of the registration and self-bond
floors. Review a proposed floor against independently estimated operator control
with `python3 scripts/validator_staking_concentration.py --committee-size 4 --eligible-identities 8 --operator-identities 2 --registration-floor 1 --self-bond-floor 1.000000001`.
In this example two identities cost at least 2.000000002 XOR in fresh principal
and exceed one seat with probability 3/14 **only under a uniform tie** such as
eight identical self-bonds and no nominations. A weighted election needs the
actual approval graph. The pool includes those two identities after eligibility
and deferral. Peer keys alone cannot
establish independence. This calculation does not change governed network policy.

The unimplemented concentration, seat-band and entity-correlation settings have
been removed from canonical parameters, profiles and genesis templates. Their
old fields are rejected, including zero-valued fields. Frozen policy/member
records and their native producer consumers are integrated. Current component
and network qualification is required; this contract does not attest completed rotation.

The canonical epoch identity must bind the complete generation, authorization,
ordered roster and original PoPs, network, mode and fresh leader seed. Every
signature must consume its epoch/context binding, and topology must consume the
fresh seed even when membership is retained. Idle chains produce no blocks.
Any protocol-authorized boundary block must retain its authenticated witness
and certified BLS committee decision. Replay, restart, formal and network
qualification remains open.

### Distributed beacon ceremony cutover

The first-release source candidate uses an all-edge Das–Ren ceremony over the
frozen target, with no public complaint or private-share reveal layout.
Each target seat publishes a fresh hybrid encryption public key signed by its
actual BLS consensus key. The signed key record binds the network, transition
ID, authority generation, complete DKG session, roster hash and recipient
index; the private key stays in that seat's broker custody. One dealer process
per seat generates only its own polynomial, signs its public commitment and
encrypts one verified contribution to each recipient. The private envelope is
signed by that dealer and uses canonical associated data consisting of a domain
tag, complete encoded DKG session, transition ID, authority generation, dealer
and recipient indexes, dealer commitment hash, recipient key digest and the
authenticated sharing height. The recipient checks that signature, exact
context and share equation, then signs one acceptance for the exact edge.

Use `iroha_crypto::hybrid::{HybridKeyPair, encapsulate, decapsulate}` for the
existing X25519/ML-KEM-768 key exchange and
`iroha_crypto::encryption::SymmetricEncryptor<ChaCha20Poly1305>` for nonce-bearing
AEAD over the associated data. Hybrid key and ciphertext owners now retain fixed
ML-KEM storage; private-share encryption returns the exact 124-byte envelope.
Contextual BLS signing uses one fixed-storage kernel for ordinary and prepaid
callers. Prepaid signatures retain their original output buffer and allocation
charge. Local preparation now constructs every phase output and its maximum
canonical frame before randomness or the durable attempt claim. Reducer rows,
snapshots and finalization retain their actual nested backing under the original
allocation pool; CLI and disposable coordinators consume that final owner.
The credential producer prepares exact secret output backing from that pool
before share extraction and encodes borrowed shares without a second output
allocation. Final export retains the private source, original descriptors and
write offsets on failure; retry verifies the same files and byte prefixes.
The canonical decoder now supports prepared destinations through the same generated
field walk as ordinary decoding. Separate commitment, delivery and final-session
banks retain their nested backing in the original pool, with exact source bindings
and unchanged canonicality checks. Genesis moves its finalized graph into a
prepared verifier instead of overlapping a cloned graph with the delivered snapshot.
The daemon's single `SeatDkgAttempt` retains the claim, input descriptors, partial
frames, decoded banks, signing phase and publication offsets across refusal.
It advances beyond signing before attempting publication and preserves the original
deadline. Native finality retains prepaid ranges into its original funded frame
through refused advancement. Ordinary and prepared journal decoding share the
same generated canonical field walk and source bounds; the native cursor uses
the same complete finality verifier. Journal indexes retain actual backing from
the original pool. TODO: fund the nested decoded SignedBlock and result graphs
through their complete physical lifetime.
These changes await fresh compilation, Core and daemon runtime qualification.
The crypto layer prepares encrypted private checkpoint banks before secret
production. Core derives checkpoint authority only from the exact signed genesis
body or verified committee selection and the original native finality cursor.
The canonical source record distinguishes signed genesis authorization from an
executed native tip; genesis provisioning never supplies a fictitious result.
The authenticated attempt cutoff extends beyond the acceptance window and cannot
be renewed by restoration.

The daemon publishes an immutable producer intent before secret production,
then the original private checkpoint, signed public output and complete phase
head. All original file and directory barriers complete before phase advancement
or secret retirement. The AEAD binds the intent, original claim and inherited
input identities. Restoration verifies the same source names and inodes before
and after syncing their held descriptors; a visible complete head alone is not
durable evidence. An original same-boot monotonic expiry cannot become a new
interval on restart.

Bounded generation, delivery and acceptance restoration reconstruct the original
prepared owners without RNG, re-signing, FIFO reopening or deadline renewal.
Each completed later intent binds the exact preserved input/native proof hashes
and inherited stream generations; restore replays genuine native ancestry and
checks every original signed capsule, acknowledgment and private equation before
installing that phase. Independent canonical output decoder banks preserve their
source identity through refusal. All exact raw file extents are admitted on the
original pool before the first private restore, and original file/directory
barriers complete before polynomial retirement or claim adoption.

A completed final aggregate now has a distinct checked native-finality context,
immutable extraction intent and encrypted aggregate/head files. Its original
96-byte scalar leaf and separate ciphertext/work/control backing remain charged
through a move-only export owner. The actual aggregation and nonce execute once;
individual contributions and acknowledgments remain until every original file
and directory barrier completes. The obsolete phase-four intent format and its
unused bank are removed directly.

Completed aggregate reload prepares only the final-session public decoder and
small aggregate bank. Nine exact original raw source extents precede private
restore. The original accepted head, intent, input marker and output bindings
remain checked; genuine H3→H4 native proofs authenticate their contexts. All same
held descriptors, named inodes and the parent directory are checked on both sides
of their actual sync barriers before claim or export adoption. The inherited
stream advances to its original empty generation and the same-boot expiry only
tightens. Provider handle/revision and the original sealed public owner bind the
four exact outputs; reload accepts only no outputs or a complete verified set,
without rewriting published bytes, RNG, signing or reconstructing erased private
phase graphs. The aggregate/export source controls await compilation and runtime.

An input marker or unfinished later producer cannot reopen a preceding phase.
TODO: restore partial input/producers and interrupted partial final outputs;
fund nested decoded native proof graphs; authenticate a rollback-resistant phase
head independently; and complete genuine 31-seat preparation and restore under
unchanged physical caps. The later restore source controls await compilation and runtime.
The four- and seven-seat disposable runs cover preparation and all-seat
process restart. Independent operator custody and full-size restoration
still require qualification.
The public reducer requires all `n` distinct
commitments and all `n²` distinct signed acceptances before the finalized
acceptance cutoff. It derives the transcript from those exact commitments; a
recipient aggregates only its locally decrypted contributions. A missing,
invalid, replayed or late edge cannot finalize the target. The current exact
quorum instead certifies retention and cancellation, and a later election uses
a new attempt and transcript. This keeps current-chain progress but lets one
uncooperative target block that transition's activation.

Each dealer and recipient needs a durable, owner-private, one-shot attempt
journal keyed by network and transition ID. It must retain the original public
commitment, encrypted outbound envelopes, accepted edges and local aggregate
across restart, reject conflicting replays and never regenerate a polynomial
for the same attempt. The dealer polynomial can be erased after every original
outbound envelope is durably stored. The source cutover spans DKG records in
`iroha_data_model::consensus`, public reduction and share verification in
`iroha_core::beacon`, and per-seat broker custody and authenticated exchange in
`irohad`. The public complaint/reveal fields and the all-secrets production
coordinator are retired. CLI and disposable-network orchestration remain to be
qualified. Exact incumbent-quorum
transcript finalization, all-seat readiness and boundary activation still need
their separate authenticated evidence; an all-edge receipt is not activation.

The live ML-DSA ceremony holds private records for the current round and the
last finished one. The worker removes older rounds once State has applied their
boundary, after durably raising a floor below which that custody never deals
again. The staged public frames of a removed round go with it if the archive
holds both certified originals. Retention over many epochs on real peers and a
backup restored under a newer State still require qualification. The
[beacon guide](../docs/source/sumeragi_pq_beacon.md) gives the backup rules.

The staking release checks require per-seat progress authentication,
network and generation binding of BLS consent and beacon readiness, the
pending transcript cutoff, and rejection of a different generation's DKG
at both bootstrap and restore.

The global committee remains exactly `3f + 1`, with `1 <= f <= 10` and exactly
`q = n - f` equal validator votes. Observers and admitted candidates cannot pad
quorum. Signed RS16 DA, canonical replay, source-bound evidence and the offline
monetary-authority policy remain mandatory.

## Validation

Global committee geometry and exact certificate cardinality are implemented.
Qualification must cover current Core, daemon, CLI, Torii and network consumers,
authenticated XOR identity, stake/fee/reward conservation, epoch transitions,
restart, resource admission and adversarial custody. Captured instruction records
retain strict identity checks and canonical roundtrips; no fallback decoder is
admitted. Run the maintained Sumeragi simulator and both protocol and Core mutation
gates; faults belong in the simulator, not node configuration. Real-peer
coverage includes `sumeragi.rs`, `sumeragi_lanes.rs` and the committee-transition
target. The single-lane Global fixture checks the signed XOR charge and the
universal data space on every paid progress, slash and withdrawal receipt.
Rejected work must carry the exact instruction invariant, including the
independently calculated liability height when applicable.
Skipped network tests and historical component results do not qualify
the current candidate.
