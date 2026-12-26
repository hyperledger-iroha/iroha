# SoraFS Storage Capacity Marketplace (SF-2c)

The SF-2c roadmap item introduces a governed marketplace where storage
providers declare committed capacity, receive replication orders, and earn fees
proportional to delivered availability. This document tracks the implemented
first-release schemas, Torii/node surfaces, CLI helpers, metering evidence, and
rollout checks required before hosted production settlement.

## Objectives

- Express provider capacity commitments (total bytes, per-lane limits, expiry)
  in a verifiable form consumable by governance, SoraNet transport, and Torii.
- Allocate pins across providers according to declared capacity, stake, and
  policy constraints while maintaining deterministic behaviour.
- Meter storage delivery (replication success, uptime, integrity proofs) and
  export telemetry for fee distribution.
- Provide revocation and dispute processes so dishonest providers can be
  penalised or removed.

## Domain Concepts

| Concept | Description | Implemented / Tracked Surface |
|---------|-------------|-------------------------------|
| `CapacityDeclarationV1` | Norito payload describing provider ID, chunker profile support, committed GiB, lane-specific limits, pricing hints, staking commitment, and expiry. | Schema, validator, fixtures, and CLI helpers in `sorafs_manifest::capacity` / `sorafs_manifest_builder capacity declaration`. |
| `ReplicationOrder` | Governance-issued instruction assigning a manifest CID to one or more providers, including redundancy level and SLA metrics. | `ReplicationOrderV1` schema, fixture generator, Torii scheduling endpoint, and node reservation hooks. |
| `CapacityLedger` | Chain-authoritative state tracking active capacity declarations, replication orders, performance metrics, fee accrual, and disputes. | Native world-state records and ISIs, the committed `/v1/sorafs/capacity/state` projection, fee/credit ledger export, and reconciliation tooling. Node-local capacity data is a rebuildable operational projection, not an authority. |
| `MarketplacePolicy` | Governance policy defining minimum stake, audit requirements, and penalty curves. | Policy defaults, telemetry penalty hooks, dispute/slash runbook, and governance archive evidence. |

### Implemented Schemas (Status)

## Work Breakdown

### 1. Schema & Registry Layer

| Task | Owner(s) | Notes |
|------|----------|-------|
| Define `CapacityDeclarationV1`, `ReplicationOrderV1`, `CapacityTelemetryV1`. | Storage Team / Governance | Use Norito; include semantic versioning and capability references. |
| Implement parser + validator modules in `sorafs_manifest`. | Storage Team | Enforce monotonic IDs, capacity bounds, stake requirements. |
| Extend chunker registry metadata with `min_capacity_gib` per profile. | Tooling WG | Helps clients enforce per-profile minimum hardware requirements. |
| Maintain `MarketplacePolicy` admission guardrails and penalty schedule. | Governance Council | Keep policy defaults, dispute thresholds, and governance evidence in sync with live rollout decisions. |

#### Schema Definitions (Implemented)

- `CapacityDeclarationV1` captures signed capacity commitments per provider, including canonical chunker handles, capability references, optional lane caps, pricing hints, validity windows, and metadata. The declaration JSON spec encodes `stake.stake_amount` as an exact canonical decimal XOR string, never as a JSON number or micro-XOR integer. Validation ensures non-zero stake, canonical handles, deduplicated aliases, per-lane caps within the declared total, and monotonic GiB accounting.【crates/sorafs_manifest/src/capacity.rs:28】
- `ReplicationOrderV1` binds manifests to governance-issued assignments with redundancy targets, SLA thresholds, and per-assignment guarantees; validators enforce canonical chunker handles, bounded sorted provider assignments, bounded canonical lane/metadata fields, positive SLA targets within the order window, and deadline constraints before Torii or the registry ingest the order.【crates/sorafs_manifest/src/capacity.rs:301】
- The ledger keeps the deadline inclusive for completion. Governance can submit
  `ExpireReplicationOrder` only at an epoch strictly later than the deadline;
  exact expiration replay is idempotent, while early, conflicting, completed,
  missing-permission, and corrupt stored-order transitions fail without mutation.
  `CompleteReplicationOrder` is provider-scoped and uses the exact six-field
  hard cut. Commit atomically revalidates the named assignment's current owner,
  four-part signer-policy identity, assignment revision, and finalized
  height/hash anchor. Exact retained replay is idempotent, partial completions
  keep the order pending, and only the completion that reaches
  `target_replicas` makes the whole order terminal. Relayers are never accepted
  as provider-signing authorities.
