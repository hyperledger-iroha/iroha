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

A rollback and a rollout step name the state that their signer observed, in
`precondition` and `expected_updated_sequence`. A client reads both from the
status. The provenance signature covers them, Torii copies them into the
instruction that it drafts, and the ledger refuses the transaction if the state
has changed. `precondition` names the active version, both manifest hashes, the
process generation and the config and secret generations.

A config or secret write names no observed state. The ledger applies the entry
to the active revision and raises `config_generation` or `secret_generation`.
Two concurrent writes of one entry both succeed and the later one stays.

Aggregate, status, config, secret, health, training, model, host, and agent
GETs use the same exact-network canonical account boundary. The CLI signs the
final method, path, sorted query, and empty body with its configured NetworkId
and local account key before dispatch, does not follow redirects or retry an
ambiguous transport failure, and fails before network I/O when that signer is
unavailable. A listener API token may be sent in addition, but never replaces
the account proof.

Soracloud records no owner account for a service or an agent apartment. These
reads therefore answer only an account that may also change the resource. Any
other signed account receives 403 before the lookup, so the refusal does not
tell whether the resource exists:

| Read | Accounts |
|---|---|
| `service/config/status` | `CanManageSoracloud`, or a `config` or `release` grant for the service |
| `service/secret/status` | `CanManageSoracloud`, or a `secret` or `release` grant for the service |
| `agent/status`, `agent/mailbox/status`, `agent/autonomy/status`, `health/compliance/report` | `CanManageSoracloud` |

`GET /v1/soracloud/status` stays open to every signed account. For an account
without `CanManageSoracloud` it leaves out the parts that would bypass these
reads and sets `control_plane.sensitive_fields_hidden`:

- in `recent_audit_events`, `state_key` and `break_glass_reason` are null, and
  `config_mutations` and `secret_mutations` are empty
- in `latest_revision` of each service, `required_secret_names` is empty

An event still shows its action, service, binding, policy, hashes and signer,
and whether emergency access was used. The CLI accepts an event without these
fields only if the status says that they are hidden.

This limits the HTTP reads only. The same records are committed State, which
every node operator holds.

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
- A host runs guests only while it can prove that hosting is safe. If its startup
  check fails or a guest cannot be proven dead, the host reports its hosting as
  `Fenced`, names the reason in `last_error` of its local snapshot file and
  withdraws an advert that it still has on the ledger, so that no placement
  stays with it. A failed startup check holds until the node restarts. An
  unproven guest holds hosting back until a later attempt proves that it ended.
- The ledger does not know the bundle limits of a host. The startup check
  therefore fails if a `soracloud_runtime.inrou.bundle_archive_max_*` value or
  `soracloud_runtime.cache_budgets.bundle_bytes` is below the default limit of
  a bundle archive, which is what a release may use.
- Hosted topology uses authoritative longest-prefix routing.
- Readiness requires a successful HTTP response from the declared healthcheck
  path. The supervisor owns the listener while the guest boots. The launch
  environment reports `SORACLOUD_SERVICE_REMAINING_BALANCE` at startup.
  Balance changes alone leave the guest running while its lease remains active.
- Each launch is a new cloud-init instance, although the root disk of the guest
  outlives it. The guest writes its units, limits and environment again and
  starts the application only after that, so a restarted guest never runs with
  the environment of an earlier launch. `SORACLOUD_LAUNCH_ID` names the launch.
  Host and guest install the signed bundle again at every launch and keep no
  backup, so an interrupted start leaves nothing to repair.
- Hosted services declare persistent lease-backed storage through
  `lease_volumes`.
- `PersistentRootLeaseVolume` is required for `HttpService + Inrou`, must mount
  at `/`, and is materialized per replica and revision. A new revision boots
  its own signed base. The host keeps the root of the directly preceding
  revision, so a rollback to it reuses that root. An older revision starts from
  its signed base again. Plan disk space for two roots per hosted service.
- Non-root `ServiceLeaseVolume` and `ConfidentialLeaseVolume` attachments are
  private to a replica and persist across compatible atomic upgrades and
  rollbacks within one lease. Rolling back code preserves newer data writes.
  Applications must support the resulting on-disk schema. A new lease gets
  new disks. After a lease ends, the host keeps its disks for
  `soracloud_runtime.inrou.ended_lease_retention_ms` (7 days by default), so
  that an operator can still recover data, and then removes them. This time is
  measured in committed ledger time, so the host clock cannot shorten it. Ended
  leases together use at most `soracloud_runtime.inrou.max_storage_bytes`.
  Beyond that the host first removes their root disks, earliest lease first,
  because no guest can boot from them again. Data that a workload must be able
  to recover therefore belongs on a data volume. If the data volumes alone are
  still too large, the volumes of the lease that ended last stay, and each
  earlier lease keeps its volumes only if they fit beside those of later ones.
  A large lease never costs another one its volumes just by being removed. The
  host records its highest
  ledger height in `inrou_ledger_height.json`. While it rebuilds its ledger
  below that height, it removes no disk and no egress record. Replicas cannot
  share disks or initiate outbound connections.
