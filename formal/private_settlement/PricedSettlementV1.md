# PricedSettlementV1 model

TLC 2.19 checked the model on 9 and 12 December 2026 with TLA+ tools
1.7.4 (SHA-256 `936a2620...050e88`), OpenJDK 21, module SHA-256
`26c4a2d2...0900ab6` and the runner's options (`-workers 1 -fp 0 -seed
20260829`). SANY accepted the module. Both runs reproduced all eleven
expected outcomes and the four complete graph sizes. The table records
the first run. TLC detected the two liveness violations after exploring
3,778 and 4,604 distinct states on the second run. Counts at early
termination can vary.

The priced model runs separately from the release matrix in
`scripts/formal/run_atomic_private_settlement_tlc.sh`. Its results fall
outside the scope of `MODEL_CHECK_EVIDENCE.md`.

Both runs checked the earlier module with note-pool locks. The table
below records those results. The current module uses anchored spends.
TODO: rerun all eleven TLC configurations and replace the status.

## What is modelled

The priced settlement of `specs/private_swap.md` (sections 3, 6 and 8):

- two legs, the paying leg `A` and the delivering leg `B`, each spending from
  its own note pool, whose head is a counter of applied deltas; a leg anchors
  its spends at a retained note root and names no successor, so completion
  appends to the note head current then;
- one swap pool with head `<<epoch, state>>`, and two competing bundles that
  both name the initial head `<<0, "S0">>` as predecessor;
- Prepare: each leg's committee certifies its leg and a swap statement digest,
  `"Stmt"` (the manifest's) or `"Other"` (an adversary showed it another
  statement);
- registration by the sponsor: both Prepare certificates over `"Stmt"`, the
  predecessor equal to the current head, and a free swap pool lock; it locks
  the swap pool head and no note pool;
- an LP pool update (`epoch + 1`) allowed only while the head is unlocked
  (`MaxLpUpdates`);
- the section 8 completion rule: committees certify Commit only for the
  registered barrier; the sponsor or a non-sponsor relayer records each
  certificate; recording the last one at a height not after `ExpiryHeight`
  applies both legs, the pool transition and one receipt and releases the
  locks in the same step; no abort of a registered bundle; after expiry any
  present party releases exactly the registered locks; before registration
  the sponsor withdraws freely;
- an abstract height advancing nondeterministically to `ExpiryHeight + 1`;
- adversaries: no sponsor step is fair (the sponsor may stop at any point);
  up to `MaxCommitteeOutages` committees become permanently unresponsive;
  `RelayerPresent = FALSE` removes the relayer.

The model assumes valid, retained note anchors, disjoint note resources and
sufficient append capacity. It omits note reservation rows, the swap relation
and leg proofs (a certificate is a tag), amounts, prices and reserves,
the `LadderV1` arithmetic, note contents,
fees, committee quorums and validator faults (modelled in
`AtomicPrivateSettlementV1CommitteeFaults.tla`), crashes and local staged
reservations, auditing, the market rate (any state after registration is one
in which the rate may have moved), and the order of transactions within a
height. Completion relies on the swap lock in this model. The Rust
planner also rechecks the swap predecessor and the absence of a recorded
transition before applying the final certificate.

## Properties

| Name | Kind | Meaning |
| --- | --- | --- |
| `TypeOK` | invariant | types and bounds |
| `AtomicApplication` | invariant | per bundle: both legs, pool transition and receipt are all applied, or none |
| `SingleSuccessor` | invariant | a pool head never has two different successors; an applied bundle's predecessor was the head at registration and at application |
| `OneRegistrationPerHead` | invariant | at most one registered bundle per pool head |
| `SameSwapStatement` | invariant | a registered or completed bundle has both Prepare certificates over its manifest's swap statement |
| `LocksExact` | invariant | a bundle holds exactly the swap pool lock while registered, and none otherwise |
| `LocksReleasedExactly` | action property | ending a registration frees all its locks and no other bundle's lock |
| `NoPreExpiryAbort` | action property | a registered bundle leaves `Registered` other than by completion only after expiry |
| `NoValueOnCommitAlone` | invariant | only completed bundles have applied anything; note heads and the pool epoch count exactly the applications and LP updates |
| `NoValueOnCommitAloneTemporal` | action property | a step that changes no bundle status changes no balance or application record |
| `TerminalExclusive` | invariant | a receipt exists exactly for a completed bundle; a withdrawn, released or aborted bundle applied nothing |
| `TerminalStable` | action property | a terminal bundle's status, records and effects never change |
| `NoSponsorVetoState` | invariant | with a relayer present, a registered bundle in the open window (no silent committee, height not after expiry) always has an enabled committee or relayer step |
| `NoSponsorVeto` | temporal (`FairSpec`) | with a relayer present, a registered bundle completes unless the window closes first, even if the sponsor never acts again |
| `ExpiredLocksEventuallyReleased` | temporal (`FairSpec`) | with a relayer present, a registered bundle past expiry is eventually released |

`FairSpec` has weak fairness on committee Commit certification, relayer
recording and relayer release only. `NoSponsorVeto` is written as
`Registered ~> (Completed \/ ~VetoFreeWindow)`; since height and the set of
silent committees never decrease, it equals
`[](Registered => VetoFreeWindow) => (Registered ~> Completed)`.
`NoSponsorVetoState` is its reachability form: each committee or relayer step
strictly grows that bundle's finite certificate or record sets, and the last
record completes the bundle, so committees and the relayer alone finish it
without any height step.

## Configurations and expected results

All configurations use `InitialHeight = 0`, `ExpiryHeight = 2`,
`MaxLpUpdates = 1`. Outcomes and state counts are TLC's (2026-12-09).

| Config | Spec | Variation | TLC outcome | Exit | Distinct states |
| --- | --- | --- | --- | ---: | ---: |
| `PricedSettlementV1_2.cfg` | `FairSpec` | none | no error | 0 | 4,608 |
| `PricedSettlementV1_shared_note_pools.cfg` | `FairSpec` | `DisjointNotePools = FALSE` | no error | 0 | 4,608 |
| `PricedSettlementV1_no_relayer.cfg` | `FairSpec` | `RelayerPresent = FALSE` | no error (safety and action properties only) | 0 | 4,608 |
| `PricedSettlementV1_expiry.cfg` | `FairSpec` | `MaxCommitteeOutages = 1` | no error | 0 | 13,824 |
| `PricedSettlementV1_sponsor_only_completion_bug.cfg` | `Spec` | (a) `SponsorOnlyCompletion` | `Invariant NoSponsorVetoState is violated`, 5 steps | 12 | stopped at 828 |
| `PricedSettlementV1_sponsor_only_completion_liveness_bug.cfg` | `FairSpec` | (a) `SponsorOnlyCompletion` | `Temporal properties were violated`, ends stuttering while registered | 13 | 4,608 |
| `PricedSettlementV1_pre_expiry_abort_bug.cfg` | `Spec` | (b) `AllowPreExpiryAbort` | `Action property NoPreExpiryAbort is violated`, 4 steps | 13 | stopped at 379 |
| `PricedSettlementV1_pre_expiry_abort_liveness_bug.cfg` | `FairSpec` | (b) `AllowPreExpiryAbort` | `Temporal properties were violated`, ends stuttering after `SponsorAbort` | 13 | stopped at 4,595 |
| `PricedSettlementV1_skip_pool_lock_bug.cfg` | `Spec` | (c) `SkipPoolLock` | `Invariant SingleSuccessor is violated`, 8 steps | 12 | stopped at 3,144 |
| `PricedSettlementV1_partial_apply_bug.cfg` | `Spec` | (d) `PartialApply` | `Invariant AtomicApplication is violated`, 7 steps | 12 | stopped at 2,162 |
| `PricedSettlementV1_mismatched_swap_statement_bug.cfg` | `Spec` | (e) `AllowMismatchedSwapStatement` | `Invariant SameSwapStatement is violated`, 3 steps | 12 | stopped at 145 |

The complete graphs of the four passing configurations have depth 15 (16 for
`_expiry`). The shortest counterexamples TLC printed:

- (a) Prepare A, Prepare B, Register, Commit A, Commit B: registered, both
  certificates exist, the relayer may not record; the sponsor withholds.
- (b) Prepare A, Prepare B, Register, SponsorAbort at height 0.
- (c) Prepare A, Prepare B, Register, Commit A, Commit B, Record A, LpUpdate,
  Record B: the head `<<0, "S0">>` gets two successors. Under (c)
  `LocksExact` and `OneRegistrationPerHead` are expected to fail too; the
  configuration omits them so that the reported failure is `SingleSuccessor`.
- (d) Prepare A, Prepare B, Register, Commit A, Commit B, Record A, Record B.
- (e) Prepare A with `"Stmt"`, Prepare B with `"Other"`, Register.

`_no_relayer` first listed `NoSponsorVeto` and
`ExpiredLocksEventuallyReleased`. With `RelayerPresent = FALSE` both are
tautologies and TLC refused them (exit 77, "Temporal formula is a
tautology"), so that configuration now checks the safety invariants and the
action properties only.

## Commands

The runner's options, with this module (from `formal/private_settlement`,
`TLA2TOOLS_JAR` naming the pinned TLA+ tools 1.7.4 JAR):

```sh
java -cp "$TLA2TOOLS_JAR" tla2sany.SANY PricedSettlementV1.tla
for cfg in \
  PricedSettlementV1_2.cfg \
  PricedSettlementV1_shared_note_pools.cfg \
  PricedSettlementV1_no_relayer.cfg \
  PricedSettlementV1_expiry.cfg \
  PricedSettlementV1_sponsor_only_completion_bug.cfg \
  PricedSettlementV1_sponsor_only_completion_liveness_bug.cfg \
  PricedSettlementV1_pre_expiry_abort_bug.cfg \
  PricedSettlementV1_pre_expiry_abort_liveness_bug.cfg \
  PricedSettlementV1_skip_pool_lock_bug.cfg \
  PricedSettlementV1_partial_apply_bug.cfg \
  PricedSettlementV1_mismatched_swap_statement_bug.cfg
