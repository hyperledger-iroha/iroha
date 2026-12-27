---
title: Relay Incentive & Credits Plan (SNNet-7)
summary: SNNet-7 bonding, measurement, and XOR payout architecture for the SoraNet relay programme.
---

# Relay Incentive & Credits (SNNet-7)

SNNet-7 defines the incentive pipeline for SoraNet relays. The workstream
covers bonding requirements for exits, blinded bandwidth attestations, epoch-level scoring, XOR
treasury payouts, and the observability story needed for Sora Parliament oversight. This document
tracks the artefacts implemented in this repository and the follow-up items required to complete
the roadmap milestone.

## Goals & Scope

- Enforce a deterministic minimum bond for exit-capable relays so Sybil costs remain aligned with
  the anonymity budget.
- Collect blinded bandwidth proofs and uptime counters per relay/epoch and expose them through
  Norito payloads that the treasury pipeline can verify offline.
- Convert relay metrics into XOR payout instructions that integrate with Sora Parliament budget
  approvals and share treasury reporting with the broader storage incentives stack.
- Surface clear dashboards: per-relay earnings, QoS trends, and compliance status, all derived from
  the data model types shipped with SNNet-7.

## Bonding & Policy Surface

- `RelayBondPolicyV1` and `RelayBondLedgerEntryV1` in
  `crates/iroha_data_model/src/soranet/incentives.rs` hold the minimum exit bond, the bond asset, the
  uptime floor and one bond record per relay. `RelayBondLedgerEntryV1::meets_exit_minimum`
  checks an exit relay against the minimum.
- World state holds no relay bond. A bond is attested when Parliament approves the budget: the
  approved payout route contains the exact bond record. Nothing in this pipeline proves that the
  funds are still locked, and there is no bond to slash. The approver must check the lock before
  approval and again whenever a budget is renewed.
- Bonds, balances, payouts and dispute adjustments use the non-negative `Quantity` type.
- `RelayRewardEngine` in `crates/sorafs_orchestrator/src/incentives.rs` pays zero when an exit
  relay's approved bond is below the minimum.
- Directory publishers can now invoke `RelayDirectory::enforce_exit_bond_policy` (see
  `crates/sorafs_orchestrator/src/soranet.rs`) to revoke exit roles for relays whose bond ledger
  entries are missing, use the wrong asset, or fall short of `RelayBondPolicyV1::minimum_exit_bond`.
  The helper returns structured demotion reasons so governance tooling can surface audit trails.

## Bandwidth Measurement & Proof Flow

- `RelayBandwidthProofV1`, `BandwidthConfidenceV1`, and the supporting measurement identifiers live
  in the SoraNet data model. Blinded measurement clients sign these payloads before shipping them to
  relays/treasury. Each proof carries the client's key as `verifier_key`, outside the signed payload;
  verification refuses a key that does not bind `verifier_id` (`VerifierKeyMismatch`) before it checks
  the signature (`specs/account_id_commitment.md` section 6.2).
- The payload names the `network_id` of the measured relay. The verifier signs the BLAKE3 derive-key
  digest of the canonical payload with the context `iroha.soranet.relay-bandwidth-proof.v1`, so a
  signature for another network or purpose is not a measurement. The relay
  (`incentives.network_id`) and the epoch check both refuse proofs for another network.
- **No measurement client ships with this repository.** Only tests produce signed proofs. Without a
  client, no real epoch can be closed.
- `tools/soranet-relay/src/incentives.rs` introduces `RelayPerformanceAccumulator`, which deduplicates
  measurement flows, tracks the minimum confidence per epoch, and aggregates verified byte counters.
- `RelayEpochMetricsV1` captures uptime, bandwidth, and compliance inputs for an epoch. The
  relay emits intermediate Norito snapshots for operations. These snapshots carry no payout authority.
- The relay runtime now feeds blinded bandwidth proofs arriving over QUIC into
  `RelayPerformanceAccumulator` in real time, deduplicating measurements and exposing the live state
  via Prometheus for downstream treasury tooling.
- Relay admission keeps the epoch vector and each sorted measurement-ID vector
  inside configured first-release corridors (16 epochs and 4,096 IDs per epoch
  by default, at most 256 epochs and 65,536 IDs in aggregate). The 4 KiB proof
  frame is decoded under explicit Norito allocation/depth limits; capacity is
  checked before retention, and snapshots move one requested epoch rather than
  cloning every resident epoch. Encoded spool records are capped at 4 MiB.
  A new epoch closes the oldest one, whose snapshots are already in the spool.
  A closed epoch never opens again. The relay refuses a proof for an epoch
  after the next one or before the retained window.

