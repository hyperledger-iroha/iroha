# Soracloud CLI and Control Plane

Soracloud v1 ships an authoritative deterministic runtime:

- deterministic services run on `SoraContainerRuntimeV1::Ivm`
- hosted HTTP manifests use `execution_plane = HttpService` with
  `runtime = Inrou`; a node may host them only after explicit PortableVM V1
  enablement and successful runtime qualification

The control plane remains authoritative. Torii serves status and mutation
routes directly from committed world state plus the embedded Soracloud runtime
manager; the CLI does not keep a shadow control-plane mirror.

Soracloud's provenance-bearing mutation bodies use strict request schemas.
They do not contain `authority` or `private_key` fields, and JSON admission
rejects either field before constructing a request object, including inside
app-level nested service bundles. Clients authenticate the HTTP request with
`X-Iroha-Account` plus the canonical signature, timestamp, and nonce headers,
or with `X-Iroha-Witness`. The mutation provenance signer must be one of the
verified request signers. Torii then returns an unsigned instruction skeleton;
account private keys stay in the client wallet.

Upgrade preconditions bind the current service or app revision using manifest
hashes decoded through Norito JSON, including each hash literal's type tag and
checksum. Bare hexadecimal strings and malformed literals fail before artifact
publication or mutation signing.

Aggregate, status, config, secret, health, training, model, host, and agent
GETs use the same exact-network canonical account boundary. The CLI signs the
final method, path, sorted query, and empty body with its configured NetworkId
and local account key before dispatch, does not follow redirects or retry an
ambiguous transport failure, and fails before network I/O when that signer is
unavailable. A listener API token may be sent in addition, but never replaces
the account proof.

Only the exact service discovery and service-revision discovery objects remain
public. Each is a single-object read with a 64 KiB encoded-JSON response cap;
aggregate or sensitive Soracloud state is not part of the public discovery
surface. Uploaded-model registration and status require exact-network account
authentication, and no recipient-discovery or execution route exists in V1.

The current-revision object is read from
`GET /v1/soracloud/services/{service_name}/public-discovery`; an admitted
historical revision uses
`GET /v1/soracloud/services/{service_name}/revisions/{service_version}/public-discovery`.
Its canonical document is available both at
`/sorafs/cid/{content_cid}/index.json` and the advertised CID-host
`https://{content_cid}.sorafs.<route-suffix>/index.json`. Torii reconstructs
those bytes from the committed registry on storage-enabled and
storage-disabled validators and verifies the exact admitted bundle, document
hash, CAR root CID, and `Approved` pin record. Substitution, ambiguity, pending
or retired pins, and malformed authoritative state fail closed. Only an
`index.json` CID with no authoritative Inrou binding may fall through to the
generic embedded store; a storage-disabled validator returns not found.

## Runtime Scope

- Use deterministic IVM services for wallet auth, confidential vault state,
  governance-sensitive mutations, and other replay-safe handlers.
- `HttpService + Inrou` manifests and split-plane apps are shipping surfaces on
  an explicitly enabled host. The default-disabled or unqualified posture
  fails closed without advertising or materializing them.
- Hosted topology uses authoritative longest-prefix routing.
- Readiness requires a successful HTTP response from the declared healthcheck
  path. The supervisor owns the listener while the guest boots. The launch
  environment reports `SORACLOUD_SERVICE_REMAINING_BALANCE` at startup.
  Balance changes alone leave the guest running while its lease remains active.
- Hosted services declare persistent lease-backed storage through
  `lease_volumes`.
- `PersistentRootLeaseVolume` is required for `HttpService + Inrou`, must mount
  at `/`, and is materialized per replica and revision. A new revision boots
  its own signed base. A rollback can reuse that revision's prior root.
- Non-root `ServiceLeaseVolume` and `ConfidentialLeaseVolume` attachments are
  private to a replica and persist across compatible atomic upgrades and
  rollbacks within one lease. Rolling back code preserves newer data writes.
  Applications must support the resulting on-disk schema. A new lease gets
  new disks. Replicas cannot share disks or initiate outbound connections.
  A missing initialization marker alone never permits formatting a data disk.
  The host verifies the image is unwritten, rechecks the descriptor before
  launch and supplies `inrou.mkfs=<filesystem UUID>` on that boot's kernel
  command line. The guest checks this exact disk authorization before
  formatting, even if the root retains its original setup script. An existing
  filesystem must match its expected UUID before the daemon can restore a
  missing marker after a healthy boot.
  Shared authoritative writes can use client-submitted IVM transactions.
  Confidential volumes require application-encrypted or FHE payloads. The
  local ext4 disk itself provides no secrecy from the host operator.
- A placed Inrou replica is pinned to its exact validator, peer, guest ISA, and
  placement incarnation for the whole economic lease. Loss of host eligibility
  marks that assignment unavailable and stops it; V1 never moves the replica or
  its disks in-lease, and only the exact original host may reactivate it.
  Before an upgrade or rollback, Core checks every reserved slot against the
  proposed revision, including host freshness, trusted guest, physical CPU,
  memory, disk and the remaining per-slot egress allowance. A missing host
  blocks the switch. Lower resource requirements or additional quota can
  restore a previously unavailable slot on the original host.
- The daemon rechecks authority after fetching artifacts and before publishing
  health. An unrelated block can reuse verified artifacts. A changed launch
  target forces replanning, with quarantine after three unsuccessful passes.
  A healthy report requires an owned running worker and the matching open
  usage reporter. Disk handoff waits for confirmed shutdown of the old worker.
- At runtime, each mounted volume is exposed as:
  - `SORACLOUD_LEASE_VOLUME_<NAME>_DIR`
  - `SORACLOUD_LEASE_VOLUME_<NAME>_MOUNT_PATH`
- Config and secret materialization is still authoritative. Deploy, upgrade,
  and rollback fail closed when required config/secret bindings are missing or
  inconsistent with the active manifests.
