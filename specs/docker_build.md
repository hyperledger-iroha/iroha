# Docker Builder Image

This container is defined in `Dockerfile.build` and bundles all toolchain
dependencies required for CI and local release builds. The image now runs as a
non-root user by default, so Git operations continue to work with Arch Linux’s
`libgit2` package without resorting to the global `safe.directory` workaround.

## Build arguments

- `BUILDER_USER` – login name created inside the container (default: `iroha`).
- `BUILDER_UID` – numeric user id (default: `1000`).
- `BUILDER_GID` – primary group id (default: `1000`).

When you mount the workspace from your host, pass matching UID/GID values so
generated artifacts remain writable:

```bash
docker build \
  -f Dockerfile.build \
  --build-arg BUILDER_UID="$(id -u)" \
  --build-arg BUILDER_GID="$(id -g)" \
  --build-arg BUILDER_USER="iroha" \
  -t iroha-builder .
```

The toolchain directories (`/usr/local/rustup`, `/usr/local/cargo`, `/opt/poetry`)
are owned by the configured user so Cargo, rustup, and Poetry commands remain fully
functional once the container drops root privileges.

## Running builds

Attach your workspace to `/workspace` (the container `WORKDIR`) when invoking the
image. Example:

```bash
docker run --rm -it \
  -v "$PWD":/workspace \
  iroha-builder \
  cargo build --workspace
```

The image keeps the `docker` group membership so nested Docker commands (e.g.
`docker buildx bake`) remain available for CI workflows that mount the host PID
and socket. Adjust group mappings as needed for your environment.

## Canonical Iroha artefacts

The first-release workspace emits the canonical `iroha` client, `irohad`
validator daemon, and standalone `sorafs_governance_dag` service. Run
`make build`, or set a deployment profile explicitly with
`BUILD_PROFILE=deploy bash scripts/build_canonical_binaries.sh --target <triple>`.
Linux deployment builds require the independently reviewed source-owned signer
and exact manifest pins plus the complete signed PTX bundle; current `None`
approval cannot ship.
The target selects CUDA on Linux and default Metal on macOS; the build host does
not select the backend. Ordinary development builds do not require CUDA tooling
or a driver. Deterministic release bundles
and generic runtime images include all three; the Governance service still
requires its exact deployment-owned runtime-provider broker and public config.

Generators, probes, fixture refreshers, and evidence programs are excluded from
ordinary workspace builds. Invoke those targets explicitly with their documented
features, including `dev-tools` where required.

## Runtime Images

The repository-root `Dockerfile` builds the runtime image used for published
`irohad` containers. The supported `CONFIG_PROFILE` values are:

- `single` — embed the default single-node bundle under `/config`
- `nexus` — embed the Nexus sample bundle under `/config`
- `taira` — ship the public Taira static bundle under
  `/opt/iroha/configs/soranexus/taira` and expect an operator-owned validator
  config to be mounted at `/config/config.toml`

The build uses the tracked workspace lockfile with `cargo --locked`.
`CONFIG_PROFILE=taira` includes the nine executables in
`scripts/taira_release.py`, including the Connect relay, attachment sanitizer
and Bootle/Lantern broker. `BINARIES` can add executables to this profile.
The image starts `iroha3d_taira`, which adds fixed-descriptor signer custody
to the daemon. Packaging a helper does not provision its credentials or start
an independent service.

Only the Taira Docker source build selects the standalone relay through
`iroha_torii/taira-connect-bin`. The in-node Connect service remains part
of Torii's default `node-api`. The Taira image also adds
`iroha_torii/zk-proof-tags`, `irohad/telegram-alerts` and
`irohad/profiling-endpoint` to the default software signer.
Proof tag queries keep Torii's access and rate controls.
Telegram delivery requires explicit runtime settings and a Developer or
Full telemetry profile. The CPU profiler at `/debug/pprof/profile` requires
an operator signature.