## Closed epoch acceptance

The treasury accepts one canonical Norito `FinalizedRelayEpochV1` per relay and
epoch. The implementation is in
[`finalized.rs`](../../crates/sorafs_orchestrator/src/incentives/finalized.rs).
Reward configuration requires a nonzero `budget_approval_id` and a separate
`epoch_policy` containing the approved `chain_id`, checked genesis-derived
`network_id`, `epoch_secs` (3,600 for the relay), `auditor` public key,
`measurement_verifiers` (1–64 distinct single-key account IDs),
`measurements_per_verifier` (the positive number of flows scheduled for each
account per relay per epoch, with at most 65,536 in total) and
two floors, each 1–1,000 per mille:

- `measurement_confidence_floor_per_mille` is the lowest confidence that a verifier
  may sign for a usable measurement.
- `verified_share_floor_per_mille` is the lowest payable share of scheduled
  measurements with a usable proof, see
  [scoring](#epoch-scoring--reward-calculation).

Treasury obtains these inputs independently of the reports. The auditor, measurement
signers and measured relay use distinct identities. Operators must establish
organizational independence separately.

The budget also specifies a `treasury_account` and 1–65,536 `payout_routes`.
Each route binds an inclusive `first_epoch` through `last_epoch` interval,
an exact `bond` (`RelayBondLedgerEntryV1`) and a `beneficiary`. Sort routes by
relay ID and starting epoch. Intervals for one relay must be disjoint.
The bond must use the policy asset and already be active at the start of
the interval. A daemon manifest or command-line argument cannot substitute
another bond or recipient. The auditor and measurement accounts cannot
receive payouts or act as treasury.

`iroha app sorafs incentives budget-digest --config candidate.json` computes
a proposal with `budget_approval_id` set to `null` in the input. The result
is the 32-byte BLAKE3 derive-key hash with context
`iroha.soranet.relay-reward-budget.v1` over the canonical Norito
[`RelayRewardBudgetV1`](../../crates/sorafs_orchestrator/src/incentives/approval.rs).
It covers the epoch and bond policies, scoring parameters, treasury account
and payout routes. It excludes the digest itself and local `metrics_log_path`.

After Parliament approves the proposal, record that digest in
`budget_approval_id`. Independently obtain the current approved digest from
authenticated governance records and pass it in hex as `--approved-budget` to
`finalize`, `compute`, service `init`, `process`, `record`, `daemon`, `shadow-run`,
`dispute resolve`, `adopt-budget`, `resume` and `audit` with scope `budget` or
`all`. Never source this pin from the candidate configuration or payout state.
Offline evidence generation and accounting check equality with this pin.

### Budget succession

One ledger serves every budget. It holds the adopted budgets in order, and a
relay epoch can be paid once across all of them. When Parliament approves the
next budget:

1. End the old routes and start the new ones at the same epoch boundary.
2. Run `service adopt-budget --state <ledger> --config <new.json>
   --approved-budget <new digest>`. It refuses a route that starts at or before
   an epoch already paid to that relay. If the daemon still owes files from an
   interrupted run, run it once with `--once` and the old pin first.
3. Process the remaining reports of the old budget with the old pin and
   `--transfer-out`. The on-chain parameter names one budget, so
   `--submit-transfer` refuses the old one after the change.
4. Restart the daemon with the new pin.

An epoch covered by a later adopted budget cannot be paid under an earlier one.
Disputes keep the terms of the budget that paid the epoch. `init --force` never
replaces a ledger that holds a payout, submission, dispute, unwritten file, halt
or second budget.

Measurement clients supply their signed `RelayBandwidthProofV1` records to the
auditor. The auditor reconciles the full set against the measurement schedule,
checks uptime and compliance independently, and supplies a
`RelayEpochEvidenceV1` JSON object with `relay_id` (32 bytes in hex), `epoch`,
`uptime_seconds`, `compliance`, `proofs` and `missed`. The auditor signs with the
key in the client configuration.

Every scheduled measurement needs either a proof or a signed statement that it is
missing. `missed` holds at most one entry per verifier, with `verifier_id`, a
positive `count` and a `reason` of 1–256 bytes. A missed measurement contributes
zero verified bytes and lowers the verified share of the epoch. It is never
estimated. A proof with less confidence than
`measurement_confidence_floor_per_mille` is refused. The auditor leaves it out and
lists the measurement as missed with that reason. An absent relay report is not a zero either: the epoch stays unpaid
and a [shadow run](reports/incentive_shadow_run.md) reports the gap.

```sh
iroha --config auditor.toml app sorafs incentives finalize \
  --approved-budget "$APPROVED_BUDGET" \
  --config reward_config.json --evidence evidence.json --out-dir closed
```

The command exclusively publishes `closed/relay-<lowercase-hex>-epoch-<n>.to`.
The signed statement contains the chain, network, approval digest, epoch width,
closing timestamp and reviewed evidence sorted by measurement ID. The auditor
signs the 32-byte BLAKE3 derive-key result with context
`iroha.soranet.finalized-reward-epoch.v1` and the canonical Norito statement
frame as the input. The reward instruction records this commitment in
`finalized_epoch_digest`. Input files are bounded to 64 MiB.

For epoch `n`, the Unix interval is `[n * epoch_secs, (n + 1) * epoch_secs)`.
The signing and accepting clients require the interval to have ended. A
future signature timestamp or excessive uptime fails admission. Treasury
verifies the configured auditor signature, matches the bond to the relay and
checks every signed measurement against its trusted verifier roster, network, relay,
epoch and timestamp. It requires 1–65,536 strictly ordered, unique measurement
IDs, positive sample counts and a confidence between the approved floor and 1,000.
A minimum sample count would need a justification from the measurement method,
which does not exist yet. For each verifier, the proofs and the missed count must
add up to the schedule exactly. It recomputes bandwidth, the verified share and the
uptime ratio with integer arithmetic. Each verifier
can fill at most its equal share of `bandwidth_target_bytes`. The remainder of
the division goes to the first verifiers in the roster. One verifier therefore
cannot stand in for the others.
The auditor remains responsible for matching flow IDs to actual assignments,
identifying selectively substituted samples, actual uptime and the compliance verdict.

`compute`, `service process`, `service record`, `service shadow-run` and
`service daemon` all require these signed inputs. `record` additionally
requires `--metrics`, `--bond` and `--beneficiary` to reproduce the exact
external instruction before exporting or submitting a transfer. Only the
trusted local ledger is used to restore previously accepted rewards. Batches
reject duplicate relay epochs before updating the ledger and apply payouts
in epoch and relay order. A repeated identical daemon report is idempotent.
A different commitment for an already recorded epoch raises an error. Corrections
use the dispute process.

### Live submission authority

Governance publishes the active budget as the Global custom parameter
`soranet_reward_budget_v1`. Its payload is a JSON string containing the
lowercase hex digest. `RewardConfig::budget_parameter` prepares this value.
The offline `budget-digest` command prints it as `candidate_parameter` for
review alongside `candidate_budget_digest`.
To revoke it, replace the string with `"revoked"`. Absent parameters,
revocations and different commitments all refuse submission.

**The chain does not check that Parliament approved the value.** Any account with
`CanSetParameters` can activate, replace or revoke the budget, and no Parliament
proposal type sets this parameter. The parameter therefore shows which budget is
active, not that it was approved. The digest in `--approved-budget`, which the
operator obtains independently, is the check that protects a payout. A budget
on the chain that differs from this digest authorizes nothing.

`service process` and `service record` with `--submit-transfer` require
`--approved-budget` plus the following independent evidence.

- `--trusted-checkpoint` supplies a canonical `SumeragiFinalityCheckpoint`
  retained by the operator. `--checkpoint-blake3` pins the exact bytes using
  a separately authenticated lowercase hex digest.
- Repeat `--finality-peer BLS_KEY=URL` for selected validator endpoints.
  The CLI uses credential-free public clients for these reads. It verifies
  the contiguous Global prefix from the checkpoint, including committee
  changes, and requires a fresh challenge-bound quorum at the exact same
  tip height and block hash. A lagging attestation cannot count toward
  this quorum. An idle chain can re-attest its existing tip.
- `--world-snapshot` supplies the complete canonical `WorldStateSnapshotV1`
  at that tip. The CLI checks the compiled native schema, authenticates the
  snapshot against the certified block, and verifies the exact
  `world.parameters` preimage read from the configured treasury client.
  Any change of tip that invalidates the evidence requires a fresh snapshot.

The ledger retains the accepted height and certified context ID with the
payout. It rejects a lower height or a conflicting decision at the same
height, including after a restart. `service init --force` can replace only
empty state. This check authorizes the CLI at submission time. The ordinary
transfer instruction itself carries no execution-time budget condition.
External submitters must independently check current authorization before
using any offline export.

### Restart and output handling

State writers take an exclusive sidecar lock before reading and atomically
replace the ledger. An operator command fails when another process holds the
lock. The daemon skips that poll and tries again, and with `--once` it fails.

The ledger is saved before any payment leaves it. `process`, `record` and
`dispute resolve` save the payout or credit together with the list of files they
owe, write each file completely or not at all, and then clear the list. The next
payout command finishes an interrupted list first. An output path may already
hold the identical file. Any other content stops the command and is never
replaced.

The ledger never records a payout without its payment, because a recorded epoch is
closed. `process` and `record` need either `--transfer-out` or `--submit-transfer`,
a credit needs `--transfer-out`, and the daemon needs `--transfer-out-dir`. Without
a payment path they refuse before they change the ledger. Both paths together would
issue the same payment twice. A transfer file holds one epoch, so `process` with
several reports needs `--submit-transfer`.

The daemon reloads the ledger under the lock on each poll, records
the approved instructions and a pending export range, then publishes immutable
files. A restart rechecks the original reports, bonds and beneficiaries against
that range before filling missing outputs. Existing files must match exactly.
The daemon clears the pending range durably before archiving any signed input.
Use separate operator-owned directories for inputs, exports and archives.

An export is an instruction file. Downstream systems must deduplicate by
network, budget, relay and epoch and retain files while exports are pending.
Explicit CLI submission requires a treasury client matching the approved
chain, network and account. Piped instruction input and emit-only mode are
rejected. For a payable batch both commands obtain the selected fee quote
and sign the exact transfers before publishing the ledger. The quote must
match the certified tip's next height and ledger time. The signed TTL is
bounded by both the configured lifetime and the remaining authorization
window. A failed preflight leaves the epochs available for processing.

Each submission atomically saves the payout rows, authorization checkpoint
and an `Unresolved` entry in `submissions` before dispatch. The entry holds
the signed transaction hash, the certified height of its authorization, the
signed expiry in Unix milliseconds and the half-open payout range
`[first_payout, end_payout)`. The ledger stores no signed
transaction bytes. Zero-only batches and offline exports have no submission.
The CLI submits at most once and records the outcome before printing a
receipt. `NotDispatched` means the window closed during publication and
the CLI skipped submission. `Confirmed` means that the node reported the exact hash
as applied in Global state. Every other attempt remains `Unresolved`, also when a node
answers that the payment was refused or has expired: the CLI prints that answer,
but only verified blocks can release the transfers for another payment. They also
decide about a `Confirmed` payment, because a faulty node can report a payment that
no block holds.

`iroha app sorafs incentives service submission-status --state <file>`
reports these local observations and the corresponding nonzero relay
epochs offline. No recorded outcome unlocks an epoch for reissue.

`service resolve-submissions` replaces `Unresolved` and `Confirmed` with the final result. It
takes the same chain options as [`reconcile`](#reconciliation), never signs or
sends, and works on a halted ledger. It verifies every block from the pinned
checkpoint through `--through-height` and accepts only this evidence:

- `Applied` or `Rejected` if a verified block holds the transaction.
- `Expired` if no verified block holds it, the checkpoint is not above the height
  of its authorization, and the last verified block was created after the signed
  expiry. Validators refuse an expired transaction by block time, and block times
  always grow, so no later block can hold it.

Otherwise the entry stays as it is, and the command names the height or time
that is missing. An idle chain creates no blocks. In that case, wait for the next
transaction on the network and run the command again. The local clock and a node's
"not found" answer prove nothing. A final result never changes.

### Paying what is still owed

A recorded transfer can stay unpaid: its submission was refused, expired or never
sent, or its exported file was lost. The ledger alone cannot tell whether it was
paid. `service owed-transfers` therefore reads the verified blocks with the rules of
[`reconcile`](#reconciliation) and prints the transfers that no payment made:

```sh
iroha --config treasury.toml app sorafs incentives service owed-transfers \
  --state ledger.json --approved-budget "$APPROVED_BUDGET" \
  --trusted-checkpoint checkpoint.nrt --checkpoint-blake3 "$CHECKPOINT_BLAKE3" \
  --finality-peer "$BLS_KEY=https://validator.example/" \
  --through-height "$HEIGHT" --external-transaction "$HASH" > owed.json
iroha --config treasury.toml --fee-payer authority tx prepare --journal payment < owed.json
iroha --config treasury.toml tx submit --journal payment
```

List every external payment, as for `reconcile`, also one that is still under way.
The command records nothing and prints no transfer at all if one of these conditions
fails:

- Missing transfers are the only difference between the ledger and the blocks. Run
  `reconcile` first and explain every other entry.
- The trusted checkpoint is not newer than the end of the first recorded epoch. A
  payment before the checkpoint would not be seen, and equal transfers of two epochs
  are interchangeable.
- The last verified block was created at most five minutes before the command
  started. On an idle network, wait for the next block.
- The ledger is not halted and owes no file from an interrupted command.

**Two cases stay with the operator.** A payment in a later block, or one that is signed
but in no block, cannot be seen unless it is listed. An exported file that turns up
again would pay the same transfer. Delete all other files and unsent payments for the
printed entries, pay the list once, and pass the transaction hash to `reconcile` with
`--external-transaction`. Never pay an older list. Print a new one.

### Halting payouts

`service halt --state <ledger> --reason <text>` stops `process`, `record`,
`dispute resolve`, `owed-transfers`, `init --force` and the daemon. The halt is
part of the ledger, so it survives restarts and applies to every process that uses
the ledger. The command waits for a running command to finish. A halted daemon
keeps running, issues nothing and reports `soranet_reward_halted 1`.
`service resume --approved-budget <pin>` requires an approved budget and a ledger
that replays completely. `halt` cannot recall a transfer that was already
submitted or exported.

To stop live submissions for every ledger, the authority over
`soranet_reward_budget_v1` sets it to `"revoked"`. The
[rollback playbook](../../fixtures/documentation/soranet_incentive_parliament_packet/rollback_plan.md)
combines both steps.

### Disputes

A dispute changes a recorded epoch in one of three ways:

- `no-change` closes it.
- `credit` issues a further treasury transfer. The payout and all credits of an
  epoch never exceed the approved `base_reward`.
- `debit` records an outstanding recovery, at most what the relay received for
  the epoch. The treasury cannot sign for the relay, so a debit has no transfer
  and does not reduce the net amount paid. Collecting it is a separate process.

The ledger numbers resolutions in the order they were made and replays them in
that order.

### Reconciliation

`service reconcile` compares every nonzero payout and dispute credit in the
ledger with finalized treasury transactions. It accepts no asserted transfer
list.

```sh
iroha --config treasury.toml app sorafs incentives service reconcile \
  --state ledger.json \
  --trusted-checkpoint checkpoint.nrt --checkpoint-blake3 "$CHECKPOINT_BLAKE3" \
  --finality-peer "$BLS_KEY=https://validator.example/" \
  --through-height "$HEIGHT" \
  --external-transaction "$HASH" --report-out reconciliation.json
```

- The transaction hashes come from the ledger's `submissions`. For exported
  transfers, credits and replacements of failed submissions, the operator lists the
  hash of each payment with `--external-transaction`.
- The command verifies every block after the pinned checkpoint through
  `--through-height`, including inputs merged from lanes and revealed sealed
  transactions. Use the current height of the network, and a checkpoint that is not
  newer than the first payment. One endpoint is enough, because every proof is
  verified and no height can be left out.
- A submission must contain exactly the transfers of its ledger rows in order,
  signed by the treasury. An external payment must contain only transfers that
  the ledger still expects. Each expected transfer is settled once.
- The command fails when a transfer is missing, a transaction differs, or an
  external payment was refused or contains anything else.
- A submission that is in no verified block must be proven expired by the same rule
  as in `resolve-submissions`. It fails if the ledger records it as `Applied` or
  `Rejected`.
- The report lists every other transaction that a treasury of the ledger signed. It
  is `unrelated` if it is a plain list of asset transfers to accounts without a payout
  in the ledger. Anything else that was applied is `mismatched`, and the command fails.
- `overpayments` compares what each beneficiary received from a treasury with the
  settled transfers. The amounts come from the transfer records that the block
  certificate binds. They include transfers by a contract, a trigger or a delegate.
- Use a separate treasury account for each ledger and for nothing else. Payments of
  another ledger to the same relays look like double payments.
- A clean report can be
  [signed and verified](reports/incentive_shadow_run.md#signing-and-verification).
  It names the ledger and checkpoint digests and holds no generation time, so
  repeating the command gives the same bytes.

The report proves that every recorded payment was made exactly as recorded, and that
no beneficiary received more from a treasury in the verified blocks. It does not cover
later or earlier blocks, a payment from another account, or treasury funds that reach a
beneficiary through a third account.

## Epoch Scoring & Reward Calculation

All divisions round down, and every step uses integers.

1. `uptime` is the observed uptime per mille of the epoch.
2. `bandwidth` is the credited verified bytes per mille of `bandwidth_target_bytes`, at most 1,000.
3. The uptime share is `uptime_weight * 10,000 / (uptime_weight + bandwidth_weight)`. The bandwidth
   share is the rest of 10,000. Only these two weights are normalised.
4. `score = (uptime * uptime share + bandwidth * bandwidth share) / 10,000`.
5. `payout = base_reward * score * (10,000 - penalty) / 10,000,000`, rounded down to nine decimals.
   The penalty is `compliance_penalty_basis_points` for a `Warning` epoch and zero otherwise.

`base_reward` is therefore the most one relay can earn in an epoch. An epoch pays zero when one of
these conditions holds. The first one that applies is recorded as `skip_reason`.

| `skip_reason` | Condition |
|---|---|
| `bond_asset_mismatch` | The bond uses another asset than the policy. |
| `insufficient_bond` | An exit relay's bond is below `minimum_exit_bond`. |
| `compliance_suspended` | The auditor's verdict is `Suspended`. |
| `uptime_below_floor` | Uptime is below `uptime_floor_per_mille`. |
| `verified_share_below_floor` | Usable proofs per mille of the schedule are below `verified_share_floor_per_mille`. |
| `zero_score` | The score is zero, for example for an idle relay without uptime or traffic. |
| `zero_payout` | The payout rounds down to zero. |

- A zero payout is recorded like any other, so the epoch is closed.
- Every instruction names the budget approval digest and the digest of its signed report.
- `reward_recompute.rs` in the CLI implements the same rules a second time without calling the
  engine. A shadow run fails when the two differ for any epoch.
- The orchestrator can persist reconstructed `RelayEpochMetricsV1` snapshots via the optional
  `RewardConfig::metrics_log_path` for scoring diagnostics. Retain the signed reports for replay.
  The append-only log contains adjacent canonical V1 frames; replay isolates each complete
  header/padding/payload record and rejects noncanonical, corrupt, or partial trailing records.
  `read_metrics_log(path, MetricsLogReadLimitsV1)` requires positive caller-selected batch limits
  before filesystem access: at most 64 MiB of complete frames, 65,536 records, and 256 MiB of
  Norito-accounted cumulative allocation requests. The input ceiling follows the existing archive
  scale, while independent record/allocation ceilings cover the returned vector, reader buffer,
  instrumented nested decoders (including Metadata's entry vector, owned children and conservative
  B-tree node estimate), and geometric output growth across the whole batch. These modeled cumulative
  charges are not an exact process-heap/RSS bound or an audit of every allocator request; allocator
  exhaustion can still abort. Each record also
  retains the global payload ceiling; appending counts its canonical output and enforces the
  full-frame replay ceiling before output allocation. Batch exhaustion is an error, not a partial
  replay. These offline limits are separate from disk retention.

## Treasury & XOR Integration

- Payout instructions reuse the XOR asset tracked by the bonding policy; no additional asset wiring
  is required. The orchestrator emits sealed instructions referencing `RelayRewardInstructionV1`
  so the treasury daemon can batch them into XOR transactions.
- `RelayPayoutService` (`crates/sorafs_orchestrator/src/treasury.rs`) bridges the reward engine with
  `soranet_incentives::RelayPayoutLedger`, records per-epoch payouts, materialises XOR
  transfers, manages `RelayRewardDisputeV1` lifecycles (credit/debit/no-change), and exposes
  dashboard-ready aggregates for the treasury daemon.
- `iroha app sorafs incentives service <subcommand>` drives the payout workflow. `init` creates the
  ledger, `adopt-budget` adds the next budget, `process` records epoch rewards, `record` checks
  externally prepared instructions, `dispute` manages credits and recoveries, `daemon` polls the
  closed epoch directory, `halt` and `resume` control payouts, `dashboard` shows earnings, `audit`
  checks bonds and budgets, and `shadow-run`, `reconcile` and `sign-report` produce the evidence for
  governance. All of them use the ledger rules of `RelayPayoutService`.
- The `daemon` subcommand consumes signed reports from `--metrics-dir closed`, looks up relay metadata
  (beneficiary account and bond ledger entry) from a JSON config, writes the transfers into the
  required `--transfer-out-dir`, and optionally exports the reward instructions and archives the
  processed reports. A minimal config looks like:

  ```json
  {
    "relays": [
      {
        "relay_id": "c4c2…ff2e",
        "beneficiary": "<i105-account-id>",
        "bond_path": "/var/lib/incentives/bonds/relay-c4c2ff2e.to"
      }
    ],
    "metrics_textfile": "/var/lib/node_exporter/textfile/soranet_rewards.prom"
  }
  ```

  `metrics_textfile` is optional. Relative paths start at the directory of the config, and unknown
  fields are rejected.

  The daemon skips already-recorded epochs deterministically, so operators can re-run it after
  provisioning new metrics without clearing the spool.

## Observability & Dashboards

- The relay metrics endpoint now exports per-epoch incentive counters keyed by relay fingerprint:
  - `soranet_relay_uptime_seconds_total{mode,relay,epoch}`
  - `soranet_relay_scheduled_seconds_total{mode,relay,epoch}`
  - `soranet_relay_bandwidth_verified_bytes_total{mode,relay,epoch}`
  - `soranet_relay_measurements_total{mode,relay,epoch}`
  - `soranet_relay_confidence_floor_per_mille{mode,relay,epoch}`, the lowest confidence that a
    verifier signed in the epoch. This is not the verified share, which decides about payment.
  - `soranet_relay_incentive_snapshots_unwritten{mode,relay,epoch}` and
    `soranet_relay_incentive_snapshot_failures_total{mode,relay,epoch}`. The relay tries a snapshot
    again every minute until the disk takes it. After `incentives.max_active_epochs` or a restart
    the snapshot is lost.
- The payout daemon writes the reward metrics to the `metrics_textfile` of its config on every poll.
  It replaces the file atomically with mode 0644 and opens no listener. Serve the file with the node
  exporter's textfile collector. All counters are calculated from the ledger, so a restart does not
  reset them, and every approved relay and skip reason starts at zero:
  - `soranet_reward_events_total{relay,result}` with `rewarded` or `skipped`
  - `soranet_reward_payout_nanos_total{relay,result="rewarded"}`
  - `soranet_reward_skips_total{relay,reason}` with the reasons [above](#epoch-scoring--reward-calculation)
  - `soranet_reward_disputes_total{action}` and `soranet_reward_adjustment_nanos_total{relay,kind}`
    with `credit` or `recovery`
  - `soranet_reward_base_payout_nanos`, `soranet_reward_halted` and
    `soranet_reward_textfile_timestamp_seconds`
  - `soranet_reward_refused_inputs{reason}` with `unconfigured_relay`, `unusable_bond` or
    `rejected_report`: the closed epochs that the last poll could not pay. It is a gauge, because the
    same file is refused on every poll until the operator corrects the cause. It is absent while
    payouts are halted.
- Snapshots of the running accumulator are persisted in Norito-encoded
  `RelayEpochMetricsV1` files under the configured incentive spool directory
  (default `artifacts/incentives/`). Keep these files separate from the closed
  epoch directory. Only the latter feeds the payout daemon.
- `./check_pending_incentive_snapshots.sh --dir <spool> --details` audits the spool before an
  operator compares telemetry with independent observations. It fails for a closed epoch without an
  uptime snapshot and never reports the running epoch. It lists a closed epoch without a measurement
  as `unmeasured` and does not fail, because no shipping client sends measurements yet.
- CLI tooling under `iroha_cli app sorafs incentives` now covers reward evaluation (`compute`),
  dispute authoring (`open-dispute`), and offline dashboard summaries so operators can reconcile
  payouts against the treasury ledger. Dispute authoring binds the reward instruction and
  submitting account; treasury configuration belongs to payout transfer generation.
- Operators can pin the production Grafana dashboard shipped in
  `dashboards/grafana/soranet_incentives.json` to visualise uptime, bandwidth, measurement proofs,
  skip reasons, and payout health directly from Prometheus.
  The dashboard expects a Prometheus datasource and surfaces `mode` / `relay` template variables for
  multi-tenant environments. Treasury tooling can ingest the same metrics via
  `treasury::RelayPayoutService::earnings_dashboard()` when assembling operator reports.
- The dashboard row “Dispute Lifecycle / Credits & Debits” shows filed, rejected and resolved
  disputes and the XOR volume of credits and recoveries.
- `dashboards/alerts/soranet_incentives_rules.yml` covers exit bond compliance, payout anomalies, a
  missing or stale metrics textfile (`SoranetRewardMetricsStale`), closed epochs that the daemon
  refuses (`SoranetRewardInputsRefused`), a halted ledger (`SoranetRewardPayoutsHalted`) and
  snapshots that a relay cannot store (`SoranetIncentiveSnapshotUnwritten`). Load the rules before
  enabling automatic payouts.

## Governance Approval Checklist

Before Sora Parliament authorises automatic payouts, the operations lead must confirm the following.

- [ ] Finalize the budget parameter with the auditor, verifier roster,
      network, epoch policy, treasury and registered payout routes.
- [ ] Provide a measurement client that measures relays and signs `RelayBandwidthProofV1`. None exists
      outside tests. Evidence: a released client and its proofs in real closed epochs.
- [ ] Repeat the 60-day shadow run using verified closed epochs and reconcile the results.
- [ ] Every approved route's bond is current. Evidence: proof that the funds of each bond are locked,
      obtained outside this pipeline, and a passing `service audit --scope bond` for the approved
      budget.
- [ ] No exit relay is skipped for its bond on staging. Evidence: 24 hours of staging samples in
      which `increase(soranet_reward_skips_total{reason="insufficient_bond"}[24h])` is zero and
      `SoranetRelayBondDeficit` stays inactive, with the daemon's textfile present throughout.
- [ ] The staging ledger reconciles. Evidence: a signed clean `service reconcile` report and a
      calculation that dispute adjustments stay below 5 % of payouts.
- [ ] The Grafana dashboard `dashboards/grafana/soranet_incentives.json` is published. Evidence: the
      shared Observatory URL and the SRE review of its datasource bindings.
- [ ] Prometheus has loaded `dashboards/alerts/soranet_incentives_rules.yml`. Evidence: the record of
      a staging drill in which every rule fires and clears. The repository's `promtool` tests check
      the expressions only.
- [ ] A signed Parliament packet with bond policy, payout cap and rollback plan is archived. Evidence:
      the archive reference and the enacted approval of the exact budget digest. The packet in this
      repository is [illustrative](reports/incentive_parliament_packet.md).
- [ ] The daemon runs on staging without approval errors. Evidence: its summaries with
      `missing_budget_approval=0` and the approved `budget_approval_id` in every row.

Missing `budget_approval_id` is rejected unconditionally, including lab and staging replays and
shadow runs.

`iroha app sorafs incentives service audit --scope all --approved-budget <trusted-hex> --config <daemon.json> --state <state.json>`
checks both bond and budget readiness and fails on any issue:

- The bond scope covers every relay with an approved route in the active budget. Its bond file must
  exist, use the policy asset, meet the exit minimum and equal the approved bond. A relay without a
  config entry and a configured relay without a route are issues, so an empty relay list fails.
- The budget scope requires a complete replay of the ledger and the pinned active budget. It checks
  each payout against its own budget and fails when the payout and credits of an epoch exceed
  `base_reward`. It reports the outstanding recoveries.

## Risk Limits & Alerting

- **Exit bond tolerance:** the exit programme tolerates zero underfunded bonds. Any positive value of
  `increase(soranet_reward_skips_total{reason="insufficient_bond"}[10m])` triggers the
  `SoranetRelayBondDeficit` alert (critical) and automatic payouts must stay disabled until the bond
  ledger is restored.
- **Payout floor:** rewarded relays must accumulate at least 0.1 XOR of payouts across any rolling
  15 minute window where rewards are issued. Falling below this floor raises the
  `SoranetRewardPayoutAnomaly` alert (warning) and blocks the release checklist until treasury
  reconciliation explains the variance.
- **Dispute guardrail:** dispute adjustments must remain under 5 % of payouts per epoch. Track
  `increase(soranet_reward_adjustment_nanos_total[1h]) / increase(soranet_reward_payout_nanos_total[1h])`
  via the dashboard; crossing the guardrail escalates to Treasury before payouts resume.

## Rollout Steps

1. Configure independently approved trust inputs and issue closed reports.
2. Run the [shadow run](reports/incentive_shadow_run.md) against the signed reports.
3. Submit a new [approval packet](reports/incentive_parliament_packet.md)
   before enabling automatic payouts. The packet in this repository is
   illustrative and authorizes nothing.

## Implementation Checklist

- [x] Model bonding, bandwidth proof, epoch metrics, and reward instruction payloads in the SoraNet
  data model.
- [x] Implement relay-side aggregation (`tools/soranet-relay/src/incentives.rs`), runtime reward
  calculator (`crates/soranet_incentives/src/lib.rs`), and orchestrator reward engine
  (`crates/sorafs_orchestrator/src/incentives.rs`) with unit coverage.
- [x] Integrate the accumulator and reward engine into the treasury pipeline via
  `treasury::RelayPayoutService`, providing XOR transfer generation, dispute tracking, earnings dashboards.
- [x] Publish observability assets (metrics, dashboards, alerts) and treasury runbooks (telemetry
  counters landed in `iroha_telemetry`; dashboards now live under
  `dashboards/grafana/soranet_incentives.json`; alert rules ship in
  `dashboards/alerts/soranet_incentives_rules.yml`; runbook updates below).