- Runtime health-report cooldown histories expire with their cooldown window
  and have a hard process-wide entry bound. Identity churn cannot grow the
  tracker without limit; a full live window fails closed until an entry
  expires.
- The current local workflow validates both planes together with
  `iroha soracloud app plan`, resolves manifest-adjacent workspace
  scripts with `iroha soracloud app dev` and
  `iroha soracloud app build`, and verifies deterministic vault
  builds with `verify-build.sh`. This is a dev shim for the deterministic
  plane, not a full embedded IVM runtime.

## Runtime Provenance Signature Framing

Inrou host advertisements and withdrawals use one canonical V1 signature
preimage. It is the canonical Norito tuple
`(domain_tag_bytes, version, purpose_wire_id, canonical_payload_bytes)`, where
the fixed domain is `iroha:soracloud:runtime-provenance:v1\0`, the version is
`1`, and the immutable purpose ids are `1` for Inrou host advertisement and `2`
for Inrou host withdrawal. The byte fields are length-delimited by Norito.

External signing adapters receive the expected purpose and framed preimage as
separate inputs and must reject any disagreement before signing. Ledger
admission independently rebuilds the operation-specific framed preimage, so a
raw semantic-payload signature or a signature from the other runtime purpose
fails verification.

## Vanity Alias Access Modes

- Soracloud deploys keep the registered vanity host stable. Releasing a new
  revision updates Soracloud route state, not per-release DNS records or
  per-service nginx host lists.
- The canonical runtime origin is always the registered alias itself, for
  example:
  - `https://docs.sora/`
  - `https://solswap-indexer.sora/api/indexer/v1/health`
- For clients that cannot resolve SoraDNS names directly yet, Taira exposes the
  owned Mon browser gateway:
  - `https://docs.sora.mon.taira.sora.net/`
  - `https://solswap-indexer.sora.mon.taira.sora.net/api/indexer/v1/health`
- Path-encoded aliases under `taira.sora.org` are rejected. App manifests,
  frontend env vars, and release notes point at the vanity host itself; public
  browser examples use the Mon gateway when native SoraDNS is unavailable.

## Offline Scaffolding Commands

- `iroha soracloud service init`
  - scaffolds one service pair:
    - `container_manifest.json`
    - `service_manifest.json`
  - templates now include:
    - `baseline`
    - `http-service`
    - `site`
    - `webapp`
    - `pii-app`
    - `hayahi-app`
- `iroha soracloud app init`
  - scaffolds an app manifest plus one or more service pairs
  - templates now include:
    - `single-api`
    - `split-app`
  - `single-api` produces a root-bound frontend plus one deterministic API
    service under `/api`
  - `split-app` produces a SoraFS frontend plus one hosted live API and one
    deterministic vault API
- `iroha soracloud app plan`
  - validates every service referenced by an app manifest locally
  - prints the mixed-plane runtime split:
    - hosted `/api/v1/*` ownership for `HttpService + Inrou`
    - deterministic handler ownership for `/api/auth*` and `/api/v1/user*`
    - ordered mailbox updates on those paths are reserved. Torii returns
      HTTP 501 with `ordered_mailbox_disabled` until Core can re-execute them.
      A local vault shim or hosted service health probe cannot verify a write.
  - prints the frontend CID gateway URL template when `publish_mode = CidOnly`
  - prints the root `manifest_path`, root `hostname`, then each service's
    resolved `container_manifest_path` and `service_manifest_path` for
    service-scoped Soracloud commands
  - prints each child service `workspace_dir` plus discovered child scripts such
    as `dev.sh`, `build.sh`, and `verify-build.sh` when present
  - reports the manifest-adjacent root script paths for `dev.sh`,
    `build-and-sync.sh`, `doctor.sh`, and `release.sh`
- `iroha soracloud app dev`
  - resolves `dev.sh` adjacent to the app manifest
  - `--dry-run` prints the resolved working directory, script path, mixed-plane
    summary, the same root app identity fields that `app plan` reports,
    and the same child service plus route plan
  - without `--dry-run`, executes the local app entrypoint in place
- `iroha soracloud app build`
  - resolves `build-and-sync.sh` adjacent to the app manifest
  - `--dry-run` prints the resolved working directory, script path, mixed-plane
    summary, the same root app identity fields that `app plan` reports,
    and the same child service plus route plan
  - without `--dry-run`, executes the root rebuild + manifest-sync entrypoint in place
- `iroha soracloud app doctor`
  - validates the split-app release contract locally without Torii
  - fail-closes on CID-only frontend publication, same-origin `/api`, mixed
    hosted-live plus deterministic-vault planes, lease-backed live storage,
    vault-only auth/user bindings, and cross-service route collisions
  - runs directly as a non-mutating local check; the generated `doctor.sh`
    rebuilds the workspace before invoking it
- `iroha soracloud app simulate`
  - projects manifest synchronization and artifact publication locally
  - does not run build scripts, publish artifacts, query Torii, or submit a
    transaction
- `iroha soracloud app release`
  - is the sole first-release app mutation command and requires `--torii-url`
  - `--dry-run` resolves the build and release plan only; its report remains
    blocked because nothing was built, published, submitted, reconciled, or
    live-verified
  - without `--dry-run`, runs the manifest-adjacent build-and-sync entrypoint,
    runs the local doctor, publishes immutable artifacts, signs and submits one
    deploy mutation, reconciles authoritative status, and verifies exact live
    route/health responses
- `iroha soracloud service sync-manifests`
  - recomputes `container.bundle_hash`, the service-side referenced container
    hash, and matching schema versions after local edits
  - supports:
    - one service pair via `--container`, `--service`, and optional
      `--bundle-file`
    - every service in an app manifest via `--app-manifest`
- `iroha soracloud service plan`
  - validates one service pair locally
  - prints the service execution plane, runtime, route ownership, handler routes,
    and manifest-adjacent root script paths
