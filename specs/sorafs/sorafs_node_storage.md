## SoraFS Node Storage Implementation Notes

This note refines how an Iroha (Torii) node can opt-in to the SoraFS data
availability layer and dedicate a slice of local disk for storing and serving
chunks. It complements the `sorafs_node_client_protocol.md` discovery spec and
the SF-1b fixture work by outlining the storage-side architecture, resource
controls, and configuration plumbing implemented across the node and gateway
code paths. Practical operator drills live in
`sorafs/runbooks/sorafs_node_ops.md`.

### Goals

- Allow any validator or auxiliary Iroha process to expose spare disk as a
  SoraFS provider without affecting the core ledger responsibilities.
- Keep the storage module deterministic and Norito-driven: manifests,
  chunk plans, Proof-of-Retrievability (PoR) roots, and provider adverts are the
  source of truth.
- Enforce operator-defined quotas so a node cannot exhaust its own resources by
  accepting too many pin or fetch requests.
- Surface health/telemetry (PoR sampling, chunk fetch latency, disk pressure)
  back to governance and clients.

### High-level Architecture

```
┌──────────────────────────────────────────────────────────────────────┐
│                         Iroha/Torii Node                             │
│                                                                      │
│  ┌──────────────┐      ┌────────────────────┐                        │
│  │  Torii APIs  │◀────▶│   SoraFS Gateway   │◀───────────────┐       │
│  └──────────────┘      │ (Norito endpoints) │                │       │
│                        └────────┬───────────┘                │       │
│                                 │                            │       │
│                        ┌────────▼────────┐                   │       │
│                        │  Pin Registry   │◀───── manifests   │       │
│                        │ (State / DB)    │                   │       │
│                        └────────┬────────┘                   │       │
│                                 │                            │       │
│                        ┌────────▼────────┐                   │       │
│                        │  Chunk Storage  │◀──── chunk plans  │       │
│                        │  (ChunkStore)   │                   │       │
│                        └────────┬────────┘                   │       │
│                                 │                            │       │
│                        ┌────────▼────────┐                   │       │
│                        │  Disk Quota/IO  │─Pin/serve chunks─▶│ Fetch │
│                        │  Scheduler      │                   │ Clients│
│                        └─────────────────┘                   │       │
│                                                                      │
└──────────────────────────────────────────────────────────────────────┘
```

Key modules:

- **Gateway**: exposes Norito HTTP endpoints for pin proposals, chunk fetch
  requests, PoR sampling, and telemetry. It validates Norito payloads and
  marshals requests into the chunk store. Reuses the existing Torii HTTP stack
  to avoid a new daemon.
- **Pin Registry**: the manifest pin state tracked in `iroha_data_model::sorafs`
  and `iroha_core`. When a manifest is accepted the registry records the
  manifest digest, chunk plan digest, PoR root, and provider capability flags.
- **Chunk Storage**: disk-backed `ChunkStore` implementation that ingests
  signed manifests, materialises chunk plans using `ChunkProfile::DEFAULT`, and
  persists chunks under a deterministic layout. Each chunk is associated with a
  content fingerprint and PoR metadata. The first-release backend verifies the
  complete chunk from a no-follow file descriptor before serving bytes or using
  them in a PoR proof, so same-length bit flips and symlink replacement fail
  closed instead of being served under an immutable CID.
- **Quota/Scheduler**: enforces operator-configured limits (maximum disk bytes,
  maximum outstanding pins, maximum parallel fetches, chunk TTL) and coordinates
  IO so the node's ledger duties are not starved. The scheduler is also
  responsible for serving PoR proofs and sampling requests with bounded CPU.

### Configuration

Add a new section to `iroha_config`:

```toml
[sorafs.storage]
enabled = false
data_dir = "/var/lib/iroha/sorafs"
max_capacity_bytes = "100 GiB"
max_parallel_fetches = 32
max_pins = 10_000
por_sample_interval_secs = 600
pdp_sample_window = 64
pdp_tree_memory_limit_bytes = "2 GiB"
reputation_trust_policy_path = "/etc/iroha/sorafs-reputation-trust-policy.to"
hedging_feed_trust_policy_path = "/etc/iroha/sorafs-hedging-feed-trust-policy.to"
moderation_screening_enabled = false
moderation_screening_authority_bundle_path = "/etc/iroha/sorafs-screening-authority.to"
moderation_screening_authority_bundle_digest_hex = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"
alias = "tenant.alpha"            # optional human friendly tag

[sorafs.storage.runtime]
event_history_limit = 4_096
state_entry_limit = 65_536
checkpoint_max_bytes = "64 MiB"
proof_outcome_forwarder_interval_ms = 1_000
proof_outcome_max_attempts = 8

[sorafs.storage.reputation_runtime]
enabled = false
state_dir = "/var/lib/iroha/sorafs/reputation"
window_start_height = 1
window_end_height = 100_000
finalized_query_handle = "ledger.finalized.primary"
journal_checkpoint_provider_handle = "sealed.reputation.journal.primary"
journal_checkpoint_provider_revision = 1
journal_checkpoint_provider_policy_digest_hex = "<sealed-cas-public-policy-digest-lowercase-32-byte-hex>"
journal_transaction_submitter_handle = "queue.reputation.journal"
journal_transaction_submitter_revision = 1
journal_transaction_submitter_policy_digest_hex = "<chain-and-handle-bound-lowercase-32-byte-hex>"
threshold_signer_handle = "software://sorafs/reputation/threshold-primary"
threshold_signer_revision = 1
threshold_signer_policy_digest_hex = "<trust-policy-digest-lowercase-32-byte-hex>"
governance_dag_handle = "governance.dag.publisher"
governance_dag_revision = 1
governance_dag_policy_digest_hex = "<publisher-peer-and-key-policy-digest-lowercase-32-byte-hex>"
governance_publisher_peer_id = "12D3KooWReviewedPublisher"
governance_publisher_public_key_hex = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"
poll_interval_ms = 1_000
page_items = 64
max_pages_per_batch = 4_096

[sorafs.storage.por_replay_archive]
enabled = false
poll_interval_ms = 1_000
max_records_per_tick = 64
# Enabling also requires the following public binding fields:
# handle = "object-lock://sorafs/por-replay-archive/primary"
# archive_id_hex = "8181818181818181818181818181818181818181818181818181818181818181"
# revision = 1
# policy_digest_hex = "8282828282828282828282828282828282828282828282828282828282828282"
# signing_public_key_hex = "<canonical-strong-ed25519-public-key>"

[sorafs.storage.hedging_billing_runtime]
enabled = false

adverts:
  stake_pointer = "stake.pool.v1:0x1234"
  availability = "hot"
  max_latency_ms = 500
  topics = ["sorafs.sf1.primary:global"]
```

- `enabled`: participation toggle. When false the gateway returns a 503 for
  storage endpoints and the node does not advertise in discovery.
- `data_dir`: root directory for chunk data, PoR trees, and fetch telemetry.
  Defaults to `<iroha.data_dir>/sorafs`.
- `max_capacity_bytes`: hard limit for pinned chunk data. A background task
  rejects new pins when the limit is reached.
- `max_parallel_fetches`: concurrency cap enforced by the scheduler to balance
  bandwidth/disk IO against validator workload.
- `max_pins`: maximum number of manifest pins the node accepts before applying
  eviction/back pressure.
- `por_sample_interval_secs`: cadence for automatic PoR sampling jobs. Each job
  samples `N` leaves (configurable per manifest) and emits telemetry events.
  Governance can scale `N` deterministically by setting the capacity metadata
  key `profile.sample_multiplier` (integer `1-4`). The value may be a single
  number/string or an object with per-profile overrides, e.g.
  `{"default":2,"sorafs.sf2@1.0.0":3}`.
  The unauthenticated local `/v1/sorafs/storage/por-sample` probe is retired.
  Manual production probes use authenticated `POST /v1/sorafs/proof/stream`;
  PoR `sample_count` is limited to `1..=500`, and Torii requires an approved
  finalized pin record before sampling and verifying against its committed root.
- `pdp_sample_window`: maximum number of distinct PDP segments admitted in one
  governed challenge. Configuration parsing rejects zero and values above the
  protocol ceiling of 500 before the storage worker starts.
- `pdp_tree_memory_limit_bytes`: checked aggregate budget for the exact node
  slabs retained by canonical PDP indexes. Each ingest reserves its complete
  retained-tree estimate before reading payload bytes; concurrent attempts see
  those reservations, failed attempts release them, and eviction subtracts the
  evicted tree. CAR ingestion separately validates checked peak-allocation
  geometry for tree construction, PoR metadata, chunk metadata, and sink state.
