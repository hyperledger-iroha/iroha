# Kagami

Kagami provides managed developer networks and native contract deployment, plus
operator tooling for genesis, validator keys, and inspection. Managed commands
use the shared `iroha_deploy` engine and Musubi deployment service.

Genesis JSON admits up to 16 MiB including base64 expansion. A single encoded
instruction may use the remaining document space. Binary genesis and codec
readers allow 16 MiB per byte vector and 64 MiB of aggregate elements, with
a 64 MiB input and 128 MiB allocation limit. The default IVM program limit
remains 4 MiB. JSON array entry limits are checked separately.

## Build

From anywhere in the repository, build `kagami` together with the daemon it starts:

```bash
cargo build -p iroha_kagami -p irohad
```

This places both in `target/debug/` from the repository root. `kagami localnet up` runs the
`iroha3d` beside it, so a `kagami` built on its own cannot start a network, and the two must
come from the same source. `up` checks that before it starts anything.

The native CLI package builds the matching `iroha` client, Kagami worker and
standard daemon together in one locked Cargo invocation:

```bash
cargo xtask kagami-bundle --profile debug
```

It publishes `target/kagami-bundle/kagami-<os>-<arch>-debug/bin/{iroha,kagami,iroha3d}`
with a sorted hash inventory. Use a fresh `--out` directory for another immutable
package. The default release command requires the exact committed public preset at
`defaults/developer/network-profiles.nrt`, including Taira, through the same release
selector as Mochi. It refuses missing release input or a caller replacement before
building or creating output. The approved artifact remains a release-owner prerequisite;
the packager creates no signing authority. Debug packages may omit presets or use
`--network-profiles <artifact.nrt>` for explicit development input. The manifest retains
the selected image digest and public source provenance. Use the packaged `iroha` for
network and dataspace deployment and recovery so the client matches the worker and daemon.
The CLI package requires no Mochi desktop;
`cargo xtask mochi-bundle` remains the separate desktop application packager.

Kagami supports BLS-normal and ML-DSA-65 validator identities for fixed and NPoS committees.
Optional crypto features come from `iroha_crypto`:

- `--features gost` enables the TC26 GOST R 34.10-2012 parameter sets
- `--features sm` enables SM2 tooling

Example:

```bash
cargo build --bin kagami --features "gost,sm"
```

## Help

- The [default command reference](CommandLineHelp.md) covers the standard build.
  Builds with `xmss-finality` also include [XMSS enrollment](XmssCommandLineHelp.md).
- Regenerate CLI help from the repository root with `scripts/tests/consistency.sh --update cli-help`.
  Its guarded producer stages successful output before replacing each snapshot.

## Quickstart

Start or resume a four-validator localnet without supplying configuration:

```bash
kagami localnet up
kagami contract deploy examples/hello/hello.ko
kagami contract call Hello::universal --entrypoint hajimari
kagami contract call Hello::universal --entrypoint greet --readback count
kagami contract view Hello::universal --entrypoint count
kagami localnet down
```

Install the native CLI package with `kagami` and `iroha3d` side by side.
State and credentials live outside the project in a private store for the enclosing git
repository or Musubi workspace, so every subdirectory shares one network; `--workspace`
selects a different one. `down` retains the ledger; `localnet reset local` deliberately
retires it. `contract deploy` also accepts `.to` or a Musubi package directory and starts
the default localnet when no context has been selected. Use `context list`, `context show`,
or `context use NAME` to inspect or select retained environments. `up` and `context show`
print the `client config` path to pass to `iroha --config`.

`contract call` caps fees at 1000 units of the network's generated fee asset unless
`--max-fee` says otherwise. `localnet logs --peer 0` reads a validator's output, and
`--follow` keeps printing it.

After a rebuild, `up` checks that the new `iroha3d` accepts the stopped network's signed
genesis. If it does, the network moves to the new binaries and keeps its ledger; if not, `up`
refuses and names `localnet reset`. A network that never became ready is simply replaced.
Networks created with `--with-storage` and attached private data spaces stay bound to the
binaries that created them.

