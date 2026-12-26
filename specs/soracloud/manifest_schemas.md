# Soracloud V1 Manifest Schemas

This page defines the first deterministic Norito schemas for Soracloud
deployment on Iroha 3:

- `SoraContainerManifestV1`
- `SoraServiceManifestV1`
- `SoraStateBindingV1`
- `SoraDeploymentBundleV1`
- `AgentApartmentManifestV1`
- `FheParamSetV1`
- `FheExecutionPolicyV1`
- `FheGovernanceBundleV1`
- `FheJobSpecV1`
- `DecryptionAuthorityPolicyV1`
- `DecryptionRequestV1`
- `CiphertextQuerySpecV1`
- `CiphertextQueryResponseV1`
- `SecretEnvelopeV1`
- `CiphertextStateRecordV1`

The Rust definitions live in `crates/iroha_data_model/src/soracloud.rs`.

Uploaded-model storage references are intentionally separate from these SCR
deployment manifests. They extend the Soracloud model plane and point at
approved SoraFS manifests rather than being encoded as new service/container
manifests. See `uploaded_private_models.md`.

## Service management and activation

The release catalog publishes `iroha.permission.soracloud_service.v1`. Governance
must select its definition on the execution root before a scoped grant has
authority. An operator holding `CanManageSoracloud` may issue a direct
`CanManageSoracloudService` grant for an existing service. Its Norito JSON payload
is an exact pair such as `["portal","config"]`. The four supported verbs are
`config`, `secret`, `state` and `release`. Each covers only that service. The
normal signatures, revision preconditions and binding policies still apply.
A release delegate can deploy code that uses existing material. Adding new
material with the revision also requires the corresponding write grant.
Public Inrou releases attach discovery configuration and therefore need both
`release` and `config`. The account permission CLI accepts the exact grant
object `{"name":"CanManageSoracloudService","payload":["portal","config"]}`.
Changing allocation, capabilities or quota, creating a service and managing
application topology remain operator actions.

A delegate cannot confer the grant. A restriction on the definition disables
use and issuance while operators retain revocation. Parameter authorities
(`CanSetParameters`) may also revoke a scoped grant if a manager leaves.
This cleanup authority confers no service access or issuance. Held grants block
retirement and loss of executable revocation. Activation rejects pre-existing
tokens with the same name, including role entries.

## Hosted-service quota and admission

The wire fields `deployment_deposit` and `prepaid_runtime_balance` describe a
nominal admission threshold and a lifetime runtime quota. Neither transfers
assets, proves payment or creates a withdrawable claim. On upgrade, the quota
ceiling is the greater of the old ceiling and the approved value. Expiry is
the greater of the previous expiry and the original lease start plus the
approved duration. Rollback preserves both. Repeating a release cannot refill
usage or buy more time. Settlement requires separate custody and funding.

Admission reserves the entire term's runtime and storage charges plus at least
one shared MiB of traffic. Multiply the sum of the declared disk sizes by the
replica count and round the total up to GiB once. Multiply the combined
per-block charge by the declared duration. An extension must fund the added
blocks without reducing the previous egress allowance. Apply it before expiry.
If traffic exhausts the quota early, the hosts keep their reservations but
stop serving. Only a higher cumulative quota that leaves spendable bytes can
restore service. Reissuing the same terms leaves an exhausted lease exhausted.
At expiry the host reservation ends and the old lease cannot be revived.
Its public route becomes free for another service. An exhausted lease keeps
both its reservations and its route until it expires.

Inrou replaces a revision atomically. An upgrade must explicitly budget for
all desired replicas in `max_unavailable_replicas`. Promotion records which
revision was selected. The Torii service snapshot reports `inrou_readiness`
separately. A healthy replica must match the selected bundle and eligible
placement, have an open checkpoint for the current lease and epoch, and have
traffic allowance left in its slot. A terminal report retires the matching
health observation. After reopening, the host must submit health again.
The host attests to the probe result. The ledger cannot tell whether a host
repeated the same measurement in a new transaction. An accepted observation
may trail later usage reports but cannot lead its checkpoint. A committed
revision with zero healthy replicas remains unavailable.

