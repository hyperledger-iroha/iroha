# Makoto interoperability checks

Paths starting with `../iroha-makoto/` refer to the sibling checkout relative to the Iroha repository root.

## Live sync through height 9

The test starts four stock `iroha3d` validators. The `taira_beacon_bootstrap` conductor invokes
`iroha3d_taira` for each seat's threshold-key ceremony at heights 2–4. After the certified installation
at height 5 it restarts the stock validators with their original credentials. From a height-1 checkpoint,
the Makoto observer verifies the last block of epoch 0 at height 8, then the first of epoch 1 at height 9.
This network retains its four validator keys across the boundary.

Build the native Makoto peer (`../iroha-makoto/bins/iroha3_peer/README.md`) first. From the Iroha
checkout root, build the Rust binaries and both bootstrap exporters from the same working tree.

```sh
scripts/cargo_fast.sh --stable-local-metadata --incremental -- build --locked \
    -p irohad -p iroha_cli -p iroha_kagami -p iroha_test_network \
    --features iroha_test_network/dev-tools \
    --bin iroha3d --bin iroha3d_taira --bin iroha --bin kagami --bin taira_beacon_bootstrap
scripts/cargo_fast.sh --stable-local-metadata --incremental -- build --locked -p iroha_core \
    --example makoto_peer_checkpoint --example makoto_peer_profile
python3 -B tests/interop/makoto/check_native_peer.py \
    --irohad target/debug/iroha3d --iroha target/debug/iroha --kagami target/debug/kagami \
    --npos-epoch-blocks 8 --timeout 1500
```

The runner looks for `iroha3d_taira` beside `iroha3d`, `taira_beacon_bootstrap` in `target/debug`,
and the two exporters in `target/debug/examples`. Its default H6 workload carries 900,000 bytes
of signed transaction metadata. A successful run reports that the observer matched all four Kura proofs
at height 9, epoch 1. It then replays the archive offline and rejects a modified block and a modified
committee-transition result. Use `--help` to select alternate build paths.

For the near-limit workload, run `cargo build --locked -p iroha --example makoto_block_workload`
and add `--wire-load-bytes 16711680 --single-wire-transaction` to the runner command. Kagami signs
a disposable genesis with the standard 16 MiB block limit and a 16,711,680-byte per-transaction
limit. A single signed transaction fills the proposer’s selection budget, including when the
validator starts building immediately after admission. The runner checks the committed proposal
length independently against all four Kura stores. Add `--capture PATH` to retain the public
checkpoint, original P2P journal, per-validator receipts and checksums in a new directory.
On the default public lane this workload produced a 16,712,652-byte proposal. Its 972 bytes of
proposal metadata leave 64,564 bytes below 16 MiB. The fixed 65,536-byte reserve applies to
transaction selection. The proposer separately measures the complete resultless proposal,
including the data availability policies of its active lanes.

`--exact-wire-limit` starts a four-validator NPoS network with 513 public lanes and runs the
normal `iroha3d --sora` launcher. The disposable validators allow 45 seconds per build
request and a 60–120 second view timeout. The signed genesis carries one DA policy per lane. At
height 6, the Rust workload submits one 4 MiB signed transaction. The runner uses the
complete proposal size from all four Kura stores to size the height-7 transaction. The
test requires exactly 16,777,216 proposal bytes, agreement with the native peer and a
successful offline restart before it writes the capture. Add `--continuous` to submit two
more independently signed full-size proposals. The same native follower must persist both
new heights, and the capture includes all three consecutive 16 MiB proposals.

For block histories, build the Makoto follower (`../iroha-makoto/bins/iroha3_shadow/README.md`) and run
`check_shadow.py` with the Rust Kura writer. Use `check_validators.py --rust-test`
with the compiled `iroha_core` library test executable to follow a new chain
while four in-process Rust validators commit blocks.

## Native observer bootstrap

