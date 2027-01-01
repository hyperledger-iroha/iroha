# Command-Line Help for `kagami`

This document contains the help content for the `kagami` command-line program.

**Command Overview:**

* [`kagami`↴](#kagami)
* [`kagami wizard`↴](#kagami-wizard)
* [`kagami localnet`↴](#kagami-localnet)
* [`kagami localnet up`↴](#kagami-localnet-up)
* [`kagami localnet status`↴](#kagami-localnet-status)
* [`kagami localnet logs`↴](#kagami-localnet-logs)
* [`kagami localnet down`↴](#kagami-localnet-down)
* [`kagami localnet reset`↴](#kagami-localnet-reset)
* [`kagami localnet generate`↴](#kagami-localnet-generate)
* [`kagami node`↴](#kagami-node)
* [`kagami node init`↴](#kagami-node-init)
* [`kagami network`↴](#kagami-network)
* [`kagami network create`↴](#kagami-network-create)
* [`kagami dataspace`↴](#kagami-dataspace)
* [`kagami dataspace up`↴](#kagami-dataspace-up)
* [`kagami dataspace register-amx`↴](#kagami-dataspace-register-amx)
* [`kagami dataspace status`↴](#kagami-dataspace-status)
* [`kagami dataspace networks`↴](#kagami-dataspace-networks)
* [`kagami context`↴](#kagami-context)
* [`kagami context list`↴](#kagami-context-list)
* [`kagami context show`↴](#kagami-context-show)
* [`kagami context use`↴](#kagami-context-use)
* [`kagami contract`↴](#kagami-contract)
* [`kagami contract deploy`↴](#kagami-contract-deploy)
* [`kagami contract view`↴](#kagami-contract-view)
* [`kagami contract call`↴](#kagami-contract-call)
* [`kagami contract saved`↴](#kagami-contract-saved)
* [`kagami package`↴](#kagami-package)
* [`kagami package publish`↴](#kagami-package-publish)
* [`kagami docker`↴](#kagami-docker)
* [`kagami sora-network`↴](#kagami-sora-network)
* [`kagami sora-network generate`↴](#kagami-sora-network-generate)
* [`kagami sora-network validate-beacon-launch`↴](#kagami-sora-network-validate-beacon-launch)
* [`kagami keys`↴](#kagami-keys)
* [`kagami genesis`↴](#kagami-genesis)
* [`kagami genesis sign`↴](#kagami-genesis-sign)
* [`kagami genesis generate`↴](#kagami-genesis-generate)
* [`kagami genesis generate default`↴](#kagami-genesis-generate-default)
* [`kagami genesis generate synthetic`↴](#kagami-genesis-generate-synthetic)
* [`kagami genesis materialize`↴](#kagami-genesis-materialize)
* [`kagami genesis validate`↴](#kagami-genesis-validate)
* [`kagami genesis validate-prepared`↴](#kagami-genesis-validate-prepared)
* [`kagami genesis embed-pop`↴](#kagami-genesis-embed-pop)
* [`kagami genesis normalize`↴](#kagami-genesis-normalize)
* [`kagami privacy-bootstrap`↴](#kagami-privacy-bootstrap)
* [`kagami privacy-bootstrap catalog`↴](#kagami-privacy-bootstrap-catalog)
* [`kagami privacy-bootstrap validate-taira-nevo-review-v1`↴](#kagami-privacy-bootstrap-validate-taira-nevo-review-v1)
* [`kagami privacy-bootstrap render-taira-release-v1`↴](#kagami-privacy-bootstrap-render-taira-release-v1)
* [`kagami verify`↴](#kagami-verify)
* [`kagami advanced`↴](#kagami-advanced)
* [`kagami advanced client-configs`↴](#kagami-advanced-client-configs)
* [`kagami advanced codec`↴](#kagami-advanced-codec)
* [`kagami advanced codec list-types`↴](#kagami-advanced-codec-list-types)
* [`kagami advanced codec norito-to-rust`↴](#kagami-advanced-codec-norito-to-rust)
* [`kagami advanced codec norito-to-json`↴](#kagami-advanced-codec-norito-to-json)
* [`kagami advanced codec json-to-norito`↴](#kagami-advanced-codec-json-to-norito)
* [`kagami advanced kura`↴](#kagami-advanced-kura)
* [`kagami advanced kura checkpoint`↴](#kagami-advanced-kura-checkpoint)
* [`kagami advanced kura beacon-history`↴](#kagami-advanced-kura-beacon-history)
* [`kagami advanced kura print`↴](#kagami-advanced-kura-print)
* [`kagami advanced kura finality`↴](#kagami-advanced-kura-finality)
* [`kagami advanced kura pack-native-contexts`↴](#kagami-advanced-kura-pack-native-contexts)
* [`kagami advanced kura sidecar`↴](#kagami-advanced-kura-sidecar)
* [`kagami advanced markdown-help`↴](#kagami-advanced-markdown-help)
* [`kagami advanced schema`↴](#kagami-advanced-schema)

## `kagami`

Start local networks, attach private dataspaces, and deploy Iroha contracts.

**Usage:** `kagami [OPTIONS] <COMMAND>`

Common tasks:
  kagami localnet up
  kagami dataspace up acme --network taira
  kagami contract deploy hello.ko
  kagami package publish .
  kagami context list
  kagami wizard
  kagami localnet generate --out-dir ./localnet
  kagami sora-network generate --profile nexus --out-dir ./nexus
  kagami node init --dir ./node --public-address 203.0.113.7:1337
  kagami network create --validator PUBLIC_KEY@HOST:PORT=POP_HEX ... --out-dir ./network
  kagami docker --peers 4 --config-dir ./localnet --image hyperledger/iroha:dev --out-file docker-compose.yml
  kagami keys --out-dir ./key-custody
  kagami keys --algorithm bls_normal --pop --out-dir ./validator-custody
  kagami advanced markdown-help


###### **Subcommands:**

* `wizard` — Guided onboarding flow for staging a Sora Nexus observer configuration
* `localnet` — Start and manage a persistent localnet without supplying configuration
* `node` — Prepare one node directory (keys and starter config) for an existing or new network
* `network` — Sign genesis for validators that hold their own keys and write the files nodes share
* `dataspace` — Run an owner-private local dataspace attached to an installed remote network
* `context` — Select and inspect managed developer environments
* `contract` — Build and deploy native IVM contracts in one invocation
* `package` — Publish native Musubi packages through an exact generated local environment
* `docker` — Generate validator-only Docker Compose from a prepared bundle or explicit dev seed
* `sora-network` — Generate Sora network bundles: Nexus, the public Taira chain and private dataspace presets
* `keys` — Generate cryptographic key pairs and optional validator Proofs-of-Possession
* `genesis` — Commands related to genesis
* `privacy-bootstrap` — Inspect native privacy profiles and prepare reviewed Taira release inputs
* `verify` — Verify a genesis manifest against a preset profile
* `advanced` — Advanced low-level helpers for codec conversion, schema generation, block inspection, and docs

###### **Options:**

* `--ui-mode <MODE>` — Control how Kagami formats status messages (auto detects TTY by default)

  Default value: `auto`

  Possible values: `auto`, `plain`, `rich`




## `kagami wizard`

Guided onboarding flow for staging a Sora Nexus observer configuration

**Usage:** `kagami wizard [OPTIONS]`

###### **Options:**

* `--output-dir <PATH>` — Directory where generated config/genesis files will be written

  Default value: `wizard-output`
* `--non-interactive` — Run non-interactively, accepting defaults for prompts that are not supplied via flags
* `--p2p-host <HOST>` — Override the public P2P host/IP advertised for this generated observer
* `--p2p-port <PORT>` — Override the public P2P port for this peer
* `--torii-port <PORT>` — Override the local Torii listener port for this peer
* `--relay-mode <RELAY_MODE>` — Override the relay mode instead of prompting interactively

  Possible values: `disabled`, `hub`, `spoke`, `assist`

* `--relay-hub-address <HOST:PORT>` — Relay hub addresses (`host:port`), repeat once per hub when relay mode uses them
* `--trusted-peers <PEERS>` — Trusted roster (`pubkey` or `pubkey@host:port`); include a reachable address without a relay
* `--trusted-peers-pop <POPS>` — Comma-separated PoP entries for trusted peers (`pubkey=pop_hex`)



## `kagami localnet`

Start and manage a persistent localnet without supplying configuration

**Usage:** `kagami localnet <COMMAND>`

###### **Subcommands:**

* `up` — Generate, start, verify, and select a localnet without supplying configuration
* `status` — Observe the live supervisor and its retained environment
* `logs` — Read a bounded retained supervisor or validator log tail
* `down` — Stop the owned validators, preserving their identities and ledger
* `reset` — Explicitly retire one stopped generation so the next up creates a fresh ledger
* `generate` — Generate a developer network bundle without starting validators



## `kagami localnet up`

Generate, start, verify, and select a localnet without supplying configuration

**Usage:** `kagami localnet up [OPTIONS] [NAME]`

###### **Arguments:**

* `<NAME>` — Managed environment name

  Default value: `local`

###### **Options:**

* `--state <STATE>` — Private runtime store. By default each workspace has its own OS application-state directory
* `--workspace <WORKSPACE>` — Workspace whose managed context is selected (defaults to the enclosing git repository or Musubi workspace, otherwise the current directory)
* `--json` — Emit one public JSON result; progress remains on stderr
* `--with-storage` — Provision local storage and package-registry services when creating this network
* `--timeout <TIMEOUT>` — Complete generation and readiness budget in seconds.

   A ready localnet returns as soon as all four validators are verified; the budget only bounds slow starts. Defaults to 120 seconds, or 600 for a storage network.



## `kagami localnet status`

Observe the live supervisor and its retained environment

**Usage:** `kagami localnet status [OPTIONS] [NAME]`

###### **Arguments:**

* `<NAME>` — Managed environment name

  Default value: `local`

###### **Options:**

* `--state <STATE>` — Private runtime store. By default each workspace has its own OS application-state directory
* `--workspace <WORKSPACE>` — Workspace whose managed context is selected (defaults to the enclosing git repository or Musubi workspace, otherwise the current directory)
* `--json` — Emit one public JSON result; progress remains on stderr



## `kagami localnet logs`

Read a bounded retained supervisor or validator log tail

**Usage:** `kagami localnet logs [OPTIONS] [NAME]`

###### **Arguments:**

* `<NAME>` — Managed environment name

  Default value: `local`

###### **Options:**

* `--state <STATE>` — Private runtime store. By default each workspace has its own OS application-state directory
* `--workspace <WORKSPACE>` — Workspace whose managed context is selected (defaults to the enclosing git repository or Musubi workspace, otherwise the current directory)
* `--json` — Emit one public JSON result; progress remains on stderr
* `--peer <PEER>` — Validator index (0..3). Omit to read the supervisor log, which is usually short; validator output is here
* `--bytes <BYTES>` — Maximum bytes returned from the end of the log

  Default value: `16384`
* `-f`, `--follow` — Keep printing new log output until interrupted



## `kagami localnet down`

Stop the owned validators, preserving their identities and ledger

**Usage:** `kagami localnet down [OPTIONS] [NAME]`

###### **Arguments:**

* `<NAME>` — Managed environment name

  Default value: `local`

###### **Options:**

* `--state <STATE>` — Private runtime store. By default each workspace has its own OS application-state directory
* `--workspace <WORKSPACE>` — Workspace whose managed context is selected (defaults to the enclosing git repository or Musubi workspace, otherwise the current directory)
* `--json` — Emit one public JSON result; progress remains on stderr



## `kagami localnet reset`

Explicitly retire one stopped generation so the next up creates a fresh ledger

**Usage:** `kagami localnet reset [OPTIONS] <NAME>`

###### **Arguments:**

* `<NAME>` — Exact environment to retire; required to make reset deliberate

###### **Options:**

* `--state <STATE>` — Private runtime store. By default each workspace has its own OS application-state directory
* `--workspace <WORKSPACE>` — Workspace whose managed context is selected (defaults to the enclosing git repository or Musubi workspace, otherwise the current directory)
* `--json` — Emit one public JSON result; progress remains on stderr



## `kagami localnet generate`

Generate a developer network bundle without starting validators

**Usage:** `kagami localnet generate [OPTIONS] --out-dir <DIR>`

###### **Options:**

* `-p`, `--peers <COUNT>` — Number of peers to generate (minimum four)

  Default value: `4`
* `--validator-algorithm <VALIDATOR_ALGORITHM>` — Native Sumeragi suite. ML-DSA-65 also selects separate ML-DSA genesis and client keys. NPoS still requires a threshold BLS beacon for epoch selection

  Default value: `bls_normal`

  Possible values:
  - `bls_normal`:
    BLS-normal with aggregate signatures
  - `ml-dsa`:
    ML-DSA-65 with individually verified signatures

* `-s`, `--seed <SEED>` — Optional UTF-8 seed for deterministic development keys.

   Keys derived from a seed are deterministic and for local development only: anyone who knows the seed can derive them. Omit this option to generate independent keys from operating-system entropy.
* `--chain-id <CHAIN_ID>` — Canonical developer chain identifier written into genesis, peer configs, and the client config. Public chain identities are rejected

  Default value: `00000000-0000-0000-0000-000000000000`
* `--chain-discriminant <PREFIX>` — Account-address chain prefix written into genesis and client/peer configs
* `--perf-profile <PROFILE>` — Sign the selected throughput profile into the generated developer genesis

  Possible values: `10k-permissioned`, `10k-npos`, `20k-transfers`, `20k-transfers-1s`

* `--bind-host <HOST>` — Host to bind P2P and Torii listeners to (host/IP only, no port)

  Default value: `0.0.0.0`
* `--public-host <HOST>` — Host to advertise to peers and use for client Torii URL (host/IP only, no port)

  Default value: `127.0.0.1`
* `--base-api-port <BASE_API_PORT>` — Base Torii API port (per-peer increments by 1)

  Default value: `8080`
* `--base-p2p-port <BASE_P2P_PORT>` — Base P2P port (per-peer increments by 1)

  Default value: `1337`
* `-o`, `--out-dir <DIR>` — Output directory for configs/genesis/scripts
* `--extra-accounts <EXTRA_ACCOUNTS>` — Extra accounts to pre-register (in wonderland)

  Default value: `0`
* `--sample-asset` — Register the optional sample asset and mint to the default account. The built-in localnet asset is always emitted

  Default value: `false`
* `--asset-definition-id <ASSET_DEFINITION_ID>` — Register additional asset definition IDs owned by the generated client signer. Repeat the flag to register more than one asset definition. A localnet reserve is minted to the generated client signer for each requested asset definition
* `--block-cadence-ms <MILLISECONDS>` — Override the immutable signed block cadence in milliseconds. Defaults to 1,000 ms for 20k-transfers-1s or no profile, and 100 ms for other profiles
* `--npos-epoch-blocks <BLOCKS>` — Signed NPoS epoch length in blocks. NPoS requires at least three blocks per epoch
* `--consensus-mode <MODE>` — Consensus mode to emit in genesis/configs. Defaults to `permissioned`; perf profiles select their own mode

  Possible values: `permissioned`, `npos`




## `kagami node`

Prepare one node directory (keys and starter config) for an existing or new network

**Usage:** `kagami node <COMMAND>`

###### **Subcommands:**

* `init` — Create a node's validator, SoraNet transport and streaming keys plus a starter config



## `kagami node init`

Create a node's validator, SoraNet transport and streaming keys plus a starter config

**Usage:** `kagami node init [OPTIONS] --dir <DIR>`

###### **Options:**

* `--dir <DIR>` — Node directory: keys go to `<DIR>/secrets/`, state to `<DIR>/state/`.

   It is created owner-only when missing; an existing `secrets/` or `config.toml` is never replaced.
* `--validator-algorithm <VALIDATOR_ALGORITHM>` — Native Sumeragi suite, identical across all validators in this network

  Default value: `bls_normal`

  Possible values:
  - `bls_normal`:
    BLS-normal with aggregate signatures
  - `ml-dsa`:
    ML-DSA-65 with individually verified signatures

* `--public-address <HOST:PORT>` — P2P address other peers dial (`host:port`); the node binds the same port on all interfaces in the address's IP family (IPv4 for a DNS name)

  Default value: `127.0.0.1:1337`
* `--api-address <HOST:PORT>` — Torii API listener (`host:port`)

  Default value: `127.0.0.1:8080`



## `kagami network`

Sign genesis for validators that hold their own keys and write the files nodes share

**Usage:** `kagami network <COMMAND>`

###### **Subcommands:**

* `create` — Sign genesis for `kagami node init` validators and write the files every node shares



## `kagami network create`

Sign genesis for `kagami node init` validators and write the files every node shares

**Usage:** `kagami network create [OPTIONS] --validator <PUBLIC_KEY@HOST:PORT=POP_HEX> --out-dir <DIR>`

###### **Options:**

* `--validator <PUBLIC_KEY@HOST:PORT=POP_HEX>` — One genesis validator, exactly as `kagami node init` prints it on the validator's host.

   Repeat once per validator. The roster must be an exact Sumeragi `3f + 1` committee (4, 7, 10, ...) of distinct keys, all bls_normal or all ml-dsa. Each must have a valid proof of possession and a distinct `HOST:PORT` that other validators dial. NPoS uses threshold BLS randomness with either validator signature suite.
* `--out-dir <DIR>` — Output directory, created owner-only; an existing directory must be empty
* `--chain-id <CHAIN_ID>` — Canonical chain identifier; a fresh random UUID when omitted
* `--chain-discriminant <PREFIX>` — Account-address chain prefix written into genesis and the shared configuration.

   Omit it to use the node default.
* `--consensus-mode <MODE>` — Consensus mode committed in genesis

  Default value: `permissioned`

  Possible values: `permissioned`, `npos`

* `--torii-url <URL>` — Torii API that the operator's `client.toml` dials; any validator's Torii works

  Default value: `http://127.0.0.1:8080/`



## `kagami dataspace`

Run an owner-private local dataspace attached to an installed remote network

**Usage:** `kagami dataspace <COMMAND>`

###### **Subcommands:**

* `up` — Create, fund, register, and select four private validators without supplying configuration
* `register-amx` — Register a retained inactive AMX instance; explicitly run localnet down first
* `status` — Observe local validators and independently verified parent attachment separately
* `networks` — List the independently pinned network profiles supplied by this installation



## `kagami dataspace up`

Create, fund, register, and select four private validators without supplying configuration

**Usage:** `kagami dataspace up [OPTIONS] --network <NETWORK> <ALIAS>`

###### **Arguments:**

* `<ALIAS>` — Canonical private dataspace alias to lease on the parent

###### **Options:**

* `--network <NETWORK>` — Exact independently installed parent profile, such as taira
* `--account-alias <ACCOUNT_ALIAS>` — Canonical owner label leased on the parent as LABEL@ALIAS; retained across retries

  Default value: `admin`
* `--child-admin-policy <FILE>` — Sign an explicit revision-1 ChildRuntimeAdminPolicyV1 JSON file into a new data space and register separate sponsor custody. Administrators must still activate sponsorship. Omit on restart or supply the same original policy
* `--name <NAME>` — Store-local context name (defaults to the dataspace alias)
* `--timeout <TIMEOUT>` — Complete parent authentication, local startup, and attachment budget in seconds

  Default value: `60`
* `--state <STATE>` — Private runtime store. By default each workspace has its own OS application-state directory
* `--workspace <WORKSPACE>` — Workspace whose managed context is selected (defaults to the enclosing git repository or Musubi workspace, otherwise the current directory)
* `--json` — Emit one public JSON result; progress remains on stderr



## `kagami dataspace register-amx`

Explicit administrative parent AMX registration of one retained private generation. Requires exclusive inactive custody: use `kagami localnet down NAME` before this action, then `kagami localnet up NAME` to restart that same generation. Signing material is selected only by --admin-config; recovery never renews the original fees or UTC deadline.

**Usage:** `kagami dataspace register-amx [OPTIONS] --admin-config <ADMIN_CONFIG> --fee-asset <FEE_ASSET> --max-fee <MAX_FEE> --deadline-unix-ms <DEADLINE_UNIX_MS> <NAME>`

###### **Arguments:**

* `<NAME>` — Exact retained private managed context; no new child is prepared

###### **Options:**

* `--admin-config <ADMIN_CONFIG>` — Explicit parent administrative client configuration, with runtime-only signing custody
* `--fee-asset <FEE_ASSET>` — Exact parent fee asset; no asset is inferred from the child or SNS owner
* `--max-fee <MAX_FEE>` — Positive aggregate fee ceiling for the original transaction
* `--deadline-unix-ms <DEADLINE_UNIX_MS>` — Original exclusive Unix millisecond signing authorization; repeat unchanged on recovery
* `--timeout <TIMEOUT>` — Fresh I/O budget only, bounded by the original authorization and release

  Default value: `60`
* `--state <STATE>` — Private runtime store. By default each workspace has its own OS application-state directory
* `--workspace <WORKSPACE>` — Workspace whose managed context is selected (defaults to the enclosing git repository or Musubi workspace, otherwise the current directory)
* `--json` — Emit one public JSON result; progress remains on stderr



## `kagami dataspace status`

Observe local validators and independently verified parent attachment separately

**Usage:** `kagami dataspace status [OPTIONS] [NAME]`

###### **Arguments:**

* `<NAME>`

###### **Options:**

* `--state <STATE>` — Private runtime store. By default each workspace has its own OS application-state directory
* `--workspace <WORKSPACE>` — Workspace whose managed context is selected (defaults to the enclosing git repository or Musubi workspace, otherwise the current directory)
* `--json` — Emit one public JSON result; progress remains on stderr



## `kagami dataspace networks`

List the independently pinned network profiles supplied by this installation

**Usage:** `kagami dataspace networks [OPTIONS]`

###### **Options:**

* `--json` — Emit the installed profile names as one JSON array



## `kagami context`

Select and inspect managed developer environments

**Usage:** `kagami context <COMMAND>`

###### **Subcommands:**

* `list` — List retained contexts in this workspace
* `show` — Show the selected context, or one exact named context
* `use` — Select an existing context for subsequent developer commands



## `kagami context list`

List retained contexts in this workspace

**Usage:** `kagami context list [OPTIONS]`

###### **Options:**

* `--state <STATE>` — Private runtime store. By default each workspace has its own OS application-state directory
* `--workspace <WORKSPACE>` — Workspace whose managed context is selected (defaults to the enclosing git repository or Musubi workspace, otherwise the current directory)
* `--json` — Emit one public JSON result; progress remains on stderr



## `kagami context show`

Show the selected context, or one exact named context

**Usage:** `kagami context show [OPTIONS] [NAME]`

###### **Arguments:**

* `<NAME>`

###### **Options:**

* `--state <STATE>` — Private runtime store. By default each workspace has its own OS application-state directory
* `--workspace <WORKSPACE>` — Workspace whose managed context is selected (defaults to the enclosing git repository or Musubi workspace, otherwise the current directory)
* `--json` — Emit one public JSON result; progress remains on stderr



## `kagami context use`

Select an existing context for subsequent developer commands

**Usage:** `kagami context use [OPTIONS] <NAME>`

###### **Arguments:**

* `<NAME>`

###### **Options:**

* `--state <STATE>` — Private runtime store. By default each workspace has its own OS application-state directory
* `--workspace <WORKSPACE>` — Workspace whose managed context is selected (defaults to the enclosing git repository or Musubi workspace, otherwise the current directory)
* `--json` — Emit one public JSON result; progress remains on stderr



## `kagami contract`

Build and deploy native IVM contracts in one invocation

**Usage:** `kagami contract <COMMAND>`

###### **Subcommands:**

* `deploy` — Deploy source, bytecode, or a Musubi package; automatically start a default localnet if needed
* `view` — Read a verified deployed view in the selected managed environment
* `call` — Prepare, execute or resume a finite durable mutable call
* `saved` — List the saved deployment journals that deploy --resume accepts, by contract alias



## `kagami contract deploy`

Deploy source, bytecode, or a Musubi package; automatically start a default localnet if needed

**Usage:** `kagami contract deploy [OPTIONS] [INPUT]`

###### **Arguments:**

* `<INPUT>` — .ko source, .to artifact, Musubi.toml, or package directory (defaults to the current directory)

###### **Options:**

* `--state <STATE>` — Private runtime store. By default each workspace has its own OS application-state directory
* `--workspace <WORKSPACE>` — Workspace whose managed context is selected (defaults to the enclosing git repository or Musubi workspace, otherwise the current directory)
* `--json` — Emit one public JSON result; progress remains on stderr
* `--context <CONTEXT>` — Use an existing managed context without changing the workspace selection
* `--alias <ALIAS>` — Exact authorized contract alias; otherwise derive the name in the context's dataspace
* `--package <PACKAGE>` — Exact Musubi package when the input selects a workspace
* `--contract <CONTRACT>` — Exact target when a package has more than one contract
* `--locked` — Require an unchanged Musubi dependency lock
* `--resume <RESUME>` — Recover this exact retained deployment without rebuilding or signing another plan
* `--max-fee <MAX_FEE>` — Bound the aggregate quoted fees in their single fee asset before dispatch
* `--timeout <TIMEOUT>` — Startup budget in seconds when the deployment has to start its localnet first

  Default value: `120`



## `kagami contract view`

Read a verified deployed view in the selected managed environment

**Usage:** `kagami contract view [OPTIONS] --entrypoint <ENTRYPOINT> <ALIAS>`

###### **Arguments:**

* `<ALIAS>` — Exact deployed contract alias

###### **Options:**

* `--state <STATE>` — Private runtime store. By default each workspace has its own OS application-state directory
* `--workspace <WORKSPACE>` — Workspace whose managed context is selected (defaults to the enclosing git repository or Musubi workspace, otherwise the current directory)
* `--json` — Emit one public JSON result; progress remains on stderr
* `--context <CONTEXT>` — Existing managed environment; otherwise use the workspace selection
* `--entrypoint <ENTRYPOINT>` — Read-only public entrypoint
* `--args <ARGS>` — Named arguments validated against the retained deployed interface

  Default value: `{}`
* `--gas-limit <GAS_LIMIT>` — Positive view execution budget

  Default value: `1500000`



## `kagami contract call`

Prepare, execute or resume a finite durable mutable call

**Usage:** `kagami contract call [OPTIONS] [ALIAS]`

###### **Arguments:**

* `<ALIAS>` — Exact deployed alias for a fresh operation

###### **Options:**

* `--state <STATE>` — Private runtime store. By default each workspace has its own OS application-state directory
* `--workspace <WORKSPACE>` — Workspace whose managed context is selected (defaults to the enclosing git repository or Musubi workspace, otherwise the current directory)
* `--json` — Emit one public JSON result; progress remains on stderr
* `--context <CONTEXT>` — Existing managed environment; otherwise use the workspace selection
* `--entrypoint <ENTRYPOINT>` — Mutable public selector, including an explicitly requested lifecycle hook
* `--args <ARGS>` — Named arguments validated and encoded natively from the retained deployed interface

  Default value: `{}`
* `--max-fee <MAX_FEE>` — Positive aggregate cap across any exact self-grant and the call in the generated fee asset [default: 1000]
* `--gas-limit <GAS_LIMIT>` — Signature-bound mutable execution budget

  Default value: `1500000`
* `--timeout <TIMEOUT>` — Original signing interval, retained unchanged when the operation is resumed

  Default value: `60`
* `--prepare` — Persist the exact original authorization without submitting either stage
* `--resume <RESUME>` — Recover this exact managed call without a new authorization or replacement transaction
* `--readback <READBACK>` — Explicit view to read after Applied; its availability is reported separately
* `--readback-args <READBACK_ARGS>` — Named arguments for the explicitly selected readback view

  Default value: `{}`
* `--readback-gas-limit <READBACK_GAS_LIMIT>` — Independent positive gas budget for the readback view

  Default value: `1500000`



## `kagami contract saved`

List the saved deployment journals that deploy --resume accepts, by contract alias

**Usage:** `kagami contract saved [OPTIONS]`

###### **Options:**

* `--state <STATE>` — Private runtime store. By default each workspace has its own OS application-state directory
* `--workspace <WORKSPACE>` — Workspace whose managed context is selected (defaults to the enclosing git repository or Musubi workspace, otherwise the current directory)
* `--json` — Emit one public JSON result; progress remains on stderr
* `--context <CONTEXT>` — Existing managed environment; otherwise use the workspace selection



## `kagami package`

Publish native Musubi packages through an exact generated local environment

**Usage:** `kagami package <COMMAND>`

###### **Subcommands:**

* `publish` — Publish with original generated client/namespace intent and the canonical durable engine



## `kagami package publish`

Publish with original generated client/namespace intent and the canonical durable engine

**Usage:** `kagami package publish [OPTIONS] [MANIFEST]`

###### **Arguments:**

* `<MANIFEST>` — Package/workspace manifest or directory (defaults to the selected workspace)

###### **Options:**

* `--state <STATE>` — Private runtime store. By default each workspace has its own OS application-state directory
* `--workspace <WORKSPACE>` — Workspace whose managed context is selected (defaults to the enclosing git repository or Musubi workspace, otherwise the current directory)
* `--json` — Emit one public JSON result; progress remains on stderr
* `--context <CONTEXT>` — Use this exact retained environment without changing workspace selection
* `--package <PACKAGE>` — Exact package when the workspace contains more than one selected member
* `--detach` — Return at the canonical durable seed-ingress boundary
* `--resume <RESUME>` — Continue one original publication operation; requires an existing selected context
* `--recover <RECOVER>` — Recover pristine package sidecars for one original operation; never creates a new context



## `kagami docker`

Generate validator-only Docker Compose from a prepared bundle or explicit dev seed

**Usage:** `kagami docker [OPTIONS] --peers <COUNT> --config-dir <DIR> --image <NAME> --out-file <FILE>`

###### **Options:**

* `-p`, `--peers <COUNT>` — Number of peer services in the configuration.

   Must be an exact Sumeragi `3f + 1` committee in the range 4..=31.
* `-s`, `--seed <SEED>` — Enable deterministic development mode with this UTF-8 validator seed.

   When omitted, `--config-dir` must be an authoritative prepared bundle containing `peerN.toml`, signed genesis, verifier-key, and exact-hash files. Production workflows should omit this option so Compose cannot generate identities that diverge from genesis. Keys derived from a seed are deterministic and for local development only: anyone who knows the seed can derive them.
* `-H`, `--healthcheck` — Includes a healthcheck for every service in the configuration.

   Healthchecks use predefined settings.

   For more details on healthcheck configuration in Docker Compose files, see: <https://docs.docker.com/compose/compose-file/compose-file-v3/#healthcheck>
* `-c`, `--config-dir <DIR>` — Authoritative prepared validator/genesis bundle, or development manifest directory.

   Normal mode requires `genesis.json`, `peer0.toml` through `peerN.toml`, `genesis.signed.nrt`, `genesis.public_key`, and `genesis.expected_hash`. Kagami validates their canonical wire, signer, semantic manifest binding, exact hash, validator roster, and PoPs together. A peer config that sets `data_dir` (as `kagami localnet generate` writes) is rendered for its container: the node data directory is mounted at `/var/lib/iroha`, its keys stay the owner-only files of `secrets/` and its state stays in `state/`. With `--seed`, only `genesis.json` is read and runtime artifact paths are supplied explicitly through the generated manifest's `IROHA_GENESIS_*_FILE` variables. Development mode additionally requires per-node `IROHA_PEER<N>_CONFIG_FILE` mount sources at Compose startup. These existing owner-0600 TOML files contain ordinary validator configuration; private inputs must be readable as their owner by the image daemon UID.
* `--peer-config <FILE>` — Optional TOML file describing peer names and port mappings. Only available with deterministic development `--seed` mode.

   The file must contain an array named `peers`, for example:

   ```toml [[peers]] name = "alpha" p2p_port = 2000 api_port = 9000 [[peers]] name = "beta" p2p_port = 2001 api_port = 9001 ```
* `-i`, `--image <NAME>` — Docker image used by the peer services.

   By default, the image is pulled from Docker Hub if not cached. Pass the `--build` option to build the image from a Dockerfile instead.

   The image must be built from the same Git revision as Kagami.
* `-b`, `--build <DIR>` — Build the image from the Dockerfile in the specified directory. Do not rebuild if the image has been cached.

   The provided path is resolved relative to the current working directory.
* `--no-cache` — Always pull or rebuild the image even if it is cached locally
* `-o`, `--out-file <FILE>` — Path to the target Compose configuration file.

   The file must be outside `--config-dir` and is published atomically.

   If the file exists, the app will prompt its overwriting. If the TTY is not interactive, the app will stop execution with a non-zero exit code. To overwrite the file anyway, pass the `--force` flag.
* `-P`, `--print` — Print the generated configuration to stdout instead of writing it to the target file.

   Note that the target path still needs to be provided, as it is used to resolve paths.
* `-F`, `--force` — Overwrite the target file if it already exists
* `--no-banner` — Do not include the banner with the generation notice in the file



## `kagami sora-network`

Generate Sora network bundles: Nexus, the public Taira chain and private dataspace presets

**Usage:** `kagami sora-network <COMMAND>`

###### **Subcommands:**

* `generate` — Generate a Sora network bundle without starting validators
* `validate-beacon-launch` — Validate an isolated native beacon configuration and opaque descriptor handoff



## `kagami sora-network generate`

Generate a Sora network bundle without starting validators

**Usage:** `kagami sora-network generate [OPTIONS] --profile <PROFILE> --out-dir <DIR>`

###### **Options:**

* `--profile <PROFILE>` — Sora network profile; `nexus` enforces public dataspace rules

  Possible values:
  - `dataspace`:
    Dataspace-oriented defaults; `--private-dataspace` selects a restricted preset
  - `nexus`:
    Public dataspace rules (Nexus); the public Taira chain uses this profile

* `--private-dataspace <DATASPACE>` — Select an exact restricted dataspace preset for the `dataspace` profile

  Possible values:
  - `sbp`:
    State Bank of Pakistan dataspace (id 10, lane 3)
  - `cbuae`:
    Central Bank of the UAE dataspace (id 12, lane 4)

* `--ed25519-faucet` — Use Ed25519 for the shared ledger client and faucet signer on a disposable Nexus network
* `-p`, `--peers <COUNT>` — Number of validators to generate (an exact `3f + 1` committee, minimum four)

  Default value: `4`
* `--taira-max-validators <COUNT>` — Sign a future global election ceiling for fresh Taira genesis (4, 7, …, 31). Taira still starts with four validators. Defaults to four
* `--mldsa-validators` — Prepare Taira for ML-DSA-65 consensus and a separate SCCP signing roster
* `--seed-file <PATH>` — Absolute path of an owner-only file holding the UTF-8 seed for deterministic keys.

   The file holds one line of text and only its owner may access it (mode 0600 or 0400). The seed is never accepted as an argument value. Omit this option to generate independent keys from operating-system entropy.
* `--chain-id <CHAIN_ID>` — Canonical chain identifier written into genesis, peer configs, and the client config

  Default value: `00000000-0000-0000-0000-000000000000`
* `--chain-discriminant <PREFIX>` — Account-address chain prefix written into genesis and client/peer configs. Public chain identities retain their fixed prefix
* `--bind-host <HOST>` — Host to bind P2P and Torii listeners to (host/IP only, no port)

  Default value: `0.0.0.0`
* `--public-host <HOST>` — Host to advertise to peers and use for client Torii URL (host/IP only, no port)

  Default value: `127.0.0.1`
* `--base-api-port <BASE_API_PORT>` — Base Torii API port (per-peer increments by 1)

  Default value: `8080`
* `--base-p2p-port <BASE_P2P_PORT>` — Base P2P port (per-peer increments by 1)

  Default value: `1337`
* `-o`, `--out-dir <DIR>` — Output directory for configs/genesis/scripts
* `--block-cadence-ms <MILLISECONDS>` — Override the immutable signed block cadence in milliseconds. Leave unset to use the one-second default cadence
* `--runtime-foundation <FOUNDATION>` — Select a compiled runtime foundation for a custom network. Taira selects its public foundation automatically. Inrou guests run on the plain baseline

  Possible values:
  - `private-swap`:
    The baseline and the isolated private swap module
  - `sorafs-reliability`:
    The baseline and the complete SoraFS reliability rules
  - `citizen-referenda`:
    The baseline and public referenda that citizens create
  - `local-time-ironwood`:
    Four disposable Nexus validators on 127.0.0.1 with an Ed25519 faucet




## `kagami sora-network validate-beacon-launch`

Validate an isolated native beacon configuration and opaque descriptor handoff

**Usage:** `kagami sora-network validate-beacon-launch --network-dir <NETWORK_DIR> --peer-index <PEER_INDEX> --beacon-config <BEACON_CONFIG> --beacon-credential <BEACON_CREDENTIAL>`

###### **Options:**

* `--network-dir <NETWORK_DIR>` — Absolute directory containing the unchanged generated peer0..3 configurations
* `--peer-index <PEER_INDEX>` — Zero-based generated peer index
* `--beacon-config <BEACON_CONFIG>` — Separate native configuration in the private run's beacon/seat-N directory
* `--beacon-credential <BEACON_CREDENTIAL>` — Owner-only native beacon credential beside the separate configuration



## `kagami keys`

Generate cryptographic key pairs and optional validator Proofs-of-Possession

**Usage:** `kagami keys [OPTIONS] --out-dir <DIR>`

###### **Options:**

* `-a`, `--algorithm <ALGORITHM>` — An algorithm to use for the key-pair generation

  Default value: `ml-dsa`

  Possible values: `ed25519`, `secp256k1`, `ml-dsa`, `ml-dsa-87`, `aigis-sig2-sm3`, `gost3410-2012-256-paramset-a`, `gost3410-2012-256-paramset-b`, `gost3410-2012-256-paramset-c`, `gost3410-2012-512-paramset-a`, `gost3410-2012-512-paramset-b`, `bls_normal`, `bls_small`

* `--seed-file <PATH>` — Owner-only file holding the 32-byte secret key-generation seed as 64 hexadecimal characters on one line.

   This is for reproducible fixtures. Omit it for OS-random production keys. The path must be absolute and only the owner may access the file (mode 0600 or 0400); a seed is never accepted as an argument value.
* `--out-dir <DIR>` — Write the key pair into a new owner-only custody directory.

   The directory must be fresh. The complete key pair publishes atomically. Files are written as `public.key` and `private.key`; `--pop` also writes `pop.hex`. The private key never passes through standard output.
* `--pop` — Write a native Sumeragi proof of possession for bls_normal or ml-dsa to `pop.hex`



## `kagami genesis`

Commands related to genesis

**Usage:** `kagami genesis <COMMAND>`

###### **Subcommands:**

* `sign` — Sign the genesis block
* `generate` — Generate a genesis configuration and standard-output in JSON format
* `materialize` — Materialize an incomplete source template with its explicit NPoS XOR selection
* `validate` — Validate a genesis JSON file and report invalid identifiers
* `validate-prepared` — Verify one exact bound-manifest/signed-genesis/signer/hash bundle
* `embed-pop` — Embed one or more PoPs into a genesis JSON manifest (inline `topology` entries carrying `pop_hex`)
* `normalize` — Expand a genesis manifest and show the final ordered transactions



## `kagami genesis sign`

Sign the genesis block

**Usage:** `kagami genesis sign [OPTIONS] --private-key-file <PATH> <GENESIS_FILE>`

###### **Arguments:**

* `<GENESIS_FILE>` — Path to genesis json file

###### **Options:**

* `-o`, `--out-file <PATH>` — Path to signed genesis output file in canonical Norito wire format (stdout by default)
* `--bound-manifest-out <PATH>` — Persist the exact config-bound genesis manifest used to build the signed block. May point to `GENESIS_FILE` to replace the input only after binding succeeds
* `--expected-hash-out <PATH>` — Write the canonical checked NetworkId derived from the exact signed consensus-header hash as one line.

   Validators and clients must select this same file through `genesis.expected_hash_file` and `network_id_file`, respectively.
* `--nexus-context-output <PATH>` — Publish the exact Nexus/AMX context preimage whose hash the signed genesis commits (`nexus-amx-context.v1.bin`). Validators and public reset inputs consume these bytes
* `--sccp-reset-history <PATH>` — Reserve the final SCCP network identity in the same history used during genesis generation. Rejects an unreserved nonce or any previously signed reset identity
* `--fresh-sccp-reset-nonce` — Reserve a fresh SCCP reset nonce before signing a revised genesis. Requires the durable history; use when reseating a previously signed network
* `--xmss-roster <JSON>` — Compact public JSON array of four {validator,xmss_key_hex} enrollment rows
* `--replace-expected-hash <NETWORK_ID>` — Replace the expected-hash file only if it still contains this exact prior NetworkId. Requires all four output paths. The identity is published last as the bundle's commit marker; interrupted publication must be retried with the same prior identity
* `-t`, `--topology <TOPOLOGY>` — Use this topology instead of specified in genesis.json. JSON-serialized vector of `PeerId`. For use in `iroha_swarm`.

   The final unique topology must be an exact Sumeragi `3f + 1` committee in the range 4..=31.
* `--peer-pop <PEER_POPS>` — Embed one or more PoPs into the same transaction as `--topology`. Repeatable flag: `--peer-pop <public_key=pop_hex>`
* `--private-key-file <PATH>` — Owner-held mode-0600 file containing one canonical private-key multihash
* `--expected-public-key <PUBLIC_KEY>` — Public key that the selected private key must derive.

   Use this when the verifier key is distributed separately from the owner-held signing key, such as through container secrets.
* `--creation-time-ms <MILLISECONDS>` — Deterministic genesis transaction creation-time base in Unix milliseconds.

   Omit this for a fresh wall-clock timestamp. Fixture generators should set it so repeated signing produces identical canonical wire bytes.
* `--amx-global-chain-id <CHAIN_ID>` — Full global chain label selected for the private root's native AMX participant
* `--amx-global-genesis <PATH>` — Complete original signed global genesis in canonical `SignedBlockWire` format
* `--amx-global-successor <PATH>` — Genuine global H2 whose exact quorum authenticates that original genesis result
* `--config <PATH>` — Optional peer config TOML used to derive the DA proof-policy bundle embedded into genesis



## `kagami genesis generate`

Generate a genesis configuration and standard-output in JSON format

**Usage:** `kagami genesis generate [OPTIONS] --ivm-dir <PATH> --genesis-public-key <MULTI_HASH> [COMMAND]`

###### **Subcommands:**

* `default` — Generate default genesis
* `synthetic` — Generate synthetic genesis with the specified number of domains, accounts and assets

###### **Options:**

* `--profile <PROFILE>` — Optional profile: picks Iroha3 chain, cadence, consensus, and VRF defaults for dev/taira/nexus
* `--chain-id <CHAIN_ID>` — Optional explicit chain id. With a profile, it must equal that profile's pinned chain id
* `--vrf-seed-hex <HEX>` — Optional VRF seed (hex, 32 bytes). Required for the public `iroha3-taira`/`iroha3-nexus` profiles
* `--xor-asset-definition-id <BASE58>` — Canonical public XOR asset definition id (Base58). Required for `iroha3-nexus` NPoS manifests; `iroha3-taira` defaults to its live XOR id
* `--sccp-reset-history <PATH>` — Install the SCCP genesis profile and reserve a fresh nonce in this persistent reset-history directory. Requires NPoS and a global root; retain the history across resets
* `--executor <PATH>` — Optional path (relative to output) to the executor bytecode file (.to). If omitted, no executor upgrade is included in genesis
* `--ivm-dir <PATH>` — Relative path from the directory of output file to the directory that contains IVM bytecode libraries
* `--genesis-public-key <MULTI_HASH>`
* `--ivm-gas-limit-per-block <U64>` — Optional: set the custom parameter `ivm_gas_limit_per_block` (u64) in genesis so all peers agree on the block gas budget. If omitted, a sensible default (1,680,000) is applied
* `--consensus-mode <MODE>` — Select the consensus mode snapshot to seed in the genesis parameters (default: permissioned; profiles that require NPoS select it themselves)

  Possible values: `permissioned`, `npos`

* `--lane-policy <PATH>` — Optional path to a JSON Sumeragi lane policy (fixed lanes, routes, autoscale) to set in genesis. If omitted, the chain has lane 0 only until governance sets a policy
* `--runtime-foundation <FOUNDATION>` — Found a new global network on one compiled runtime addition instead of the plain baseline. A running network adopts the same addition through a governed change set

  Possible values:
  - `private-swap`:
    The baseline and the isolated private swap module
  - `sorafs-reliability`:
    The baseline and the complete SoraFS reliability rules
  - `citizen-referenda`:
    The baseline and public referenda that citizens create

* `--allowed-signing <ALGO>` — Public Nexus and Taira select all signing algorithms. Other chains require an explicit list in ascending canonical tag order, one flag per member



## `kagami genesis generate default`

Generate default genesis

**Usage:** `kagami genesis generate default`



## `kagami genesis generate synthetic`

Generate synthetic genesis with the specified number of domains, accounts and assets.

Synthetic mode is useful when we need a semi-realistic genesis for stress-testing Iroha's startup times as well as being able to just start an Iroha network and have instructions that represent a typical blockchain after migration.

**Usage:** `kagami genesis generate synthetic [OPTIONS]`

###### **Options:**

* `--domains <DOMAINS>` — Number of domains in synthetic genesis

  Default value: `0`
* `--accounts-per-domain <ACCOUNTS_PER_DOMAIN>` — Number of accounts per domains in synthetic genesis. The total number of accounts would be `domains * accounts_per_domain`

  Default value: `0`
* `--asset-definitions-per-domain <ASSET_DEFINITIONS_PER_DOMAIN>` — Number of asset definitions per domain in synthetic genesis. The total number of asset definitions would be `domains * asset_definitions_per_domain`

  Default value: `0`



## `kagami genesis materialize`

Materialize an incomplete source template with its explicit NPoS XOR selection

**Usage:** `kagami genesis materialize [OPTIONS] <TEMPLATE_FILE>`

###### **Arguments:**

* `<TEMPLATE_FILE>` — Incomplete genesis source file; the name must end in `.template.json`

###### **Options:**

* `--xor-asset-definition-id <ASSET_DEFINITION_ID>` — Explicit canonical XOR definition committed by an NPoS source template



## `kagami genesis validate`

Validate a genesis JSON file and report invalid identifiers

**Usage:** `kagami genesis validate <GENESIS_FILE>`

###### **Arguments:**

* `<GENESIS_FILE>` — Path to genesis json file



## `kagami genesis validate-prepared`

Verify one exact bound-manifest/signed-genesis/signer/hash bundle

**Usage:** `kagami genesis validate-prepared [OPTIONS] --reviewed-manifest <PATH> --validator-roster <PATH> --bound-manifest <PATH> --pre-sign-manifest <PATH> --signed-genesis <PATH> --genesis-public-key <PUBLIC_KEY> --expected-hash <HASH>`

###### **Options:**

* `--reviewed-manifest <PATH>` — Exact reviewed NEVO genesis before validator rendering
* `--validator-roster <PATH>` — Exact public validator roster used by the renderer
* `--bound-manifest <PATH>` — Exact config-bound genesis manifest used by the external signer
* `--pre-sign-manifest <PATH>` — Exact renderer output accepted by the external signer before config binding
* `--signed-genesis <PATH>` — Exact signed genesis in canonical framed Norito form
* `--peer-config <PATH>` — Effective validator configs whose complete roster and policy must reproduce the signed context. Repeat exactly four times in `taira-validator-1` through `-4` order
* `--genesis-public-key <PUBLIC_KEY>` — Public key of the independently provisioned genesis signer
* `--expected-hash <HASH>` — Exact signed genesis block-header hash
* `--nexus-context-output <PATH>` — Publish the exact public Nexus AMX context preimage after all four configurations agree



## `kagami genesis embed-pop`

Embed one or more PoPs into a genesis JSON manifest (inline `topology` entries carrying `pop_hex`)

**Usage:** `kagami genesis embed-pop [OPTIONS] --manifest <MANIFEST> --out <OUT>`

###### **Options:**

* `--manifest <MANIFEST>` — Input genesis JSON file (RawGenesisTransaction)
* `--out <OUT>` — Output file path
* `--peer-pop <PEER_POPS>` — Peer PoP entries in the form `public_key=hex`



## `kagami genesis normalize`

Expand a genesis manifest and show the final ordered transactions

**Usage:** `kagami genesis normalize [OPTIONS] <GENESIS_FILE>`

###### **Arguments:**

* `<GENESIS_FILE>` — Path to genesis json file

###### **Options:**

* `--format <FORMAT>` — Output format (`json` for structured output, `text` for a compact summary)

  Default value: `json`

  Possible values: `json`, `text`




## `kagami privacy-bootstrap`

Inspect native privacy profiles and prepare reviewed Taira release inputs

**Usage:** `kagami privacy-bootstrap <COMMAND>`

###### **Subcommands:**

* `catalog` — Print the complete native catalog, including concrete unavailable implementations
* `validate-taira-nevo-review-v1` — Validate a reviewed Taira NEVO genesis source template without creating release artifacts
* `render-taira-release-v1` — Compose a secret-free Taira release plan, config, and non-signable genesis source template



## `kagami privacy-bootstrap catalog`

Print the complete native catalog, including concrete unavailable implementations

**Usage:** `kagami privacy-bootstrap catalog`



## `kagami privacy-bootstrap validate-taira-nevo-review-v1`

Validate a reviewed Taira NEVO genesis source template without creating release artifacts

**Usage:** `kagami privacy-bootstrap validate-taira-nevo-review-v1 --unsigned-genesis <UNSIGNED_GENESIS> --review <REVIEW>`

###### **Options:**

* `--unsigned-genesis <UNSIGNED_GENESIS>` — Exact non-signable NEVO genesis source template bound by the review manifest
* `--review <REVIEW>` — Deterministic public NEVO review manifest binding the genesis source template



## `kagami privacy-bootstrap render-taira-release-v1`

Compose a secret-free Taira release plan, config, and non-signable genesis source template

**Usage:** `kagami privacy-bootstrap render-taira-release-v1 --broker-public-export <BROKER_PUBLIC_EXPORT> --plan-template <PLAN_TEMPLATE> --config-template <CONFIG_TEMPLATE> --genesis-template <GENESIS_TEMPLATE> --nevo-review <NEVO_REVIEW> --plan-output <PLAN_OUTPUT> --config-output <CONFIG_OUTPUT> --genesis-output <GENESIS_OUTPUT> --broker-public-output <BROKER_PUBLIC_OUTPUT>`

###### **Options:**

* `--broker-public-export <BROKER_PUBLIC_EXPORT>` — Canonical public JSON emitted by the qualified peer-1 broker
* `--plan-template <PLAN_TEMPLATE>` — Canonical disabled Taira privacy plan template
* `--config-template <CONFIG_TEMPLATE>` — Canonical disabled peer-1 Taira config template
* `--genesis-template <GENESIS_TEMPLATE>` — Canonical non-signable Taira genesis source template without privacy bootstrap instructions
* `--nevo-review <NEVO_REVIEW>` — Deterministic public NEVO review manifest binding the genesis template
* `--plan-output <PLAN_OUTPUT>` — Fresh output path for the complete public release plan
* `--config-output <CONFIG_OUTPUT>` — Fresh output path for the complete peer-1 release config
* `--genesis-output <GENESIS_OUTPUT>` — Fresh `.template.json` output path for the overlaid release genesis source template
* `--broker-public-output <BROKER_PUBLIC_OUTPUT>` — Fresh output path for the verified canonical public broker export



## `kagami verify`

Verify a genesis manifest against a preset profile

**Usage:** `kagami verify [OPTIONS] --profile <PROFILE> --genesis <PATH>`

###### **Options:**

* `--profile <PROFILE>` — Profile to verify against (`iroha3-dev`, `iroha3-taira`, `iroha3-nexus`)
* `--genesis <PATH>` — Path to the genesis manifest (JSON)
* `--vrf-seed-hex <HEX>` — Optional VRF seed (hex, 32 bytes). Required for NPoS taira/nexus manifests



## `kagami advanced`

Advanced low-level helpers for codec conversion, schema generation, block inspection, and docs

**Usage:** `kagami advanced <COMMAND>`

###### **Subcommands:**

* `client-configs` — Generate per-client CLI configs from a base client.toml
* `codec` — Commands related to Norito codec conversions
* `kura` — Commands related to block inspection
* `markdown-help` — Output CLI documentation in Markdown format
* `schema` — Generate the schema used for code generation in Iroha SDKs



## `kagami advanced client-configs`

Generate per-client CLI configs from a base client.toml

**Usage:** `kagami advanced client-configs [OPTIONS] --base-config <PATH> --names <NAME>`

###### **Options:**

* `--base-config <PATH>` — Base client config to copy the chain, exact network identity, account network context, Torii URL, and credentials from
* `--out-dir <DIR>` — Output directory for generated client configs (default: `<base-config-dir>/clients`)
* `--seed-file <PATH>` — Owner-only file holding the 32-byte secret master seed as 64 hexadecimal characters on one line.

   Per-client keys are derived with an explicit domain and client name. Omit this option for independent operating-system-random keys. The path must be absolute and only the owner may access the file (mode 0600 or 0400); a seed is never accepted as an argument value.
* `--names <NAME>` — Comma-separated list of client names



## `kagami advanced codec`

Commands related to Norito codec conversions

**Usage:** `kagami advanced codec <COMMAND>`

###### **Subcommands:**

* `list-types` — Show all available types
* `norito-to-rust` — Decode Norito to Rust debug format from binary file
* `norito-to-json` — Decode Norito to JSON. By default uses stdin and stdout
* `json-to-norito` — Encode JSON as Norito. By default uses stdin and stdout



## `kagami advanced codec list-types`

Show all available types

**Usage:** `kagami advanced codec list-types`



## `kagami advanced codec norito-to-rust`

Decode Norito to Rust debug format from binary file

**Usage:** `kagami advanced codec norito-to-rust [OPTIONS] <BINARY>`

###### **Arguments:**

* `<BINARY>` — Path to the binary with encoded Iroha structure

###### **Options:**

* `-t`, `--type <TYPE_NAME>` — Type that is expected to be encoded in binary. If not specified then a guess will be attempted



## `kagami advanced codec norito-to-json`

Decode Norito to JSON. By default uses stdin and stdout

**Usage:** `kagami advanced codec norito-to-json [OPTIONS] --type <TYPE_NAME>`

###### **Options:**

* `-i`, `--input <INPUT>` — Path to the input file
* `-o`, `--output <OUTPUT>` — Path to the output file
* `-t`, `--type <TYPE_NAME>` — Type that is expected to be encoded in input



## `kagami advanced codec json-to-norito`

Encode JSON as Norito. By default uses stdin and stdout

**Usage:** `kagami advanced codec json-to-norito [OPTIONS] --type <TYPE_NAME>`

###### **Options:**

* `-i`, `--input <INPUT>` — Path to the input file
* `-o`, `--output <OUTPUT>` — Path to the output file
* `-t`, `--type <TYPE_NAME>` — Type that is expected to be encoded in input



## `kagami advanced kura`

Commands related to block inspection

**Usage:** `kagami advanced kura <COMMAND>`

###### **Subcommands:**

* `checkpoint` — Verify a copied Global ledger from a pinned genesis and export its checkpoint
* `beacon-history` — Project bounded typed public beacon candidates, with explicit coverage limits
* `print` — Print contents of a certain length of the blocks
* `finality` — Verify a locally anchored retained prefix and export its exact finality proof
* `pack-native-contexts` — Rewrite a stopped node's canonical native context records in packed form
* `sidecar` — Print the pipeline recovery sidecar JSON for a given height



## `kagami advanced kura checkpoint`

Verify a copied Global ledger from a pinned genesis and export its checkpoint

**Usage:** `kagami advanced kura checkpoint --chain-id <CHAIN_ID> --network-id <NETWORK_ID> --height <HEIGHT> --max-read-bytes <MAX_READ_BYTES> --output-dir <OUTPUT_DIR> <PATH_TO_BLOCK_STORE>`

###### **Arguments:**

* `<PATH_TO_BLOCK_STORE>` — Exact copied lane directory containing the canonical block journals

###### **Options:**

* `--chain-id <CHAIN_ID>` — Independently selected chain label, not a value discovered in the journal
* `--network-id <NETWORK_ID>` — Independently authenticated signed-genesis network identity
* `-H`, `--height <HEIGHT>` — Verify every height from genesis through this exact height (2..=1000000)
* `--max-read-bytes <MAX_READ_BYTES>` — Explicit cumulative wire-byte budget, at most 64 GiB; each frame is <=32 MiB
* `--output-dir <OUTPUT_DIR>` — New child directory outside the store; its existing parent must be owner-private



## `kagami advanced kura beacon-history`

Project bounded typed public beacon candidates, with explicit coverage limits

**Usage:** `kagami advanced kura beacon-history [OPTIONS] --from <BLOCK_HEIGHT> --length <LENGTH> <PATH_TO_BLOCK_STORE>`

###### **Arguments:**

* `<PATH_TO_BLOCK_STORE>` — Exact lane directory containing the canonical block journals

###### **Options:**

* `-f`, `--from <BLOCK_HEIGHT>` — First block height in the exact inspection interval
* `--length <LENGTH>` — Exact number of blocks, from the --from height (1..=4096)
* `-o`, `--output <OUTPUT>` — Write bounded JSON outside the inspected store; defaults to stdout



## `kagami advanced kura print`

Print contents of a certain length of the blocks

**Usage:** `kagami advanced kura print [OPTIONS] <PATH_TO_BLOCK_STORE>`

###### **Arguments:**

* `<PATH_TO_BLOCK_STORE>` — Exact lane directory containing the canonical block journals

###### **Options:**

* `-f`, `--from <BLOCK_HEIGHT>` — Height of the block from which start the inspection. Defaults to the latest block height
* `-n`, `--length <LENGTH>` — Number of the blocks to print. The excess will be truncated

  Default value: `1`
* `-o`, `--output <OUTPUT>` — Where to write the results of the inspection If omitted, writes to stdout



## `kagami advanced kura finality`

Verify a locally anchored retained prefix and export its exact finality proof

**Usage:** `kagami advanced kura finality [OPTIONS] --chain-id <CHAIN_ID> --height <HEIGHT> <PATH_TO_BLOCK_STORE>`

###### **Arguments:**

* `<PATH_TO_BLOCK_STORE>` — Exact lane directory containing the canonical block journals

###### **Options:**

* `--chain-id <CHAIN_ID>` — Exact chain label used to derive the native consensus instance
* `-H`, `--height <HEIGHT>` — Verify all heights from genesis through this height (1..=4096)
* `-o`, `--output <OUTPUT>` — Write the public JSON outside the inspected store (default: stdout)



## `kagami advanced kura pack-native-contexts`

Rewrite a stopped node's canonical native context records in packed form

**Usage:** `kagami advanced kura pack-native-contexts [OPTIONS] <STORE_ROOT>`

###### **Arguments:**

* `<STORE_ROOT>` — Kura store root of the stopped node (its configured `kura.store_dir`)

###### **Options:**

* `--dry-run` — Report the space packing would recover without writing anything
* `--unpack` — Restore packed records to canonical form for a release that cannot read them



## `kagami advanced kura sidecar`

Print the pipeline recovery sidecar JSON for a given height

**Usage:** `kagami advanced kura sidecar [OPTIONS] --height <HEIGHT> <PATH_TO_BLOCK_STORE>`

###### **Arguments:**

* `<PATH_TO_BLOCK_STORE>` — Exact lane directory containing the canonical block journals

###### **Options:**

* `-H`, `--height <HEIGHT>` — The block height whose sidecar to print
* `-o`, `--output <OUTPUT>` — Where to write the sidecar JSON (default: stdout)



## `kagami advanced markdown-help`

Output CLI documentation in Markdown format

**Usage:** `kagami advanced markdown-help`



## `kagami advanced schema`

Generate the schema used for code generation in Iroha SDKs

**Usage:** `kagami advanced schema [OPTIONS]`

###### **Options:**

* `--genesis-out <GENESIS_OUT>` — Optional path to output genesis schema
* `--permissions-out <PERMISSIONS_OUT>` — Optional path to output the SDK permission token schema and its dependencies