- Guest disks are sparse, and the validator keeps its own state on the same
  host. A guest therefore starts only if the filesystem has free space for
  everything that its disks can still grow by. The refusal names both sizes and
  how much ended leases, preceding root disks and interrupted disks hold and
  until when. The host does not remove any of them early to make room.
  The check covers the guest of one validator. If several validators share a
  filesystem, plan it for the sum of their `max_storage_bytes`.
  A missing initialization marker alone never permits formatting a data disk.
  The host verifies the image is unwritten, rechecks the descriptor before
  launch and supplies `inrou.mkfs=<filesystem UUID>` on that boot's kernel
  command line. The guest checks this exact disk authorization before
  formatting, even if the root retains its original setup script. An existing
  filesystem must match its expected UUID before the daemon can restore a
  missing marker after a healthy boot. A power loss during the first formatting
  can leave a written disk without a superblock. No guest ever mounted such a
  disk, so the host starts a new one and keeps the last interrupted one beside it
  as `lease.raw.interrupted-format`. It refuses a filesystem with another UUID
  and logs which `lease.raw` the operator must delete to start over.
  In rare cases the superblock with the expected UUID reaches the disk before
  the rest of the new filesystem. The guest then fails at every start, because it
  cannot mount the volume. The host cannot prove that such a disk never held
  data: the marker is written only after the first healthy probe, and a guest can
  store data before that. It therefore keeps the disk. If the volume never served
  a healthy guest, or its data is not needed, the operator stops the node,
  deletes that `lease.raw` and starts the node again.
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
  target forces replanning. A service that changes its own target three times
  during one pass waits for the next pass, and the others continue.
  A healthy report requires an owned running worker and the matching open
  usage reporter. Disk handoff waits for confirmed shutdown of the old worker.
  While a shutdown is unconfirmed, also that of a failed launch, the host is
  withdrawn and starts no guest. It retries in every pass, and services that
  need no guest continue.
- A host brings every other service up to date and reports the replica as
  `Hydrating` before it launches a guest. Neither validator startup nor a pass
  waits for the guest to boot. Each pass probes a booting guest once, and the
  replica stays `Hydrating`, with a process but without a listener, so it gets
  no request. The first healthy probe verifies the disks, records that they are
  formatted and publishes the listener. A guest without a healthy probe within
  its start grace is stopped and started again later, like a failed one. A guest
  that is stopped while it boots gets no stop grace, because it has no work to
  finish.
- A pass asks a guest to shut down and does not wait for it. A later pass ends it
  when its stop grace is over. Until the end of the guest is proven, the replica
  reports `Hydrating` with "the previous Inrou guest is shutting down", or
  `Degraded` with the reason if that guest had failed. The host starts no other
  guest, and the reporter of the old one sends no final report.
  Every other service continues. A replacement starts in the first pass after
  the end of the previous guest.
- The daemon starts a guest through its own program file. If an update removes or
  replaces that file, running guests continue, but no guest can start until the
  daemon restarts. `last_error` and each waiting replica then say so. Restart the
  daemon soon after an update.
- At shutdown the daemon does not finish the preparation of a guest, because the
  running guests need the whole shutdown budget. Each copy, download and hash of
  an artifact, guest image or root disk stops at its next block, keeps the
  previous contents and counts as no failure. Only a running request to a remote
  provider can still take up to its 30-second limit.
- A guest that exits, loses its bridge or fails six health probes in a row is
  withdrawn from routing, stopped and started again. The first restart waits 5
  seconds. Each further failure doubles the wait, up to 5 minutes, until a
  probe succeeds or the launch plan changes. Exhausted egress is not a failed
  probe, also when it is spent while the probe runs. The replica reports
  `Degraded` with the reason while it waits.
- The host charges each response byte before it sends it. A response that does
  not fit in the rest of the window gets that rest and then ends. The counter on
  disk is reserved ahead: it is raised by up to 1 MiB at a time, never beyond
  the window, and the following responses spend that block in memory. Small
  responses therefore do not each cause a synchronized write on the validator's
  disk. The exact counter in memory never exceeds the one on disk, and reports,
  windows and lease checks use only the exact one.
  - A clean stop writes the exact counter. A terminal report waits until that
    write has succeeded, because a final counter cannot change.
  - After a crash the counter resumes from the disk. The tenant pays for at most
    one unspent block per crash. No byte is ever sent unpaid.
  - If the counter cannot be written, nothing is charged or sent and the request
    ends. The replica reports `Unavailable` with the reason. The next request
    and the next pass try the write again, and no restart is needed. Only a
    counter that diverged or reached its end stops the metering for good.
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
  - the `webapp` and `pii-app` templates contain a Node server for local
    development, but not the IVM contract that their manifests deploy. Their
    READMEs say so.
  - `service init` and `app init` check every target before the first write. If
    one exists they write nothing and name all of them. `--overwrite` replaces
    them all.
- `iroha soracloud app init`
  - scaffolds an app manifest plus one or more service pairs
  - templates now include:
    - `single-api`
    - `split-app`
  - `single-api` produces a root-bound frontend plus one deterministic API
    service under `/api`
  - `split-app` produces a SoraFS frontend plus one hosted live API and one
    deterministic vault API
  - `--existing-repo` never replaces an existing `README.md` or `.gitignore`,
    even with `--overwrite`. The `notes` in the output name the kept files and
    the lines to add to `.gitignore`.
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
    vault-only auth/user bindings, cross-service route collisions, and Inrou
    bundles that no host could start
  - runs directly as a non-mutating local check; the generated `doctor.sh`
    rebuilds the workspace before invoking it
- `iroha soracloud app simulate`
  - projects manifest synchronization and artifact publication locally
  - does not run build scripts, publish artifacts, query Torii, or submit a
    transaction
