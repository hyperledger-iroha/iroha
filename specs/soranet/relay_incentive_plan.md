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

- `RelayBondPolicyV1` and `RelayBondLedgerEntryV1` live in
  `crates/iroha_data_model/src/soranet/incentives.rs` and encode the minimum exit bond, grace window,
  and ledger entries tracked per relay. The helper `RelayBondLedgerEntryV1::meets_exit_minimum`
  ensures exit relays adhere to the bond requirement.
- Minimum bonds, bonded balances, payouts, and dispute adjustments use the
  nominal non-negative `Quantity` type. Only score factors and signed/net
  accounting intermediates use `Numeric`.
- `RelayRewardEngine` (in `crates/sorafs_orchestrator/src/incentives.rs`) consumes these records and
  zeroes payouts when the minimum bond is not maintained.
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

## Closed epoch acceptance

The treasury accepts one canonical Norito `FinalizedRelayEpochV1` per relay and
epoch. The implementation is in
[`finalized.rs`](../../crates/sorafs_orchestrator/src/incentives/finalized.rs).
Reward configuration requires a nonzero `budget_approval_id` and a separate
`epoch_policy` containing the approved `chain_id`, checked genesis-derived
`network_id`, `epoch_secs` (3,600 for the relay), `auditor` public key,
`measurement_verifiers` (1–64 distinct single-key account IDs) and
`measurements_per_verifier` (the exact positive number of signed flows each
account must supply per relay per epoch, with at most 65,536 proofs total). Treasury
obtains these inputs independently of the reports. The auditor, measurement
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
`dispute resolve` and `audit` with scope `budget` or `all`. Never source this
pin from the candidate configuration or payout state. Offline evidence
generation and accounting check equality with this pin. Refresh the pin
and restart the daemon when the approved budget changes.

Measurement clients supply their signed `RelayBandwidthProofV1` records to the
auditor. The auditor reconciles the full set against the measurement schedule,
checks uptime and compliance independently, and supplies a
`RelayEpochEvidenceV1` JSON object with `relay_id` (32 bytes in hex), `epoch`,
`uptime_seconds`, `compliance` and `proofs`. The auditor signs with the key in
the client configuration.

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
checks every signed measurement against its trusted verifier roster, relay,
epoch and timestamp. It requires 1–65,536 strictly ordered, unique measurement
IDs, positive sample counts and confidence in 1–1,000. Missing proofs or extra
proofs from any verifier fail the independently configured schedule. It recomputes bandwidth
with checked arithmetic and derives the confidence floor and uptime ratio.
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
replace the ledger. The daemon reloads it under the lock on each poll, records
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
the signed transaction hash, expiry in Unix milliseconds and half-open
payout range `[first_payout, end_payout)`. The ledger stores no signed
transaction bytes. Zero-only batches and offline exports have no submission.
The CLI submits at most once and records the outcome before printing a
receipt. `NotDispatched` means the window closed during publication and
the CLI skipped submission. `Applied`, `Rejected` and `Expired` require
matching Global state results from the client. An interrupted or ambiguous
attempt remains `Unresolved`, even after the local expiry time passes.

`iroha app sorafs incentives service submission-status --state <file>`
reports these local observations and the corresponding nonzero relay
epochs offline. For an uncertain result, use
`iroha tx status --hash <transaction_hash> --wait` on the same network.
The local report is a snapshot and does not update from that query.
`service reconcile` compares ledger amounts. Neither a missing result
nor any recorded outcome unlocks an epoch for reissue.

## Epoch Scoring & Reward Calculation

- `RelayRewardEngine` normalises the metrics using configurable per-mille weights for uptime and
  bandwidth, applies optional compliance penalties, and emits `RelayRewardInstructionV1`
  (Norito-friendly XOR payout instructions).
- The engine clamps bandwidth ratios against a governance-set target and exposes the budget approval
  hash so Parliament can trace payouts back to signed approvals.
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
  replay. These offline limits are separate from disk retention.【crates/sorafs_orchestrator/src/incentives.rs:192】

## Treasury & XOR Integration

- Payout instructions reuse the XOR asset tracked by the bonding policy; no additional asset wiring
  is required. The orchestrator emits sealed instructions referencing `RelayRewardInstructionV1`
  so the treasury daemon can batch them into XOR transactions.