- `reputation_trust_policy_path`: optional path to a canonical, bounded Norito
  `ReputationSnapshotTrustPolicyV1`. When configured, startup rejects missing,
  symlinked, hard-linked, writable-by-other, oversized, noncanonical, or invalid
  policy files. Signed reputation admission is unavailable when the path is
  absent; there is no unsigned publication fallback.
- `reputation_runtime`: opt-in committed finalized-ledger projector and
  external publication reconciler. Enabling it requires storage, an absolute
  trust-policy path and private state directory, a non-zero finalized release
  window, weights totaling exactly 10,000 basis points, bounded query/checkpoint
  settings, and a production opaque handle, non-zero revision, and exact
  lowercase non-zero 32-byte public-policy digest for every runtime-only
  adapter. The standard launcher resolves the journal submitter, threshold
  signer, and Governance DAG publisher/readback roles through broker slots 32,
  33, and 34. Handles containing null/mock/test/development components are
  rejected, and no file or environment credential field exists. `irohad`
  qualifies every injected adapter against all three public binding components
  before opening checkpoints and around every operation.
  Overall readiness remains false under
  `V1-BLOCK-REPUTATION-RUNTIME-01` until genuine deployment adapters and
  qualification evidence exist.
- `por_replay_archive`: opt-in authenticated immutable retention for compacted
  finalized PoR replay records. It requires storage and the committed
  reputation runtime. Configuration pins only one production handle, immutable
  archive identity, non-zero revision and public-policy digest, a strong
  Ed25519 receipt-verification key, and bounded poll/work limits. The standard
  launcher resolves slot 46 through the deployment registry, rechecks the live
  binding before use, and rejects missing, extra, stale, drifting, substituted,
  or test-marked providers. Each supervised tick first admits and durably
  acknowledges at most `max_records_per_tick` PoR terminal outcomes through the
  reputation outbox, then appends and checkpoints at most that many contiguous
  acknowledged records. Challenge and verdict replay automatically use the
  same qualified archive. Credentials and the Ed25519 private key have no
  config or log representation. This is the interface and launcher wiring, not
  a shipped deployment backend or external software-signer/archive qualification record.
- `hedging_billing_runtime`: opt-in finalized-ledger billing projector,
  statement-delivery reconciler, and deterministic hedge-intent generator.
  Enabling it requires storage, absolute private state and canonical public
  service-policy paths, the exact lowercase non-zero service-policy digest, an
  absolute `hedging_feed_trust_policy_path`, bounded poll/work settings, and
  a production opaque handle, non-zero revision, and exact lowercase non-zero
  public-policy digest for each of the finalized query, consensus verifier,
  external software statement signer, immutable publisher, acknowledgement authority,
  and sealed epoch-witness store. The fields use the common
  `<provider>_{handle,revision,policy_digest_hex}` naming pattern. The standard
  launcher supplies none of these adapters; an embedding must inject all six
  through `IrohaRuntimeDeps`. Startup authenticates every adapter identity,
  revision, policy, and readiness state before opening private state. Every
  operation is fenced by a fresh pre/post qualification; read or signing
  results are discarded on drift, while a possibly committed publication,
  acknowledgement, or monotonic-CAS write enters immutable reconciliation.
  Configuration accepts no credentials or key material, and the V1 worker
  exposes no automatic hedge-execution adapter. Payload-free
  supervision is exported through the
  `sorafs_hedging_billing_runtime_{live,ready,dependencies_ready}` gauges,
  bounded delivery-state gauges, and
  `sorafs_hedging_billing_runtime_ticks_total{result}`.
- `moderation_screening_enabled`: enables authenticated moderation screening
  admission. This requires storage plus both authority-bundle settings below;
  startup fails instead of accepting unsigned or process-local authority. It
  also requires
  `moderation_quarantine_key_provider_handle`,
  `moderation_quarantine_key_provider_revision`, and
  `moderation_quarantine_key_provider_policy_digest_hex` together with a
  runtime-injected `ModerationQuarantineKeyWrapper`. The public binding may be
  configured without enabling screening when quarantine-object storage alone
  needs the wrapper, but binding and wrapper must still appear together at
  startup. Neither provider credentials nor a software/file key can be
  supplied through `iroha_config`.
- `moderation_screening_authority_bundle_path`: absolute path to the canonical
  Norito `ModerationScreeningAuthorityBundleV1`. The bundle contains the signed
  model manifest, signed policy chain, sorted governance trust anchors, and
  minimum governance quorum. Startup rejects missing, symlinked, hard-linked,
  writable-by-other, replaced, oversized, noncanonical, and invalid inputs.
  In-process authority rotation separately rejects policy rollback and
  same-timestamp equivocation.
- `moderation_screening_authority_bundle_digest_hex`: exact lowercase BLAKE3
  digest of the authority-bundle bytes. It must contain 64 hexadecimal
  characters and cannot be all zeroes. Rotating the bundle therefore requires
  an explicit configuration change and restart.

Quarantine-object plaintext and private notes are carried only inside the
chunked ChaCha20-Poly1305 payload. The optional plaintext `content_type` is
limited to a coarse V1 allowlist (`application/octet-stream`, JSON, PDF, common
image/audio/video formats, and plain text) without parameters, filenames,
identities, or free-form text. The legacy-shaped `notes` request and record
field is reserved and must be absent in V1; requests or checkpoints that
populate it fail closed.

`ToriiRuntimeDeps` and `IrohaRuntimeDeps` expose a deployment-owned key-wrapper
boundary and validate the injected node's screening enablement,
authority digest, and exact non-secret quarantine provider handle, revision,
and public-policy digest. The node requalifies the wrapper around every
wrap/unwrap operation and discards recovered key material on drift. On Linux
and macOS, stock `irohad` resolves the wrapper through the fixed authenticated
runtime-provider broker. The handshake additionally pins the active public
provider key handle, and the bounded canonical operations revalidate it
around each use. Wrap failures retain a fixed payload-free ambiguity class and
are never replayed after uncertain dispatch; unwrap is read-only and maps
transport uncertainty to unavailable. The broker overwrites every
secret-bearing canonical/frame/request/response buffer on drop, applies the
moderation frame ceiling before body allocation, and shares one bounded inbound
operation budget across admitted sessions. The repository still supplies no
genuine deployment-owned backend or operator credential, so a
screening-enabled reference deployment fails startup until the configured
broker service injects one and `V1-BLOCK-AI-QUARANTINE-KMS-01` is qualified
externally.
- `runtime.event_history_limit`: per-stream replay ceiling. Repair, reputation,
  orderbook, and moderation histories retain the newest events while keeping a
  separate monotonic high-water sequence. Gap-aware replay reports when a
  cursor predates retained history instead of silently pretending the stream
  is complete.
- `runtime.state_entry_limit`: hard ceiling for each auxiliary PoR,
  reputation, transparency, privacy, processed-cycle, reserve, deal, capacity,
  and orderbook index. This includes deal ticket replay IDs, outstanding
  replication orders, and retained orderbook trades/channels/receipts. New
  authoritative entries are refused at the ceiling; published source events
  are pruned only after their governance publication succeeds.
  Moderation applies the ceiling independently to model manifests, corpora,
  screening/quarantine records, encrypted-object index entries, evidence-viewer
  sessions/access events, and the global ballot, juror, commit, reveal, and
  challenge counts. Idempotent replay and updates to existing moderation keys
  remain available at capacity. Torii maps a new-key refusal to HTTP `429 Too
  Many Requests`; conflicts remain `409` and malformed snapshots remain `400`.
- `runtime.checkpoint_max_bytes`: maximum canonical Norito checkpoint size.
  Counting and persistence use the same uncompressed canonical V1 frame,
  including its header and padding. Caller layout settings cannot alter the
  admission result or the minimal retained checkpoint prefix.
  Oversize, corrupt, symlinked, or non-regular checkpoints fail startup rather
  than resetting durable replay or penalty state.
- `runtime.proof_outcome_forwarder_interval_ms`: finalized-chain reconciliation
  cadence for durable PDP and PoTR outcome delivery.
- `runtime.proof_outcome_max_attempts`: bounded attempts for one exact signed
  outcome transaction before terminal dead-lettering.