- `CapacityTelemetryV1` expresses epoch snapshots (declared vs utilised GiB, replication counters, uptime/PoR percentages) that feed fee distribution. Bounds checks keep utilisation within declarations and percentages within 0 – 100 %.【crates/sorafs_manifest/src/capacity.rs:476】
- Shared helpers (`CapacityMetadataEntry`, `PricingScheduleV1`, lane/assignment/SLA validators) provide deterministic key validation and error reporting that CI and downstream tooling can reuse.【crates/sorafs_manifest/src/capacity.rs:230】
- Torii's capacity registry projection reads the committed world-state snapshot at `/v1/sorafs/capacity/state`, combining provider declarations, fee and credit ledgers, and disputes behind deterministic Norito JSON; there is no separate `PinProviderRegistry` authority. The projection uses the configured heavy-query admission budget and a panic-contained blocking worker. The optional `limit` is applied to every world-state collection before payload decoding and JSON projection, while the response reports each collection's total and returned counts plus a `truncated` flag. This keeps both runtime-worker occupancy and projection memory bounded by the requested page instead of the full registry.【crates/iroha_torii/src/sorafs/registry.rs:17】【crates/iroha_torii/src/routing.rs:33849】
- Validation coverage exercises canonical handle enforcement, duplicate detection, per-lane bounds, replication assignment guards, and telemetry range checks so regressions surface immediately in CI.【crates/sorafs_manifest/src/capacity.rs:792】
- Operator tooling: `sorafs_manifest_builder capacity {declaration, telemetry, replication-order}` converts human-readable specs into canonical Norito payloads, base64 blobs, and JSON summaries so operators can stage `/v1/sorafs/capacity/declare`, `/v1/sorafs/capacity/telemetry`, and replication order fixtures with local validation.【crates/sorafs_car/src/bin/sorafs_manifest_builder/capacity.rs:1】 Reference fixtures live in `fixtures/sorafs_manifest/replication_order/` (`order_v1.json`, `order_v1.to`). Follow the [replication order fixture instructions](../../fixtures/sorafs_manifest/replication_order/README.md) to supply the required chunking profile.

### 2. Smart Contract / Control Plane

| Task | Owner(s) | Notes |
|------|----------|-------|
| Native capacity and replication-order ledger records plus authority-checked `RegisterCapacityDeclaration`, `IssueReplicationOrder`, `ReviseReplicationOrderAssignments`, `SetProviderIngestCompletionAuthority`, `RevokeProviderIngestCompletionAuthority`, `CompleteReplicationOrder`, and `ExpireReplicationOrder` ISIs. | Core Infra / Smart Contract Team | Implemented with bounded canonical payload decoding, governed provider-owner/signer-policy authority, compare-and-set assignment revision, finalized-anchor binding, ordered provider completion evidence, redundancy-target terminality, deterministic atomic state transitions, replay checks, and Norito encoding. |
| Expose transaction-submission routes and a committed-state REST projection under `/v1/sorafs/capacity`; do not maintain an independent registry authority. | Core Infra | Implemented for declaration, telemetry, dispute, order lifecycle, and state reads. Finalized-cursor/proof publication remains tracked by the V1 closure ledger. |
| Accrue the deterministic capacity fee ledger from committed telemetry. | Economics WG / Core Infra | Implemented with fee and provider-credit projections for billing reconciliation. |
| Register and resolve capacity disputes through governed native ISIs. | Governance Council | Implemented with permission checks, canonical evidence digests, idempotent replay, and chain-authoritative status. |

### 3. Torii & SoraFS Node Integration