- `RelayPayoutService` (`crates/sorafs_orchestrator/src/treasury.rs`) bridges the reward engine with
  `soranet_incentives::RelayPayoutLedger`, records per-epoch payouts, materialises XOR
  transfers, manages `RelayRewardDisputeV1` lifecycles (credit/debit/no-change), and exposes
  dashboard-ready aggregates for the treasury daemon.【crates/sorafs_orchestrator/src/treasury.rs:1】【crates/soranet_incentives/src/lib.rs:351】
- Operators can now drive the full payout workflow via `iroha app sorafs incentives service <subcommand>`:
  `init` seeds a JSON state file, `process` records epoch rewards, `record` checks externally prepared
  instructions, `dispute` manages credits/debits, `dashboard` renders live earnings summaries,
  `daemon` polls the closed epoch directory, and `reconcile` compares the recorded
  payouts against XOR ledger exports. The CLI calls straight into `RelayPayoutService`, ensuring
  offline tooling stays aligned with the treasury daemon’s ledger rules.【crates/iroha_cli/src/commands/sorafs.rs:1116】
- The `daemon` subcommand consumes signed reports from `--metrics-dir closed`, looks up relay metadata
  (beneficiary account and bond ledger entry) from a JSON config, emits reward/transfer instructions
  into caller-provided directories, and optionally archives processed snapshots. A minimal config
  looks like:

  ```json
  {
    "relays": [
      {
        "relay_id": "c4c2…ff2e",
        "beneficiary": "<i105-account-id>",
        "bond_path": "/var/lib/incentives/bonds/relay-c4c2ff2e.to"
      }
    ]
  }
  ```

  The daemon skips already-recorded epochs deterministically, so operators can re-run it after
  provisioning new metrics without clearing the spool.【crates/iroha_cli/src/commands/sorafs.rs:1625】

## Observability & Dashboards

- The relay metrics endpoint now exports per-epoch incentive counters keyed by relay fingerprint:
  - `soranet_relay_uptime_seconds_total{mode,relay,epoch}`
  - `soranet_relay_scheduled_seconds_total{mode,relay,epoch}`
  - `soranet_relay_bandwidth_verified_bytes_total{mode,relay,epoch}`
  - `soranet_relay_measurements_total{mode,relay,epoch}`
  - `soranet_relay_confidence_floor_per_mille{mode,relay,epoch}`
  - `soranet_reward_skips_total{relay,reason}` (cumulative skip counters keyed by skip reason such as `insufficient_bond`)
  - `soranet_reward_base_payout_nanos` (gauge capturing the configured XOR base payout per epoch)
- Snapshots of the running accumulator are persisted in Norito-encoded
  `RelayEpochMetricsV1` files under the configured incentive spool directory
  (default `artifacts/incentives/`). Keep these files separate from the closed
  epoch directory. Only the latter feeds the payout daemon.
- Operators can run `./check_pending_incentive_snapshots.sh --details` to audit
  the spool and highlight epochs missing either the uptime or measurement
  snapshots before comparing telemetry with independent observations.
- CLI tooling under `iroha_cli app sorafs incentives` now covers reward evaluation (`compute`),
  dispute authoring (`open-dispute`), and offline dashboard summaries so operators can reconcile
  payouts against the treasury ledger. Dispute authoring binds the reward instruction and
  submitting account; treasury configuration belongs to payout transfer generation.
- Operators can pin the production Grafana dashboard shipped in
  `dashboards/grafana/soranet_incentives.json` to visualise uptime, bandwidth, measurement proofs,
  skip reasons, and payout health directly from Prometheus.
  The dashboard expects a Prometheus datasource and surfaces `mode` / `relay` template variables for
  multi-tenant environments. Treasury tooling can ingest the same metrics via
  `treasury::RelayPayoutService::earnings_dashboard()` when assembling operator reports.【crates/sorafs_orchestrator/src/treasury.rs:226】
- Dispute/credit telemetry is wired end-to-end: payout/dispute flows increment
  `soranet_reward_disputes_total` and `soranet_reward_adjustment_nanos_total`, and the dashboard
  row titled “Dispute Lifecycle / Credits & Debits” surfaces the rate of filed/rejected/resolved
  disputes plus the XOR volume of credit/debit adjustments so Treasury can spot claw-backs or
  dispute surges during rollout.【dashboards/grafana/soranet_incentives.json:1】【crates/sorafs_orchestrator/src/treasury.rs:439】