The proof-outcome forwarder reconciles against a height-and-block-hash cursor
from one finalized state view. Before it claims or signs a ready delivery, it
also requires the runtime signer's account to hold the exact
provider-scoped `CanRecordSorafsProofOutcome` permission, directly or through
a role, in finalized state. A missing or differently scoped grant defers the
delivery without consuming a retry. Under the
[reliability rules](pin_registry_plan.md#governed-reliability-rules) the ledger
itself requires this permission for every PDP archive, because the provider
signs the proof but nobody signs the decision around it. Any account may still
relay a PoTR receipt, whose status both parties signed. The standard `irohad` launcher never
derives this signer from validator key material or adapts its node key at this
boundary. For a configured binding, the launcher resolves the
governed signer through its authenticated runtime-provider broker and qualifies
the live public binding before startup. Embeddings may instead inject a
  authenticated external software implementation of `SoraFsProofOutcomeTransactionSigner` through
`IrohaRuntimeDeps`; neither path gives the signer transaction-queue access.
- `adverts`: structure used by the provider advert generator to fill
  `ProviderAdvertV1` fields (stake pointer, QoS hints, topics). If omitted the
  node uses defaults from the governance registry.

Config plumbing:

- `[sorafs.storage]` is defined in `iroha_config` as `SorafsStorage` and is
  loaded from the node config file.
- `iroha_core` and `iroha_torii` thread the storage config into the gateway
  builder and chunk store at startup.
- The retired `SORAFS_*` environment aliases and local pin bearer/rate-limit
  branch are not part of the V1 schema. Tests that need alternate values supply
  an explicit in-memory `iroha_config`; production behavior comes only from the
  reviewed configuration and injected runtime-only security providers.

### CLI Utilities

The `sorafs_node` crate also ships a thin CLI so operators can script
ingestion/export drills against the persistent backend and compare local
outputs with the Torii HTTP surface.【crates/sorafs_node/src/bin/sorafs-node.rs:1】

```bash
cargo run -p sorafs_node --bin sorafs-node ingest \
  --data-dir ./storage/sorafs \
  --max-capacity-bytes=10737418240 \
  --manifest ./fixtures/manifest.to \
  --payload ./fixtures/payload.bin \
  --plan-json-out ./plan.json
```

- `ingest` requires the same nonzero byte ceiling configured for the daemon's
  `sorafs.storage.max_capacity_bytes`, plus a Norito-encoded manifest `.to` file
  and the matching payload bytes. It reconstructs the chunk plan from the
  manifest’s chunking profile, enforces digest parity, persists chunk files,
  and optionally emits a strict `sorafs.chunk_fetch_plan.v1` JSON object so
  downstream tooling can verify both the whole-payload BLAKE3 binding and the
  chunk layout. File payloads are opened once as direct, one-link regular files
  with no-follow semantics, checked against the manifest length and explicit
  capacity before reading, and streamed through planning and ingest without a
  whole-payload allocation. Directory payloads use deterministic per-directory
  ordering and are limited to 4,096 total entries (files plus directories), 64
  path components, and 16 GiB. The total-entry limit is enforced before a
  sorting buffer can grow past that bound.
- `export` accepts a manifest ID and writes the stored manifest/payload to disk
  (with optional plan JSON) so fixtures remain reproducible across environments.

Both commands print a Norito JSON summary to stdout, making it easy to pipe into
scripts. The CLI is covered by an integration test to ensure manifests and
payloads round-trip cleanly alongside the Torii APIs.【crates/sorafs_node/tests/cli.rs:1】

> HTTP parity
>
> The Torii gateway now exposes read-only helpers backed by the same
> `NodeHandle`:
>
> - `GET /v1/sorafs/storage/manifest/{manifest_id}` — returns the stored
>   Norito manifest (base64) alongside digest/metadata. Supplying `?limit=N`
>   bounds the returned `files` metadata array (max 500) while preserving
>   `file_count`/`returned_file_count`/`truncated_files`; omitting `limit`
>   returns the complete file list for remote cache compatibility.【crates/iroha_torii/src/sorafs/api.rs:1207】
> - `GET /v1/sorafs/storage/plan/{manifest_id}` — returns a bounded diagnostic
>   projection of deterministic chunk metadata for downstream inspection; it is
>   not a standalone fetch-plan input. The `files`,
>   `chunk_digests_blake3`, and `chunks` arrays are bounded by `limit` (default
>   50, max 500), with full count/returned count/truncation metadata for
>   inventory probes.【crates/iroha_torii/src/sorafs/api.rs:1259】
>
> These endpoints mirror the CLI output so pipelines can switch from local
> scripts to HTTP probes without changing parsers.【crates/iroha_torii/src/sorafs/api.rs:1207】【crates/iroha_torii/src/sorafs/api.rs:1259】

### Node Lifecycle

1. **Startup**:
   - If storage is enabled the node initialises the chunk store with the
   configured directory and capacity. For every pinned non-empty payload the
   metadata stores a validated `PdpCommitmentV1` and a bounded PoR commitment
   summary (root plus exact global/per-chunk geometry), while the index stores
   domain-separated digests of both commitments. PoR leaves, segments, and
   Merkle node slabs are never persisted; metadata remains proportional to the
   content-chunk inventory rather than the 4 KiB proof-leaf inventory.
   Startup reads every chunk through the bounded no-follow verifier, recomputes
   the payload digest, and rebuilds both PoR and PDP trees from those bytes. It
   rejects any mismatch in manifest/profile geometry, persisted PoR state, PDP
   roots/counts, sample window, or seal timestamp before serving data, and sums
   all rebuilt PDP trees against the configured aggregate memory budget. Startup
   warns if that budget cannot hold the trees of a full store.
   - The index is the commit point of every admission and removal. It consists of
   up to 256 files, `index/<xx>.norito`, one for each first byte of a manifest
   digest. A change replaces the one file of its manifest, so its cost does not
   follow the size of the whole store. Each file is created empty, durably,
   before the first payload that belongs to it moves into place. If a stored or
   retired payload exists without its index file, startup stops, because an
   empty file would forget stored replicas. Put back the last version of that
   file, or move the data directory away and ingest the assignments again. Never
   put back an older version of one file: startup deletes every payload that the
   index does not name, so it would delete everything stored since. A backup is
   usable only as a copy of the whole data directory from one moment.
   - An evicted payload that cannot be deleted stays in `gc_trash/`. The next
   eviction, the next ingest of the same manifest and the next start try again.
   The manifest is not stored again while its old copy exists.
   - Startup removes staging files that an interrupted write left behind.
   - A missing or unreadable chunk, or one with the wrong length or digest, puts
   its own manifest into quarantine. The other manifests stay available. This
   includes a manifest whose `chunks` directory cannot be opened.
   - A chunk file whose metadata changes during a read is read again, up to three
   times. A backup tool that touches a healthy file therefore does no harm.
   - A passing host condition, such as too many open files, says nothing about
   the stored bytes. Startup stops with that error and can simply be repeated.
   - Restore bounded auxiliary runtime state from
     `runtime-state/auxiliary-snapshot-v5.to`. A canonical
     `runtime-state/initialized-v5` marker closes initialization. Earlier
     snapshot and marker versions are rejected and require an explicit reseed;
     this first-release format has no migration path. The checkpoint retains
     PoR penalty high-water state, replay sequences, reputation snapshots, deal
     balances and ticket replay IDs, capacity
     declarations and outstanding reservations, unpublished
     transparency/privacy inputs, and processed publication cycles. Capacity
     restore recomputes per-profile/lane allocations and rebuilds metering
     gauges; deal restore recomputes locked collateral from retained deals.
     Reads are no-follow and size-bounded; writes use create-new staging, file
     fsync, atomic rename, and parent-directory fsync.
   - Moderation ballot mutations commit the ballot record and its sequenced
     event in one checkpoint transaction. Event-lock failure, sequence
     exhaustion, or a pre-rename checkpoint error restores both in-memory
     snapshots and returns an explicit error. Live broadcast, transparency,
     and Governance DAG publication occur only after that checkpoint commits.
   - Rebuild repair work from the finalized native task and typed-event
     projections at one exact height/block-hash anchor. Storage execution is
     permitted only for the reconciled live lease owner, generation, revision,
     provider binding, and expiry. The retired `repair/repair_state.to`,
     `FileRepairStore`, and local `RepairManager` have no loader or migration
     path. GC and reconciliation first prove one complete bounded task
     projection from a single immutable finalized query view. No local
     checkpoint can create, lease, complete, fail, escalate, or appeal a task.
   - Register the SoraFS gateway routes (Norito JSON POST/GET endpoints for pin,
     fetch, PoR sample, telemetry).
   - Spawn the PoR sampling worker and quota monitor.
2. **Discovery / Adverts**:
   - Generate `ProviderAdvertV1` documents using current capacity/health, sign
     them with the council-approved key, and publish via the configured
     discovery channel.
3. **Pin Workflow**:
   - Gateway receives a signed manifest (including chunk plan, PoR root, council
     signatures). Validate the alias list (`sorafs.sf1@1.0.0` required) and
     ensure the chunk plan matches the manifest metadata.
   - Check quotas. If capacity/pin limits would be exceeded respond with a
     policy error (Norito structured).
   - Check the free space of the volume. Admission refuses a payload that would
     leave less than 256 MiB, so index, journal and garbage collection writes
     still succeed on a nearly full disk.
   - Stream chunk data into the `ChunkStore`, verifying digests as we ingest.
     Update PoR trees and store manifest metadata in the registry.
4. **Fetch Workflow**:
   - Serve chunk range requests from disk. Scheduler enforces
     `max_parallel_fetches` and returns `429` when saturated.
   - Emit structured telemetry (Norito JSON) with latency, bytes served, and
     error counts for downstream monitoring.
5. **PoR Sampling**:
   - Worker selects manifests proportional to weight (e.g., bytes stored) and
     runs deterministic sampling using the chunk store's PoR tree.
   - Persist results for governance audits and include summaries in provider
     adverts / telemetry endpoints.
6. **Eviction / Quota Enforcement**:
   - When capacity is reached the node rejects new pins by default. Optionally,
     operators may configure eviction policies (e.g., TTL-based, LRU) once the
     governance model is agreed; for now the design assumes strict quotas and
     operator-initiated unpin operations.

### Capacity Declaration & Scheduling Integration

- Torii now relays `CapacityDeclarationRecord` updates from `/v1/sorafs/capacity/declare`
  to the embedded `CapacityManager`, so each node builds an in-memory view of its
  committed chunker and lane allocations. The manager exposes read-only snapshots
  for telemetry (`GET /v1/sorafs/capacity/state`) and enforces per-profile or per-lane
  reservations before new orders are accepted.【crates/sorafs_node/src/capacity.rs:1】【crates/sorafs_node/src/lib.rs:60】
- The `/v1/sorafs/capacity/schedule` endpoint accepts governance-issued `ReplicationOrderV1`
  payloads. When the order targets the local provider the manager checks for
  duplicate scheduling, verifies chunker/lane capacity, reserves the slice, and
  returns a `ReplicationPlan` describing remaining capacity so orchestration tools
  can proceed with ingestion. Orders for other providers are acknowledged with an
  `ignored` response to ease multi-operator workflows.【crates/iroha_torii/src/routing.rs:4845】
- Completion hooks (e.g., triggered after ingestion succeeds) hit
  `POST /v1/sorafs/capacity/complete` to release reservations via
  `CapacityManager::complete_order`. The response includes a `ReplicationRelease`
  snapshot (remaining totals, chunker/lane residuals) so orchestration tooling can
  queue the next order without polling. The current storage path ingests manifests through
  `NodeHandle::ingest_manifest` and `sorafs-node ingest`, while orchestration can
  use the `sorafs_cli storage prepare`/`storage pin` sequence; call the
  completion hook after those ingestion steps succeed.【crates/iroha_torii/src/routing.rs:34922】【crates/sorafs_node/src/capacity.rs:87】【crates/sorafs_node/src/lib.rs:2168】【crates/sorafs_orchestrator/src/bin/sorafs_cli.rs:6160】
  This local release hook does not mark the chain replication order complete.
- Chain completion is a V1 hard cut. Every assigned provider must have both a
  registered owner and a chain-authoritative
  `ProviderIngestCompletionAuthorityV1`. Its signer-policy identity is the
  exact `(policy_id, revision, predecessor_digest, policy_digest)` tuple:
  revision one has no predecessor, same-identity rotation advances exactly one
  revision and names the prior leaf digest, and a replacement identity restarts
  at revision one. Each assignment change advances one revision by compare-and-set.
  A certified block may contain several manual revisions before completion
  processing begins. The archive retains the block's final revision and verifies
  all other order fields. Under the reliability selection an automatic order
  permits one replacement per block, preserving completed slots and their
  evidence. A ticket-authorized supplemental order keeps its original spare.
  An approved pin can change its alias through `BindManifestAlias`. The archive
  verifies the changed proof against the same content root and the pin's
  approval and retention bounds. A retired pin retains its final binding.
- The supervised provider-ingest runtime reads one bounded immutable finalized
  snapshot, stores verified content, and builds `CompleteReplicationOrder` with
  the exact expected owner/policy, order assignment revision, and one-based
  committed block height/hash anchor. The native payload builder rereads the
  same committed head and rejects a changed owner, policy, assignment, order,
  or manifest before signing. Ledger execution repeats all of those comparisons
  atomically in the transaction that records completion. The retained
  completion stores the full context for audit; an exact replay remains
  idempotent after a later owner or signer-policy rotation, while an old
  uncommitted completion fails.
- A readiness deadline or a temporarily unavailable finalized-ledger query
  marks the runtime unhealthy and defers work until the next bounded tick.
  Dependency panics, rejected identity/qualification, archive activation
  failures, and every non-transient reconciliation violation stop the
  supervised child so the daemon cannot silently continue with a compromised
  ingest boundary.
- Completion signing has separate public deployment bindings for the governed
  signer resolver and leaf signer. The native software producer resolves both
  from current finalized State and an explicit owner-only credential file;
  the injected external adapter uses the same binding and validation contract. Configuration gives the resolver its
  own handle, non-zero revision, and non-zero public-policy digest, then binds
  the signer by its exact handle, non-zero adapter revision, complete chain
  signer-policy tuple, explicit `ed25519` or `ml-dsa` algorithm, and matching
  canonical public key. Configuration contains only the optional credential
  path; private-key bytes stay in that owner-only runtime file. Startup
  compares both bindings before and after readiness; each resolution and
  signature repeats the applicable handle, qualification, policy, algorithm,
  public-key, and finalized-owner checks. Test-marked, stale, rotated, or
  substituted providers fail closed and returned transaction bytes are not
  accepted after post-operation drift.
- The optional external broker accepts only the configured session chain and expected owner, an
  `Instructions` executable containing exactly one non-zero
  `CompleteReplicationOrder`, and the exact retained signer-policy lineage,
  assignment revision, and finalized anchor. Session admission, broker
  request/result validation, and the durable outbox reject alternate
  executables, extra instructions, proof attachments, even-empty multisig
  sidecars, invalid signatures, and any context substitution. This adapter
  contract remains available for deployments that explicitly supply a broker.
  Native mode supplies source transport, completion custody and a durable local
  checkpoint adapter without that injection.
- With an injected external checkpoint provider, the production completion
  outbox treats that sealed checkpoint store as authoritative. Configuration binds that provider by the
  exact stable `checkpoint_store_handle`, non-zero
  `checkpoint_store_revision`, and non-zero
  `checkpoint_store_policy_digest_hex`; it contains no credential or private
  key. Each canonical sealed record binds its namespace and version, monotonic
  sequence, predecessor CAS revision and checkpoint digest, exact bounded
  checkpoint bytes and their digest, and deterministic content-addressed CAS
  revision.
- Every sealed-head load and CAS is fenced by authoritative pre/post provider
  identity and qualification checks. After either a reported-success or
  ambiguous CAS, the outbox rereads the authority: the exact successor proves
  success, while the exact unchanged predecessor returns the explicit
  `CheckpointCasUnchanged` safe-retry result. Any other head, failed readback,
  or post-CAS provider drift is ambiguous and fails closed rather than guessing
  which checkpoint committed.
- In external checkpoint mode, `provider_ingest_outbox_v1.to` is a no-follow,
  atomically replaced, revalidated cache only. It may be absent, match the sealed head, or be exactly
  one predecessor behind that head; it can never seed, replace, or override
  external state. Native software mode instead supplies the owner-only local
  fsync/CAS store described below; it makes no hardware rollback claim. Enabled
  startup requires the selected authenticated-source, governed-signer-resolver
  and checkpoint implementations and rejects missing, substituted, stale, or
  test-marked providers. The optional injected
  authenticated source-pool coordinator has its own configured production
  handle, non-zero revision, and non-zero public-policy digest; requires at
  least two distinct non-local provider identities and distinct production
  child handles; accepts only complete strictly ordered finalized source lists;
  and rechecks each child identity and readiness before and after fetch.
  `irohad` freezes the exact payload-free pool qualification and provider
  inventory across startup readiness, every supervised tick, and every fetch.
  Endpoint, stream-grant, credential, and payload material remains inside
  runtime-only child adapters and is not copied into pool metadata,
  configuration, or durable state. Current Sumeragi commits capture a bounded
  provider index from the exact committed State view and its durable Kura
  `CommitCertificate`; archive qualification uses the same certified-chain
  reader as native signer authority, including its retained-committee trust
  boundary. The runtime pages that immutable archive rather than scanning the
  live head. Capture authenticates network/genesis, block hash, block time and
  executed result against one frozen durable boundary. Startup reconciles an
  exact replay or one missing committed successor directly. A longer suffix
  requires isolated re-execution from signed genesis with the node’s original
  native startup inputs. Each restored height must match its certified Kura
  key and result. Recovery cannot cross a learned history boundary. Missing
  source material or a failed replay keeps provider ingestion suspended.
  Retention binds the certified block id (header
  and result), independent of the local quorum's signature subset. No retired
  sidecar receipt or pending-V2 replay path authorizes archive capture. Typed
  below-retention-floor failures and generation/key/finality-fenced compaction
  remain mandatory.
  Preparation is read-only and binds the exact fence, checkpoint digest, and
  complete canonical-checkpoint digest. Installation first advances a separate
  per-chain sealed monotonic CAS record, resolves ambiguous writes by exact
  authoritative readback, and only then publishes the checkpoint and unlinks
  its prefix. Manual mode is the default and rejects every checkpoint candidate
  at startup; authority mode recovers only the exact approved checkpoint and
  rejects missing, substituted, stale, or test-marked providers.
  Local archive capacity, projection-size and file I/O refusals suspend provider
  ingest. The executor continues authenticating certified cuts and acknowledging
  decisions. The last durable archive record and certified Kura suffix identify
  missing work across restart. A supervised worker catches up in bounded steps.
  Assignment reads and activation resume only after matching the exact live
  projection at zero lag. Damaged certificates and noncanonical state remain
  hard errors. By default each anchor allows 4,096 assignment rows, with at most
  4,096 for one provider. Each replica counts separately. Capture meters actual
  canonical bytes before copying orders across assignments, and enforces the
  final record byte limit. A row or record bound too small for the certified
  history requires sizing the archive to fit before ingestion can resume.
  In authority mode, when either retention bound is three quarters
  used it starts a retention cycle, which compacts down to half of that bound
  and ends. Each step prunes at most 1,024 records or 64 MiB. A step prunes only
  anchors this process already proved, through its fresh walk at open and its
  captures since, so it checks no commit certificates: it needs each hash in the
  durable journal, and the target's block id, read down from the nearest local
  history checkpoint. The chain's sparse checkpoints reach back a bounded
  distance, so the first step of a cycle can read every frame from there down to
  its target. That walk leaves checkpoints behind it, so later steps read a
  handful of frames. The next open's walk rechecks that id, and the periodic audit
  rereads the frames, the records and the checkpoint meanwhile. The commit path
  waits on none of this: the file and authority work holds no index lock, the
  writer only swaps the published checkpoint into memory, and the commit's retained
  walk continues over the new base. A pruned file's capacity is freed only after
  its unlink, so a reopen never finds more record files than the bound. The floor
  never rises above the exact admission anchor of a non-terminal job or a page
  being admitted, and it always keeps the tip record. All three archive readers
  share a local lease registry. After reading a page, a runtime must acquire an
  exact height-and-hash lease before admitting any row; a retired anchor refuses
  admission and restarts the scan. These leases do not expire. Ordinary ingest
  retains its page lease through each row's durable boundary; completed-Musubi
  capture retains it through inventory admission and the prepared approval CAS.
  The worker locks the registry before reading sealed active-job pins and holds
  that fence through compaction, so a job's transition from page lease to durable
  outbox cannot disappear between snapshots. A failed retention attempt blocks new
  leases until exact approved-floor recovery succeeds: locally present bytes below
  an approved but unpublished floor cannot authorize admission. Recovery preserves
  all obligation pins and ignores only advisory continuation hints recorded while
  admission was blocked. A poisoned registry refuses admission and retention until
  restart reauthenticates the sealed outbox and archive. Recent scan continuations retain
  separate two-hour hints. Their expiry never releases an admission lease.
  Each complete, validated provider page covers the interval after its input
  cursor through its continuation key, or through the end for a final page.
  A strictly later leased page that omits an active order in that interval
  records an assignment withdrawal and releases the old admission anchor.
  Missing pages and errors provide no such evidence. A later reassignment
  must match the same immutable job and starts fresh without old signing or
  source material. Terminal capacity protects prior outcomes and can postpone
  a withdrawal until another scan.
  A fence's generation is the one its checkpoint binds: preparation requires it
  exactly, and installation and recovery accept a later one, because captures
  only append above the fence and the base and prefix are compared directly.
  Before startup archive reconciliation, the daemon opens the qualified sealed
  job outbox once and retains its exclusive writer ownership. Every pending job's
  exact admission cursor must resolve before startup can reconcile or compact;
  a missing, retired or substituted anchor refuses startup. The same outbox and
  retained lock move into the node, with path, policy and authority binding
  rechecked rather than reopened. At capacity, startup may compact bounded
  prefixes under the qualified authority while preserving those pending anchors
  and retry the missing certified capture. If active obligations prevent enough
  space being reclaimed, provider ingest stays suspended with its jobs and caps intact.
  Manual mode cannot compact without a qualified retention authority; its worker
  warns from the high watermark onward. Long-lived active obligations can still
  exhaust capacity; preserve their history and the pending jobs when resolving it.
  Native ingest
  uses authenticated publisher staging, assignment-authorized source transport,
  same-State completion signing and durable local checkpoints. Deployments
  choosing the external pool, external signer or sealed retention authority
  must still supply and qualify those optional implementations. Native mode
  does not qualify a deployment-owned sealed-CAS backend, external stream-grant
  broker, hardware rollback seal, or atomic gateway quota authority. End-to-end
  four-validator publication/restart/repair qualification remains a separate
  required test result, not a consequence of these source contracts.
- Manual completion tooling must supply that complete context through
  `iroha app sorafs toolkit instruction complete-order`; the retired three-field completion
  form and offline Izanami completion recipe are not accepted.
- The embedded `TelemetryAccumulator` can be mutated through
  `NodeHandle::update_telemetry`, letting background workers record PoR/uptime samples
  and eventually derive canonical `CapacityTelemetryV1` payloads without touching the
  scheduler internals.【crates/sorafs_node/src/lib.rs:142】【crates/sorafs_node/src/telemetry.rs:1】

### Integrations & Operational Hardening

The persisted storage boundary is fail-closed in v1:

- the backend holds an operating-system exclusive lock for the configured data
  directory for its full lifetime, so a second node process cannot mutate the
  same index or manifest tree concurrently. The lock is opened without
  following symlinks and the opened file identity is rechecked against the
  path before and after locking, closing replacement races;
- same-manifest ingestion has a single in-flight owner and writes into a unique
  attempt directory before publishing the completed directory atomically;
  rejected or failed attempts can clean only their own staging state;
- startup resolves interrupted transactions deterministically: it restores a
  manifest moved to GC while its index file still names it, purges GC data once
  that file no longer does, and removes stale staging or
  unindexed ingest directories. Unknown transaction names and symlinked
  transaction directories fail startup instead of being traversed;
- atomic index and metadata replacement pins the opened parent identity before
  publication, renames only beneath that stable identity (`/proc/self/fd` on
  Linux and the volume/file-id namespace on macOS), and syncs both the file and
  parent directory. Linux fails startup if the required procfs descriptor
  namespace is unavailable; macOS opens with all-component no-follow
  semantics. A bounded per-target publication lock keeps rename,
  post-commit identity verification, and directory sync indivisible across
  local writers while allowing temporary-file writes to proceed concurrently.
  If rename succeeds but identity verification or directory sync fails, the
  backend records the uncertain commit, refuses all subsequent reads and
  mutations, and requires restart recovery; it never guesses whether the old
  or new state is authoritative;
- metadata updates are copy-on-write in memory and on disk. A failure before
  rename leaves the live descriptor unchanged, while an uncertain post-rename
  result installs the committed descriptor and immediately fail-stops the
  backend;
- each stored manifest carries a shared I/O lease: fetch, PoR, and manifest
  reads hold a read lease, while metadata mutation and eviction require the
  exclusive lease, preventing deletion or rewrite from racing an active read;
- payload reads retain an immutable `Arc` descriptor and update only an atomic
  process-local access sequence. They never serialize, write, or sync the global
  index or manifest metadata. Access recency can reset after restart; it is
  advisory and cannot authorize deletion. Admission and eviction publish index
  changes one after another, in the order of the store's commit lock;
- CID requests use a derived metadata index sorted by site rank and separately by
  digest. Generic hex CID references select the lowest digest. Exact-CID lookup takes logarithmic comparisons and never scans other
  manifests or file layouts. Site preference remains root `index.html`, file count,
  manifest digest, then manifest ID. Startup rebuilds the index from authenticated
  canonical metadata, including quarantined manifests; it is never persisted as
  a second authority. Ingest reserves and prepares the entry before publication,
  and ingest/eviction update it under the same storage writer as the authoritative
  manifest map. Repair changes runtime proof availability without changing CID
  selection. No fallback inventory scan is used;
- chunk files belong to individual manifest directories. Expired manifests can
  retire even if their digests occur in another manifest or repeat within the
  same manifest. GC decrements every occurrence, deletes only the retiring
  directory, and retains finalized repair/deal protections and durable audit
  admission. Identical content does not create a permanent retention exemption;
- pin, fetch, and PoR admission is fail-fast at the configured concurrency and
  byte-rate ceilings. Saturated Torii requests receive `429` with
  `Retry-After`; no request thread sleeps or waits on an unbounded scheduler
  queue;
- `sorafs_cli proof verify` accepts `--payload=PATH` to reconstruct the complete
  file layout from the original source file or directory through the same bounded
  native acquisition used for storage preparation. This input is required for
  multi-file CAR verification: the canonical chunk-fetch envelope contains no
  file paths. Any supplied chunk plan must match the source payload exactly;
  the unchanged verifier checks the manifest, PoR, root CID and complete canonical
  CAR bytes. Missing layout, changed paths, changed source bytes and mismatched
  plans refuse before writing a successful summary;
- startup rejects unsupported index versions, duplicate or noncanonical
  manifest IDs, traversal-bearing chunk/file names, inconsistent index,
  manifest, file-layout, chunk-plan commitment, or PoR geometry. Missing,
  truncated, changed, or unreadable payload chunks quarantine only their own
  manifest after its metadata has passed those checks. Metadata remains
  available to finalized native repair; quarantined payload reads, PoR trees,
  PoR samples, and PDP witnesses are unavailable. Other manifests remain usable;
- finalized native repair restores exact digest-bound chunk bytes under the
  lifecycle lease. Local discovery retains source locators, remote retrieval
  calls a consuming per-chunk sink, and each returned chunk is checked and
  installed before the next one is delivered. Discovery walks manifest keys
  without cloning the complete store. Chunk metadata remains bounded by the
  canonical CAR inventory ceiling; there is no aggregate 1 GiB payload buffer.
  Repair then
  rebuilds both PoR and PDP trees, checks their retained
  commitments, and reconstructs the complete canonical CAR before publishing a
  new available runtime descriptor. A stale unavailable descriptor stays
  unavailable, and failed verification cannot publish repair completion.
  Startup still scrubs payloads and rebuilds proof indexes before readiness;
  startup time therefore scales with retained bytes. The PDP memory reservation
  remains charged while a manifest is quarantined so its repaired index can be
  installed without overcommitting the configured budget;
- ingest rejects empty inventories, duplicate or non-portable logical paths,
  overflowing or out-of-bounds file/chunk ranges, and layouts whose file bytes
  do not align exactly with the canonical chunk plan;
- index, manifest, and metadata reads open regular files without following the
  leaf symlink and enforce structural byte ceilings before allocation (64 MiB
  for each index file and per-manifest metadata, 16 MiB for a manifest envelope);
- the filesystem Governance DAG publisher fully qualifies bounded encoded and
  JSON sources (64 MiB each), digest sidecars, canonical chunk plans, and CAR
  archives before publishing one authoritative
  `governance-publication-state-v1.json` envelope. The publish index and
  assembled-CAR queue are one-to-one sections of that envelope and become
  visible through one atomic rename; the retired separate `publish-index.json`
  and `car-queue.json` authorities are rejected instead of migrated or guessed.
  Sources use
  `publication-sources/<payload_kind>/<source_pair_id>/payload.{to,json}` and
  CAR artifacts use
  `car-segments/<position>_<source_pair_id>.{car,plan.json,json}`; validators
  require a lowercase ASCII kind, derive those paths from the exact two-source
  identity, and reject aliases across case-sensitive or case-folding hosts;
  the CAR-segment manifest shares an exact 128 KiB producer/readback ceiling.
  The complete serialized successor is bounded before any immutable write. A
  failure before the envelope rename can leave at most one bounded batch of
  unreferenced full-identity-addressed objects. Failure handling and startup
  reread the actually visible envelope through the pinned root, delete only
  canonical unreferenced objects and bounded exact-target atomic temporaries,
  remove their empty directories, and reject excess/unknown objects or missing
  committed files. A pristine root first persists an explicit generation-zero
  authority and then an initialization marker, so later authority loss fails
  before orphan cleanup and cannot erase retained history. Startup rebuilds
  each canonical segment and exact-compares every authority-bound source,
  sidecar, plan, manifest, and CAR, detecting in-place substitution even when a
  sidecar was changed to match. JSON sidecars never duplicate `payload.to` as
  base64; full-size reputation snapshots use a bounded metadata projection. A
  retry reuses only
  byte-exact objects and refuses to overwrite divergent files. An exact
  duplicate does not advance the envelope generation. Retained archive lookup
  reopens every source, sidecar, plan,
  manifest, and CAR through the pinned no-follow governance root, enforces the
  160 MiB archive/state ceilings, and reconstructs the canonical CAR from its
  plan before returning metadata or honoring conditional cache validation;
- byte accounting and chunk reference counts are recomputed with checked
  arithmetic during recovery rather than trusting stale persisted totals, and
  in-memory layout indices must fit their exact on-disk `u32` representation
  instead of being truncated.

- **Governance**: extend `sorafs_pin_registry_tracker.md` with storage telemetry
  (PoR success rate, disk utilisation). Admission policies can require minimum
  capacity or minimum PoR success rate before adverts are accepted.
- **Client SDKs**: expose the new storage config (disk limits, alias) so
  management tooling can bootstrap nodes programmatically.
- **Telemetry**: storage scheduler metrics now export through the existing
  Prometheus registry, including byte usage, queue depth, fetch
  throughput, and PoR sample counters.
- **Security**: run the storage module inside a dedicated async task pool with
  back-pressure and consider sandboxing chunk reads via io_uring or tokio's
  bounded pools to prevent malicious clients from exhausting resources.

This implementation keeps the storage module optional and deterministic while
giving operators the knobs they need to participate in the SoraFS data
availability layer. Outstanding rollout evidence is operational hardening:
hosted deployment captures, governance policy tuning, and SDK management
ergonomics.

## Publisher bootstrap and publication evidence

`/v1/sorafs/publish/source` accepts canonical account-authenticated
`PublisherSourceRequestV1::Metadata(header)` once per reservation, followed by
`Chunk(PublisherSourceChunkRequestV1)` requests carrying only the exact provider,
order, assignment revision, manifest digest, canonical header digest and one
chunk ordinal with its bytes. Each request is capped at 4 MiB plus 4 KiB of
framing. Chunk requests cannot create a reservation and never repeat the full
file/chunk inventory. The receiver authenticates the pin submitter and exact provider/order/assignment
revision against one native State view with matching durable embedded-certificate finality.
The current approved pin, canonical replication order and inclusive ingestion
deadline must agree. Both finalized consensus time and local UTC must still be
within the deadline. The canonical header binds the complete native file/chunk
plan to the manifest root and CAR geometry; each upload is at most one canonical
chunk (4 MiB protocol maximum).

Sources persist under `.publisher-sources`, outside the serving index. The
configured `max_capacity_bytes` separately bounds reserved source payload plus
metadata, and `max_pins` bounds session count. Reservations survive restart.
Another reservation, garbage collection and a restart each reclaim the expired
ones. A session whose header no longer verifies is discarded, because its
publisher can send it again. A chunk that no longer verifies is requested
again, and one that is found during the ingest discards the session. A new
finalized assignment revision removes the previous revision's staged chunks.
A new reservation needs free space for twice its size, because the ingest
writes a second copy. Each staged write and each ingest also leaves 256 MiB
free for the index, the journals and garbage collection. Otherwise it is
refused with `DiskSpaceExhausted`, which Torii reports as status 503.
A metadata cache retains at most 32 verified sessions and 16 MiB of canonical
metadata, further limited by the configured session and capacity quotas. Decoded
plans remain bounded by these limits and the per-header decoder limits; the byte
counter is not an RSS measurement. It checks the durable metadata file identity
before reuse; a changed file invalidates the cache. Cache eviction
or restart requires one canonical metadata reload, not a reload for every chunk.
Publisher requests cannot mark local storage complete. The native ingest worker
first checks admitted storage, then consumes a complete staged source under its
independently finalized authorization. It checks the current exact assignment
revision, durable finality, provider admission, pin owner and retention before
consumption, on every read (including buffered reads and EOF), immediately
before serialized storage publication, and before success. The prepublication
callback releases its native State view before storage performs its commit;
an unchanged head never permits reuse of a prior successful authority check
across provider-admission expiry or a durable-finality read refusal.
Refusal leaves the transaction in staging for cleanup and releases its quota
reservations. Failures remain terminal for that reader. Ordinary ingest still verifies every
chunk, full payload digest, PoR and reconstructed CAR before publishing storage;
only the existing durable completion path submits provider completion.

`AssertSorafsPublicationV1` succeeds only for the transaction authority's active
paid pin, exact automatic assignment revision and canonical order digest, with
an independently selected historical block floor and fresh challenge. Its
completion phase additionally requires every assigned provider's accepted native
completion. The publisher verifies the exact signed assertion's successful
execution with `verify_sorafs_publication_v1`. The canonical
`SorafsPublicationProofV1` carries epoch-boundary certificates, the executing
block's commit certificate and Merkle paths for the exact signed assertion and
its joined execution output. `SumeragiCommitVerifierV1` starts from the client's
independently selected checkpoint and authenticates each epoch boundary under
the incumbent quorum before accepting successor authority. The proof contains
no block bodies. A returned height, hash or HTTP success alone is insufficient.

`sorafs_cli deploy` requires `--finality-checkpoint=PATH`, an independently trusted
canonical `SumeragiFinalityCheckpoint` for the independently configured
genesis-derived `network_id` and `chain`. The bounded local file retains the signed
genesis, selected initial roster, certified tip and at most two predecessor
decisions required by the shared verifier. It is an explicitly selected trust
root, never material selected from the response being verified. Input is capped
at `MAX_FINALITY_CHECKPOINT_BYTES` (68 MiB) before bounded canonical decoding.
`kagami advanced kura checkpoint` produces this file (`checkpoint.nrt`) from a copied block
store of the Global ledger. It verifies every height from genesis to the selected one. No `iroha` or
`sorafs_cli` command obtains a checkpoint from the network, so an account without a copy of a
block store depends on an operator it trusts for the file.
The checkpoint must precede each assertion's executing block, with at most 256
epoch-boundary certificates between them. The proof route authenticates the
requesting account and returns only its own assertion's inclusion; it requires
no ledger-wide read permission. Discovery supplies candidate provider Torii origins;
repeatable `--provider-url=HTTPS_ORIGIN` arguments add explicit candidates.
Publication has a monotonic deadline, ten minutes by default and up to one day with
`--client-deadline-secs=N`, and a 32 MiB proof-response bound. The deadline includes the upload
of the complete payload to each staged provider in turn. `--stage-providers=N` uploads to `N`
providers only, and the other assigned providers copy the content from them.
Assignment and completion proof files are retained in the deploy output directory.
Both assertions bind the same independently selected checkpoint; publication
evidence does not replace it. Verified publication evidence retains explicit
ownership and exposes only the certified height and completion phase. The
four-validator harness derives its initial trust from its independently
constructed and validated signed genesis and roster, then verifies each compact
publication proof under that checkpoint.
Success requires both native finalized completion
and digest/length verification of every packaged gateway asset. The default
policy is one replica and a retention deadline two ingest windows (48 hours) after UTC
packaging time. For `--payload`, `--replicas=N` asks for more providers and
`--retention-secs=N` for a later deadline.

### Native software provider ingest

`sorafs.storage.provider_ingest_runtime.native_completion_credential` selects
the stock producer with an absolute owner-only canonical private-key file. Its
public key must match the explicit completion binding and the current native
provider owner/completion policy. The key is separate from validator custody and
the proof-outcome, repair, reserve and orderbook roles. Startup validates custody
and public qualification before opening the ingest outbox; signing rechecks the
same immutable State view, durable finalized ancestry, admission, permission,
assignment revision and exact completion payload. Expiration checks use both
finalized consensus time and local UTC; completion epochs remain consensus-bound.

Complete publisher staging is the initial source. While a payload is still being staged,
the outbox persists the next poll and the number of actual source failures. Optional
`native_source_origins` maps canonical provider-id hex to explicit HTTPS origins;
only numeric loopback HTTP origins are permitted for local networks. Redirects,
environment proxies and encoded HTTP response bodies are disabled.
`POST /v1/sorafs/provider/source` accepts at most 4 KiB of canonical
`SorafsAssignedSourceRequestV1`. It authenticates the assigned target's owner and
completion permission, both native admissions, exact pending assignment and
unexpired approved pin against current durable finality and the request's floor.
Normally both peers must belong to the same assignment. For a governed
one-copy supplemental order, the native worker can also pull from a completed
original replica or a completed spare for another loss on this pin. Both ends
recheck the active recovery index, failed or escalated ticket, completed
receipts and spare independence. They also check the per-pin loss index for
each original source, so an expired replacement cannot make a failed copy
eligible again. See [replacement planning](pin_registry_plan.md#planning-a-replacement)
for the authenticated read and separate issuance step.
An origin alone grants no access. If no eligible peer is configured, ingestion
continues to wait for local staging. A recovery worker validates the complete
bounded list before applying the per-fetch limit. If the list spans multiple
pages, the durable claim generation rotates through them across deferrals and
restarts. Each visit to a page rotates the first metadata peer. This also
applies to a single page and to ordinary assignments. The canonical identities
in the authorization stay sorted. An invalid or busy response leaves the other peers
eligible, and the next chunk starts with the last successful peer.

Transfers run beside the scan. A scan only claims an assignment and starts its
transfer, so a slow source holds up no other assignment. When a transfer ends,
the worker scans again at once and completes the order from a fresh finalized
row. `max_source_jobs_per_tick` (default 16) bounds how many transfers run at
one time. Each holds one blocking worker and at most one verified response of
4 MiB. It also holds one pin place (`max_parallel_fetches`, default 32) until it
ends, so keep that limit above `max_source_jobs_per_tick` to leave room for other
pins. If all transfers are in use, the next scan starts with the first order that
found none free. Shutdown stops waiting transfers and joins the running writers.

A transfer has two time limits:

- The budget for the whole transfer is `source_operation_timeout_ms` plus one second for each
  MiB of payload. It includes time waiting for a blocking worker.
- One request takes at most 60 seconds and shares the remaining time with the
  untried peers. A peer that falls behind this pace gives way to one that was
  not tried or was faster. If no peer answers, the transfer waits and asks them
  again. It ends as interrupted once no verified chunk has arrived for
  `source_operation_timeout_ms`.

The end of an attempt decides whether it consumes the retry budget:

| End of the attempt | Retry budget |
|---|---|
| No source could be reached or answered in time, or the transfer was interrupted, also by node shutdown | Unchanged |
| This node could not finish reading its own certified state | Unchanged |
| Another writer still holds the manifest | Unchanged |
| Every pin place of the node is taken | Unchanged |
| The store has no room: disk space, capacity, pin count or PDP tree memory | Unchanged |
| The transfer used up its whole time budget | One attempt |
| Every source offered the payload but refused its chunks | One attempt |
| The payload failed verification, or another storage error occurred | One attempt |

An unchanged row is tried again after 30 seconds, within the configured limits
of the retry delay. Verified chunks of an unfinished attempt are not kept for
the next one.

The source repeats authorization after reading. Its sole canonical response is
`ProviderSourceResponseV1::Metadata(header)` for a metadata request or
`ProviderSourceResponseV1::Chunks(uploads)` for an ordinal request. The latter
holds the requested chunk and the chunks that directly follow it, at most 64
chunks and 4 MiB of payload plus the framing bound. One authorization round trip
therefore covers a full response instead of one small chunk. The receiver
rejects the whole response if any chunk is out of order or fails its commitment.
Metadata is authenticated once; subsequent chunk
responses carry only ordinals and bytes. Indexed storage reads retain the
manifest lifecycle lease without cloning or scanning its full plan. The receiver
checks each chunk against the retained ordinal, length and digest, buffers one
verified response and rechecks authority before and after every read, including EOF.
Each check covers the metadata provider and every peer that contributed a verified
chunk on a single certified view. Failed attempts add no contributor. Loss of
authority, timeout or a failed read permanently closes that stream. After the
CAR, PoR and PDP checks and staging sync, the receiver rechecks contributors
before publication without reading the transport again. Malformed metadata and
a wrong whole-payload digest consume bounded retries if no alternative succeeds.

The local probe may commit a complete publisher upload. Both that operation and
a remote write keep renewing the claim past a soft storage timeout until the
writer returns. Cancellation joins the writer before releasing the operation.
A slow probe that finds an incomplete upload can still fetch from peers. On node
shutdown the copy of a staged upload stops at the next chunk, and the upload stays
staged. The worker runs one transfer per manifest. A second order for the same
manifest, such as a Musubi purpose order beside the automatic one, waits and then
takes the stored payload. If the lease expires,
the worker discards the result and continues scanning within its tick budget.
The next claim charges the expiry and rechecks local storage before signing.

One assignment cannot stop the others. If the ledger, signer, source or storage
refuses a single row, the worker counts it as failed, releases its claim and
continues with the next row. A full outbox defers new rows until space is free.
A job that needs a terminal slot while none is free keeps its state and waits.
A tick that fails as a whole is repeated after a pause that doubles up to one
minute. The worker then reports itself as unready. It never ends the node.

These cases need an operator:

| State | What to do |
|---|---|
| The outbox store reports poisoned durability | Repair the volume and restart the node. |
| Rows keep waiting because the store is full | Free disk space or raise the limit that the log names. No restart of the assignment is needed. |
| A row is a dead letter | Repair its cause. The row blocks only its own assignment. The issuer can revise that assignment to another provider before the deadline. |
| A configured dependency has another identity | Correct the configuration and restart the node. |

The other optional SoraFS services follow the same rule. PoR reputation repeats a
failed step after a growing pause. Provider attestation, reserve transparency,
stream-token reconciliation and deferred reputation assembly stop on a refused
binding or damaged record. The node and its consensus duties continue, and the
log repeats the reason every ten minutes. Restart the node after repairing the
cause. The [recovery issuer](#automatic-replacement-issuance) keeps running when a
journal record is damaged. It logs the failed check on every scan of that copy and
continues with the others. An invalid issuer configuration refuses node startup.

The native checkpoint adapter retains a process lock and serializes exact
predecessor CAS under an owner-only directory, bounded canonical records,
`O_NOFOLLOW`, file fsync, atomic rename and directory fsync. It protects concurrent
writers and process crashes. Restored state must still reconcile with authenticated
finalized ledger replay; filesystem persistence is not a hardware rollback seal.

### Automatic replacement issuance

On Unix and Windows, `irohad` supervises an optional issuer configured by
[`[sorafs.repair.recovery]`](../references/configuration.md). It runs independently
of `sorafs.repair.enabled`, local storage and provider identity. Flat node
configurations require `--sora`. Emergency Fast startup skips the issuer.
Provision a separate signing account and an existing owner-only `journal_dir`.
Use one durable journal per issuer and a single issuer for each authorized copy.

Each interval scans one page of up to 16 repair tasks and considers at most
one candidate for [replacement planning](pin_registry_plan.md#planning-a-replacement).
Certified ledger time and host UTC must both lie in the authorized window.
The signed transaction lives at most two minutes and must expire strictly
before both the authorization end and the order deadline.

The journal keeps one chain of signed attempts for each network, issuer,
manifest digest and lost provider. It records dispatch before queue submission
and hands each attempt to the queue at most once, even across ticket changes
and restarts. It marks an attempt applied only after verifying the exact native
transaction result and the current order record on certified state. A restart
after pin retirement can still verify the historical loss and record issuance.
This does not revive a route or a storage assignment.

A fresh attempt starts only when the previous one can no longer issue its order:

| End of the attempt | Required proof |
|---|---|
| Unsent | The journal never dispatched it and its lifetime ended on the local clock. |
| Lapsed | Certified ledger time passed its lifetime and no certified block includes it. |
| Rejected | A certified block includes it with a failed execution. |
| Expired | The order it issued expired on certified state without a completion. |

An ambiguous submission therefore needs no manual step. It waits until the
ledger settles it. An idle network certifies no later time, so a lost
submission waits for the next block. The issuer pauses for `interval_secs`
after the first attempt and doubles the pause each time, up to one hour. One
copy gets at most 16 attempts.

These cases need an operator:

- The ledger or the configured window permits no order. The issuer logs the
  cause, such as no independent spare with free capacity, no surviving admitted
  source, a missing permission or an authorization that has ended. It plans again
  on every scan, so it continues once the cause is gone.
- A replacement order expired without a completion. Its ticket is used up, so
  the issuer waits. Report a new repair failure of the same copy. Once that
  ticket has failed or been escalated, the issuer plans a fresh order.
- All 16 attempts ended without a replacement. The issuer logs an error and
  leaves the copy to manual issuance. It is quiet again once the ledger records
  a pending or completed replacement of the copy, whoever issued it.
- A completed replacement is lost. Authorize the pair of the manifest and that
  replacement provider in the configuration. The issuer never widens its own
  authorization.
- The journal was rolled back or lost. Stop issuance and reconcile against the
  ledger. Software custody cannot reconstruct the dispatch history.
- The node no longer holds the block that carries a dispatched attempt, for
  example after its block store was replaced. The committed transaction index
  still prevents a second order, but the issuer cannot certify the first one and
  logs a failed check on every scan. Restore the block, or reconcile against the
  ledger.
- Two issuers cover the same copy. They can submit duplicates. The ledger
  accepts only one live replacement, but both pay transaction fees.

The issuer continues to check applied orders when their tickets recur in the scan.
A missing completion after the inclusive deadline on either clock triggers a warning.
A separate notice requires a certified completion for the spare with its finalized
anchor on the current chain. As in Core, the signed anchor may name any committed
prefix before completion. The issuer verifies order execution separately.
The issuer repeats a notice once an hour while its cause may need an operator.
Every notice names the manifest and the lost provider. These notifications can
repeat after restart and never trigger another submission. A completion alone does not establish
that the provider is currently reachable.

### Authenticated remote repair sources

The native worker consumes one verified replacement chunk at a time. Its remote
reader is selected explicitly with `sorafs.repair.source`: `authority`, an
absolute owner-only `credential` path, a bounded `timeout_ms` (default 60,000),
and `origins`, a map of canonical provider-id hex to HTTPS origins. Explicit
numeric loopback HTTP origins are allowed for local networks; HTTP hostnames
and non-loopback addresses are rejected. The origin allowlist is also matched
against the live, admitted, signed Torii advert. Redirects and environment proxy
configuration are disabled.
Credentials use canonical Ed25519 or ML-DSA private-key multihash text followed by one
newline; their bytes are runtime-only and never belong in config or fixtures.

`POST /v1/sorafs/repair/source` accepts a canonical network-account-signed
`RepairSourceRequestV1`, capped at 4 KiB, and returns at most one 4 MiB chunk.
The source and receiving daemon both require an exact current task revision and
lease generation, current worker permission, admitted target/source providers,
an approved unexpired pin, and authenticated finalized ancestry. They repeat
these checks after payload I/O. Missing/corrupt payload, expiry, revocation and
stale leases refuse the request. The ordinary source read verifies the chunk
commitment; the receiving worker verifies it again before atomic replacement,
and only full CAR/PoR verification can clear quarantine. The worker divides the
time left for a chunk among the sources it has not asked yet, so one stalled
source cannot use up the repair. The source that answered is asked first for the
next chunk. This source capability
authorizes repair only; initial replication has its own assignment authority.

The UTC checks describe configured software clock assumptions. The remote
reader provides no hardware custody or hardware rollback guarantee.