- `iroha soracloud app release` and `iroha soracloud app upgrade`
  - `app release` deploys an app that is not on the ledger yet. `app upgrade`
    replaces the app's current revision and every service in it. Both require
    `--torii-url` and accept the same receipts
  - `--dry-run` resolves the build and release plan only; its report remains
    blocked because nothing was built, published, submitted, reconciled, or
    live-verified
  - without `--dry-run`, runs the manifest-adjacent build-and-sync entrypoint,
    runs the local doctor, publishes immutable artifacts, signs and submits one
    app mutation, reconciles authoritative status, and verifies exact live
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
- `iroha soracloud service deploy-workspace` and
  `iroha soracloud service upgrade-workspace`
  - run the workspace's `build-and-sync.sh`, then deploy or upgrade in the same
    process, so the caller's configuration, signer and fee payer cover every
    transaction
  - take the same arguments and receipts as `service deploy` and
    `service upgrade`, and pass none of them to the build script
  - `--dry-run` prints the resolved working directory, build script and the
    same service plan that `plan` reports. It needs no client configuration

Every command that submits a transaction resolves the client configuration and
`--fee-payer` first. If either is missing it stops before it builds, changes a
file or contacts a server. The selected payer covers the SoraFS pins and the
mutation.

Commands that edit, build or submit a service name both manifests with
`--container` and `--service`. No default manifest path exists.

Generated `release.sh`, `deploy.sh` and `upgrade.sh` read these variables and
check them before they build:

| Variable | Meaning |
| --- | --- |
| `IROHA_BIN`, `IROHA_BIN_SHA256` | Absolute path and exact digest of the CLI |
| `IROHA_CONFIG` | Absolute path of the client configuration that signs |
| `IROHA_FEE_PAYER` | `authority` or `sponsor` |
| `IROHA_FEE_PROGRAM`, `IROHA_FEE_PROGRAM_REVISION` | Exact sponsor program, for `sponsor` only |
| `TORII_URL`, `SORAFS_RETENTION_EPOCH` | Target node and retention identity |
| `API_TOKEN_FILE` | Optional private file with the listener token |

The scripts pass further arguments to the CLI, for example `--receipt-out`.

## Network-Backed Commands

All service deploy, upgrade, rollback, rollout, status, config, secret, HF
lease, training-job, model registry/status, app release, app upgrade, and app
status commands are Torii-backed and require `--torii-url`.

Torii drafts the instructions of each mutation and the CLI signs them. The CLI
knows the exact instruction types of every endpoint. It signs nothing if a draft
holds any other type. Each drafted instruction must also carry the next signature
of the request, so a draft that repeats, drops, reorders or replaces a change is
refused. Core accepts each signature only with the contents that it covers.

Before it packages or pins anything, a release applies Core's own rules to
committed status. It stops if:

- the version was already admitted. Status lists every admitted version of a
  service in `admitted_versions`
- a state binding or a secret of the release declares `FheCiphertext` on a network
  other than Taira. The templates declare `ClientCiphertext`
- the ledger does not admit the `app_version`, `public_url`, `mount_path` or
  `api_base_path` of an app manifest. `app doctor` reports the same
- an upgrade changes a field that every revision in a lease keeps: runtime,
  execution plane, route, replica count, placement targets, lease volumes,
  state bindings or guest images. Under the hosting rules an upgrade may move off
  a route that cannot be served
- a required config or secret is missing. Under the hosting rules it also stops
  if a name in the config or secret file of the release has no valid file layout
  beside the stored names
- under the hosting rules, a canary has a baseline that they refuse, or repairs
  the route of the service
- the account that signs holds neither `CanManageSoracloud` nor the direct
  grants that replace it for an upgrade: `release`, `config` if the release
  writes configs or is a public guest service, and `secret` if it writes secrets.
  An app release always needs `CanManageSoracloud`
- the account holds only such grants and the upgrade changes the route, replica
  count, resources, capabilities or economics of the service
- the ledger state of the service is inconsistent

The release is signed in full before its first pin is registered.

Status does not hold everything that Core checks. Core can still reject a
release, after its pins are paid for, if:

- its public route belongs to a service whose ledger state is inconsistent.
  Status names such a service in `service_errors` without its route
- a delegate changes the economics of an IVM service, or lowers those of a hosted
  service
- the baseline of a canary has handler, artifact or bundle paths that the hosting
  rules refuse
- a stored config name conflicts with the discovery document of a public guest
  service, `soracloud/public_service_discovery`

If a SoraFS registration or a mutation gets no conclusive answer, the CLI prints
the transaction hash and does not send it again. The transaction may still
commit. While it waits for a registered pin, the CLI repeats reads that the
network could not answer until `--timeout-secs` ends. It stops at once if the
registration is finally rejected or expired. Otherwise it reports the last state
of that transaction.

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
Pass `--torii-url` to check the plan against the running network: its hosts
must be able to hold every replica. An upgrade always needs it, because the
plan then keeps the deployed guest images. If their bytes are unchanged, a new
retention epoch or publisher key does not replace them and hosts need no new
trust settings. Changed bytes stop the command, because one lease keeps one
guest platform. Deploy a new image as a service with another name. A kept image
also keeps its first retention epoch, so choose one that covers the service's
whole life.

The output lists each guest image with its manifest digest, content CID and the
exact configuration that every selected host needs before its daemon starts:

```toml
[soracloud_runtime.inrou]
trusted_guest_manifest_digest_hex = "<digest>"
trusted_guest_content_cid = "<cid>"
```