- Prometheus alerting rules live in `dashboards/alerts/soranet_incentives_rules.yml`, covering exit
  bond compliance and payout anomaly detection. Apply them alongside the existing SoraNet/SoraFS
  alert suites before enabling automatic payouts.

## Governance Approval Checklist

Before Sora Parliament authorises automatic payouts, the operations lead must confirm the following.

- [ ] Finalize the budget parameter with the auditor, verifier roster,
      network, epoch policy, treasury and registered payout routes.
- [ ] Repeat the 60-day shadow run using verified closed epochs and reconcile the results.
- [x] `RelayBondPolicyV1` and `RelayBondLedgerEntryV1` state is current for every exit relay (run
      `iroha app sorafs incentives service audit --scope bond`).
- [x] `increase(soranet_reward_skips_total{reason="insufficient_bond"}[24h]) == 0` on staging and the
      `SoranetRelayBondDeficit` alert stays green for at least 24 h.
- [x] Treasury reconciliation via `iroha app sorafs incentives service reconcile --state <state.json> --ledger-export <ledger.to>` reports
      zero missing transfers and dispute adjustments remain below the 5 % budget guardrail.
- [x] The Grafana dashboard `dashboards/grafana/soranet_incentives.json` is published to the shared
      Observatory instance with datasource bindings reviewed by SRE.
- [x] Prometheus loads `dashboards/alerts/soranet_incentives_rules.yml` and a test page shows both
      alerts in the `Inactive`/`Pending` state during staging drills.
- [x] A signed Parliament packet (bond policy, payout cap, rollback plan) is archived in Nexus
      governance alongside the Norito manifests referenced by the budget approval hash.
- [x] Daemon runs report `missing_budget_approval=0` for processed payouts and each summary row
      includes the hex `budget_approval_id`, keeping Treasury/Parliament audit trails aligned with
      the budget hash embedded in reward instructions. The CLI now rejects configs without the
      Parliament hash and fails daemon runs that encounter missing approvals, while the summaries
      print the hash for every payout row.【crates/iroha_cli/src/commands/sorafs.rs:3314】【crates/iroha_cli/src/commands/sorafs.rs:4470】

Missing `budget_approval_id` is rejected unconditionally, including lab/staging replays and
shadow-runs. Replay fixtures must carry the signed Parliament hash used by the expected budget
approval, keeping the `missing_budget_approval` / `mismatched_budget_approval` counters at zero.

Use `iroha app sorafs incentives service audit --scope all --approved-budget <trusted-hex> --config <daemon.json> --state <state.json>`
to gate both bond and budget readiness. The budget scope fails when a payout is missing or carrying
a mismatched `budget_approval_id` and echoes the configured Parliament hash in the JSON summary so
operators can lift the digest straight into governance packets.【crates/iroha_cli/src/commands/sorafs.rs:3122】【crates/iroha_cli/src/commands/sorafs.rs:12758】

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
2. Run the [shadow simulation](reports/incentive_shadow_run.md) against the signed reports.
3. Submit a new [approval packet](reports/incentive_parliament_packet.md)
   before enabling automatic payouts. The retained packet predates this trust
   policy and cannot authorize these reports.

## Implementation Checklist

- [x] Model bonding, bandwidth proof, epoch metrics, and reward instruction payloads in the SoraNet
  data model.
- [x] Implement relay-side aggregation (`tools/soranet-relay/src/incentives.rs`), runtime reward
  calculator (`crates/soranet_incentives/src/lib.rs`), and orchestrator reward engine
  (`crates/sorafs_orchestrator/src/incentives.rs`) with unit coverage.
- [x] Integrate the accumulator and reward engine into the treasury pipeline via
  `treasury::RelayPayoutService`, providing XOR transfer generation, dispute tracking, and earnings dashboards.【crates/sorafs_orchestrator/src/treasury.rs:36】
- [x] Publish observability assets (metrics, dashboards, alerts) and treasury runbooks (telemetry
  counters landed in `iroha_telemetry`; dashboards now live under
  `dashboards/grafana/soranet_incentives.json`; alert rules ship in
  `dashboards/alerts/soranet_incentives_rules.yml`; runbook updates below).