A signed heartbeat that extends a continuously eligible advert with identical
placement inputs refreshes just the host row. New or changed capabilities,
withdrawals, service mutations and explicit reconciliation still evaluate
placements. Unchanged placement evidence keeps its original timestamp.
Ingress rechecks eligibility on every request, including expiry between
blocks. `advertised_at_ms` records the refresh observation. A client clock
can trail that observation, so heartbeat validity ends at
`heartbeat_expires_at_ms` without a local start-time check. Only aggregate
reservations are cached by committed block hash.

Core accepts an advert only if all of the following hold:

- its `advertised_at_ms` is greater than that of the retained advert of
  the same host, including an explicit withdrawal;
- it has not expired at the block time;
- it lasts at most one hour
  (`SORA_INROU_HOST_ADVERT_MAX_LIFETIME_MS_V1`) from `advertised_at_ms`, and
  it expires at most one hour after the block time.

A withdrawal names the `advertised_at_ms` that it ends and fails if the host
has advertised again since. The ended row stays as the watermark for delayed
adverts. Reconciliation removes it one hour after its `advertised_at_ms`,
because every older advert has expired by then. If a host's clock steps back,
Core refuses its adverts until the clock passes the retained value.

Baseline reconciliation removes expired adverts and adverts whose peer
binding lapsed. The governed `iroha.soracloud.inrou_watermarks.v1` binding
also retains those ended adverts for the one-hour window. Neither rule
allows an ended advert to host replicas. The original selection governs
these writes during replay, including when another host triggers the sweep.

## Hosted-service reporting epochs

The hosted-service economic lease and its usage-reporting epoch are separate
clocks. `lease_started_height` and `lease_expires_height` use canonical block
height; reporting and unrelated Soracloud audit events cannot advance or stall
economic billing. Every encoded lease, leased volume, reporting-epoch rollover,
and Inrou placement carries
`economic_clock = {"clock":"CanonicalBlockHeight"}`. First-release decoders
reject the retired implicit audit-sequence layout instead of interpreting its
numeric values as heights. The admitted runtime/storage/egress unit prices
remain fixed for one economic lease. An upgrade or rollback that retains that
lease must reject unit-price drift; a reporting rollover never renews or
reprices the lease and never changes a leased volume's start or expiry.

Hosts divide the traffic quota into fixed shares for the reporting epoch.
Let `M` be the number of whole MiB affordable after reserving the term,
`S` the settled bytes from earlier epochs and `N` the replica count. Each
slot may account for at most `floor((M * 1048576 - S) / N)` bytes across
**all** current-epoch revisions, including finalized reporters. At most
`N - 1` bytes are left unassigned. The implementation compares exact
decimal costs and bounds intermediate arithmetic. A checkpoint on another
slot cannot free any of this slot's quota. A rollover repartitions only after
all previous reporters have finalized. Core and snapshot replay enforce the
same bound and reject overlapping open custodians for one slot.

Every lease-usage report must bind the exact economic lease incarnation
(`lease_started_height`), `reporting_epoch`, and `placement_incarnation`.
Checkpoint lookup, finalization, rollover, and serving authorization use that
full identity, so a delayed report cannot target a replacement placement. A report
from any prior lease incarnation is rejected even if its epoch, revision, replica
slot, and validator otherwise match. Every newly
assigned Inrou reporter must first submit an accepted zero/open checkpoint for
that exact lease-and-epoch pair before its replica may be marked as serving.
Reporter counters are monotonic and terminal delivery is explicit. Each
reporting epoch holds at most 4,096 identities. Before a revision opens its
first checkpoint, the remaining entries must cover its full replica count.
For three replicas, 4,093 existing entries still fit and 4,094 require
rollover. A returning revision reuses its exact existing counters. Admission
rejects a partial return if its missing reporters cannot all fit.
When all prior reporters have finalized and a fresh revision must roll over,
admission checks the new equal shares after subtracting the exact accounted
total. A returning revision or an open prior reporter keeps the existing
per-slot allowance check. Only the rollover transaction settles those bytes.

