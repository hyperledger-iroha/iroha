<!--
  SPDX-License-Identifier: Apache-2.0
-->

# Soracles — Validator-Backed Oracle Layer

This document captures the canonical schemas and operator-facing MVP rules for
the validator-operated oracle layer. It completes roadmap items OR-1 through
OR-3, OR-6, OR-8, and OR-12 by pinning Norito/JSON layouts, committee/leader
derivation, connector hashing/cadence/PII redaction, typed management
permissions, query surfaces, and replay/idempotency guards. Runtime leader
scheduling and automated off-chain pacemaking remain future work.

- **Code reference:** `crates/iroha_data_model/src/oracle/mod.rs`
- **Fixtures:** `fixtures/oracle/*.json`

## Data Model

### Feed configuration (`FeedConfig`)
- `feed_id: FeedId` — exact canonical name (NFC spelling is validated by `Name`; alternate spellings are rejected).
- `feed_config_version: u32` — monotonic per feed.
- `providers: Vec<OracleId>` — validator-bound oracle keys eligible for draws.
- `connector_id/version: string/u32` — off-chain connector pinned to the feed.
- `cadence_slots: NonZeroU64` — feed active when `slot % cadence == 0`.
- `aggregation: AggregationRule` — `MedianMad(u16)` or `Percentile(u16)`; Norito
  JSON encodes these as `{ "aggregation_rule": "<Variant>", "value": <u16> }`.
- `outlier_policy: OutlierPolicy` — `Mad(u16)` or `Absolute { max_delta }`; JSON
  layout uses `{ "outlier_policy": "<Variant>", "value": ... }`.
- `min_signers/committee_size: u16` — safety bounds (must exceed byzantine `f`).
- `risk_class: RiskClass` — `Low | Medium | High` (drives governance/quorum).
  JSON uses `{ "risk_class": "<Variant>", "value": null }` for unit variants.
- Caps: `max_observers`, `max_value_len`, `max_error_rate_bps`,
  `dispute_window_slots`, `replay_window_slots`.

### Observations and reports
- `ObservationBody` — `{feed_id, feed_config_version, slot, provider_id,
  connector_id/version, request_hash: Hash, outcome, timestamp_ms?}`.
  - `ObservationOutcome` — `Value(ObservationValue)` or
    `Error(ObservationErrorCode)`.
  - `ObservationValue` — fixed-point `{mantissa, scale}`.
  - `ObservationErrorCode` — `ResourceUnavailable | AuthFailed | Timeout |
    Missing | Other(u16)`.
    - Fault classes: honest (`ResourceUnavailable | Timeout | Other`),
      misconfigured (`AuthFailed`), missing (`Missing`, no payload/parse error).
  - Hash and signature helpers: `ObservationBody::hash()` and `Observation::hash()`.
- `Observation` — `{body, signature, provider_key}`. The signature covers
  `body` alone. `provider_key` is the provider's key, carried after the
  signature and read only through `Observation::provider_key()`, which requires
  a single-key provider and `AccountId::new(provider_key) == body.provider_id`
  (`specs/account_id_commitment.md` section 6.2). Verifiers report a key that
  does not bind before checking the signature, and never slash for it.
  `Observation::try_sign(body, private_key)` signs and carries the key;
  `Observation::new` assembles a signature made elsewhere.
- `ReportBody` — `{feed_id, feed_config_version, slot, request_hash, entries[],
  submitter}` where `entries` are sorted by `oracle_id`.
  - `ReportEntry` — `{oracle_id, observation_hash, value, outlier}`.
  - Hash/signature helpers: `ReportBody::hash()` and `Report::hash()`.
- `FeedEventOutcome` — `Success { value, entries } | Error { code } | Missing`,
  emitted as `FeedEvent`
  `{feed_id, feed_config_version, slot, request_hash, outcome}`.

### Connector requests (OR-6)
- Canonical schema: `{feed_id, feed_config_version, slot, connector_id/version,
  method, endpoint, query: BTreeMap, headers: BTreeMap<String,
  RedactedHeaderValue>, body_hash}`.
- Headers may be `Plain` or `Hashed`; prefer `Hashed` for API keys so secrets
  remain off-chain. `validate_redaction` rejects sensitive header names
  (`authorization`, `cookie`, `x-api-*`, etc.) unless hashed. `body_hash`
  hashes the request payload instead of storing it.
