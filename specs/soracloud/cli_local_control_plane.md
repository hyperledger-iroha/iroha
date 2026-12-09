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
- Hosted services declare persistent lease-backed storage through
  `lease_volumes`.
- `PersistentRootLeaseVolume` is required for `HttpService + Inrou`, must mount
  at `/`, and is materialized per replica.
- Non-root `ServiceLeaseVolume` and `ConfidentialLeaseVolume` attachments are
  also materialized separately per replica. Inrou V1 never shares or
  multi-attaches a lease disk between replicas; applications that need shared
  state must use a separately authenticated distributed service or protocol.
- A placed Inrou replica is pinned to its exact validator, peer, guest ISA, and
  placement incarnation for the whole economic lease. Loss of host eligibility
  marks that assignment unavailable and stops it; V1 never moves the replica or
  its disks in-lease, and only the exact original host may reactivate it.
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
- `iroha soracloud service deploy`
  - resolves `deploy.sh` adjacent to one container/service manifest pair
  - requires `--sorafs-retention-epoch` and forwards that exact value as
    `SORAFS_RETENTION_EPOCH` together with `TORII_URL` and optional `API_TOKEN`
    into the generated root script
  - `--dry-run` prints the resolved working directory, script path, and the
    same service plan that `plan` reports, including routes, counts, and
    workspace scripts
- `iroha soracloud service upgrade`
  - resolves `upgrade.sh` adjacent to one container/service manifest pair
  - requires `--sorafs-retention-epoch` and forwards that exact value as
    `SORAFS_RETENTION_EPOCH` together with `TORII_URL` and optional `API_TOKEN`
    into the generated root script
  - `--dry-run` prints the resolved working directory, script path, and the
    same service plan that `plan` reports, including routes, counts, and
    workspace scripts

## Network-Backed Commands

All service deploy, upgrade, rollback, rollout, status, config, secret, HF
lease, training-job, model registry/status, app release, and app status
commands are Torii-backed and require `--torii-url`.

Every `HttpService + Inrou` publication has two mandatory phases. First,
`iroha soracloud service preseed` or `iroha soracloud app preseed` runs while
the selected validators are stopped. The offline command accepts repeated
`--inrou-preseed-target VALIDATOR,PEER,PATH` bindings, the exact common
`--inrou-preseed-max-capacity-bytes`, a hash-bound
`--inrou-preseed-helper`, and an absolute owner-only `--receipt-out`. The
target count covers both the declared replica count and the V1 three-replica
SoraFS pin minimum. Roots must be existing canonical absolute directories,
must not overlap, and validator and peer identities must each be distinct.

The CLI executes an owner-private copy of the exact helper. One `sorafs-node
preseed-session` child locks every target, ingests and byte-for-byte
revalidates the bundle, every guest ISA, and the public discovery document,
then atomically appends a content-addressed ingest qualification inside every
store. While holding all locks, the child emits exactly one canonical ready
receipt and waits for stdin EOF. After validating that receipt, the parent
closes stdin and accepts completion only when the child emits the exact V1
`released` acknowledgment after observing EOF and exits successfully. The CLI
then writes the same canonical qualification to `--receipt-out`; every store
lock is therefore released before any validator restart or Torii mutation.
Historical qualifications remain immutable so still-reachable releases coexist
across upgrades. Verify-only sessions prove an existing ingest qualification
and never replace it or repair missing content.

Each store retains at most 4096 qualifications. The offline helper rejects a
4097th qualification on every target before ingesting any artifact. Capacity
or peer rotation requires a new exact qualification for the current local
validator, peer, and configured capacity. Before the retained bound is
reached, rotate one validator at a time to a fresh canonical store root and
offline-preseed every still-reachable release into that root; restart it and
wait for its active-host advertisement before stopping the next validator.
The daemon treats old-capacity and old-peer receipts as immutable history and
never deletes qualification evidence itself.