When the table is full or cannot fit a fresh revision, a newly assigned
active public-lane validator can open the exact successor `reporting_epoch`
at zero with the same `lease_started_height`. Every prior checkpoint must have
been explicitly finalized and no exact prior reporter may remain actively
placed. The rollover audit binds the actual number of finalized checkpoints,
the lease and the opening assignment. Replay checks this count against the
prior table and the same replica-capacity rule.

A retiring reporter can deliver at most one outstanding
window of 1 GiB in its terminal update, and zero additional bytes in the same
block as its prior checkpoint. Waiting longer cannot increase this allowance.
After finalization only an exact terminal replay is idempotent. If
the exact assignment becomes active again, it must first reopen at that exact
terminal byte value and may increase monotonically only in later reports.
Checkpoint age is never evidence that all usage was delivered, so there is no
timeout, manager override, or consensus force-finalization path. The transition
folds the exact checked `u128` old total into
`settled_egress_bytes`, opens the trigger checkpoint, and records a typed audit
event atomically.

Reporter checkpoints are keyed by the canonical validator `AccountId`, not by
its routable peer ID. Capability adverts and placements must still match the
validator's exact active on-chain peer binding, so a peer rotation invalidates
stale routing immediately without resetting the authority's durable usage
counter. The replacement worker must retain or transfer that counter before it
can pass the zero/open checkpoint gate.

The daemon may submit a terminal reporter checkpoint only after it has attested
that the child process exited and the worker's dedicated cgroup is empty. A
failed shutdown remains quarantined under the daemon's confinement ownership:
it cannot finalize its checkpoint or relaunch until the shutdown attestation
succeeds. This keeps terminal accounting evidence coupled to the absence of a
worker that could still emit egress.

Liveness therefore assumes an honest retiring worker can stop, join its final
writes, and deliver its terminal report. A crashed or malicious reporter that
cannot provide that terminal value intentionally stalls rollover until the
missing usage is recovered; the protocol chooses accounting safety over an
administrative data-loss escape hatch.

## Service runtime reports

The foundation selection binds `soracloud::SetSoracloudRuntimeState`. Its handler
records health and load for the active revision. The caller must hold
`CanManageSoracloud` or be an active public-lane validator assigned to that
revision. The reported bundle hash must match the admitted bundle and the load
must be at most 10,000 basis points. The write affects only the service report.
It cannot update a replica observation, assign a host or apply a mailbox result.
A root must select the interface to execute it. Retirement follows the
[governed runtime lifecycle](../runtime_upgrades.md).

## Authoritative Inrou placement

Every admitted Inrou HTTP bundle signs a non-empty `placement_targets`
allowlist. Each target is one exact canonical validator-account/active-peer
pair; validator accounts and peer IDs are independently distinct. The list
contains at least one target per desired replica and at most four first-release
targets. Source manifests may leave the list empty only before release
preparation, and non-Inrou services must leave it empty.

An Inrou V1 replica placement is sticky for one economic lease. Reconciliation
retains the exact validator account, peer ID, guest ISA, and
`placement_incarnation`; it never reassigns a stateful replica to another host
or ISA during that lease. If the original advert becomes ineligible, the
required `host_availability` value becomes `Unavailable` and the slot fails
closed. Only the exact original host becoming eligible again may change it back
to `Available`. Exhaustion also makes retained placements
unavailable. They keep their reservations without acquiring new hosts until
expiry. A quota increase before expiry restores eligibility on the same host.
Restore compares retained slots with all audited assignments under the lease.
Finalizing a counter or advancing the reporting epoch cannot release a disk
or change the host, peer, guest ISA or placement incarnation.

Placement records use strictly increasing, unique slot numbers bounded by
`desired_replica_count`; sparse records are canonical when an earlier slot has
no assignment. Runtime reconciliation removes state for unavailable or
identity/incarnation-mismatched placements. Serving health and Torii routing
require `Available`, the exact placement incarnation and host identity, and
authoritative `Healthy` state and at least one byte left in the slot's share.

For replica health, `updated_at_ms` is the timestamp of the committed ledger
view reconciled by the daemon. The process start is the deploy, upgrade or
rollback event at `process_started_sequence`. Torii counts a report only
between that start and the current committed time, inclusive. This excludes
delayed observations when a rollback reuses the original revision and disks.
The daemon republishes out-of-window rows, scopes duplicate suppression to
the process generation and measures retry delays on its own clock, even if
the ledger is idle. The host still attests to the observation.