- `ConnectorRequest::hash()` yields the canonical `request_hash` advertised by
  observations/reports/events (XOR/USD sample:
  `hash:26A12D920ACC7312746C7534926D971D58FF443C1345B9C14DAF5C3C5E3E6A69#D88C`).
- `ConnectorResponse` mirrors the payload hash + optional error code when
  operators need to archive connector responses without leaking content.
- PII filtering: use `KeyedHash { pepper_id, digest }` for social identifiers or
  other PII, deriving `digest = Hash::new(pepper || payload)`; `KeyedHash::verify`
  checks keyed hashes for audit while keeping cleartext off-chain.

### Fixtures
Example fixtures live under `fixtures/oracle/`:
- `feed_config_price_xor_usd.json`
- `connector_request_price_xor_usd.json`
- `observation_price_xor_usd.json`
- `report_price_xor_usd.json`
- `feed_event_price_xor_usd.json`
- `feed_config_social_follow.json`
- `connector_request_social_follow.json`
- `observation_social_follow.json`
- `report_social_follow.json`
- `feed_event_social_follow.json`
- **Twitter binding registry:** The twitter follow feed now persists keyed-hash attestations via
  `RecordTwitterBinding` and supports manual cleanup with `RevokeTwitterBinding`. Attestations
  are stored under `HMAC(pepper, twitter_user_id||epoch)` → `{uaid, status, tweet_id,
  challenge_hash, expires_ms}` with no cleartext PII; lookups use the keyed hash through
  `FindTwitterBindingByHash`, and revocations emit typed events for subscribers.

#### Viral incentive flows (SOC-2)

Once Twitter follow attestations land in the registry, the viral incentive contract exposes a
small set of ISIs over the keyed-hash binding:

- `ClaimTwitterFollowReward { binding_hash }` pays a configured reward from the viral incentive
  pool to the UAID’s bound account (once per binding, capped per UAID/day and per-binding), updates
  `viral_daily_counters` / `viral_binding_claims`, and debits the daily budget guarded by
  `governance.viral_incentives`. If an escrow created earlier exists for the same binding, the
  reward path releases the escrow to the UAID account and records a one-time sender bonus.
- `SendToTwitter { binding_hash, amount }` either delivers the amount immediately to the bound UAID
  account (when a fresh `Following` attestation is present) or escrows the funds under
  `viral_escrows` until a matching binding appears, at which point `ClaimTwitterFollowReward`
  releases the escrow as part of the reward flow.
- `CancelTwitterEscrow { binding_hash }` lets the sender reclaim an outstanding escrow when no
  binding arrives, subject to the global `halt` switch and deny-lists in configuration.

Governance configures the incentive pool, escrow account, reward/bonus amounts, per-UAID/day caps,
per-binding caps, daily budget, and deny-lists via the `ViralIncentives` section of
`iroha_config::parameters::Governance`. Promotion controls now include `promo_starts_at_ms` /
`promo_ends_at_ms` (window gating enforced for both sends and claims) and a campaign-wide
`campaign_cap` that tracks every reward and sender bonus across the full promo. Attempts outside the
window or after exhausting the campaign cap are rejected deterministically before any state changes.
`ViralRewardApplied` events now carry the active promo flag, halt flag, campaign spend snapshot, and
configured cap, driving the new `iroha_social_campaign_*`/`iroha_social_promo_active`/`iroha_social_halted`
metrics and the accompanying dashboard (`dashboards/grafana/social_follow_campaign.json`).
A `halt` flag freezes all viral flows without touching the underlying Twitter binding registry.

For tooling:
- The CLI offers `iroha social claim-twitter-follow-reward|send-to-twitter|cancel-twitter-escrow`
  subcommands that accept a Norito JSON `KeyedHash` payload (binding hash) and, for sends, a
  `Quantity` amount, then build and submit the corresponding instructions.
- The JS SDK mirrors these helpers via
  `buildClaimTwitterFollowRewardInstruction`, `buildSendToTwitterInstruction`, and
  `buildCancelTwitterEscrowInstruction`, which accept the same keyed-hash shape and quantities and
  return Norito-ready instruction objects for inclusion in transactions.