- `iroha soracloud service dev`
  - resolves `dev.sh` adjacent to one container/service manifest pair
  - `--dry-run` prints the resolved working directory, script path, and the
    same service plan that `plan` reports, including routes, counts, and
    workspace scripts
  - without `--dry-run`, executes the local service entrypoint in place
- `iroha soracloud service build`
  - resolves `build-and-sync.sh` adjacent to one container/service manifest pair
  - `--dry-run` prints the resolved working directory, script path, and the
    same service plan that `plan` reports, including routes, counts, and
    workspace scripts
  - without `--dry-run`, executes the root rebuild + manifest-sync entrypoint in place
- `iroha soracloud service deploy-workspace`
  - resolves `deploy.sh` adjacent to one container/service manifest pair
  - requires `--sorafs-retention-epoch` and forwards that exact value as
    `SORAFS_RETENTION_EPOCH` together with `TORII_URL` and optional `API_TOKEN`
    into the generated root script
  - `--dry-run` prints the resolved working directory, script path, and the
    same service plan that `plan` reports, including routes, counts, and
    workspace scripts
- `iroha soracloud service upgrade-workspace`
  - resolves `upgrade.sh` adjacent to one container/service manifest pair
  - requires `--sorafs-retention-epoch` and forwards that exact value as
    `SORAFS_RETENTION_EPOCH` together with `TORII_URL` and optional `API_TOKEN`
    into the generated root script
  - `--dry-run` prints the resolved working directory, script path, and the
    same service plan that `plan` reports, including routes, counts, and
    workspace scripts

Both workspace commands forward absolute `--inrou-host-receipt` paths or a
single `--inrou-preseed-receipt` and the optional `--receipt-out` unchanged to
the generated script. The direct mutation validates the evidence.

## Network-Backed Commands

All service deploy, upgrade, rollback, rollout, status, config, secret, HF
lease, training-job, model registry/status, app release, and app status
commands are Torii-backed and require `--torii-url`.

Every `HttpService + Inrou` publication qualifies the exact artifacts before
the online mutation. The roster contains three or four distinct validator
accounts and peer IDs, enough for the sum of the requested Inrou replica counts
and the SoraFS pin minimum. All stores use the same configured capacity.

Online preseed keeps qualified validators running during artifact distribution.
The subsequent Inrou service upgrade still replaces all replicas atomically.
The CLI checks `rollout.max_unavailable_replicas >= replicas` before publishing
any upgrade artifacts. Initial deployment permits a stricter budget.

For rolling preseed, keep the publisher key on the build machine. Use
`iroha soracloud service preseed` or `iroha soracloud app preseed` with the
usual workspace inputs and retention epoch, repeated
`--inrou-preseed-placement VALIDATOR,PEER`, the common
`--inrou-preseed-max-capacity-bytes`, and `--receipt-out /absolute/fresh-directory`.
The publisher signs the network ID, complete roster, capacity and ordered
artifact inventory. The output status is `awaiting_host_receipts`. Transfer
the directory, including `plan.json` and the numbered payloads and manifests,
to each operator with owner-only custody.

On each selected host, use its validator account and the same network ID.
Run `iroha soracloud service preseed-host` for either
kind of plan. Supply `--plan /absolute/directory/plan.json`, an independently
trusted `--publisher PUBLIC_KEY`, one `--inrou-preseed-target VALIDATOR,PEER,PATH`,
the configured `--inrou-preseed-max-capacity-bytes` and an absolute
owner-only `--receipt-out` file. Select one mode per host.

- **Online** — Set `live_preseed = true` under `[soracloud_runtime.inrou]`
  before starting a qualified Unix host. The default is false. Run
  `preseed-host --online` as the daemon user. The canonical store root must
  have mode 0700 and fit the local Unix socket path limit. The daemon keeps
  its store lock throughout. The CLI allows 10 seconds by default for connect
  and transfer. Set `--timeout-secs` between 1 and 3600 for larger uploads.
- **Offline** — For initial bootstrap or an unavailable listener, stop one
  selected validator, supply `--inrou-preseed-helper` and
  `--inrou-preseed-helper-sha256`, then restart it. Wait for its active
  advertisement and consensus recovery before stopping the next validator.
  An online failure never invokes the offline helper.

The online listener serves one connection at a time on
`.inrou-preseed-v1.sock` (0600) inside a qualified, provider-disabled store.
A fenced host cannot accept uploads. Both ends verify the effective user.
The CLI verifies the publisher plan locally. It signs a fresh challenge,
network, exact destination, capacity, artifact hashes and logical CAR file
order with the validator key. The daemon checks this signature within
30 seconds and grants at most one hour for the whole session. No key or
source filename crosses the socket. Control messages use canonical Norito
JSON with a big-endian u32 length and a 1 MiB limit. Each binary manifest
frame precedes exactly the declared payload bytes.

The daemon requires staging space for every payload and storage space for
each new manifest. It checks the complete batch and EOF before ingest,
rereads the durable qualification, and publishes a new immutable hydration
view before replying. Existing readers keep their view. A storage failure
can leave unqualified content. A timeout or lost reply can leave a durable
qualification. Repeat the exact plan to verify and finish either case.

Online and offline receipts can be combined for one plan. Return only the
signed host receipt to the publisher. It binds the plan,
validator, peer and digest of the local session without exposing the store
path. The receipt attests to ingestion at that time. Ongoing availability
still depends on the host.

For offline bootstrap with all stores on one machine, supply repeated
`--inrou-preseed-target VALIDATOR,PEER,PATH` and the hash-bound helper
directly to `service preseed` or `app preseed`. Use an absolute receipt file.
This locks all selected stores together. Canonical roots must be distinct
and non-overlapping. Both offline modes execute an owner-private copy of the
helper. It ingests and verifies the exact bundle, every guest ISA and any
public discovery document, then installs immutable store-local evidence.
The CLI requires the exact ready receipt, EOF release acknowledgment and
successful child exit before exporting ingest evidence. Verify-only sessions
cannot replace missing content or qualify a release.

