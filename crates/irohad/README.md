# Iroha Daemon (irohad)

The `irohad` executable package contains the `iroha3d` Iroha server (peer) binary. The binary is used to instantiate a peer and bootstrap an Iroha-based network. Portable, release-qualified production capabilities are compiled into the default daemon; runtime configuration controls deployment policy.

Pass the `--language <code>` flag to override automatic language detection for informational and error messages.

## Build

**Requirements:** a working [Rust toolchain](https://www.rust-lang.org/learn/get-started) (version 1.93.1), installed and configured.

Optionally, [Docker](https://www.docker.com/) can be used to build images containing any of the provided binaries. Using [Docker buildx](https://docs.docker.com/buildx/working-with-buildx/) is recommended, but not required.

### Build the default Iroha binary

Build the Iroha peer binary as well as every other supporting binary:

```bash
cargo build --release
```

The results of the compilation can be found in `<IROHA REPO ROOT>/target/release/`, where `<IROHA REPO ROOT>` is the path to where you cloned this repository (without the angle brackets).

### Add specialized features

To add optional features, use ``--features``. For example, to add the support for _dev telemetry_, run:

```bash
cargo build --release --features dev-telemetry
```

A full list of features can be found in the [cargo manifest file](Cargo.toml) for this crate. Explicit features are reserved for platform accelerators, preview providers, profiling/developer tooling, release evidence, and test/fault-injection lanes that cannot form one portable production build.

An Inrou worker has one stock daemon watchdog, the pinned bubblewrap launcher,
bubblewrap's private PID1 reaper, and QEMU. The watchdog retains an exact daemon
pidfd and worker cgroup handle; daemon death during startup or normal operation
kills the entire worker cgroup. QEMU's `exit-with-parent` remains enabled, and
forced shutdown kills the cgroup before reaping the watchdog. Qualification
must exercise the stock daemon's actual startup attestation and supervisor
termination, including namespace construction, before publishing a release.

### Disable default features

By default, the Iroha binary selects the `daemon` aggregate. It includes the portable Core and Torii production surfaces, full Halo2/STARK proof support, GOST and SM algorithms, event and metrics telemetry, schema endpoints, DAG recovery verification, HTTPS/WSS webhooks, and the bounded app/MCP API surface. To construct a deliberately reduced specialist library, disable the aggregate explicitly.

```bash
cargo build -p irohad_lib --release --no-default-features --lib
```

This flag can be combined with the `--features` flag in order to precisely specify the feature set that you wish.

### PQ enrollment on a newly founded Taira network

When the signed global NPoS genesis selects `sumeragi_pq_beacon` version `v1`,
each validator needs the ordinary ML-DSA-65 enrollment. Run this once in that
validator's private working directory after verifying the signed genesis and
the separate genesis and validator public keys.

```bash
iroha3d_taira enroll --network-id "$NETWORK_ID" \
  --genesis-authority "$GENESIS_PUBLIC_KEY" --validator "$VALIDATOR_PUBLIC_KEY" \
  --replicas 3 --retain-public-stock
```

By default each seat exports every decision. On a newly enrolled replica,
`--omit-decision-export` skips the redundant public decision files. Keep at
least one full export from genesis and an independent recovery copy for
Stock witnesses. All seats still need local vote, quorum, beacon and session
retention. See [the replica layout](../../docs/source/sumeragi_pq_archive.md#replica-decision-exports).

The example uses four validators. Exchange and authenticate only their public
`pq-finality/export/enrollment.norito` files. In each private working directory,
use the independently verified SHA-256, network ID and chain label to install the
same pins in signed committee order.

```bash
iroha3d_taira pins --genesis "$SIGNED_GENESIS" --genesis-sha256 "$GENESIS_SHA256" \
  --network-id "$NETWORK_ID" --chain "$CHAIN" \
  --enrollment "$SEAT_1" --enrollment "$SEAT_2" \
  --enrollment "$SEAT_3" --enrollment "$SEAT_4"
```

Check that all four `pq-finality/pins.norito` files are identical before authorizing
the inventory. The command refuses to replace a different file. Configure the
three vote mirrors before startup. A full node also needs the public PQ draw files
for replay. This launcher currently attaches that source only for enrolled validators.
See the [installation and recovery instructions](../../docs/source/sumeragi_pq_archive.md).

For the unsigned founding plan, `iroha taira race-plan --taira-foundation --pq-beacon`
takes the six heights, six qualification digests and output directory documented in
[Stock replay](../../docs/source/stock_replay.md). Before signing, run
`iroha taira check-race-fees --custom PATH` on the original custom parameters
object containing the single proposed `root_fees_v1`. Both commands run offline.

Keep custody and signing records local and current. Never roll the whole
directory back, overwrite it, or repeat enrollment after an interruption.
Startup checks the pins and binds the PQ ceremony directories before replay.
`enroll-taira` is reserved for the original network's BLS migration.

### Runtime checkpoint transport

`--receive-runtime-checkpoint-from <Torii-origin-or-package-URL>
--runtime-checkpoint-output <fresh-directory>` receives one immutable package and
runs the ordinary strict restore and H+1 replay on a temporary copy. Genesis and
network identity remain pinned by the local node configuration. The transferred
snapshot verification key authenticates artifact bytes; complete State authority
still comes from original certified history. The command does not start a node or
change the input configuration or its stores.

Requests use the configured node key for exact-network operator signatures. When
the remote endpoint also requires an API token, supply
`--runtime-checkpoint-api-token-file <absolute-private-file>`; the bounded secret
is read through the existing runtime credential custody reader and is never saved
in output. Artifact and memory bounds, `request_timeout_ms`, and the absolute
`transfer_timeout_ms` come from `[torii.runtime_checkpoint]`. The source serves
the fixed `/v1/runtime/checkpoint/{package,artifact,range,finish}` routes. The
receive command is exclusive with export, replay-only and other startup actions.

### Finite SoraFS repair rehearsal

The finite SoraFS repair diagnostic uses
`--check-replay --rehearse-sorafs-repair <canonical-signed-transaction.to> --repair-execution-time-ms <unix-ms>`.
It first restores and replays an isolated copy of retained history, then executes
the sole typed repair through the ordinary signed External transaction and Network
output owner. Its report includes fees, the complete hash-only World change inventory
for block-start and transaction phases, and unchanged committed roots after dropping
the overlay. The signed certificate must satisfy the production Taira boundary;
the command supplies no alternate network or authorization policy. It never creates
a signed block, votes, QC, history entry or State publication. Pipeline/Time phases
and full block finality remain outside this transaction diagnostic's qualification.

### Standalone beacon preparation

Every `iroha3d_taira beacon-bootstrap` command requires
`--credential-max-memory-bytes <positive-bytes>` before the subcommand. Configure
that explicit operation cap in the supervisor's launch arguments; the command
uses one pool for authenticated session custody and verification scratch and
preserves local capacity failures. It does not cap every raw DKG or encoding
buffer. The existing [beacon bootstrap contract](BEACON_BOOTSTRAP.md) records the
exact command and custody boundaries.

### Deployment runtime-provider launcher

`irohad_lib` provides the `irohad` library target; the `irohad` package owns the thin executable launchers. A deployment-owned binary can use the same
CLI/config/bootstrap path as the stock binary while supplying deployment-owned
signing, custody, authentication, transport, immutable-query, publication, and sealed
checkpoint adapters:

```rust
use irohad::IrohaRuntimeProviderRegistryV1;

fn run(registry: &dyn IrohaRuntimeProviderRegistryV1) -> irohad::ReportResult<(), irohad::MainError> {
    irohad::run_with_runtime_provider_registry(iroha_core::compiled_build_metadata!(), registry)
}
```

The registry receives an `IrohaRuntimeProviderBindingsV1` containing only the
display/routing chain ID, the exact genesis-derived `NetworkId` for daemon
catalogs, and an ordered set of public slot/handle/revision/policy-digest
bindings. Standalone services that never sign or validate transactions may
omit `NetworkId`. It does not receive the full node
configuration, validator key, provider credentials, API tokens, or private
evidence. Registry selection is a compile-time/launcher decision; the standard
launcher has no environment or config selector that dynamically loads
executable provider code.

The stock `iroha3d` binary does not embed deployment providers. With the default
empty binding catalog it starts without external adapters. With a non-empty
catalog it uses the stock local-broker client and fails before subsystem
startup if the broker or any exact requested role is
missing, substituted, stale, or unsupported.

For an installed global-beacon session, startup also authenticates the public
transcript against the committed network and ordered roster, then asks the
resolved signer for a non-signing custody attestation for the local session and
one-based seat. A provider for a different seat or a retired session cannot
pass startup. Fresh-network bootstrap can start before installation; height-bound
production readiness remains unavailable until the committed key and exact
runtime custody are present.

#### Pending beacon custody

`iroha3d beacon-prepare-custody` (also available in `iroha3d_taira`) consumes
canonical [`iroha app staking committee export-custody-evidence` output](BEACON_BOOTSTRAP.md#export-rotation-evidence)
plus independent `--network-id`, `--chain-id`, `--target-epoch` and
`--transition-id` pins. It requires the incumbent quorum's exact
`FinalizeGlobalBeaconKey` certificate and the selecting/current finality chain.
It prepares a restart credential and a public proof of possession for one
target seat. It cannot refresh the supplied chain tip, submit a transaction
or activate a session.

The pending share arrives as three canonical 32-byte scalar components on
owner-only disposable inherited FD 198, which is consumed and scrubbed. Existing
members also supply `--current-catalog` and the complete retained credential on
FD 200, which is read without modifying its file. The import verifies the exact
current session, authority generation and local seat. It carries the current
share into the new credential alongside the exact frozen target. A previous
attempt can be left in the old generation only after the certified selecting
boundary resolves it. The command rejects foreign seats, inconsistent current
bindings and any other session finalized after that boundary. `--handle`, `--revision`, `--chain-id` and `--output`
produce a strictly advanced catalog, private credential, public receipt and
`admit-seat.json` in a new fsynced generation directory through a no-replace
atomic rename. The exact pending share used in the credential proves custody
against the authenticated target generation and transcript. The receipt
includes the hash of this public operation. The
[seat owner submits it separately](BEACON_BOOTSTRAP.md#prove-each-target-seat).
The output parent must already exist under non-writable, non-symlink
ancestors. The command
never replaces an existing generation or changes a running provider. Deployment
must retain the other configured roles' credentials when assembling a complete
broker generation; the output catalog preserves their public qualifications.

Restart imports both sessions under the matched catalog revision and inventory
digest. The authenticated consensus boundary controls session selection and
retirement. Retention across scheduling epochs keeps the current authority's
credential. Each new generation contains at most the current and target
sessions. The public receipt records the preceding credential hash and the
retained incumbent session when present. Earlier immutable directories stay
intact. Keep them under the same custody controls as the running credential. Secret owners and final frame buffers are zeroized on drop;
this software custody does not establish allocator-wide erasure of temporary
codec allocations, process-memory compromise resistance or physical disk erasure.

An enabled Musubi provider-attestation journal projects its combined durability
seal, approval-only signer, and authenticated coordinator inventory as three
independent public bindings in exact slots 57, 58, and 59. Slot 57 exposes
separate authenticated small-record namespaces for the monotonic UNIX-time
floor and checkpoint head, plus immutable content-addressed checkpoint blobs;
one qualification covers that complete durability contract. The binding
catalog and resolved dependency set are all-or-none and contain no endpoint,
credential, token, or private key. Registry resolution snapshots each exact
production handle/revision/policy digest before and after qualification, but it
does not call readiness or perform a durability, signing, or inventory effect.
The stock broker does not implement these roles.

`ExternalSoftwareSignerMusubiProviderAttestationAdapterV1` supplies the concrete
approval-only software custody leaf for the existing injected signer role. Each
isolated service pins the network, provider, the canonical provider-owner and
completion-signer accounts each followed by its canonical controller, and the
governed policy ID/revision/predecessor/digest. Before any key operation, the
service decodes each controller within the Musubi account bound and requires it
to control the account beside it; member keys, weights and the threshold come
only from the bound completion-signer controller, and a mismatch is the
existing invalid-binding refusal. Provisioning imports a runtime-only key
through the existing encrypted-envelope owner after checking controller
membership. The adapter commits its fixed ordered endpoint/controller
set in the configured policy digest and requires every configured member on each
replay-stable operation. The service validates the complete typed payload and
persists its approval before returning; revocation and an exact retry survive
service restart. Generic rotation cannot replace a controller outside the pinned
owner. A finalized successor owner or policy requires independently provisioned
and qualified successor custody.

This leaf is injected through
`IrohaRuntimeDeps::with_sorafs_musubi_provider_attestation_approval_signer` and
uses the existing finalized-owner governed wrapper. It does not implement the
stock broker roles or activate publication routes. Tests use the real encrypted
service and journal for signing/restart controls and real Unix peer credentials
for rejection controls. Positive cross-UID socket deployment qualification still
requires separately administered service, client, and administrator accounts.
Software custody does not claim protection from privileged offline rollback.

These slots remain inert. Private daemon wrappers now pin the signer to its
configured adapter, chain/genesis/provider context, and finalized
`State::provider_owners()` value, and pin inventory calls and returned data to
their configured adapter and exact chain/genesis/archive/order scope, with
put/get restricted to the local provider. Neither wrapper is installed or
supervised. Because the stock broker does not support slots 57--59, ordinary
stock launch fails during pre-Tokio provider resolution. If an injected registry
resolves and qualifies the three roles, the shared `start_with_runtime_deps`
activation gate still rejects the journal before supervisor startup.

The inert capture foundation exposes request minting only through a doc-hidden
`NodeHandle` method. Its clone-shared marker identifies one process-local handle
incarnation with storage and an ingest outbox; restart creates a fresh marker.
The marker owns a non-resetting atomic take guard across handle clones. The
prepared daemon archive exposes its signed capture reader only as one movable
concrete value, and a private composer consumes it into a doc-hidden
non-generic coordinator retained on `Iroha`. Acquisition is reader-inert and
lazy binding retries that same reader/session after height-zero bootstrap; the
coordinator exposes no public operational surface and starts no child.
Same-head suppression is scanner-lifetime only. Reconciliation now performs a
qualified exact slot-59 read after fresh request verification and before
enqueue: an existing valid item with the exact request payload suppresses
admission, absence proceeds, and conflict or qualification failure fails closed.
Journal enqueue remains idempotent only while its key is retained because
delivered rows may be capacity-pruned. Concrete combined durability, signer,
and inventory adapters, broker readiness, effect-driver ownership, supervision,
and fault/chaos/platform qualification remain separate gates. Deployment must
also enforce one rooted
journal session for each exact external provider scope across machines, or an
equivalent authenticated provider-side session fence; the local OS lease
coordinates only processes sharing one state root.

The journal's raw checkpoint/CAS types, abstract store, transition engine, and
runtime constructor are crate-private, as is checkpoint-head orchestration. The
public root-fenced file store exposes no raw load/CAS operation. On Linux and
macOS its explicit initialization path proves the local cache empty and installs
the canonical empty external `H0`; ordinary open requires an existing `H0` or
later head, never initializes from local bytes, and consumes the store only
after matching chain/genesis/provider plus the exact retained journal-policy
digest. Canonical domain-separated hashes bind that scope and every
predecessor-linked head record.

A mutation exactly reads back an immutable content-addressed checkpoint blob,
then the external head CAS, before advancing the local two-slot cache. The
external head/blob remains authoritative after local rollback: only an exact
direct predecessor proved by the retained predecessor record and blob can be
repaired forward; deeper rollback, ahead/fork, missing, or substituted state
fails closed. The separate sealed time floor bounds the checkpoint timestamp.
The external-to-local window is protected by a nonblocking process and
cross-process lease on the two-slot initialization lock whose exact identity is
committed in the immutable slot headers. Contention returns unavailable,
cancellation releases the lease, and exact retry completes recovery. Other
platforms fail closed, and this runtime remains inert and unwired in stock
`irohad`.

There are two supported injection boundaries. A deployment-owned embedding
binary can statically link this crate, keep credentials inside reviewed
provider implementations, and call `run_with_runtime_provider_registry`.
Standard `irohad` startup instead projects the non-secret configured binding
catalog and, when that catalog is non-empty, creates the stock authenticated
local-broker client registry before starting Tokio or node-owned durable state.
The public `[runtime_provider_broker].endpoint_path` selects that registry's
Unix socket; the default is the packaged Linux or macOS path. Configuration
rejects relative, ambiguous, oversized, or wrongly named paths before provider
resolution. Connection and server bind still require exact service UID, socket
mode, inode, and safe ancestor ownership.
An explicitly injected registry remains authoritative. There is no
process-global registry, plugin loader, environment selector, or executable
provider selector in configuration.

When finalized moderation is enabled, that same catalog projection also
qualifies the configured strict-ingress handle, revision, and public-policy
digest against Torii's fixed V1 ingress binding. This happens before the stock
broker client or an injected registry is invoked, and therefore before Tokio
or node-owned durable state exists. The in-process ingress is intentionally not
an external broker slot; missing, substituted, stale, zero-qualified, or
test-marked configuration fails the common launcher preflight, while the live
adapter remains requalified at Torii construction and around every operation.

The source tree provides `RuntimeProviderBrokerDeploymentV1` as the standard
deployment assembly around the injected `serve_runtime_provider_broker_v1`
server boundary. `RuntimeProviderBrokerExecutableV1` adds the common process
shell: a two-public-argument `RuntimeProviderBrokerExecutableArgsV1` CLI
(`--catalog` and required `--broker-policy`), secure
bounded canonical-catalog and TOML-policy loading, redacted failures, supervisor-owned
readiness/lifecycle hooks, and SIGINT/SIGTERM shutdown. Its
`RuntimeProviderBrokerBackendRegistryV1` receives only the sanitized non-empty
public catalog, and the assembled launch performs exact live server
qualification before readiness. Deployment and server APIs receive the complete
parsed `actual::RuntimeProviderBroker` policy. The standalone public TOML file
contains that table's fields directly; it is root-owned, read-only, single-link,
and bounded to 16 KiB. Its `observer_operation_timeout_ms` defaults to 15000
and accepts 1..=15000 with no environment override. The original deadline
starts before admitted observer dispatch and spans reply publication. A
synchronous provider cannot be cancelled in flight, and late output is rejected.
The server accepts canonical non-empty client subsets of that catalog so the
stock daemon and packaged standalone services can share one configured endpoint;
the handshake requires the same exact genesis-derived `NetworkId` and every
binding byte-for-byte, and a session cannot invoke a provider outside its
authenticated subset. The packaged `sorafs_governance_dag` launcher therefore
requires `--chain-id`, `--network-id`, and `--broker-endpoint`. Deployment launchers can
handoff that projection without sharing `actual::Config` by calling
`IrohaRuntimeProviderBindingsV1::export_canonical_v1`; the broker side loads it
with `load_canonical_v1`, or uses
`load_runtime_provider_broker_catalog_file_v1` for the process shell's secure
absolute-path handoff. The explicitly versioned canonical Norito artifact is
bounded, non-empty, strictly ordered, and contains only the chain identity plus
the mandatory exact `NetworkId`, public handles, identities, revisions, bounds,
and policy digests already held by the sanitized projection. The common CLI has
no plugin, private-key, credential, or test-provider argument; Linux and macOS
use the required validated authenticated endpoint, while Windows
and other platforms fail before catalog filesystem access because V1 has no
equivalent authenticated transport.

The common shell does not supply provider implementations. The stock external
software signer supplies its supported roles through supervisor-provided
credentials; deployments needing other backends link a reviewed concrete
registry into a binary that parses `RuntimeProviderBrokerExecutableArgsV1` and
calls `RuntimeProviderBrokerExecutableV1`. Credentials stay inside those
provider objects. The feature-isolated `iroha_test_runtime_provider_broker`
qualifies disposable peer networks with the same canonical credential decoder
and broker server. It takes one exact bundle through inherited standard input
and never appears in shipping builds. Client wiring or an empty registry alone
does not qualify a production adapter.

Registry resolution itself validates the sanitized binding catalog and rejects
missing or unrequested dependency objects. It cannot independently attest to a
trait object. The following service-owned startup boundaries provide the actual
qualification:

- Moderation quarantine, transparency PRF/release anchors, the Governance DAG
  signer and public-service adapters, appeal finance, moderation runtime,
  the evidence viewer's WebAuthn/grant/signer/erasure providers and
  authoritative checkpoint store, PoP, PoTR, gateway ACME/feed transport,
  reputation publication/delivery, hedging/billing, and the provider-ingest
  source pool, signer resolver, and checkpoint store compare configured or
  deterministically derived public identities and recheck them around use.

- The reputation finalized query is not an injectable registry object. The
  daemon opens the configured bounded archive, performs exact zero-gap
  reconciliation against Kura before Sumeragi starts, applies the configured
  live-lag barrier, and installs that same archive in the Sumeragi executor
  apply path (`iroha_core::sumeragi::executor`).
  Every fresh height is captured after Kura finality and the durable WSV
  checkpoint but before live State publication; an archive failure makes the
  committed transition restart-required.

- The provider-ingest completion signer accepts only the configured session
  chain and expected owner, an `Instructions` executable containing exactly one
  non-zero `CompleteReplicationOrder`, and the exact retained signer-policy
  lineage, assignment revision, and finalized anchor. Broker admission and
  request/result validation, plus the durable outbox, reject alternate
  executables, extra instructions, proof attachments, even-empty multisig
  sidecars, invalid signatures, and any context substitution.

- The central launcher converts the four configured proof-outcome, repair,
  reserve/rent, and orderbook identities into immutable Torii bindings, then
  wraps each raw registry provider in a role-specific qualified facade before
  any subsystem receives it. Missing, unexpected, role-confused, substituted,
  stale, test-marked, or drifting providers fail resolution.

- Stream-token signing checks the configured production handle, Ed25519 public
  key, non-zero adapter revision, and public-policy digest.
  Both startup qualification probes are individually identity-fenced, and every signing
  operation rechecks the exact qualification and handle/key binding before and
  after the external call before verifying the returned signature.

- Provider-ingest source and resolver adapters check independently configured
  production handles, non-zero revisions and public-policy digests, the fixed
  source inventory, bounded readiness, and resolved signer identity. Startup,
  every worker probe, each fetch, and each signer resolution recheck the exact
  role-specific qualification before and after provider work.

Governance DAG signed-HTTP head CAS authentication and sealed monotonic
checkpoint/publish-intent storage are separate required registry slots. When the
service is enabled, irohad qualifies their exact stable handles, revisions, and
public-policy digests before Sumeragi startup, then prepares and supervises the
service from the already resolved config view. The head adapter must return a
live `GovernanceDagRequestIngressQualificationV1` matching the exact configured
`GovernanceDagRequestIngressBindingV1`, exposed by
`head_request_ingress_binding()`. The only
accepted ingress contract is an exclusive authenticated receiver backed by one
shared sealed atomic replay namespace for the complete replica set through
envelope expiry. The service rechecks identity around every authenticated
request and sealed CAS operation.

The publisher needs no external object store and publishes the public head only
through signed-HTTP strong-ETag CAS. Its mirror retains the protocol-fixed suffix
of at most 65,536 blocks and 512 MiB of canonical source bytes. A sealed intent
owns the derived mirror candidate; checkpoint/source recovery must reproduce its
exact digest. Blocks that leave the suffix are first written to digest-linked
archive files in the service state directory and read back. The mirror's
loopback listener serves retained blocks by block CID and archives by BLAKE3
digest. A missing or damaged archive fails closed until the operator restores the
exact file.

Preparation also yields the service-owned authenticated mirror-read capability.
The launcher installs it into the embedded `NodeHandle` exactly once, before
spawning the service task or sharing the first node clone. Installation checks
the logical and retained physical producer root, the configured and retained
signer identity/qualification/peer/key, the sealed-checkpoint-store binding,
the reader-retained service-state root, and the existing typed mirror store.
Any mismatch is startup-fatal. Every mirror read authenticates the current typed
store and sealed checkpoint under the runner's readiness epoch; reconciliation
failure or runner exit withdraws all retained readers. Torii reads publication,
runtime, and mirror authority through these path-free typed snapshots.
The stock Governance DAG binary likewise has no built-in credential loader;
deployment launchers inject a
`GovernanceDagServiceRuntimeProviderRegistryV1` through the library entrypoint.

The stream-token source-side identity gap is closed. Production readiness still
requires a genuine deployment-owned signer matching that exact public binding
and multi-replica rotation/revocation/failover evidence. Likewise, moderation
strict-ingress preflight does not provide the real external moderation signer,
settlement, publication, notification, archive, or multi-replica deployment
evidence required for production readiness.

Stream-token gateway admission uses the native consensus owner. Enabled issuance requires
`stream_tokens.admission_native` with distinct direct Ed25519 operator, observer and reputation-recorder accounts,
owner-only credential paths, explicit operator/observer fee intent and declared UTC uncertainty in `0..=5000` ms.
The admission handle and policy revision/digest pin the governed policy. Startup performs a
live qualification; each operation authenticates its exact purpose and current permissions.
The local configured qualification is only an identity pin. External gateway broker providers
are retired, and daemon launch rejects injected gateway admission providers.

The same native owner supplies reputation delivery directly; it does not activate the broader
reputation publication or PoR runtime. The original admitted source retains the full governed
Append payload, including its fee intent and finite lifetime. A preloaded recorder credential
signs only an opaque current Core delivery capability. Queue presence is a readiness hint;
an independently verified terminal disposition must precede success and acknowledgement.
Expired or governance-cancelled sources can drain their original row, while Accepted serving
requires Delivered. Recovery preserves the original payload and deadline. The independent
`admission_reconcile_interval_ms` defaults to 1,000 ms and accepts `1..=60000`.

`admission_operation_timeout_ms` defaults to 30,000 ms and accepts `1..=60000`. Its absolute
deadline starts before the worker queue and covers admission, callback reconciliation,
acknowledgement and final Serving confirmation. That confirmation requires the original
physical attempt and an acknowledged, unexpired original lease. Expiry maintenance is bounded;
permanent native execution history owns exact acknowledgement/release replay. The publication
fence encloses the immediate synchronous admission handoff. HTTP transport runs afterward.

The token issuer's receipt journal uses the shared `iroha_fs` owner on Unix and Windows.
It retains exact path and lock identities, consumes each bounded writer into an opaque sealed
reader, and preserves interrupted writes and no-replace publication evidence. One configured
`signer_journal_inventory` pool funds complete scans, pinned receipts and rereads; see the
[source accounting](src/signer_operation/journal/inventory_budget.md) for native probe,
allocation and handle limits. The token issuer no longer has a Unix-only startup branch.
Native Windows custody and installed runtime qualification remain required, along with the
separate platform requirements of other SoraFS services.

The combined candidate still needs runtime validation and multi-replica recovery. Component
coverage does not qualify the complete native service graph, cold registry fetches or deployed
ingress. Native release matrices, the complete 64 MiB fetch-process RSS bound and reference-host
p95 startup/deployment measurements remain separate gates in the
[developer goals](../../specs/kagami_mochi_devex_goals.md).

## Configuration

A local development network needs no configuration: `kagami localnet up` starts and
verifies four validators. A network of separate machines takes three steps, and no
validator private key leaves its host.

1. On every validator host, create the node directory:

   ```bash
   kagami node init --dir ./node --public-address 203.0.113.7:1337
   ```

   This writes the BLS validator key, the SoraNet transport key and the streaming
   identity key to `node/secrets/` (owner-only) and a starter `node/config.toml`, and
   prints `validator: PUBLIC_KEY@HOST:PORT=POP_HEX`, the node's roster entry with its
   proof of possession. Send that line to whoever creates the network.

2. Collect the lines of an exact `3f + 1` set of validators (4, 7, 10, ...) and create
   the network:

   ```bash
   kagami network create --out-dir ./network \
     --validator "$VALIDATOR_A" --validator "$VALIDATOR_B" \
     --validator "$VALIDATOR_C" --validator "$VALIDATOR_D"
   ```

   Every key must be BLS-normal with a valid proof of possession at a distinct address.
   The command signs genesis with a fresh genesis key and writes the four files to
   copy to every node: `network.toml`, `genesis.signed.nrt`, `genesis.expected_hash`
   and `nexus-amx-context.v1.bin`. The last file lets `--check-config` name exact
   configuration fields when they differ from signed genesis. It also
   writes `genesis.public_key`, the config-bound `genesis.json`, and `client.toml` for an
   operator account that holds the network's XOR and its administrative permissions. The
   genesis and operator private keys stay in the owner-only `network/secrets/`.
   `--chain-id` names the chain (a fresh UUID by default), `--consensus-mode npos`
   selects NPoS, and `--torii-url` sets the Torii API the operator client dials.

3. Copy the four shared files into every node directory, validate it, and start the
   validator. On the first boot of a brand-new network, pass
   `--sumeragi-assert-fresh-key` once; without it, keys that never signed for the chain
   wait for running peers to anchor them, and a new network never starts (never pass it
   after losing node data):

   ```bash
   iroha3d --config node/config.toml --check-config
   iroha3d --config node/config.toml --sumeragi-assert-fresh-key
   ```

The node's own `config.toml` names only its identity and listeners, and includes the
shared file:

```toml
extends = "network.toml"
data_dir = "."
public_key = "ea0130..."

[network]
address = "0.0.0.0:1337"
public_address = "203.0.113.7:1337"

[torii]
address = "127.0.0.1:8080"
```

`network.toml` carries the `chain`, the full `trusted_peers` roster with
`trusted_peers_pop`, `[genesis]` and every consensus-bound section the genesis was
signed with:

```toml
chain = "6b0f3e9a-..."
trusted_peers = [
  "ea0130...@203.0.113.7:1337",
  "ea0130...@203.0.113.8:1337",
]
trusted_peers_pop = [
  { public_key = "ea0130...", pop_hex = "..." },
  { public_key = "ea0130...", pop_hex = "..." },
]

[genesis]
public_key = "ed0120..."
file = "genesis.signed.nrt"
expected_hash_file = "genesis.expected_hash"

[nexus.fusion]
exit_teu = 50000000
```

The signed genesis binds `chain` and the consensus settings in `nexus`, `gov` and
`oracle`, including Parliament TLE limits. The three slots of the removed Parliament
signer-provider binding are always absent, and no setting can fill them.
Changing a bound setting locally causes a signed genesis policy mismatch at startup.
To join a network created some other way, put its chain,
roster, `[genesis]` and the consensus-bound sections its reference node configuration
sets into `network.toml` (Kagami localnets set `[nexus.fusion] exit_teu`).
Pipeline, ZK and fraud validity policies come from committed parameters or protocol
defaults; their node-local resource settings do not need to be copied for these digests.
Everything else defaults: Kura, snapshot, DA, SoraFS, SoraNet and Torii state paths
derive from `data_dir`; the transport and streaming public keys derive from their
private keys; the streaming codec uses the rANS tables compiled into `iroha3d`; and
governance and VPN accounts keep their defaults for any `chain_discriminant`.
Addresses are plain `host:port` (the checked `addr:host:port#CRC` form is also
accepted).

`network/client.toml` dials `http://127.0.0.1:8080/` unless `--torii-url` names another
validator's Torii API; `kagami node init` binds Torii to loopback, so pass
`--api-address` there to reach a node from another machine.

The sections below cover custom key custody and the complete file format.

### Generating Keys

Generate a new key pair for every non-testing deployment. Validator consensus
identities use BLS-normal keys and a Proof-of-Possession; client and transport
identities typically use Ed25519. The provided
[`kagami`](../iroha_kagami/README.md) tool writes keys directly into an
owner-only custody directory. For a validator identity:

```bash
cargo run --bin kagami -- keys --algorithm bls_normal --pop \
  --out-dir ./validator-key-custody
```

Kagami creates a fresh owner-only directory containing `public.key` and
`private.key`, plus `pop.hex` for this command; it never prints the private key
to standard output. To see the available options, run
`cargo run --bin kagami -- keys --help`.

**NOTE**: The `kagami` binary can be run without `cargo` using the `<IROHA REPO ROOT>/target/release/kagami` binary.
Refer to [generating key pairs with `kagami`](../iroha_kagami/CommandLineHelp.md#kagami-keys) for more details.

### Configuration file

See the current [peer configuration reference](https://docs.iroha.tech/reference/peer-config/params.html)
for the complete parameter list and examples.

`--config` accepts a custom flat file or a compact profile node file (one that
sets `profile`, `validators` and `data_dir`). `role` defaults to `validator`;
use `observer` or `lane_validator` explicitly. The profile supplies the network
discriminant, and the role supplies `sumeragi.role`; neither is repeated in a
profile node file. Start with [the validator example](../../configs/validator.example.toml).
Both forms are read through
`iroha_config::node_config`; a profile node file is layered over its compiled
profile, may set only the per-node keys, and must not be combined with `--sora`.
`--config-blake3` binds the exact bytes of either kind of file.

An observer authenticates with its own peer key and synchronizes certified
blocks. It supplies no voting key to the global or lane drivers, even if the
network later elects that identity. Start it without a beacon credential or
`--sumeragi-assert-fresh-key`. Before assuming an elected seat, stop the
observer and start the validator with the same identity and data directory.
Keep all safety records. A validator joining a running chain anchors through
peer probes and can sign only for a committee that includes its key.

### Node secrets

When the configuration sets `data_dir`, the stock `iroha3d` reads its runtime
secrets from fixed files under `<data_dir>/secrets/` (`irohad::node_secrets`):

- `runtime_signer.key`: the Soracloud runtime signer, one canonical Ed25519
  private multihash and a newline (71 bytes). It is required when
  `soracloud_runtime.submission.signer` is configured (which `production_mode`
  requires). That binding must carry this key, its account as `authority`, the
  handle `software://iroha/node-secrets/runtime-signer/<public key hex>`,
  `revision = 1` and the policy digest
  `iroha_config::parameters::actual::node_runtime_signer::policy_digest_v1()`.
- `beacon.cred`: the global-beacon seat credential, loaded when present on a
  validator. Its provider binding comes from the credential header; a configured
  `sumeragi.global_beacon_partial_signer_provider_*` binding must equal it.
- `authority/onboarding.key`: checked for custody and matched to
  `torii.account_onboarding.authority` when onboarding reads it from that path.

Every file must be a regular file with one link, owned by root or the daemon user,
readable only by its owner, of its exact record size, and reached through
directories that are neither symlinks nor group/world-writable. The path is walked
as written: only root-owned system links in root-owned, non-writable directories
(such as macOS `/var`) are followed, so a symlinked `data_dir` or `secrets`
directory is refused. `--check-config` and `--check-storage` never open these files.

The key files the configuration itself names under `<data_dir>/secrets/`
(`validator.key`, `transport.key`, `streaming.key` and `authority/*.key`) pass the
same custody checks whenever the node file is loaded, before the configuration
parser reads them; `--check-config` and `--check-storage` do read those.

The SoraNet transport and streaming identities are node-local: the validator key
certifies the transport key at every handshake, and the streaming key only
encrypts this node's session snapshots. When the configuration reads
`transport.key` or `streaming.key` only because `data_dir` completed its path (no
inline key, explicit key file or configured public key) and the file is missing,
the first load of the node file (a start or a check) creates it with a fresh
Ed25519 key: create-new and owner-only, in an owner-only `secrets` directory that
is created when absent. The path and public key go to stderr. An existing file is
never replaced, and `validator.key` is never created.

Deployment launchers that supply their own runtime-provider registry
(`iroha3d_taira` until the cutover) do not use `node_secrets`.

### Compatibility probes

Run these with a new binary before it replaces an old one:

- `iroha3d --config <file> --check-config --json` prints the handshake- and
  genesis-bound values of this build and configuration as one Norito JSON object
  (`config_fingerprint`, `protocol_version`, `wire_schema_hash`,
  `nexus_policy_digest`, `host_profiles`, `execution_policy_hash`,
  `nexus_amx_context_hash`, plus `status`). Genesis-bound values are `null`
  while the signed genesis is not available locally.
  A ready report and the live P2P hello use the same signed genesis
  `execution_policy_hash`. The Makoto observer derives it from that same block.
  Regenerate observer profiles that contain a zero placeholder. Peers refuse
  a zero or differing digest before exchanging consensus messages.
- When this configuration derives other policy commitments than the signed
  genesis, `--check-config` fails with a signed genesis policy mismatch. With the
  network's `nexus-amx-context.v1.bin` (Kagami writes it beside
  `genesis.signed.nrt`) next to the configured genesis file, the report lists
  each differing Nexus field with both values, such as
  `nexus.fusion.exit_teu: signed genesis 50000000, this node 6000`. The file is
  used only when its hash equals the signed commitment. A mismatch outside the
  Nexus/AMX context comes from `chain`, `gov`, `oracle` or the
  other `nexus` service sections.
- `iroha3d --config <file> --check-config --check-safety-record` takes the
  stopped Kura store lock and checks the original signed genesis and the
  validator's stored Sumeragi records. It prints `root_height` and `records`
  as JSON. A reserved signing height can exceed the committed height. This
  read-only check does not install keys or establish readiness to sign.
- **Commissioned Taira** uses the original predecessor archive and foundation
  checkpoint. The storage probe authenticates that history on a temporary copy
  and compares the durable tips. Replay requires Strict snapshot restore,
  no replacement `genesis.file` and a current-format snapshot above the last
  archived block and below the durable tip. Its certified successor must be
  available. There is no replay from genesis on that network. A successful
  probe alone cannot authorize a [governed transition](../../specs/account_id_commitment.md#92-owner-decision-and-taira).
- On original Taira, `--export-taira-history <new-directory>` with the offline
  replay exports the original Kura frames and the restored replay index. It
  requires the first snapshot after the archive boundary and a matched
  certified successor.
- For other networks, `iroha3d --config <file> --check-storage` inspects a stopped node's store:
  it opens Kura in emergency-Fast mode (taking the store-root lock, so a store
  owned by a running node is refused), decodes every retained block body with
  this build, checks each against the hash journal and its parent, and prints
  `{tip_height, tip_hash}`. It exits nonzero when the store cannot be read, and
  never writes to the store. Snapshot restore needs a snapshot's certified
  successor and the certified chain below it, so `--check-replay` checks it on a
  copy of the store.
- For other networks, `iroha3d --config <file> --check-replay` replays a stopped node's store (or an
  immutable copy of it) with this build. It opens the store as `--check-storage`
  does, authenticates signed genesis against the configured trust anchor, copies
  the whole store (every file but its lock) into the system temporary directory
  (it needs free space for a copy of the store) and releases the original, restores
  the newest snapshot on the copy as a Strict startup does or re-executes signed
  genesis, and re-executes every later block, comparing each result with its
  certificate. Blocks at or below
  `snapshot.upgrade_checkpoint` are never re-executed. Progress goes to standard
  error; the last line of standard output is
  `{tip_height, start: {height, source}, replayed_to, outcome, divergence,
  missing_height}` with `outcome` `matched`, `diverged` (the first block whose
  result differs, its first differing commitment component such as
  `world_state_root`, both values and every differing component) or
  `missing_history` (the first height whose body the store no longer holds), or
  `empty` (the store holds no blocks, so nothing was replayed). It exits nonzero
  unless it replayed blocks and every one matched, and never writes to the
  store, the snapshot directory or the tiered-state directory.
- `--check-replay --export-runtime-checkpoint <H> --runtime-checkpoint-output <new-directory>`
  exports an already retained checkpoint after matching the stopped store's native replay.
  The new private directory contains the unchanged signed checkpoint, a sparse Kura store with
  certified prefix proofs and actual H+1, and a final `checkpoint-transfer.json` inventory.
  Direct read-only restore uses the exporter's public snapshot key and Merkle chunk size.
- `--check-replay --axt-issuance-request <request.json> --axt-issuance-output <new-file>`
  exports one finalized source call and the current issuing authority after a matched replay,
  for [issuing AXT spends](../../specs/amx.md#issuing-spends). The closed JSON request has
  `schema` (`iroha.axt-issuance-export-request.v1`), `network_id`, `source_height`,
  `source_tx_index`, `source_call` and `target` (`dataspace_id` and `code_hash` of the deployed
  contract that will redeem). The call must contain one or two equal transfers of one asset. The
  output needs an existing owner-private parent outside every node and configuration store. The
  command prints the transfers, issuer, next handle counter and SHA-256, uses no issuer key and
  signs nothing. The file contains all quantity effects of the call, including fees.
- `--receive-runtime-checkpoint-from <Torii-origin> --runtime-checkpoint-output <new-directory>`
  downloads a served package and checks the complete State at H and actual H+1 on a Strict copy.
  With `snapshot.mode = "read_write"`, the recipient signs an immutable copy of H with its own
  snapshot key and verifies a second restart with its local Merkle chunk size. With `"readonly"`,
  set `snapshot.verification_public_key` and `snapshot.merkle_chunk_size_bytes` to the reported
  `restart_verification_key` and `restart_merkle_chunk_size_bytes`. Disabled restoration is refused.
  After success point the joining node's snapshot and Kura paths at the output's `snapshots/` and
  `kura/` children. Use Strict startup with the independently pinned genesis, matching network
  policy and initial catalog. The command leaves the configuration file unchanged. Omitted bodies
  remain unavailable to body and transaction queries. See the
  [source contract](../../specs/runtime_upgrades.md#portable-checkpoint-transfer) for qualification.

`lifecycle.exit_on_stdin_close = true` makes the daemon shut down cleanly when
its standard input reaches end-of-file; a local supervisor sets it and holds the
other end of the pipe.

## Deployment

You may deploy Iroha as a [native binary](#native-binary) or by using [Docker](#docker).

### Native binary

1. **Build the binaries.**

    ```bash
    cargo build --release -p irohad --bin iroha3d
    cargo build --release -p iroha_kagami
    ```

2. **Stage a runtime directory.** Copy the release binary and the closest
   configuration template (the Sora Nexus profile ships under `defaults/nexus/`):

    ```bash
    mkdir -p deploy/peer
    cp target/release/iroha3d deploy/peer/
    cp defaults/nexus/config.toml deploy/peer/config.toml
    cp defaults/nexus/genesis.template.json deploy/peer/genesis.template.json
    ```

    Adjust the file layout if you prefer another location. `irohad` resolves
    relative paths from the directory that contains `config.toml`. The checked-in
    Nexus source is intentionally not a `RawGenesisTransaction` and cannot be
    signed or selected by `[genesis]`. Materialize it with the network's explicit
    canonical XOR asset definition, then embed the final ordered BLS topology and
    proofs of possession before signing. Do not substitute Taira validator keys
    or Taira's XOR asset ID.

3. **Provision keys and network settings.**

    - Generate a validator key pair into a fresh owner-only custody directory:

      ```bash
      cargo run --release -p iroha_kagami -- \
        keys --algorithm bls_normal --pop \
        --out-dir deploy/peer/validator-key-custody
      ```

    - Update `config.toml` with the new `chain` and the canonical records from
      `validator-key-custody/{public,private}.key`, plus the `trusted_peers` you
      expect in your initial topology and the matching `pop.hex` entry in
      `trusted_peers_pop`. Ensure each peer advertises a unique
      `network.address`/Torii port pair.

4. **Generate and sign the genesis block.**

    - Materialize the reviewed source. An NPoS source also takes the network's
      explicit canonical XOR definition; a permissioned source takes none:

      ```bash
      cargo run --release -p iroha_kagami -- \
        genesis materialize deploy/peer/genesis.template.json \
        --xor-asset-definition-id <XOR_ASSET_DEFINITION_ID> \
        > deploy/peer/genesis.json
      ```

    - Sign the manifest to obtain the Norito block (`.nrt`) that the daemon
      expects:

      ```bash
      cargo run --release -p iroha_kagami -- \
        genesis sign deploy/peer/genesis.json \
        --topology '<FINAL_VALIDATOR_PEER_ID_JSON_ARRAY>' \
        --private-key-file <MODE_0600_GENESIS_PRIVATE_KEY_FILE> \
        --expected-public-key <GENESIS_PUBLIC_KEY> \
        --bound-manifest-out deploy/peer/genesis.json \
        --out-file deploy/peer/genesis.signed.nrt \
        --expected-hash-out deploy/peer/genesis.expected_hash
      ```

      Then edit `config.toml` so that the `[genesis]` section references the
      signed block:

      ```toml
      [genesis]
      file = "genesis.signed.nrt"
      manifest_json = "genesis.json"
      public_key = "<GENESIS_PUBLIC_KEY>"
      expected_hash_file = "genesis.expected_hash"
      ```

      See `crates/iroha_kagami/CommandLineHelp.md` and the
      [public genesis reference](https://docs.iroha.tech/reference/genesis.html)
      for additional subcommands such as `validate` and `embed-pop`.

5. **Start an Iroha peer.** Point the daemon at your staged configuration (add
   `--sora` when using the Nexus profile from `defaults/nexus/`):

    ```bash
    cd deploy/peer
    ./iroha3d --config ./config.toml
    # or, for the Nexus demo profile:
    ./iroha3d --sora --config ./config.toml
    ```

    Repeat the validator configuration/key steps for every peer and provision
    the same signed genesis block plus exact bound manifest on every peer with
    empty storage. Genesis is a local startup trust artifact and is not fetched
    from another validator. To tolerate _f_ Byzantine faults the network must
    contain exactly _3f + 1_ validators with mutually listed `trusted_peers`
    entries.

### Docker

Run the disposable four-validator Compose check from a clean checkout on
Linux with Bash, Python 3.11+, Docker Buildx and Compose v2. Set
`IROHA_RUST_BUILDER_IMAGE` and `IROHA_RUNTIME_IMAGE` to the approved
Debian-based builder and runtime references, each pinned by `@sha256` digest.
The Docker daemon must be able to bind-mount your temporary directory.
From the repository root, build the committed source and check the local image
revision before starting the validators.

```bash
(
  set -euo pipefail
  python3 scripts/validate_release_image_bases.py \
    --builder "${IROHA_RUST_BUILDER_IMAGE:?set the pinned builder image}" \
    --runtime "${IROHA_RUNTIME_IMAGE:?set the pinned runtime image}"
  revision=$(git rev-parse --verify 'HEAD^{commit}')
  image="iroha-compose-candidate:$revision"
  git archive --format=tar "$revision" | docker buildx build --load --tag "$image" \
    --build-arg "IROHA_RUST_BUILDER_IMAGE=$IROHA_RUST_BUILDER_IMAGE" \
    --build-arg "IROHA_RUNTIME_IMAGE=$IROHA_RUNTIME_IMAGE" \
    --build-arg "IROHA_GIT_COMMIT_HASH=$revision" \
    --build-arg "VERGEN_GIT_SHA=$revision" -
  actual=$(docker image inspect --format '{{ index .Config.Labels "org.opencontainers.image.revision" }}' "$image")
  [[ "$actual" == "$revision" ]] || { echo "Image revision mismatch" >&2; exit 1; }
  bash scripts/check_docker_compose.sh "$image"
)
```

By default, the [check](../../scripts/check_docker_compose.sh) regenerates all three
`defaults/docker-compose*.yml` samples with the image's Kagami, compares their
bytes and runs `docker compose config`. It supplies paths for the signed
genesis, public key, expected hash and `IROHA_PEER0_CONFIG_FILE` through
`IROHA_PEER3_CONFIG_FILE`. The seeded samples use public demo identities.
Their `build` paths alone cannot supply the four required build arguments.

For startup the check uses a separate fresh `kagami localnet generate` bundle.
`kagami docker` verifies the signed genesis and validator roster, projects
the peer configs and mounts the owner-only node directories. Compose uses
the same local image without pulling or rebuilding it. The check waits for
health and removes the temporary project and bundle on exit. To keep a
private project without starting it, pass `--prepare NEW_DIRECTORY` before
the image name. See [Prepare a localnet](../iroha_kagami/docs/swarm.md#prepare-a-localnet)
for the persistent project and the inputs for seeded development samples.

### Native publication pin custody

`NativeMusubiPinCoordinatorV1` uses the portable wallet journal for exact source,
unsigned payload, signed envelope and permanent exposure custody. Each effect
follows an actual signed native Check round; ordinary Queue admission and native
Advance CAS remain authoritative. Reopen never creates a session or renews the
original UTC, Nexus fee or round authorization. Cancellation preserves originals
for read-only recovery. Native pin pricing is separate from those Nexus ceilings.
The concrete storage backend, complete three-provider publication and physical
Queue allocation qualification remain required before activating this path.

The supervised native AMX relay uses explicitly funded account routes and the
existing durable workflow journal. Private destinations require a dedicated
`recovery_authority` and `recovery_account_config` for Settle and Global
handoffs, independently funded from the Prepare signer. Configuration, trust pins and the
Prepared delivery boundary are specified in [native AMX relay](../../specs/native_amx_relay.md).

For disposable network tests, `iroha_test_amx_crash` shares the
`test-network-disposable-broker` build feature. Only this launcher reads
`IROHA_TEST_AMX_CRASH_JOURNAL` (the absolute journal directory),
`IROHA_TEST_AMX_CRASH_NETWORK` (the destination network ID) and
`IROHA_TEST_AMX_CRASH_CUT` (index 0–9 in [the publication table](src/amx_relay/crash.rs)).
At the selected publication the child atomically records the workflow ID in an
owner-only sibling file named `<journal>.crash-<index>` and exits with code 71.
Recovery uses the ordinary daemon and the original journal. The receipt identifies
the interrupted workflow and carries no evidence of ledger execution.