Build the stock `public_inputs` policy oracle described in the
`makoto-iroha-p2p/conformance/profile` package, then provide it to the live bootstrap test.

```sh
python3 -B tests/interop/makoto/check_profile_bootstrap.py \
    --binary ../iroha-makoto/bins/iroha3_peer/target/debug/iroha3_peer \
    --policy-oracle /path/to/public_inputs --expect-active-profile-rejection \
    --capture /tmp/iroha3-native-bootstrap
```

The native peer reads the Kagami observer TOML and independently pinned public release
inputs, produces its own MKP1 profile and genesis checkpoint, and joins four stock Rust
validators with a separately provisioned observer identity. The test compares the complete
profile with the Rust paired-release exporter. The current Makoto release advertises an empty
set of implemented IVM host profiles. On a stock genesis with active `abi.v1`, require the
validator to identify its missing host profile and the observer to publish zero records.
On a compatible deployment, omitting the refusal flag requires live H2 and H3 receipts,
four independent Kura comparisons and a keyless replay after the validators stop.

## Independent transfer execution

Pass `--issuer-requires-binding none`, `sender` or `both` to install
the asset owner's subject-binding requirement in the registration block.
The Rust workload uses domain-neutral and data-space-neutral bindings for
the selected public accounts. Missing either participant's binding rejects
a funded payment. With both subjects bound, ordinary transfers succeed and
the overdraft still fails. The checkpoint pins the I105 network discriminator
from the disposable network's client configuration. The peer checks each
subject's canonical Ed25519 encoding and Bech32m checksum.

One checked-native `follow-evidence` process stays online throughout the test. It receives certified blocks over P2P and makes its own signed Torii requests with a separate disposable Ed25519 reader. The harness waits for each verified cut, independently obtains Rust originals from all four validators, compares the complete World and the original asset definitions, governance parameters and fee balances, and replays the native capture offline. It also exercises an unregistered reader, reuse without a listener and a historical request after the World cut has advanced.

Four local Rust validators commit a seven-unit transfer, reject a two-instruction
overdraft and apply a fractional batch that exhausts the sender. At every idle
tip from height 2 through height 5, the harness reads both holdings by their exact
asset IDs and fetches the complete certified World snapshot from each validator.
The test uses signed requests to the existing resource-names route and the
disposable genesis reader's ledger-read permission. All four snapshots must
agree byte for byte. The Rust verifier compares their roots with the certified
execution results and selects the baseline schema from its release catalog.

The native peer obtains the block proposals over P2P. The evidence directory
supplies the complete World frames (`HEIGHT.world.nrt`), canonical result-bearing
blocks (`HEIGHT.wire`), both asset definitions (`definition.bare` and `fee-definition.bare`), governed parameters (`parameters.bare`) and opening fee balances (`fee-holdings.json`).
The opening JSON describes the holdings to check. The native verifier compares fee burns, remaining supply, and each selected balance with certified State. Run `check_transfer_state.py --fee-asset-transfers` to use the fee currency for the transfers themselves. The four validators exercise payment, business overdraft, fee failure after near or complete depletion, and a final spend that leaves exactly the fee. A failed burn rolls back the transfers and settles the attempted fee from the original holding.

Run `check_transfer_state.py --delegated-supply` for a separate four-validator direct-grant mint and assigned-role burn. The disposable genesis authorizes the sample issuer to manage roles. At H2 the issuer creates and funds a second account, grants it permission to mint the sample asset into that account and assigns a role allowing it to burn the issuer’s sample holding. The second account signs and pays for a successful mint, a successful burn and an overdrawn burn. Rust charges the last transaction and keeps the pre-burn asset supply and holdings. At each cut an independent Rust decoder reads the authenticated input instruction history from each of the four Kura stores and reconstructs the complete role and direct-permission originals. The native peer acquires historical original blocks from stock Torii, constructs its own candidates and authenticates their exact committed World rows. The delegate seed exists only in the test’s temporary identity directory.