These fixtures use the canonical hash literal form (`hash:...#...`), uppercase
signatures, and i105 provider IDs derived from deterministic ed25519 keys (e.g.,
`soraQﾌbﾏUｴﾙNﾆcNｶ3a4ヱ7ｺuｳMpRﾃBﾑﾈｼｻGxｵﾄEG9pXi7ﾂﾓｱｸUUﾙJﾛKyFﾛヰjWKNﾋ8N74X8`); each observation
carries its provider's key as `provider_key`.

For social/PII-bearing feeds, `ObservationValue::from_hash`, `from_keyed_hash`,
and `from_uaid` derive deterministic fixed-point values from hashed identifiers
so the social follow kit can stay PII-safe while remaining deterministic across
validators. These helpers keep the scale at zero and clear the top bit of the
mantissa to avoid negative encodings when turning hashes into on-ledger values.

Reference kits for SDK/CLI examples live in `crates/iroha_data_model/src/oracle/mod.rs::kits`.
They load the same fixtures to provide ready-made `OracleKit` bundles for the
XOR/USD price feed and the twitter follow binding feed, keeping code samples and
tests aligned with the canonical JSON payloads.
- Additional reference kits:
  - `twitter_follow_binding` feed: `feed_config_twitter_follow.json`,
    `connector_request_twitter_follow.json`,
    `observation_twitter_follow.json`, `report_twitter_follow.json`,
    `feed_event_twitter_follow.json` capture the keyed-hash UAID mapping for the
    Twitter follow oracle (pepper `pepper-social-v1`, request hash
    `hash:25BD3C09F859A100396B5FD39066A3AEC5FB2EE6458D8FEDD0E403A35B5B3745#8EF1`).
  - The existing `price_xor_usd` fixtures were refreshed to align with the
    current connector hash (`hash:59CFEA4268FB255E2FDB550B37CB83DF836D62744F835F121E5731AB62679BDB#844C`)
    and observation/report/event digests to keep parity across SDKs.

### Aggregation helper

`aggregate_observations` constructs a `ReportBody` plus `FeedEventOutcome`
while enforcing caps and outlier policy:

```rust
let output = aggregate_observations(
    &feed_config,
    slot,
    request_hash,
    submitter_oracle_id,
    &observations,
)?;
assert!(matches!(output.outcome, FeedEventOutcome::Success(_)));
```

Validations include:
- Feed/config/connector pins and cadence (`validate_observation_meta`).
- Slot + request-hash consistency, provider membership, and duplicate detection.
- Caps: `max_observers`, `max_value_len`, duplicate oracle entries (via
  `validate_report_caps`).
- Outlier marking via `OutlierPolicy::Mad` or `OutlierPolicy::Absolute`; median
  or percentile aggregation via `AggregationRule`.
- Quorum-first safety: success requires at least `min_signers` value
  observations after filtering, and error outcomes require at least
  `min_signers` matching error observations. Manual aggregation with no retained
  observations is rejected as insufficient quorum instead of fabricating a
  `Missing` event.
- Error-rate guard: error observations must remain within
  `max_error_rate_bps`, unless the feed intentionally configures a higher
  threshold.

Errors surface as `OracleAggregationError` to wire into on-chain admission
paths, with explicit rejection codes for insufficient quorum, already processed
windows, stale replay windows, and error-rate violations.

Host consumers: `iroha_core::oracle::OracleAggregator` and
`ObservationAdmission` wrap the same helpers for on-node validation, replay
guards, and report/outcome generation.

## On-Chain Operations

After genesis the Initial executor admits `RegisterOracleFeed` and
`SubmitOracleObservation`. Core requires the registration permission and
verifies that each observation is signed by its listed provider and submitted
under that provider's authority. Only observations matching the active
validation-fee policy can serve as its reference prices. Other oracle
instructions, including manual aggregation, remain closed under the Initial
executor.

Oracle management is permissioned with typed tokens under
`iroha_executor_data_model::permission::oracle`:

- `CanRegisterOracleFeed`
- `CanProposeOracleChange`
- `CanVoteOracleChangeStage { stage }`
- `CanRollbackOracleChange`
- `CanResolveOracleDispute`
- `CanManageTwitterBindings`

