# Iroha CLI Client

The `iroha` command-line client exposes the operator and ledger workflows for
the first Hyperledger Iroha 3 release. It builds on the reusable `iroha` client
crate. See [Operate Iroha 3 via CLI](https://docs.iroha.tech/get-started/operate-iroha-via-cli.html)
for the current tutorial.

Within this workspace, `crates/iroha` is the reusable Rust client library and
`crates/iroha_cli` contains the `iroha_cli_lib` implementation package. Its
`bins` directory contains the `iroha_cli` package that builds the `iroha`
command-line binary and owns the binary integration tests. Run
`cargo test -p iroha_cli_lib --lib` for the implementation suite. The library
always includes its runtime dependencies; its optional flags control bridge
commands, visual offline codecs and test hooks. The executable owns the `cli`
and `dev-tools` target-selection flags.

## Offline Stock operator

Build `cargo build --locked -p iroha_cli --features stock-operator-bin --bin iroha-stock`. The separate
binary has no wallet unlock, transaction submission or network access.
Use `iroha-stock <command> --help` for the input contract. See the
[PQ validator launcher](../../docs/source/sumeragi_pq_archive.md) and
[verified publication protocol](../../docs/source/stock_replay.md#operator-publication).

For a new Global ML-DSA network, prepare the keyed State transitions before
signing genesis. Choose two increasing heights with enough time for the
network's notice and support requirements. Supply independently reviewed,
distinct, nonzero qualification digests as 64 lowercase hex digits each.

```sh
iroha-stock genesis-plan --kernel-height "$KERNEL_HEIGHT" --cutover-height "$CUTOVER_HEIGHT" \
  --kernel-qualification "$KERNEL_QUALIFICATION" --cutover-qualification "$CUTOVER_QUALIFICATION" \
  --output "$STOCK_PLAN"
SCHEMA_HEX=$(cat "$STOCK_PLAN/schema.hex")
```

Review the heights, qualifications, release selections and schema in
`genesis-custom.json`. Merge its `runtime_upgrade_to_keyed_v1` entry
into `transactions[0].parameters.custom` after `runtime_upgrade_policy_v1`.
Keep all existing entries, sorted by ID, and preserve the compact JSON
payload. Rust genesis builders can instead decode `parameter.norito` as a
canonical `CustomParameter` and use `append_parameter(Parameter::Custom(...))`.
The printed `parameter_sha256` covers that file. The printed `custom_sha256`
covers the complete `genesis-custom.json`, including its final newline.
The output directory is owner-only. Repeating the same plan is safe and
conflicting files are refused.

For [PQ NPoS qualification](../../docs/source/sumeragi_pq_beacon.md), add
`--pq-beacon` to both `iroha-stock genesis-plan` and `iroha-stock policy`.
Include the extra `sumeragi_pq_beacon` entry from the JSON exactly once
alongside the original NPoS parameters. Rust builders can add
`iroha_data_model::sumeragi_finality::pq_beacon_parameter_v1()` separately.
Sign an ML-DSA Global NPoS genesis with an initial epoch of at least four
heights. The policy command checks this independent choice against the
signed bytes. Omitting the flag selects a fixed committee. The Taira
subcommand rejects the flag. These offline steps do not activate a live
validator ceremony.

The command produces no signatures. Sign the reviewed genesis separately.
Both transitions still require committee support and notice. Use the verified
`schema.hex` value for `policy --schema` and choose a Stock interval covered
by the active keyed State profile.

Run `witness-init` once per validator in a separate owner-controlled home.
The only enrollment to transfer is `stock-witness/export/enrollment.norito`.
The validator launcher independently exports `pq-finality/export/enrollment.norito`.
Supply both complete sets of authenticated public assignments to `policy`.
For a four-member committee the command takes this form.

```sh
iroha-stock witness-init --home "$WITNESS_HOME" --network-id "$NETWORK_ID" --validator "$VALIDATOR"
iroha-stock policy --genesis "$GENESIS" --genesis-sha256 "$SIGNED_GENESIS_SHA256" \
  --genesis-authority "$AUTHORITY" --network-id "$NETWORK_ID" --chain "$CHAIN" \
  --schema "$SCHEMA_HEX" --first "$FIRST" --last "$LAST" --output "$PINS" \
  --execution "$E0" --execution "$E1" --execution "$E2" --execution "$E3" \
  --witness "$W0" --witness "$W1" --witness "$W2" --witness "$W3"
```

Install the resulting `pins.norito` on each validator under `pq-finality/`.
Distribute the exact `policy.norito` and an independently authenticated
`policy_sha256` to operators and wallet installers. For a local execution use
the matching validator's `pq-finality/export` as `EXPORT`. A public publisher
uses replicated public originals and a separate private output root.

For a later PQ committee, add `--pq-beacon --handoff-export "$EXPORT"` to
the `policy` command. Use a fresh output directory and set `--first` to the
height immediately following the elected committee's activation boundary.
Keep the genesis execution enrollments under `--execution`. Supply the
new committee's independently authenticated enrollments under `--witness`,
one per seat. The counts may differ. The command verifies every decision
from genesis up to and including the boundary against the proposed policy
before writing files. The export needs `genesis-proof.norito` and
`archive/decision-H.norito` with 20-digit zero-padded heights. Preserve
the old policy for receipts from its interval.

```sh
iroha-stock witness --policy "$POLICY" --export "$EXPORT" --height "$H" \
  --session "$SESSION_HEX" --home "$WITNESS_HOME"
iroha-stock publish --policy "$POLICY" --export "$EXPORT" --height "$H" \
  --session "$SESSION_HEX" --mirror "$PUBLIC_ROOT" \
  --responses "$R0" --responses "$R1" --responses "$R2" --responses "$R3"
iroha-stock receipt --policy "$POLICY" --mirror "$PUBLIC_ROOT" --session "$SESSION_HEX" \
  --height "$EXECUTED" --transaction "$TX_HEX" --prior "$REVIEWED"
```

Each response directory contains one validator's public witness frames.
Omit `--prior` only for Open. A prior observation must previously have
passed `publish` at the reviewed height. Add `--publish-review` only if
the reviewed observation has separate public release approval. The command
writes `review-<session>-<transaction>.stock` after successful receipt
verification. It preserves the original review height and exact bytes.
Repeat the same command to complete an interrupted publication.

For an existing wallet, [compare the pinned PQ policies](../../docs/source/stock_replay.md#operator-publication)
with `iroha-stock verify-renewal --previous "$OLD" --policy "$NEW"
--network-id "$NETWORK_ID"`. Verify both reported SHA-256 digests and
replay the handoff against the last trusted checkpoint before installing.

### Taira testnet after a certified NPoS voting upgrade

Keep the existing Taira chain online while qualifying a private restore.
The [archive checks](../../docs/source/stock_replay.md#taira-testnet-policy)
verify historical decisions. Separately restore the signed snapshot and
reconcile application state on a candidate before switching any validator.

Use `taira-policy` only for the original Taira testnet. Keep its signed genesis,
ordered BLS-normal validators and threshold BLS beacon. Independently verify
the original pins and the certified result of the last BLS voting block H.
Supply that result as 64 lowercase hex digits. A scheduled upgrade alone
cannot establish H. The enrollment files must belong to the elected ML-DSA-65
voters at H+1, with separate execution and witness keys. The selected keyed
State interval must start after H.

```sh
iroha-stock taira-policy --genesis "$GENESIS" --genesis-proof "$TAIRA_HISTORY/1.norito" --genesis-sha256 "$SIGNED_GENESIS_SHA256" \
  --genesis-authority "$AUTHORITY" --network-id "$NETWORK_ID" --chain "$CHAIN" \
  --encoding-boundary "$ENCODING_BOUNDARY" \
  --initial-validator "$B0" --initial-validator "$B1" --initial-validator "$B2" --initial-validator "$B3" \
  --activation-height "$H" --activation-result "$ACTIVATION_RESULT" \
  --schema "$SCHEMA_HEX" --first "$FIRST" --last "$LAST" --output "$TAIRA_PINS" \
  --execution "$E0" --execution "$E1" --execution "$E2" --execution "$E3" \
  --witness "$W0" --witness "$W1" --witness "$W2" --witness "$W3"
```

Supply the original signed proposal in `$GENESIS` and the complete original
height-one proof in `$TAIRA_HISTORY/1.norito`. The reconstructed proposal
must match the signed file byte for byte. Set `$ENCODING_BOUNDARY` to the
independently authenticated `taira-encoding.norito`, the same file each
validator holds under `pq-finality/`. It pins the foundation checkpoint, the
last block with the predecessor encoding and the first current one. See the
[recovery prerequisites](../../docs/source/sumeragi_pq_archive.md#recovery-prerequisites).

Install `taira-pins.norito` under `pq-finality/` and the checked proofs in
`pq-finality/taira-history/` on each validator. Follow the [archive procedure](../../docs/source/sumeragi_pq_archive.md#original-taira-network-only).
Distribute the separately tagged `policy.norito` with its authenticated digest.
The existing history, witness, publication, stream and receipt commands use
this same policy. Heights 2 through H use original native proofs under
`archive/native-{height:020}.norito`. Starting at H+1, the commands require
the original execution decisions with ML-DSA quorums. No pre-upgrade height
is eligible for a race observation or payment receipt.

### Scoped session proofs

For a public session that did not change at the latest block, collect the
[scoped Torii proof](../../docs/source/game_session_proof_retention.md#capacity-and-gaps)
and pass its original Norito file as `--row FILE` to both `witness` and
`publish`. A long-running stream can instead use `--rows` to read staged
proofs while keeping its verified decision prefix. Give each process
read-only access to a dedicated directory outside the validator store and
web root. Publish complete regular files atomically, at most 32 MiB each.
For height 17 the expected filename is
`session-${SESSION_HEX}-00000000000000000017.norito`.

```sh
iroha-stock stream --policy "$POLICY" --export "$EXPORT" --rows "$ROWS" witness --home "$WITNESS_HOME"
iroha-stock stream --policy "$POLICY" --export "$EXPORT" --rows "$ROWS" publish \
  --mirror "$PUBLIC_ROOT" --responses "$R0" --responses "$R1" --responses "$R2"
```

Run the roles separately. On standard input send one canonical decimal
height, a space, the lowercase session hash and a newline. Wait for
`published` or `refused` with that height and hash before sending the next
selection. With `--rows` a missing or invalid file cannot fall back to
validator retention. A refused selection can be retried at the same height.

`iroha ops runtime child-admin` provides `prepare`, `sign`, and `assemble` without
a client configuration or network access. They consume explicit JSON review files
for the child administrator State and exact plan, and bind the complete child root,
policy, next nonce and certified-height validity. `prepare` supports `schedule`,
`cancel` and `rotate`; `sign` reads an explicit runtime-only administrator key file;
`assemble` verifies every signature and the reviewed threshold. The State file is
unauthenticated review input: obtain it through an independently verified committed
State export, not by inventing administrators. No node State-fetch helper is supplied.

`child-admin submit --state <PATH> --certificate <PATH> --at-height <HEIGHT>` checks
the complete certificate against that review input and the configured child network
and native instance, then uses the ordinary fee-paying signed submission path.
`--emit-instructions` emits its sole instruction; `--stdin-instructions` is forbidden.
Core checks the actual committed authority, current nonce and execution height.
Keep private key files outside the repository; only the public signature is printed.
Universal root proposals continue through `runtime upgrade propose`; child changes
require the certificate workflow. See the source contract in
[`specs/runtime/child_admin_v1.md`](../../specs/runtime/child_admin_v1.md).

## Installation

**Requirements:** install
[Rust 1.93.1](https://www.rust-lang.org/learn/get-started), the toolchain pinned
for this workspace in the repository-root `rust-toolchain.toml`.

Build Iroha and its binaries:

```bash
cargo build -p iroha_cli --bin iroha
```

The binary is written to `target/debug/iroha` (`target/debug/iroha.exe` on
Windows).

Transaction-load journals and traces retain their original file and ancestor handles
on Windows NTFS as well as supported Unix hosts. Windows traces use bounded private
writers, owner-read-only sealing and by-handle no-replace publication. Failed output
leaves its partial evidence for inspection; completed receipts recheck their original
bytes and namespace. Run `cargo test -p iroha_cli_lib --lib transaction_load::output::`
on each native host to exercise these custody contracts.

See [Install Iroha 3](https://docs.iroha.tech/get-started/install-iroha.html) for
the current installation instructions.

## Pinned account aliases

For an alias pinned to a governed account, use
`iroha -c /path/to/client.toml -o json app alias resolve --alias treasury@bank.paynet --rekey-from-account-id '<canonical-I105>'`.
The signed read accepts only the unchanged account or a proven native rekey
descendant. Alias reassignment and a response omitting the requested anchor
fail closed. `--dry-run` validates inputs without contacting the ledger.

## Selective transaction evidence

`iroha -c /path/to/client.toml -o json explorer transaction-proof --hash 'hash:UPPERCASE_HEX#CHECKSUM'`
reads one transaction through `/v1/explorer/transactions/{raw_hash}/proof`.
Use the canonical entrypoint hash shown by the Explorer. The existing client
configuration supplies the native network and account signer; keep that file in
its protected runtime location. No fee selection or ledger write is needed.
Torii still enforces private dataspace visibility and returns a denial when the
configured account lacks access. The command makes one bounded request (16 MiB),
checks the network and selected input/output bindings, and prints the typed JSON
through the ordinary output formatter. The certificate remains node-supplied
evidence: independent checkpoint-rooted certificate and inclusion verification is
required before claiming finality or crediting value.

## Native payments

`iroha app nexus payment` uses the Rust SDK's durable payment journal, finality
verifier and receiver inbox. Each command takes an independently retained
`--intent` (complete `SettleAtomic` Norito JSON). All commands except
`workflow-id` also take `--signed-genesis` (canonical `SignedBlockWire`) and
`--trust-pins` (strict Norito JSON). The pins contain
`chain_id`, `network_id`, `genesis_hash`, `signed_genesis_sha256` (64 lowercase hex digits),
`genesis_public_key`, the complete canonical `roster` of `PeerId` values and
`mode` encoded as `ConsensusMode`. Obtain these pins independently of the payment
response.

| Command | Effect |
| --- | --- |
| `workflow-id` | Derives the ID offline from the original account, intent and fees without opening journals or signing. |
| `submit` | Checks for a previous success, then may sign and dispatch one paid transaction. A replacement after a verified rejection requires `--retry-rejected-step`. |
| `resume` | Reconciles the original transaction. Only `--retransmit` permits sending the same signed bytes again after the SDK checks for absence. |
| `recover` | Checks the original workflow and receipt without dispatching a transaction. |
| `credit` | Verifies supplied evidence offline and records one durable customer credit. |

For payer commands, retain the entire private `--journals` directory and the
separate owner-only `--finality-key-file` (32 raw random bytes, independent of
the signing key). The SDK encrypts progress under `pending-finality` for each
request. Preserve the original account, intent, trust and fee choices. On a
fee-charging network, supply both `--fee-asset` and a positive `--max-fee` for
the signed Nexus charge. Omitting both authorizes no charge. Use `--wait-ms`
to set the observation timeout and `--max-proof-reads` to bound the proof count
(default 64). Save the returned `workflow_id` even on an unresolved submission.
Both `resume` and `recover` require that value as `--workflow-id`. Derive it
before submitting, or repeat `workflow-id` after a crash that lost the output.
This calculation never authorizes dispatch or establishes payment success.
Use the same account and fee terms for every command. Each explicit retry
allows at most one new transaction identity, up to eight total for the payment.

```bash
iroha --config /private/runtime/client.toml --fee-payer authority app nexus payment workflow-id \
  --intent payment.json --fee-asset '<ASSET_DEFINITION_ID>' --max-fee 1

iroha --config /private/runtime/client.toml --fee-payer authority app nexus payment submit \
  --intent payment.json --journals /private/runtime/journals \
  --finality-key-file /private/runtime/payment.key --signed-genesis genesis.nrt \
  --trust-pins pins.json --fee-asset '<ASSET_DEFINITION_ID>' --max-fee 1

iroha --machine app nexus payment credit --intent payment.json \
  --signed-genesis genesis.nrt --trust-pins pins.json \
  --proof finality-1.nrt --proof finality-2.nrt --evidence payment-evidence.nrt \
  --inbox /private/runtime/inbox --customer customer_7 --destination '<RECIPIENT_ASSET_ID>'
```

Receiver credit runs before loading any client configuration and rejects payer,
operator and fee options. It accepts consecutive canonical Norito `SumeragiFinalityProof`
files from height one through the payment block and a canonical Norito
`CommittedTransaction` with input and output proofs. Supply `--transaction-hash`
to pin a known signed transaction. Select the customer and destination asset
bucket from your own records. A duplicate is verified again and reports
`new_credit: false`. Acknowledgement of pending notifications belongs to the
bank application's `PaymentInbox`.

## Usage
The CLI will attempt to detect your system language for messages. Use `--language <CODE>` to override this selection.
`-o/--output-format` selects `text`, `json` (one pretty document) or `jsonl`
(compact JSON, one value per line; list results print one element per line and
event streams one event per line). Without the option the CLI prints text when
stdout is a terminal and JSON otherwise, so scripts that capture stdout always
receive JSON. `--machine` always defaults to JSON and loads client configuration
strictly; it is the recommended flag for automation.

Errors go to stderr. Text errors list every distinct cause once under
`Caused by:` and end with an actionable `hint:` when one is known; JSON errors
carry the same data as `{"error": {"kind", "message", "causes", "hints",
"exit_code"}}`. Exit codes: 1 command failure, 3 configuration, 4 invalid input,
7 internal. Invoking a command group without a subcommand prints that group's
help to stderr and exits 2.

Validator summaries retain complete activation heights and tenure bounds.
Space Directory and ZK JSON inputs use Norito's shared JSON nesting limit
(`MAX_JSON_VALUE_NESTING_DEPTH`, currently 33 including the root value).
Local contract durable-state fixtures require exact NFC path spelling and
reject duplicate decoded JSON keys. `contract debug-call` and
`contract debug-view` print their whole report on stdout and exit 1 when the
run fails.

`iroha offline axt prove` and `iroha offline axt sign` turn an AXT issuance
exported by `iroha3d --check-replay --axt-issuance-request` into the contract
argument that redeems its spends. `prove` takes `--bundle`, `--bundle-sha256`,
`--terms` and `--output`, and uses no key. `sign` takes `--issuance`,
`--issuance-sha256`, `--issuer-key-file` and `--output`. It verifies the complete
issuance before it opens the key file. The key file holds one canonical private
key, is owned by the caller and has mode 0600 or 0400. Both commands run without a
client configuration, write one new file in an existing owner-private directory and
submit nothing. The terms file is closed JSON with `descriptor`, `budget`,
`group_binding`, `expiry_slot`, `first_handle_counter` and `max_clock_skew_ms`; set
the last two to `null` for the exported counter and no extra skew. See
[issuing spends](../../specs/amx.md#issuing-spends) for the counter order and limits.

`iroha offline registration-package` verifies and packages a successful Global
KAGEMUSHA token registration without submitting or signing a transaction. Supply
an owner-private `--input-dir` containing sealed `scheme.norito`,
`committed.norito` and consecutive `proof-00000000000000000001.norito` files
through the registered block. `--proof-count`, `--instruction-index`,
`--asset-digest` and `--chain-id` select the exact history and registration.
`--genesis-sha256` pins the entire first canonical finality proof and
`--scheme-sha256` pins the scheme; obtain these independently from the deployment
owner. `--output-parent` must already be a canonical private directory;
`--output-name` creates a fresh child. Inputs remain read-only, failed partial
packages are retained, and existing outputs are never overwritten. The command
emits the verified registration identity and `registration-source.norito` path.
After copying the package's immutable originals to an owner-private directory on
the device, Swift and Kotlin expose `KagemushaWalletInstalledRuntimeV1.relocateRegistrationSource`
to replace only the locator's local directory. This helper supports cross-platform
paths and preserves the exact inventory; it neither copies nor verifies proofs.
The wallet re-verifies imported data against its installed trust roots; this
package cannot replace its genesis, application policy or enrollment authority.

Binding-only IVM proof helpers are removed. Core rejects `IvmProved` until the
complete native STARK execution relation and State-owned finalized anchor are
available. Generic proof and verifying-key registry commands remain available.

Use `iroha taira doctor` for read-only public-testnet diagnostics. Both scopes
require `/readyz` to return HTTP 200 with the exact plain-text `Ready` response;
unavailable readiness fails the report with a bounded machine error code.
`--parliament` additionally reads public governance readiness, reports peer-observed body
sizes, and fails missing or mismatched beacon/roster state. It warns about closed launch
gates and unverified citizen census, remaining seating policy, and attempt progress;
these diagnostics do not authorize launch. Authorized public reset writes belong to the
durable `iroha taira public-reset apply` coordinator. Retry the same apply command with
the same inventory and authorization;
the durable journal selects recovery inputs for the interrupted phase. Its low-level `write-canary` child accepts exactly one ordered
operation and one prepare, retained-envelope submit, or read-only recovery
action; it is not a one-shot operator command. Keep onboarding tokens and all
signing inputs in owner-only runtime files outside the repository.

`iroha taira verify-public --network-id <signed-genesis-id> --public-root <origin>`
checks an installed release. It writes paid transactions from new test accounts and
prints a JSON receipt only after all ordinary signing algorithms, token issuance
and transfer, SCCP registration and contract execution pass. It accepts no
client credentials. Repeating the exercise creates new on-chain resources and
spends another faucet allocation. The temporary account keys are discarded.

On a freshly generated Taira network, `iroha taira seat-parliament` adds the
[Taira voting and runtime notice parameters](../../configs/soranexus/taira/README.md#thirty-minute-parliament-voting-on-public-taira)
to the unsigned genesis manifest before re-signing. Each jury and each
public-finding body gets a 30-minute window. The one-second cadence supports
four concurrent attempts, the four-second template supports three, and the
five-second devnet supports two. Seating rejects conflicting parameters and a
cadence too slow for one full attempt. Existing networks retain committed policy.

To check a public RAM-LFE affine evaluation, use a registered account and
a client configuration pinned to the deployed Taira genesis. For example,

```sh
iroha --config /private/runtime/taira/client.toml taira ram-lfe-affine \
  --challenge 000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f --json
```

The node receives the 32 challenge bytes in clear. Use synthetic data only.
The command signs one request, checks the returned RNS-BGV profile and
compares every opened output with the public calculation. It submits no
transaction. A passing check provides no proof of execution or production
security qualification. If a slow debug node needs more than the default
70 seconds, set `torii_request_timeout_ms = 120000` at the top level of
the test client configuration.

`iroha taira public-reset torii-rate-config-amend --config-fd 3
--config-source-path /private/runtime/validator/config.toml --rate-per-second 1000000
--burst 10000000 --output /private/runtime/validator/config.next.toml` creates a fresh
0600 flat configuration beside its source and emits only public budget/provenance metadata.
The native launcher supplies the read-only descriptor; configuration bodies and credentials
never enter argv or stdout. Repeat `--section` to select `torii`, `mcp`, `push`, `content`,
`connect`, `gateway`, `operator-auth`, `privacy-ingest`, or `recipient-lookup`; omission
selects all. The `torii` section covers query, transaction, deploy, pre-auth, proof and
Soracloud requests. Absent optional recipient lookup stays absent. Gateway windows and
all non-rate settings remain unchanged. Validate the result with the exact installed
daemon's `--check-config --json` before installing it and restarting validators; running
Torii buckets do not reload from disk. An output hash does not establish release qualification.
`scripts/taira_validator_unit.py --role taira-validator-1 --amend-unit
/etc/systemd/system/taira-kusd-validator-1.service --rate-config-receipt
/private/runtime/native-rate-receipt.json --output
/private/runtime/next/taira-kusd-validator-1.service` prepares the matching public
unit by replacing only its old config fingerprint. It verifies the native receipt's
source binding and fresh output metadata without reading config or signer bodies.
The config path and full launcher stay unchanged; installation and restart remain
separate, supervised deployment steps after native daemon validation.

A sealed occupied deployment uses the native
[`prepare-dispatcher-transition` / `dispatcher-transition` owner](DISPATCHER_TRANSITION.md)
to advance the fixed dispatcher and its five guards before preparing the next
reset. The completed transfer carries its preparation proof; the owner preserves
current runtime bindings and durable deployment history.

Reset input validation checks the complete action timeout budget before scanning
artifacts or reading signing custody. The install budget counts every required
artifact upload, including `kagami`, plus each validator's stage and install
actions. All four signed-genesis bootstrap beacon providers activate before
restart qualification. The retired epoch worker service and state must be
absent. Prepared Inrou stage files
use mode0600; retained runtime snapshots use mode0400. Both remain owner-only, direct,
singly linked files, with unchanged content verification.

Journal admission holds one exclusive lock through classification and execution.
The journal owner explicitly unlocks it on drop, so descriptors inherited by
unrelated forked children cannot delay the next admission.

Automation that already retains a private client file uses `--config-fd <FD>`
with `--config-source-path <absolute-original-path>`. The descriptor is read
directly, without environment overrides; the source path provides provenance
and the base for relative paths and is never reopened. Descriptors must be
read-only, owner-private regular files. Onboarding prepare/submit similarly
accepts `--onboarding-token-fd <FD>` instead of `--onboarding-token-file`.
Do not pass descriptor pseudo-paths through the ordinary file options.

### Join public Taira

On Unix, obtain the signed bundle for the existing network and independently
verify the publisher's Ed25519 public key and genesis-derived network ID.
Use a new absolute directory outside Git under an owned, non-writable-by-others
parent. Supply your own reachable P2P endpoint. No wallet, admission token or
operator signature for the joining node is required.

```sh
iroha taira join --bundle "$BUNDLE" --trusted-key "$PUBLISHER_PUBLIC_KEY" \
  --network-id "$NETWORK_ID" --data-dir "$NODE" --public-address "$P2P_HOST:1337"
iroha3d --sora --config "$NODE/observer.toml"
```

The default P2P listener is `0.0.0.0:1337` and Torii listens on
`127.0.0.1:8080`. Use `--listen` and `--torii-port` to customize them.
Join checks the signature, expiry, genesis, founder proofs and policy,
replays genesis locally and publishes both configurations together. It prints
the local peer ID, public `peer_endpoint` and the **genesis** election ceiling. It does not start a
process, submit a transaction or guarantee a seat. Existing directories are
never replaced. Keep the three local keys in `$NODE/secrets` private.

1. Verify the observer has synchronized to a recent certified block. Compare
   its height and block hash with the network. Check the current committed
   NPoS ceiling, available registration capacity and self-bond requirement.
2. To participate, stop the observer. Start
   `iroha3d --sora --config "$NODE/candidate.toml"` on the same data directory.
   Preserve the installation log and safety records. Do not assert a fresh
   signing key on a running network.
3. Use a separate funded account for the [staking commands](#public-lane-staking-commands)
   below. Use the returned peer ID, `$NODE/secrets/validator.key` and lane 0
   for `register-candidate`. Registration and self-bond enter the future election
   pool. The local validator role alone grants no vote.
4. If selected for a threshold-beacon committee, complete
   [beacon rotation and custody](../irohad/BEACON_BOOTSTRAP.md#export-rotation-evidence)
   with the other seats. Exchange `peer_endpoint` values and check each ID
   against the certified selection. Independently verify the addresses.
   To dial one another directly, the newcomers can append those contacts
   to `trusted_peers` in their own `candidate.toml`. Keep the four founder
   entries and leave `trusted_peers_pop` unchanged. An address grants no vote.
   **Never point the ceremony's `--key-fd` at the persistent validator key.**
   The ceremony consumes and truncates that file. For each invocation the
   supervisor must supply a separate one-use, single-link, mode-`0600` copy
   of the newline-terminated record.
5. Stop the candidate. Before activation, install the local
   `beacon-prepare-custody` output `iroha-global-beacon-partial-signer-v1.norito`
   as the owner-only `$NODE/secrets/beacon.cred`. Keep `pending-share.bin`
   separate. Restart with `candidate.toml` on the same data directory.
   Check the node is synchronized and submit the public `admit-seat.json`
   using the seat owner's `committee-submit` command before the deadline below.
   Confirm the certified committee decision and first successor block.
   The four founders can expand to seven only if the committed ceiling
   allows seven and all seven seats are ready.

[Bundle production](../../configs/soranexus/taira/README.md#sign-a-public-bootstrap-bundle)
is a separate, network-wide operation. Publication and public endpoint
reachability must be verified for the target deployment.

### Public-lane staking commands

`iroha app staking prepare --request intent.json` accepts a strict Norito JSON
`PublicLanePreparationRequestV1`. It prints the plan, network and observed tip,
pinned XOR definition, and each asset's balance, stake reserve and reward reserve.
Inspect and retain that observation before saving `plan.value` as the signing
command's plan file. This read-only command leaves tip authentication to you.

`iroha app nexus public-lane committee-status --target-epoch 2` prints the
original finality attachments and the selected attempt's preparation, candidate
keys and pending beacon transcript. Authenticate those attachments against signed
genesis and the native chain before provisioning or signing.
`iroha app nexus public-lane committee-submit --file operation.json` accepts one
strict `ValidatorCommitteeOperationV1` and uses the normal transaction signing and
explicit fee-selection flow. For an attempt with target first height `H`, submit
`PrepareCredentials` in time for inclusion by `H−3` and `AdmitSeat` by `H−2`.
The certified boundary at `H−1` decides activation or cancellation. Submitting a
command cannot force that decision or modify the frozen roster.

`iroha app staking register-candidate` atomically registers a fresh consensus peer
and bonds the validator's initial stake on a stake-elected lane, including global
lane 0. The validator account submits the transaction. The peer signs the complete
registration against the genesis-derived `--network-id` with the key from
`--peer-private-key-file`. Supply an absolute path to a file outside the
repository, owned by the caller with mode `0600` or `0400`, below directories
that no other account can write. It must contain one
canonical private key matching `--peer-id`, in the suite that the next election
selects: BLS-normal, or ML-DSA-65 on a network whose committee uses it.
The signed `--activation-height` must match the registration plan's future
election eligibility boundary. If it passes before inclusion, prepare a new
plan and authorization. A committee change still requires a certified boundary.

In this lane 0 example the validator accepts up to 100 XOR in nominations and
charges 500 basis points (5%) on service rewards. The staker checks and signs
the same limit and commission. Prepare each plan against
current state before submitting the corresponding command.

```sh
printf '%s\n' '{"delegation_limit_xor_minor":100000000000}' > capacity.json
iroha --config validator.toml --fee-payer authority app staking register-candidate \
  --lane-id 0 --validator "$VALIDATOR" --peer-id "$PEER_ID" \
  --initial-stake 25000 --network-id "$NETWORK_ID" --activation-height "$ACTIVATION_HEIGHT" \
  --operator-commission-bps 500 --metadata capacity.json \
  --peer-private-key-file /run/iroha/peer.key --monetary-plan candidate-plan.json
iroha --config staker.toml app nexus public-lane validators --lane 0
iroha --config staker.toml --fee-payer authority app staking bond \
  --operator-commission-bps 500 --metadata capacity.json \
  --lane-id 0 --validator "$VALIDATOR" --amount 10.000000001 --monetary-plan bond-plan.json
iroha --config staker.toml --fee-payer authority app staking schedule-unbond \
  --lane-id 0 --validator "$VALIDATOR" --amount 5 \
  --request-id "$WITHDRAWAL_HASH" --release-at-ms "$RELEASE_AT_MS"
iroha --config staker.toml app nexus public-lane stake --lane 0 --validator "$VALIDATOR"
iroha --config staker.toml --fee-payer authority app staking finalize-unbond \
  --lane-id 0 --validator "$VALIDATOR" --request-id "$WITHDRAWAL_HASH" --monetary-plan withdrawal-plan.json
iroha --config staker.toml --fee-payer authority app staking claim-rewards \
  --lane-id 0 --claim-plan claim-plan.json
```

**Delegation.** The baseline requires a positive unsigned `delegation_limit_xor_minor`
in billionths of XOR and an `operator_commission_bps` rate from 0 to 9999.
Pending withdrawals count toward the signed limit until released.
Roots that select `iroha.staking.commission.v1` accept new registrations with
only the commission, from 0 to 10000, and no operator capacity limit.
Both rules retain the minimum nomination and stake position limits.

Omit both fields to permit only self-stake. On a self-bond omit both fields.
On a nomination, sign the validator's exact registered terms, even after a
change of registration rule. Supply the commission once using
`--operator-commission-bps` or as an unsigned integer in `--metadata`.
The instruction carries these fields separately from the monetary plan.
Bonding replaces the share's metadata.

**Withdrawals.** `--staker` defaults to the transaction authority for `bond`
and both unbond commands. Leave at least the minimum nomination bond or
withdraw the whole nomination. Retain a unique canonical `--request-id` hash
and reuse it when finalizing. Set `--release-at-ms` to a Unix timestamp in
milliseconds at least the configured delay after the scheduling block.
The protocol refuses any withdrawal or exit released later than one nominal epoch
beyond that delay. A validator's own remaining stake must be zero or still meet the
registration minimum.

Check the pending request and its original deposit lots in the stake response.
Finalization waits for the release time and all applicable liability windows.
Current and frozen committee duties can hold the validator's self-stake even
after a nomination matures. Once an exited or slashed validator's tenure has
ended, any account may schedule the full remaining stake of any position, the
validator's own included, or finalize a matured request with `--staker` set to the
owner. Only the owner receives it.

**Plans and rewards.** Registration, bonding, and finalization require a
Norito JSON `PublicLaneMonetaryPlanV1`. Each plan binds the target network,
expiry, exact assets and amounts, and the operation's state preconditions.
Use the genesis-pinned global XOR definition at scale 9 and exact custody
accounts. Core rechecks the plan at execution. Refresh expired or stale plans
from authenticated current state.

The operator earns the historical commission on service rewards, rounded down
to whole minor units. Eligible self-stake and nominations share the remainder
according to their historical exposure. Amounts below the governed minimum
remain accrued. Each reward recipient signs a `PublicLaneRewardClaimPlanV1`
binding one exact entitlement, funding lifecycle, beneficiary revision,
custody assets and replay sequence. `claim-rewards` defaults `--account` to
the transaction authority.

**Peer changes and readiness.** Use `rebind` with `--lane-id`, `--validator`,
the configured `--network-id` and the stored `--activation-height` and
`--previous-peer-id`. To replace a pending peer before its binding freezes,
provide the new `--peer-id` and `--peer-private-key-file`. The replacement needs
a valid registered consensus key. Even a same-peer renewal requires signed consent.

For a global validator in `AwaitingReadiness`, use `rebind --lane-id 0`
with the original `--activation-height`, the same peer for `--previous-peer-id`
and `--peer-id`, and `--readiness-cutoff-hash` set to the certified cancellation
block hash for the missed target epoch. This restores eligibility for a future
election. The cancelled attempt and original custody remain unchanged.

### Scaling load terminal handoff

`tx load` requires a fresh nonzero 64-character lowercase hexadecimal
`--invocation-id`. Machine execution emits one bounded JSON line only after
resource collection, workload checks, exact global and peer-local Applied
observations, and durable journal/trace publication complete. The receipt binds
that invocation, pair/variant/seed, resource budget, scheduled request count,
and raw SHA-256 plus byte length of both original output files. Retained native
file and parent handles remain checked through the actual reply flush.

### Local SoraFS artifacts

Local SoraFS compilation and packaging run without client configuration:

```sh
iroha app sorafs toolkit compile --source contract.ko \
  --bytecode-out artifacts/contract.to --json-out artifacts/contract.json
iroha app sorafs toolkit pack artifacts/contract.to \
  --pin-retention-epoch "$SORAFS_RETENTION_EPOCH" --pin-min-replicas 3 \
  --car-out artifacts/contract.car --manifest-out artifacts/contract.manifest.to
```

Compilation accepts `--source -` for stdin and publishes the compiler manifest
and authenticated build sidecars with the artifact. Its JSON summary includes
the exact byte length, BLAKE3 digest, ABI version, and source origin. Both toolkit
operations also support machine output without a populated `client.toml`.

### Client configuration

Runtime commands read `client.toml` from the current directory, or the file
passed with `-c/--config`; relative paths are resolved against the current
directory. Offline helpers (`tools address`, `tools crypto`, `tools ivm` and
`tools version`) run without a configuration, also with `--machine`;
`tools version` then reports only the client build.

Select a public network with `[account].profile`. The supported `taira` and
`minamoto` profiles derive the correct I105 chain discriminant; the top-level
`chain` value does not select that profile. `network_id` is required: it is the
genesis-derived identity that every signed request binds. A node advertises it
at `GET <torii_url>/v1/accounts/capabilities`; confirm it through an
independent channel before trusting it.

```toml
chain = "fc56984b-2be7-431d-840e-21514d1883f0"
network_id = "<genesis-derived network id>"
torii_url = "https://taira.sora.org/"

[account]
profile = "taira"
public_key = "..."
private_key = "..."
```

For a local or custom network, set `[account].chain_discriminant` to its I105
chain discriminant instead (the default local genesis uses `753`). One of the
two is required: there is no default network, and a configuration that sets
both must keep them consistent. The corresponding environment overrides are
`ACCOUNT_PROFILE` and `ACCOUNT_CHAIN_DISCRIMINANT`.

The CLI owns two optional filesystem settings that are deliberately absent from
the reusable Rust SDK configuration:

```toml
[connect]
queue_root = "/var/lib/iroha/connect"

[soracloud]
http_witness_file = "/run/iroha/canonical-request-witness.json"
```

`connect.queue_root` defaults to `~/.iroha/connect`. For `iroha connect queue
inspect --sid <sid>`, pass the unpadded base64url session ID. The CLI looks for
`state.json` under the lowercase hexadecimal SHA-256 digest of the decoded ID.
If you supply both `--snapshot` and `--sid`, the snapshot's session must match.
Use `--metrics` to summarize the adjacent `metrics.ndjson` file.

Soracloud mutation commands
load the witness through a bounded, change-detecting reader and validate its
schema, account, exact network request hash, and signer set before sending it.
Configured relative paths resolve from the directory containing the client TOML file.

Agent deployment and renewal use `--lease-blocks`. Lease status reports
`lease_started_height`, `lease_expires_height`, and `lease_remaining_blocks`;
control-plane action sequences are separate counters and do not advance leases.

For an already qualified Unix Inrou host, enable
`soracloud_runtime.inrou.live_preseed` at daemon startup and run
`iroha soracloud service preseed-host --online` as the daemon user. This
replaces both offline helper options and keeps the store locked. See the
[signed plan and host receipt contract](../../specs/soracloud/cli_local_control_plane.md)
for bootstrap, custody and retry requirements.

### Prepare an account signing policy addition offline

Obtain the current `crypto_admission_policy_v1` payload from independently
authenticated state for the target network. Save only the payload in
`current-policy.json`. An example payload is
`{"allowed_algorithms":["ed25519","bls_normal"]}`. Use the actual committed
list in canonical tag order. The command never queries the network.

```sh
iroha tools crypto prepare-add-algorithms \
  --current-policy current-policy.json --add ml-dsa --add secp256k1 \
  > proposed-instructions.json
```

The command emits a JSON array with one unsigned `SetParameter` for review.
Each requested algorithm must be new and appear once. The CLI checks local
verification support for the complete result. Confirm all validators support
the result and recheck the current payload before authorized submission.
The instruction replaces the whole list, so regenerate it if the source has
changed. An update committed in block H affects ordinary account signing
from H+1 and leaves the validator voting suite unchanged.

### Prepare an NPoS voting upgrade

Install both voting implementations on all validators and readers first. Verify the original
network ID and current scheduling epoch independently. Choose a future selection epoch with
time to register and bond at least four ML-DSA-65 seats. Prepare one unsigned order offline.

```sh
iroha tools crypto prepare-voting-upgrade \
  --network-id "$NETWORK_ID" --selection-epoch "$E" > voting-order.json
```

Review the instruction and use the network's existing parameter governance. This command
does not sign or publish. The BLS-normal incumbents keep voting during preparation. The
new seats vote starting at E+2 only after the certified handoff. A missed election or
cancellation leaves the incumbent suite active and requires a new governance order to retry.
The original genesis, account policy and threshold BLS beacon remain unchanged. See
[the NPoS rules](../../specs/sumeragi.md#10-validator-set-changes-chain-parameters-and-epochs).

### Fixed-schedule transaction collection

`iroha tx load` uses persistent SDK clients to prepare and submit a fixed
open-loop workload. Every request must reach state-resolved Applied globally
and on the required local observer at the same block height within the original
drain deadline. The fixed launcher selects the original peer whose stopped Kura
will be inspected. It supplies that peer's client configuration, a funded account
pool, an explicit fee payer and the bounded resource sampler inputs:

```sh
iroha --config client.toml --fee-payer authority tx load \
  --invocation-id "${INVOCATION_ID}" \
  --pair-index 1 --variant one_lane --seed "${PAIR_SEED}" \
  --offered-load-tps "${OFFERED_TPS}" --warmup-seconds "${WARMUP_SECONDS}" \
  --measurement-seconds "${MEASUREMENT_SECONDS}" --drain-seconds "${DRAIN_SECONDS}" \
  --max-submission-lag-ms "${SUBMISSION_LAG_MS}" \
  --account-config "${ACCOUNT_0_CONFIG}" --account-config "${ACCOUNT_1_CONFIG}" \
  --account-config "${ACCOUNT_2_CONFIG}" --account-config "${ACCOUNT_3_CONFIG}" \
  --local-observer-config "${PEER_3_CLIENT_CONFIG}" \
  --resource-program "${ABSOLUTE_PYTHON_PATH}" \
  --resource-worker "${ABSOLUTE_RESOURCE_WORKER_PATH}" \
  --resource-config "${OWNER_ONLY_PROBE_CONFIG}" \
  --resource-budget-sha256 "${PUBLIC_RUN_BUDGET_SHA256}" \
  --resource-capture-dir "${ABSENT_ABSOLUTE_CAPTURE_DIR}" \
  --resource-interval-ms "${SAMPLING_INTERVAL_MS}" \
  --resource-timeout-ms "${SAMPLING_TIMEOUT_MS}" \
  --resource-max-start-lag-ms "${SAMPLING_START_LAG_MS}" \
  --trace-out "${ABSENT_ABSOLUTE_TRACE_PATH}" \
  --diagnostic-out "${ABSENT_ABSOLUTE_JOURNAL_PATH}"
```

Use repeated `--account-config` paths to select an ordered pool of independently
funded signing accounts on the same chain and genesis network as the local
observer. The pool contains 4 through 64 accounts in multiples of four, and each
nonempty cohort contains complete pool rounds. Logical identities select accounts
deterministically and bind self-owned account metadata inserts. The collector
verifies the complete account effects after draining; routing, fee contention and
real workload representativeness still require qualification. Configuration files
and signing credentials remain local.

Preparation, submission, outstanding observations and diagnostic recording have
explicit fixed bounds. A missed schedule, exhausted local capacity, unknown or
failed submission, authoritative terminal failure, or incomplete drain fails
collection; no transaction is automatically replayed. `--help` lists the
lookahead, concurrency and polling controls. Global and local reads share the same
observation capacity and fixed clock. The trace retains global observation latency,
including polling and transport delay; waiting for the local peer does not rewrite
those timestamps or extend the drain deadline.

The new diagnostic JSON-lines file retains the schedule, exact hashes,
observations and final outcomes. The strict V1 trace is published without
replacing an existing file only after every scheduled request is acknowledged
and state-applied globally and locally at the same height within its phase deadline,
and the journal reaches durable storage. Local hash, scope, provenance, height and
observation time are retained separately so the launcher can verify the local
barrier before stopping the peer. Both files have hard byte bounds; oversized experiments fail instead
of truncating records. Endpoint URLs and external error text are omitted; the
journal retains fixed failure stages and bounded status classifications. No
private key or authentication header is written.

### Transaction waits

Use the built-in wait flow instead of shell polling:

```bash
iroha tx status --hash <SIGNED_TX_HASH> --wait
iroha contract call --contract-alias router::dex.universal --entrypoint swap \
  --draft-intent-file trusted-swap-intent.json --wait
iroha contract call --contract-alias router::dex.universal --entrypoint swap --simulate
```

Every non-simulated contract call must provide `--draft-intent-file`. The
secret-free JSON file is the caller-trusted exact contract invocation (resolved
address, code hash, entrypoint, and canonical argument record) plus the exact
final transaction metadata. Build it from the locally verified artifact/schema
and an authenticated deployment binding; never copy either value from the Torii
draft response. The CLI keeps this intent off wire and refuses to sign or return
an unsigned payload unless every signature-bound field matches it.

### Secrets are read from files

No command accepts a signing key, seed or symmetric key as an argument, because
every local account can read the arguments of a running process. Name a file
instead:

| Command | Option | File content |
| --- | --- | --- |
| `contract call`, `contract simulate` | `--private-key-file` | canonical private key |
| `contract manifest build` | `--signing-key-file` | canonical private key |
| `app confidential create-keys` | `--seed-file` | 64 hex digits (32-byte spend key) |
| `tools crypto sm2 keygen` | `--seed-file` | 64 hex digits (32-byte seed) |
| `tools crypto sm2 import`, `export` | `--private-key-file` | 64 hex digits (32-byte key) |
| `tools crypto sm2 import`, `export` | `--private-key-pem-file` | PKCS#8 PEM |
| `tools crypto sm4 gcm-seal`, `gcm-open`, `ccm-seal`, `ccm-open` | `--key-file` | 32 hex digits (16-byte key) |
| `app sorafs toolkit sign` | `--key` | 64 lowercase hex digits (32-byte Ed25519 seed), no newline |

The path must be absolute, without `..`, and name a singly linked regular file,
not a link, that the current user owns with mode 0600 or 0400 (on Windows, a
protected ACL for the current user only). On Unix every directory on the path
must belong to root or the current user and be writable by no other account (a
root-owned sticky directory such as `/tmp` excepted), and no link is followed
on the way to the file (a system-owned alias such as `/var` on macOS
excepted). The file holds exactly the listed text, optionally followed
by one newline: hex files take no `0x` prefix and no spaces. The `sign` seed
file alone takes no final newline and no uppercase digits. The CLI refuses any
other file and never repairs its permissions.

```bash
install -m 600 /dev/null /run/secrets/iroha/sm4.key
# write the 32 hex digits into the file with an editor or a secret manager
iroha tools crypto sm4 gcm-seal --key-file /run/secrets/iroha/sm4.key \
  --nonce-hex 0102030405060708090A0B0C --plaintext-hex DEADBEEF
```

Run `iroha tools markdown-help` for the complete reference generated from the
installed CLI.

### Atomic private-settlement online auditor

The governed online-auditor flow uses one purpose-specific approval key from
the global `--operator-private-key-file` option and a distinct hybrid capsule
decryption key from an owner-only runtime file. It pins the four ordered Torii
endpoints to a separately governed committee-authority record, verifies each
responder's purpose-separated BLS attestation and proof of possession, requires
one exact three-of-four view, evaluates the decrypted capsule at the middle
ordered node-authoritative height so one outlier cannot choose it, then requires
an exact three-of-four, roster-authenticated approval acknowledgement. Neither
the capsule plaintext nor either secret is
printed. The signing key must be listed in the active local audit policy and
must not be a committee consensus key.

```bash
iroha --operator-private-key-file /run/secrets/aps-auditor-signing.key \
  nexus private-settlement audit-online \
  --committee-endpoint https://validator-1.example/ \
  --committee-endpoint https://validator-2.example/ \
  --committee-endpoint https://validator-3.example/ \
  --committee-endpoint https://validator-4.example/ \
  --committee-authority /etc/iroha/aps-committee-authority.json \
  --payload-digest <LEG_PAYLOAD_DIGEST> \
  --pool-governance /run/secrets/aps-pool-governance.json \
  --auditor-decryption-key-file /run/secrets/aps-auditor-hybrid.json \
  --business-policy /run/secrets/aps-business-policy.json \
  --decision approve
```

The committee-authority file must come from the participant dataspace's
governed configuration; endpoint order must match its ordered validator roster
exactly. Because it is the local trust anchor, it and the three restricted
input files must be absolute, owner-owned, singly linked regular files with
exact mode `0600`; on Linux they must be xattr-free, while macOS permits only
the exact `com.apple.provenance` metadata attribute. Extended ACL entries and
all other xattrs are rejected, and final path components cannot be symlinks. Files are opened
nonblocking and without following the final component, then rechecked through
the retained descriptor before and after the bounded read. The
restricted files must reside on a qualified local filesystem whose
descriptor-bound ACL and xattr APIs expose every effective access grant; NFS
and SMB custody is not qualified by POSIX mode bits alone. The
decryption-key file's strict Norito JSON shape is:

```json
{
  "version": 1,
  "x25519_secret_hex": "<64 lowercase hexadecimal characters>",
  "ml_kem_768_secret_hex": "<canonical lowercase hexadecimal ML-KEM-768 secret>"
}
```

The business-policy file is also strict Norito JSON. It binds one exact
network, route, opaque pool, audit-policy lineage/revision/key epoch, canonical
non-empty allowlists for payer, recipient, sponsor, and asset, inclusive amount
and reimbursement ceilings, a memo-size ceiling, canonical allowed/required
policy-reference lists, and a maximum remaining-height window. Unknown fields,
wildcard identity/asset lists, unordered or duplicate values, a zero window, or
a required reference absent from the allowed list fail closed. There is no
environment-variable fallback. `--decision approve` is necessary but not
sufficient: the decrypted leg must also match every business-policy constraint.
Omitting the decision or using `--decision reject` cannot create or submit an
approval. Decryption-key and pool-governance files are limited to 16 KiB; the
bounded business-policy file is limited to 256 KiB.

Refer to [Iroha Special Instructions](https://docs.iroha.tech/blockchain/instructions.html) for more information about Iroha instructions such as register, mint, grant, and so on.

### Sumeragi consensus helpers

Operator reads require an explicit runtime key whose public key is allowlisted by the node.
Pass either `--operator-private-key-file /absolute/path` or an inherited read-only descriptor with
`--operator-private-key-fd FD` (3–65535). These options are mutually exclusive. The CLI does not
read this credential from the environment or client TOML and never substitutes the account key.
On Unix the key must be in an owner-owned, singly linked regular file. A file named by path
has mode `0600` or `0400` and is read under the rule of
[Secrets are read from files](#secrets-are-read-from-files): no `..`, no link on the way, and
no directory on the path that another account can write. An inherited descriptor names no
path, so only the file is checked, and it must have exact mode `0600`.
Descriptor reads use the inherited file directly, preserve the caller's file offset and never
reopen a path. Requests are signed for the exact `network_id` in `client.toml`.

Fetch the Sumeragi core status:

```bash
iroha --operator-private-key-file /run/secrets/iroha/operator.key \
  --output-format text ops sumeragi status
```

> `--output-format text` prints height, view, stage, leader, proxy tail, lock view, committed and applied heights, whether the node awaits application, whether it is signing, and the halt reason.

Fetch non-authoritative pipeline, queue, NPoS election, and Nexus lane diagnostics separately:

```bash
iroha --operator-private-key-file /run/secrets/iroha/operator.key \
  --output-format text ops sumeragi diagnostics
```

Read the committed equivocation evidence:

```bash
iroha --operator-private-key-file /run/secrets/iroha/operator.key \
  --output-format text ops sumeragi evidence count
iroha --operator-private-key-file /run/secrets/iroha/operator.key \
  --output-format text ops sumeragi evidence list --limit 100
```

Tip: You can combine these with `jq` for consistency checks.

### SoraFS gateway helpers

Generate a TOML snippet with default gateway settings (rate limits and ACME hosts):

```bash
iroha app sorafs gateway template-config --host gateway-a.example.com --host gateway-b.example.com
```

Review the sample ACME settings and merge the generated `[sorafs.gateway]`
tables into the node configuration.

Derive canonical and vanity hostnames for a provider (useful for direct-mode tooling):

```bash
iroha app sorafs gateway generate-hosts --provider-id 0xaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa --chain-id nexus
```

The command prints JSON with the canonical and vanity hostnames derived from the provider id.

Set `MANIFEST` to the path of the Norito-encoded SoraFS manifest and
`PROVIDER_ID` to the provider's 32-byte hexadecimal ID. To use the ID and
capabilities from a provider admission envelope, replace `--provider-id`
and its value with `--admission-envelope "$ENVELOPE"`.

```bash
iroha --output-format json app sorafs gateway direct-mode plan \
  --manifest "$MANIFEST" --provider-id "$PROVIDER_ID" > direct-mode-plan.json
```

Review the plan's hosts, direct-CAR endpoints and capability flags.
`enable` requires the derived HTTPS endpoints, manifest-envelope enforcement
and direct-CAR support (`capability.direct_car=true` in the manifest).
It prints a TOML snippet for `[sorafs.gateway]` and `[sorafs.gateway.direct_mode]`.

```bash
iroha app sorafs gateway direct-mode enable --plan direct-mode-plan.json
```

To disable the overrides, remove `[sorafs.gateway.direct_mode]` and merge
the enforcement settings printed by the rollback command.

```bash
iroha app sorafs gateway direct-mode rollback
```

### Taikai publication

Any account can open a stream by paying the ordinary transaction fee. Nobody has to
approve it. The opening transaction names the event, the stream and the DA lane, and its
hash identifies the stream from then on. The same opening covers every rendition and every
operator that stores a copy.

```bash
iroha --fee-payer authority app taikai open-stream \
  --event-id concert --stream-id stage --da-lane 0

iroha app taikai ingest watch --source-dir ./cmaf/main \
  --event-id concert --stream-id stage --da-lane 0 \
  --rendition-id main --ladder-preset fhd-1080p-av1 \
  --segment-duration 1600000 --init-segment ./cmaf/main/init.mp4 \
  --stream-transaction-hash "$STREAM_TRANSACTION" \
  --publish-da --operator-public-key "$TORII_RECEIPT_KEY" \
  --checkpoint-segments 10 --da-journal-dir ./state/concert \
  --output-root ./artifacts/concert --summary-out ./artifacts/concert/main.ndjson
```

The [publisher example](../../sdk/examples/taikai_publisher/README.md) runs an encoder and
one watcher per rendition with a single command, and shows how to play the stream.

**Source files.** Run one watcher per rendition. Publish closed, immutable files under
increasing names such as `000001.m4s`. `--segment-duration` is the exact length of a
fragment in microseconds. `--init-segment` signs the CMAF initialization segment with every
fragment, so a player needs no other source. The watcher warns when a fragment is not CMAF,
does not start with a keyframe, or moves away from its signed time. `--end-file PATH` ends
the watcher after the last fragment once the encoder has created that file.

**Journal.** All watchers of a stream share one `--da-journal-dir` and the same operators.
The journal assigns one DA sequence across all renditions. It stores each signed request
before anything is sent. After an interruption, run the same command again. The watcher sends
the exact signed bytes until the operators hold them and then continues with the next file.
A rendition has one watcher at a time. A second one waits for the first to end.

**Deleting source files.** Let the watcher do it with `--delete-source`, which removes a file
after its signed copy is saved. If the encoder removes a file that was not signed yet, the
rendition continues with the next one under the same sequence number. It then stays ahead of
the other renditions by one fragment, because sequence numbers have no holes. The watcher
warns when this happens.

**Operators.** `--mirror "${BACKUP_RECEIPT_KEY}=https://backup.example.org"` stores every
fragment with another Torii operator as well. Repeat it for up to eight. Each needs its own
receipt key and HTTP(S) origin. The credentials of the client configuration go to the
configured origin only. One worker per operator sends the fragments in order, so a slow
operator delays neither the encoder nor the other operators.

A fragment counts as published when all operators hold it. With `--min-operators N`, `N`
copies are enough. If an operator then misses `--max-backlog` fragments that the others have
published, the journal drops it from the stream for good and says so. The default of 192 is
about 100 seconds of three renditions, longer than a request can hang. Fragments that too few
operators hold do not count, so an outage of all operators drops nobody unless one of them
stays that far behind afterwards. The watcher stops reading media once `--max-backlog` fragments wait,
and exits after `--retry-secs` without progress. That includes a checkpoint that another
rendition does not reach. A refusal that a retry cannot change stops publication to that operator
at once. So does a 404 or an answer that is not from Torii, but only until the operator has
signed its first answer. Afterwards it counts as an outage behind a proxy. Nothing signed is lost. Give all watchers of a stream the same three
values.

At the end of its source, a watcher gives operators beyond `--min-operators` up to
`--retry-secs` to catch up. If they still miss fragments then, run the same command again later.

**Evidence.** The summary has one line per published fragment. It names the CAR, envelope,
DA manifest, segment signing manifest (`ssm`), routing manifest (`trm`) if any, and the
signed request. Each entry in `operators` is a verified receipt: the operator's key, the
paths of the receipt and of the pin authorization, when it was acknowledged, and
`source_expires_at_unix`, after which that operator may delete its copy. Use one summary
file per watcher. If you remove or empty it, stop the watcher first. The next one writes the
whole entry of an unfinished fragment to the new file.
`--keep-media COUNT` deletes the CAR and the request of older published fragments and keeps
all signatures, manifests and receipts.

**Checkpoints.** `--checkpoint-segments COUNT` closes a window every 1 to 120 fragments with
a routing manifest. With several renditions give all watchers the same list, such as
`--checkpoint-renditions main,low,audio`. Each waits at the boundary for the others. Without
these options every fragment stands on its own.

A receipt proves that the operator stored the fragment at that time. It does not prove that
the operator still has it, or that several operators are independent of each other. Use
`--da-rent-policy` and the DA retention flags if an operator has other settings than the
defaults. Without `--publish-da` the watcher signs and packages locally. Without
`--stream-transaction-hash` it writes unsigned drafts.

### Kaigi calls

`iroha app kaigi` creates and runs ledger-backed calls. A private call needs no
hand-built artifacts: pass `--secret-file` and the CLI reads the ledger state it must
bind, proves locally and submits. The file holds one owner-only secret, is created the
first time you create or join a call, and is required again to leave or end it.

```bash
# As the host. The output gives participants their join command.
iroha --fee-payer authority app kaigi create --domain universal.universal --call-name standup \
  --host <host-account> --room-policy authenticated --privacy-mode zk-roster-v1 --secret-file host.secret

# The default authenticated policy requires a fresh host invitation before each join.
iroha --fee-payer authority app kaigi invite --domain universal.universal --call-name standup \
  --participant <participant-account>

# As a participant, configured with that participant's account.
iroha --fee-payer authority app kaigi join --domain universal.universal --call-name standup \
  --participant <participant-account> --host <host-account> --secret-file me.secret
iroha --fee-payer authority app kaigi leave --domain universal.universal --call-name standup \
  --participant <participant-account> --secret-file me.secret

# As the host again.
iroha --fee-payer authority app kaigi record-usage --domain universal.universal --call-name standup \
  --duration-ms 60000 --secret-file host.secret
iroha --fee-payer authority app kaigi end --domain universal.universal --call-name standup \
  --secret-file host.secret
```

A proof binds the exact roster root, so an action can lose a race with another roster
change. The CLI reads the new state and proves again, up to three attempts in all. A
secret that cannot open the stored commitment fails locally, before any proof or fee.

`iroha app kaigi show` prints a call's public view. `iroha app kaigi standing` prints the
configured account's own standing, including its ledger-owned sequence. To use an external
prover instead, pass `--commitment-hex`, `--nullifier-hex`, `--roster-root-hex` and
`--proof-hex`.

On a network with [typed calls](../../specs/kaigi_sessions.md) a host can charge for them.
`set-tariff` fixes the price once. A member pays its deposit and signs vouchers in the
application that receives the media. `claim --voucher <file>` pays the host for a voucher,
read as the canonical Norito frame that every SDK hands over. `refund` returns the rest of a deposit, and `prune` removes a closed call.

A call's host must own its domain or hold `CanModifyDomainMetadata` for it. A generated
developer localnet enables private calls out of the box, and its client may host them in
`universal.universal`. Any other network must
install both verifying keys in genesis and select them in its `zk_validity_policy_v1`: the
default executor refuses post-genesis key registration, even with `CanManageVerifyingKeys`.
A private action proves against the call's current roster, so if the call changes first the
CLI proves again. A proof that goes stale before it is submitted costs nothing. A submission
the ledger rejects as stale is still charged its full fee, and the CLI stops after three and
says so. The action has then not taken effect, and running the same command tries it again.

See `scripts/kaigi_demo.sh` for a complete call against a disposable local network.

### ZK vote tally (app API convenience)

The CLI provides helpers for app‑facing ZK endpoints. For example, to fetch a vote tally for an election id via Torii:

```bash
iroha app zk vote tally --election-id demo-election-1
```

This posts to `/v1/zk/vote/tally` and prints the snapshot-bound JSON response, e.g. `{ "evaluated_block_height": 42, "evaluated_block_hash": "<64 lowercase hex characters>", "finalized": true, "tally": [42, 58] }`. An unknown election is an HTTP `404`; it is never represented as an empty tally.

### Governance helpers (app API convenience)

Submit governance transactions and query governance state. The CLI signs every transaction locally; Torii's app endpoints never sign or submit one.

- Read public SORA Parliament economic records using the configured account.
  Supply 64 lowercase hexadecimal characters per identifier. Results retain
  exact decimal strings for amounts and heights. Petition records include the
  refusal code, earliest appeal, deadline and content references. Individual
  service payments and personal documents stay outside the response.

```bash
iroha app gov economics facility --id "$FACILITY_ID"
iroha app gov economics order --id "$ORDER_ID"
iroha app gov economics receipt --id "$OPERATION_ID"
iroha app gov economics petition --id "$FACILITY_ID" --case "$FILING_DIGEST"
iroha app gov economics verify-materials --id "$FACILITY_ID" --case "$FILING_DIGEST" \
  --record "$RECORD" --reviewed "$MATERIALS_DIGEST" --archive "$ARCHIVE"
iroha app gov economics participation --id "$FACILITY_ID"
```

- For `verify-materials`, use independently reviewed `docket.status.record`
  and `docket.materials_digest` from `petition`. Each archive entry must be
  a single-link regular file named by its 64 lowercase hexadecimal content ID.
  The command compares a fresh signed read and checks up to 64 documents of
  1 to 32,768 bytes each and 1 MiB total. Files stay local. The auditor's
  availability attestation is reported separately.
- Order `external` entries use one-based milestone numbers. A missing
  foreign role appears as null. A named party awaiting consent shows false.
  Participation suppresses the `alternates` cohort below the approved minimum.
- As a newly nominated officer or reviewer, run
  `iroha app gov economics accept-office --proposal proposal.nrt`
  on the initial `EconomicProposalV1`. Include `--predecessor incumbent.nrt`
  for a successor, including a transfer after termination. Check the office,
  account, text and round. Add `--reviewed HEX` with the verified
  `motion_id` to obtain the unsigned operation. An on-chain acceptance
  cannot be withdrawn. It excludes the nominee from voting on that motion
  and grants no authority to spend. A new round needs a new acceptance.
  If the motion opens, you cannot delete or replace your account ID until
  90 days after its last opening. A vote still open keeps the ID longer.
- Preview a proposed ballot with
  `iroha app gov economics attempt --proposal proposal.nrt --sequence 0`.
  Supply `--predecessor incumbent.nrt` for every successor. Check the complete
  proposal, its content ID and the attempt number. Add `--reviewed HEX` to
  obtain unsigned operation bytes. A new attempt on the same proposal uses
  the same content ID and a different attempt number. Core checks whether
  voting is allowed. The command cannot open a ballot or spend funds.
- Use `iroha app gov economics mandate --id "$MANDATE_DIGEST"` to see
  application outcomes and balances attributed to the original mandate.
  Follow the predecessor digest through earlier mandates. Compare the same
  committed height and denomination. Administration is counted once at the
  facility level, as are unpaid credits reserved for their original recipients.
  Each order distinguishes waived fees from fees paid. When a paid-cost
  batch is sealed, the report includes positive and zero allocations.
  From the exclusive expiry height it also counts awards that went unfiled.
- The original inspector can prepare a plant commissioning draft with
  `iroha app gov economics prepare-commissioning --order order.nrt --application "$APPLICATION_ID" --prior 16 --evidence "$FINDING_DIGEST" --operation "$OPERATION_ID"`.
  Supply the original commitment, the producer's filing operation ID, the
  reviewed revision and a distinct commissioning finding. The command checks
  the application receipt and current order against the original schedule.
  The outstanding principal must match a possible set of whole releases.
  The command prints unsigned bytes only. Each plant draw deadline must
  precede maturity by at least two heights. The inspector can certify
  through the inclusive due height.
- As the original mandate's appeal reviewer, use the same command with
  `--mandate original.nrt`. Supply the exact `MandateV1` under which the
  order was filed, even after a successor takes office. Check
  `certifier_role`, `review_at` and `due` in the draft. The next block must
  fall strictly after `review_at` and no later than `due`. For example, if
  the final draw deadline is 30 and maturity is 150, the reviewer can
  prepare against committed height 90 for inclusion at 91 through 150.
  Core checks the actual inclusion height and the independent evidence.
- Keep the signed facility read private. Its `claimable` amount belongs to
  the signing account and may include a restricted civic payment. Review
  the current mandate digest and supply a fresh operation ID. Run
  `iroha app gov economics prepare-claim --id "$FACILITY_ID" --mandate "$MANDATE_DIGEST" --operation "$OPERATION_ID" --amount 20`
  to prepare an unsigned claim for 20 minor units. Only that same account
  can collect. If its incoming transfers are disabled or it has insufficient
  holding capacity, the debt remains available for later collection.
- Run `iroha app gov economics reconcile --id "$FACILITY_ID" --max-mandates 64`
  for a checked facility read. It prints the head only after all original
  mandate balances and live orders reconcile at the same committed height.
  The read limit bounds HTTP requests. A newer block requires a fresh read.
- Use `iroha app gov economics own-participation --id "$FACILITY_ID"`
  for the signing account's private invitation and backing. The answer
  omits the assignment from the campaign's erasure height onward.
- Review a local `MandateV1` and `CommitmentV1` against the signed facility
  head. Choose `en` or `ja` for the confirmation fields. The preview shows
  the governed term ceiling, requested principal in minor units, appeal
  reviewer account and review height. Each external bill includes the
  reviewer account digest, the same review height, the risk bearer and the
  exact consent digest. Keep the output private. Repeating the command with the reviewed values emits
  unsigned `OperationV1` bytes as `operation_hex`. Neither step submits a
  transaction.

```bash
iroha app gov economics application --mandate mandate.nrt --order order.nrt \
  --operation "$OPERATION_ID" --language ja
iroha app gov economics application --mandate mandate.nrt --order order.nrt \
  --operation "$OPERATION_ID" --language ja --reviewed "$COMMITMENT_DIGEST" \
  --days "$TERM_DAYS" --principal "$PRINCIPAL_MINOR_UNITS"
```

- Propose deployment of IVM bytecode via governance. This signs and submits a
  `ProposeDeployContract` transaction, waits for the result and prints one JSON
  receipt with `hash`, `transaction`, `fee_quote`, `proposal_id` and
  `contract_address`. The configured account needs `CanProposeContractDeployment`
  for that address. Set `CODE_HASH` and `ABI_HASH` to the artifact's
  64-character lowercase hexadecimal hashes.

```bash
iroha --fee-payer authority app gov deploy propose \
  --contract-address irohac1qyqqqqqqqqqqqq95fes93ygegsv5enq9mqsz6x4lv4vp9gg4yxgjw \
  --code-hash "$CODE_HASH" --abi-hash "$ABI_HASH" \
  --abi-version 1
```

The certificate lifecycle and enactment height are Core-derived; this command
accepts no referendum window or voting mode. With `--contract-alias` the
configured node resolves the address, so check the printed address.

- Cast a plain ballot on an existing standalone referendum. This signs and
  submits a `CastPlainBallot` transaction, waits for the result and prints the
  transaction hash. Set `OWNER` to the configured account's I105 address. The command fails
  when the chain refuses the ballot, for example because the referendum does not
  exist. Standalone ZK ballots are not supported:

```bash
iroha --fee-payer authority app gov vote --referendum-id r1 --owner "$OWNER" \
  --amount 1000 --duration-blocks 6000 --direction Aye
```

Proposal-backed Parliament decisions are certificate driven. The node advances
certified attempts at their consensus-scheduled due height; the CLI does not
expose client finalization or proposal-enactment drafts.

- Replace or empty the list of protected contract namespaces. Each command signs
  and submits a `SetParameter` transaction with the complete new list, waits for
  the result and prints the transaction hash. The configured account needs
  `CanSetParameters`. Choose one operation.

  ```bash
  iroha --fee-payer authority app gov protected set --namespaces universal
  ```

  To clear every protected namespace, use

  ```bash
  iroha --fee-payer authority app gov protected clear
  ```

  An entry protects a contract address if it is `*`, the exact address,
  `dataspace:<id>`, or a data space alias such as `universal`; any other entry
  protects nothing.

  **Check which contracts already run at an address before you protect it.**
  Contract-call transactions to a protected address are refused, unless an enacted
  deployment proposal names the contract's current code. So a contract deployed
  before the list changed can no longer be called directly. Neither can a contract
  that Parliament deployed, once its owner activates a new revision. No proposal can
  restore the calls, because a deployment proposal needs an address that was never
  used. Changing the list restores them.

  Only Parliament can deploy to a protected address. In this release no supported
  Parliament ballot can approve a contract deployment, so expect that nobody can
  deploy there until the list changes.

  Read the committed list back with `iroha app gov protected get`. Add
  `--emit-instructions` before `app` to print the instruction without submitting it.

- Build governance metadata for protected-namespace admission:

  ```bash
  iroha app gov deploy meta --contract-address irohac1qyqqqqqqqqqqqq95fes93ygegsv5enq9mqsz6x4lv4vp9gg4yxgjw
  ```

- Audit a governed contract binding by canonical address or alias:

  ```bash
  iroha app gov deploy audit --contract-address irohac1qyqqqqqqqqqqqq95fes93ygegsv5enq9mqsz6x4lv4vp9gg4yxgjw
  ```

- Fetch the contract manifest by its data space ID and canonical 32-byte
  hexadecimal code hash. Set `DATA_SPACE_ID` to `0` for the universal data space.
  Use `--out` to save the JSON.

  ```bash
  iroha contract manifest get --dataspace-id "$DATA_SPACE_ID" --code-hash "$CODE_HASH"
  iroha contract manifest get --dataspace-id "$DATA_SPACE_ID" --code-hash "$CODE_HASH" --out manifest.json
  ```

- Read governance state using a 64-character lowercase hexadecimal `PROPOSAL_ID`
  and a referendum ID such as `r1`.

```bash
iroha app gov proposal get --id "$PROPOSAL_ID"
iroha app gov locks get --referendum-id r1
iroha app gov referendum get --referendum-id r1
iroha app gov tally get --referendum-id r1
```

The governance stream carries the following [event types](../iroha_data_model/src/events/data/governance.rs).

- `ProposalSubmitted`, `ProposalRejected`, `ProposalEnacted`
- `ParliamentAttemptCreated`, `ParliamentLifecycleTransitionApplied`
- `ReferendumOpened`, `ReferendumClosed`, `ReferendumDecided`
- `BallotAccepted`, `BallotRejected`
- `LockCreated`, `LockExtended`, `LockUnlocked`, `LockSlashed`, `LockRestituted`
- `CitizenRegistered`, `CitizenRevoked`, `ThresholdKeyLifecycleApplied`

To stream events for one proposal or one referendum, use one of these filters.

```bash
iroha ledger events governance --proposal-id "$PROPOSAL_ID"
iroha ledger events governance --referendum-id r1
```


### ZK Verifying Key registry (register/update)

The CLI builds, quotes, signs, and submits VK registry transactions with the account and key from
the active client configuration. VK JSON files contain public registry data only; signing
authorities and private keys are not accepted in these files.

Register a verifying-key DTO produced by the circuit's canonical tooling:

The optional `namespace` field defaults to `core` when omitted or `null`. Explicit
namespace values must be non-empty and must not contain leading or trailing
whitespace.

```bash
iroha app zk vk register --json vk_register.json
```

The DTO must contain the admitted circuit's exact key, schema, curve and proof
limit. Retain these values from its canonical generator or authenticated release
artifact; do not invent circuit names or transcript parameters.

To update an existing record, use a generated registration DTO with the same
registry name and increase its `version` before submitting it:

```bash
iroha app zk vk update --json vk_update.json
```

Register and update use the standard CLI fee-quote, signing and submission
workflow. JSON mode returns the standard transaction receipt on stdout;
submission does not claim that the transaction has reached `Applied` finality.

Keep generated key metadata together. If you omit embedded `vk_bytes`, retain
both the exact `commitment_hex` and the mandatory nonzero `vk_len`. Arbitrary
circuit IDs and schema hashes are rejected by the production registry.

Read a VK record as JSON:

```bash
iroha app zk vk get --backend halo2/ipa --name <registered-key-name>
```

Use the canonical generator's `public_inputs_schema_hash_hex` unchanged. It
identifies the circuit's fixed schema descriptor; hashing a proof's concrete
public-input values does not produce a registry schema digest.

### ZK attachments (app API convenience)

Upload an attachment (set Content-Type appropriately):

```bash
iroha app zk attachments upload --file ./proof.json --content-type application/json
```

List attachments, download one, and delete it:

```bash
iroha app zk attachments list
iroha app zk attachments get --id 0123ab... --out ./downloaded.bin
iroha app zk attachments delete --id 0123ab...

# Clean up attachments (client-side filtering)
# Preview Norito attachments older than 7 days
iroha app zk attachments cleanup --content-type application/x-norito --older-than-secs 604800 --summary
# Delete all JSON attachments created before a timestamp
iroha app zk attachments cleanup --content-type application/json --before-ms 1725500000000 --yes

```

### Confidential asset ingress

The first-release CLI intentionally has no generic `zk shield` command. The generic
confidential-asset verifier settings do not authorize callers to inject opaque
commitments.

Encrypted memo envelopes remain available as a local wallet utility:

```bash
iroha app zk envelope --envelope-json memo.json --output memo.bin
iroha app zk envelope --envelope-json memo.json --format base64
```

`memo.json` is one typed `ConfidentialMemoEnvelopeV1` produced by the wallet's
encryption API. This command validates and encodes an existing encrypted memo.
Choose `--format base64`, `hex`, or `json` for exactly one stdout value; base64
is the default without `--output`. An output file contains Norito bytes. This
local command does not load `client.toml` or signing credentials; transaction and
credential globals are rejected. Input files and JSON allocations use the CLI's
bounded decoder.

### Register a ZK-capable asset

```bash
iroha app zk register-asset --asset <base58-asset-definition-id> \
  --vk-unshield halo2/ipa:vk_unshield
```

Register and inspect the referenced verifying keys with `iroha app zk vk register`,
`iroha app zk vk update`, and `iroha app zk vk get`. The first-release confidential-asset
model rejects `vk_shield`. No asset-bound private-transfer verifier or generic
transfer/withdrawal ISI exists.

### ZK verify batch

```bash
iroha app zk verify-batch --norito ./batch.norito
# Or pass a JSON array of base64-encoded Norito envelopes:
iroha app zk verify-batch --json ./batch.json
```

Run the full sample sequence:

```bash
cd fuzz/attachments/zk
bash ./run.sh
```

## Examples

:grey_exclamation: All examples below are Unix-oriented. If you're working on Windows, we would highly encourage you to consider using WSL, as most documentation assumes a POSIX-like shell running on your system. Please be advised that the differences in the syntax may go beyond executing `iroha.exe` instead of `iroha`.

### Create a domain and alias lease

Ordinary transactions create domains through the declarative alias planner so the SNS lease, owner capabilities, and domain state are checked and applied atomically. Put the secret-free setup request in a JSON file, plan it against live state, then verify and submit that exact plan locally:

```bash
iroha app alias setup plan --intent-file alias-setup.json --plan-file alias-plan.json
iroha app alias setup apply --plan-file alias-plan.json
```

Raw `ledger domain register` is reserved for genesis/bootstrap and is not exposed as an ordinary CLI mutation.

### Create new Account

To create an account, pass its canonical I105 `AccountId` to `account register`.
Every submitted transaction names its fee source explicitly with
`--fee-payer authority` (or `--fee-payer sponsor --fee-program <id>
--fee-program-revision <revision>`) and waits for `Applied` finality unless
`--no-wait` is given:

```bash
iroha --fee-payer authority account register \
  --id "soraQﾌﾛﾇ5ﾊ1r8LﾋNyZﾎtヰEﾈﾀﾜヰﾍﾚﾜｹｸ3kDNBﾏﾊ3wﾘﾘpﾄﾈﾆBAﾜEbtﾔﾐDTﾗpnｳ3ｴDSWJ6B3"
```

### Register and mint an asset

An asset definition is addressed by its checksummed Base58 identifier and may
also carry an alias such as `usd#wonderland.universal`. `--scale` fixes the
number of decimal places; omit it for an unconstrained quantity.

```bash
iroha --fee-payer authority ledger asset definition register \
  --id "66owaQmAQMuHxPzxUN3bqZ6FJfDa" --name USD --scale 2 \
  --alias "usd#wonderland.universal"
iroha --fee-payer authority ledger asset mint \
  --definition "66owaQmAQMuHxPzxUN3bqZ6FJfDa" --account "<I105_ACCOUNT>" --quantity 1010
iroha --fee-payer authority ledger asset transfer \
  --definition-alias "usd#wonderland.universal" --account "<I105_ACCOUNT>" \
  --to "<I105_RECIPIENT>" --quantity 10.50
```

### Read balances and entities

Point reads use exact by-id queries:

```bash
iroha ledger asset get --definition "66owaQmAQMuHxPzxUN3bqZ6FJfDa" --account "<I105_ACCOUNT>"
iroha ledger asset definition get --alias "usd#wonderland.universal"
iroha ledger domain get --id wonderland.universal
iroha account get --id "<I105_ACCOUNT>"
```

### List collections

Every Torii collection has one `list` command with the same flags and the same
output, following [`specs/torii/collection_queries.md`](../../specs/torii/collection_queries.md):

| Command | Collection |
| --- | --- |
| `iroha ledger domain list` | domains |
| `iroha account list` | accounts |
| `iroha ledger asset definition list` | asset definitions |
| `iroha ledger nft list` | NFTs |
| `iroha ledger rwa list` | RWA lots |
| `iroha ledger asset list [--account <ID>]` | balances of one account (default: the configured account) |
| `iroha ledger asset holders --definition <ID>` | holders of one asset definition |
| `iroha tx list [--account <ID>]` | transactions of one account (default: the configured account) |
| `iroha app repo list` | repo agreements |
| `iroha contract activity` | contract activity history |
| `iroha contract events` | contract event history |
| `iroha account permission list --id <ID>` | effective account permissions |
| `iroha app subscriptions plan list` | subscription plans |
| `iroha app subscriptions subscription list` | subscriptions |
| `iroha app space-directory manifest fetch --uaid <UAID>` | UAID capability manifests |

- `--filter <FILTER>` (alias `--where`) keeps matching rows; filters read like a
  SQL `WHERE` clause: `owned_by = "sorau…" and quantity >= 10.5`,
  `status in ["active", "paused"]`, ``not exists(metadata.`ui-order`)``.
- `--sort -quantity,id` orders rows (`-` is descending); `--select id,quantity`
  returns only those fields.
- `--limit N` sets the page size; `--cursor <next_cursor>` continues after a
  page; `--all` follows every cursor; `--include-total` adds the exact `total`.

The default output is one page document, `{"items": [...], "next_cursor": ...,
"total": ...}` (`total` only with `--include-total`). With `--all`, `-o json`
prints every row in one document, while `-o jsonl` prints one row per line as
pages arrive. Text output is a table of the collection's main columns, or of the
`--select` fields. Invalid flags and Torii's `invalid_*` rejections exit with 4
and show Torii's hint.

```bash
# Asset definitions owned by an account in descending id order, one page of 20
iroha ledger asset definition list --filter 'owned_by = "<I105_ACCOUNT>"' --sort -id --limit 20
# Every balance of the configured account, streamed as JSON lines
iroha -o jsonl ledger asset list --all
# Holders of an asset with at least 100 units, with the exact count
iroha ledger asset holders --definition-alias "usd#wonderland.universal" \
  --filter 'quantity >= 100' --sort -quantity --include-total
# Recent failed transactions of one account
iroha tx list --account "<I105_ACCOUNT>" --filter 'result_ok = false' --limit 10
```

### Contract Developer Workflow

Use [Musubi](../musubi/README.md) for Kotodama package projects. `Musubi.toml`
owns library, contract, test, and dependency declarations. `musubi new`,
`musubi check`, `musubi build`, and `musubi test` use the native compiler and
an explicit locked module graph. Named network bindings select the runtime
client config and exact contract alias for `musubi deploy` and `musubi view`.

The low-level `iroha contract` commands inspect artifacts, derive addresses,
manage aliases, perform calls and views, and run local bytecode diagnostics.
They do not own another project manifest or package build workflow.

### Generate a minimal contract manifest

`iroha tools ivm manifest-gen --file contract.to` verifies the compiled
contract, including its embedded interface and executable instructions, and
prints its `code_hash` and `abi_hash`. Generic IVM programs have no contract
manifest. The command checks the artifact's declared host profile offline.
Execution still requires that profile to be admitted by the target root.
Manifest generation, local debugging and simulation accept at most the
48-byte header plus a 1 MiB program image, including for Base64 input.

### Execute IVM transaction

Use `--path` to submit an IVM bytecode file (typically a `.to` file produced by
compiling Kotodama `.ko` source), or omit it to read the bytecode from standard
input. IVM transactions require a signature-bound `--gas-limit`:

```bash
iroha --fee-payer authority tx ivm --path /path/to/contract.to --gas-limit 1000000
cat /path/to/contract.to | iroha --fee-payer authority tx ivm --gas-limit 1000000
```

These subcommands submit the provided IVM bytecode as an `Executable` to be executed outside a trigger context.

### Execute Multi-instruction Transactions

The CLI accepts up to 64 MiB of input. A list can contain up to 100,000
instructions. Bytes inside a base64 instruction count against separate
limits of 16 MiB per vector and 64 MiB of aggregate elements. The typed
reader also enforces its allocation budget. The default network limit is
10 MiB for the complete signed transaction, including signatures.

SoraFS and Parliament bootstrap commands allow up to 64 MiB for the JSON
representation of a reviewed change set. They still check the input digest
and enforce the 8 MiB limit on the canonical certificate.

`--emit-instructions` prints a command's instructions as a JSON array instead of
submitting them, and `--stdin-instructions` runs a JSON array read from stdin
before the command's own instructions. Together they compose one transaction from
several commands; `tx stdin` submits a finished array:

```bash
iroha --emit-instructions ledger asset definition register \
  --id "66owaQmAQMuHxPzxUN3bqZ6FJfDa" --name USD --scale 2 > instructions.json
iroha --emit-instructions --stdin-instructions ledger asset mint \
  --definition "66owaQmAQMuHxPzxUN3bqZ6FJfDa" --account "<I105_ACCOUNT>" --quantity 1010 \
  < instructions.json > batch.json
iroha --fee-payer authority tx stdin < batch.json
```

### Request arbitrary query

`ledger query stdin` reads one query envelope: `{"singular": {"type": ...,
"payload": {...}}}` or `{"iterable": {"type": ..., "params": {...},
"predicate": {...}}}`. Torii's signed `/v1/query` admits singular queries and
only the unfiltered `FindPeers`, `FindAccountIds`, `FindTriggers` and
`FindActiveTriggerIds` iterable shapes; it refuses every other iterable with
`signed_query_shape_not_admitted` (see
[`specs/query_json.md`](../../specs/query_json.md)). List collections with the
`list` commands above.

```bash
echo '{"singular": {"type": "FindParameters"}}' | iroha ledger query stdin
echo '{"iterable": {"type": "FindAccountIds", "params": {"limit": 10}}}' | iroha ledger query stdin
```

### Export registered triggers

Use the authorized reader on its own host. Capture the frames in a new private
directory and keep the file there. The export includes executable content.

```bash
umask 077
capture=$(mktemp -d) || exit 1
iroha --config "$READER_CONFIG" -o json trigger export \
  --expected-count "$REGISTERED_COUNT" > "$capture/triggers.json" || exit 1
```

The signed `FindTriggers` query uses stored cursors and bounded counting.
`--fetch-size` controls the page size (default 100). The CLI buffers all pages
before printing one JSON array of canonical base64 Trigger frames for
`trigger_lifecycle_preflight`. A denied read or incomplete page fails the
export. Discard any capture from a failed command.

Omit `--expected-count` to collect an initial inventory. Before qualification,
independently authenticate the block height and hash shared by the export
and Parameters. Verify the count, entries and executable references against
the data, pipeline, Time and ByCall stores at that block. A successful query
alone cannot establish completeness.

### Stream events

`--timeout` is a deadline for the whole subscription, not an idle timeout. Use
`-o jsonl` for one compact JSON event per line:

```bash
iroha -o jsonl ledger events transaction --timeout 30s
iroha -o jsonl ledger blocks 1 --timeout 1m
iroha -o jsonl ledger blocks 1 --transaction-hashes
```

By default, `ledger blocks` prints each signed block directly. Add
`--transaction-hashes` to wrap each record in an object with `block` and
`transaction_hashes`. The hashes follow network input order and use the
hex format accepted by `iroha tx status --hash`. Sealed reveals use the
inner signed transaction hash. Sealed commitments and anonymous ballots
have a `null` slot because they carry no signed transaction.

## Rendering Markdown Help

Ensure the CLI builds, then run:

```bash
make docs-cli
# or
cargo run -p iroha_cli --bin iroha -- tools markdown-help
```

The full Iroha CLI reference is rendered from the live command tree and is not
checked into the repository. Redirect it to an operator-chosen path when a
standalone copy is needed. Kagami retains its smaller checked-in
`CommandLineHelp.md` snapshot and validates that snapshot in its unit tests.

`iroha account history [--id ACCOUNT]` reads account movements. Explorer feeds
use `iroha explorer accounts`, `domains`, `asset-definitions`, `assets`, `nfts`,
`rwas`, `blocks`, `transactions`, `transactions-latest`, `instructions` or
`instructions-latest`. All accept shared list flags (`--filter`, `--select`,
`--limit`, `--cursor`, `--all`); history and Explorer feeds reject sorting,
totals and aggregates.

`iroha trigger completed list` reads the operator-signed trigger completion
history (`GET /v1/triggers/completed`) with the same list flags. `--id`,
`--outcome`, `--from-height` and `--to-height` are shorthand conjuncts for
`trigger_id`, `outcome` and `block_height` filters. A page may be short or empty
and still print a `next_cursor`; `--all` follows every continuation.

### Data space parent trust and verification routes

The optional `parent_tls` object in the public `--trust` profile selects one
private HTTPS trust root for the parent used by `dataspace plan`, `apply` and
`status`. Set `origin` to the exact canonical HTTPS origin of the data space
definition, including the trailing slash, and `root_der_hex` to the independently
obtained root certificate in lowercase hexadecimal DER (1 to 16,384 bytes).
The certificate applies only to that origin. The four validator clients keep
their own routes and normal TLS policy. Omit `parent_tls` to use ordinary SDK
trust for the parent. Once planning begins, the retained trust digest binds
the selection and rejects a changed origin or certificate.

`iroha dataspace status dpn.toml --trust trust.json` verifies the original
retained operation without submitting transactions. If the retained public peer
URLs share an ingress, select four distinct direct read routes with four repeated
`--verification-peer-url http://127.0.0.1:PORT/` arguments, in the trust profile's
peer order. This option is accepted only by `status`. It preserves the original
trust profile, plan, operation ID, funding cap and signed transactions. Fresh
challenge attestations still verify the selected genesis and each exact peer,
node/build/configuration fingerprint and native lane signer. The completion
receipt records the routes used. Never edit the retained profile to repair routing.