Each store retains at most 4096 qualifications. Both transports reject a
4097th qualification on every target before ingesting any artifact. Capacity
or peer rotation requires a new exact qualification for the current local
validator, peer, and configured capacity. Before the retained bound is
reached, rotate one validator at a time to a fresh canonical store root and
offline-preseed every still-reachable release into that root; restart it and
wait for its active-host advertisement before stopping the next validator.
The daemon treats old-capacity and old-peer receipts as immutable history and
never deletes qualification evidence itself.

After all selected validators are running, pass one `--inrou-host-receipt PATH`
per planned host to online deploy, upgrade or app release. The CLI verifies the
publisher and every validator signature, rejects mixed plans or duplicate
identities and requires exact roster coverage. For a simultaneous local
session use one `--inrou-preseed-receipt PATH` instead. Online commands
never open target stores. They rebuild byte-identical artifacts with the
same retention epoch and signing identity and require any source placement
set to match the qualified targets exactly. Immediately before pinning and
again before mutation, the CLI rereads every receipt and checks the exact
validator/peer bindings against Torii's active Inrou hosts. At both checks the
CLI accounts for existing reservations, competing unfilled services and other
replicas in the same app. It checks guest trust and resources including VMM
overhead and replica-private volumes. Upgrades also check immutable terms and
the projected lease allowance. Pin registration remains idempotent and the
control-plane mutation is last. A snapshot cannot reserve future capacity.
If capacity changes after pinning, those pins may remain without a deployment.

The status fields `inrou_requirements` and `inrou_placement` describe the
current revision's scheduling inputs and unexpired reservations, respectively.
The CLI requires a common committed height for all Inrou scheduling inputs
and projects both placement and upgrade terms at the next block. A lease
expiring at that height releases its assigned slots and stops competing for
new ones. Its service name stays occupied and an upgrade cannot extend the
lapsed lease. Until expiry, unavailable, suspended and exhausted reservations
still count against capacity. Torii omits `inrou_placement` when no slots are
reserved. Only `inrou_readiness` reports whether the revision can serve.

- `iroha soracloud service deploy`
  - validates a single `SoraDeploymentBundleV1` locally and submits it to
    `POST /v1/soracloud/deploy`
  - returns the same local route and workspace-script projection that
    `plan` reports, plus the live mutation response
- `iroha soracloud service upgrade`
  - validates and submits one upgraded bundle to
    `POST /v1/soracloud/upgrade`
  - returns the same local route and workspace-script projection that
    `plan` reports, plus the live mutation response
- `iroha soracloud app release`
  - composes the manifest-adjacent build-and-sync path, local doctor, immutable
    artifact publication, and one canonical deploy submission
  - is the first-release app mutation path for single-service and split apps
  - returns the same root app `manifest_path`, root `workspace_dir`, root
    `workspace_scripts`, root `hostname`, the frontend publish projection, the
    top-level app `routes` split, one manifest-derived service entry per app
    service, authoritative status, and exact live-verification results
  - retains the submission receipt and exits unsuccessfully if Torii reports
    a different app manifest (`revision_unconfirmed`) or the committed app
    still lacks healthy replicas (`committed_pending_readiness`). Inspect
    `app status` before retrying. Live route checks run only after the
    committed app and all Inrou revisions match and report ready.
- `iroha soracloud wait --receipt /private/release.json --torii-url URL --timeout-secs 120`
  - For an Inrou `service deploy`, `service upgrade`, or `app release`, add
    `--receipt-out /private/release.json` to the original command. Use a new
    absolute file in an existing owner-only directory. The CLI saves the
    publisher-signed network, transaction and expected revisions after commit
    and before the first follow-up status read.
  - With the same network, authority and signing key, `wait` issues only
    authenticated status GETs. It retries absent or stale snapshots until
    the app manifest (if present) and every Inrou version, manifest hash,
    process generation and replica count match the receipt and every desired
    replica reports healthy. It performs no live route probe.
  - One deadline covers all polls (default 120 seconds, range 1–3600).
    On timeout the CLI prints the transaction and last observations with
    missing replica counts, returns nonzero and leaves the receipt available
    for another `wait`. Counts remain unknown for unconfirmed revisions.
    Malformed status and authentication failures stop the command.
- `iroha soracloud service status`
  - accepts `--service-name` directly or resolves the filter from
    `--container` plus `--service`
  - queries authoritative service state from `GET /v1/soracloud/status`
  - projects typed `schema_version`, service counts, and service summaries while
    preserving the raw Torii payload
  - reports `inrou_readiness` for the current Inrou revision. The CLI checks
    its service version, both manifest hashes, process generation and replica
    count. `ready` requires a healthy runtime report for every desired replica.
    Direct deploy and upgrade return `response.deployment_status` as
    `revision_unconfirmed`, `committed_pending_readiness`, or `ready`.
  - when driven by `--container` plus `--service`, also keeps the same local
    route and workspace-script projection that `plan` reports
- `iroha soracloud service config-*` and `iroha soracloud service secret-*`
  - accept `--service-name` directly or resolve the owning service from
    `--container` plus `--service`
  - keep service-scoped material operations aligned with manifest workspaces
  - when driven by `--container` plus `--service`, attach the same local
    `service_plan` projection that `plan` reports
- `iroha soracloud service rollback` and `iroha soracloud service rollout`
  - accept `--service-name` directly or resolve the target service from
    `--container` plus `--service`
  - require rollback callers to select an already-admitted revision with
    `--target-version`; no revision is inferred from audit history
  - keep rollback and rollout control aligned with manifest workspaces
  - when driven by `--container` plus `--service`, attach the same local
    `service_plan` projection that `plan` reports