`check_transfer_state.py --fee-asset-supply` assigns the fee asset definition to the funded test client with a transfer in signed genesis. The four Rust validators then process minting, burning, a failed two-instruction batch, a fee failure after an otherwise successful mint and burn, and an exact final burn. The comparison uses the fee from each signed quote and queries the resulting balances and total supply independently.
The harness closes the peer's standard input and clears its command search path
during sync and offline replay.

Build the native peer and the Rust profile and checkpoint exporters as above.
Run the following commands from the Iroha checkout.

```sh
scripts/cargo_fast.sh --stable-local-metadata --incremental -- build --locked -p iroha --example makoto_transfer_state
python3 -B tests/interop/makoto/check_transfer_state.py
```

Use `--capture NEW_DIRECTORY` to retain the public inputs, then `--compare DIRECTORY`
to repeat the checks offline. The comparison checks transaction rollback, absence
of an exhausted holding, both balances after every transaction and each certified
block and result hash. Substituting a complete World from another height, changing
an opening balance or definition, and omitting a committed block must stop the
peer before it prints affected transfer results.

## Live four-to-seven-to-four sync

`check_live_rotation.py` attaches a fresh Makoto observer to the eight-daemon
Rust NPoS qualification. It starts at signed genesis, acquires blocks over
loopback P2P, and retrieves certified boundary evidence from Torii. It compares
all 192 native receipts through height 193 with offline replay and a single
`makoto_peer_checkpoint --receipts 193` verification against the Rust Kura store.
The Rust receipts identify the four original seats, seven seats from height 129,
and four seats again from height 193.

Build the native node, Kagami and both exporters as above. The stock Rust test
also uses its disposable signing broker. Give this run a short, owner-private
directory below a physical, owner- or root-controlled path for its local sockets.

```sh
scripts/cargo_fast.sh --stable-local-metadata --incremental -- build --locked -p irohad \
    --features test-network-disposable-broker --bin iroha3d --bin iroha3d_taira \
    --bin iroha_test_runtime_provider_broker
run_dir=$(mktemp -d "$HOME/mkt-rot.XXXXXX")
TEST_NETWORK_TMP_DIR="$run_dir" IROHA_TEST_NETWORK_KEEP_DIRS=1 IROHA_TEST_REQUIRE_NETWORK=1 \
    IROHA_TEST_SKIP_BUILD=1 TEST_NETWORK_BIN_IROHAD="$PWD/target/debug/iroha3d" \
    TEST_NETWORK_BIN_IROHAD_TAIRA="$PWD/target/debug/iroha3d_taira" \
    TEST_NETWORK_BIN_IROHAD_DISPOSABLE_BROKER="$PWD/target/debug/iroha_test_runtime_provider_broker" \
    scripts/cargo_fast.sh --stable-local-metadata --incremental -- test --locked -p integration_tests \
    --test sumeragi_npos_committee_transition complete_real_xor_committee_rotates_four_to_seven_to_four \
    -- --exact --test-threads=1 --nocapture >"$run_dir/qualification.log" 2>&1 &
qualification_pid=$!
observer_status=0
python3 -B tests/interop/makoto/check_live_rotation.py --network-root "$run_dir" \
    --work "$run_dir/observer" --test-log "$run_dir/qualification.log" || observer_status=$?
wait "$qualification_pid" && test "$observer_status" -eq 0
```

The observer keeps its fresh identity in the private work directory during the
live follow. After success the harness removes the identity and connection
profile, then replays the P2P archive offline. `native-receipts.json` and
`rust-receipts.json` contain the compared public results. The Rust harness owns
validator startup, restarts, and workload.

## Transaction fixtures

From the Iroha checkout, point the runner at a Makoto checkout with a built
Kamotsu and its source libraries. The default checks the asset transfer.
Select a manifest name with `--fixture` or run the full corpus.