The default network starts four validators and funds a developer account.
Local storage and package-registry services are explicit:
`kagami localnet up registry --with-storage`. This creates and selects a separate
network. An existing network always retains its original profile. `localnet up`
allows 120 seconds for a standard network and 600 seconds for a storage network,
including a restart without `--with-storage`. Use `--timeout` to select a budget
of 1 to 600 seconds. Startup returns as soon as readiness is verified.

For contracts declaring `hajimari`/`始まり`, the deployment result includes the
canonical hook name and parameter types. Deployment does not invoke that hook;
run it before other calls or views if it has not already succeeded. Repeat and
resume results do not infer its current state from the artifact.

`kagami package publish .` explicitly publishes a Musubi package using the retained generated
developer client and its `dev.universal` namespace intent. Select a network created with
`--with-storage` for local publication;
`--resume OPERATION_ID` and `--recover OPERATION_ID` require its existing selected context.
An explicit member manifest or directory selects that member; `--package dev.universal/NAME`
must match it. A workspace-root input keeps declared defaults and explicit package selection.
Begin requires exactly one selected member and validates that selection before managed startup.
`--detach` returns at the canonical durable seed-ingress boundary. Manifest namespaces are
never rewritten. Original namespace
custody, generation-bound publication/cache roots and the prepared native archive transport are
shared with `mochi_core::developer::DeveloperWorkspace::publish_package`. Neither frontend accepts
a replacement client TOML, copies a manager key into a daemon, or changes contract deployment.
The canonical publication outcome supplies human/JSON rendering and process status. Complete
three-provider publication and cold-package runtime qualification remain acceptance gates.

Private data spaces use a network endpoint, chain identity and address prefix installed
with the native bundle. The CLI discovers signed genesis and verifies native consensus
certificates directly through that endpoint; it retains the exact network identity. `kagami dataspace networks` lists the available names. With a
parent profile installed, the command surface is:

```bash
kagami dataspace up privateapp --network taira
kagami dataspace status
kagami contract deploy counter.ko --alias Counter::privateapp
kagami contract call Counter::privateapp --entrypoint hajimari --max-fee 1000
kagami contract call Counter::privateapp --entrypoint set --args '{"next":"7"}' --max-fee 1000 --readback current
kagami contract view Counter::privateapp --entrypoint current
```

This retains four owner-private local validators, their original owner identity,
and exact parent-operation journals. One paid request leases the dataspace and
its owner's `admin@privateapp` alias without adding a parent execution lane.
`--account-alias LABEL` selects another canonical owner label before first
provisioning; changing it on retry is refused. The original two-lease rent quote
and fee allowance survive interrupted preparation. A timeout leaves that work
available for status and retry. No separately published checkpoint or server access is
required. Combined live Taira attachment testing remains open.

Views and calls use an existing selected context and the verified deployed alias.
A call's positive `--max-fee` caps the combined self-grant and call in that private
root's native fee asset. `--timeout` fixes the original authorization and signed
expiry; `--prepare` retains both signed stages without dispatch. Recover the exact
printed journal with `kagami contract call --resume JOURNAL`; recovery does not
quote or sign replacement transactions. `--readback SELECTOR` observes an explicit
view after local `Applied`; the separate parent observation remains historical.

The [developer acceptance goals](../../specs/kagami_mochi_devex_goals.md) track
remaining native-platform, private-dataspace, and end-to-end qualification.

A network of separate machines, with every validator key created on its own host:

```bash
# on each validator host
kagami node init --dir ./node --public-address 203.0.113.7:1337
# once, with the `validator:` line every host printed
kagami network create --out-dir ./network \
  --validator "$VALIDATOR_A" --validator "$VALIDATOR_B" \
  --validator "$VALIDATOR_C" --validator "$VALIDATOR_D"
# on each validator host, after copying network.toml, genesis.signed.nrt and
# genesis.expected_hash and nexus-amx-context.v1.bin into ./node
iroha3d --config node/config.toml --sumeragi-assert-fresh-key
```

`node init` writes the validator, SoraNet transport and streaming keys to
`node/secrets/` in the layout `iroha3d` reads through `data_dir`, and a starter
`node/config.toml` that names only this node's key and listeners and includes
`network.toml` with `extends`. It prints `validator: PUBLIC_KEY@HOST:PORT=POP_HEX` for
`network create`, and never replaces existing keys or config.