- `iroha soracloud hf join`, `hf-status`, `hf-lease-renew`, and `hf-lease-leave`
  - accept `--service-name` directly or resolve the bound service from
    `--container` plus `--service` when a service name applies
  - keep HF shared-lease membership aligned with manifest workspaces
  - HF lease/source records are metadata-only in V1: no service or apartment
    runtime is generated, and no inference handler, inference tool, peer
    inference proxy, or `agent autonomy-run` command is exposed
  - the authoritative HF source status is `Admitted`; V1 does not advertise
    inert metadata as inference-ready
  - when driven by `--container` plus `--service`, attach the same local
    `service_plan` projection that `plan` reports
- `iroha soracloud model training-job-*`
  - accept `--service-name` directly or resolve the owning service from
    `--container` plus `--service`
  - keep training-job control aligned with manifest workspaces
  - when driven by `--container` plus `--service`, attach the same local
    `service_plan` projection that `plan` reports
- `iroha soracloud model artifact-*`, `model-weight-*`,
  `model-upload-register`, and `model-upload-status`
  - accept `--service-name` directly or resolve the owning service from
    `--container` plus `--service` when a service name applies
  - keep model registry and uploaded-model status control aligned with
    manifest workspaces
  - when driven by `--container` plus `--service`, attach the same local
    `service_plan` projection that `plan` reports
- `iroha soracloud app status`
  - keeps one status entry per service declared in one app manifest
  - projects the root app `manifest_path`, root `workspace_dir`, root
    `workspace_scripts`, root `hostname`, the top-level app `routes` split, the
    frontend publish mode, and the expected CID-gateway or root-binding URL
    when a static site is configured
  - projects child manifest paths, `workspace_dir`, plane/runtime, route
    ownership, and the matched Torii control-plane status when present
  - keeps missing manifest services visible instead of dropping them from the
    app-scoped output
  - marks the report blocked while an Inrou service is absent, its revision
    differs from the committed app, or any of its replicas lacks a matching
    healthy report. The local `app doctor` only checks workspace inputs.

## Hosted Service Lease Volumes

Hosted HTTP services can persist replica-local mutable state without inventing
their own local directory contract. Every declared volume is materialized as a
different disk for each replica, even when the declaration belongs to the
service revision. Lease volumes are not a cross-replica coordination channel.

Example manifest shape:

```json
{
  "lease_volumes": [
    { "volume_name": "root_disk", "mount_path": "/" },
    { "volume_name": "shared_cache", "mount_path": "/var/lib/soracloud/volumes/shared_cache" },
    { "volume_name": "search_sessions", "mount_path": "/var/lib/soracloud/volumes/search_sessions" },
    { "volume_name": "collector_state", "mount_path": "/var/lib/soracloud/volumes/collector_state" },
    { "volume_name": "runtime_cache", "mount_path": "/var/lib/soracloud/volumes/runtime_cache" }
  ]
}
```

For the example above, the service receives:

- `SORACLOUD_LEASE_VOLUME_ROOT_DISK_DIR`
- `SORACLOUD_LEASE_VOLUME_ROOT_DISK_MOUNT_PATH`
- `SORACLOUD_LEASE_VOLUME_SHARED_CACHE_DIR`
- `SORACLOUD_LEASE_VOLUME_SHARED_CACHE_MOUNT_PATH`
- `SORACLOUD_LEASE_VOLUME_SEARCH_SESSIONS_DIR`
- `SORACLOUD_LEASE_VOLUME_SEARCH_SESSIONS_MOUNT_PATH`
- `SORACLOUD_LEASE_VOLUME_COLLECTOR_STATE_DIR`
- `SORACLOUD_LEASE_VOLUME_COLLECTOR_STATE_MOUNT_PATH`
- `SORACLOUD_LEASE_VOLUME_RUNTIME_CACHE_DIR`
- `SORACLOUD_LEASE_VOLUME_RUNTIME_CACHE_MOUNT_PATH`

The `_DIR` value is the materialized runtime path. The `_MOUNT_PATH` value is
the admission-validated guest mount path. `PersistentRootLeaseVolume` alone
uses `/`. Every other volume name must be one portable ASCII path component
and mounts at exactly `/var/lib/soracloud/volumes/<volume_name>`; the subtree
root, nested paths, and service, materialization, or system paths are rejected.
Admission accepts at most 32 non-root volumes, exactly matching the V1 launcher
device-slot budget.

## Inrou Smoke

Inrou V1 has one runtime backend: one Linux KVM `PortableVm`. Backend,
accelerator, concurrency, and supplementary-group configuration selectors are
retired; an enabled host intrinsically runs at most one VM and
derives its sole supplementary gid from the validated `/dev/kvm` device.
`backends` and `max_concurrent_vms` are unknown Inrou configuration keys.
Firecracker and TCG labels are configuration and wire-schema errors; no mixed
backend smoke mode is exposed. `inrou.enabled` remains false by default.
Explicit enablement selects only PortableVM V1, and the manager advertises or
hosts nothing until its exact production preflight succeeds. Enablement requires
one exact operator-approved, operator-preseeded guest artifact. Its immutable
materialization has a separate non-zero byte bound, defaulting to 4 GiB with a
16 GiB production ceiling; it is not charged to the hosted workload's writable
storage budget. Taira uses a 1600 MiB guest-stage bound for its normalized
1536 MiB rootfs plus the pinned kernel and initrd. Its canonical writable
allowance covers a 1536 MiB root lease, a 16 MiB temporary filesystem and
64 MiB of replica-private application data, or 1616 MiB total per replica.
These values come from `iroha_config::parameters::defaults::taira`.

Normal startup checks the local preseed and KVM probe before consensus. A
failed hosting prerequisite fences Inrou until restart. On Linux the
validator can continue only after the supervisor locks the configured slot,
proves no worker cgroup remains and confirms the dedicated identity is vacant.
The runtime requests host withdrawal and placement reconciliation and withholds
local replicas even while stale assignments remain committed. Invalid runtime
configuration, uncertain worker custody and failed signer qualification still
prevent normal startup. Hosting on Linux still requires a root supervisor.
If the guest preseed passes but the assigned application fails preseed
verification during initial reconciliation, startup verifies worker absence,
fences hosting and retries once without local Inrou workloads. Independent
IVM failures still abort startup. A fenced host recovers unreported usage
from its durable counters and submits a terminal report only after the exact
on-chain assignment loses eligibility, even if the service version is unchanged.