```sh
python3 tests/interop/makoto/check_transfer.py --makoto-root ../makoto
python3 tests/interop/makoto/check_transfer.py --makoto-root ../makoto --fixture all
```

The runner stages a temporary package with local Kamotsu dependencies. It runs
the interpreter and a checked native executable. Use `--backend interpreter`
outside the current arm64 macOS native target, or `--kamotsu` to select a build.

Python checks lengths and compares each published binary payload with its
Base64 copy in the [manifest](../../../fixtures/norito_rpc/transaction_fixtures.manifest.json).
The Makoto program independently decodes the signed envelope from Base64.
Its return codes identify the failing check.

| Code | Check |
| --- | --- |
| 1 | Derive the payload schema, open the compact frame, rebuild its header and compare every byte. Reject eight individual byte changes and a spurious padding byte. |
| 2 | Decode the signed envelope and perform the same frame checks with its own schema. |
| 3 | Reproduce the manifest’s hexadecimal `payload_hash` using Iroha’s marked BLAKE2b-256 over the complete payload frame. |
| 4 | Consume all nine field boundaries. Compare creation time, optional lifetime and optional nonce. Reject encoded zero for a present lifetime or nonce. |
| 5 | Parse the envelope boundaries and multisig option. Match the embedded payload byte for byte. Reject a changed payload even after resealing its frame with a valid checksum. |
| 6 | Reproduce the manifest’s `signed_hash` from the compact external-entrypoint encoding. This hashes variant zero and its length-prefixed payload, excluding authorization proofs. |
| 7 | Match the deployment hash against its canonical uppercase network ID and CRC-16. Reject a changed checksum. |
| 20 | In native code, verify the single Ed25519 authority signature over the marked digest of the bare compact payload. |
| 21 | In native code, reject the same signed transaction under a different network pin. |

Full curve verification exceeds the interpreter step budget. The interpreter
runs the other checks as a separate test for each corpus entry. Test numbers follow manifest order starting at zero.
Use a single fixture name to isolate a failure.

Instructions, fee payment, metadata and attachments remain opaque. Supporting
other authority types, reconstructing typed instructions, executing transactions and
certifying the dependency closure remain open.

The nonvoting peer (`../iroha-makoto/bins/iroha3_peer/README.md`) has a separate
network conformance test. Run `python3 -B tests/interop/makoto/check_peer.py`
after building the peer and socket fixture. It compares Makoto's outgoing
requests byte for byte with Rust, verifies the captured certified tip, reopens
the observer store offline, and rejects altered evidence and incomplete rows.


The maximum-payload replay constructs an unsigned, resultless proposal with two signed
transactions, checks its exact 16 MiB wire with the Rust Sumeragi decoder, then generates its signed
availability manifest, a three-signer CommitQC, and 96 full-width RS16 rows in
reverse index order. The checked-native peer must reproduce Rust's block hash
and execution-result commitment. The harness then changes the QC signature and
a row while recomputing their Norito checksums, repeats an original row,
truncates the archive and changes its final body byte. Each case must fail at the
expected verification step before emitting a receipt. Two further independently certified
codewords exercise the original block header checks. One carries a block signature forbidden
in an unsigned Sumeragi proposal. The other links the Iroha header to a different genesis
while its Sumeragi header links to the trusted checkpoint. Makoto rejects both before
emitting a receipt.

```sh
scripts/cargo_fast.sh -- build -p iroha_core --example makoto_full_payload
kamotsu --package ../iroha-makoto/bins/iroha3_peer build
python3 -B tests/interop/makoto/check_full_payload.py
```

The erasure replay picks four of six rows in each of the sixteen stripes,
rotates the selected indices, and interleaves rows from different stripes.
It checks the same Rust receipt, surplus original rows, an insufficient
stripe, altered row and body boundaries, and a deliberately inconsistent
commitment to an omitted parity row. The Rust example authenticates that
last signature table and rejects the reconstructed proposal against it.
The live test acquires H2 and H3 from the stock all-row sender in a single
native connection. It counts each archive's original rows, compares its
receipts with all four Rust validators, and replays after the validators stop.