| Task | Owner(s) | Notes |
|------|----------|-------|
| Torii: ingest `CapacityDeclarationV1` and expose via discovery API. | Networking TL | Align with existing provider advert flows. |
| `sorafs-node`: persist replication assignments, schedule downloads, enforce per-provider quotas. | Storage Team | Build on top of multi-source fetch orchestrator. |
| CLI updates: `sorafs_manifest_builder capacity {declaration, telemetry, replication-order}`, `sorafs_fetch --capacity-plan`. | Tooling WG | Provide JSON reports for operators. |
| Telemetry: publish `capacity_commitment_bytes`, `capacity_utilisation_percent`, `replication_order_backlog`. | Observability | Feed dashboards + alerts. |

- Torii app API now accepts capacity registry submissions via dedicated endpoints:
  - `POST /v1/sorafs/capacity/declare` accepts the caller-signed transaction containing
    exactly one `RegisterCapacityDeclaration` with canonical declaration bytes. It
    returns HTTP 202, `status: submitted`, and the exact transaction hash. Consensus
    derives the registration timestamp and summary; queue admission is not finality.
  - `POST /v1/sorafs/capacity/telemetry` records per-epoch utilisation snapshots through
    `RecordCapacityTelemetry`, enforcing sanity bounds before dispatch.【crates/iroha_torii/src/routing.rs:4744】【crates/iroha_torii/src/lib.rs:3248】
- Capacity mutation quotas are charged to the verified transaction authority,
  not to caller-selected provider fields. The authority must already exist in
  the current world state, and Torii keeps a hard-bounded, inactive-pruned
  quota-subject table so arbitrary signing keys cannot become an unbounded
  memory-allocation primitive.
- Telemetry payloads now include PDP/PoTR counters so governance can correlate proof failures with
  billing and enforcement. Submitters must provide `pdp_challenges`/`pdp_failures` and
  `potr_windows`/`potr_breaches`; Torii validates that failures never exceed the total window and
  surfaces descriptive errors when probes are missing. These counters feed the new
  `SorafsPenaltyPolicy.max_pdp_failures` and `.max_potr_breaches` knobs so any proof failure can
  trigger an immediate strike/slash without waiting for utilisation/uptime caps.
- Proof-failure telemetry drives only the configured penalty and alert path; it
  never creates or signs a capacity dispute. A governed recorder must submit
  the canonical `RegisterCapacityDispute` transaction with its reviewed
  `CapacityDisputeV1` evidence digest. Registration stores the pending dispute
  and appends its chain-authoritative reputation-journal `Opened` event
  atomically. `ResolveSorafsCapacityDispute` later updates the same record and
  appends the exact predecessor-bound revision-two `Resolved` event atomically.
  Relayers and telemetry submitters do not become trusted dispute recorders.
- `POST /v1/sorafs/capacity/schedule` allows operators to submit governance-issued `ReplicationOrderV1`
  payloads; the embedded `sorafs-node` manager validates the order, tracks outstanding assignments,
  and returns a scheduling summary with remaining capacity so orchestration tooling can act on the
  result. `POST /v1/sorafs/capacity/complete` releases reservations once ingestion finishes, feeding
  release telemetry back into local capacity snapshots. The node seeds a `TelemetryAccumulator`
  alongside the scheduler so operators (or background workers) can derive canonical
  `CapacityTelemetryV1` payloads capturing GiB·hour, uptime, and PoR success metrics before posting
  through Torii.【crates/iroha_torii/src/routing.rs:4806】【crates/sorafs_node/src/lib.rs:110】【crates/sorafs_node/src/telemetry.rs:1】
- Local metering accepts dedicated uptime and replication-failure observations. No manual PoR
  success/failure observation route is mounted; PoR counters derive only from authenticated proof
  and trusted-threshold verdict lifecycle
  transitions, preventing callers from forging provider success rates.【crates/iroha_torii/src/routing.rs:5023】【crates/iroha_torii/src/lib.rs:5301】
- The trustless gateway profile enumerates the HTTP request/response matrix, proof formats, and
  telemetry expectations that gateways must satisfy before joining the SF-5 conformance suite. See
  `specs/sorafs_gateway_profile.md` for the normative specification.