Each observation names the `process_generation` it describes and the
`config_generation` that the host has applied to the running guest. Core
accepts it only if:

- the process generation equals that of the deployment;
- the config generation is not ahead of the deployment and does not go back;
- `updated_at_ms` is later than the retained observation and not later than
  the block time.

A Clear names the placement incarnation, process generation and
`updated_at_ms` of the observation it removes, and fails if a different one is
retained. Clearing an absent row succeeds and changes nothing. An observation
that was delayed past a Clear can still insert its row, but only for the
current process and placement. The next observation or Clear replaces it.

An environment export reaches a guest only when the guest starts, so the host
restarts a guest whose exported environment changed. Until the host has applied
a config mutation, the retained observation keeps the older config generation
and Torii does not count the replica as ready. Routing is not affected. Secret
mutations do not affect readiness, because an Inrou revision cannot require a
secret.

An upgrade within the same economic lease cannot change the replica count,
placement-target allowlist, or guest-platform manifest. Both upgrade and
rollback require a complete, unexpired reservation for that lease, an active
projected lease, and a positive remaining egress allowance on every slot.
Each pinned peer must currently support its exact guest and the proposed CPU,
memory and disk reservation, counting VMM overhead once. Admission checks
these conditions before recording a revision or clearing health. It rekeys
the placements without changing host, peer, ISA, or placement incarnation.
An initial deployment may await advertisements. Neither a reservation nor
a successful switch certifies a running worker.

## Agent-apartment runtime status

`SoraAgentApartmentRecordV1` stores the authoritative lease heights but does
not persist a runtime-status copy. `Running` and `LeaseExpired` are projections
of the row paired with the current height of the same committed state view. A
row is runnable only at or after `last_renewed_height` and strictly before
`lease_expires_height`; older-view pairings fail closed.

Late renewal may leave a real inactive height gap. The current row does not
retain the prior expiry needed to answer historical status queries after that
renewal. Historical consumers must replay the ordered apartment audit events,
whose status remains an event-local consensus-height projection.

## Scope

These manifests are designed for the `IVM` + custom Sora Container Runtime
(SCR) direction (no WASM, no Docker dependency in runtime admission).

- `SoraContainerManifestV1` captures executable bundle identity, runtime type,
  capability policy, resources, lifecycle probe settings, and explicit
  required-config exports into the runtime environment or mounted revision
  tree.
- `SoraServiceManifestV1` captures deployment intent: service identity,
  referenced container manifest hash/version, routing, rollout policy, and
  state bindings.
- `SoraStateBindingV1` captures deterministic state-write scope and limits
  (namespace prefix, mutability mode, encryption mode, item/total quotas).
- `SoraDeploymentBundleV1` couples container + service manifests and enforces
  deterministic admission checks (manifest-hash linkage, schema alignment, and
  capability/binding consistency).
- `AgentApartmentManifestV1` captures persistent agent runtime policy:
  tool caps, policy caps, spend limits, state quota, network egress, and
  upgrade behavior.
- `FheParamSetV1` captures governance-managed FHE parameter sets:
  deterministic backend/scheme identifiers, modulus profile, security/depth
  bounds, and lifecycle heights (`activation`/`withdraw`).
- `FheExecutionPolicyV1` captures deterministic ciphertext execution limits:
  admitted payload sizes, input/output fan-in, depth/rotation/bootstrap caps,
  and canonical rounding mode.
- `FheGovernanceBundleV1` couples a parameter set and policy for deterministic
  admission validation.
- `FheJobSpecV1` captures deterministic ciphertext job admission/execution
  requests: operation class, ordered input commitments, output key, and bounded
  depth/rotation/bootstrap demand linked to a policy + parameter set.
  Production FHE execution is unavailable. The exact BFV profile is known
  insecure; the rounded construction is unqualified. Adding proof evidence
  cannot make the exact profile secure. Structural validation of these records
  supports diagnostic tests and does not authorize encrypted execution.
- `DecryptionAuthorityPolicyV1` captures governance-managed disclosure policy:
  authority mode (client-held vs threshold service), approver quorum/members,
  break-glass allowance, jurisdiction tagging, consent-evidence requirement,
  TTL bounds, and canonical audit tagging.
