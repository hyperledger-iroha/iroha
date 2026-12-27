# SoraFS Pin Registry Implementation Plan (SF-4)

SF-4 delivers the Pin Registry contract and supporting services that store
manifest commitments, enforce pin policies, and expose APIs to Torii, gateways,
and orchestrators. This document expands the validation plan with concrete
implementation tasks, covering on-chain logic, host-side services, fixtures,
and operational requirements.

## Scope

1. **Registry state machine**: Norito-defined records for manifests, aliases,
   successor chains, retention epochs, and governance metadata.
2. **Contract implementation**: deterministic CRUD operations for pin lifecycle
   (`ReplicationOrder`, `Precommit`, `Completion`, eviction).
3. **Service facade**: REST/query endpoints backed by the registry that Torii
   and SDKs consume, including finalized exclusive-keyset pages and bounded
   exact-record readback.
4. **Tooling & fixtures**: CLI helpers, test vectors, and documentation to keep
   manifests, aliases, and governance envelopes in sync.
5. **Telemetry & ops**: metrics, alerts, and runbooks for registry health.

## Data Model

### Core Records (Norito)

| Struct | Description | Fields |
|--------|-------------|--------|
| `PinManifestRecord` | Chain-authoritative manifest lifecycle entry. `submitted_epoch` and the approval/retirement epochs carried by `status` are evidence derived from block consensus time; they are never supplied by the client. The immutable nullable `approved_epoch` preserves approval history after retirement. The envelope digest and exact 36-byte CIDv1/dag-cbor/BLAKE3-256 content root are distinct commitments. | `digest`, `root_cid`, `chunker`, `chunk_digest_sha3_256`, `por_root`, `content_length`, `policy`, `submitted_by`, `submitted_epoch`, `approved_epoch`, `alias`, `successor_of`, `metadata`, `status`, `retirement_reason`, `council_envelope_digest`, `pin_fee_payment`. |
| `PinManifestFinalizedRecordV1` | Immutable read result binding one native manifest record to the finalized block used for the query. | `finalized_cursor`, `manifest`. |
| `PinManifestSummaryV1` | Bounded list projection that deliberately omits alias proofs, metadata, council envelopes, and fee-payment details while retaining the required nullable approval epoch. | `digest`, `submitted_by`, `submitted_epoch`, `approved_epoch`, `content_length`, `retention_epoch`, `status`, `successor_of`. |
| `PinManifestPageV1` | Finalized exclusive-keyset page with both row and encoded-byte ceilings. | `finalized_cursor`, `charged_usage`, `manifests`, `has_more`, `next_after_digest`. |
| `PinResourceUsage` | Consensus-maintained resource charge for the global registry or one authenticated account. `manifest_count` covers every retained lifecycle record; `content_bytes` covers live replicated content. | `manifest_count`, `content_bytes`. |
| `PinLineageSummaryV1` | Consensus-maintained bounded succession state used without traversing complete manifest history. | `depth`, `direct_successor_count`. |
| `AliasBindingV1` | Maps alias -> manifest CID. | `alias`, `manifest_cid`, `bound_at`, `expiry_epoch`. |
| `ReplicationOrderV1` | Canonical governance order payload for providers to pin one manifest. | `version`, `order_id`, `manifest_cid`, `manifest_digest`, `chunking_profile`, `target_replicas`, `assignments`, `issued_at`, `deadline_at`, `sla`, `metadata`. |
| `ReplicationOrderRecord` | Chain-authoritative order state. Assignment revision starts at one and changes only through exact compare-and-set reassignment. | `order_id`, `manifest_digest`, `manifest_root_cid`, `issued_by`, `issued_epoch`, `deadline_epoch`, `canonical_order`, `assignment_revision`, `provider_completions`, `status`. |
| `ProviderIngestCompletionSignerPolicyV1` | Public identity of the governed provider-ingest signer policy. | `policy_id`, `revision`, `predecessor_digest`, `policy_digest`. |
| `ProviderIngestCompletionAuthorityV1` | Current chain-authoritative completion authority for one provider. | `provider_owner`, `signer_policy`. |
| `ProviderIngestFinalizedAnchorV1` | Exact committed-chain prefix used to prepare a completion. | `height`, `block_hash`. |
| `ReplicationOrderCompletionRecord` | Retained provider-scoped completion context accepted by ledger execution. | `provider_id`, `completed_by`, `completion_epoch`, `assignment_revision`, `completion_authority`, `finalized_anchor`. |
| `ManifestPolicyV1` | Governance policy snapshot. | `min_replicas`, `max_retention_epochs`, `allowed_profiles`, `pin_fee_basis_points`. |