- `GET /v1/sorafs/capacity/state` now includes a `local_usage` projection that reports the node’s
  committed/allocated GiB, per-chunker reserves, lane utilisation, outstanding orders, and live
  metering counters (GiB·hour, uptime/PoR samples, replication counts) sourced from the embedded
  meter. A `telemetry_preview` payload mirrors the canonical `CapacityTelemetryV1` submission so
  operators can compare dashboard values against the Norito snapshot before broadcasting new
  adverts.【crates/iroha_torii/src/sorafs/api.rs:144】
- Credit ledgers are exported alongside fee ledgers in the same response. Each entry reports
  available credit, bonded collateral, strike counters, penalty totals, and low-balance timestamps so
  treasury automation and dashboards can gate payouts before settlement windows close.【crates/iroha_torii/src/sorafs/registry.rs:123】【crates/iroha_torii/src/sorafs/api.rs:5096】
- Capacity disputes are first-class in the capacity registry: `/v1/sorafs/capacity/state`
  now emits a `disputes` array (with base64 payloads, evidence digests, and status metadata) while
  `/v1/sorafs/capacity/dispute` accepts governance-signed submissions. Use the CLI helper to craft
  requests and note the response’s `dispute_id_hex` for revocation and audit tracking.【crates/iroha_torii/src/sorafs/api.rs:520】【crates/iroha_torii/src/routing.rs:4889】【specs/sorafs/dispute_revocation_runbook.md:45】
- `sorafs_manifest_builder capacity dispute` accepts a declarative spec when filing governance disputes.
  Required fields: `provider_id_hex`, `complainant_id_hex`, `kind` (`replication_shortfall`, `uptime_breach`,
  `proof_failure`, `fee_dispute`, or `other`), `submitted_epoch`, `description`, and an `evidence` object with
  `digest_hex` (BLAKE3-256). Optional fields include `replication_order_id_hex`, `requested_remedy`, `evidence.media_type`,
  `evidence.uri`, and `evidence.size_bytes`. The CLI emits canonical Norito bytes, base64 payloads, and a JSON
  summary for signed transaction preparation and evidence archiving. See
  `specs/sorafs/dispute_revocation_runbook.md` for the end-to-end governance playbook.【crates/sorafs_car/src/bin/sorafs_manifest_builder/capacity.rs:35】
- `sorafs_manifest_builder capacity declaration` emits a submission summary containing
  only `declaration_b64`. The canonical declaration owns its metadata, capacity and
  validity; consensus assigns the registration epoch. Independent record windows,
  epoch overrides and signing-key/request-body options are rejected. Prepare the
  instruction with `iroha app sorafs toolkit instruction capacity-declaration --summary`
  and use the ordinary signed transaction submission path.

### 4. Metering & Fee Distribution

| Task | Owner(s) | Notes |
|------|----------|-------|
| Define proof types (PoR success, uptime intervals, ticket acknowledgements). | Storage Team / Observability | Reuse existing PoR tree metadata. |
| Build metering pipeline that aggregates per-provider metrics per epoch. | Observability / Economics WG | Output JSON snapshots consumed by billing. |
| Implement reward calculation (baseline share + performance multiplier). | Economics WG | Document formulas; ensure deterministic rounding. |
| Governance workflow for payout approval and penalty enforcement. | Governance Council | Provide CLI + docs for treasury review. |

- `sorafs_node` now ships with a lightweight `CapacityMeter` that tracks scheduled/completed
  orders, declared GiB, and outstanding slices so telemetry windows can be populated directly
  from the embedded worker without re-deriving utilisation off-chain.【crates/sorafs_node/src/metering.rs:1】【crates/sorafs_node/src/lib.rs:27】
- `/v1/sorafs/capacity/state` now emits a deterministic `fee_projection` payload alongside the live
  `metering` snapshot, and Prometheus exports feed the ready-to-import Grafana board at
  `specs/grafana_sorafs_metering.json` so billing teams can monitor GiB·hour accrual,
  projected nano-SORA fees, and SLA compliance in real time.【crates/iroha_torii/src/sorafs/api.rs:268】【crates/iroha_torii/src/routing.rs:5143】【specs/grafana_sorafs_metering.json:1】