For a Linux x86_64 build, set `IROHA_RUST_BUILDER_IMAGE` and
`IROHA_RUNTIME_IMAGE` to reviewed digest-pinned base images. The runtime
base must provide a package source with the required QEMU lifecycle support.
From a clean checkout of the revision to build, run

```bash
revision="$(git rev-parse HEAD)"
docker build --platform linux/amd64 \
  --build-arg IROHA_RUST_BUILDER_IMAGE="${IROHA_RUST_BUILDER_IMAGE:?}" \
  --build-arg IROHA_RUNTIME_IMAGE="${IROHA_RUNTIME_IMAGE:?}" \
  --build-arg IROHA_GIT_COMMIT_HASH="$revision" \
  --build-arg VERGEN_GIT_SHA="$revision" \
  --build-arg CONFIG_PROFILE=taira \
  -t hyperledger/iroha:taira-local .
```

The Taira-aware entrypoint requires `IROHA_TAIRA_GENESIS` to name an
operator-materialized complete manifest and starts:

```bash
iroha3d_taira --sora --config /storage/runtime-config.toml --genesis-manifest-json "$IROHA_TAIRA_GENESIS"
```

Keep validator-specific runtime material out of the image. Mount the exact
operator-owned `/config/config.toml` and complete genesis manifest read-only,
set `IROHA_TAIRA_GENESIS` to the latter path, and never point it at the bundled
`genesis.template.json` source. The entrypoint copies the configuration to
`/storage/runtime-config.toml` before starting `iroha3d_taira`. Mount that
validator's canonical Ed25519 private-multihash record, including its trailing
newline, at the fixed path
`/run/secrets/iroha-taira-runtime-signer.private_key`. The mounted secret must
be a regular, single-link, 71-byte file owned by the container's effective UID
(`1001` by default) with exact mode `0600`. The entrypoint opens only that path
as the persistent restart source. It copies the validated bytes into the fixed
owner-`0700` private runtime directory as a separate owner-`0600`, single-link
launch file, verifies the source did not change during the copy, and opens the
launch file read/write as inherited descriptor `198`; there is no signer-path
argument or environment override. `iroha3d_taira` closes descriptor `198`,
validates the duplicate snapshot, then overwrites, syncs, truncates, and syncs
the launch file before provider resolution or node startup. The mounted source
is never written or truncated and remains available for restart.

This example shows the entrypoint mounts for one validator. Set
`TAIRA_VALIDATOR_DIR` to its private directory outside the checkout. Prepare
the configuration, complete manifest and signer for container UID `1001` and
give that UID a dedicated writable `storage` directory. Add any other mounts
and host resources required by the validator configuration.

```bash
docker run --rm --platform linux/amd64 \
  --env IROHA_TAIRA_GENESIS=/config/genesis.json \
  --mount type=bind,src="${TAIRA_VALIDATOR_DIR:?}/config.toml",dst=/config/config.toml,readonly \
  --mount type=bind,src="$TAIRA_VALIDATOR_DIR/genesis.json",dst=/config/genesis.json,readonly \
  --mount type=bind,src="$TAIRA_VALIDATOR_DIR/runtime-signer.private_key",dst=/run/secrets/iroha-taira-runtime-signer.private_key,readonly \
  --mount type=bind,src="$TAIRA_VALIDATOR_DIR/storage",dst=/storage \
  hyperledger/iroha:taira-local
```

The daemon uses the canonical rANS tables compiled into `iroha3d` unless
`streaming.codec.rans_tables_path` names another artefact; the runtime image also
carries the repository tables under `/opt/iroha/codec/rans/tables` for explicit paths.

For a validator bootstrapping from a signed genesis payload, also mount the
payload read-only. The entrypoint accepts `IROHA_TAIRA_SIGNED_GENESIS` and
rewrites the copied runtime config so `genesis.file` points at the mounted
payload path before `iroha3d_taira` starts.

For a disposable local four-validator Taira network, do not build a custom
container corridor. Use the same-revision bare-metal smoke:

