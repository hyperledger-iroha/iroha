# Kagami Docker Compose

## Prepare a localnet

From the repository root on Linux, use a local image that contains both
`kagami` and `iroha3d`. The Docker daemon must be able to bind-mount your
chosen directory with the same numeric file owners. The helper never pulls
or builds an image. To use the published development image, pull it first.

```bash
docker pull hyperledger/iroha:dev &&
  bash scripts/check_docker_compose.sh --prepare "$HOME/iroha-compose" hyperledger/iroha:dev &&
  cd "$HOME/iroha-compose" &&
  docker compose up --no-build --pull never --wait --wait-timeout 180
```

`--prepare` creates a private mode-`0700` directory and refuses existing
paths. It runs the image's Kagami twice,
first for `localnet generate`, then for `docker`. It validates the project
with Compose v2 and leaves the validators stopped. Compose automatically reads
`compose.yml` and `compose.override.yml` from the project directory. The override
runs each daemon as the user who generated the bundle and gives it a writable
`/config/runtime` tmpfs. Keep both files and the private `localnet/` directory
together. Use `docker compose down` to stop, then repeat the `up` command to
resume the same network. If preparation fails, the new directory may contain
private keys.

For a disposable check of the current checkout, follow the
[daemon Compose check](../../irohad/README.md#docker). It builds the pinned
local image and runs the helper without `--prepare`. That mode checks all
three seeded samples, starts a fresh four-validator network, waits for health
and removes its temporary project on exit.

## Usage

```text
kagami docker [OPTIONS] --peers <COUNT> --config-dir <DIR> --image <NAME> --out-file <FILE>
```

### Options

- `-p, --peers <COUNT>`: Specifies an exact Sumeragi `3f + 1` validator
  committee in the supported range 4 through 31.

- `-s, --seed <SEED>`: Enables deterministic development mode.
  - This mode generates validator identities from the public seed and requires the three
    `IROHA_GENESIS_*_FILE` sources plus one `IROHA_PEER<N>_CONFIG_FILE` per peer when Compose is evaluated.
  - Omit this option for the normal prepared-bundle workflow. There is no implicit random
    identity generation.

- `-H, --healthcheck`: Includes a healthcheck for every service in the configuration. 
  - Healthchecks use predefined settings. 
  - For more details on healthcheck configuration in Docker Compose files, see: [Docker Compose Healthchecks](https://docs.docker.com/compose/compose-file/compose-file-v3/#healthcheck).

- `    --peer-config <FILE>`: Loads peer overrides from a TOML file.
  - This option is development-only and requires `--seed`.
  - The file provides the human-readable service names and external port mappings for each peer.
  - Example:
    ```toml
    [[peers]]
    name = "alpha"
    p2p_port = 2000
    api_port = 9000

    [[peers]]
    name = "beta"
    p2p_port = 2001
    api_port = 9001
    ```
  - The number of entries must match `--peers`.

- `-c, --config-dir <DIR>`: Selects the authoritative prepared bundle.
  - Normal mode requires `genesis.json`, exactly `peer0.toml` through `peerN.toml`,
    `genesis.signed.nrt`, `genesis.public_key`, and `genesis.expected_hash`.
  - Kagami reads each source config without ambient environment overrides and
    rejects `extends`. It verifies the canonical signed body and signer, checks
    that every instruction batch exactly realizes the bound `genesis.json`
    manifest (including the staging-derived consensus commitment), then
    requires every peer config's chain, verifier key, exact hash, trusted
    roster, validator identity, and PoP map to agree exactly with the signed
    `RegisterPeerWithPop` roster.
  - With `--seed`, only `genesis.json` is used for policy validation.
  - Kagami derives a content-addressed, container-safe projection from each
    validated `peerN.toml` and mounts it as the `/config/peer.toml` Compose
    secret. Before publication it reparses the projection without ambient
    overrides or inheritance and proves that the Sumeragi fingerprint,
    deterministic execution policy, and Nexus/AMX consensus context are
    unchanged. The launcher passes the projection's BLAKE3 digest to `iroha3d`,
    which reads, hashes, and parses the same bytes at startup.
  - Projection of a flat peer config (Sora network bundles) rewrites durable
    paths to `/storage` and public auxiliary paths to `/config/runtime`. Private
    Torii account-onboarding and faucet key files are mounted as dedicated
    Compose secrets; their bytes never appear in Compose YAML or environment
    variables. Byte-exact public policy assets, including binary Norito inputs,
    are interned by digest, stored as base64 Compose configs, and decoded into
    `/config/runtime` before `iroha3d` starts.
  - A peer config that sets `data_dir` (as `kagami localnet generate` writes
    it) is rendered in container form instead. See
    [Node data directories](#node-data-directories).
  - The source peer configs, source manifest, genesis private signing key, and
    client credentials are never mounted, and the bundle directory itself never
    is: a `data_dir` validator mounts only its own node data directory. Prepared
    mode also fails closed when a requested transport, CIDR filter, or
    helper-service mode cannot be represented without changing the validated
    runtime semantics.

Every validator port is published on `127.0.0.1` of the Docker host only.
Validators reach each other through the Compose network. To let another host
reach a validator, add `<host address>:<port>:<port>` to its `ports` in a
Compose override file. Never do that for a manifest rendered with `--seed`:
anyone who knows the seed has its private keys.

The generated Compose manifest is validator-only and contains no genesis
signing key or signing service. In normal mode it reuses the exact validator
identities from the prepared bundle and mounts read-only secrets for the
validated content-addressed config projection, verifier key, independently
approved exact hash, and signed body. Validator private keys are never
serialized into Compose YAML or environment variables: a flat config keeps
them inside the file-backed config secret, and a `data_dir` config keeps them
in the mounted node data directory. A validator with a flat config receives a
named `/storage` volume. That form accepts fresh state only: it neither imports
nor migrates an existing live validator state tree into those volumes.
Fresh-state admission checks every effective path that the projection
replaces; relative paths, including omitted defaults, are resolved against the
prepared bundle directory instead of Kagami's ambient working directory. The
generator checks that the roster matches signed genesis.

To generate the manifest manually, use the local candidate from the
[daemon Compose check](../../irohad/README.md#docker) and Kagami from the
same revision. Run the commands from the repository root.

```bash
image="iroha-compose-candidate:$(git rev-parse --verify 'HEAD^{commit}')"
kagami localnet generate --peers 4 --out-dir ./localnet
kagami docker \
    --peers 4 \
    --config-dir ./localnet \
    --image "$image" \
    --out-file ./compose.yml
```

The manual command writes `compose.yml` and the projected configs without
generating the override. Before starting the project, ensure that
the daemon UID (1001 by default in the root Dockerfile) matches the bundle
owner and can write `/config/runtime`. The helper in
[Prepare a localnet](#prepare-a-localnet) sets both through an override.

`kagami localnet generate` emits and cross-checks the complete prepared bundle. An
equivalent manually prepared bundle may use
`kagami genesis sign --expected-hash-out`; that command emits one canonical
LF-terminated `hash:<64 uppercase hex>#<CRC16>` NetworkId file selected through
client `network_id_file` and validator `genesis.expected_hash_file`. Its
`peerN.toml` identities and PoPs must match the signed roster exactly. Generated
launchers reject an empty
body or anything other than the canonical identity plus one LF before invoking `iroha3d`;
`iroha3d` parses the checked NetworkId and repeats body, signature, verifier-key,
checksum, marker-bit, and exact-hash validation.

### Node data directories

`kagami localnet generate` gives every validator one node data directory,
`nodes/peerN`, and names it as `data_dir` in `peerN.toml`. The validator,
SoraNet transport and streaming keys are the owner-only files of
`nodes/peerN/secrets/`; the node derives every state path, including its
consensus safety records, under `nodes/peerN/state/`. Such a peer config holds
no private key and no state path, and `kagami docker` renders it in container
form:

- The projected config sets `data_dir = "/var/lib/iroha"`, binds on `0.0.0.0`
  and advertises the Compose service names. It names no key and no state path:
  the node derives both from the mounted directory. Durable paths outside the
  `data_dir` layout are placed under `/var/lib/iroha/state`.
- Each service bind-mounts its validator's `nodes/peerN` at `/var/lib/iroha`
  (read-write, for `state/`) and `nodes/peerN/secrets` again read-only at
  `/var/lib/iroha/secrets`. Compose never creates a missing source. Keys are
  the mounted files themselves: they are not copied into the projection and
  never appear in the config, the Compose YAML or the environment.
- The mounted files keep their host ownership and mode, and `iroha3d` applies
  its key custody checks to them (owner-only, single link, owned by the daemon
  user). The image daemon UID must therefore own the node data directory, as it
  must own the projected `/config/peer.toml`.
- State stays in `nodes/peerN/state/` beside the keys. There is no storage
  volume and no fresh-state requirement: a validator that already has state
  and safety records keeps them, and is never restarted on an empty volume.
  Do not run the containers and the bundle's `start.sh` against one bundle at
  the same time.
- The launcher runs `iroha3d` from `/var/lib/iroha` with `umask 077` and passes
  `--sumeragi-assert-fresh-key` only by consuming the empty one-shot token
  `/var/lib/iroha/state/sumeragi-first-boot` that bundle generation writes,
  and only while neither the safety records nor the installation log exist:
  the same rule as the generated `start.sh` (Sumeragi spec §7.4). Missing
  history alone never asserts freshness, because a key whose history was lost
  may already have signed. Without history and without a token the container
  refuses to start and names the two choices: create the empty one-shot
  marker `state/sumeragi-reanchor` to start once without the assertion, so the
  same key re-anchors through probes (§7.4 R2), or rotate the key. A token
  beside existing history also refuses. Kagami refuses a `data_dir` bundle
  whose chain is a public chain identity.
- Kagami refuses a `data_dir` config that sets an inline private key, an
  explicit key file, or a state path the layout derives (such as
  `kura.store_dir` or `sumeragi.records_dir`): keys and consensus state outside
  the node data directory would not follow the validator into its container.
  A config that selects a compiled `profile` is refused as well.

The explicit `--seed` development mode is for relocatable samples such as the
checked-in Compose fixtures. For an existing `docker-compose.dev.yml` rendered
as in [Examples](#examples) with `--print` omitted, supply the matching inputs
when Compose evaluates the file.

```bash
export IROHA_GENESIS_PUBLIC_KEY_FILE="$PWD/dev-bundle/genesis.public_key"
export IROHA_GENESIS_SIGNED_FILE="$PWD/dev-bundle/genesis.signed.nrt"
export IROHA_GENESIS_EXPECTED_HASH_FILE="$PWD/dev-bundle/genesis.expected_hash"
export IROHA_PEER0_CONFIG_FILE="$PWD/dev-bundle/peer0.toml"
export IROHA_PEER1_CONFIG_FILE="$PWD/dev-bundle/peer1.toml"
export IROHA_PEER2_CONFIG_FILE="$PWD/dev-bundle/peer2.toml"
export IROHA_PEER3_CONFIG_FILE="$PWD/dev-bundle/peer3.toml"
docker compose -f ./docker-compose.dev.yml up --no-build --pull never
```

Each peer requires an existing single-link, mode-0600 TOML file owned by the
container daemon UID. Use a prepared bundle without `--seed` when a config
references a node data directory with its own keys and first-boot token.
The [Compose check](../../../scripts/check_docker_compose.sh) uses that mode
to run all four validators.

Those files must have been prepared by the same Kagami revision for the exact
same seed, peer count, and consensus/profile policy. Port and service-name
overrides affect launcher endpoints but do not enter the index-based validator
key derivation. This mode is deterministic and intentionally not a production
custody path.

- `-i, --image <NAME>`: Specifies the Docker image used by the peer services. 
  - By default, the image is pulled from Docker Hub if not cached. 
  - Pass the `--build` option to build the image from a Dockerfile instead. 
  - The image must be built from the same Git revision as Kagami.

- `-b, --build <DIR>`: Sets the Compose build context to the specified directory.
  - This option does not supply Dockerfile build arguments. For the repository
    Dockerfile, use the [pinned prebuild](../../irohad/README.md#docker) and pass
    its local image name to `--image` without `--build`.
  - Do not rebuild if the image has been cached. 
  - The provided path is resolved relative to the current working directory.

- `    --no-cache`: Always pull or rebuild the image even if it is cached locally.

- `-o, --out-file <FILE>`: Sets the path to the target Compose configuration file.
  - The output must be outside `--config-dir`, is rendered beside its destination,
    and is published atomically only after serialization succeeds.
  - If the file exists, the app will prompt its overwriting.
  - If the TTY is not interactive, the app will stop execution with a non-zero exit code.
  - To overwrite the file anyway, pass the `--force` flag.

- `-P, --print`: Print the generated configuration to stdout instead of writing it to the target file.

- `-F, --force`: Overwrites the target file if it already exists.

- `    --no-banner`: Do not include the banner with the generation notice in the file.

## Examples

To keep a project built from this checkout, run the
[pinned build and disposable check](../../irohad/README.md#docker) from a clean
checkout first. Prepare a separate directory with the same local image.

```bash
image="iroha-compose-candidate:$(git rev-parse --verify 'HEAD^{commit}')"
bash scripts/check_docker_compose.sh --prepare "$HOME/iroha-compose-local" "$image"
```

The short `kagami docker --build` form only selects a build directory.
It does not supply the repository Dockerfile's required arguments.

To preview a deterministic development manifest, use the generated
`localnet/genesis.json` for policy validation. The preview prints to stdout.
The target path determines relative paths. Launching a seeded manifest
requires the matching development files described above.

```bash
kagami docker \
    --peers 4 \
    --seed Iroha \
    --healthcheck \
    --config-dir "$HOME/iroha-compose-local/localnet" \
    --image "$image" \
    --out-file ./docker-compose.dev.yml \
    --print
```

## NPoS devnet workflow

1. Produce one random-custody NPoS bundle. The generator records `npos`, includes
   `sumeragi_npos_parameters`, signs the exact validator/PoP roster, and writes
   every peer config against the same exact hash.

   ```bash
   kagami localnet generate \
       --peers 4 \
       --consensus-mode npos \
       --out-dir ./cfg
   ```

2. Render Compose from that bundle. Do not pass `--seed`: prepared mode refuses
   missing, extra, or mismatched validator files and cryptographic artifacts.

   ```bash
   kagami docker \
       --peers 4 \
       --config-dir ./cfg \
       --image hyperledger/iroha:dev \
       --out-file ./compose.yml
   ```

Kagami derives the runtime identities from the validated configs. Use the same
daemon ownership and writable runtime settings as for a fixed committee.
Developer localnets omit account onboarding and faucet services.

The exact `3f + 1` committee and projection checks do not remove the standard
BFT assumptions: liveness remains conditional on at most `f` Byzantine
validators, eventual synchrony, and terminating local validation and storage.

## Note on configuration structure

When using the `--build` option, the first validator declares the image build
and the remaining validators reuse that image. Compose completes project image
builds before starting the validator-only service set, avoiding redundant
builds without introducing a runtime bootstrap service.