Feed registration validates duplicate providers, non-zero quorum and committee
sizes, `min_signers <= committee_size <= providers.len()`, observer caps,
`max_error_rate_bps <= 10000`, monotonic versions, and replay windows no larger
than retained history. Observation submission and aggregation remain gated by
configured provider membership.

Replay/idempotency is indexed by retained feed history. Submits and manual
aggregates are rejected when the exact `(feed_id, version, slot, request_hash)`
window has already been processed, or when the slot falls outside the feed's
`replay_window_slots` relative to the latest retained event.

Disputes are public but must include evidence and must anchor to a retained feed
event with the exact feed/version/slot/request hash. Successful-event disputes
also require the target provider to appear in the retained report entries, and
all disputes must be fresh under `dispute_window_slots`. Resolution requires
`CanResolveOracleDispute`.

The CLI exposes operator transaction builders under `iroha soracles tx`:
`register`, `submit`, `aggregate`, `open-dispute`, `resolve-dispute`,
`propose-change`, `vote-change-stage`, `rollback-change`,
`record-twitter-binding`, and `revoke-twitter-binding`. Complex payloads are
read as Norito JSON files.

Query APIs cover:

- Singular: `FindOracleFeedById`, `FindOracleDisputeById`,
  `FindOracleChangeById`, `FindOracleProviderStatsByKey`.
- Iterable: `FindOracleFeeds`, `FindOracleHistoryByFeedId`,
  `FindOracleProviderStatsByFeedId`, `FindOracleDisputes`,
  `FindOracleDisputesByFeedId`, `FindOracleChanges`,
  `FindTwitterBindingsByUaid`.

The CLI mirrors these as `iroha soracles query
feeds|feed|history|provider-stats|disputes|dispute|changes|change|twitter-bindings`.

Provider stats expose deterministic reputation helpers for governance and
off-chain schedulers. `OracleProviderStats::total_outcomes()` counts inliers,
outliers, connector errors, and no-shows; `reputation_score_bps()` returns the
integer inlier share in basis points (`0..=10000`), treating providers with no
observed outcomes as neutral `10000`. `adjusted_reputation_score_bps(delta)`
applies a signed governance delta and clamps the result to `0..=10000`.
Rewards and slashes remain separate accounting counters and are not counted
again in the score. Aggregation itself remains equal-weight median/percentile
for the current ABI; reputation-weighted scheduling or aggregation requires a
future governance policy.

## Committee and Leader Selection (OR-2)

Committee draws are deterministic and scoped to `(feed_id, feed_config_version,
epoch, validator_set_root, providers[])`. The helper
`derive_committee(feed_id, version, epoch, root, providers, committee_size)`
returns a `CommitteeDraw { seed, members[] }` where members are the
lowest-score providers after hashing `(seed || provider_id)` with Blake2b-256.
Duplicate providers are dropped before scoring.

Leaders are deterministic per slot:

```rust
let draw = derive_committee(...);
let leader = draw.leader_for_slot(slot);
```

The leader index is derived from `Hash(seed || slot)` so every validator can
compute the same submitter for a given slot without coordination.

## Gossip Keys and Replay Windows (OR-3)

Gossip keys scope replay protection to `(feed_id, feed_config_version, slot)`.
Replay keys extend this with the canonical `request_hash` so idempotent
replays (same upstream request) can be detected and cached cleanly.

The `ReplayProtection` helper applies a sliding window in slots:

```rust
let mut guard = ReplayProtection::new(replay_window_slots);
match guard.record(replay_key, current_slot) {
    ReplayStatus::Fresh => { /* process */ }
    ReplayStatus::Duplicate => { /* drop, already seen in window */ }
    ReplayStatus::Expired => { /* drop, outside replay window */ }
}
```

This enforces the `(feed_id, version, slot, request_hash)` idempotency window
outlined in the roadmap and keeps gossip buffers bounded.

Helpers on `Observation` and `Report` expose typed keys directly:

```rust
let observation: Observation = /* ... */;
let key: GossipKey = observation.gossip_key();
let replay: ReplayKey = observation.replay_key();
```

These keys are also used to build the ABI fingerprint.

## ABI Hash and Caps (OR-1)

The canonical oracle ABI manifest is pinned through
`OracleAbiManifest::v1()` with a stable hash exposed via `oracle_abi_hash()`
observations or reports. For the current schema the ABI hash is
`25d675ad1e61609f0b5951743ecac11ae06ba3df9e4aaecdf10db61c2dd9507b`.