```bash
python3 scripts/taira_devnet.py up \
  --inrou-canary-dir /private/runtime/taira-inrou-canary
python3 scripts/taira_devnet.py down
```

The disposable launcher keeps four owner-`0600` persistent signer sidecars for
restart and stages a distinct owner-`0600` FD198 launch copy per peer. Each
daemon consumes its launch copy before startup; `down` stops the cohort and
deletes both the persistent sources and every validated launch remnant.

To include the optional read-only full product-route diagnostic in the mandatory
guest-workload qualification, run:

```bash
python3 scripts/taira_devnet.py up \
  --inrou-canary-dir /private/runtime/taira-inrou-canary \
  --full-doctor
```

The rehearsal requires Linux x86_64, uid 0, KVM API version 12 and the canonical
locked Inrou identities before it builds or replaces a cohort. It builds
`kagami`, `iroha3d_taira`, `iroha`, `sorafs-node` and `attachment_sanitizer`
from the same revision. The required `--inrou-canary-dir <owner-only-workspace>`
supplies guest and bundle inputs for four separate stores. The harness verifies
all four hosted replicas and their authoritative route. `--full-doctor` adds
read-only checks of the broader public product routes.

This optional local diagnostic is not public-ingress qualification. Run the
same-revision `iroha taira doctor` directly against a public ingress when
qualifying that deployment.

## Build memory and time

The root `Dockerfile` builds the daemon its `CONFIG_PROFILE` starts (`iroha3d`
for `single` and `nexus`, `iroha3d_taira` for `taira`), its profile tools and
every executable `BINARIES` names in one Cargo invocation with the `deploy` profile, so each
crate compiles once. Both daemons link the whole node, so an image links only
one of them unless `BINARIES` names the other. The profile uses ThinLTO. The
largest compiler processes are the daemon's ThinLTO link and `iroha_core`
(about 9–11 GiB each with two jobs, 13–14 GiB with eight), then
`iroha_data_model` and `iroha_torii` (about 9–10 GiB each). Each link optimizes
and generates machine code for its whole program again: the daemon takes about
66 CPU-minutes, `kagami` 47 and `iroha` 20, about two thirds of the image's
compiler CPU time.

Cargo's job count bounds how many of these processes run at once and how many
modules a link optimizes in parallel, so it sets the peak memory of the build.
On a 24 GiB Docker VM pass `--build-arg CARGO_BUILD_JOBS=2`.

## Release acceleration contract

The Linux/Windows daemon's mandatory target dependency selects the existing IVM
CUDA feature; macOS retains Metal. Docker and Nix retain an inventory-only
preflight for all thirteen fixed regular, non-symlink bundle files. Rust owns the
single canonical authenticated admission relation and rejects supplied material
without genuine source approval. Ordinary Cargo with absent approval and absent
material remains CPU-capable in every profile; strict shipping CUDA refuses.
No recipe forwards a CUDA trust environment value, compiler mode, daemon alias
or caller-selected public-key pin.

The private source-owned `REVIEWED_CUDA_BUNDLE_PINS` is literally `None` until an
independent review can approve the genuine signer and exact signed manifest.
Python release owners use one stable source metadata reader and compare both
pins with held source/prebuilt identities; metadata provides no native authority.
The single prebuilt V1 `acceleration` record still contains exactly
`ivm_features`, `cuda_trusted_key_sha256`, and `cuda_bundle_sha256`, with sorted
unique production features. CUDA targets require `cuda`, `default` and `metal`;
macOS requires default Metal and null CUDA identities. Old daemon alias tokens
and incomplete records are rejected directly.

These checks bind a reviewed prebuilt to the target and source bundle. The IVM
build gate verifies signatures and every source/PTX identity; physical kernel
counters, scalar parity, failure recovery, and performance profiles remain
separate release evidence. The repository currently lacks the qualified signed
PTX bundle and signer input, so shipping CUDA remains an open gate.