```sh
python3 -B tests/interop/makoto/check_erased_rows.py full-size
python3 -B tests/interop/makoto/check_erased_rows.py two-heights
```

For cross-source restart, the four-validator harness first commits a block with stock Rust nodes. After those validators shut down, two authenticated Rust test sources reopen their actual Kura certificate and send overlapping, individually subthreshold original rows. The test stops the observer between sources, then repeats while one continuously running observer handles the loss of the first source. Both runs must publish identical bytes. It checks the origins embedded in the published record, reconstruction against all four Rust receipts, offline replay, swapped staged scopes and identities, altered originals, and damaged or removed provenance.

```sh
scripts/cargo_fast.sh --stable-local-metadata --incremental -- build --locked -p iroha_core --example makoto_row_source
python3 -B tests/interop/makoto/check_row_sources.py
python3 -B tests/interop/makoto/check_row_sources.py --wire-bytes 16711680 --timeout 900
```

The interleaved-row test uses the same authenticated Rust source and a four-validator history through H7. It queues an original H7 row during H2 acquisition and an original H2 row during H7 acquisition. Both saved records must match clean transfers byte for byte. A row naming H7 with a conflicting block hash or an altered body must fail before publication.

```sh
python3 -B tests/interop/makoto/check_interleaved_rows.py
```

For the live four-validator harness, the Rust SDK can sign a cohort of transactions
that fills the default 16 MiB block's 16,711,680-byte transaction selection budget.
Each metadata string is at most 256 KiB. The first command measures the exact signed
frames offline. The second obtains fee quotes for the disposable network, submits
the cohort in one Torii batch and prints each transaction hash. The harness aligns the generated client's signed TTL and all four disposable validators' queue retention with the test timeout, up to 24 hours. Iroha uses the shorter of those two durations. Compare the committed
heights and actual proposal bytes in Kura to see how the proposer grouped the batch.

```sh
scripts/cargo_fast.sh -- run -p iroha --example makoto_block_workload -- measure defaults/client.toml
scripts/cargo_fast.sh -- run -p iroha --example makoto_block_workload -- submit /path/to/localnet/client.toml 16711680 2
```

## Committee handoff

The Rust oracle signs the last genesis-epoch block at height 3, then replaces every
BLS key. Three independent histories cover four seats staying at four, growing from
four to seven and shrinking from seven to four. A fourth history follows both size
changes in sequence from a single genesis through height 7. A fifth retains the
four incumbent keys and checks that their height 4 signature matches the certified
response. The native Makoto observer compares both digests at every height for
both archived sync messages and executed block wires. It rejects a truncated final
wire, a height 4 vote from a replaced committee, and a modified result at each
boundary, including retention.
A checkpoint with an operator-supplied second committee must fail before replay.
The Rust fixture uses synthetic execution data and genuine quorum signatures.

```sh
cargo build --locked -p iroha_data_model --features test-fixtures,transparent_api --example makoto_epoch_boundary
kamotsu --package ../iroha-makoto/bins/iroha3_peer build
python3 -B tests/interop/makoto/check_epoch_boundary.py
```

The Torii reader test serves the Rust boundary bundle with both fixed-length
and chunked HTTP framing. It compares every extracted byte against Rust's
original result and checks corrupt, truncated and oversized responses.
For a captured bundle at another height, pass `--height HEIGHT` and provide
`bundle-HEIGHT.nrt` plus the Rust block certificate's original `result_preimage()`
bytes in `boundary.result`.

```sh
cargo run --locked -p iroha_data_model --features test-fixtures,transparent_api --example makoto_epoch_boundary -- /tmp/makoto-retained-epoch retain
python3 -B tests/interop/makoto/check_boundary_bundle.py /tmp/makoto-retained-epoch
```

## Continuous peer operation