do
  java -XX:+UseParallelGC -cp "$TLA2TOOLS_JAR" tlc2.TLC \
    -cleanup -workers 1 -fp 0 -seed 20260829 \
    -metadir "metadir/${cfg%.cfg}" -config "$cfg" PricedSettlementV1.tla
done
```

One configuration, for example:

```sh
java -XX:+UseParallelGC -cp "$TLA2TOOLS_JAR" tlc2.TLC \
  -cleanup -workers 1 -fp 0 -seed 20260829 \
  -metadir metadir/PricedSettlementV1_2 \
  -config PricedSettlementV1_2.cfg PricedSettlementV1.tla
```

Expected exit statuses follow `scripts/formal/tlc_result_contract.sh`: 0 for
the positive configurations, 12 for the invariant violations ((a), (c), (d),
(e)), 13 for the action-property violation of
`PricedSettlementV1_pre_expiry_abort_bug.cfg`, and 13 (TLC's temporal-property
status) for the two `_liveness_bug` configurations.

## Not verified

- The two properties that TLC reports as violated in the `_liveness_bug`
  configurations are not named in its output; the traces end in the states
  `NoSponsorVeto` describes.
- Larger constants (more heights, more LP updates, more than two bundles).
- Formal correspondence between this model and Rust. The ledger implements
  section 8 of `specs/private_swap.md` in `plan_priced_commit_record_v1` and
  `plan_priced_release_v1`. The State test `priced_relayer_atomic_end_to_end`
  exercises the completion rule on one execution. No refinement proof relates
  those handlers to the complete state graph.