- When metering smoothing is enabled, the snapshot includes `smoothed_gib_hours` and
  `smoothed_por_success_bps` so operators can compare EMA-trended values against the raw
  counters that governance uses for payouts.【crates/sorafs_node/src/metering.rs:401】【crates/iroha_torii/src/sorafs/api.rs:816】

### 5. Dispute & Revocation Handling

| Task | Owner(s) | Notes |
|------|----------|-------|
| Define `CapacityDisputeV1` payload (complainant, evidence, target provider). | Governance Council | Norito schema + validator. |
| CLI support to file disputes and respond (with evidence attachments). | Tooling WG | Ensure deterministic hashing of evidence bundle. |
| Add automated checks for repeated SLA breaches (auto-escalate to dispute). | Observability | Alert thresholds and governance hooks. |
| Document revocation playbook (grace period, evacuation of pinned data). | Docs / Storage Team | Link to policy doc and operator runbook. |

## Testing & CI Requirements

- Unit tests for all new schema validators (`sorafs_manifest`).
- Integration tests that simulate: declaration → replication order → metering → payout.
- CI workflow to regenerate sample capacity declarations/telemetry and ensure signatures remain in sync (extend `ci/check_sorafs_fixtures.sh`).
- Load tests for the registry API (simulate 10k providers, 100k orders).

## Telemetry & Dashboards

- Dashboard panels:
  - Capacity declared vs utilised per provider.
  - Replication order backlog and average assignment delay.
  - SLA compliance (uptime %, PoR success rate).
  - Fee accrual and penalties per epoch.
- Alerts:
  - Provider below minimum committed capacity.
  - Replication order stuck > SLA.
  - Metering pipeline failures.

## Documentation Deliverables

- Operator guide for declaring capacity, renewing commitments, and monitoring utilisation.
- Governance guide for approving declarations, issuing orders, handling disputes.
- API reference for the capacity endpoints and replication order format.
- Marketplace FAQ for developers.
- Provider onboarding & exit runbook covering artefact storage, role-based approvals,
  and Torii verification commands (`specs/sorafs/capacity_onboarding_runbook.md`).

## GA Readiness Checklist

Roadmap item **SF-2c** gates production rollout on concrete evidence across accounting,
dispute handling, and onboarding. Use the artefacts below to keep the acceptance criteria
in-sync with the implementation.

### Nightly accounting & XOR reconciliation

1. Export the XOR transfers that treasury executed during the previous window and the
   matching `/v1/sorafs/capacity/state` snapshot. Reconcile them with the new helper:
   ```bash
   python3 scripts/telemetry/capacity_reconcile.py \
     --snapshot artifacts/sorafs/capacity/state_$(date +%F).json \
     --ledger /var/lib/iroha/exports/sorafs-capacity-ledger-$(date +%F).ndjson \
     --label nightly-capacity \
     --json-out artifacts/sorafs/capacity/reconcile_$(date +%F).json \
     --prom-out "${SORAFS_CAPACITY_RECONCILE_TEXTFILE:-artifacts/sorafs/capacity/reconcile.prom}"
   ```
   The script exits non-zero when settlements/penalties are missing or overpaid and emits a
   Prometheus textfile mirroring the JSON summary so governance can replay evidence.
2. Triangulate the reconciliation output with `dashboards/grafana/sorafs_capacity_penalties.json`
   and Alertmanager rule `SoraFSCapacityReconciliationMismatch`
   (`dashboards/alerts/sorafs_capacity_rules.yml`). The rule fires whenever reconciliation
   metrics report missing/overpaid settlements or unexpected provider transfers.
   Capacity telemetry can also carry gateway/orchestrator egress counters for the same
   settlement window; `SoraFSEgressCounterDrift` alerts when either source stays more than
   10% away from billing `egress_bytes` for 10 minutes.
3. Archive the nightly reconciliation digest alongside the governance packets in
   `fixtures/documentation/sorafs_capacity_marketplace_validation/` so treasury approvals can
   reference deterministic evidence. The validation checklist in
   `specs/sorafs/reports/capacity_marketplace_validation.md` links to the latest
   sign-off bundle—extend that table when new exports are reviewed.