Pass `--continuous` to `check_native_peer.py` to restart at a caught-up height, keep the same foreground Makoto process open across an idle interval, submit another transaction to the four validators and check its next journal record against their Kura receipts. The test then stops its own observer process and reopens that journal for offline verification. A wire workload uses the Rust SDK batch generator directly, including for the additional block.

## Certified keyed State row lookup

The focused Torii test runs the checked-native Makoto peer against the stock signed ledger-block and keyed-row routes. A Rust test chain starts with its keyed State profile installed and certifies a Global height-2 execution with three of four BLS validators. The test exports the signed genesis checkpoint, original availability records and executed block. The native peer reopens the selected deployment bundle under the independent schema pin, compares the complete table directory with Rust, and uses it to authenticate a registered account and proven absence separately and in one 32-row batch. It compares the original stock responses and replays them offline from both genesis and a height-2 checkpoint. The negative cases substitute the bundle pin, change the selected schema, replace or truncate the block, swap or truncate the last batch rows, and request duplicate, reversed or excess positions. A failed batch must emit zero receipts.

Run from the Rust workspace on Unix after building the native peer. The [Torii fixture](../../../crates/iroha_torii/src/tests/lib_runtime_handlers/makoto_keyed_cut.rs) creates its temporary reader seed with mode `0600`. Set `MAKOTO_KEYED_PUBLIC_EVIDENCE` to a new directory to retain public evidence.

```sh
MAKOTO_KEYED_PEER_BIN="$PWD/../iroha-makoto/bins/iroha3_peer/target/debug/iroha3_peer" \
scripts/cargo_fast.sh --stable-local-metadata --incremental -- test --locked \
    -p iroha_torii --lib native_makoto_lookup_uses_the_certified_keyed_cut_and_stock_torii \
    -- --ignored --nocapture
```


### Four-validator governance rehearsal

The integration example takes keyed State on four disposable Global validators through one of two authorities. By default it proposes the adoption kernel to Parliament. The founded selection requires a binding Policy Jury decision that the baseline producer cannot supply. In this case the fixture records all four support refusals for the exact proposed change set, verifies that the selection stays unchanged past the effective height and checks cold replay from signed genesis. The positive keyed-row HTTP test above uses a separate chain with the profile already installed.

Only a Parliament schedule permits the fixture to collect support attestations, activate the kernel and propose the keyed profile through the same process. After a governed cutover the fixture saves each validator’s five signed generation artifacts and canonical pointer in `keyed-seat-N/` before submitting a successor transaction. The stopped validator checks that exact copy with its own verification key and resource limits. For each seat, `storage-seat-N.json` must match the independently verified certified tip height and hash. Each `cold-seat-N.json` must reproduce that tip from genesis. The additional `snapshot-seat-N.json` reports must start at a positive keyed height below the tip with `source = snapshot`, `outcome = matched` and `replayed_to` equal to the tip. A successful refusal rehearsal provides no accelerated restoration evidence.