When an Inrou application bundle is already cached, the runtime checks its
length against the cache budget and the current operator-preseed manifests.
It computes the Iroha artifact hash and the SoraFS BLAKE3 payload digest from
the same bytes, verifies that the open file and its name still identify the
original file, and rechecks the matching manifest in the operator's store.
Taira plans the declared guest-image files with the SoraFS streaming chunker.
Chunk boundaries restart at each file, while the payload digest covers the
files in canonical order. The planner checks the exact payload length and
Taira rechecks the retained directory members before accepting the plan.
For the guest-image directory, Taira staging and verification compute the
proof-of-retrievability root incrementally. They keep one pending subtree hash
per Merkle level and check the directory source after consuming its exact length.

Persisted V1 runtime state is exact rather than migratory. The top-level
snapshot and every nested mailbox, artifact, lease-volume, apartment, HF-source,
hosted-HTTP aggregate, and hosted-HTTP replica record reject unknown or missing
keys. Nullable handler, error, listen, and pid values must be present as
explicit JSON `null`; no decoder default or predecessor layout is inferred.

The mandatory launcher reserves its configured uid/gid exclusively for the
supervised QEMU process. The uid and primary gid must be one equal canonical
slot pair: `70000` through `70003`; slot `i` deterministically requires the
locked local account and primary group name `iroha-inrou-i`. Provision all four
slots for a same-host four-validator Taira qualification. A single-validator
public host uses slot 0 (`iroha-inrou-0`, uid/gid `70000`). Each identity has password fields `x`, home
`/nonexistent`, a trusted literal nologin/false shell, locked shadow/gshadow
passwords, and no extra group membership or administrator entry. The host must use exactly
`passwd: files` and `group: files` in root-custodied `/etc/nsswitch.conf`;
SSS, systemd, LDAP, compat, and other identity sources are rejected. The
decimal identity names, duplicate records, and another account's use of the
primary gid are rejected. `subid`, when declared, must also use only `files`;
local `/etc/subuid` and `/etc/subgid` must not assign a range to the selected service
identity/numeric spelling or cover the child uid or any configured gid.
The runtime refuses disk
delegation while any process uses that uid or carries the primary gid as a
real, effective, saved, filesystem, or supplementary group.
The validated identity retains exactly the direct root-owned `/dev/kvm` device
group, and only when that character device is the
Linux KVM misc device (major 10, minor 232) with group read/write access and no
world access. Pinned bubblewrap and setpriv launch QEMU behind a token barrier
in private mount, network, IPC, UTS, PID, and cgroup namespaces. The
authenticated minimal root contains only the fixed QEMU runtime closure,
`/dev/kvm`, exact read-only inputs, exact writable disks, private proc/tmp/dev
state, anonymous QMP, and bounded stderr; it exposes no host `/run`, broad
`/sys`, Unix socket, or unrelated descriptor.
Reclaiming a writable disk requires an exclusive Linux write lease through
inode/custody revalidation; unsupported filesystems fail closed.

PortableVM also requires root-owned, non-writable `iptables` for a
defense-in-depth owner rule on the supervisor's public loopback listener. The
QEMU namespace has only loopback and no external interface. Each bounded bridge
session opens one socket through an attested network-namespace descriptor to
one concrete loopback backend, then re-attests the namespaces, minimal root,
cgroup membership, and endpoint before traffic. QMP and the broker receive no
traffic before attestation. Pre-existing firewall ownership state fails closed
for explicit operator cleanup.