- `DecryptionRequestV1` captures policy-linked disclosure attempts:
  ciphertext key reference (`binding_name` + `state_key` + commitment),
  justification, jurisdiction tag, optional consent-evidence hash, TTL,
  break-glass intent/reason, and governance hash linkage.
- `CiphertextQuerySpecV1` captures deterministic ciphertext-only query intent:
  service/binding scope, key-prefix filter, bounded result limit, metadata
  projection level, and proof inclusion toggle.
- `CiphertextQueryResponseV1` captures disclosure-minimized query outputs:
  digest-oriented key references, ciphertext metadata, optional inclusion proofs,
  and response-level truncation/sequence context.
- `SecretEnvelopeV1` captures encrypted payload material itself:
  encryption mode, key identifier/version, nonce, ciphertext bytes, and
  integrity commitments.

Production admission accepts plaintext and client ciphertext storage. It rejects
FHE state bindings, policy registration/rotation, state upserts, jobs, and FHE
secret labels, including secrets without a policy. Deployment, upgrade, rollback
and snapshot restore enforce this boundary. Restore also rejects retained FHE
policy history and FHE state rows. Authenticated deletion and policy revocation
remain available for diagnostic records already present in memory; no fallback
decoder admits them during restore. `SoracloudManifestError::FheUnavailable` is a
typed local error, mapped to the existing instruction invalid-parameter and
snapshot error families with the fixed `soracloud_fhe_unavailable` reason.
- `CiphertextStateRecordV1` captures ciphertext-native state entries that
  combine public metadata (content type, policy tags, commitment, payload size)
  with a `SecretEnvelopeV1`.
- User-uploaded model bundles reference approved active SoraFS manifests.
  Model bytes do not live in chain state; Soracloud records keep only registry,
  weight lineage, roots, byte counts, and SoraFS digest metadata in V1.

## Versioning

- `SORA_CONTAINER_MANIFEST_VERSION_V1 = 1`
- `SORA_SERVICE_MANIFEST_VERSION_V1 = 1`
- `SORA_STATE_BINDING_VERSION_V1 = 1`
- `SORA_DEPLOYMENT_BUNDLE_VERSION_V1 = 1`
- `AGENT_APARTMENT_MANIFEST_VERSION_V1 = 1`
- `FHE_PARAM_SET_VERSION_V1 = 1`
- `FHE_EXECUTION_POLICY_VERSION_V1 = 1`
- `FHE_GOVERNANCE_BUNDLE_VERSION_V1 = 1`
- `FHE_JOB_SPEC_VERSION_V1 = 1`
- `DECRYPTION_AUTHORITY_POLICY_VERSION_V1 = 1`
- `DECRYPTION_REQUEST_VERSION_V1 = 1`
- `CIPHERTEXT_QUERY_SPEC_VERSION_V1 = 1`
- `CIPHERTEXT_QUERY_RESPONSE_VERSION_V1 = 1`
- `CIPHERTEXT_QUERY_PROOF_VERSION_V1 = 1`
- `SECRET_ENVELOPE_VERSION_V1 = 1`
- `CIPHERTEXT_STATE_RECORD_VERSION_V1 = 1`

Validation rejects unsupported versions with
`SoracloudManifestError::UnsupportedVersion`.

## Deterministic Validation Rules (V1)