With the third argument `signed-genesis` the fixture founds a new root instead. Its ML-DSA founding key signs [both future change sets](../../../specs/runtime_upgrades.md#founding-a-global-root-with-scheduled-keyed-state) into genesis, which keeps the World baseline at height one and records the two schedules without support. Each of the four fixed ML-DSA validators must report the same two schedules and then sign support for each step. The fixture retains every validator’s runtime view before and after each activation and the same snapshot evidence as above. This establishes snapshot restart of a founded root. It is no Parliament decision and authorizes nothing on an existing network, and `receipt.json` records both facts.

If the exercise cannot establish a common certified tip, the fixture retains available stopped-store diagnostics with an `unverified-` prefix. These files cannot qualify a replay.

Supply a fresh public output directory and the qualification artifact whose digest will be included in the proposal. Only use public data for that artifact. The test network manages the disposable private validator material outside the output directory.

```sh
scripts/cargo_fast.sh --stable-local-metadata --incremental -- run --locked \
    -p integration_tests --example makoto_keyed_governance -- \
    dist/makoto-governed-rehearsal qualification-evidence.bin
```

Append `signed-genesis` to found the keyed root from its own genesis.


The offline rotation comparison also derives later checkpoints with the Makoto peer. It starts with the original genesis trust anchor, verifies archived successor evidence and compares every exported field with the Rust Kura exporter at heights 127, 128, 191 and 192. It checks the original BLS proofs after both committee changes and refuses a mismatched chain label, a missing boundary handoff and an existing destination file. Run `check_late_rotation.py` with the native peer executable, the Rust checkpoint example and the retained four-to-seven-to-four network capture.

## Native confidential proof verification

Run `check_confidential_proofs.py --peer <checked-native-node> --stock-dir <stock-exports> --parameters <vesta-k13.params>` against the public proof material from the Rust PIPA-R exporter. The stock directory contains the original transfer, full-unshield and change-unshield envelopes, compiled keys, public columns and raw proofs. Add `--kaigi-dir <kaigi-exports>` to check authorization and usage against the original degree-12 setup. The driver exercises the normal node command with an empty executable search path. It also alters each proof and repairs both nested Norito checksums before checking cryptographic refusal. Makoto node command (`../iroha-makoto/bins/iroha3_peer/README.md`)

## Retained generic proof records

`check_proof_registry.py` captures the public inputs for a stock generic `VerifyProof` from four disposable Rust validators. `check_proof_receipt.py` then runs the Makoto node from each trusted predecessor checkpoint using an empty executable search path. Add `--from-genesis` to repeat both verdicts from one genesis checkpoint and check that a changed earlier certificate stops the audit. It checks the valid and altered proofs against their actual retained records and repeats the command with the opposite receipt, wrong World, missing registry, incorrect parent, incorrect setup and changed BLS signature. The signature control repairs both Norito frame checksums.

```sh
python3 -B tests/interop/makoto/check_proof_receipt.py \
  --peer /path/to/iroha3_peer --evidence /path/to/public-capture \
  --parameters /path/to/vesta-k13.params
```

## Live Torii block synchronization

`check_live_wire.py` starts four disposable Rust validators and runs the checked-native Makoto node with an empty executable search path. The node signs its own Torii requests using the network's authorized Ed25519 ledger reader. The harness compares the exact persisted block, certified hash and execution result to each Rust Kura, restarts the node on the same archive, and checks its offline replay. It also exercises a damaged aggregate signature, unsigned reads and an unregistered reader.

```sh
python3 -B tests/interop/makoto/check_live_wire.py \
  --binary /path/to/iroha3_peer --capture /path/to/new-capture
```

Pass `--exact-wire-limit` to run the same checks on an NPoS network that commits three consecutive 16,777,216-byte proposals. The harness retains the public trust anchor, original blocks, per-validator Kura results, native receipts and checksums. The reader seed stays in the disposable network's private working directory. Use `--replay` with an existing capture to verify the native binary offline against the retained signed Kura history and all four recorded Rust results.

The Rust historical-block GET charges the native frame bytes needed to authenticate the entire prefix from genesis. Its default 32 MiB source budget can refuse a single block whose own original fits the response limit. `check_stock_wire_endpoint.py` compares each of four signed GETs with independent canonical Kura and records the HTTP status, selected public headers and typed response body for refusals. Run it against the private directory of an active disposable network. `makoto_ledger_block` is its Rust SDK helper. Its `stream CLIENT_TOML PORT FIRST LAST OUTPUT_DIR` command records the same account's canonical blocks through the stock WebSocket subscription.

`check_live_wire_sources.py` follows an existing disposable network from two independent Torii endpoints into separate archives. Pass `--unavailable-first` to put an unavailable loopback origin ahead of the serving validator. Each archive must match its serving validator's exact Kura bytes. The four validators can retain different valid signer subsets for the same decision. The harness checks all four certified histories and compares every original outside the CommitQC and its enclosing checksum. It reopens both archives and rejects unauthorized readers and changed commit signatures. Pass `--through H` and repeat `--full-height H` for the heights at which the stock producer must commit a maximum-size proposal.


To reproduce the full-size signed stream test on a fresh local network, build the Rust fixture tools named by `check_live_wire_sources.py --help`, then run the pinned native observer and stock checkpoint reader.

```sh
python3 tests/interop/makoto/check_live_wire_sources.py --fresh --unavailable-first \
  --binary "$MAKOTO_PEER" --checkpoint "$RUST_CHECKPOINT" --capture /tmp/makoto-full-wire
```

After beacon installation at height 5, both readers must reach the previous height before the workload submits the next transaction. Height 6 calibrates the proposal overhead. Heights 7–9 each carry a 16 MiB proposal and height 10 confirms that delivery continues. The test preserves the verified native wires and public Kura records under the requested capture directory.

Use `--fresh --interrupt-full-frame` to test a disconnect during height 7. The first reader archives heights 2–6 and reopens that archive once Rust has committed the first 16 MiB proposal. A loopback relay forwards the WebSocket upgrade and the first 64 KiB of the binary frame. With the connection held there, the harness checks that the observer is still running and has not published the incomplete block. It then disconnects the relay. The same process must recover height 7 from another validator, follow the next three blocks and reproduce both its live and offline receipts.

## Canonical executed-block synchronization

`check_wire_archive.py` extracts original executed blocks from a retained Rust Kura store, runs the native `replay-wire` command and checks every receipt against two or more independent Rust receipt sets. Pass `--alter-signature HEIGHT` to replace one BLS signature while repairing both Norito checksums. Every preceding receipt must match before the node refuses that block. The rotation capture covers heights 2 through 193. The exact-size capture includes three consecutive 16 MiB proposals and a height-six late checkpoint.

`check_live_rotation.py --ledger-wire` follows the eight-process stock NPoS test over signed Torii block reads using the disposable test network's full-ledger reader. It checks all 192 live receipts and a fresh offline replay against two independent validators. Run it alongside the stock rotation test using the same `--network-root`, `--test-log`, `--work` and `--binary` arguments described above.

## Registered contract time and height

`check_contract_context.py` deploys a signed zero-argument Unit contract and calls it on four disposable Rust validators. It captures the canonical blocks, transaction, registered code, manifest and certified World snapshots. The Rust IVM and Makoto execute the same guest with the block height and the signed transaction’s creation time. `check_contract_context_replay.py` verifies those public originals from genesis and the deployment checkpoint, then changes individual inputs and checks each refusal. The companion stock witnesses deploy a guest for the two account authority handles and another for the chain ID. Use the corresponding witness with `--authority-witness` or `--chain-witness` at capture and `--authority` or `--chain-id` at replay.

```sh
scripts/cargo_fast.sh --stable-local-metadata --incremental -- build --locked -p ivm --example makoto_clock_artifact
scripts/cargo_fast.sh --stable-local-metadata --incremental -- build --locked -p iroha --example makoto_contract_context --example makoto_transfer_state
scripts/cargo_fast.sh --stable-local-metadata --incremental -- build --locked -p iroha_core --example makoto_peer_checkpoint
python3 -B tests/interop/makoto/check_contract_context.py \
  --artifact target/debug/examples/makoto_clock_artifact --sdk target/debug/examples/makoto_contract_context \
  --kagami target/debug/kagami --irohad target/debug/iroha3d --oracle target/debug/examples/makoto_transfer_state \
  --checkpoint target/debug/examples/makoto_peer_checkpoint --binary "$MAKOTO_PEER" --capture /tmp/iroha-contract-context
python3 -B tests/interop/makoto/check_contract_context_replay.py --peer "$MAKOTO_PEER" --evidence /tmp/iroha-contract-context
```