The bridge durably charges response bytes, including HTTP health probes, before
writing them. A reporter can have at most 1 GiB outstanding above its
committed checkpoint. The host also caps this window by its unused
[fixed share of the reporting epoch](manifest_schemas.md#hosted-service-reporting-epochs).
The allocation reserves runtime and storage to expiry. Hosts reading
different committed heights cannot borrow each other's traffic allowance.
Each slot shares its window across open sessions and replacement revisions on
the same host. The host subtracts the uncommitted bytes of every stopped local
reporter for that service, lease, epoch and slot, including after restart.
Submitting a terminal report does not free the bytes until it commits.
With no capacity left for the initial health response the host defers launch.
A reservation beyond the current window closes the session before it
can write the reserved bytes. Only a new committed checkpoint or higher
authorized quota can restore capacity. The daemon retains each admitted reporter's
local counter through revision changes until its lease or reporting epoch
retires. This lets rollback reopen the exact finalized counter. When an
upgrade occurs during downtime, the checked host submits any outstanding
terminal report for its former revision before discarding that counter.
An exhausted slot cannot serve traffic or count toward readiness. A different
custodian cannot open a checkpoint while a prior owner's checkpoint remains
open. The quota is an upper bound on accepted reports and metered bridge
traffic. It does not independently attest a host's traffic measurements.
Guest-initiated external networking remains disabled.

The dedicated cgroup-v2 subtree applies exact CPU, memory, swap, pids, and I/O
limits including bounded QEMU overhead. Its launch barrier verifies a private
token and exact procfs/cgroup membership before exec. Startup, QMP, bridge,
shutdown, and cleanup all use bounded deadlines.

The portable smoke checks guest preparation, root disk custody and reuse of
lease disks. It then requests the ignored guest boot and HTTP health test.
All four tests live in `irohad_lib`. The runner requires a passing result
for each exact test name.

**Guest boot remains blocked.** The Rust test harness cannot arm the
first-instruction self-exec dispatcher required by the Linux supervisor.
Only the root-custodied stock `iroha3d` or `iroha3d_taira` can do that.
The full profile must stay unsuccessful until a stock daemon demonstrates
the guest boot, health response, resource limits and worker shutdown.
For a separate diagnostic on an existing disposable four-validator Taira
devnet, `python3 scripts/taira_devnet.py check` revalidates the retained
restart record and current routed guest identities.

Preparation requires Python and e2fsprogs. The preparer checks Debian's HTTPS
`SHA512SUMS` against the repository pin for the selected architecture and
verifies the SHA-512 of a private archive copy before opening it. It extracts
the raw disk in one forward pass, leaving full zero chunks as holes, and
publishes it after checking the tar terminator and reaching the XZ footer.
Before copying the root partition, it checks the primary GPT header and entry
array CRC32 values, disk bounds, and partition overlap. The partition copy and
the working copy used by e2fsprogs also leave all-zero chunks unallocated on
filesystems that support sparse files.

```bash
eval "$(python3 scripts/ci/prepare_inrou_portable_guest_assets.py --print-env)"
cargo xtask soracloud-inrou-smoke portable
```

The smoke-only `IROHA_INROU_PORTABLE_KERNEL_IMAGE`,
`IROHA_INROU_PORTABLE_ROOTFS_IMAGE`, and optional
`IROHA_INROU_PORTABLE_INITRD_IMAGE` variables supply local guest assets; they
do not select shipping behavior. Shipping enablement comes only from the exact
`soracloud_runtime.inrou` configuration.

PortableVm atomically copies the verified base image into a standalone mutable
raw root disk. Its authenticated replica-and-base-image binding is persisted
before the copy, so interruption cannot strand an unbound published root disk.
On first launch the copy reads the admitted base length and checks for EOF.
All-zero chunks can occupy holes in the new disk. Its logical length still
counts in full against the lease. The runtime syncs the validated staging
file before renaming it into place and then syncs the parent directory.
The sandbox never needs the host base-image path, and startup never gives root
`qemu-img` a guest-mutated root image to parse. Each root remains bound to the
signed revision, bundle and guest image. A non-root disk's sidecar and ext4
UUID bind the service, lease start, replica, placement incarnation, validator,
peer, guest ISA, volume name, kind, path, capacity, storage class, generation
and filesystem. The supervisor refuses to launch over a service's existing
revision-private `revisions` directory. Preserve those files for explicit
operator recovery. The runtime cannot reconcile divergent revision data.

For new data disks the supervisor syncs a sparse file of the exact declared
size and atomically publishes `lease.raw` beside the pending binding. During
initialization the guest probes the device with `blkid -p`. It accepts an
existing filesystem only with the expected ext4 type and UUID and runs
`mkfs.ext4` only on probe status 2 while initialization is pending. Once
initialized, the guest always requires the exact filesystem identity.

PID 1 owns one mandatory hardened `.mount` unit per volume; preparation never
mounts storage and has no `CAP_SYS_ADMIN`. A bound oneshot attester verifies the
exact device, target, filesystem, UUID, options, owner, mode, and a fresh
create/fsync/remove probe before the tenant unit may start.
Missing or lost mounts stop the tenant unit, and a separate initialized marker
is committed only after the mounted guest has passed its health check. Every
signature, sidecar, disk size, or generation mismatch fails closed without
destructive reinitialization. Tenant stdout/stderr and the QEMU serial console
are disabled, core dumps are prohibited, and undeclared service scratch state
is a private tmpfs; persistent state must use declared lease volumes. The
NoCloud seed and application archive remain separate read-only devices.

Inrou V1 accepts only `Isolated` networking. `Open` and `Allowlist` are
rejected until kernel-owned counters can meter every guest byte; no unmetered
QEMU `guestfwd` path is built.

### Readiness checks

`scripts/ci/run_soracloud_production_readiness.sh --profile focused`
requires a passing test for every requested filter in every selected
Cargo target. A missing or wholly ignored selection fails the gate.
The runner builds `sorafs-node` from the locked workspace, takes its exact
executable path from Cargo and explicitly runs the CLI preseed interoperability
test against it. The full and load profiles require real network startup
for their four-peer tests. A sandbox socket restriction fails those tests.
Local runs build the locked `iroha3d` and `iroha` programs and use the
paths Cargo reported. If release inputs are present, the network resolver
authenticates the selected programs and rejects incomplete release inputs.
On non-Linux systems the full profile records guest boot as blocked before
requesting any guest downloads.

The focused worker checks include the following regressions.

- `inrou_v1_hosted_capacity_is_an_unconditional_runtime_fact`
- `inrou_failed_preflight_fences_still_assigned_host_and_submits_withdrawal`
- `inrou_lease_storage_refuses_to_shadow_revision_private_disks`
- `ensure_inrou_portable_lease_disks_create_reusable_raw_images`
- `hosted_http_readiness_requires_guest_health_even_with_a_live_listener`
- `inrou_bridge_caps_unconfirmed_egress_across_restart_until_commit`
- `durable_inrou_egress_restart_finalizes_a_replaced_revision_with_its_last_precharge`
- `build_inrou_user_data_never_formats_existing_portable_block_mounts`
- `ensure_inrou_portable_root_disk_is_a_standalone_authenticated_copy`

Linux additionally runs the following isolation checks. Other hosts report
this step as skipped. Native Linux/AArch64 KVM qualification and a live
four-replica canary require separate evidence.

- `inrou_stock_self_exec_custody_predicate_is_exact`
- `inrou_external_test_wrapper_cannot_arm_stock_self_exec`
- `bubblewrap_surface_unshares_every_mandatory_namespace`
- `private_network_table_accepts_only_loopback`
- `launch_barrier_refuses_release_before_child_spawn`
- `anonymous_launch_barrier_requires_exact_gate_and_ack_tokens`
- `inrou_owner_firewall_setup_drains_preexisting_public_connections`

## Hosted-Service Workflow

The `http-service` scaffold describes one hosted HTTP service without an app
manifest wrapper. Non-dry-run deploy and upgrade require a validator whose
exact PortableVM V1 configuration and host preflight are qualified.

Build and refresh the single service pair:

```bash
cd .soracloud-live
iroha soracloud service plan --container ./container_manifest.json --service ./service_manifest.json
./build-and-sync.sh
iroha soracloud service build --container ./container_manifest.json --service ./service_manifest.json --dry-run
```

Run the local hosted-service dev entrypoint:

```bash
cd .soracloud-live
iroha soracloud service plan --container ./container_manifest.json --service ./service_manifest.json
./dev.sh
iroha soracloud service dev --container ./container_manifest.json --service ./service_manifest.json --dry-run
```

Run generated hosted `deploy.sh` or `upgrade.sh` wrappers only against an
explicitly enabled, qualified PortableVM V1 host; default-disabled nodes retain
no hosting capacity.

## Recommended Single-App Workflow

Use the single-api scaffold for apps that need:

- one root-bound static frontend on the public host
- one deterministic IVM API on the same host under `/api`
- no hosted `Inrou` plane and no split `/api` ownership

```bash
iroha soracloud app init \
  --template single-api \
  --app-name docs_portal \
  --app-version 1.0.0 \
  --output-dir .soracloud-docs-portal
```

Build the frontend and API bundle:

```bash
cd .soracloud-docs-portal
./build-and-sync.sh
iroha soracloud app build --manifest ./app_manifest.json --dry-run
```

For local development, the scaffold also includes:

- `services/api/dev.sh` to run a local `/api/healthz` HTTP shim
- `./dev.sh` to boot the frontend plus the local API shim
- `./build-and-sync.sh` to rebuild the frontend and deterministic bytecode and
  refresh manifest hashes
- `./doctor.sh` to rebuild and validate the app release contract
- `./release.sh` to invoke the single app release path

Run the root-bound apply:

```bash
cd .soracloud-docs-portal
./dev.sh
iroha soracloud app dev --manifest ./app_manifest.json --dry-run
```

Validate and release the root-bound frontend plus the API service:

```bash
cd .soracloud-docs-portal
iroha soracloud app simulate --manifest ./app_manifest.json --sorafs-retention-epoch 2000000000
iroha soracloud app doctor --manifest ./app_manifest.json
iroha soracloud app release --manifest ./app_manifest.json --torii-url http://127.0.0.1:8080 --sorafs-retention-epoch 2000000000 --dry-run
SORAFS_RETENTION_EPOCH=2000000000 TORII_URL=http://127.0.0.1:8080 ./release.sh
```

The nonzero retention epoch is an absolute Unix-second SoraFS boundary. It is
part of every published manifest identity and must be reused unchanged when a
release is retried. Each release manifest binds the same value twice: its pin
policy `retention_epoch` and its sole metadata entry
`soracloud.retention_epoch=<epoch>` must match exactly, with no additional
metadata keys. A retry reuses an exact `Approved` pin, waits for an exact
`Pending` pin, and registers only a `Missing` pin; it never creates a second
artifact identity for the same release.

This path keeps the frontend at `/` and the API at `/api/healthz` on the same
hostname.

## Mixed-App Workflow

The split-app scaffold models apps that need:

- a static frontend published to SoraFS
- a hosted live API on Inrou
- a deterministic IVM vault or auth plane

A live app release requires an explicitly enabled, qualified PortableVM V1
host for the hosted member.

```bash
iroha soracloud app init \
  --template split-app \
  --app-name hayahi \
  --app-version 1.0.0 \
  --output-dir .soracloud-hayahi
```

For local development, the scaffold includes:

- `frontend/` Vite dev mode for the same-host `/api` base with proxy rules for
  the live and vault planes
- `services/live/dev.sh` to run the hosted HTTP starter directly with local
  fallback lease directories
- `services/vault/dev.sh` to run the local vault HTTP shim for `/api/auth*` and
  `/api/v1/user*`
- `services/vault/verify-build.sh` to recompile the deterministic vault
  contract and verify that the committed build outputs still match
- `./dev.sh` to boot the frontend plus both local API processes
- `./build-and-sync.sh` to rebuild all artifacts and refresh manifest hashes
- `./doctor.sh` to rebuild and fail-close on the split-app release contract
- `./release.sh` to run the single build, validation, and deploy path

The scaffolded Vite proxy strips the shared `/api` prefix before forwarding to
the live and vault child processes, which matches the hosted longest-prefix
routing behavior Torii applies in production.

Run the local mixed-app loop:

```bash
cd .soracloud-hayahi
./dev.sh
iroha soracloud app dev --manifest ./app_manifest.json --dry-run
```

Build the three app surfaces and refresh manifest hashes:

```bash
cd .soracloud-hayahi
./build-and-sync.sh
iroha soracloud app build --manifest ./app_manifest.json --dry-run
```

Inspect the local split-plane routing and frontend publish shape:

```bash
iroha soracloud app plan \
  --manifest .soracloud-hayahi/app_manifest.json
```

Validate the split-app release contract locally:

```bash
cd .soracloud-hayahi
iroha soracloud app doctor --manifest ./app_manifest.json
```

Run `release.sh` or `iroha soracloud app release` without `--dry-run` only when
the target validator advertises a currently qualified PortableVM V1
capability.

Generated root scripts require `IROHA_BIN` to name an absolute, executable,
non-symlinked same-revision binary and `IROHA_BIN_SHA256` to match that exact
file before invoking it.

For Taira deployment of shipping deterministic apps, keep Torii root bound to
Torii itself and use the gateway host only as:

- the Torii/control-plane base URL
- the public non-SoraDNS browser form `https://<alias>.mon.taira.sora.net/...`
- the SoraFS CID gateway for intentionally CID-only frontend assets

Do not replace a stable Soracloud vanity host with a `taira.sora.org` path
just because a new revision, build, or CID was published.