- Container manifest:
  - `bundle_path` and `entrypoint` must be non-empty.
  - Inrou `entrypoint` values are canonical absolute portable-ASCII paths of
    at most 256 bytes and 64 components. Guest-image member paths use the same
    64-component limit below `/inrou/`; CLI publication also rejects missing,
    non-regular, or empty kernel, rootfs, and initrd members before any upload.
  - The Inrou application archive uses one exact ASCII spelling for each
    directory, including directories implied by file paths. For example,
    `App/main` and `app/config` conflict. The bundle writer checks this
    before emitting bytes, and the host checks it before publishing the
    extracted tree. Extraction streams into private staging. Publication
    requires a valid gzip footer, end of input immediately after that member,
    and compliance with both compressed and decoded byte ceilings.
  - Every admitted Inrou guest-image profile must carry one concrete,
    validation-complete `published_artifact` reference. Missing and JSON `null`
    artifact representations are not V1 wire values. Its canonical
    `manifest_digest_hex` is the sole storage-manifest identity; V1 has no
    nullable or duplicate storage-identifier field.
  - CLI source workspaces use a separate unpublished shape whose
    `published_artifact` key is exactly JSON `null`. Publication consumes that
    shape, installs immutable SoraFS references for every guest ISA, refreshes
    the service's container hash, and only then constructs an admitted bundle.
    Runtime hydration never falls back to guest files extracted from the
    service bundle.
  - Inrou V1 `lifecycle.start_grace_secs` and `stop_grace_secs` are each at
    most 600 seconds. Admission rejects larger values; the runtime never clamps
    a signed workload grace period. This ceiling does not apply to non-Inrou
    container manifests.
  - `bundle_path` is at most 4,096 bytes
    (`SORA_ARTIFACT_PATH_MAX_BYTES_V1`), the bound that hosts apply when they
    plan artifact hydration.
  - `healthcheck_path` (if set) is an HTTP path: it starts with `/`, is at most
    512 bytes, and uses only unescaped ASCII URL path characters. Percent
    escapes, queries, fragments and empty, `.` or `..` segments are refused, and
    so is a trailing slash on any path other than `/`.
  - Inrou containers must leave `required_secret_names` empty and must not
    export a config to a file. No host delivers either to a guest. Environment
    exports are supported.
  - `config_exports` may reference only configs declared in
    `required_config_names`.
  - config-export env targets must use canonical environment-variable names
    (`[A-Za-z_][A-Za-z0-9_]*`).
  - Config names, secret names and config-export file targets follow one rule:
    one to four `/`-separated segments of at most 128 bytes each, at most 256
    bytes in total, no empty, `.` or `..` segment, no control character and no
    surrounding whitespace. `a..b` is an ordinary segment.
  - config-export file targets also use only `[A-Za-z0-9._-]` within each
    segment. The runtime preserves each admitted segment exactly.
  - In each of the config names, secret names and export file targets of one
    service, no name may be a parent directory of another. `ui` and `ui/theme`
    conflict because a host stores one as a file and the other below it.
    Admission, each mutation and snapshot restore check the whole set.
  - config exports must not target the same env var or relative file path more
    than once.
- Service manifest:
  - every Inrou lease-volume declaration is materialized separately for each
    replica, including non-root service and confidential volumes; V1 never
    treats one disk image as shared or safe to multi-attach.
  - `placement_targets` is empty outside the Inrou HTTP execution plane. An
    admitted Inrou HTTP bundle requires at least one exact, identity-bound
    validator-account/peer target per desired replica and no more than four;
    validator accounts and peer IDs must each be distinct. Only an unpublished
    source manifest may temporarily leave the list empty.
  - `service_version` must be non-empty.
  - `container.expected_schema_version` must match container schema v1.
  - `rollout.canary_percent` must be `0..=100`. Deterministic IVM services may
    use partial canaries. First-release Inrou HTTP services accept only `0` or
    `100`: host-local lease disks have no authenticated cross-revision state
    migration, and Torii fails closed if hosted deployment state nevertheless
    contains an active canary.
  - `rollout.health_window_secs` limits how far apart unhealthy steps may lie to
    count together. A step later than the window, measured in block time from
    the previous rollout step, starts again at one failure. The window does not
    promote a canary.
  - `artifacts[].artifact_path` is at most 4,096 bytes.
  - `route.path_prefix` and handler route paths follow the `healthcheck_path`
    rule. A public prefix must also be `/api` or below it, where Torii mounts
    the gateway.
  - A deploy is refused while another service with an unexpired lease, or any
    deterministic service, holds the same public host and prefix. Different
    prefixes on one host are separate routes.
  - state binding names must be unique.
- State binding:
  - `key_prefix` must be non-empty and start with `/`.
  - `max_item_bytes <= max_total_bytes`.
  - `ConfidentialState` bindings cannot use plaintext encryption.