For ML-DSA-65, pass `--validator-algorithm ml-dsa` to `node init` on **every**
validator host. The default is `bls_normal`. For Stock, keep the default
permissioned mode. The `network create` command infers the suite from the public
roster, generates independent genesis and operator keys using ML-DSA-65 for
an ML-DSA roster, verifies each proof
of possession, checks for an exact `3f + 1` committee of distinct keys at distinct
addresses, and signs genesis with a fresh genesis key. `network.toml` holds the chain, roster, `[genesis]` and every
consensus-bound section the genesis was signed with; with `genesis.signed.nrt` and
`genesis.expected_hash` it is all a node needs to start. Copy the generated
`nexus-amx-context.v1.bin` alongside them so `--check-config` can name exact fields
if the node's settings differ from signed genesis. `client.toml` signs as an operator
account holding the network's XOR and administrative permissions; its key and the genesis
key stay in the owner-only `secrets/` directory, which is never distributed. Pass
`--sumeragi-assert-fresh-key` only on a brand-new network's first boot; see the
[daemon guide](../irohad/README.md#configuration).

Existing Sora network / observer peer config, guided:

```bash
kagami wizard
```

Direct disposable localnet, permissioned by default:

```bash
kagami localnet generate --peers 4 --out-dir ./localnet
```

To generate four native ML-DSA-65 validators for a fixed Global committee, run

```bash
kagami localnet generate --validator-algorithm ml-dsa --out-dir ./localnet-ml-dsa
```

Check `validator_algorithm: ml-dsa` in the summary. Start the generated nodes with
`bash ./localnet-ml-dsa/start.sh`. Docker Compose requires BLS-normal validators.
The option selects all validator keys and proofs of possession in the signed
genesis roster. The bundle also generates independent ML-DSA-65 keys for the
genesis authority and funded client. HTTP operator, transport and streaming
identities use Ed25519. The chain's consensus key registration policy admits both
native suites. Registering a key cannot change the fixed committee. Narrowing
`sumeragi.keys.allowed_algorithms` locally causes the daemon to reject the
configuration after replay. Stock clients still require a separately provisioned
finality policy, execution and witness quorums, and an evidence service.

For NPoS testing, both `localnet generate` and `network create` accept an
ML-DSA roster with `--consensus-mode npos`. This selects ML-DSA for validator
votes and ceremony messages. Epoch selection still uses the threshold BLS
beacon. Commission that beacon before the first scheduled pulse.
For 22 through 31 ML-DSA seats, `localnet generate` increases the signed
transaction and decompression limits to fit the larger ceremony. The
block size, availability limits and non-transaction reserve stay fixed.
Existing networks keep their own committed limits. Strict Stock
rejects this consensus mode at policy installation. The public profile
requirements remain in [Kagami profiles](../../specs/kagami_profiles.md).

Direct NPoS localnet:

```bash
kagami localnet generate --consensus-mode npos --peers 4 --out-dir ./localnet-npos
```

To exercise committee transitions on a disposable chain, add `--npos-epoch-blocks 8`.
Kagami commits the epoch length in genesis and bounds the evidence and slashing
windows to the retained committee history. The minimum epoch length is three blocks.

Sora network bundles (Nexus, the public Taira chain and the private dataspace
presets) are generated separately; localnets never take a Sora profile or a
public chain identity:

```bash
kagami sora-network generate --profile nexus --peers 4 --out-dir ./nexus
```

For Docker Compose v2 on Linux, run these commands from the repository root.
The helper uses the image's own Kagami to prepare four validators in a new,
private directory. Substitute a local candidate tag to test your own build.

```bash
docker pull hyperledger/iroha:dev
bash scripts/check_docker_compose.sh --prepare "$HOME/iroha-compose" hyperledger/iroha:dev
cd "$HOME/iroha-compose"
docker compose up --no-build --pull never --wait --wait-timeout 180
```

Run `docker compose down` in the same directory to stop the validators. Reuse
the project for restarts. Its `localnet/` directory contains the keys and
consensus history. See [Compose preparation](docs/swarm.md#prepare-a-localnet)
for the underlying commands and file ownership requirements.

`localnet generate` uses operating-system-random keys by default and refuses a non-empty
output directory. Pass `--seed` only for reproducible development fixtures.

New signing keys default to ML-DSA-65. Select the algorithm explicitly for streaming and consensus identities.

```bash
kagami keys --out-dir ./account-custody
kagami keys --algorithm ed25519 --out-dir ./streaming-custody
kagami keys --algorithm bls_normal --pop --out-dir ./validator-custody
kagami keys --algorithm ml-dsa --pop --out-dir ./ml-dsa-validator-custody
```

`--out-dir` is required and must name a fresh directory. The generator atomically
publishes a complete mode-`0700` directory containing newline-terminated
`public.key` and owner-only `private.key` files. It refuses every existing
destination, including an empty directory, and never prints the private key.

The generator commands print a concise summary with generated paths and the
next handoff. `localnet generate` and `wizard` also emit a generated `README.md`
into the output directory.

## Main Flows

`kagami localnet up|status|logs|down|reset`
- Uses one retained generation and native supervisor per managed environment.
- Generates independent validator and developer identities, loopback ports,
  signed genesis, fixed-name runtime seeds, and private node/client configuration.
- Readiness requires all four validators and a signed committed smoke transaction.
- Native control IPC authenticates the owner; numeric PID files do not establish
  process ownership.
- Logs are bounded; `--json` returns public connection metadata with progress on stderr.
- Failed startup preserves its nonzero result and reports any retained status. JSON recovery
  actions contain exact argument arrays bound to the opened state store; reset reports the
  matching next startup action. Human output lists the action, name and state path separately.

`kagami dataspace up ALIAS --network NETWORK`
- Uses the installed parent profile and retains the original attachment work for recovery.
- Defaults to the exact alias as its local context name, including valid 63-character labels.
  `--name` selects an explicit context; managed names allow 1..63 ASCII letters, digits, `-`
  or `_`, starting with a letter or digit. Kagami and Mochi use the same shared name bound.
- Failed attachment reports any retained child and parent status separately, plus exact
  `dataspace status` and `localnet logs` actions for the requested context and state store.
  Observation or output failures preserve the original startup error and nonzero result.

`kagami contract deploy`
- Compiles `.ko`, verifies `.to`, or resolves a Musubi package through shared services.
- Derives a contract alias inside the selected environment's authorized dataspace.
- Quotes exact fees, retains signed transactions before dispatch, and verifies
  Applied evidence and artifact/alias readback before reporting completion.
- `--resume JOURNAL` recovers the original operation without rebuilding or signing
  replacements. Identical repeated deployments reconcile their retained operation.
- `kagami contract saved` lists each alias's resumable journal and whether it applied,
  without starting validators or signing; Mochi's Resume card shows the same list.

`kagami node init`
- Creates `<dir>/secrets/{validator,transport,streaming}.key` (owner-only, published
  atomically) and `<dir>/config.toml` with `data_dir = "."`
- The config names only this node's key and listeners and includes `network.toml` with
  `extends`; state paths, transport and streaming public keys, and the streaming codec
  tables are derived defaults
- Prints the node's `validator: PUBLIC_KEY@HOST:PORT=POP_HEX` roster entry
- Refuses an existing `secrets/` or `config.toml`

`kagami network create`
- Takes one `--validator` per genesis validator and refuses anything but an exact
  `3f + 1` committee of distinct keys from one suite with valid proofs of possession at
  distinct, dialable addresses, before creating any output
- Composes genesis with the localnet genesis helpers, signs it with a fresh genesis key,
  and binds it to the shared `network.toml` (chain, `trusted_peers`, `trusted_peers_pop`,
  `[genesis]`, `[sumeragi.keys]`, `[nexus]`), which it validates as a node reads it
- Writes `genesis.signed.nrt`, `genesis.expected_hash`, `genesis.public_key`,
  `nexus-amx-context.v1.bin`,
  `genesis.json` and an operator `client.toml` into a fresh owner-only directory; the
  genesis and operator keys stay in its `secrets/`
- `--chain-id` defaults to a fresh UUID; public SORA chain identities are refused

`kagami wizard`
- Guided observer-onboarding flow for the existing Sora Nexus network; use
  `localnet up` for a new local network
- Supports interactive and fully flag-driven non-interactive use
- Requires the operator-authenticated full validator peer/PoP roster encoded by
  the network's signed genesis; the generated local peer is not promoted to validator
- Stages `config.toml`, a non-signable `genesis.template.json` source, and a
  generated guide that requires the network-authoritative complete manifest,
  signed genesis block, and exact hash before showing the final `iroha3d`
  launch step

`kagami localnet generate`
- Bare-metal developer network generator
- Refuses the public Taira and Nexus chain identities; Sora network bundles
  come from `kagami sora-network generate`
- Requires an exact `3f + 1` validator count in `4..=31`, the Sumeragi global
  committee geometry
- Writes node essentials only: validator configs, signed genesis, `client.toml`
  for a funded client that pays fees in XOR (`xor#universal`), and the runtime
  operator signer for node diagnostics. There is no faucet, account
  onboarding, fee sponsorship, alias setup intent or SoraNet VPN operator, and
  `start.sh`/`stop.sh` need only bash
- Gives every validator one node data directory, `nodes/peerN`, which its
  `peerN.toml` names as `data_dir`. The validator, SoraNet transport and
  streaming keys are the owner-only files `validator.key`, `transport.key` and
  `streaming.key` of `nodes/peerN/secrets/`, and the node derives every state
  path under `nodes/peerN/state/`. A peer config therefore holds no private key
  and no per-path state setting; `iroha3d --config peerN.toml --check-config`
  loads it through the same key custody checks as any `data_dir` node
- Protects validator/client configs and the runtime operator signer with
  owner-only permissions and emits a bundle-wide `.gitignore`
- Emits `genesis.signed.nrt`, `genesis.public_key`, and
  `genesis.expected_hash` as a cross-checked runtime bundle. The latter contains
  one canonical checked `hash:<64 uppercase hex>#<CRC16>` NetworkId literal.
  An owner-only `genesis.private_key` is never mounted by generated Compose files
- Fresh-custody bundles keep directories and lifecycle scripts at `0700`, all
  other files at `0600`, and lifecycle scripts enforce `umask 077` for new
  logs and runtime state. Localnet start scripts retain pidfiles.
- Generated startup scripts launch each validator from its own node data
  directory (`nodes/peerN`) so relative default stores remain isolated across
  peers and restarts. They assert a fresh validator key only by consuming the
  empty one-shot token `nodes/peerN/state/sumeragi-first-boot` that generation
  writes, before the node's safety records or installation log exist. Missing
  history alone never asserts freshness: a start without history and without
  a token refuses and names the two choices, re-anchoring the same key through
  the one-shot `nodes/peerN/state/sumeragi-reanchor` marker or rotating it.
- Defaults to `permissioned` unless a perf preset requires `npos`

`kagami sora-network generate`
- Bare-metal Sora network generator: `--profile nexus` enforces
  public-dataspace rules, `--profile dataspace` selects dataspace defaults, and
  every Sora network runs `npos`
- For a disposable Nexus network whose client verifies Ed25519 faucet
  envelopes, run `kagami sora-network generate --profile nexus --ed25519-faucet
  --out-dir ./local-nexus`. The funded ledger client signs faucet claims, so
  both use the same Ed25519 identity. Other identities keep their default
  algorithms. Public chain identities and data space presets reject this flag.
- The public Taira chain identity (`--chain-id
  fc56984b-2be7-431d-840e-21514d1883f0`) selects the Taira layout. Taira start
  scripts emit only exact mode-`0600` process records and reject legacy
  pidfiles; `kagami sora-network validate-beacon-launch` validates one isolated
  post-DKG Taira peer launch for them
- For a fresh Taira rehearsal, `--peers 4 --taira-max-validators 7` signs a
  seven-seat global election ceiling while generating four founding validators.
  The ceiling defaults to four and accepts 4, 7, 10, …, 31. Three additional
  operators must still register, bond XOR and complete committee preparation.
  The existing committee must certify activation before the new seats vote.
  The flag applies only at genesis. Never regenerate an occupied network to
  change its election ceiling.
- Names its files like `kagami localnet generate` (`peerN.toml` beside the
  signed genesis artifacts), so `kagami docker` accepts either. Its validator
  configs are flat: they keep inline identities and explicit state paths

`kagami docker`
- Docker Compose generator for an authoritative prepared bundle from
  `kagami localnet generate` or `kagami sora-network generate` (or equivalent
  peer configs plus signed genesis artifacts)
- Normal mode omits `--seed`: Kagami parses every `peerN.toml` without ambient
  environment overrides, rejects `extends`, and verifies the exact signed
  genesis, manifest, expected hash, verifier key, validator identities, trusted
  roster, and PoPs as one binding. It does not generate replacement validator
  identities.
- Kagami proves that each container-safe projection preserves the Sumeragi,
  execution-policy, and Nexus/AMX fingerprints, mounts the projected TOML as a
  file-backed Compose secret, and passes its BLAKE3 digest to `irohad` for a
  read-hash-parse startup check. Validator keys and the private onboarding/faucet
  files of Sora network bundles are absent from Compose YAML and environment
  variables; the latter are mounted as separate Compose secrets.
- A peer config that sets `data_dir` (a developer localnet) is rendered in
  container form: the projection sets `data_dir = "/var/lib/iroha"` and names no
  key and no state path, and the container bind-mounts the validator's node data
  directory `nodes/peerN` there, with its `secrets/` mounted again read-only.
  Keys reach the node as the layout's owner-only files and are never copied or
  rendered inline; state and safety records stay beside them in
  `nodes/peerN/state/`. The container daemon UID must own those files. The
  launcher runs from `/var/lib/iroha` and, like `start.sh`, asserts a fresh
  validator key only by consuming the bundle's `state/sumeragi-first-boot`
  token before any history exists, and otherwise refuses an empty history.
  Kagami refuses a `data_dir` bundle with a public chain identity. It also refuses a `data_dir` config that sets an inline key,
  a key file or a state path outside its node data directory.
- Byte-exact public policy assets are interned by digest as base64 Compose
  configs and decoded into `/config/runtime` before `iroha3d` starts. For flat
  peer configs (Sora network bundles) prepared Compose accepts fresh state only,
  uses named validator storage volumes, never migrates live state, and resolves
  relative source-state paths and omitted defaults against the prepared bundle
  directory for freshness checks. Both forms fail closed on unsupported
  transport, CIDR-filter, or helper-service modes.
- `--seed` is an explicit deterministic development mode for relocatable sample
  manifests. That mode requires `IROHA_GENESIS_SIGNED_FILE`,
  `IROHA_GENESIS_PUBLIC_KEY_FILE`, and `IROHA_GENESIS_EXPECTED_HASH_FILE` when
  Compose is evaluated; those artifacts must match the seeded validator roster.

`kagami genesis`
- Power-user genesis generation, explicit source-template materialization, PoP
  embedding, validation, normalization, and signing helpers

`kagami verify`
- Profile-aware genesis verification for shipped Iroha 3 profiles

`kagami advanced`
- Low-level helpers that are not part of the main onboarding path:
  `client-configs`, `codec`, `kura`, `schema`, and `markdown-help`

## Iroha 3 Profiles

- Run `cargo xtask kagami-profiles --profile iroha3-dev --xor-allocations-dir <DIR> --genesis-creation-time-ms <MILLISECONDS> --out <PRIVATE_OUTPUT_DIR>`
  with a nonzero creation time and an output directory outside the checkout.
  For `iroha3-nexus`, change the profile and add
  `--nexus-xor-asset-definition-id <BASE58>`. Supply a matching
  `<profile>.json` in the allocations directory.
- Each profile directory contains `genesis.json`, `genesis.signed.nrt`,
  `genesis.public_key`, `genesis.expected_hash`, the `peerN.toml` validator
  configs, `verify.txt`, `docker-compose.yml` and `README.md`.
- Checked-in `genesis.template.json` files deliberately omit their consensus
  fingerprint and NPoS XOR pin and cannot be validated, signed, or used by a
  node. Materialize one explicitly with `kagami genesis materialize
  <SOURCE.template.json> --xor-asset-definition-id <CANONICAL_XOR_ID>` for NPoS, or generate a
  complete profile bundle with the command above. The XOR identity is committed
  in NPoS parameters; Taira uses `6TEAJqbb8oEPmLncoNiMRbLEK6tw`, while Nexus requires
  its own operator-provisioned identity. Validator allocations must be explicitly
  supplied in genesis; signing and startup do not mint missing stake or faucet funds.
- For a disposable four-validator Taira deployment, use
  `python3 scripts/taira_devnet.py up --inrou-canary-dir <owner-only-workspace>`;
  use its `check` and `down` subcommands
  for inspection and teardown. The low-level `iroha3-taira` Kagami profile
  remains available for manifest generation and verification, targets the live
  Taira chain id, requires NPoS, and requires `--vrf-seed-hex`. Disposable
  Taira lifecycle scripts require Linux pidfd/procfs APIs and deliberately have
  no `ps`, numeric-PID signal, shell-kill, or non-Linux fallback.

See [specs/kagami_profiles.md](../../specs/kagami_profiles.md) for
the profile-specific defaults.

## Validator PoP and Genesis Signing

For an independently held ML-DSA-65 key and native proof of possession, run

```bash
target/debug/kagami keys --algorithm ml-dsa --pop --out-dir ./validator-ml
```

Use `node init --validator-algorithm ml-dsa` when the host also needs its
transport and streaming identities and a starter configuration.

Generate BLS validator keys and PoPs:

```bash
target/debug/kagami keys --algorithm bls_normal --pop --out-dir ./validator-a
target/debug/kagami keys --algorithm bls_normal --pop --out-dir ./validator-b
target/debug/kagami keys --algorithm bls_normal --pop --out-dir ./validator-c
target/debug/kagami keys --algorithm bls_normal --pop --out-dir ./validator-d
```

Each directory contains `public.key`, `private.key`, and `pop.hex`; the private
key is owner-only and is never printed to the terminal.

Generate a genesis JSON:

```bash
target/debug/kagami genesis generate \
  --profile iroha3-dev \
  --ivm-dir ./ivm_libs \
  --genesis-public-key ed25519:... \
  --allowed-signing ed25519 --allowed-signing secp256k1 --allowed-signing bls_normal --allowed-signing ml-dsa \
  --consensus-mode permissioned \
  default
```

`crypto_admission_policy` is required in each raw manifest. Its `allowed_algorithms`
list is nonempty and follows canonical tag order without duplicates. Fresh public
Taira and Nexus manifests select the complete signing registry automatically,
including when the caller specifies the chain ID directly. Omit `--allowed-signing`
on these networks. Custom and development networks require an explicit list
using repeated `--allowed-signing` flags. Normalization signs one
`crypto_admission_policy_v1` parameter and rejects any second assignment in source
instructions. Curve membership is derived from the selected algorithms.

Sign with topology and PoPs:

Localnet generation partitions mixed asset and scoped namespace drafts before
staging and signing. Global permissions and subsequent account/asset registration
share the generated bootstrap phase. Scoped domain registration has its own input;
alias binding, global balance minting, ownership transfer and subsequent universal
service bootstrap continue in the next global input. Routing authenticates that
input against the original World before installing the asset alias. Normalization preserves authored
boundaries and refuses sources above the 11-input FASTPQ bootstrap limit. Generated
the canonical crypto admission policy and confidential parameters share one global input. Structured
parameter, topology, and IVM trigger batches cannot be partitioned.

```bash
target/debug/kagami genesis sign \
  genesis.json \
  --topology "$TOPOLOGY_JSON" \
  --peer-pop "$PK_A=$POP_A" \
  --peer-pop "$PK_B=$POP_B" \
  --peer-pop "$PK_C=$POP_C" \
  --peer-pop "$PK_D=$POP_D" \
  --private-key-file "$GENESIS_PRIVATE_KEY_FILE" \
  --expected-public-key "$GENESIS_PUBLIC_KEY" \
  --out-file genesis.signed.nrt \
  --expected-hash-out genesis.expected_hash
```

`TOPOLOGY_JSON` must contain those same four validators at distinct canonical
addresses. First-release NPoS admission requires an exact `3f + 1` committee,
so a two-validator signing example is intentionally unsupported.

For a native AMX participant, the input manifest must already select its private
dataspace and parent network. Supply `--amx-global-chain-id`,
`--amx-global-genesis`, and `--amx-global-successor` together. The two files are
the parent's canonical signed genesis and its genuine committed H2. Core's
certified-prefix verifier authenticates them before one participant instruction
is appended and the private genesis is staged and signed. Existing transactions
remain intact; duplicate participant registration and outputs that alias either
source are rejected. Managed private preparation acquires and retains the selected
parent's original G1/H2 under its authenticated release; reopening uses the same
complete capsule and signed generation. `--config` uses the node configuration
loader, including compiled profiles and the generated `data_dir` layout; its
claimed genesis identity must still pass runtime validation.

AMX registration on the parent is a separate administrative action. After explicit
`kagami localnet down NAME`, run `kagami dataspace register-amx NAME --admin-config
PARENT_ADMIN_CONFIG --fee-asset ASSET_ID --max-fee AMOUNT --deadline-unix-ms
ORIGINAL_UTC_DEADLINE`. The retained inactive generation supplies the child;
`PARENT_ADMIN_CONFIG` supplies a separately selected parent signer whose native
execution must hold `CanSetParameters`. No SNS permission implies this authority.
`--timeout` bounds this turn's I/O to 1–60 seconds. Retry with the same signer,
source, fees and original UTC deadline: the create-only journal preserves one
signed transaction and authenticated successful or rejected carrier. A rejected
original is terminal and never re-signed after a grant. Authorizing a distinct new
attempt needs a separate owner/API that is not implemented here. Only the certified successful result is
registration evidence; status alone is insufficient. Ordinary `kagami localnet up
NAME` restarts the retained generation. Signing material stays runtime-only.
Configure the daemon's [native AMX relay](../../specs/native_amx_relay.md)
separately for funded delivery in both directions and Global expiry.
Registration alone does not qualify full H2.

The one-line `genesis.expected_hash` output is the deployment trust root. It
carries the exact signed header hash as one canonical checked NetworkId literal.
Production templates select that same byte-exact file through validator
`genesis.expected_hash_file` and client `network_id_file`; do not copy the value
into independently rendered inline settings.

After an intentional genesis change, such as `iroha taira seat-parliament`, use
`genesis sign --replace-expected-hash '<PRIOR_NETWORK_ID>'` together with
`--expected-hash-out`, `--out-file`, `--bound-manifest-out`, and
`--nexus-context-output`. Seating prints
this command with the observed prior identity. Kagami locks and checks the
owner-held, single-link identity before output writes; a missing, stale, unsafe,
or concurrently held identity leaves the requested outputs unchanged. Without
this explicit option, publishing a different identity remains forbidden.

Replacement stages all four outputs, publishes the signed block, bound
manifest and the exact Nexus/AMX context preimage committed by the signed
genesis (`nexus-amx-context.v1.bin`), then publishes the identity last as a
commit marker. This is not a
multi-file atomic transaction. After interruption, consumers must reject any
bundle disagreement; retry the same command with the same prior identity. If
that prior is already stale, verify the exact signed block, manifest, and
published identity before proceeding. Do not rename identity files manually.

For seedless `kagami docker`, place that body and checked network identity beside the canonical
`genesis.public_key` and exact `peerN.toml` validator configs. Generation rejects
any signer, hash, identity, trusted-roster, or PoP disagreement. The generated
validator-only Compose projection rewrites operational paths to container
storage. Configured account-onboarding and faucet private-key files become
file-backed Compose secrets, while public binary policy inputs become
digest-interned Compose configs. The original bare-metal configs are unchanged.

## Streaming Identities

Iroha's streaming control plane always signs messages with an Ed25519 key. If a
validator uses another algorithm for its main identity, configure a dedicated
Ed25519 streaming identity:

```toml
[streaming]
identity_public_key  = "ed0120..."
identity_private_key = "802620..."
```

Use `kagami keys --algorithm ed25519 --out-dir ./client-custody` to generate that pair.

## Advanced Examples

- [Norito codec](docs/codec.md)
- [Kura block inspection](docs/kura.md)
- [Docker Compose generation](docs/swarm.md)