`validate_report_caps(&FeedConfig, &ReportBody)` checks:
- Entry count ≤ `max_observers`
- No duplicate `oracle_id` entries

Additional caps (value length, error-rate thresholds) are carried in
`FeedConfig` for host-side enforcement.

## Connector Cadence and Backoff (OR-6)

- Cadence guard: `FeedConfig::ensure_active_slot(slot)` enforces
  `slot % cadence == 0`; `validate_observation_meta` additionally rejects feed
  id/version or connector pin mismatches.
- Committee-only fetching: `plan_committee_fetches` returns an empty plan for
  non-members and a deterministic schedule for committee members using
  `FetchDiscipline { max_attempts, base_backoff_slots, jitter_max_slots }`.
  Attempts are sorted/deduped and jitter derives from
  `(provider_id, request_hash, attempt_idx)`.
- Secrets stay hashed: connector requests/responses and the request hash only
  expose hashes, keeping API keys and payloads off-chain while still allowing
  replay detection and auditability.

## Evidence Bundles and SoraFS (OR-7/OR-13)

- On-chain events keep raw payloads off-ledger: `FeedEventRecord` stores the
  canonical aggregate event, its consensus `recorded_at_ms`, and only hashes
  of external evidence, leaving connector responses/observations in SoraFS or
  operator storage. The consensus timestamp is the freshness anchor for
  protocol consumers such as native FX settlement.
- The CLI bundler `iroha soracles bundle --events <feed_events.json> --output <dir> [--observations <dir>] [--reports <dir>] [--responses <dir>] [--disputes <dir>] [--telemetry <path>]`
  copies provided evidence into `artifacts/<HASH>.*`, deduplicates by
  Blake2b-256 hash, and emits `bundle.json` listing feed events, bundled paths,
  and any missing evidence hashes per slot (aligned with
  `fixtures/oracle/feed_event_price_xor_usd.json` and other feed/event exports).
- Evidence retention + GC: `bundle.json` records `generated_at_unix` for each
  bundle, and the `iroha soracles evidence-gc` helper prunes bundles older than
  the configured window (default 180 days, or 365 days for bundles containing
  disputes via `--dispute-retention-days`), optionally removing unreferenced
  artefacts. See `specs/soracles_evidence_retention.md` for retention
  defaults and GC usage.
- Evidence hashes remain Iroha `Hash` literals (Blake2b-256 with LSB set). To
  keep SoraFS parity, upload the hashed artefacts alongside `bundle.json` so
  `evidence_hashes` can be verified against the pinned payloads.
- Telemetry exports coverage counters for dashboards:
  `iroha_oracle_feed_events_total`, `iroha_oracle_feed_events_with_evidence_total`,
  and `iroha_oracle_evidence_hashes_total` track how many feed slots carried
  evidence and how many hashes were attached.

## Change Governance (OR-8)

- Change classes (`Low|Medium|High`) drive quorum using `oracle.governance`
  thresholds (`cop_min_votes`, `policy_jury_min_votes`) with class-aware
  helpers baked into the data model.
- Pipeline is deterministic and stage-gated:
  `Intake → RulesCommittee → CopReview → TechnicalAudit → PolicyJury → Enactment`
  with SLAs `intake_sla_blocks`, `rules_sla_blocks`, `cop_sla_blocks`,
  `technical_sla_blocks`, `policy_jury_sla_blocks`, and `enact_sla_blocks`.
- Proposals land via `ProposeOracleChange` (carries `FeedConfig`, change class,
  and evidence hashes), progress with `VoteOracleChangeStage` (approve/reject +
  optional evidence), and can be explicitly reverted with `RollbackOracleChange`.
- Events: `ChangeProposed` advertises the new change + payload hash; every vote
  or auto-rollback emits `ChangeStageUpdated` with approvals/rejections and the
  current status so dashboards can track quorum and deadline failures.
- Votes only apply to the active stage; future and past stage jumps are
  rejected, and every vote requires a permission scoped to that stage.
- Enactment is an explicit final stage. Once it reaches quorum, the proposed
  `FeedConfig` is validated with the same registration rules and written
  on-chain. Missed SLAs or explicit rollbacks mark the change as `Failed` while
  preserving evidence hashes for audit.
