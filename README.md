# Hyperledger Iroha

[![GitHub License](https://img.shields.io/github/license/hyperledger-iroha/iroha)](./LICENSE)
[![OpenSSF Best Practices](https://www.bestpractices.dev/projects/960/badge)](https://www.bestpractices.dev/projects/960)
[![OpenSSF Scorecard](https://api.scorecard.dev/projects/github.com/hyperledger/iroha/badge)](https://scorecard.dev/viewer/?uri=github.com/hyperledger/iroha)

Hyperledger Iroha 3 is a deterministic blockchain platform for public,
permissioned, and consortium deployments. It provides account and asset
management, on-chain permissions, and smart contracts through the Iroha
Virtual Machine (IVM).

> Workspace status and recent changes are tracked in [`status.md`](./status.md).

## First-release Scope

Iroha 3 is the first public release described by this repository. Workspace
defaults, quickstarts, SDK guidance, and operator documentation target Iroha 3,
where signed payload availability is a consensus requirement.
Public and in-depth guidance is maintained in the sibling `iroha-docs`
repository; this repository retains only concise contributor notes and
code-adjacent specifications.

## Repository Layout

- [`crates/`](./crates): core Rust crates (`iroha`, `irohad`, `iroha_cli`, `iroha_core`, `ivm`, `norito`, etc.).
- [`integration_tests/`](./integration_tests): cross-component network/integration tests.
- [`IrohaSwift/`](./IrohaSwift): Swift SDK package.
- [`kotlin/`](./kotlin): Kotlin/JVM SDK for Kotlin and Java consumers, with separate Android client and wallet modules.
- [`javascript/iroha_js/`](./javascript/iroha_js), [`python/`](./python), and [`csharp/`](./csharp): JavaScript, Python, and .NET SDKs.
- [`docs/`](./docs): concise repository-local and code-adjacent documentation;
  public Iroha 3 documentation is maintained in
  [`iroha-docs`](https://github.com/hyperledger-iroha/iroha-docs).

Use the [dependency and ownership map](./docs/repository_map.md) to locate
implementation boundaries, SDK modules, and validation owners.

## Quickstart

### Prerequisites

- Rust, pinned by [`rust-toolchain.toml`](./rust-toolchain.toml); `rustup` installs
  the right version on the first build
- Contributor checks require [ripgrep](https://github.com/BurntSushi/ripgrep) and
  Python 3.11 or newer.
- Optional: Docker + Docker Compose for local multi-peer runs

Install the pinned script dependencies in a virtual environment. The Taira
capacity tests start isolated Python children that cannot import user-site packages.

```sh
python3 -m venv .venv
. .venv/bin/activate
python3 -m pip install -r scripts/requirements.txt
```

Run `make doctor` to check all of this and get the command that fixes anything missing.

### Build and Test (Workspace)

Everyday commands:

```bash
cargo build                # Default members, including the daemon, CLI and Kagami
cargo test -p <crate>      # One crate's tests
make dev-workflow          # Format check, then lint, build and test what your branch changed
```

Full workspace runs, which take far longer:

```bash
cargo build --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace --features iroha_torii/test-fixtures
cargo fmt --all
```

Notes:

- Plain `cargo test` from the repository root runs the default workspace
  members. For an explicit full-workspace run including all Torii integration
  targets, use `cargo test --workspace --features iroha_torii/test-fixtures`.
  A full Torii run uses `cargo test -p iroha_torii --features test-fixtures`;
  owning unit-test mutation checks use `--lib` without that feature.
  Use `cargo test -p <crate>` for other focused crate suites.
- Ordinary builds use Cargo's native jobserver and libtest's normal thread
  selection. Memory-constrained evidence, packaging, and network lanes set
  explicit local limits in their own scripts instead of serializing every
  developer build. `cargo build --workspace` builds libraries and the shipping
  executables; generators, probes, benchmarks, and evidence programs require
  their explicit target feature, normally `--features dev-tools`.
- Full workspace build can take about 20 minutes.
- Full workspace tests can take multiple hours.
- On WSL, make sure the Windows-side `.wslconfig` gives the VM enough memory,
  swap, and host disk headroom for a large Rust workspace. For constrained VMs,
  `scripts/run_full_tests.sh --wsl-safe --target-dir /tmp/iroha-wsl-tests`
  defaults to one Cargo job and one test thread, disables incremental
  compilation, and runs the non-integration tests one package at a time.
- The workspace targets `std`; IVM is the sole Iroha VM. Wasm, WASI, and no-std implementations, SDK adapters, build targets, and release artifacts are prohibited.
- Heavier local UI/media helpers are explicit features in default builds:
  `cargo run -p mochi-ui --features gui` for the egui desktop shell and
  `cargo run -p iroha_cli --features offline-visual-codecs -- offline petal
  encode --format gif ...` for Petal Stream animated GIF output. The SoraFS browser/SDK local QUIC proxy is available
  with `cargo build -p sorafs_orchestrator --features local-quic-proxy`.

### AArch64 Linux cross builds

This ARM build is an independent build check. For the public Taira host on OVH,
use the [release procedure](docs/source/taira_release.md) with its default
`x86_64-unknown-linux-gnu` target.

Use the corrected Zig driver for GNU/Linux release builds; it preserves static
crypto libraries and the assembly features already requested by their sources:

```sh
scripts/cargo_zigbuild_linux.sh --jobs 6 -- zigbuild --locked --profile release \
  --target aarch64-unknown-linux-gnu -p irohad --bin iroha3d_taira
```

Prerequisites are Python 3.10+, Cargo with `cargo-zigbuild`, Zig, and the Rust
Linux target. Set `IROHA_ZIG_BINARY` to an absolute Zig executable when pinning a
release toolchain. Reuse the same Cargo target directory. A release still needs
its clean signed source, recorded tool identities and runtime qualification.

### Fast Local Rust Loops

Keep Cargo's default target directory warm and scope the command to the crate
or binary being changed. The helper keeps the system linker by default,
enables `sccache` when installed, and exposes opt-in modes for repeated local
work:

```bash
# Fast source-check loop; Git commits do not invalidate status-only build metadata.
scripts/cargo_fast.sh --stable-local-metadata --incremental -- check -p iroha_core --lib

# Iterate on the node leaves together (irohad, iroha_cli, iroha_torii and
# iroha_kagami in one invocation) so they share one feature-unified iroha_core
# artifact per edit. Per-crate checks still catch crate-specific feature gates.
scripts/cargo_fast.sh --stable-local-metadata --incremental --node-set

# Repeated tests reuse the same warm target as ordinary local builds.
scripts/cargo_fast.sh --stable-local-metadata --incremental -- \
  test -p iroha_core --lib <test_name>

# Runnable optimized binaries without paying the production release-profile cost.
scripts/cargo_fast.sh --stable-local-metadata --incremental -- \
  build --profile local-release -p irohad --bin iroha3d
```

Omit `--jobs` to let Cargo use its native jobserver; use `--jobs N` only to cap
memory-heavy local builds. Use a small number of
stable `--target-slot` names only when concurrent tasks need isolated Cargo
locks; creating a fresh dated or temporary target for every build defeats
incremental reuse. Dev and test profiles both enable incremental compilation;
the contributor `scripts/dev_workflow.sh` runs its affected checks through the
same wrapper with stable local metadata and the existing target. Existing target
overrides remain explicit; the workflow never creates a dated build directory.
For intentionally cold, memory-constrained or isolated lanes, use
`--no-incremental` to improve `sccache` reuse across targets. Incremental mode
(`--incremental` or inherited `CARGO_INCREMENTAL=1`) explicitly disables
config-selected compiler wrappers so a configured `sccache` cannot reactivate.
To retain compiler instrumentation, set `RUSTC_WRAPPER` or
`CARGO_BUILD_RUSTC_WRAPPER` explicitly to its executable; `RUSTC_WRAPPER` takes
precedence, including an explicit empty value. The
wrapper clears the exact single-worker Cargo/CMake fingerprint inherited from
local automation so its fast defaults can take effect; pass
`--preserve-build-limits` when those inherited limits are intentional. Explicit
test-runner limits such as `RUST_TEST_THREADS` are preserved. The
`local-release` profile and `--stable-local-metadata` are local-development
tools only; release, packaging, and evidence workflows must keep using the
unchanged `release` or `deploy` profiles and exact source metadata. Linker
selection is explicit (`--linker auto` or `--linker <path>`) because a linker
that is faster on one platform can be slower on another.

`--parallel-frontend N` runs rustc's parallel front end (`-Zthreads=N`) for the
repository's own crates under `crates/`, whose single-threaded type and borrow
checking dominate local builds (about 25–35% faster for `iroha_torii` with
`N = 8` on a busy machine). Dependencies and build-script probes compile
unchanged, and Cargo reuses the same artifacts with or without it. It relies on
an unstable rustc option enabled only for those rustc processes, so it is a
local-development accelerator: the helper refuses it for `--release` and the
`release`, `deploy` and `apple-release` profiles.

```bash
scripts/cargo_fast.sh --parallel-frontend 8 --stable-local-metadata --incremental -- build -p irohad
```

### Targeted Test Commands

```bash
cargo test -p <crate>
cargo test -p <crate> <test_name> -- --nocapture
```

### SDK Test Commands

Swift, from the repository root. This builds the native bridge first; plain
`swift test` needs an already authenticated matching native artifact:

```bash
python3.12 scripts/test_swift_local.py
```

Kotlin and Java consumer tests use JDK 21. Build the host bridge and fixture
generator from this checkout before running the suite. From the repository
root on macOS or Linux, with Cargo's default target directory, run

```bash
cargo build --locked -p connect_norito_bridge --no-default-features --features privacy-production-enabled
cargo build --locked -p kotlin-fixture-gen --features dev-tools
export IROHA_NATIVE_LIBRARY_PATH="$PWD/target/debug"
export IROHA_KOTLIN_FIXTURE_GEN_BIN="$IROHA_NATIVE_LIBRARY_PATH/kotlin-fixture-gen"
cd kotlin
./gradlew :core-jvm:test --console=plain
```

The Android unit tests also need the Android SDK. See the
[Kotlin build instructions](./kotlin/README.md#build-instructions) for the
toolchain versions. From `kotlin/`, run

```bash
./gradlew :client-android:testDebugUnitTest :kagemusha-wallet-android:testDebugUnitTest --console=plain
```

## Run a Local Network

Build the tools from one checkout, then start a four-validator network without
supplying configuration files:

```bash
cargo build -p iroha_kagami -p irohad -p iroha_cli
export PATH="$PWD/target/debug:$PATH"

kagami localnet up
kagami contract deploy examples/hello/hello.ko
kagami contract call Hello::universal --entrypoint hajimari
kagami contract call Hello::universal --entrypoint greet --readback count
kagami contract view Hello::universal --entrypoint count
kagami localnet down
```

`kagami` and `iroha3d` must come from the same build. `up` checks this before starting
anything. After a rebuild it keeps a stopped network's ledger when the new binaries can
still open it, and tells you to run `kagami localnet reset local` when they cannot.

State and credentials are retained in a private store for the enclosing git repository
or Musubi workspace, so every subdirectory uses the same network. `down` stops the owned
validators and preserves the ledger. Deployment accepts a `.ko` source, `.to` bytecode,
or Musubi package directory; it starts the default localnet automatically when no context
is selected.

`kagami localnet up` prints the network's `client config` path. Pass it to the `iroha`
CLI to work with the same network, for example
`iroha --config <client config> ledger domain list`.

For a network of separate machines, `kagami node init --dir ./node` creates each
validator's keys and starter config on its own host, and `kagami network create` signs
genesis for the collected roster and writes the files every node shares; see
[the daemon guide](./crates/irohad/README.md#configuration).

See [Kagami](./crates/iroha_kagami/README.md) for native package builds, context
selection and private data space commands. Explicit artifact generation uses
`kagami localnet generate`; the [swarm guide](./crates/iroha_kagami/docs/swarm.md)
covers generated bundles and Docker Compose. Current runtime and release gates
remain tracked in the [developer goals](./specs/kagami_mochi_devex_goals.md).

For a disposable four-validator smoke test, run
`scripts/deploy_localnet.sh --release --smoke-transfer`. It generates fresh
development keys, checks all validator configs, waits for a committed block on
each peer, verifies XOR, then registers a recipient and transfers one unit.
Each run prints its private temporary directory and stop command. Use
`--out-dir <path>` for a fixed location and add `--force` only to replace
that localnet. The script checks the binaries before stopping the old peers.
Use `--no-build` with matching prebuilt binaries or `--seed` for reproducible
development fixtures. Add `--validator-algorithm ml-dsa` to exercise ML-DSA
or `--consensus-mode npos --npos-epoch-blocks 8` for short epochs. Operator-signed
networks use the [Kagami genesis tools](./crates/iroha_kagami/README.md).

For local runtime benchmarks, `--ivm-cache-max-bytes 268435456` sets a 256 MiB
retained IVM cache limit per peer. The launcher writes the limit under
`[pipeline]` in each generated validator config before validation. File-based
validator startup ignores environment overrides. Omit this option to keep
the generated settings.

To send confirmed test pings to that disposable localnet, set `IROHA_BIN` to
the printed CLI binary and run `python3 scripts/load_test.py --config <client.toml>`
with the printed client path. This uses Python 3.11 or later, requires an HTTP
loopback address with an explicit port and charges fees to the local authority.

For Docker Compose v2 on Linux, prepare a four-validator project using a
local image that includes Kagami. This writes private keys to a new directory
and prints the start command.

```sh
bash scripts/check_docker_compose.sh --prepare "$HOME/iroha-compose" hyperledger/iroha:dev
```

`scripts/check_docker_compose.sh <local-image>` checks the three development
snapshots and runs a fresh four-validator bundle prepared by the same image.
It requires Docker Compose v2 on Linux and removes its temporary project on exit.

For daemon-specific native deployment steps, see [`crates/irohad/README.md`](./crates/irohad/README.md).

## API and Observability

Torii exposes both Norito and JSON APIs. Common operator endpoints:

- `GET /status`
- `GET /v1/pipeline/preflight`
- `GET /metrics`
- `GET /v1/parameters`
- `GET /v1/events/sse`

Node-local reads that expose peer addresses, clock state, pipeline load or
policy, and recovery/retention internals are not public projections. In the
first release, `GET /v1/peers`, `/v1/time/status`,
`/v1/pipeline/preflight`, `/v1/pipeline/recovery/{height}`, `/v1/policy`, and
`/v1/proofs/retention` require a fresh `OperatorSignature` bound to the exact
genesis `NetworkId`, method, substituted path, query, and empty body. Operator
clients dispatch each read once with redirects and retries disabled; bearer or
API-token fallback is not accepted. The peer diagnostic response is bounded by
the resolved P2P total-connection ceiling, and proof-retention status aggregates
counts in one pass without materializing proof identifiers.

For liveness checks, prefer the queue-aware fields in `/status`: use
`queue_size` as the gate and compare `time_since_last_block_ms` against your
alert threshold; `/v1/pipeline/preflight` reports the chain
`sumeragi.block_cadence_ms`. An old block
timestamp alone is not a stall when the queue is empty.

See the full endpoint reference in the
[public Iroha documentation](https://docs.iroha.tech/reference/torii-endpoints.html).

Contract deployment is a locally signed consensus transaction flow. Clients
upload and finalize bytecode, register the locally signed manifest, then submit
`CommitContractDeployment` with the exact expected authority nonce and previous
alias target. Torii never accepts deployment private keys and does not expose a
server-side deploy or deploy-bundle route. The maintained public HTTP paths are:

- `GET /v1/contracts/artifacts/{dataspace_id}/{code_hash}` and
  `GET /v1/contracts/artifacts/{dataspace_id}/{code_hash}/bytes` for registered artifacts
- `POST /v1/contracts/aliases/resolve` for the current signed alias binding
- `POST /v1/contracts/view/batch` for batched read-only contract queries in one
  round-trip

For the public-safe Torii posture, contract call/view/status routes stay public.
The bounded app surfaces ship enabled so a default node exposes its complete
production API:

- `torii.webhooks_enabled = true` by default, with destination guard rails
- `torii.zk_attachments_enabled = true` by default, with quotas and sanitization
- trader/app rollups such as `/v1/contracts/rollups/swaps/fills` and
  `/v1/contracts/rollups/trader/account` remain app-facing surfaces rather than
  part of the public-safe baseline
- deployments may explicitly disable either subsystem when policy requires a
  reduced surface

## Codex Integration

This repo includes Codex-facing SORA live-network surfaces:

- [`plugins/iroha/`](./plugins/iroha): an installable Codex app/plugin with the
  built-in Taira MCP preset.
- [`skills/sora-taira-testnet/`](./skills/sora-taira-testnet): a standalone
  Codex skill for live Taira testnet workflows.
- [`skills/sora-minamoto-mainnet/`](./skills/sora-minamoto-mainnet): a
  standalone Codex skill for live Minamoto mainnet workflows.

Install a standalone skill from a GitHub checkout of this repo with:

```bash
python3 "${CODEX_HOME:-$HOME/.codex}"/skills/.system/skill-installer/scripts/install-skill-from-github.py \
  --repo <owner>/<repo> \
  --path skills/sora-taira-testnet

python3 "${CODEX_HOME:-$HOME/.codex}"/skills/.system/skill-installer/scripts/install-skill-from-github.py \
  --repo <owner>/<repo> \
  --path skills/sora-minamoto-mainnet
```

Restart Codex after installation so the selected skill appears in the Skills
tab.

## Taira deployment

Run `make deploy-taira` from a clean, signed `optimizations` checkout on a
[provisioned controller](./docs/source/taira_release.md#deploy-taira). It builds
and verifies all nine programs, discovers the four validators and generates the
deployment records. Compatible updates keep the ledger. If all four validators
confirm incompatible history, the command stops and leaves them running. It
never replaces an occupied ledger, except the one network for which the owner
[approved a replacement](./docs/source/taira_release.md#replace-the-one-approved-network)
with `--replace-network`. Retain all four stores and the controller's
`network.json`, and never clear a store to get past this stop. A new genesis
for any other occupied network needs the separately authorized
[full-State cutover](./specs/account_id_commitment.md#92-owner-decision-and-taira),
which this command cannot perform. Apart from the approved replacement, only
four verified vacant seats get fresh signed genesis.

For a disposable four-validator Taira rehearsal, use a native x86_64 Linux
host with KVM API 12 and the required locked Inrou identities. As uid 0,
[prepare the x86_64 guest workspace](configs/soranexus/taira/README.md#prepare-the-x86_64-guest-workspace)
with `iroha taira inrou-workspace`. This offline step requires no client config.
Run `python3 scripts/taira_devnet.py up --inrou-canary-dir <owner-only-workspace>`
from the current `optimizations` checkout to build the native binaries and
qualify the guest workload. Use `check` to inspect it and `down` to stop the
peers and delete the managed network. The launcher records peer identities
in owner-only `peerN.process.json` V1 files and controls peers through held
Linux pidfds. It rejects legacy PID files and non-Linux process control. `check`
is read-only and requires the exact owner-only V1 guest
qualification record produced by `up`; it revalidates the retained input,
stage, CLI/source/target identities, and fresh four-route live evidence without
repeating the mutating canary or signed ping.
The command
delegates config/genesis generation to the current Kagami binary and
transaction/API checks to the current daemon and CLI. See
[`configs/soranexus/taira/README.md`](./configs/soranexus/taira/README.md).

## Core Crates

- [`crates/iroha`](./crates/iroha): client library.
- [`crates/irohad`](./crates/irohad): peer daemon binaries.
- [`crates/iroha_cli`](./crates/iroha_cli): reference CLI.
- [`crates/iroha_core`](./crates/iroha_core): ledger/core execution engine.
- [`crates/iroha_config`](./crates/iroha_config): typed configuration model.
- [`crates/iroha_data_model`](./crates/iroha_data_model): canonical data model.
- [`crates/iroha_crypto`](./crates/iroha_crypto): cryptographic primitives.
- [`crates/norito`](./crates/norito): deterministic serialization codec.
- [`crates/ivm`](./crates/ivm): Iroha Virtual Machine.
- [`crates/iroha_kagami`](./crates/iroha_kagami): key/genesis/config tooling.

## Documentation

Public and in-depth Iroha 3 documentation is published at
[docs.iroha.tech](https://docs.iroha.tech/) from the
[`hyperledger-iroha/iroha-docs`](https://github.com/hyperledger-iroha/iroha-docs)
repository.

This repository keeps concise contributor guidance and documentation coupled to
the implementation, including the [`docs/` index](./docs/README.md), the
[Norito wire-format specification](./norito.md), crate and SDK READMEs, formal
artifacts, and the current [`status.md`](./status.md) and
[`roadmap.md`](./roadmap.md). Building or testing Iroha does not require a
sibling `iroha-docs` checkout.

Consensus is the sans-IO Sumeragi core in
[`crates/iroha_sumeragi`](./crates/iroha_sumeragi), specified with its safety
and liveness argument in [`specs/sumeragi.md`](./specs/sumeragi.md). Its
deterministic simulator and Lean conformance tests run with
`cargo test -p iroha_sumeragi --features sim`, and
`scripts/sumeragi_mutation_gate.py` checks that every protocol mutation listed
in the spec is killed by a named test.

## Translations

Localized public documentation is published at
[docs.iroha.tech](https://docs.iroha.tech/) and maintained in
[`iroha-docs`](https://github.com/hyperledger-iroha/iroha-docs).

## Contributing and Help

- Contribution guide: [`CONTRIBUTING.md`](./CONTRIBUTING.md)
- Community/support information: [public Iroha documentation](https://docs.iroha.tech/)
- Security policy: [`SECURITY.md`](./SECURITY.md)

## License

Iroha is licensed under Apache-2.0. See [`LICENSE`](./LICENSE).

Documentation is licensed under CC-BY-4.0: http://creativecommons.org/licenses/by/4.0/