Implementation reference: the authoritative manifest lifecycle, accounting,
and finalized query schemas live in
`crates/iroha_data_model/src/sorafs/pin_registry.rs`. Supporting alias,
replication, and policy envelopes live in
`crates/sorafs_manifest/src/pin_registry.rs`. Consensus admission derives and
validates the stored commitments; Torii and operator tooling consume the exact
native finalized record rather than maintaining a second pin-record format.

Status:
- The native `PinManifestRecord`, `PinManifestFinalizedRecordV1`, and
  `PinManifestPageV1` are the first-release manifest registry surface used by
  Core, Torii, fixtures, and reference validators. The obsolete pre-release
  `PinRecordV1` format is removed.
- `RegisterPinManifest`, `ApprovePinManifest`, and `RetirePinManifest` carry no
  caller-selected lifecycle epoch. Core derives the event epoch from the
  executing block timestamp; it also retires due live pins from the
  authenticated expiry index at consensus time. The manifest's
  `retention_epoch` remains the prepaid policy deadline and must be later than
  the derived submission epoch.
- With the governed SoraFS reliability selection, block maintenance visits up
  to 16 previously retired pins in digest order before processing new expiries.
  An authenticated cursor advances past rows that cannot be reclaimed. A leaf
  is eligible only after its original prepaid deadline. Replaying the same
  canonical manifest then fails the future-expiry rule. Retained children,
  manual replication orders, Musubi references, and live aliases protect
  their pins. Reclamation removes the lifecycle row, status marker, lineage
  summary and terminal automatic order atomically. It releases the global
  and submitter counts and the parent's direct-child charge. The active
  lineage and its depth remain intact. Activation and restore check the
  summaries against the retained graph. A committed terminal cut precedes
  removal, and archived admission anchors remain subject to their own leases
  and authorized retention rules.
- Rust code generation is handled through Norito derives; SDK parity now follows
  the normal SDK guard lanes whenever the schema changes.
- Architecture, migration, manifest-pipeline, CLI, OpenAPI, status, and roadmap
  docs already describe the shared validation path and endpoint behavior.

## Governed reliability rules

The independent `iroha.sorafs.reliability.v1` addition binds placement, billing,
expiry, publication, metering and receipt settlement together. A node setting
cannot select it. Activation requires a drained orderbook, a vacant index
namespace and a successful reconstruction from retained pins and orders.
Existing active placements must cover the paid term and meet the independence
and signing requirements. Resolve any conflicting placements before activation.
A partial selection or a return to the predecessor is refused.

- **Price and reservation.** Charge the selected storage price times
  `max(bytes, 1) × replicas × max(retention_seconds, settlement_window_seconds)`
  divided by the byte-seconds in a GiB-month. Round up once at nano-XOR precision.
  A provider reserves the exact payload length for its declared chunker. The
  integral GiB slice on the transfer order remains an upper bound. The
  predecessor charges and reserves rounded GiB.
- **Placement.** Rank eligible providers by domain-separated BLAKE3 of the
  manifest digest and provider ID. In rank order choose distinct owner and
  completion signer identities, distinct stake pools and non-conflicting
  declared `sorafs.failure_domain` values. Sort the resulting provider IDs for
  canonical encoding. Declarations must cover the full prepaid interval from
  issuance. Renewals check only that provider's indexed assignments and may
  not change the stake pool or declared domain while a paid copy remains.
  The signer needs the matching provider permission. Operator labels
  are declarations, so this rule cannot establish physical independence.