The digest covers the publisher account and the retention epoch as well as the
files. If a host trusts another digest for the same content, the error names
these two causes.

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
A fenced host cannot accept uploads. If the listener fails, the daemon opens it
again after a delay and keeps validating. Both ends verify the effective user.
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
Both are null for a service without an Inrou revision, like `inrou_readiness`.
The CLI requires a common committed height for all Inrou scheduling inputs
and projects both placement and upgrade terms at the next block. A lease
expiring at that height releases its assigned slots and stops competing for
new ones. Its service name stays occupied and an upgrade cannot extend the
lapsed lease. Until expiry, unavailable and exhausted reservations
still count against capacity. `inrou_placement` is present from admission and
lists no slot until one is reserved. Only `inrou_readiness` reports whether the
revision can serve. [Hosted HTTP status](#hosted-http-status) describes both.

- `iroha soracloud service deploy`
  - validates a single `SoraDeploymentBundleV1` locally and submits it to
    `POST /v1/soracloud/deploy`
  - reads an Inrou bundle archive as a host reads it before anything is pinned.
    It refuses an archive that is not canonical or exceeds the default limits,
    that lacks the executable entrypoint, or that contains `inrou`, because the
    hosts put the published guest image there. `service upgrade`, both preseed
    commands and the app commands do the same.
  - returns the same local route and workspace-script projection that
    `plan` reports, plus the live mutation response
- `iroha soracloud service upgrade`
  - validates and submits one upgraded bundle to
    `POST /v1/soracloud/upgrade`
  - returns the same local route and workspace-script projection that
    `plan` reports, plus the live mutation response
- `iroha soracloud app release` and `iroha soracloud app upgrade`
  - compose the manifest-adjacent build-and-sync path, local doctor, immutable
    artifact publication, and one signed submission to
    `POST /v1/soracloud/apps/deploy` or `POST /v1/soracloud/apps/upgrade`
  - an upgrade signs the exact current app revision and the exact current
    revision of each service, so a concurrent release makes it fail
  - return the same root app `manifest_path`, root `workspace_dir`, root
    `workspace_scripts`, root `hostname`, the frontend publish projection, the
    top-level app `routes` split, one manifest-derived service entry per app
    service, authoritative status, and exact live-verification results
  - retain the submission receipt and exit unsuccessfully if Torii reports
    a different app manifest (`revision_unconfirmed`) or the committed app
    still lacks healthy replicas (`committed_pending_readiness`). Inspect
    `app status` before retrying. Live route checks run only after the
    committed app and all Inrou revisions match and report ready.
- `iroha soracloud wait --receipt /private/release.json --torii-url URL --timeout-secs 120`
  - For an Inrou `service deploy`, `service upgrade`, `service rollback`,
    `app release` or `app upgrade`, add `--receipt-out /private/release.json`
    to the original command. Use a new absolute file in an existing owner-only
    directory. The CLI saves the publisher-signed network, transaction and
    expected revisions before the first follow-up status read. It also saves
    them if the transaction was sent or accepted but its result is unknown. Run `wait`
    then, and do not submit the release again. A refused transaction leaves no
    receipt.
  - With the same network, authority and signing key, `wait` issues only
    authenticated status GETs. It retries absent or stale snapshots until
    the app manifest (if present) and every Inrou version, manifest hash,
    process generation and replica count match the receipt and every desired
    replica reports healthy. It performs no live route probe.
  - It also retries refused connections, HTTP 429 and HTTP 5xx, so a restarting
    node does not end it. Malformed status and every other refusal stop the
    command.
  - Until the release is visible it also reads the global state of the
    transaction and prints it as `transaction_state`. A committed `Rejected` or
    `Expired` state ends the command at once with an error: that transaction can
    never take effect, so submit the release again with a new receipt file.
  - If the transaction is committed and the service already runs a higher process
    generation, a later release or rollback replaced this one. The command ends at
    once with an error, `replaced` and the new `replaced_by_generation`.
  - One deadline covers all polls (default 120 seconds, range 1–3600).
    On timeout the CLI prints the transaction, the last failed read and the
    last observation, returns nonzero and leaves the receipt available for
    another `wait`. The observation gives the lease state, the remaining runtime
    balance and, for each replica slot, its state, the reason why it does not
    serve, its host and its remaining egress bytes. Counts remain unknown for
    unconfirmed revisions.
- `iroha soracloud service status`
  - accepts `--service-name` directly or resolves the filter from
    `--container` plus `--service`
  - queries authoritative service state from `GET /v1/soracloud/status`
  - projects typed `schema_version`, service counts, and service summaries while
    preserving the raw Torii payload
  - reports `inrou_readiness` for the current Inrou revision. The CLI checks
    its service version, both manifest hashes, process generation and replica
    count. `ready` requires a healthy runtime report for every desired replica.
    Direct deploy and upgrade return `response.deployment_status`, and rollback
    returns `deployment_status`, as `revision_unconfirmed`,
    `committed_pending_readiness`, or `ready`. Other runtimes report it only as
    `revision_unconfirmed`, while the answering node does not show the submitted
    version yet
  - when driven by `--container` plus `--service`, also keeps the same local
    route and workspace-script projection that `plan` reports
- `iroha soracloud service config-*` and `iroha soracloud service secret-*`
  - accept `--service-name` directly or resolve the owning service from
    `--container` plus `--service`
  - keep service-scoped material operations aligned with manifest workspaces
  - a write names no generation, so a concurrent write of the same entry is not
    detected. The status reports `config_generation` and `secret_generation`
  - like every Soracloud command that calls Torii, take the Torii token from
    `--api-token-file` only: no option takes its value, because local accounts can
    read process arguments. The token never appears in an error
  - with `--api-token-file` a failed `config-set` prints no detail, because the
    error could repeat the value. It still names a transaction that may commit
  - when driven by `--container` plus `--service`, attach the same local
    `service_plan` projection that `plan` reports
- `iroha soracloud service rollback` and `iroha soracloud service rollout`
  - accept `--service-name` directly or resolve the target service from
    `--container` plus `--service`
  - require rollback callers to select an already-admitted revision with
    `--target-version`; no revision is inferred from audit history
  - read status first and sign the exact current revision (`rollback`) or the
    exact rollout sequence (`rollout`), so a concurrent change makes the
    transaction fail
  - rollback starts a new process generation. For an Inrou service it accepts
    `--receipt-out` for `soracloud wait`
  - keep rollback and rollout control aligned with manifest workspaces
  - when driven by `--container` plus `--service`, attach the same local
    `service_plan` projection that `plan` reports
- `iroha soracloud hf join`, `hf status`, `hf lease-renew`, and `hf lease-leave`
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
- `iroha soracloud model artifact-*`, `model weight-*`,
  `model upload-register`, and `model upload-status`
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

### Refusals before authentication

Torii reads the body of a signed request before it can check the signature.
None of these answers changes any state.

| Status | `x-iroha-reject-code` | Meaning |
| --- | --- | --- |
| 400 | `request_body_incomplete` | The connection ended within the body. |
| 408 | `request_body_timeout` | The body did not arrive in time. |
| 413 | `request_payload_too_large` | The body exceeds the route's limit. |
| 503 | `request_body_capacity` | Other unchecked bodies fill the pool, or this client address holds its share of it. Send the request again. |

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

## Inrou Runtime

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
configuration, damaged local state and failed signer qualification still prevent
normal startup. Hosting on Linux still requires a root supervisor.

Consensus never depends on a tenant's process. If the supervisor cannot prove
that no earlier guest is left, or cannot clean up its slot, the validator starts
with hosting fenced. It then
launches and advertises nothing, reports neither replica states nor final usage,
and removes no guest file, because that guest may still use its disks and its
slot. It requests host withdrawal, and `last_error` names the cause. The daemon
repeats the check every 30 seconds. Once the check proves that no guest is left
and the slot is clean, the normal hosting checks run, and hosting starts without
a restart if they pass.

A daemon that crashes, or is killed before its guest stops, leaves a worker
cgroup and a listener firewall chain in its slot. The guest is already dead:
its watchdog holds the supervisor's pidfd and kills the whole worker cgroup when
the supervisor exits. The next start takes the exclusive slot lock, which proves
the previous supervisor is gone. It kills that slot's worker cgroups and removes
each one that is proven empty. It then waits until no process has the dedicated
identity, because a killed process keeps its entry until its parent reaps it, and
removes the slot's own firewall chain. All of this takes at most 30 seconds. It
never touches a sibling slot or anything it does not recognize, and reports what
it could not resolve. Unproven worker death or an unresolved chain fences hosting
until a later check resolves it.

On shutdown a hosting daemon unpublishes its local replicas, asks the guest to
power down for `stop_grace`, then forces and verifies the stop within 60 seconds.
The operator's `stop_grace` applies here even when the workload asked for longer.
Give the service manager at least `stop_grace` plus 60 seconds before it sends
`SIGKILL`; a shorter limit costs the guest its orderly shutdown.

A failure that belongs to one service or apartment stays with it. Examples are
an application without a matching operator preseed, an artifact that cannot be
fetched, a missing revision, damaged local state, ledger rows of the service
that contradict each other, or a usage counter that contradicts the ledger. The
node withdraws that service, stops its guest, keeps its durable usage counters
and retries on every pass. Startup, the other services and the host
advertisement continue. The runtime snapshot lists the reasons in
`service_failures` and `apartment_failures`.

An error that the node cannot attribute to one service withdraws every local
guest and is reported as `last_error`. The sum of all reservations of a host is
such a case: if the ledger cannot calculate it, no assignment is certain. During
startup the node fences hosting and retries once without local Inrou workloads;
an error that recurs aborts startup.
`hosting` in the snapshot is `Disabled`, `Fenced`, `Hosting` or `Stopping`.
`last_error` says why the node starts no guest. If it can start guests, it names
the failed maintenance of the latest pass, if any. Otherwise it names a
transaction of this node, such as a replica report, that the network refused in
the last 30 seconds. Without such reports no replica of the node becomes ready.
Startup discards the snapshot of the previous process, because its claims are not
evidence about the new one. Once no earlier guest is left, a fenced host recovers
unreported usage from its durable counters. It submits a terminal report only
after the exact on-chain assignment loses eligibility, even if the service
version is unchanged.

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
traffic before attestation. An installed chain that differs from the exact owned
rules is refused and left unchanged.

The bridge ends a session after 5 minutes without traffic in either direction,
and as soon as either side closes its connection. Torii closes a connection only
to cancel the request, so an abandoned request frees its slot at once. The guest
may already have acted on it; see [Outcomes](#outcomes).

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
limits including bounded QEMU overhead. The limit of 96 processes and threads
leaves room for the 64 disk threads that QEMU can start, because QEMU aborts when
it cannot start one. The launch barrier verifies a private
token and exact procfs/cgroup membership before exec. Startup, QMP, bridge,
shutdown, and cleanup all use bounded deadlines.

### Guest qualification

`scripts/inrou_guest_qualification.py` is the only qualification of real guests.
`iroha taira inrou-guest-qualification --source-root <checkout>`,
`cargo xtask inrou-guest-qualification`, the manual workflow
`.github/workflows/inrou_guest_qualification.yml` and the full readiness profile
all run this file with the caller's arguments. It needs a dedicated root
Linux/KVM x86_64 host with the sealed runtime closure installed. It refuses to
start while any Inrou process, cgroup or filter rule exists there, or while a
network runs in its managed directory. No Rust test boots a guest: only the
root-custodied stock daemon can arm the supervisor's self-exec dispatcher, so
the harness drives stock daemons.

1. `taira_devnet.py up` starts four `iroha3d_taira` validators, preseeds the
   authenticated artifacts, submits the signed deployment and proves four
   distinct routed replicas. It then restarts one validator gracefully and
   proves the same durable data after a new guest boot. A validator that does not
   stop within 90 seconds of `SIGTERM` is killed, and that fails the run. A replica reports
   `Hydrating` with "the Inrou guest is starting" until its guest serves, so every
   step after a launch waits for four answering replicas first.
2. For every validator the harness reads the worker's processes, cgroup limits,
   uid, capabilities, seccomp mode, namespaces, interfaces and routes from the
   kernel. No guest shares a namespace with the validator or with another guest,
   and the kernel must not have refused a thread to any of them.
   Every disk that holds an open or mapped file of the VMM has the I/O limit. The
   slot's filter chain must be installed, as shown by the listing that later
   proves its absence. A connection that works from the host must fail from the
   worker's network namespace. The worker listener must accept root and refuse any
   other user.
3. Through each validator's own bridge it reads `/attestation-v1` from the
   guest. The canary server reports the limits and hardening that the guest
   kernel applies, and the harness compares them with the signed manifest. The
   report also names the launch, which must be the one that the host has seeded,
   and the restarted guest must name another one. It holds no secret and accepts
   no input.
4. It kills a different validator with `SIGKILL`. The watchdog must empty that
   worker within 30 seconds. While that validator is down, the harness changes one
   byte of the guest kernel that it had unpacked. The restarted validator must
   reclaim its slot and serve the same durable marker with the boot sequence
   advanced by one. A launch never trusts an unpacked image: it writes the images
   again from the authenticated store, so the kernel must have its signed digest
   again. The other three guests must keep running unchanged.
5. It stops the network and requires that no Inrou process, cgroup or filter
   rule remains. Here too a validator that has to be killed fails the run.

The evidence file must not exist beforehand. It is written once, after every
step has passed, and names the source revision, the program digests and what was
observed on each host. A failed or interrupted run stops the network, keeps its
files and writes no evidence. The first Ctrl-C, `SIGTERM` or `SIGHUP` ends the run
and starts that teardown. A signal that arrives during a teardown changes nothing:
the harness and `taira_devnet.py down` finish it and report the result. If the
harness itself is killed, run `taira_devnet.py down`. It stops every validator
whose record binds its running process, and it can be run again if it was itself
killed. It names a validator that had to be killed, but still removes the network.
Linux/AArch64 has no guest
qualification yet, because the Taira canary image is x86_64 only.

A validator that is killed cannot release its owner slot. Its next start does
that. When it does not start again, this command releases the slot (0 to 3) by the
same rule:

```bash
iroha taira stopped-owner-maintenance --dead-owner-slot 2
```

It runs as root and takes the slot's lock first. A validator holds that lock while
it checks its host at startup and while it has a worker, so the command refuses the
slot of a worker that is still owned. It does not refuse the slot of a validator
that runs without a worker, and a launch that this validator attempts meanwhile
fails: use it only when the validator is dead. It kills what is left of the worker,
then removes
its cgroup and filter chain, and refuses a chain that somebody else has changed. A
failed qualification runs it for every slot that is still occupied and reports
what remains.

### Guest images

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
GUEST_ASSETS="$(python3 scripts/ci/prepare_inrou_portable_guest_assets.py)"
cargo xtask inrou-guest-qualification --guest-assets-dir "$GUEST_ASSETS" \
  --evidence /private/runtime/inrou-guest-qualification.json
```

The preparer prints only the directory path on standard output. It removes
`guest-assets.json` before a rebuild and publishes it last, after checking that
the edited `/etc/fstab` and the copied boot files match the guest image. The
marker names the kernel, root filesystem and initrd relative to the directory:

```json
{"guest_isa": "x86_64", "initrd": "initrd-x86_64.img", "kernel": "vmlinux-x86_64", "rootfs": "rootfs-x86_64.ext4", "schema_version": 1}
```

These local guest assets do not select shipping behavior. Shipping enablement
comes only from the exact `soracloud_runtime.inrou` configuration.

PortableVm atomically copies the verified base image into a standalone mutable
raw root disk. Its authenticated replica-and-base-image binding is persisted
before the copy, so interruption cannot strand an unbound published root disk.
On first launch the copy reads the admitted base length and checks for EOF.
All-zero chunks can occupy holes in the new disk. Its logical length still
counts in full against the lease. The runtime syncs the validated staging
file before renaming it into place and then syncs the parent directory.
The sandbox never needs the host base-image path, and no tool on the host ever
parses a guest-mutated root image. Each root remains bound to the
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
On non-Linux systems the full profile records the guest qualification as blocked
before it requests any guest downloads.

The focused worker checks include the following regressions.

- `inrou_v1_hosted_capacity_is_an_unconditional_runtime_fact`
- `inrou_failed_preflight_fences_still_assigned_host_and_submits_withdrawal`
- `inrou_lease_storage_refuses_to_shadow_revision_private_disks`
- `ensure_inrou_portable_lease_disks_create_reusable_raw_images`
- `hosted_http_readiness_requires_guest_health_even_with_a_live_listener`
- `inrou_bridge_caps_unconfirmed_egress_across_restart_until_commit`
- `small_inrou_responses_share_one_durable_write_and_a_restart_never_undercharges`
- `an_inrou_window_is_spent_to_its_last_byte_and_bounds_the_durable_block`
- `durable_inrou_egress_persistence_failure_exposes_no_response_bytes`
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

The full and load profiles also check that the deployment is observed. They
need `--prometheus-url URL`, and `--prometheus-job NAME` if the scrape job of
the nodes is not `iroha`. Without the URL the step is blocked.

### Metrics and alerts

Every node with the SoraCloud runtime exports these series after its first
pass. None names a tenant.

| Series | Meaning |
|---|---|
| `soracloud_hosting_state{state}` | 1 for the current state: `disabled`, `fenced`, `hosting` or `stopping` |
| `soracloud_last_clean_pass_timestamp_seconds` | End of the last pass without a node-wide error, after which the network also accepted the node's own transactions |
| `soracloud_runtime_passes_total{result}` | Passes that ended with `success` or `failure` |
| `soracloud_failed_workloads{kind}` | Services and apartments that this node could not run |
| `soracloud_local_replicas{health}` | Replicas assigned to this node, by last observed health |
| `soracloud_local_replicas_without_egress` | Running replicas that can send no response: they wait for their next committed egress checkpoint, or their local counter cannot be written |
| `soracloud_local_lease_remaining_blocks` | Blocks until the first lease of a service with a replica here ends, or 0 without one |
| `soracloud_service_leases{status}` | All services on the ledger with an `active`, `exhausted` or `expired` lease |
| `soracloud_service_egress_remaining_percent` | Lowest whole percentage of lifetime egress bytes left across active services, or 100 without one. Each allowance reserves full-term fixed costs and includes traffic from earlier reporting epochs. |
| `soracloud_guest_starts_total{result}` | Guest starts, counted when the guest first serves or fails |
| `soracloud_guest_replacements_total{reason}` | Running guests replaced after an `exit`, a lost `bridge` or failed `probes` |

`SoracloudLeaseEnding` alerts when fewer than 14,400 blocks of a lease remain.
Only an upgrade to a revision with a longer `lease_duration_blocks` extends a
lease, and only before it ends. A service that stops loses its replicas, so its
local series end with it. The two ledger-wide series still report it:
`SoracloudAllowanceEnding` alerts when a service has less than 10 percent of its
egress allowance left, `SoracloudServiceExhausted` while one has none, and
`SoracloudServiceExpired` for one day after a lease has ended. Expired services
stay on the ledger, so their count never returns to zero.

Refused and failed hosted requests appear in `torii_http_requests_total` under
the `error_code` values listed in [Outcomes](#outcomes). Load
`dashboards/alerts/soracloud_rules.yml` into Prometheus and
`dashboards/grafana/soracloud_hosting.json` into Grafana.

`scripts/ci/check_soracloud_observability.py` checks a deployment through the
Prometheus API and accepts no written evidence. It fails unless every target of
the job is scraped, exports all series and had a clean pass in the last 15
minutes, at least four nodes host guests (`--hosts`), no workload failed, and
every rule is loaded as checked in and is quiet. It does not check Grafana or
where alerts are delivered.

## Hosted HTTP Ingress

A client sends a hosted request to any Torii node. Torii matches the host and
the longest route prefix first, and then checks whether that service can serve.
A service with an exhausted lease or inactive volumes keeps its paths and
answers 503. Its paths never fall through to a shorter route of another service.
Neither do the paths of a deterministic service: Torii answers 404 to a method
that none of its handlers there serves.
A service whose lease has lapsed holds no route, neither here nor on the ledger.
Its paths go to the next holder, and without one Torii answers 404.

Hosted routes begin with `/api` on every host name that reaches a node. A route
therefore shares its browser origin with everything else that its host serves.
Give each tenant host names of its own, and never the host name of the node's
API. Otherwise a tenant's pages can call `/v1` as that origin, and its cookies
and `Clear-Site-Data` apply there too. Torii does not check this.

The replica runs on the receiving node or on a peer. Limits, headers and
failures are the same in both cases. The exceptions are streams and slow
bodies, described below.

### Outcomes

Torii sends each request to one replica at most once. Every failure that Torii
writes carries its code in `x-iroha-reject-code`.

| Status | Code | Meaning |
| --- | --- | --- |
| 503 | `hosted_http_not_dispatched` | The application did not receive the request. The client may send it again. |
| 504 | `hosted_http_outcome_unknown` | The application may have executed the request. There is no `Retry-After`. |
| 502 | `hosted_http_response_too_large`, `hosted_http_streaming_unsupported`, `hosted_http_response_invalid` | The application answered, but Torii cannot deliver the answer. |
| 400, 408, 413, 431 | `hosted_http_request_invalid`, `hosted_http_request_timeout`, `hosted_http_request_too_large` | Torii refused the request before dispatch, here or at the hosting node. Repeating an invalid request does not help. |
| 503 | `soracloud_public_busy` | The node, this service on it, or the client has the most open requests allowed. |

An answer that the application has given stands. A deployment change after
dispatch does not replace it.

### What passes through

Torii returns the application's status, body, content type, CORS headers and
`OPTIONS` answers unchanged, including 4xx and 5xx. It removes hop-by-hop
headers, the headers that a `Connection` header names, and every header in
Torii's own namespaces (such as `x-iroha-*`), in both directions. It adds the
served-revision headers to the response. An application therefore sets its own
CORS policy.

The operator's `torii.cors` applies to every response that Torii itself writes,
also under `/api`. A page can then read the status and `x-iroha-reject-code` of
a refusal. A preflight goes to the application if its service can receive
requests, and Torii never answers in its place. While the lease or a volume of
that service is inactive, the preflight fails with 503. Torii answers under its
own policy if no service owns the path or a deterministic service owns it.

The application receives three headers that only Torii writes:

- `x-forwarded-for`: the client address
- `x-forwarded-host`: the host that the client used, with its port if it sent
  one. Torii refuses a repeated or malformed `Host` with 400.
- `x-forwarded-proto`: the scheme of the public route

### Which replica serves a client

A client keeps one replica slot per service. The slot follows from the
`x-iroha-soracloud-affinity` header if the client sends it, and otherwise from
the client address. The method, path and query take no part. The header holds
1 to 128 visible ASCII characters. Torii refuses a malformed or repeated value
with 400, and never forwards it to the application. The header chooses only
among replicas that the request can already reach, so it grants nothing.

Replica disks are private. This gives the following consistency:

- While a slot serves, one key's reads see that key's earlier writes.
- Two different keys can meet different replicas, so one client may not see
  what another wrote.
- If the slot cannot serve, a `GET` or `HEAD` without a body goes to another
  healthy replica and can return older data. Every other request fails with
  503 instead of writing to a different disk.
- Clients behind one address share a slot. A client whose address changes can
  move to another slot. Send the header to avoid both.
- A change of the replica count moves keys.

Data that every client must see belongs in the ledger, not on a replica disk.

`iroha taira` proves that four distinct replicas answer by varying this header.
Varying the query does not change the replica.

### Limits

`[torii.soracloud_hosted_http]` and the `torii.soracloud_public_*` settings
have working defaults:

| Setting | Default |
| --- | --- |
| `soracloud_hosted_http.max_request_bytes` | 960 KiB |
| `soracloud_public_max_response_bytes` | 960 KiB |
| `soracloud_public_max_inflight` | 128 |
| `soracloud_hosted_http.max_inflight_per_service` | 16 |
| `soracloud_hosted_http.max_inflight_per_client` | 8 at the gateway and in each direction between nodes |
| `soracloud_hosted_http.body_read_timeout_ms` | 10 seconds |
| `soracloud_hosted_http.body_hold_timeout_ms` | 120 seconds |
| `soracloud_hosted_http.proxy_max_inflight` | 128 in each direction |
| `soracloud_hosted_http.proxy_max_inflight_per_service` | 16 in each direction |
| `soracloud_hosted_http.proxy_max_inflight_per_peer` | 32 in each direction |
| `soracloud_hosted_http.proxy_body_timeout_ms` | 15 seconds |

A peer message carries at most 960 KiB of body. Torii applies this ceiling to
local replicas too, because a client cannot tell where its replica runs. A
larger configured value has no effect.

The addresses of one IPv6 /64 count as one client, and so do all requests
without a client address. Behind a reverse proxy, list the proxy in
`torii.transport.trusted_proxy_cidrs`. Otherwise all its clients share one
address, and so one share.

A client and a service get the same share whichever node hosts the replica. A
request that goes to another node counts on the way there and again at the
hosting node. `max_inflight_per_client` must be smaller than
`torii.soracloud_public_max_inflight`, `max_inflight_per_service`,
`proxy_max_inflight_per_service`, `proxy_max_inflight_per_peer` and
`proxy_max_inflight`. Torii refuses other values, because one slow client could
then use up what others share.

Hosted requests hold their own permits on the receiving node and on the hosting
node. They never take permits from transactions, queries or other proxied
reads. A response body, including a stream, returns its permit when it ends or
after `body_hold_timeout_ms`. A client that leaves does not end a request that
another node executes. The request keeps its place on the way there until that
node has answered or the request's deadline has passed.

Streams such as `text/event-stream` work only when the replica runs on the
receiving node. The hosting node refuses to send one through a peer, with
`hosted_http_streaming_unsupported`. It answers the same way when a body is not
complete within `proxy_body_timeout_ms`. An application that needs live updates
through any node has to offer polling.

### Hosted HTTP status

`GET /v1/soracloud/status` reports one `inrou_readiness` object per service. Its
`slots` list has one entry for each desired replica:

- `state`: `Ready`, `Unassigned`, `HostUnavailable`, `EgressExhausted`,
  `Unreported`, `Hydrating`, `Degraded`, `Unavailable`, `ConfigOutdated` or
  `Unreachable`
- `reason`: text for people, absent when the slot is ready
- `validator_account_id` and `peer_id`: the assigned host
- `remaining_egress_bytes`: what the slot may still send in this reporting epoch

A host reports its health only when something changes, so an old healthy report
proves nothing about a host that has crashed. A slot is therefore `Ready` only
if the answering node can hand it a request now. It either runs the replica
itself with a matching listener, or it is connected to the host and is itself a
registered peer or a validator. Hosting nodes refuse what any other node
forwards, and `reason` then names the missing registration. Two nodes can give
different answers.

`topology` counts `desired_replica_count`, `assigned_replica_count` and
`healthy_replica_count` separately. If the ledger state of one service is
inconsistent, `service_errors` names that service and the others are still
listed. Do not plan placements from a snapshot with such an error, because the
hosts that the named service reserves are unknown.

`runtime_manager.snapshot` describes the node's own replicas without paths,
process ids, listener addresses or environment values. `hosting` is `Disabled`,
`Fenced`, `Hosting` or `Stopping`. A `Fenced` node is configured to host but
runs no guest, because it cannot prove that hosting is safe. `failed_services`
and `failed_apartments` name what the node cannot run. `last_pass_clean` is false
after an error of the node itself, while the node cannot start a guest, and
after the network refused one of the node's own transactions. The
reasons can name host paths, so only the node's log and its local snapshot file
show them.

The service configuration status is separate. Only an account that manages
Soracloud, or that holds a `Config` or `Release` grant for the service, can
read it.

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