After all validators are running, online deploy, upgrade, and app release
accept only `--inrou-preseed-receipt`; they never open a target store. The CLI
rebuilds byte-identical artifacts with the same retention epoch and signing
identity, requires the source placement set to be empty or exactly equal to
the receipt targets, and re-reads the immutable receipt immediately before
the first pin and again before the service mutation. Both gates require every
receipt validator and peer to appear in Torii's current active Inrou-host
snapshot. Pin registration remains idempotent, and the control-plane mutation
is last.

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
- `iroha soracloud service status`
  - accepts `--service-name` directly or resolves the filter from
    `--container` plus `--service`
  - queries authoritative service state from `GET /v1/soracloud/status`
  - projects typed `schema_version`, service counts, and service summaries while
    preserving the raw Torii payload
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
allowance separately accounts for the 1536 MiB root lease, 16 MiB temporary
filesystem and 64 MiB shared app-data lease: 1552 MiB host-local and 1616 MiB
total writable storage. These values come from `iroha_config::parameters::defaults::taira`.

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

The dedicated cgroup-v2 subtree applies exact CPU, memory, swap, pids, and I/O
limits including bounded QEMU overhead. Its launch barrier verifies a private
token and exact procfs/cgroup membership before exec. Startup, QMP, bridge,
shutdown, and cleanup all use bounded deadlines.

To qualify a deployment, prepare verified native-ISA Debian guest assets and
run the ignored privileged smoke on the target Linux/KVM host:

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
`qemu-img` a guest-mutated root image to parse. Every root and non-root lease
volume is an exact-size persistent raw block device for one replica only; no
disk image is shared or multi-attached between replica slots. Each
replica-private disk has a root-private authenticated sidecar binding its
service, revision, bundle, volume kind/path/size, storage class, authoritative
generation, filesystem, and deterministic ext4 UUID.

For a new lease disk, the supervisor runs root-custodied standard-path `mke2fs`
against an exclusive staging file with an empty `mke2fs.conf` and the exact V1
feature, 4-KiB block, 256-byte inode, inode-count, block-group, flex-group,
16-MiB journal, label, and logical-volume-derived UUID profile. Lease sizes are
positive multiples of one 128-MiB block group. The supervisor validates that
complete static superblock contract, syncs the file, and only then atomically
publishes `lease.raw`. An existing published disk must retain the exact size,
UUID, geometry, and feature masks; the only additional incompatible feature
accepted is ext4's dynamic journal-recovery bit. The supervisor never
reformats it.

PID 1 owns one mandatory hardened `.mount` unit per volume; preparation never
mounts storage and has no `CAP_SYS_ADMIN`. A bound oneshot attester verifies the
exact device, target, filesystem, UUID, options, owner, mode, and a fresh
create/fsync/remove probe before the tenant unit may start. Guest cloud-init
verifies the filesystem type before mounting it and never runs a formatter.
Missing or lost mounts stop the tenant unit, and a separate initialized marker
is committed only after the mounted guest has passed its health check. Every
signature, sidecar, geometry, or generation mismatch fails closed without
destructive reinitialization. Tenant stdout/stderr and the QEMU serial console
are disabled, core dumps are prohibited, and undeclared service scratch state
is a private tmpfs; persistent state must use declared lease volumes. The
NoCloud seed and application archive remain separate read-only devices.

Inrou V1 accepts only `Isolated` networking. `Open` and `Allowlist` are
rejected until kernel-owned counters can meter every guest byte; no unmetered
QEMU `guestfwd` path is built.

Focused validation includes:

- `inrou_v1_backend_and_capacity_are_unconditional_runtime_facts`
- `bubblewrap_surface_unshares_every_mandatory_namespace`
- `private_network_table_accepts_only_loopback`
- `launch_barrier_blocks_exec_and_rejects_cgroup_drift`
- `inrou_owner_firewall_setup_drains_preexisting_public_connections`
- `build_inrou_user_data_never_formats_existing_portable_block_mounts`
- `ensure_inrou_portable_lease_disks_create_reusable_raw_images`
- `ensure_inrou_portable_root_disk_is_a_standalone_authenticated_copy`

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