- **Admission.** A provider needs a current native admission to receive a copy
  that it does not hold yet and to complete an assigned one. The ledger checks
  this for automatic placement, for a replaced slot, for a supplemental order
  and for `CompleteReplicationOrder`, at the time of the executing block. A
  missing or revoked record, a block time outside the admission's window, an
  owner other than the recorded one, or a council rotation that changed the
  admission authority makes the provider ineligible. A pause changes nothing.
  A damaged record fails the instruction, and a node that cannot finish reading
  one defers its own attempt. Peers, gateways and routing refuse an unadmitted
  provider, so a slot given to one would be paid for and never served. Orders
  that the ledger already charged keep their rows when an admission ends. The
  open slot can move to another provider, or the order expires at its deadline.
  See [provider admission](provider_admission_policy.md#ledger-use).
- **Unfinished ingestion.** A holder of `CanIssueSorafsReplicationOrder` can
  revise outstanding automatic slots during the original ingest window using
  exact revision compare-and-set. Keep all completed providers and their
  original evidence. Revision one has empty metadata. Later payloads have
  exactly one `sorafs.replacement_revision` entry containing the decimal
  revision. A fresh completion requires the current revision. A publisher
  observing a revision change must restage against the new finalized order.
- **Standing.** Do not assign a new copy to a provider whose bonded reserve is
  below its required bond or whose reserve is in default. The copies that it
  already completed stay valid, and it can still act as a source.
- **Loss after completion.** A failed or escalated ledger ticket for a completed
  copy permits a separate `IssueReplicationOrder` for one independent spare.
  The lost copy can be an original replica or a completed replacement. Use `ReplicationOrderV1::recovery_id` with the manifest
  and ticket ID, exactly one `sorafs.repair_ticket` metadata entry, one
  lane-free assignment, and no Musubi binding. The issuer needs the same
  order permission. The one-copy target must be below the pin minimum.
  A single-copy pin has no surviving peer and uses an ordinary full-size
  manual order with fresh publisher staging, regardless of metadata.
  One live replacement may cover each lost copy. If that order expires without
  a completion, a new failed ticket permits another one. A pin can hold at most
  16 pending or completed replacement orders for each paid replica. Its copies
  share this total, and an expired order does not count. A pin at the limit
  accepts no further replacement, so register the content under a fresh pin.
  Even a manually prepared
  replacement must preserve the original availability and proof success floors.
  Its order window must equal its ingest limit and cannot exceed the original
  ingest limit.
  A supplemental order debits its own bytes and requires fresh provider
  completion before routing. Its issuance records the failed provider in a
  per-pin index bounded by the replacement limit. Routing and peer
  source selection immediately exclude that provider for this pin. Expiry
  releases the spare without reinstating the failed copy. An independent pin
  for the same CID retains its own grants. The original completion and its
  reservation remain auditable. A ticket alone changes no route.
- **Other manual orders.** A full-size manual order reserves no provider bytes,
  and later placement does not count them. Its issuer chooses the providers and
  must check their free declared capacity first. Every pin registered under these
  rules is placed automatically, so this applies to a single-copy loss and to a
  pin whose automatic order expired.
- **Expiry.** Block maintenance expires at most 64 overdue orders per block, in
  deadline order, and releases every reservation of an expired order. Only a
  completed order is routed. No operator transaction is needed, except for a
  Musubi-bound order. That one has no deadline marker and keeps its explicit,
  quorum-checked expiry. An idle chain creates no blocks,
  so the release waits for the next one. Voluntary early retirement preserves
  Musubi quorum checks.
  At the paid deadline the ordinary block sweep can mark a protected location
  degraded and refresh the resolver even when no healthy alternative remains.
  The per-manifest pending index avoids scanning unrelated orders. Snapshot
  restore checks the pending, manual, recovery, loss and reservation indexes
  against authoritative rows for the current and undo cuts. The loss index
  includes issued recoveries on expired orders and retired pins.
- **Metering.** An independent holder of `CanSubmitSorafsTelemetry` must
  attest a bounded window within the declared term with an increasing nonce.
  The provider owner and its completion signer cannot meter that provider.
  The existing submitter policy also applies. Renewing a declaration keeps its
  metering history, so the time since the last window still counts as a gap.
  The gap starts no earlier than the current term. An exhausted credit balance
  caps the charge at what is left. The strike and the slash still apply, and the
  unpaid part stays visible in the fee ledger. Idle capacity no longer incurs
  an under-delivery strike. Uptime, proof performance and egress still require
  trusted measurement by the appointed meter.
- **Names and successors.** A retired manifest no longer holds its alias. A
  request that waits for approval does, and so does a live manifest. Repeating
  an approval changes nothing, so it cannot undo a later alias binding. Only the
  account that submitted a manifest can register its successor. A stranger can
  therefore neither use up its limited successor places nor keep its retired
  record from being reclaimed.

The code and regression tests live in `sorafs/reliability.rs`,
`sorafs/reliability/recovery.rs` and `sorafs/reliability_tests.rs` under
`crates/iroha_core/src/smartcontracts/isi`. The immutable predecessor continues
to use its original price, placement and authorization rules until activation.

### Planning a replacement

`POST /v1/sorafs/repair/plan` takes a canonical account-signed Norito
`RepairTicketId` (4 KiB maximum). A selected nondelegable authority service
requires the account controller or witness. On one certified ledger view,
Torii checks the issuer's permission, ticket and original receipts. The Core
planner checks for a surviving eligible source, ranks independent spares and
checks capacity for the chosen spare. The source and the spare both need a
current native admission. It shortens the original ingest window
to finish strictly before retention. The response is one unsigned Norito
`IssueReplicationOrder` (64 KiB maximum). A refusal to plan leaves the ledger
and provider reservations unchanged.

```sh
iroha sorafs repair plan --ticket-id REP-LOST-1 \
  --manifest-digest "$MANIFEST_DIGEST" --out replacement.json
```

The CLI verifies the ticket and expected lowercase manifest digest against the
returned order and refuses to overwrite an existing file. The new file contains
one instruction in transaction-stdin format. Review the provider and deadline
before separately authorizing issuance. Only the HTTP read is signed. The plan
does not reserve capacity, guarantee a reachable source or submit a transaction.
Issuance rechecks the ledger rules and the worker verifies both peers' current
admissions and the actual bytes during transfer.

The optional [daemon recovery issuer](sorafs_node_storage.md#automatic-replacement-issuance)
uses the same planner on certified state. It requires a failed or escalated
ticket for a completed original replica, a surviving eligible source and an
independent spare with capacity through retention. Both the source report and
its ledger submission must fall in a later second than the lost provider's
original receipt. Ties require manual review. Before signing and again before
dispatch, the issuer verifies current native admission for the selected spare
and at least one surviving source. Local time must have reached issuance.
Either local or certified time can establish expiry. The scan skips missing,
revoked or provably inactive candidates. After a council change it authenticates
the retained history before skipping an admission that still names the old
policy. It likewise verifies a former owner's admission before skipping it
after a governed transfer or removal. Unverifiable evidence stops the scan.

A separate account with
`CanIssueSorafsReplicationOrder` signs the ordinary instruction and pays its
transaction fee. Enabling the worker changes no consensus rules and creates
no new provider payout. Issuance reserves capacity. The spare still needs
verified ingest and finalized completion before it can serve the pin.

The order ID comes from the ticket, so each ticket permits one order. An
expired replacement therefore needs a new failed ticket for the same copy. The
issuer then prepares another attempt within its own limits. A completed spare
that is lost can be replaced in the same way. The issuer does this only if the
operator has authorized that spare's `(manifest, provider)` pair.

## Contract Implementation

| Task | Owner(s) | Notes |
|------|----------|-------|
| Registry storage and smart-contract state. | Core Infra / Smart Contract Team | Implemented in authenticated Iroha world state (`pin_manifests`, `manifest_aliases`, `replication_orders`, global/per-authority count-and-byte usage, lineage summaries, expiry keys, and lifecycle-status indexes) with deterministic Norito payload hashing, checked arithmetic, and integer-only policy arithmetic. |
| Entry points: `RegisterPinManifest`, `ApprovePinManifest`, `RetirePinManifest`, `BindManifestAlias`, `IssueReplicationOrder`, `ReviseReplicationOrderAssignments`, `SetProviderIngestCompletionAuthority`, `RevokeProviderIngestCompletionAuthority`, `CompleteReplicationOrder`, `ExpireReplicationOrder`. | Core Infra | Pin registration is a public paid operation for any authenticated transaction authority: no general pin permission token is consulted. Core validates the complete canonical manifest, enforces global/per-authority count-and-byte ceilings plus lineage depth/fanout, charges the submitter, collects a prepaid fee that scales with the selected billing unit, replica count, and retention duration, and derives the submission epoch. Alias attachment separately requires `CanBindSorafsAlias`. Approval derives its epoch and requires the bounded threshold council envelope when governance is enabled; any authenticated account may relay that envelope. Retirement derives its epoch and is restricted to the authenticated submitter. The three lifecycle instructions have no legacy client-epoch fields. Issuance and reassignment require every assigned provider to have a registered owner and a valid, owner-matched completion authority. `CompleteReplicationOrder` is the V1 six-field hard cut: order, provider, completion epoch, expected owner/policy authority, expected assignment revision, and finalized height/hash anchor. Relayers are not trusted completion authorities. Core execution revalidates all expected context atomically in the transaction that records completion; there is no three-field compatibility form. Exact retained replay is idempotent, and the order becomes terminal only after its canonical redundancy target is reached. |
| State transitions: enforce succession (manifest A -> B), retention epochs, alias uniqueness, resource charging, signer-policy succession, and replication status changes. | Governance Council / Core Infra | Admission stages quota, usage, lineage, expiry, and status-index writes transactionally. Automatic expiry walks the ordered authenticated expiry index at block consensus time and atomically retires each due pin, releases only its global/per-authority live-content byte charge, and updates the lifecycle index. The retained-record count and retained-successor fanout charge remain while the lifecycle evidence remains in consensus state, so register/retire cycles cannot grow state outside the configured ceilings. Corrupt index/accounting state rejects the complete effect. `ensure_successor_chain` enforces approved, non-retired, acyclic multi-hop lineage. Provider signer policies start at revision one; a same-identity successor advances exactly one revision and commits the prior policy digest, while a replacement identity restarts at revision one. Assignment replacement is an exact monotonic compare-and-set on a pending order. The governed successor can replace uncompleted automatic slots after a partial completion. Replication records retain ordered provider-scoped completion evidence including the accepted assignment revision, owner/policy tuple, and finalized anchor. Partial completion stays pending, late completion is rejected, and only an incomplete order may expire after its inclusive deadline. |
| Governed parameters: load `ManifestPolicyV1` from config/governance state. | Governance Council | Runtime config maps pin-policy constraints into the shared validator. Live policy-change ceremonies are rollout governance evidence, not missing local contract code. |
| Registry telemetry and audit surface. | Observability | The finalized pin page exposes the consensus-maintained `charged_usage` summary in O(1) state reads. Prometheus lifecycle/replication gauges remain sampled operational telemetry, not authoritative accounting or a substitute for finalized queries. Additional signed event archives can be layered over finalized query results if governance requires them. |

Coverage:
- Unit tests cover registration, approval, retirement, alias binding, replication
  order issue, provider-owner completion, partial and target completion,
  conflicting/surplus replay, owner and signer-policy rotation, assignment
  revision and reassignment, finalized-anchor substitution, deadline expiration,
  permissions, duplicate rejection, exact retained replay, and side-effect-free
  failure paths.
- Successor tests cover self references, unknown/pending/retired predecessors,
  cycle closure, and malformed existing predecessor cycles.
- `ci/check_sorafs_fixtures.sh` regenerates chunker, provider-admission, and pin
  registry fixtures and then runs the parity checks that keep the canonical
  schema surface stable.

## Service Facade (Torii/SDK Integration)

| Component | Task | Owner(s) |
|-----------|------|----------|
| Torii Service | Ships `/v1/sorafs/pin`, `/v1/sorafs/pin/{digest_hex}`, `/v1/sorafs/aliases`, and `/v1/sorafs/replication`. The pin-list route executes `FindSorafsPinManifests` and returns `PinManifestPageV1`; the detail route returns exact native `PinManifestFinalizedRecordV1` JSON. Both accept only an optional paired expected finalized height/hash precondition. The alias/replication projections require canonical-account request signatures and return closed typed V1 response objects because their response pagination follows authoritative-inventory materialization. Each replication-order projection includes `assignment_revision`; each retained completion includes the accepted revision, nested owner/signer-policy identity, and nested finalized height/hash anchor. | Networking TL / Core Infra |
| Finality binding | Every pin page and detail response carries the height/hash from the same immutable finalized view. Clients continue a page with the returned non-zero `next_after_digest` as an exclusive `after_digest_hex` key and repeat that finalized pair; a stale requested cursor fails with HTTP 409. There is no offset or live-list compatibility mode. | Core Infra |
| CLI | `iroha app sorafs pin register`, `pin list`, `pin show`, `alias list`, and `replication list` wrap the REST and ISI surfaces for operator audits. | Tooling WG |
| SDK | Rust request builders and the Kotlin/mirrored-Java, JavaScript, Python, Swift, and C# guard lanes mirror the signed `RegisterPinManifest` hard cut. Lifecycle event epochs are readback evidence only, never builder inputs. | SDK Teams |

Operations:
- `GET /v1/sorafs/pin` accepts `limit=1..=256`,
  `max_bytes=1024..=262144`, an optional lowercase non-zero
  `after_digest_hex`, an optional exact lowercase lifecycle `status`, and an
  optional paired `expected_finalized_height` plus
  `expected_finalized_block_hash_hex`. It returns digest-ordered bounded
  summaries, `has_more`, and the exclusive `next_after_digest`; unknown,
  duplicate, empty, percent-encoded, offset, and unpaired-anchor parameters
  are rejected. The response includes O(1) consensus-maintained retained-record
  and live-content `charged_usage` totals and is never produced by materializing the complete
  manifest registry.
- `GET /v1/sorafs/pin/{digest_hex}` returns only `finalized_cursor` and the
  bounded native `manifest`. The retired `limit`, attestation, embedded
  alias/order arrays, counts, truncation fields, and list paging selectors are
  absent; callers use
  `/v1/sorafs/aliases` and `/v1/sorafs/replication` for authenticated
  list queries. Their returned pages are bounded, but the current handlers
  materialize the authoritative inventory before applying the page.
- `GET /v1/sorafs/aliases` accepts bounded `limit=1..=500` and canonical
  `u32` `offset` selectors plus optional exact case-sensitive canonical
  lowercase `namespace` and non-zero lowercase 32-byte `manifest_digest`
  filters. Unknown, duplicate, empty, noncanonical, and percent-encoded
  parameters are rejected before the authoritative query. Its response is the
  closed `SorafsAliasListResponseV1` projection, including exact typed lineage,
  cache-decision, and governance assessment objects.
- `GET /v1/sorafs/replication` accepts bounded `limit`/`offset` pagination plus
  `status` and `manifest_digest` filters. Each order emits
  `assignment_revision`. Every `provider_completions[]` entry emits
  `assignment_revision`,
  `completion_authority.provider_owner`, `completion_authority.completion_signer`,
  `completion_authority.signer_policy.{policy_id_hex,revision,predecessor_digest_hex,policy_digest_hex}`,
  and `finalized_anchor.{height,block_hash_hex}`. These are retained ledger
  facts, not live substitutions from the provider registry.
  Selectors are a strict hard cut: `limit` is `1..=500`, `offset` is a
  canonical `u32`, `status` is exactly lowercase `pending`, `completed`,
  `cancelled`, or `expired`, and `manifest_digest` is a non-zero lowercase
  32-byte digest;
  unknown, duplicate, empty, and alternate parameter names are rejected. The listing
  attestation and world data are derived from one full `StateView` generation.
- Registration is submitted as one canonical `SignedTransaction` containing
  exactly one `RegisterPinManifest`. The authenticated transaction authority
  pays the public-pin fee and consumes its deterministic quota; there is no
  client-supplied submission epoch and no general pin permission. Alias binding
  keeps its dedicated permission, threshold approval keeps its council
  envelope, and submitter-only retirement keeps its ownership check.

## Fixtures & CI

- Fixtures directory: `crates/iroha_core/tests/fixtures/sorafs_pin_registry/` stores signed manifest/alias/order snapshots regenerated by `cargo run -p iroha_core --features iroha-core-tests --example gen_pin_snapshot`.
- CI step: `ci/check_sorafs_fixtures.sh` regenerates the snapshot and fails if diffs appear, keeping CI fixtures aligned.
- Integration tests (`crates/iroha_core/tests/pin_registry.rs`) exercise the happy path plus duplicate-alias rejection, alias approval/retention guards, mismatched chunker handles, replica-count validation, governance-policy ceilings/retention/storage allowlists, and successor-guard failures (unknown/pre-approved/retired/self pointers); see `register_manifest_rejects_*` cases for coverage details.
- Unit tests cover alias validation, retention guards, replication order issue/complete/expire, and multi-hop successor-chain cycle rejection in `crates/iroha_core/src/smartcontracts/isi/sorafs.rs`.
- Replication orders bind both distinct commitments: `manifest_cid` must equal
  the registered content root and `manifest_digest` must equal the BLAKE3 digest
  of the canonical manifest envelope. They bound payload/assignment/metadata sizes, require sorted distinct providers and
  positive SLA targets, reject alternate Norito layouts, and only complete
  within their ledger deadline. Exact provider-scoped `CanCompleteSorafsReplicationOrder`
  is necessary but not sufficient: the transaction authority must equal the current
  governed `completion_signer`. The binding's `provider_owner` must independently
  match the current provider registry owner. The complete expected authority,
  signer-policy lineage, assignment revision, and committed-chain anchor must match.
  Only the current provider owner can Set or Revoke the completion binding through
  full-record CAS; setting a binding requires its signer account to exist. One account need not own every provider in a multi-provider
  order. Exact retained completion replays are idempotent even after a later
  authority rotation; stale prepared completions and conflicting replays fail,
  and retiring a manifest cancels each pending order at or before its inclusive
  deadline and expires it only when retirement occurs strictly after that
  deadline.
- `ExpireReplicationOrder` closes a still-pending order only when its supplied
  epoch is strictly later than the inclusive completion deadline. It requires
  `CanIssueSorafsReplicationOrder`, accepts only an exact idempotent replay, and
  rejects early, conflicting, already-completed, or corrupt stored records
  without mutation.
- Golden JSON for events used by observability pipelines.

## Telemetry & Observability

Metrics (Prometheus):
- `torii_sorafs_pin_retained_manifests`
- `torii_sorafs_pin_live_content_bytes`
- Existing provider telemetry (`torii_sorafs_capacity_*`, `torii_sorafs_fee_projection_nanos`) remains in scope for end-to-end dashboards.

Logs:
- Finalized height/hash-bound query results are the local audit surface. The
  page's `charged_usage` and the two global Prometheus gauges above come from
  consensus-maintained accounting. Torii does not scan registry collections to
  synthesize lifecycle, alias, replication-order, or SLA aggregates. Signed
  governance archives can consume finalized results through the governance DAG
  when an operator rollout requires durable external evidence.

Alerts:
- Pending replication orders exceeding SLA.
- Alias expiry < threshold.
- Retention violations (manifest not renewed before expiry).

Dashboards:
- Grafana JSON `specs/grafana_sorafs_pin_registry.json` tracks manifest lifecycle totals, alias coverage, backlog saturation, SLA ratio, latency vs slack overlays, and missed-order rates for on-call review.

## Runbooks & Documentation

- `specs/sorafs/migration_ledger.md`, `specs/sorafs/migration_roadmap.md`, and `roadmap.md` carry registry status updates.
- Operator guide: `specs/sorafs/runbooks/pin_registry_ops.md` covers metrics, alerting, deployment, backup, and recovery flows.
- Governance and dispute flows are documented through the admission policy, alias policy, capacity marketplace, and dispute/revocation runbooks.
- Endpoint behavior is covered by the SoraFS CLI, node-client protocol, and OpenAPI surfaces.

## Dependencies & Sequencing

1. Endpoint/client submission polish, shared validation, governance config mapping,
   canonical signed-transaction admission, and canonical manifest-derived policy checks are wired.
2. Norito schema, policy defaults, contract state, service facade, telemetry,
   fixtures, and local integration coverage are implemented.
3. Ongoing SF-4 work is rollout evidence: live registry audits, governance archive
   handoff, and operator-specific policy-change transcripts.

Each roadmap checklist item under SF-4 should reference this plan when progress is made.
The REST facade now ships with a finalized bounded list endpoint and native
manifest readback:

- `GET /v1/sorafs/pin` returns `PinManifestPageV1`: bounded summaries at one
  finalized height/hash, an exclusive digest continuation key, and O(1)
  consensus-maintained charged usage. Row and byte ceilings apply to every
  page; offset pagination and complete-registry materialization are absent.
- `GET /v1/sorafs/pin/{digest_hex}` returns exact
  `PinManifestFinalizedRecordV1` JSON with the finalized cursor and native
  bounded manifest record.
- Canonical-account-signed `GET /v1/sorafs/aliases` and
  `GET /v1/sorafs/replication` expose the active alias catalogue and replication
  order backlog with consistent response pagination and status filters. They
  are classified as expensive compute until pagination can precede full
  authoritative-inventory materialization.

The CLI wraps these calls (`iroha app sorafs pin list`, `pin show`, `alias list`,
`replication list`) so operators can script registry audits without touching
lower-level APIs.
