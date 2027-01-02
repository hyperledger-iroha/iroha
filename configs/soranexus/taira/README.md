# Taira

Taira is SORA's persistent public testnet. Its public Torii MCP endpoint is
`https://taira.sora.org/v1/mcp`. [Join public Taira](../../../crates/iroha_cli/README.md#join-public-taira)
with a signed bootstrap bundle for the existing ledger. The disposable
harness below creates a separate network.

## Sign a public bootstrap bundle

Use the original signed genesis, matching public manifest, an owner-private
flat node configuration for that deployment, and a separate Ed25519
distribution key. Pass every founder's publicly reachable P2P endpoint and
one `--lane-manifest` per governed lane. Use Unix seconds for expiry.

```sh
iroha taira sign-bootstrap --genesis "$ORIGIN/genesis.signed.nrt" \
  --genesis-manifest "$ORIGIN/genesis.json" --network-id "$NETWORK_ID" \
  --source-config "$NODE_CONFIG" --signing-key-file "$PUBLISHER_KEY_FILE" \
  --seed "$FOUNDER_1" --seed "$FOUNDER_2" --seed "$FOUNDER_3" --seed "$FOUNDER_4" \
  --lane-manifest "$MANIFESTS/dpn.manifest.json" \
  --lane-manifest "$MANIFESTS/is2.manifest.json" \
  --lane-manifest "$MANIFESTS/cbsi.manifest.json" \
  --lane-manifest "$MANIFESTS/is.manifest.json" \
  --expires-at "$EXPIRY" --output "$BUNDLE"
```

Each seed has the form `PUBLIC_KEY@HOST:PORT`. The output binds permissionless
observation, on-chain NPoS activation and governed upgrades. Review the public
policy and manifests and test joining before publishing the exact bundle bytes.
Distribute the printed network ID and publisher public key through an independent
trusted channel. Never distribute source configs or runtime signing material.
Publish a fresh signed bundle before expiry or when seed endpoints change.
The deployment scripts use loopback endpoints. Verify each advertised public
P2P address reaches the correct founder from outside the deployment. The
Torii API and MCP endpoint cannot serve as P2P seeds.

For a fresh four-founder rehearsal use
[`--taira-max-validators 7`](../../../crates/iroha_kagami/README.md).
On a running chain, check `iroha ledger parameter list all`. If the global
NPoS ceiling is four, a governed authority with `CanSetParameters` must submit
the complete current NPoS custom parameter with only `max_validators` raised
to seven. Verify the committed value before the selecting boundary. Frozen
draws retain their original rules. Never replace genesis to expand a committee.

## Update an existing testnet

The [Taira deployment decision](../../../specs/account_id_commitment.md#92-owner-decision-and-taira)
requires the controller to retain occupied ledgers and stop on incompatibility.

```sh
make deploy-taira
```

The [controller](../../../docs/source/taira_release.md#deploy-taira) discovers the
installation, builds the complete signed Linux release and generates the deployment,
observation and transfer records. It verifies all nine executables and checks
replay on private ledger copies before stopping validators. Repeating an
installed release verifies it. Compatible releases retain the existing chain.

No run includes [paid public Nexus verification](../../../docs/source/taira_release.md#public-nexus-verification).
The controller only proves the four running validators and their programs against
the release. The separate `iroha taira verify-public --network-id NETWORK_ID` uses
fresh faucet-funded accounts to exercise every signing algorithm, create, mint and
transfer a token, register it with SCCP, deploy a contract and check its state.
Use `iroha taira doctor` for read-only diagnostics.

The controller generates a signed `full_inrou` genesis only for four verified
vacant seats. A new genesis for an occupied network requires separate
authorization and proof of full State preservation. This command replaces no
network.

Use the [lower-level updater](../../../docs/source/taira_release.md#lower-level-updater-and-recovery)
with the same `--expected-signer` used for preparation. It stops before
changing services if replay fails. This release cannot continue that ledger
across the account change.

If the checkout's validator launcher has changed, pass
`--retained-renderer /absolute/path/to/installed/taira_validator_unit.py`
when previewing or applying a lower-level update. Supply the exact public
source used to generate the installed units. Omit it during
`--prepare-artifacts`. A binary update preserves the installed launcher
and its recovery behavior.

## Transaction fees on public Taira

Taira activated the `root_fees_v1` parameter at block 2211. Changing source
defaults alone cannot change the live rates. One transfer equivalent unit
(TEU) costs **0.1 XOR**. The reference is a 1,000 XOR Ed25519 transfer with
one exact fee limit, 180 gas and 548 metered bytes.

```text
fee in nano-XOR = 51 × gas used + 182465 × metered bytes
1 TEU = 51 × 180 + 182465 × 548 = 100000000 nano-XOR
```

- **Work** includes native instructions and IVM execution. Contract quotes
  use the gas limit to cap spending. Settlement charges measured gas.
- **Storage** counts the canonical transaction payload frame, including
  fee limits, plus the bare authority witness. It excludes signatures and
  net growth of contract state.

The flat and per-instruction charges are zero. The 548-byte reference avoids
fee-limit sizing cycles across tested native transfer amount widths of one
through nine bytes, with and without a nonce. At that size, 51 is the smallest
positive whole nano-XOR gas rate that also gives a whole nano-XOR byte rate
and prices the reference exactly.

The encoded fee limit can itself change the byte count. The previous release
quoted **0.100547395 XOR** at 551 bytes when the reference draft had no
limits. The update to `6819a63853fa7112b7cb29ce648b1d138ef0d6dc` retained
block 2219 on all four validators. With the TEU schedule active, Core now
starts empty authority quotes at 0.1 XOR. The reference quote takes 548 bytes
with either an explicit or an empty initial limit. When the limit alternates
between two decimal widths, Core validates a funded upper bound against the
final payload. The live quote for the 19-byte amount test returned a
0.1036493 XOR cap. Subsequent MCP router calls settled in both directions
at blocks 2220 and 2221.

## Feature coverage on a fresh network

Use `qualification_scope = "full_inrou"` for a public Taira rollout with guest
workloads. Supply the host runtime, guest image and signed inputs described
below. Both scopes install the complete release. The narrower `core_testnet`
scope explicitly omits the guest workload.

- Fresh global genesis enables private data space registration with SNS
  ownership checks and limits of 64 total and eight per owner. Existing
  networks keep their committed admission policy.
- Generated Taira peers enable the Torii ZK prover. It can use registry keys
  or matching keys under each peer's `torii/zk_prover/keys`. Attachment
  processing requires the adjacent `attachment_sanitizer` and working Linux
  `bwrap` isolation.
- Public and rehearsal builds include proof-tag queries, operator-authenticated
  profiling and Telegram alerts. Alerts require a telemetry profile that permits
  developer outputs, a bot key and a chat ID in operator custody.
- Configure the Connect relay, Bootle/Lantern broker and SoraFS signer with
  their own operator inputs. Installing the programs does not create service
  credentials, grant issuer authority or register storage providers. See
  [SoraFS on Taira](#sorafs-on-taira) and the edge options below.

## Disposable four-validator guest rehearsal

On first use, [prepare the x86_64 guest workspace](#prepare-the-x86_64-guest-workspace)
before starting the local harness. The public OVH build target is
`x86_64-unknown-linux-gnu`. The disposable harness builds for the native
x86_64 Linux host and launches an x86_64 guest on each of four validators.

```bash
python3 scripts/taira_devnet.py up \
  --inrou-canary-dir /private/runtime/taira-inrou-canary
```

It builds `kagami`, `iroha3d_taira`, `iroha`, `sorafs-node` and
`attachment_sanitizer` from the current sources. Torii runs the ZK prover
and uses the adjacent sanitizer under Bubblewrap for attachment uploads.
The harness checks all five binaries before replacing its previous bundle,
which defaults to `/var/lib/iroha-taira-devnet/`. Kagami generates four
fresh-key NPoS validators for the canonical Taira chain with the required
storage profile. Their genesis selects the plain runtime baseline. The harness
validates each configuration, then the compiled
`iroha taira inrou-stage` command stages the trusted guest and, through the
required `--bind-validator-config-dir`, atomically binds each peer to the
complete first-release Inrou backend: one
PortableVM with exact CPU, memory, writable-storage, and egress budgets plus a
separate 1600 MiB immutable guest-image materialization bound. It
starts the peers and waits for all four nodes to become ready, which also proves
that each daemon passed the artifact-free Inrou startup-boundary probe. That
probe exercises the production machine type and host CPU under KVM, private
namespaces, configured cgroup limits, anonymous QMP, QEMU user networking, the
private loopback connector, and the owner firewall. The command then stages and
preseeds the required guest, boots four isolated workload replicas, and proves
their authoritative public route. It also
submits one signed `iroha tx ping`, waits for its typed `Applied` status,
requires all four committed heights to advance and converge, and checks that
every generated MCP endpoint can initialize and list tools. The fixed
`local-release` build explicitly targets the native Rust host triple, clears
ambient target-dir, target, compiler/wrapper, incremental, and build-identity
environment overrides, and selects only
`<target-dir>/<triple>/local-release` outputs from a direct owner-controlled
tree disjoint from the disposable network. It never accepts prebuilt binaries.
When Cargo links a published binary to its matching
`deps/<crate_name>-<16hex>` file, the devnet pins both names under Cargo's
profile lock and verifies a separate copy before replacing the published
link. The cached file stays intact. Every executable used for qualification
must have exactly one link. Preflight checks both Kagami reset options before
stopping a running cohort.
It records the exact `optimizations` HEAD plus a collision-safe pre/post
observation of the tracked diff and non-ignored untracked files. That observation
is a race detector, not proof of which source Cargo consumed. It requires all
four live validator build identities to match the observed HEAD and target, the
CLI to report the same HEAD, hashes every selected executable before the cohort
is replaced and after qualification, and fails if the observation or binary
evidence changes.

The JSON names this record `source_observation`, scopes it to the Git HEAD,
tracked diff, and non-ignored untracked entries, and sets
`cargo_source_consumption` to `not_proven`. Ignored files, Cargo configuration,
build-script inputs outside the worktree, the toolchain, and dependency caches
are outside that observation. Exact source provenance belongs to the separate
signed immutable release corridor.

`up` is an Inrou startup-boundary and guest-workload qualification command. It
fails before building
or replacing a cohort unless the host is Linux x86_64, the command starts as
uid 0, and `/dev/kvm` exposes KVM API version 12. The daemon then remains the
authority for the root-custodied runtime closure, locked service identities,
private namespaces, cgroup-v2 limits, anonymous QMP, and firewall posture.
Provision the four canonical same-host identity slots before running it:

- `iroha-inrou-0`, uid/gid `70000`
- `iroha-inrou-1`, uid/gid `70001`
- `iroha-inrou-2`, uid/gid `70002`
- `iroha-inrou-3`, uid/gid `70003`

The first-release Taira profile is shared by Kagami, Inrou staging and the
runtime launcher. Each validator permits one Inrou replica with 750 millicores
and 512 MiB guest RAM, plus mandatory 250-millicore/256-MiB VMM overhead.
Hydration and prepared-runtime caches each have capacity one. The canonical
canary has a 1536 MiB root volume, 16 MiB temporary filesystem and 64 MiB app-data
volume; its durable state is bounded to 1024 bytes. The verified Debian asset
helper must normalize the freshly extracted ext4 filesystem to exactly 1536 MiB.
It uses official e2fsprogs on a private unmounted copy, checks the filesystem before
and after resizing, and verifies its actual block count before truncating the file.
No forced resize or unnormalized fallback is accepted. The pinned kernel and initrd
plus normalized rootfs total 1,651,772,096 bytes, within the 1600 MiB immutable image
ceiling; staging still checks the actual prepared bytes. Official HTTPS checksum consistency and the
independently reviewed repository archive digest remain mandatory. A failed preparation removes the stale
`env.sh` success entry point and does not publish the failed normalized copy.
The shipped profile gives each validator 20 GiB of Nexus disk space, including
17 GiB for Kura, 512 MiB for snapshots and 2.5 GiB for SoraFS, plus an explicit
256 MiB encoded WSV memory budget. Kura keeps 13.5 GiB for blocks, their indexes
and sidecars beside at most 3.5 GiB of FASTPQ artifacts. Nothing removes a block:
when the Kura share is full, every validator refuses the next block at the same
height. Watch `storage_budget_bytes_used{component="kura"}` against
`storage_budget_bytes_limit`, act at 60 and 80 percent, and raise the profile in a
new release before it is full. The budget is a limit and reserves no space, so the
filesystem needs its own alarm. SoraFS retains both the 1600 MiB guest ceiling and the 512 MiB compressed
bundle ceiling, leaving 448 MiB for discovery, manifests and storage metadata.
The shared policy requires at least 64 MiB of that headroom. The startup probe
derives matching QEMU and cgroup geometry from the selected host CPU/RAM ceiling,
including VMM overhead.

Seats of an older network keep their exact 4, 5 or 8 GiB profile. The 8 GiB
profile holds 5 GiB of Kura space, 1.5 GiB of it for blocks. Subtract 48 GiB from
the aggregate runtime allowance below for four such seats, then account for staged
artifacts, rehearsal copies and rollback space on their actual devices.

The signed validator units must bound each validator process to 1000 millicores
and 2 GiB RAM separately from its Inrou worker. Four validators and workers plus
1000 millicores/2 GiB for the guest OS require 9 CPUs and 13 GiB RAM; a 16 GiB
Linux guest leaves 3 GiB additional guest headroom. These are allocation bounds,
not performance qualification or a physical RAM reservation. Full disk budgeting
must include all four root volumes, all four immutable image copies, app-data
and Nexus caps (92.5 GiB combined at the admitted guest-image ceiling), guest OS,
signed release/upload artifacts, preparation copies, staging and filesystem
overhead. The 16 MiB temporary filesystem per replica is RAM-backed. Size the
physically backed guest disk from the exact admitted canary, all retained copies
and full runtime/Nexus growth allowances. A 128 GiB disk provides headroom; a
smaller disk requires measured free bytes and artifact sizes demonstrating that
all owners fit with an explicit operating reserve before native preparation.
The retained original assets plus workspace, local-stage and host-stage guest
copies are additional to the 92.5 GiB runtime allowance.
Expand and qualify the actual guest only through the reviewed deployment
procedure; never use compressed size or sparse current usage as the permitted
full growth budget.

Public-reset V1 supports exactly one Linux/x86_64 host running all four
validators and the edge. Inventory admission rejects a dedicated edge or any
validator on a different authenticated SSH host-key identity before opening
deployment credentials or materializing artifacts. The host dispatcher applies
the same admission before accessing guards or mutating host state. This single
host holds the common lock and durable progress record for all mutation phase
boundaries; distributed placement is not an admitted architecture.

Provision all four locked execution identities on that host and assign distinct
canonical slots to the validators. Each of the five role endpoints retains its
own exact DNS alias and guarded service/state roots, uses root on SSH port 22,
and pins the same actual ssh-ed25519 host key through its exact known-hosts line.
Distinct DNS aliases do not establish independent hosts. Never invent host-key
identities or copy a host private key to make separate machines appear cohosted.
These accounts are execution identities only; the command does not provision
accounts or persist deployment credentials.

### Prepare the fixed Inrou host runtime

The Taira validator host runs Ubuntu 26.04 on x86_64. Install the distribution's
packages that provide root-owned, single-link executables at these exact paths:

- `/usr/bin/qemu-system-x86_64`
- `/usr/bin/setpriv`
- `/usr/bin/ldd`
- `/usr/bin/bwrap`
- `/usr/bin/nsenter`
- `/usr/bin/socat`

QEMU must implement `-run-with exit-with-parent=on`. The packager probes the
exact executable with `-run-with help` and requires
`exit-with-parent=<bool (on/off)>` before publishing the immutable closure.
An older package must be upgraded; keep the lifecycle option enabled. Run this
host dependency preparation before starting a release build or rollout.

Deployment also requires AppArmor policy ABI 5.0, which the signed
[validator template](inrou-ovh.apparmor.in) uses, and the distribution's `bwrap`
and `unpriv_bwrap` profiles in enforce mode. This command must print both names;
without them the updater and a fresh installation refuse to start:

```bash
sudo grep -E '^(bwrap|unpriv_bwrap) \(enforce\)$' /sys/kernel/security/apparmor/profiles
```

Keep both profiles loaded while the validators run, and repeat the command after
any AppArmor or bubblewrap package change. The attachment sanitizer does not depend
on them: its own capability-free profile ships in the template and loads with the
daemon's. QEMU still enters `unpriv_bwrap` through a `pix` rule. If that profile is
missing at launch, AppArmor does not refuse QEMU, and QEMU loses that layer. It then
relies on `setpriv`, which has already removed root and every capability, and on the
template's `taira-drop` profile.

QEMU, `setpriv`, `ldd`, `bwrap`, and `nsenter` must be direct files. The `socat`
entry may resolve through package-managed symlinks. The QEMU and `setpriv` ELF
interpreters and dynamic-library closure may use merged `/usr` and alternatives
links; every traversed link and directory must remain root-custodied, and the
resolved files must be singly linked and non-writable by group/other. The
packager copies their bytes to the exact paths requested by the executables;
its output and destination contain no symlinks. Create the fixed parent once,
then run the packager from the `optimizations` checkout as root:

```bash
sudo install -d -o root -g root -m 0755 /opt/iroha
sudo -- python3 scripts/ci/package_inrou_runtime_v1.py
```

The packager has no destination option. It atomically creates the previously
absent `/opt/iroha/inrou-runtime-v1/` with `root/` and `manifest.sha256`, and
fails if that destination already exists. Its only source overrides are
canonical absolute `--qemu`, `--setpriv`, and `--ldd` paths; this Taira x86_64
posture uses the defaults.

The daemon startup boundary additionally requires one root-custodied `iptables`
executable at `/usr/sbin/iptables`, `/sbin/iptables`, `/usr/bin/iptables`, or
`/bin/iptables`,
`/dev/kvm` with API version 12, and unified cgroup v2 with the `cpu`, `io`,
`memory`, and `pids` controllers available. Kernel namespace, QEMU user-network
listener/private-connector, QMP, firewall owner-match, and cgroup controls are
exercised by the bounded startup probe; `up` fails closed if any is unavailable.
This artifact-free probe does not boot a guest or verify the workload loopback
bridge.

The daemon creates non-root Inrou lease disks at the admitted exact byte length
and binds them to the service placement and authoritative generation. On first
initialization, the guest checks the device and filesystem signature, formats a
blank device as ext4 with the expected deterministic UUID, and verifies its mount
identity and hardened options. The current runtime does not impose a 128 MiB
volume multiple or a host-side fixed ext4 feature profile. The selected 64 MiB
app-data volume must pass actual guest format, write and restart qualification.

### Prepare the x86_64 guest workspace

Run the following from the checkout as uid 0. Use a direct, root-owned parent
directory outside the repository, the managed devnet and its Cargo target.
Each ancestor must be root-owned and deny group and other writes. Leave the
canary output directory absent. After asset preparation, the same-revision
`iroha taira inrou-workspace` runs offline before the first `client.toml` exists.
The kernel, ext4 root filesystem and initrd must be three distinct, nonempty
regular files with no symlinks.

The asset preparer uses the fixed official HTTPS URL for the repository-pinned
Debian build. It permits only the observed single HTTPS redirect to
`laotzu.ftp.acc.umu.se` at the identical path; source overrides, other mirror routes,
credentials, query/fragment changes and redirect loops are rejected. The repository
SHA512 archive pin is the authority: the official `SHA512SUMS` must contain exactly one
matching entry, and the downloaded archive must match the same pin before any
extraction. Debian's current cloud-image pipeline does not publish detached
signatures; no GPG keyring or signature fallback is used. See the
[official cloud-image verification guidance](https://cloud.debian.org/images/cloud/)
and [Debian's signing clarification](https://lists.debian.org/debian-cloud/2022/08/msg00010.html).
The independently signed Taira release and owner authorization remain required.

```bash
TAIRA_RUST_TARGET="$(rustc -vV | sed -n 's/^host: //p')"
cargo build --locked --profile local-release --target "$TAIRA_RUST_TARGET" \
  -p iroha_cli --bin iroha

# Prints the directory. Its guest-assets.json names the three files used below.
GUEST_ASSETS="$(python3 scripts/ci/prepare_inrou_portable_guest_assets.py \
  --output-dir /private/runtime/taira-inrou-assets)"

target/"$TAIRA_RUST_TARGET"/local-release/iroha taira inrou-workspace \
  --kernel "$GUEST_ASSETS/vmlinux-x86_64" \
  --rootfs "$GUEST_ASSETS/rootfs-x86_64.ext4" \
  --initrd "$GUEST_ASSETS/initrd-x86_64.img" \
  --output-dir /private/runtime/taira-inrou-canary \
  --json

python3 scripts/taira_devnet.py up \
  --inrou-canary-dir /private/runtime/taira-inrou-canary
```

The `--output-dir` must not exist: `inrou-workspace` creates one direct,
effective-user-owned mode `0700` directory and never reuses it. It emits only
the exact deploy-mode `container_manifest.json`, `service_manifest.json`, and
deterministic embedded-Python `bundle.tgz`, plus mode `0700`
`inrou/x86_64/` directories containing direct, single-link mode `0600`
`vmlinux`, `rootfs.ext4`, and `initrd.img` copies. Every emitted file is
effective-user-owned mode `0600`. The compiled generator validates the final
bundle with the canonical Taira canary validator before reporting success.

Keep both asset and canary directories runtime-only, outside the repository
and disjoint from the disposable `--dir` tree and qualification Cargo target.
Every canary-path ancestor must be direct, owned by root, and non-writable by
group/other. Do not substitute generated fixtures, fallback filenames, or
placeholder guest images. The devnet rejects symlinks, empty files, permissive
modes, extra or missing tree members, oversized assets, and workspace overlap
before it mutates its managed tree. It pins every file identity and SHA-256,
revalidates the workspace before replacing the cohort, copies it through
no-follow descriptors into an owner-only network-local snapshot, and makes the
compiled stager consume only that snapshot. The final JSON reports the
aggregate `inrou_canary_input_content_sha256` without exposing input paths.

The mandatory path builds `sorafs-node`, invokes the compiled
`iroha taira inrou-stage --mode deploy --bind-validator-config-dir ...`, and
verifies both its exact owner-only stage and the four typed daemon configs it
rewrote. The command rejects any pre-existing Inrou table; there is no Python
TOML writer, idempotent reuse, or compatibility binding path. Before starting
a validator, it preseeds the service bundle, guest
directory, and public discovery commitments into each of the four disjoint
generated SoraFS roots. After signed finality and the four
MCP checks, the coordinator executes four prepared Inrou children in order:
`bundle-pin` (`inrou_bundle_pin`), `guest-pin` (`inrou_guest_pin`),
`discovery-pin` (`inrou_discovery_pin`), then `service-mutation`
(`inrou_canary`). Each invocation selects exactly one child and one of
prepare, retained-envelope submit, or read-only recovery. The coordinator
atomically persists the canonical authorization-bound envelope before one
submit, never replaces first-wins bytes, and requires exact Applied predecessor
evidence before preparing the next child. The final service mutation proves
exactly four active host adverts, four hosted replicas, the canonical
authoritative route, and four distinct routed replica identities. The final
JSON reports a redacted `inrou_canary` outcome; it never reports the stage path
or copies credentials into repository files. A successful report always sets
`inrou_guest_workload_qualification` to `verified`; there is no startup-only
success shape. It atomically publishes an owner-only exact-schema
`inrou_guest_qualification.json` record inside the disposable network for
subsequent read-only checks. That record binds the exact qualifying CLI path,
digest and byte length plus the source revision and native target triple. The
report also uses
`configured_inrou_vm_capacity_per_peer` and
`inrou_startup_boundary_qualified_peers` for the separately proven startup
boundary.

Each of those four hosted replicas receives its own root and non-root lease
disks. The canary does not share or multi-attach a disk between replica slots,
and common filenames or matching guest paths are not evidence of shared
storage.

There is no external signed release ceremony, evidence archive, promotion
state, 24-hour soak, host service installation, or predecessor rollback in
this disposable path. `up` records a stable in-run worktree observation and
binds the exact binaries it executes, but reports Cargo source consumption as
`not_proven`.

## Daily commands

Inspect the running cohort without writing to it:

```bash
python3 scripts/taira_devnet.py check
```

`check` binds the listeners to the generated Taira chain, genesis hash,
loopback ports, and four exact owner-only `peerN.process.json` V1 identities.
Each identity pins the Linux boot, process start time, executable path/device/inode,
exact argv/config, UID/GID, session, and process group; unrelated services or a
reused numeric PID cannot satisfy it. It reads the Torii base port from the generated
`client.toml`, so an `up` started with a custom `--base-api-port` needs no
repeated port argument. It also requires and strictly validates the owner-only
V1 guest qualification record, including the canonical four-replica canary
receipt and input digest. It rehashes the retained input snapshot, requires the
recorded `optimizations` revision and Linux/x86_64 target on every validator,
rehashes and executes only the recorded qualifying CLI, revalidates the exact
retained stage, and invokes one `iroha taira inrou-check --mode deploy`. The
compiled check performs an account-signed status read, compares the live
container and service manifest hashes with the stage, and observes all four
route identities. The report labels the historical mutation result
`inrou_stored_deploy_receipt` and the current result `inrou_live_check`; it
never presents the stored receipt as fresh evidence. It remains read-only: it
does not repeat KVM qualification, submit a ping, register an artifact, or
submit a canary deployment.

Stop it and destroy the complete generated network:

```bash
python3 scripts/taira_devnet.py down
```

Every `up`, `check`, and `down` holds one exclusive lock on the managed marker.
Taira lifecycle control is Linux-only and requires native `pidfd_open`,
`pidfd_send_signal`, pollable pidfds, and procfs. Startup, restart, inspection,
and teardown reopen and hold a pidfd before observing or signaling a process;
signals and exit waits use only that pidfd. There is no `ps`, PID signal, or
shell-kill fallback. Bare `peerN.pid` files are retired and rejected without
migration. Teardown returns success only after every exact process record and
matching process is gone and the pinned cleanup-directory identity is unchanged. It
atomically moves that exact inode to a private cleanup name, proves the identity
again, then removes configs, logs, state, runtime signers, and onboarding
material together. If either proof fails, the bundle (or quarantined racing
replacement) is retained for diagnosis and the command fails instead of
deleting unproven ownership evidence.

Optionally run the broader read-only public-product route diagnostic after the
standard signed smoke and four-peer MCP checks:

```bash
python3 scripts/taira_devnet.py up \
  --inrou-canary-dir /private/runtime/taira-inrou-canary \
  --full-doctor
```

`--full-doctor` runs the same-revision `iroha taira doctor` against the
generated local endpoint after the mandatory real Inrou canary. It adds the
broad public-product route diagnostic; it does not replace any guest workload
qualification step.

The optional local diagnostic is not public-ingress qualification and is never
a default devnet gate. Run the same-revision `iroha taira doctor` directly
against a public ingress when qualifying that deployment.

The dedicated daemon's config validation, help, and version commands are
offline introspection surfaces: they never open or consume the inherited
runtime-signer descriptor. Every node-starting invocation still requires the
exact descriptor and compiled Taira profile.

The output directory is owner-only and contains private keys and runtime
tokens. Never commit, print, upload, or archive it. On failure the command
prints bounded peer log tails, attempts bounded teardown, and destroys the
bundle after proving shutdown and directory identity. If either proof fails, it
warns and retains the complete bundle for operator diagnosis instead of
claiming cleanup.

## Public reset

The same-revision compiled CLI is the single public-reset path. Use the
[maintained release preparation](../../../docs/source/taira_release.md) for the
explicitly authenticated source and same-release artifacts. The CLI requires its
exact compiled commit and a clean `optimizations` source closure; routine
`local-fast-build` binaries cannot assemble release inputs.

For local preparation on macOS, select the retained `bin/iroha` from
[`prepare-client --bin iroha`](../../../docs/source/taira_release.md) for the
same signed revision. Verify its path, digest and size against the authenticated
client result. Set `TAIRA_RESET_CLI` to the verified executable for the current
host. SSH preflight and apply require a Linux controller. The OVH deployment
artifacts target x86_64 Linux.

Prepare the inventory and owner signature locally before SSH preflight.
`assemble --intent PATH` accepts the closed
`iroha.taira.public-reset.topology-intent.v1` document with explicit approved
endpoints and host pins, target occupancy, previous genesis anchor,
source/artifact paths, onboarding request, faucet/fee intent, nonce and timeouts.
Computed release/config/artifact pins, administrator identity, and generated
beacon plans are not intent fields. Native preparation derives them
from the actual inputs. Do not copy a predecessor's generated plans into the intent.
The required `qualification_scope` is `core_testnet` for basic Taira testing
or `full_inrou` for the additional Inrou workload. Both scopes use onboarding,
faucet funding and a write during beacon bootstrap, install the certified
session and all four providers, check convergence and verify the edge.
Only `full_inrou` requires Inrou preseed before startup. Separate diagnostic
canaries and restart proofs are optional. The inventory, authorization,
journal and report bind the selected scope through recovery. Both scopes
retain the installation barrier and host rollback plan.
Render initial validator units using the authenticated same-revision
`scripts/taira_validator_unit.py`, then bind those bytes into the thirteen validator
artifact roles with all nine same-release binaries, config, genesis and genesis hash. The separately rendered final
beacon units select `beacon.toml` and FD200 custody. Type=exec waits for the inline signer custody launcher; native
checks still require the actual daemon and readiness. Native assembly fills
derived hashes, sizes, modes, source/stage identities and validator fingerprints
from the actual files, then runs the existing admission checks.
Generate its source manifest with `"$TAIRA_RESET_CLI" taira public-reset
source-manifest --source-root DIR` from the exact clean `optimizations` checkout
with a direct `.git` directory. The build's read-only source capture has no Git
repository and is not this native source-manifest input. Taira's signed
genesis must use NPoS; each supplied validator config must bind that actual genesis
and its declared peer. Prepare the deploy-mode Inrou stage before assembly, since
staging binds the final validator config bytes. Core scope does not require an
Inrou stage. The separate maintenance administrator must already be registered
with `CanSetParameters` in the actual signed genesis, have an admitted validator
Torii origin, and be distinct from the canary, validator clients and HTTP operator.

Create a dedicated operator signer with the native command before materializing
validator configs. Its output contains only the public key and path; the new
private key is written with mode `0600` in an existing mode-`0700` directory
outside repositories and is never overwritten:

```bash
"$TAIRA_RESET_CLI" taira public-reset operator-keygen \
  --private-key-file /data/taira-kusd/private/runtime/taira-public-reset/validator-operator.key
```

Native context derivation obtains the operator public key from this actual
private-key file; it is not a topology-intent field. For each retained validator
config, pass the same public key to native
`config-rebase --config-fd FD --expected-genesis-file OLD --genesis-file NEW
--operator-public-key PUBLIC_KEY --output FRESH_PATH`. The command enables
`torii.operator_signatures` and installs that exact dedicated allowlist while
preserving the other settings. The retained config enters through an inherited
read-only private descriptor. Assembly verifies all four validator configs and
the dedicated key against the inventory; account and validator keys are separate
credentials.

Seat the SORA Parliament in the generated network and re-sign its genesis
before anything consumes it ([SORA Parliament seating](#sora-parliament-seating));
`prepare-public-inputs` refuses a network whose validator profile or genesis
citizens cannot seat every Parliament body.

Prepare the complete public bundle and nonce-bound beacon inputs natively before
assembly. Use the approved release's actual generated network and canary public
key, with fresh outputs in the owner-only runtime directory of this network. The
same host runs two older networks. Never use their folders, which have the same
names without `/data/taira-kusd`. The first command needs no topology or
generated plan. Construct the closed topology intent using the exact resulting
`canary-onboarding-request.json` and the independently selected topology before
the second command:

```bash
"$TAIRA_RESET_CLI" taira public-reset prepare-public-inputs \
  --localnet-dir /data/taira-kusd/private/runtime/taira-public-reset/network \
  --canary-public-key /data/taira-kusd/private/runtime/taira-public-reset/canary/public.key \
  --output-dir /data/taira-kusd/private/runtime/taira-public-reset/public-inputs
"$TAIRA_RESET_CLI" taira public-reset prepare-beacon-inputs \
  --intent /data/taira-kusd/private/runtime/taira-public-reset/topology-intent.json \
  --public-inputs /data/taira-kusd/private/runtime/taira-public-reset/public-inputs \
  --output /data/taira-kusd/private/runtime/taira-public-reset/beacon-inputs.json
```

The six-file public bundle contains `genesis.json`, `genesis.signed.nrt`,
`genesis.hash`, `nexus-amx-context.v1.bin`, `canary-onboarding-request.json`
and `public-inputs.json`. Prepare a fresh bundle if any file is missing.
The second command derives the request and four ordered final-unit inputs
from native-validated genesis and the intent's nonce. Use each returned
`credential_path` unchanged with the authenticated renderer's
`--global-beacon-credential` and `--config-file beacon.toml`, preserving the initial
unit's exact runtime-key path. Render four fresh mode0644
final unit files; do not modify the initial units or construct beacon request JSON
by hand. The [maintained retry caller](../../../docs/source/taira_retry.md)
authenticates the pinned renderer and initial units and performs these steps for
its admitted rolled-back deployment scope.

Assembly binds the four client configs and initial/final units in validator
order to the authenticated beacon inputs. Scheduling epochs follow the native
validator epoch graph and its certified activation or retention decisions; no
separate supervisor plan is installed.
This example uses `full_inrou`; omit `--inrou-stage-dir` for `core_testnet`.

```bash
reset_context_inputs=(
  --public-inputs /data/taira-kusd/private/runtime/taira-public-reset/public-inputs
  --runtime-client-config /data/taira-kusd/private/runtime/taira-public-reset/client.toml
  --validator-client-config /data/taira-kusd/private/runtime/taira-public-reset/client1.toml
    /data/taira-kusd/private/runtime/taira-public-reset/client2.toml
    /data/taira-kusd/private/runtime/taira-public-reset/client3.toml
    /data/taira-kusd/private/runtime/taira-public-reset/client4.toml
  --validator-operator-key /data/taira-kusd/private/runtime/taira-public-reset/validator-operator.key
  --onboarding-token /data/taira-kusd/private/runtime/taira-public-reset/onboarding-token
  --inrou-stage-dir /data/taira-kusd/private/runtime/taira-public-reset/inrou-stage
  --validator-unit /data/taira-kusd/private/runtime/taira-public-reset/initial-units/taira-kusd-validator-1.service
    /data/taira-kusd/private/runtime/taira-public-reset/initial-units/taira-kusd-validator-2.service
    /data/taira-kusd/private/runtime/taira-public-reset/initial-units/taira-kusd-validator-3.service
    /data/taira-kusd/private/runtime/taira-public-reset/initial-units/taira-kusd-validator-4.service
  --native-edge-capability /data/taira-kusd/private/runtime/taira-public-reset/authority/native-edge-capability.json
  --known-hosts /data/taira-kusd/private/runtime/taira-public-reset/authority/known_hosts
)
reset_local_inputs=(
  "${reset_context_inputs[@]}"
  --beacon-inputs /data/taira-kusd/private/runtime/taira-public-reset/beacon-inputs.json
  --beacon-validator-unit /data/taira-kusd/private/runtime/taira-public-reset/beacon-units/taira-kusd-validator-1.service
    /data/taira-kusd/private/runtime/taira-public-reset/beacon-units/taira-kusd-validator-2.service
    /data/taira-kusd/private/runtime/taira-public-reset/beacon-units/taira-kusd-validator-3.service
    /data/taira-kusd/private/runtime/taira-public-reset/beacon-units/taira-kusd-validator-4.service
)
"$TAIRA_RESET_CLI" taira public-reset assemble \
  --intent /data/taira-kusd/private/runtime/taira-public-reset/topology-intent.json \
  "${reset_local_inputs[@]}" \
  --output /data/taira-kusd/private/runtime/taira-public-reset/inventory.json
"$TAIRA_RESET_CLI" taira public-reset authorize \
  --inventory /data/taira-kusd/private/runtime/taira-public-reset/inventory.json \
  "${reset_local_inputs[@]}" \
  --trusted-public-key /data/taira-kusd/private/runtime/taira-public-reset/authority/trusted-public-key.json \
  --signing-key-fd 3 \
  --output /data/taira-kusd/private/runtime/taira-public-reset/authorization.json \
  3< /data/taira-kusd/private/runtime/taira-public-reset/authority/owner-signing-key
```

Assembly independently rederives the context and validates the generated beacon
inputs and final units. These local preparation commands do not contact the named
hosts. Apply uses the admitted runtime inputs. Epoch retention observes finalized
workload blocks and does not create empty blocks.

Review the assembled inventory before authorizing it. `authorize` revalidates the
complete local inputs and signs the retained inventory file bytes; editing or
reformatting that file invalidates the signature. The independently trusted
`TrustedKeyV1` must match the inherited Ed25519 key. The key file must be a direct
owner-private single-link regular file (0400 or 0600), at most 512 bytes, containing
its Iroha private-key string with at most one trailing newline. No authority key is
generated or returned. Outputs are created as private files without replacement;
use fresh paths instead of overwriting prior inputs. Authorization lasts at most
15 minutes for admission, with the separate bounded execution lease computed by
the existing coordinator. Run read-only host preflight promptly after signing;
`apply` performs the live deployment changes.

`InventoryV1` must contain `canary_onboarding_request`; it is not optional and
has no derived-at-runtime fallback. The value must be the exact canonical
`AccountOnboardingPlanRequestV1`: version 1, the canonical domainless
single-signatory canary account, its deterministically derived rollout alias in
the `taira.universal` scope, and an empty `permissions` array. The inventory
SHA-256 covered by the signed authorization binds this complete request before
admission, so neither an operator nor a resumed controller can substitute the
account, alias, or permissions during prepare. Preflight rejects a missing,
noncanonical, mismatched, or permission-bearing request. The inventory and the
topology intent also carry `canary_public_key`, the canonical canary public key:
the account ID is a commitment that carries no key, so the alias is derived from
this key and preflight rejects a key that does not bind the canary account.

The inventory must also contain `faucet_policy` with the exact canonical
single-signatory faucet `authority`, its canonical `authority_public_key`,
resolved Base58 `asset_definition_id`, and positive fixed `amount` from the
rendered Taira configuration. The signed
authorization repeats and binds this policy. Prepared faucet envelopes are
accepted only when their signer, transfer asset, amount, fee closure, and
instruction bytes all match these independently admitted values; no value is
learned from the envelope being authenticated.

On the Linux controller, select the authenticated Linux `iroha` for the
same signed revision. Check the approved paths before contacting the hosts.

```bash
: "${TAIRA_RESET_CLI:?Set this to the verified Linux iroha path}"
"$TAIRA_RESET_CLI" taira public-reset preflight \
  --inventory /data/taira-kusd/private/runtime/taira-public-reset/inventory.json \
  --authorization /data/taira-kusd/private/runtime/taira-public-reset/authorization.json \
  --trusted-public-key /data/taira-kusd/private/runtime/taira-public-reset/authority/trusted-public-key.json \
  --ssh-identity /data/taira-kusd/private/runtime/taira-public-reset/authority/id_ed25519 \
  --known-hosts /data/taira-kusd/private/runtime/taira-public-reset/authority/known_hosts
```

`iroha taira public-reset preflight` admits the signed local inputs and then
contacts all four validators and the edge through their exact pinned SSH endpoints
for read-only host admission. Run it from the Linux controller before `apply`.
It requires no canary signing config, onboarding token or runtime stage, and
creates no journal, host lease, lock, progress or durable receipt. Each host check
uses the signed install timeout. A failed host check fails the command and names
the target. `apply` repeats host preflight to detect changes since that check.
`iroha taira public-reset apply` is the live mutating operation. Apply requires
explicit owner-private, runtime-only authorization, SSH, and canary inputs. Forward
apply and Canary recovery require `--validator-operator-key` pointing at
the dedicated operator credential admitted during assembly. The coordinator
passes it to signed status children through a retained read-only descriptor.
Each admitted host must already have the trusted compiled dispatcher and reset
guard provisioned independently of the candidate. The disposable
`local-release` devnet is an optional development check and supplies no
public-reset admission evidence. Never
persist those inputs in the repository, let the candidate bootstrap its own
host authority, or introduce a Python alias or parallel V1 schema.

The signed inventory requires an explicit `initial_state` on each validator
and edge. Its canonical JSON is `{"state":"vacant","value":null}` or an object
with `"state":"admitted_release"` and the release record in `"value"`. Both
fields are required; vacant state accepts only `null` content. Unknown fields,
unknown discriminators, and retired rollback shapes are rejected. There is no
implicit predecessor or legacy rollback field. An admitted release binds its
actual prior configuration commit, canonical `releases/<commit>` directory, and
exactly five ordered runtime artifacts: `iroha3d`, `config`, `genesis`,
`genesis_hash`, and `validator_unit`. Each artifact independently binds its source
revision, path, hash, size and mode; the daemon may come from a different pinned
release. Candidate validators require all thirteen artifacts.
Every occupied validator record also requires `service_state`: explicitly
`running` or `stopped`, each with the independently selected state root's `device`
and nonzero `inode`. Missing state or identity has no default. Both require the
exact prior artifacts, loaded unit and selector and the signed state directory
identity. Running also requires the exact live prior process; a failed probe never
changes it to stopped. Stopped requires a terminal inactive or failed unit with no
job/PID/cgroup members or escaped state references.
This is occupied state, never vacancy or a claim
that the predecessor is healthy. A vacant
target still requires independent trusted dispatcher/guard provisioning,
Linux/x86_64 and no running predecessor. Core validators may report KVM API 0
or 12. Only `full_inrou` requires KVM API 12. The edge reports 0.
The network's `previous_genesis_hash` remains the actual public reset anchor,
including when the admitted Linux target namespaces are new.

Vacant targets require an absent `current` selector, an empty root-owned 0700
state directory, an empty release namespace, and the exact signed systemd
unit loaded without drop-ins or pending reload. The edge additionally binds
`systemd_unit_sha256` for `/etc/systemd/system/nginx.service` and requires an
absent Taira route. The dispatcher checks inactive service/job/PID state,
empty cgroup membership, and bounded process/file/mount-namespace references
before accepting vacancy. Service, state, guard, and first-edge route roots
must share the filesystem used for atomic rollback quarantine.

The coordinator starts all validators, completes native beacon bootstrap
and checks convergence before staging, activating and verifying the edge.
The signed initial epoch must accommodate the actual execution blocks
before exact-height threshold-key installation and signer activation.
Native bootstrap records authenticated committed heights, including jumps
between useful operations. It never advances phases with empty blocks.
First edge activation
uses a durable start operation. A failed first installation stops its service,
restores the exact original empty state inode, removes only its admitted
selector, and atomically retains its candidate release/configuration in the
private authorization rollback namespace. It never starts a fictitious prior
release or deletes unproven state. Failure to prove ownership or shutdown
retains the evidence and leaves rollback incomplete.

An occupied reset atomically renames each complete prior state directory to
`<reset_guard>/rollback/<authorization_nonce>/state` on the same filesystem and
starts a fresh active directory from the approved new genesis. The archive is a
local retained tree, not an off-host backup or a migration of old ledger data.
Existing accounts, balances, aliases, contracts and catalog state remain in that
old chain unless explicitly included in the new genesis; the new network identity
requires new client/trust bindings. Keep the exact prior artifacts and archive.
Before deployment is proven, rollback restores the old directory inode, release
selector and unit. It proves the signed directory identity before it stops the
unit, so it never stops a validator that it cannot restore. A signed running
predecessor must restart and pass process attestation; a signed stopped
predecessor remains stopped with absence rechecked.
Restoring a failed predecessor does not repair it. Unresolved mutation outcomes
remain journaled, and a proven deployment proceeds through sealing/cleanup rather
than rollback. A reset requires explicit approval of this state replacement.

The rendered validator configuration must replace the dedicated
`REPLACE_WITH_TAIRA_CANARY_ONBOARDING_*` fields with one credential scoped to
the `universal` dataspace. Its token digest must match the owner-only token
admitted by the reset closure; the raw token never enters the release bundle or
repository.

## SORA Parliament seating

The SORA Parliament is the only SCCP governance authority
([`specs/sccp.md`](../../../specs/sccp.md) §4.14.5, §4.18): without a seated
Parliament no SCCP route can be registered, activated, paused or recovered, and
no other Parliament proposal kind can pass either. A fresh Taira therefore
seats the Parliament in genesis, and the reset tooling, `scripts/taira_devnet.py`
and `iroha taira doctor` refuse or flag a network that cannot seat it.

### Thirty-minute Parliament voting on public Taira

On public Taira 2536 (genesis `hash:2536F59628AD89451C8B54A43AD37D59C7A002381D38041A682624624FFAEE5B#21F5`), [block 2270](https://taira.sora.org/v1/explorer/blocks/2270) applied transaction `f99853836e953fc001e0568117757621f59ac18e463e1372703e024dc2bc195d` on 28 December 2026. All four validators returned the new ballot, lifecycle and ordinary runtime notices. The live runtime policy retained its 3,600-block support window. The [one-time Parliament bootstrap](../../../specs/runtime/taira_parliament_bootstrap_v1.md) has its own signed notice.

For fresh Taira networks, `iroha taira seat-parliament` installs all three parameters before signing genesis. It selects the ballot budget for the generated block cadence and reduces concurrency if needed to preserve the 30-minute casting window. Seating fails when a single attempt cannot fit or an existing parameter conflicts. This command does not update an existing ledger.

The earlier deployment with the same chain ID (`fc56984b-2be7-431d-840e-21514d1883f0`) applied transaction `08abf697155281f006f0c833a6d8332734aefca395a42704cdb36397e95dc221` at height 17,133 on 9 December 2026. To verify a later change, query the three typed custom parameters and the transaction's global status. Each newly admitted attempt freezes its policy. [Ballot payload](parliament_ballot_v1.json) · [Lifecycle payload](parliament_lifecycle_v1.json) · [Runtime notice payload](runtime_upgrade_policy_v1.json)

Runtime activation and disable each require 30 minutes of committed time from proposal and one block after approval. A later approval carries no additional wall-clock delay. The notice starts at proposal admission, so it can elapse while Parliament is considering the motion. [Runtime notice implementation](../../../crates/iroha_data_model/src/parameter/runtime_upgrade_policy.rs)

A binding jury gets 60 seconds of publication notice from its roster seal. Casting can open once that notice and the start of Reflection are reached. The successor of the opening block establishes the deadline from its committed timestamp plus 1,800,000 ms. A ballot at the deadline is outside the window. Late blocks can delay closure processing. Each public-finding body also gets a 30-minute submission window. The qualification, invitation, orientation, evidence, questions, responses and deliberation windows are each one minute. The lifecycle adds zero milliseconds after certification. Authentic sortition, turnout, decision thresholds and a required Confirmation Jury still apply. Each required body has its own schedule, so the 30 minutes measure one voting window. [Native board clock](../../../crates/iroha_parliament_ballot/src/board.rs) · [Lifecycle scheduling](../../../crates/iroha_core/src/governance/parliament_anonymous/schedule.rs)

| Capacity at admission | Retained public Taira | Fresh public Taira template |
| --- | ---: | ---: |
| Committed block cadence | 1,000 ms | 4,000 ms |
| Concurrent attempts | 4 | 3 |
| Ballot reservations per block | 3 | 7 |
| Verifier-input budget per block | 1,277,952 bytes | 2,981,888 bytes |
| Ballot wire reservation per block | 789,504 bytes | 1,842,176 bytes |
| Opportunities under the protocol formula | 1,799 | 449 |
| Capacity / required | 5,397 / 4,000 | 3,143 / 3,000 |

The protocol caps reservations at eight per block. Four attempts at the fresh template cadence would require nine. The packing calculation provides capacity for the largest allowed roster, while inclusion also depends on actual blocks, available resources and votes. The standalone referendum uses inclusive block heights. An automatically scheduled ZK referendum under the retained service configuration starts after 50 blocks and spans 100 blocks. Plain voting tallies in the first block after the inclusive end height. A standalone ZK election also checks its explicit start and end timestamps, permits a verified tally at or after that end timestamp, and requires an authenticated final tally for its result. A standalone referendum cannot enact a typed SCCP proposal. [Capacity rule](../../../crates/iroha_data_model/src/parameter/parliament_ballot.rs) · [Standalone voting](../../../crates/iroha_core/src/smartcontracts/isi/world.rs)

The SCCP launch gate requires qualified production Parliament ballot authority and a genuine finalized certificate. The retained implementation keeps that authority unavailable. The ordinary SCCP proposal requires seven public findings, a Policy Jury decision and, for a narrow approval, a Confirmation Jury. The first eligible block can perform the atomic effect after a valid certificate. A successful parameter write changes the schedule. The separate test-network operator enactment exists only when the original authenticated global genesis selected its exact account. The ordinary permission to set parameters cannot add that identity after genesis. [SCCP Parliament interface](../../../crates/iroha_core/src/smartcontracts/isi/sccp/parliament_iface.rs) · [SCCP enactment](../../../crates/iroha_core/src/smartcontracts/isi/sccp/governance.rs)

### Recommended profile

`config.toml` carries the recommended `[gov]` profile. It is part of the
consensus execution policy, so every validator uses exactly these values, and
`iroha taira seat-parliament` copies the seating keys into every generated
validator config before genesis is signed.

| Setting | Value |
|---|---|
| genesis citizens `C` | 16 |
| `citizenship_bond_amount` | 1 000 000 XOR (400 faucet claims) |
| `rules_committee_size`, `agenda_council_size`, `interest_panel_size`, `review_panel_size`, `coordination_council_size`, `mpc_committee_size`, `fma_committee_size`, `oversight_committee_size` | 5 each |
| `policy_jury_size` / `confirmation_jury_size` | 9 / 7 |
| `parliament_alternate_size` | 3 |
| `parliament_timed_ovn`: `max_corpus_entries`, `registration_phase_blocks`, `survivor_freeze_phase_blocks`, `commitment_phase_blocks`, `release_delay_blocks`, `opening_phase_blocks` | 16, 300, 100, 300, 50, 300 |
| `parliament_invitation_phase_blocks` / `parliament_public_finding_phase_blocks` | 300 / 900 |
| `min_enactment_delay` | 50 |
| `parliament_tle_key_lifecycle`: `max_fresh_ballots_per_session`, `session_lifetime_blocks` | 8, 7 200 |
| `[torii.faucet]` `pow_adaptive_claims_per_extra_bit` / `pow_adaptive_max_extra_bits` | 2 / 8 |
| `[torii.faucet]` `pow_max_anchor_age_blocks` / `pow_adaptive_lookback_blocks` | 6 / 64 |
| `gov.citizenship_escrow_account` | fresh per network, key discarded |

`mpc_committee_size` is not in the spec table; it follows the same five-seat
profile because validation-fee proposals also draw the MPC Committee. A Policy
Jury of at most 20 seats never needs a Confirmation Jury, and the fixed windows
of one round sum to about 1 104 blocks (about 74 minutes at 4 s per block)
before deliberation.

Adaptive faucet difficulty: the faucet pays 2 500 XOR at a 4-bit scrypt proof
of work (`log_n = 13, r = 8`, about 8 MiB and tens of milliseconds per
evaluation on a desktop core). Torii counts the claims committed in the 64
blocks that end at the claimant's chosen anchor, plus queued claims, and every
2 counted claims add one bit, up to 8 extra bits (12 in total). Because the
claimant chooses the anchor, the window only sees claims older than the anchor
age: under a 256-block anchor age a claimant pinning one old anchor would pay
the 4-bit base for every one of 40 claims (640 evaluations). Taira therefore
accepts anchors at most 6 blocks old (`pow_max_anchor_age_blocks = 6`, far
below the 64-block lookback):

- an occasional claim costs 2^4 = 16 evaluations, under a second on a desktop;
- the cheapest burst of 40 claims, the least a citizenship bond may take, one claim per
  block with every claim pinned to the oldest accepted anchor, counts every
  claim more than 6 blocks old and costs 81 984 evaluations (8 claims at the
  base, then one extra bit per 2 counted claims up to the cap), roughly half an
  hour to an hour of one desktop core instead of 640 evaluations. The bond takes
  400 claims of 2 500 XOR, 1 556 544 evaluations in the same way;
- the cap bounds an honest claim at 2^12 = 4 096 evaluations, a few minutes on a
  desktop core and longer on a phone. Iroha produces no empty blocks, so on an
  idle Taira the lookback can hold only faucet claims; a higher cap (for example
  16 bits) would then price every onboarding wallet out, which is why the cap
  stays at 8 extra bits;
- the trade-off of the short anchor age: a proof must reach Torii within 6
  committed blocks of its anchor, about 24 s while blocks come at the 4 s
  target and longer on a quieter chain. A base-difficulty proof finishes in
  about a second even on a phone; a slow solver near the cap during a burst may
  see its anchor expire and must fetch a fresh puzzle.

TODO(ws55): Torii's `faucet_pow_recent_claims` should count adaptive claims up
to the current committed height, not up to the claimant-chosen anchor; the
anchor age then stops mattering for the adaptive count.

### Refusal rules

`iroha taira seat-parliament`, `iroha taira public-reset prepare-public-inputs`
and `scripts/taira_devnet.py` refuse a network when:

- the eligible genesis citizens (bond at least `citizenship_bond_amount`) are
  fewer than the largest body a proposal can require (every public body and the
  Policy Jury);
- `policy_jury_size > 20` and `policy_jury_size > C - 3`;
- either jury is below the hidden-ballot anonymity floor of 3;
- `max_corpus_entries` is below the larger jury, or the registration window is
  not longer than `max_corpus_entries`, or the survivor-freeze window is shorter;
- the bond is within 40 faucet claims (`citizenship_bond_amount < 40 × amount`);
- adaptive faucet difficulty is off (lookback, claims per extra bit or maximum
  extra bits is zero) while the faucet is enabled;
- `pow_max_anchor_age_blocks` is not below `pow_adaptive_lookback_blocks`, or
  the cheapest 40-claim burst (every claim pinned to the oldest accepted anchor)
  costs no more than flat proof of work
  (`faucet_anchor_age_below_lookback`);
- `gov.citizenship_escrow_account` is unset, is the default governance account
  or any other account whose key ships in this repository (`defaults/`, the
  `iroha_test_samples` keys), or is not the fresh escrow the seating run
  generated (`citizenship_escrow_is_custodial`); anyone holding that key could
  drain every bond and register fully bonded Sybil citizens for free;
- `coordination_council_size` is unset (its default is 150);
- validators disagree on the seating profile, or genesis grants
  `CanManageParliament` (SCCP attempts need no clerk).

### Genesis citizens

`iroha taira seat-parliament` renders the citizens into the freshly generated,
not yet deployed Kagami network. `genesis.template.json` therefore carries no
`RegisterCitizen`: citizen accounts are runtime-generated, like the other
runtime signer identities, and never live in the repository. For each citizen
the command generates an Ed25519 key and appends to genesis `Register<Account>`,
a mint of the bond plus a fee float (1 000 XOR by default, for the ordinary
fees of invitations, endorsements and ballots) and
`RegisterCitizen { owner, amount = citizenship_bond_amount }`. The citizenship
escrow is fresh for every network: the command generates an Ed25519 key,
discards it without writing it anywhere, writes the account into every
validator's `gov.citizenship_escrow_account` next to the other seating keys and
registers it before the first citizen. Core locks the bond into escrow on
`RegisterCitizen` and releases it on unregistration. The default 16 citizens
are seated in two transactions of eight. Each mint and bond transfer counts
toward the FASTPQ limit of 16 quantity changes per transaction. The canonical
profile uses all 11 bootstrap inputs. Seating checks that limit before
publishing keys or replacing configuration. Kagami's default escrow is the governance account whose
private key is published in `defaults/client.toml`, and the sample escrow in
`config.toml` is an account with a published test key. The command grants the
genesis-only `CanProposeSccpRouteGovernance` only to the account of
`--sccp-proposer-public-key` (off by default for the public reset;
`scripts/taira_devnet.py` grants it to its client account). Nobody receives
`CanManageParliament`. A test-network reset that must run SCCP before the
Parliament's binding ballot exists can add `--sccp-operator-public-key`: the
command seats that account in the structured genesis parameters under
`sccp_test_network_operator`, and registers it without funds if the generated
genesis does not have it. The payload is the canonical I105 account
address as a JSON string. Core enacts that account's `iroha sccp governance
propose` immediately (§4.14.8 of `specs/sccp.md`). The operator is fixed for
the life of the network and visible in the `custom` map at `/v1/parameters`.
Production genesis omits this parameter.

The options of the seating command select the [signed recipe](../../../specs/live_runtime_upgrades.md#34-optional-signed-global-foundations).
`--sccp-testnets --private-payments --application-polls=ml-dsa-65 --sccp-token-registration`
selects the recipe of a new public Taira: SCCP accounting with all its testnet
verifiers, private payments, signed vault deposits, polls for ML-DSA-65 accounts and
[permissionless SCCP token registration](../../../specs/sccp.md#231-permissionless-token-registration).
`--citizen-referenda` instead selects public referenda. It creates fresh ballot
escrow and slash receiver accounts, discards both keys and sets the voting policy
on each validator. Fresh public input preparation then checks the voting custody.
Existing roots need governed changes for missing additions.

A test network that must run encrypted FHE jobs can add
`--fhe-governor-public-key`: genesis then grants that account
`CanGovernSoracloudFhe` for the service `taira_fhe_check` and its policy
`taira_bfv_exact_lift`, and nothing else. Only a holder can pass this permission
on, so a network founded without one can never register an FHE policy or run an
FHE job. The account is registered without funds if genesis does not have it. The
command refuses keys published in this repository. Taira accepts only the public
BFV test keys, whose secrets anyone can derive, so these jobs prove execution and
protect no data.

The keys are runtime secrets: the command writes them to a fresh owner-only
directory, by default `<network>/runtime/taira-parliament-citizens/`
(mode 0700), as `citizen-NN.private_key` and a matching
`citizen-NN.client.toml` (mode 0600 each), plus a public `citizens.json`
manifest that also records the citizenship escrow account. Each client config is the network's `client.toml` with the citizen's
public key, `account.private_key_file = "citizen-NN.private_key"` and
`network_id_file` set to the absolute path of `<network>/genesis.expected_hash`,
which re-signing rewrites. Hand each key to a distinct live participant, never
commit it, and destroy the directory with the network. Anyone can join later
with an ordinary `RegisterCitizen` at the configured bond.

Seat Parliament before any validator starts. The command edits `genesis.json`
and the validator configs. Re-sign the seated genesis with the same-release
Kagami before distributing it.

#### Disposable devnet example

Use this example only for a freshly generated, unstarted disposable Taira
network. Set `network` to its absolute directory without a trailing slash.
Kagami recorded the initial identity in the sibling `sccp-reset-history`
directory. Keep that history and reserve a fresh nonce for the seated genesis,
as `scripts/taira_devnet.py` does. The peer config still reads the initial
identity during signing, so use a fresh `genesis.expected_hash.next` path and
rename it only after signing succeeds. Never use this procedure for a public
deployment or a retained-state update.

```bash
network=/private/workspace/network
iroha --config "$network/client.toml" taira seat-parliament --localnet-dir "$network" &&
kagami genesis sign "$network/genesis.json" \
  --private-key-file "$network/genesis.private_key" \
  --config "$network/peer0.toml" \
  --out-file "$network/genesis.signed.nrt" \
  --bound-manifest-out "$network/genesis.json" \
  --nexus-context-output "$network/nexus-amx-context.v1.bin" \
  --sccp-reset-history "${network%/*}/sccp-reset-history" \
  --fresh-sccp-reset-nonce \
  --expected-hash-out "$network/genesis.expected_hash.next" &&
mv "$network/genesis.expected_hash.next" "$network/genesis.expected_hash"
```

### Public reset checklist

1. Before the reset, enact one Parliament proposal that pauses every live SCCP
   revision (`SetDestinationPaused`, `SetTairaPaused`) and apply the controls on
   the destinations (§4.18); plan for at least one Parliament round.
2. Generate the four-validator Taira network with Kagami. Follow the approved
   public reset procedure to seat Parliament and re-sign genesis before startup.
3. Continue with `materialize-validator-config`, `prepare-public-inputs`
   (which refuses an unseated network) and the rest of the public reset.
4. Distribute the citizen keys to distinct participants.
5. In the reset ceremony, install the global-beacon session and keep every
   validator's beacon signer running (§4.14.5 items 5 and 7). There is no
   Parliament TLE session to install and no TLE signer to run: the daemon has no
   such signer, the reset tooling prepares no such key, and the anonymous ballot
   that decides SCCP proposals uses neither (§4.14.5 item 6). TODO(ws55): the
   in-node beacon DKG automation and node-generated credentials replace the
   manual ceremony.
6. Optionally, run the Parliament driver from any funded account:
   `iroha --config <client.toml> sccp governance drive`.
   No step depends on it (§4.14.5 item 4). Due transitions run at block start;
   the driver only creates attempts for proposed SCCP proposals and requests
   sortition, which any account may also submit. It stops with an error while the
   network reports the Parliament ballot as unavailable. The driver does not vote
   or endorse; citizens act for themselves (`scripts/taira_devnet.py citizens`
   responds to invitations and endorses public findings for the genesis citizens
   on devnets, see [Devnet citizens](#devnet-citizens)).
7. Check the result with `iroha taira doctor --parliament`.

### Doctor

`iroha taira doctor` always runs two checks over the compiled canonical
profile, named so that they cannot be read as live evidence and carrying an
exact detail that says the live values are not verified:
`canonical_bond_faucet_reach` (the live faucet amount against the compiled
citizenship bond) and `canonical_profile_seating` (the compiled canonical
profile against every static rule above; the escrow rule applies to generated
networks, since seating replaces the checked-in sample escrow). A Taira still
running an older live `[gov]` profile passes both. The live bond, escrow,
timed-OVN windows, `max_corpus_entries` and body sizes are served by
`/v1/gov/capabilities`, but that route is account-signed, Torii rejects an
unregistered signer, and the doctor deliberately loads no signing identity.

`--parliament` also reads the public SCCP governance readiness of the selected
peer. It reports the committed height, the body sizes and, when the peer supplies
it, the number of eligible citizens. It fails when the readiness cannot be read,
or when no global-beacon session is active or the session does not match the
current roster. It warns when the citizen count is missing, when the Parliament
ballot or SCCP reconciliation is unavailable, and when the attempt latency has no
finite bound. Two warnings are always present, because public readiness does not
cover them: the live `[gov]` profile, escrow and adaptive faucet policy
(TODO(ws35)), and SCCP attempt progress (next due checkpoint, last progress, tip
growth; TODO(ws42)). These are one peer's reports and never authorize a launch.

### Devnet citizens

`scripts/taira_devnet.py up` seats the Parliament automatically (sixteen
citizens, the genesis-only `CanProposeSccpRouteGovernance` for the devnet client
account) and reports the seating under `parliament`; `check` revalidates it. The
`citizens` subcommand acts for the genesis citizens through `iroha gov
parliament`, each with its own generated client config:

```bash
python3 scripts/taira_devnet.py citizens list
python3 scripts/taira_devnet.py citizens respond-invitation --iroha <iroha> \
  --governance-attempt-id <hex> --election-attempt-id <hex> --body policy-jury
python3 scripts/taira_devnet.py citizens endorse --iroha <iroha> \
  --governance-attempt-id <hex> --body-instance-id <hex> --result-root <hex>
```

The actions map to `iroha gov parliament respond-invitation` and `endorse`; each
helper first proves the compiled CLI exposes the documented command and options
and fails with a clear message otherwise. Every action runs for all citizens
unless `--citizen N` selects some, and reports each citizen's result, since only
drawn or seated citizens can act.

### Residual Sybil risk

Citizenship is only as scarce as test XOR. The bond of 400 faucet claims and
the adaptive faucet raise the cost of a burst-farmed citizen to about 1.6 million scrypt
evaluations, but a patient claimant who waits for the lookback to move past
earlier claims (or fills it with cheap transactions of its own) pays the base
difficulty, any holder of test XOR can transfer it, and
citizens that accept seats and stay silent can stall every round, pauses
included (§9.13). Proof of work is a speed bump, not an identity: treat the
Taira Parliament as a test of the governance machinery, not as a Sybil-resistant
body. All genesis citizens are provisioned by the reset operator,
so until they are handed to independent participants the effective governance
trust is that operator (§9.1). The citizenship escrow itself is custody-grade:
seating gives every network a fresh escrow whose key no one holds. The other
governance custody accounts (`bond_escrow_account`, `slash_receiver_account`
and the viral-incentive accounts) still name the published sample key in
Kagami's profile; they hold no citizenship bonds, but anyone can move what
reaches them. TODO(ws55): give them fresh keyless accounts too.

## Public Taira endpoint checks

The compiled CLI owns the current public API contract. Build it from the same
revision being deployed. The read-only doctor deliberately does not load a
client config or signing identity:

```bash
cargo build --locked --profile release -p iroha_cli --bin iroha
target/release/iroha \
  taira doctor --public-root https://taira.sora.org --json
```

The public doctor defaults to `--scope basic` for essential network and MCP
connectivity. Valid local-clock fallback is reported as a warning; malformed
time or MCP responses fail. `--scope full` adds advanced product readiness and
synchronized-time requirements. The doctor is an independently invoked diagnostic;
deployment completion uses the actual validator cohort, retained state and readiness.
The public doctor remains non-mutating and does not impersonate an operator.
Both scopes check `/v1/runtime/release` and `/v1/runtime/upgrades` for the exact
operator-signature challenge. A missing release route fails the doctor check; a passing
challenge proves only that the protected route is mounted, not the deployed
release or committed selection. Both reads require a dedicated allow-listed
operator key, independently of account permissions. Use the native signed reads
with runtime-only inputs:

```bash
iroha --config /absolute/runtime/client.toml \
  --operator-private-key-file /absolute/runtime/operator.key ops runtime release
iroha --config /absolute/runtime/client.toml \
  --operator-private-key-file /absolute/runtime/operator.key ops runtime upgrade list
```

For `route_not_found` on release metadata, compare `/status` build identities and
the release route on each validator with the candidate source. An older serving
binary that lacks the route needs a qualified, history-preserving rollout; an
API token or account grant cannot add it. An `operator_signature_missing` reply
on upgrade state requires the signed read above. Keep operator authentication,
Parliament authorization and provider-owner completion policy intact.

The doctor also requires the exact two-field operator-signature `401` from
`/v1/sumeragi/status` and, in full scope, the exact two-field canonical-account
`401` from `/v1/soracloud/status`; arbitrary gateway challenges fail closed. Exact runtime
topology and four-replica Inrou convergence belong to the signed Inrou canary,
not the public route-posture probe.

The Taira rollout asset is Digital Shekel `7ZepsJTHCVLKsrFFNZGSRGZgvBhv`
(`ds#boi.is`, scale 2); XOR `6TEAJqbb8oEPmLncoNiMRbLEK6tw` (scale 9) remains
the transaction-fee asset.

KUSD `4wunkFvKZdcBcHKFCQ9QHfAMy3p4` (`kusd#universal`, scale 9) is a test asset
native to Taira. Genesis defines it and mints its whole supply of 1 000 000 000.
A generated deployment gives it to the account of `client.toml`, which also
funds the faucet; the template gives it to the account that holds the genesis
XOR and Digital Shekel. SCCP carries it to TON testnet on the `ton-testnet-kusd`
route (`specs/sccp.md` §2.3), whose Taira escrow accepts exactly this definition.

SCCP carries XOR to Solana testnet on the `solana-testnet` route
(`specs/sccp_solana.md`) and to the Ethereum testnet Sepolia on the
`ethereum-sepolia` route (`specs/sccp.md` §2.3). Their escrows and their light
clients exist only on a network that was founded with them: pass
`--sccp-testnets` next to `--sccp-operator-public-key` to
`iroha taira seat-parliament`. Add `--private-payments` to found the network with
private payments (`specs/ironwood_runtime_transition.md`), account signing keys and
signed vault deposits as well (`specs/account_signing_keys.md`). No later change adds
private payments to a network that has the SCCP accounting. Such a network starts
without a pool: a holder of `CanEnactGovernance` creates one per asset with steps 5 to 7
of `specs/ironwood_activation_runbook.md`.

The offline `taira inrou-stage` command assigns the canary an immutable
`artifact-<digest>` service version derived from the complete canonical bundle
with only the version field cleared. Final guest publication references are
therefore part of the revision identity. A staged directory and receipt bind
the service manifest, container manifest, materialized bundle, and both SoraFS
manifests; changing any input produces a different revision. Its required
`--bind-validator-config-dir` must name the owner-only directory containing
exactly `peer0.toml` through `peer3.toml`; all four base configs must be fresh,
must match the staged placement set, and must not already contain an Inrou
table.
`--sorafs-retention-epoch` is a required nonzero absolute Unix-second boundary;
the receipt and both manifests bind it exactly, and a retry must reuse the same
value to reproduce the original manifest digests. Every manifest carries that
same value in both the pin policy and its sole metadata entry,
`soracloud.retention_epoch=<epoch>`; extra metadata is rejected. A retry reuses
an exact `Approved` record, waits for an exact `Pending` record, and registers
only a `Missing` record.

The signed `taira inrou-canary` mutation path checks authoritative SoraCloud
state before publishing either staged SoraFS manifest. `deploy` requires the
service to be absent. `upgrade` requires it to exist at a different immutable
revision; replaying the current staged revision fails before upload. That
preflight produces a mandatory signed compare-and-set condition: deploy binds
service absence, while upgrade binds the exact current version, service and
container manifest hashes, positive process generation, and the current config
and secret generations. The ledger checks the condition atomically in the same
transaction that admits the new revision, so revision or material drift after
preflight cannot become a lost update. Process, config, and secret generations
use checked monotonic increments; an exhausted counter fails closed and never
wraps or saturates into a replayable token.

An Inrou upgrade is an atomic 100% revision replacement. It cannot supersede an
active rollout or change the service execution plane, container runtime, or
route identity. The admitted revision becomes the sole current revision; no
baseline, split-traffic, rollback-serving, or other compatibility revision is
kept active.

After the explicit mutation, convergence requires the exact current/latest
version, both staged manifest hashes, four placements, and a positive process
generation on every status poll. A failed or changed status generation discards
all collected route evidence. Each accepted health response must also carry Torii-owned
served-service, served-version, replica-slot, process-generation, and
materialized-bundle headers. Torii only stamps those headers for an
authoritatively healthy placement whose host capability is valid, unexpired,
and matches the validator, peer, backend, and guest ISA, and whose exact bundle,
generation, and snapshot peer identity match the node-local process. Local-only
health or an expired host advert never substitutes for authoritative state.
Both local and remote ingress overwrite upstream values, so guest self-reporting
or a stale process cannot satisfy the proof.

An explicitly authorized public write canary is an ordered durable protocol,
not a one-shot command. `iroha taira public-reset apply` prepares, privately
persists, submits, and recovers the `onboarding`, `faucet`, and `final-canary`
children in that order. The low-level `iroha taira write-canary` command accepts
one child and one of `--prepare-envelope`, `--submit-prepared-envelope-fd`, or
`--recover-prepared-envelope-fd`; later preparation also requires the exact
Applied predecessor envelope. Do not invoke it manually unless implementing or
auditing that coordinator protocol. Keep the populated example client config
and owner-only onboarding-token file in the admitted runtime workspace.
The faucet child additionally requires `--faucet-authority`,
`--faucet-authority-public-key`, `--faucet-asset-id`, and `--faucet-amount`; these
must come from the signed inventory and never from a prepared response.

Do not persist signing keys, onboarding tokens, bearer tokens, or forwarded
authorization headers in this repository.

## SoraFS on Taira

The Taira launcher accepts the exact 4, 5 and 8 GiB non-provider profiles,
all with a 2.5 GiB SoraFS cap. The provider profile has a 12 GiB budget and
a 7.5 GiB cap. For retained validators, see the
[profile migration and capacity checks](../../../docs/source/taira_validator_config_retirement.md).
Inrou V1 requires its own preseeded store and disallows running the embedded
provider on the same validator. On these validators, storage-backed endpoints
such as `/v1/sorafs/capacity/state` return HTTP 404 with `feature_disabled`.

To serve content alongside Inrou, provision separate provider nodes. Genesis
of the network in `/data/taira-kusd` already contains what only the chain can
give ([`taira_deploy_genesis.py`](../../../scripts/taira_deploy_genesis.py)):

- provider admission. `InitializeSorafsProviderAdmissionV1` names the council and
  the three providers of [`sorafs_founding.json`](sorafs_founding.json). Any
  other provider needs the Parliament effect `Admit`.
- the SoraFS permissions, among them reserve policy, provider credit and
  replication completion, each in its own scope. Those of a single provider cover
  the three providers and sixteen identities reserved for later.
- the gateway-compliance operator role. The bridge operator receives the
  permissions and the role, and passes the permissions on to the accounts that
  do the work.

Block 1 does not contain, and the installer does not set up,

- the provider nodes with their storage services. The four validators store no
  SoraFS content;
- DNS and a TLS certificate for the CID host suffix. Use a dedicated
  registrable domain on the Public Suffix List rather than a `sora.org`
  subdomain, so hosted content cannot set cookies for other `sora.org` sites.

The older public network 2536 has its own
[one-use bootstrap decision](../../../specs/sorafs/taira_repair_v1.md). It needs the
matching release, qualification and all four scheduled signatures, and says
nothing about this network.

For nginx edge configurations with literal CID origins, set
`map_hash_bucket_size 128` in the HTTP scope before the first map, unless the
existing setting already accommodates the longest origin. Validate the assembled
configuration with `nginx -t` and check exact origin matching. Keep the provider
names and the storage of each network apart, also of the older 4978 and 2536.

Publishing needs no granted permission. Any account that pays the pin and
transaction fees can register a manifest and receives compact finality
evidence (commit certificates and Merkle paths, no block bodies) for its own
publication assertions.

## Retained source-coupled assets

- `config.toml` and `genesis.template.json` are canonical profile sources
  consumed by compiled Kagami/config/genesis tests. The genesis source omits
  the runtime-generated validator topology and Parliament citizens, is not a raw
  or signable manifest, and is not an input to the disposable generator. `config.toml` is also the compiled source of the
  Parliament seating profile used by `iroha taira seat-parliament` and
  `iroha taira doctor`.
- `privacy_bootstrap_plan.json` and `privacy_rollout_plan_v1.json` remain
  coupled to Kagami's compiled privacy bootstrap feature. Kagami emits one
  height-1 template of twelve ordered registration/explicit-activation pairs,
  with no activation notice or observation-height delay. The template remains
  unexecuted until an authorized governance transaction applies it. The rollout
  carries no caller-authored assurance or availability claims. It proceeds
  only when the authenticated committed Exact12 manifest reports every one of
  the twelve rows as `production-qualified`; missing release, audit, security,
  or deployment evidence therefore halts rollout. The rollout plan pins the
  exact `Cargo.lock`, and the plan's own SHA-256 is pinned in the bootstrap plan
  and in Kagami. After any dependency change, run
  `scripts/update_taira_privacy_rollout_pins.py` to move all three together.
- `dns_records.json`, `explorer.runtime-config.json`, `sorafs_sites.json`, and
  `taira-canary-client.example.toml` describe the live public profile. The
  Explorer runtime config carries the exact genesis-derived `NETWORK_ID`, the
  fixed public Torii origin, and `toriiForceBaseUrl: true`; retired feature
  flags are not accepted by the first-release Explorer.
- `validator_roster.example.toml`, the edge renderer, nginx template, and edge
  installer manage public ingress. The `taira-explorer.sora.org` TLS vhost
  serves static files from `/var/www/taira-explorer` by default. Pass
  `--explorer-root` for a different absolute path. Keep `/status` and `/v1`
  on the Torii host. Both Torii CORS and the public-edge CORS map admit
  the exact `https://taira-explorer.sora.org` browser origin.
  The public Torii virtual host streams request bodies to its selected peer
  with `proxy_request_buffering off`, so signed fee quotes and transaction
  bodies do not depend on nginx client-body temporary-directory permissions.

The edge upgrades WebSockets for Connect, events, block streams and SoraFS
orderbook, reputation and reserve events. The installer accepts
`--public-upstream-validator`, repeated `--sorafs-site` and
`--soracloud-alias-route` bindings, and `--taira-mlkem-loopback-port` for a
running Connect relay. Supply every binding on each render. Site verification
contacts the selected origins even without `--install`.

After commissioning, stage Uranai browser access in a separate edge update
before its first publication. Verify the prepared package locally and pass
`--uranai-site-cid CID` for each approved release you intend to keep. Compare
the resulting HTTPS origin with the build's `gateway_origin`. This option
permits the exact origin on public Torii without probing the unpublished site.
It also disables access logging and retries for ballot submissions and forwards
only the host, media type and HTTP framing with the ballot. The TLS edge can
still observe the client address and timing. Check the complete configuration
and retained routes before reload, then run Uranai's publication dry run.
Use `--sorafs-site` separately to select serving replicas once a site exists.

The edge renderer's `--validator-listeners-only` scope emits only the four peer
upstreams and TLS listeners. It requires explicit `--validator-listen-address`
IP literals and existing `--tls-certificate` / `--tls-certificate-key` paths;
it does not infer TLS options or change the separately managed public routes.
Verify assigned interfaces, each forwarding socket's validator binding and the
complete candidate with the serving host's native nginx before activation.
This scope preserves the signed request URI and does not install or reload nginx.

For an edge on a separate native host, `--private-backend-listeners-only` emits
four unchanged-URI HTTP listeners at the explicit RFC1918
`--backend-listen-address` and consecutive `--backend-port-base` ports. It
requires `--backend-trusted-edge-address`, admits only that source, and retains
the caller headers sanitized by the TLS edge. The roster must select four exact
loopback Torii upstreams. Verify both hosts' interface/socket identities and
native nginx admission before activating either scope.

The edge installer validates with the fixed production executable
`/usr/sbin/nginx`. Dry runs may run unprivileged; installation and reload must
run as root into a root-owned include directory. Installed configuration is
published atomically as root-owned mode `0644`. Install and reload runs hold an
exclusive owner-only `.taira-edge-install.lock` in that directory for the full
render, validation, publication, reload, and rollback transaction. The installer
validates a private snapshot, requires the published bytes to match that exact
fingerprint, and rechecks content and metadata before and after live validation
and reload. Rollback never overwrites a changed target; it retains the
owner-only recovery copy for explicit operator handling. Executable overrides
and Homebrew-specific target discovery are intentionally not supported.

The compiled `iroha taira public-reset`
preflight/apply pair is the sole reset surface; there is no compatibility alias
or parallel schema. Keep `scripts/taira_devnet.py` limited to disposable
process orchestration and end-to-end smoke verification.