- Deployment bundle:
  - `service.container.manifest_hash` must match the canonical encoded
    container manifest hash.
  - `service.container.expected_schema_version` must match the container schema.
  - Mutable state bindings require `container.capabilities.allow_state_writes=true`.
  - Public routes require `container.lifecycle.healthcheck_path`.
  - IVM query and mailbox handlers use authenticated callable argument and
    completed result tables. The runtime prepares the declared context fields
    (`_request_body`, `_request_meta`, `execution_sequence`, `observed_height`)
    as one canonical argument record and prepays its materialization. Unsupported
    fields or fields absent from the invocation context are rejected. Height and
    sequence values retain their full unsigned range in canonical `Int` values.
    Completed responses must match the declared unit, JSON or bytes return type.
    A local decoder or allocation refusal stays unavailable for retry, including
    after guest execution; it never becomes a deterministic mailbox failure.
- Agent apartment manifest:
  - `container.expected_schema_version` must match container schema v1.
  - tool capability names must be non-empty and unique.
  - policy capability names must be unique.
  - spend-limit assets must be non-empty and unique.
  - `max_per_tx_nanos <= max_per_day_nanos` for each spend limit.
  - allowlist network policy must include unique non-empty hosts.
- FHE parameter set:
  - `backend` and `ciphertext_modulus_bits` must be non-empty.
  - each ciphertext modulus bit-size must be within `2..=120`.
  - ciphertext modulus chain order must be non-increasing.
  - `plaintext_modulus_bits` must be smaller than the largest ciphertext modulus.
  - `slot_count <= polynomial_modulus_degree`.
  - `max_multiplicative_depth < ciphertext_modulus_bits.len()`.
  - lifecycle height ordering must be strict:
    `activation < withdraw` when present.
  - lifecycle status requirements:
    - `Proposed` disallows a withdraw height.
    - `Active` requires `activation_height`.
    - `Withdrawn` requires `activation_height` + `withdraw_height`.
  - V1 has no deprecated lifecycle or `deprecation_height` field; governance
    transitions parameter sets directly from `Active` to `Withdrawn`.
- FHE execution policy:
  - `max_plaintext_bytes <= max_ciphertext_bytes`.
  - `max_output_ciphertexts <= max_input_ciphertexts`.
  - Full-bootstrap verifier-key artifacts carry exactly the governed
    BFV-native V1 payload on every build. A normalized Core STARK payload is
    not a second wire format; every build validates the native payload and
    converts it deterministically for internal verification.
  - Bootstrap-capable policies (`max_bootstrap_count > 0`) must use exactly one
    governed mode: `bootstrap_key_zero_refresh_proof_statement_digest` for
    `RefreshOnlyV1`, or a digest-pinned, trusted-reviewer-signed full-bootstrap
    release-audit package for `FullBootstrapV1`. Policies with
    `max_bootstrap_count = 0` must omit both modes.
  - parameter-set binding must match by `(param_set, version)`.
  - `max_multiplication_depth` must not exceed parameter-set depth.
  - policy admission rejects `Proposed` or `Withdrawn` parameter-set lifecycle.
- FHE governance bundle:
  - validates policy + parameter-set compatibility as one deterministic admission payload.
  - immutable policy material is registered under an exact `(service, policy,
    version, material_digest)` reference; rotations are consecutive and
    supersede the prior version, while revocation permanently removes the
    active version.
  - jobs carry only the exact active reference and proof attachments. Parameter
    sets, policies, evaluation keys, refresh transcripts, full-bootstrap
    artifacts, and their admitting transaction hash are resolved from
    authoritative deployment state before statement derivation or execution.