### Dispute & slashing evidence

1. Generate dispute payloads with the CLI harness
   (`sorafs_manifest_builder capacity dispute` and
   `cargo test -p sorafs_car --features cli,dev-tools,da_harness --test sorafs_car_integration capacity_cli`) so every `CapacityDisputeV1` bundle has
   canonical JSON/Norito artefacts.
2. Exercise the deterministic ledger hooks with the focused selectors
   `register_capacity_dispute_exact_replay_is_idempotent`,
   `capacity_dispute_requires_governed_recorder_authority`, and
   `capacity_dispute_resolution_is_atomic_terminal_and_replay_safe`. Run
   `proof_failure_telemetry_replay_is_deterministic` and
   `record_capacity_telemetry_does_not_mutate_capacity_disputes` separately to
   prove that telemetry penalties replay without opening disputes. These tests
   live in `crates/iroha_core/src/smartcontracts/isi/sorafs.rs` and
   `crates/iroha_core/src/smartcontracts/isi/sorafs_reputation.rs`.
3. Follow the escalation workflow in `specs/sorafs/dispute_revocation_runbook.md`—
   the runbook covers evidence capture, council ballots, and revocation/failover procedures.
   Link the resulting meeting minutes or strike approvals back into
   `specs/sorafs/reports/capacity_marketplace_validation.md` so reviewers can trace
   individual disputes from CLI payload → ledger mutation → governance approval.

### Provider onboarding & exit smoke tests

1. Stage declarations with `sorafs_manifest_builder capacity declaration --spec=<file>` and
   replay the CLI regression (`cargo test -p sorafs_car --features cli,dev-tools,da_harness --test sorafs_car_integration capacity_cli::capacity_declaration`)
   before handing submissions to Torii. The helper emits Norito `.to`, JSON, and Base64
   outputs. The JSON submission summary contains only `declaration_b64`; all
   provider fields and validity remain in the canonical declaration.
2. Verify Torii behaviour by calling `POST /v1/sorafs/capacity/declare` and
   `GET /v1/sorafs/capacity/state`—records should match the governance defaults captured in
   `specs/sorafs/provider_admission_policy.md` and the runbook at
   `specs/sorafs/runbooks/multi_source_rollout.md`.
3. Exercise the exit path once per release candidate:
   - Drain pending assignments by replaying `iroha app sorafs replication list --status pending`
     (filters live in `crates/iroha/src/client.rs:294`) and queuing reassignment ballots for
     any manifest digests that still reference the retiring provider.
   - Use `sorafs_manifest_builder capacity telemetry` to publish the final telemetry snapshot
     and confirm Torii marks the provider inactive.
   - Capture the operator checklist (access revocation, manifest cache cleanup, treasury
     sign-off) in `specs/sorafs/runbooks/sorafs_node_ops.md` and update the validation
     evidence bundle with the exit ticket ID.
4. Archive the signed artefact bundle described in
   `specs/sorafs/capacity_onboarding_runbook.md` so governance, treasury, and SRE
   reviewers can trace the onboarding/exit through a single runbook entry.

Completing the steps above provides the auditors referenced in roadmap item SF-2c with the
same artefacts the acceptance checklist expects—nightly XOR reconciliations, deterministic
dispute handling, and repeatable onboarding/exit smoke tests.

## Rollout Sequencing

1. Keep SF-2b admission artefacts current for every provider before accepting
   capacity declarations.
2. Archive signed declaration, replication-order, telemetry, dispute, and
   reconciliation evidence for each hosted rollout window.
3. Verify `/v1/sorafs/capacity/state`, Grafana panels, alert rules, and XOR
   reconciliation outputs before treasury approval.
4. Enable governance-controlled fee distribution only after staging evidence
   proves metering, disputes, and settlement replay deterministically.

Progress should be tracked in `roadmap.md`, `status.md`, and
`specs/sorafs/reports/capacity_marketplace_validation.md` as rollout
evidence changes.