- FHE job spec:
  - `job_id` and `output_state_key` must be non-empty (`output_state_key` starts with `/`).
  - input set must be non-empty and input keys must be unique canonical paths.
  - operation-specific constraints are strict (`Add`/`Multiply` multi-input,
    `RotateLeft`/`Bootstrap` single-input, with mutually exclusive depth/rotation/bootstrap knobs).
  - policy-linked admission enforces:
    - policy/param identifiers and versions match.
    - input count/bytes, depth, rotation, and bootstrap limits are within policy caps.
    - deterministic projected output bytes fit policy ciphertext limits.
  - runtime execution enforces input commitment equality against stored
    ciphertext payload bytes before Add, Multiply, RotateLeft, or Bootstrap.
    `RotateLeft` is slot rotation by `rotation_steps`; `Bootstrap` requires the
    registered bootstrap key for the job's evaluation-key bundle plus a signed
    `bootstrap_key_zero_refresh_proof` attachment whose statement hash matches
    the policy-bound transcript digest over the BFV parameter set, public key,
    evaluation-key bundle digest, refresh-transcript digest, bootstrap
    transcript seed/key id/round capacity, and refresh ciphertexts. Its
    verifier record must be active for the canonical Soracloud STARK circuit.
    `FullBootstrapV1` material and artifacts are admitted by the governance
    lifecycle together with the release-audit package; they are not accepted
    as caller-supplied proof material. Each full-bootstrap output still requires
    its canonical execution proof and an active verifier record for the
    reserved execution circuit.
- Decryption authority policy:
  - `approver_ids` must be non-empty, unique, and strictly lexicographically sorted.
  - `ClientHeld` mode requires exactly one approver, `approver_quorum=1`,
    and `allow_break_glass=false`.
  - `ThresholdService` mode requires at least two approvers and
    `approver_quorum <= approver_ids.len()`.
  - `jurisdiction_tag` must be non-empty and must not contain control characters.
  - `audit_tag` must be non-empty and must not contain control characters.
- Decryption request:
  - `request_id`, `state_key`, and `justification` must be non-empty
    (`state_key` starts with `/`).
  - `jurisdiction_tag` must be non-empty and must not contain control characters.
  - `break_glass_reason` is required when `break_glass=true` and must be omitted when
    `break_glass=false`.
  - policy-linked admission enforces policy-name equality, request TTL not
    exceeding `policy.max_ttl_blocks`, jurisdiction-tag equality, break-glass
    gating, and consent-evidence requirements when
    `policy.require_consent_evidence=true` for non-break-glass requests.
- Ciphertext query spec:
  - `state_key_prefix` must be non-empty and start with `/`.
  - `max_results` is deterministically bounded (`<=256`).
  - metadata projection is explicit (`Minimal` digest-only vs `Standard` key-visible).
- Ciphertext query response:
  - `result_count` must equal serialized row count.
  - `Minimal` projection must not expose `state_key`; `Standard` must expose it.
  - rows must never surface plaintext encryption mode.
  - inclusion proofs (when present) must include non-empty scheme ids and
    `anchor_sequence >= event_sequence`.
- Secret envelope:
  - `key_id`, `nonce`, and `ciphertext` must be non-empty.
  - nonce length is bounded (`<=256` bytes).
  - ciphertext length is bounded (`<=33554432` bytes).
- Ciphertext state record:
  - `state_key` must be non-empty and start with `/`.
  - metadata content type must be non-empty; tags must be unique non-empty strings.
  - `metadata.payload_bytes` must equal `secret.ciphertext.len()`.
  - `metadata.commitment` must equal `secret.commitment`.

## Canonical Fixtures

Canonical JSON fixtures are stored at:

- `fixtures/soracloud/sora_container_manifest_v1.json`
- `fixtures/soracloud/sora_service_manifest_v1.json`
- `fixtures/soracloud/sora_state_binding_v1.json`
- `fixtures/soracloud/sora_deployment_bundle_v1.json`
- `fixtures/soracloud/agent_apartment_manifest_v1.json`
- `fixtures/soracloud/fhe_param_set_v1.json`
- `fixtures/soracloud/fhe_execution_policy_v1.json`
- `fixtures/soracloud/fhe_governance_bundle_v1.json`
- `fixtures/soracloud/fhe_job_spec_v1.json`
- `fixtures/soracloud/decryption_authority_policy_v1.json`
- `fixtures/soracloud/decryption_request_v1.json`
- `fixtures/soracloud/ciphertext_query_spec_v1.json`
- `fixtures/soracloud/ciphertext_query_response_v1.json`
- `fixtures/soracloud/secret_envelope_v1.json`
- `fixtures/soracloud/ciphertext_state_record_v1.json`

Fixture/roundtrip tests:

- `crates/iroha_data_model/tests/soracloud_manifest_fixtures.rs`
