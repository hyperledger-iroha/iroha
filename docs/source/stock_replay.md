# Stock public replay and wallet verification

This first-release candidate adds a state-dependent Stock adapter to the
native game catalog. It supports free play and equal fungible stakes in
the ledger's fee asset. An independent relayer with a single-key
ML-DSA-65 account can advance a dispute, publish evidence or pay the fee to
settle. No validator secret, roster seat or special settlement permission is
needed to build the proposal. Normal transaction admission still applies.

## How a session becomes replayable

The [profile descriptor](../../crates/iroha_data_model/src/game/stock_profile_v1.txt)
pins the inputs to the native replay rules. The model and JavaScript SDK use
the first 32 bytes of SHA3-384 of that file with Iroha's low marker bit set
in the final byte. Run `python3 scripts/check_stock_replay_profile.py` to
detect drift. Only use `--write` when deliberately reviewing a new release.
A profile identifier is a commitment to code. It cannot establish that a
particular session or payout is valid.

### Entry and exit

For a positive stake, [Open and Join](../../crates/iroha_core/src/smartcontracts/isi/game.rs)
require the globally scoped asset from the original committed root fee
policy and the equal-winners-or-refund payout rule. Each driver signs the
session terms. Before a debit, Join validates the prospective roster, the
separate ML-DSA-65 controllers and gameplay keys, the manifest, the custody
address and the outstanding pool. Stock excludes resources and item wagers.

The exact compiled Stock adapter checks execution against the selected
ledger record. Its generic standalone proof flag stays false. Other
profiles still require qualification before accepting funds. Settlement,
expiry and claims use the original session asset and liability. They do
not repeat the fee-asset entry check. Transaction fees still follow the
active network policy.

A successful transfer during settlement empties the corresponding claim.
A deferred award remains backed in custody. Check the remaining liability
before requesting a separate claim. The wallet approves the full remaining
amount for the original slot owner only.

### Replay rules

The application ID uses the same derivation over the UTF-8 bytes of
`sora-cars/iroha/stock/v1`. The manifest selects one canonical track, two to
eight permanent slots, six ticks per batch and 8,100 ticks at most. The
participant data is a single cosmetic index from zero through five. Each
account and its distinct gameplay key must use ML-DSA-65. An invitation also
uses ML-DSA-65. This profile has no NFT or equipment path.

The first-release Norito type `SignedGameCheckpointV1` ends with the required
`replay` byte vector. Other profiles and native genesis encode an empty
vector. A Stock certificate publishes one control byte per tick per slot,
in chronological order, then ascending slot order. Only the low six bits
are used. Removed slots have zero controls. Each original driver signs the
48-byte digest from [stock_checkpoint_message_v1](../../crates/iroha_data_model/src/game/stock.rs).
It commits the network, manifest, admission, checkpoint and full input prefix.
The validator checks the previous prefix, forced batches, transcript and
integer state before installing a certificate. A certified pending frontier
must be resolved. The forced path remains usable without a new certificate.

At settlement the [adapter](../../crates/iroha_core_privacy/src/execution_proofs/stock.rs)
reads the selected checkpoint controls and retained forced batches from
`world.game_sessions`. It rechecks the selected certificate, genesis,
original admission, anchors and every batch and removal through the accepted
history. Removals at a six-tick boundary count for that boundary. The first
terminal state fixes the result. Later controls and removals remain
authenticated and cannot change that result.

The envelope payload is the four ASCII bytes `SCP1` followed by SHA3-384 of
`sora-cars/iroha/stock/source/v1`, one NUL byte and the exact bare canonical
Norito encoding of the full pre-settlement record. The 52 bytes alone cannot
prove execution. The generic standalone verification entry point refuses
this profile. The native settlement handler recomputes the selected source,
statement and outcome before it can record success or change custody.
Unpaid amounts remain backed by session custody, with remainder units
assigned to winning slots in ascending order. A claim is a separate
transaction.

## Independent wallet workflow

A builder may use the public Torii session text and the
[offline preparation recipe](../../javascript/iroha_js/recipes/stock_relayer.mjs).
That response is candidate data. The wallet must choose its own network,
source, session, fee asset and limits. The JS native bridge takes bounded
canonical archives and returns the replayed outcome and exact awards.
See the [wallet SDK](../../javascript/iroha_js/README.md#stock-settlement)
and the [native wallet](../../crates/iroha_wallet/src/stock.rs).

1. Initialize `SumeragiPqVerifierV1` with the independently authenticated
   signed genesis, NetworkId, chain label, ordered ML-DSA-65 validators with
   proofs of possession and an independent ML-DSA-65 key per validator.
   Authenticate the original genesis result and every successor. A native
   checkpoint cannot initialize this verifier. Each successor needs a
   native commit certificate and exactly `n − f` distinct ML-DSA votes in
   increasing slot order. Match the locally selected height interval,
   State schema and separate Stock witness key assignments.
2. Use `StockTrustV1::prepare` to check the verified tip, current
   committee, locally selected commitment scheme and exact session row.
   The baseline World accumulator requires a complete authenticated
   snapshot. Keyed State uses one membership witness at the bare Norito
   session key in `world.game_sessions`. A mirror cannot choose the scheme. It derives a proposal
   from a terminal race or replays a settled race and checks its receipt,
   original awards and unpaid liability. Both validator and wallet perform
   this step locally.
3. A validator calls `publish_witness(slot, &key)` only on its own executed,
   finalized state. A dedicated ML-DSA-65 key signs a 48-byte digest of the
   native core and result hashes, height, full source and ordered key pairs.
   A request cannot select the signing message. The canonical Norito
   response contains the `SCWR` domain, version 1, digest, slot and signature.
   It can be copied unchanged by any mirror. Limit each read to
   `StockWitnessCollectorV1::MAX_RESPONSE_BYTES` (4,096 bytes).
4. Call `collect_witnesses()` on the wallet's own prepared read. Use
   `accept(&bytes)` for each response. Invalid or repeated responses leave
   the collection unchanged. When `remaining()` is zero, `finish()` selects
   the lowest available slots and verifies exactly `n − f` independent
   signatures in increasing order. The committee has `3f + 1` members with
   `1 ≤ f ≤ 10`. Refresh the tip and recheck freshness on every read.
5. Select the local wallet, revision, operation, session, XOR asset,
   creation time, TTL and exact Nexus fee in a `StockOrderV1`. A claim also
   pins the original owner, slot and full remaining balance. The
   [native wallet signer](../../crates/iroha_wallet/src/stock_signing.rs)
   reconstructs one instruction from replay. `WalletStore::approve_stock`
   requires the exact requested bytes and explicit confirmation of the
   displayed payload digest. It rechecks the selected account, authenticated
   state and lifetime before releasing a signature. The wallet must own
   both callbacks, consume a pending request once and cancel on disconnect.
   The JavaScript wallet uses `settlement_source()` or `claim_source()`
   and independently checks the corresponding transaction and receipt.
6. Retain the approved entrypoint hash and authenticated source. The hash
   identifies the transaction intent and excludes signature bytes. At the
   execution height authenticate the new row and call `verify_settlement`
   or `verify_claim` with the committed transaction. Both verify the
   signature, successful execution and the appropriate state transition.
   An award can remain unpaid after settlement. The claim instruction binds
   session, slot, amount and destination. Its source revision is a local
   freshness check. Other owners may receive payments in the same block.

## Paid browser entry

The current profile is
`0c1ba2b041d8c50f83d5ba02c798f7a4a1d9c198d4c3760b96c98458e9850765`.
Every registered gameplay key must differ from every spending key in the
room, including those belonging to other players. The browser checks
`/v1/games/capabilities` for the Connect frame and session buffer limits
before Open or Join. An eight-player checkpoint with all 8,100 ticks
measured 118,826 bytes in its encrypted sign request. The default frame
cap is 192 KiB. These local limits advertise capacity only.

Each Connect prompt binds exactly one direct operation, the ML-DSA-65
authority, the network, an authority-paid Nexus fee cap, a short lifetime
and empty metadata. Opening a public race pays the fee and registers the
terms. Join deposits the exact approved stake. Before signing Join, the
wallet verifies the witnessed lobby, separate gameplay key fingerprint,
car, admission window, manifest and XOR definition. Start is available
when the room is full or its join deadline has passed with enough
entrants. A cooperative checkpoint must replay the entire history with
every ordered gameplay signature. The wallet independently checks the
successor state at execution. See the [entry verifier](../../crates/iroha_wallet/src/stock_entry.rs)
and [four-peer exchange](../../integration_tests/tests/native_game_sessions/stock/entry.rs).

## Native validator keys

Use an ML-DSA-65 genesis authority and a separate, entirely ML-DSA-65
Global validator roster. See the [Kagami network commands](../../crates/iroha_kagami/README.md).
For a disposable network select `kagami localnet generate --validator-algorithm ml-dsa`.
For independent operators select `kagami node init --validator-algorithm ml-dsa`
at each host and collect the public enrollment files for `kagami network create`.
Make sure the genesis authority key remains separate from the validators
and the funded client. These commands configure native voting. The
execution signers, witness keys and wallet pins still need independent
provisioning.

For direct integration, build the initial Global roster from ML-DSA-65 keys. Generate each proof with `iroha_crypto::consensus_pop_prove`
and pin the canonical sorted keys and their proofs in genesis and the
local validator configuration. Keep separate validator, online transport,
execution-certificate and State-witness keys. The signer uses deterministic
ML-DSA for replay-stable consensus statements, with separate signing
contexts for votes and proofs of possession. Only the allowed consensus
and availability preimages can be signed through this API.

A native certificate contains one 3,309-byte signature per selected signer
in ascending committee order. The verifier checks the signer bitmap,
quorum, suite and exact message for each signature, including each
signer's own high-QC view in a timeout certificate. The hard committee
limit is 31. These wire and resource limits require a coordinated network
start. The wallet rejects a BLS-native prefix even if it has additional
ML-DSA execution votes. The permissioned Global profile used here does
not use an NPoS threshold beacon. Networks using threshold BLS for
randomness require separate work before making the same claim.

The Sumeragi key policy permits `bls_normal` and `ml-dsa` across deployments.
Each running committee selects a single suite. A Stock node uses ML-DSA-65
for both the node identity and the authenticated roster. Build the node and
wallet from the same reviewed sources. The external SCCP V1 certificate
format and the separate atomic private settlement protocol require BLS.
An ML-DSA node withholds the private sidecar store and both sidecar signers.
Neither protocol participates in Stock entry, public replay or payout.

## Sumeragi execution certificates

The [PQ verifier](../../crates/iroha_data_model/src/sumeragi_finality/pq.rs)
uses a SHA3-384 chain over the network, original genesis, native instance,
parent digest, height, consensus header, result preimage, full executed
block and ordered key assignments. Local proof witnesses for the same
native decision can differ. The native verifier checks those independently.
An epoch boundary requires the incumbent quorum to authorize the next
complete assignment. A read at that boundary still checks the incumbent
keys. The next height uses the new keys.

The [validator signer](../../crates/iroha_core/src/sumeragi/finality/pq.rs)
selects the immediate successor from the validator's own durable executed
chain. It matches the local validator identity, independent ML-DSA key and slot and durably
reserves the exact height and digest before releasing a vote. Use
`PqFinalitySignerV1::create` only with a new key and a fresh private
directory. Resume with `open` on the same directory. If a signer loses
the latest state, retire the key. An old filesystem image or two copies
of one key can defeat local anti-equivocation. Protect custody and the
latest durable state independently of the proof publisher.

The [vote archive](sumeragi_pq_archive.md) provides bounded, durable local
publication and replay from replicated vote files. The launcher attaches
`PqFinalityRuntimeV1` through
`irohad::run_with_sumeragi_pq_finality`. Only a validator using authenticated
recovery may select this launcher. The ordinary runtime provider registry
rejects an unrequested publication service. The supervised worker
waits for successful authenticated recovery and checks revocation before
each step. Its custody provider reopens the locked signer and installs a
genesis-only verifier and a local epoch plan. Keep the private key out of
node configuration, archives and transport. The public transport supplies
at most 31 vote frames per poll. Each is bounded at 4,096 bytes. Untrusted
votes cannot supply the block, branch, committee or initial policy.

The worker checks the durable local decision, collects the ordered quorum,
and calls the deployment's publication sink outside the State view. The
sink must acknowledge only durable acceptance and handle identical retries.
Keep every original proof, signed vote frame and authenticated handoff
available for recovery. A restart replays earlier heights from archived
public votes. It can retry the last signing intent but cannot sign an older
one. Expose the original proof, next assignment and exact quorum from a
finalized step to evidence builders. A local vote alone has no finality.
The standalone daemon does not synthesize a key or a mirror when a
deployment launcher has not provided this dependency.

The [portable wallet reader](../../crates/iroha_wallet/src/stock_evidence.rs)
accepts separate canonical Norito `StockFinalityPolicyV1` and `StockEvidenceV1`
frames. Provision the policy locally. Any mirror can carry evidence. The
reader checks the caller's previous height and full digest inside the new
prefix. Persist the new position only after the entire read succeeds.
`verify_receipt` rechecks both the approval and execution proofs, reconstructs
the input/output witnesses from the certified block, and checks the exact
signed entrypoint and the transaction-specific state transition.

## Release limits

Stock consumers require the native ML-DSA decision and execution
certificate. Nodes have to run the dedicated signer against their own State and publish votes and
State witnesses. The verifier does not register validator keys, change
live genesis or start a publication service. Network reset, key rotation,
custody and independent publication need deployment review.

The self-contained wallet transport caps policy at 34 MiB and evidence at
64 MiB. It replays from genesis and refuses oversized prefixes. Long-lived
deployments need incremental authenticated acquisition before reaching this
bound. Publishing a baseline World snapshot requires separate authorization.
A keyed deployment can serve one public session proof without exposing an
arbitrary State selector. Neither a raw game record nor a single Torii
attestation can satisfy the wallet.

The provisional gas charge reserves the full 64,800 slot-ticks and eight
signatures for settlement, even though the envelope payload is small.
A checkpoint pays for its actual replay, signatures and encoded bytes.
Gas fit and execution time need qualification together on target validators.
The [formal coverage notes](stock_replay_formal.md) describe the limits
of model-level checks. Deployment checks include funded custody, direct
awards and deferred withdrawal on four validators, an independent wallet
build, signed native artifacts and a matching application release.

## Local checks

After installing the JavaScript SDK dependencies, run the following from the
Iroha workspace. The last command builds the native test module and a public
fixture in this checkout. It checks the raw session response, the checkpoint
digest, proposal and receipt, then exercises settlement and claim signing
with a disposable fixture key. A second test creates a temporary native
wallet, signs both operations, checks them against successive certified
fixture blocks, then passes the public signatures to the JavaScript SDK
for byte-for-byte comparison. The installed binding and external accounts
remain untouched. `STOCK_REPLAY_TARGET_DIR` and `STOCK_HOST_TARGET_DIR`
optionally select separate Cargo caches for replay and host/wallet builds.

```sh
python3 -B scripts/check_stock_replay_profile.py
cargo test --locked -p iroha_data_model --lib sumeragi_finality::pq
cargo test --locked -p iroha_core --lib sumeragi::finality::pq
cargo test --locked -p iroha_torii --lib game_session_proof
cargo test --locked -p iroha_data_model --lib stock_
cargo test --locked -p iroha_core_privacy --lib execution_proofs::stock::
cargo test --locked -p iroha_core --lib stock_
cargo test --locked -p iroha_wallet --lib stock
node javascript/iroha_js/test/helpers/runStockNativeIntegration.mjs
```

The wallet unit test uses real fixture quorum signatures on synthetic
execution results. The four-validator tests below exercise native execution.

## Four-validator development network

The [Stock network test](../../integration_tests/tests/native_game_sessions/stock.rs)
starts four local validators, registers two drivers and a separate relayer,
and uses distinct ML-DSA-65 gameplay keys. It publishes all 8,100 ticks,
restarts a validator and derives the settlement from its retained session.
All four peers must agree on the signed transaction, successful execution,
relayer fee, exact game record and receipt. Startup skips fail this gate.

Each driver deposits 3 test XOR. In the direct case, the [balance check](../../integration_tests/tests/native_game_sessions/stock/custody.rs)
uses the same certified World as the session read at heights 6 and 7.
It subtracts the five driver fees and one relayer fee from the respective
genesis balances using committed Nexus receipts. It requires 6 XOR in
custody before settlement, the full 6 XOR credited to slot zero afterwards,
zero remaining liability and no remaining reserve asset row. The relayer
pays only the fee. The wallet must report no amount left to claim.

The deferred case starts with incoming transfers to the winner disabled.
Only a fourth account has a narrowly scoped grant to restore receiving.
The award must settle at height 7 with all 6 XOR in custody. Restoring
receiving at height 8 cannot change the award or spend the reserve. A
new fee quote and wallet approval authorize the [relayed claim](../../integration_tests/tests/native_game_sessions/stock/claim.rs)
for all 6 XOR at height 9. The verifier checks the second receipt and
rejects another claim against the empty balance. Each of the four accounts
must reconcile against actual fees.

```sh
VERGEN_GIT_SHA=local-fast-build cargo build --locked -p integration_tests --example stock_pq_validator
export TEST_NETWORK_BIN_IROHAD="${CARGO_TARGET_DIR:-$PWD/target}/debug/examples/stock_pq_validator"
export IROHA_TEST_REQUIRE_NETWORK=1 IROHA_TEST_SERIALIZE_NETWORKS=1 IROHA_TEST_SKIP_BUILD=1
cargo test --locked -p integration_tests --test core_api \
  native_game_sessions::stock_gate::ml_dsa_stock_relayer_ \
  -- --ignored --nocapture --test-threads=1
```

Use a development build without any sealed release marker and an absolute
Cargo target directory. The [test launcher](../../integration_tests/examples/stock_pq_validator.rs)
requires the sample four-validator genesis. Each process generates two
independent random seeds and creates its own durable signing record.
The [enrollment code](../../integration_tests/examples/stock_pq_validator/keys.rs)
publishes only the two public keys to the harness. An existing enrollment
requires the original validator, network, seeds and signing record.
Never install this development launcher on a deployed network.

Each daemon runs its own supervised publisher and durable signer. The peers
exchange votes through separate local directories. At every successor the
test verifies all four archives against the native block streams, including
the publisher's own slot in each quorum. The wallet consumes the quorum from
the validator selected for restart. Removing the service or its signing
state prevents the test from passing.

Each daemon also creates a separate random [Stock witness key](../../integration_tests/examples/stock_pq_validator/witness.rs)
and retains it across restart. The harness pins only the public keys in
native validator order. An observer with `CanReadCertifiedOriginals` obtains
three challenged World cuts, one per witness. Each process checks its own
archive from genesis, checks its own signature in each decision, verifies
the requested row and replays the race before signing. Private local files
carry the test requests. The wallet verifies all three replies.

The desktop variant runs from the sibling wallet checkout. See
`iroha-demo-javascript/docs/stock-finality.md` for its exact command.
The desktop generates its own relayer key. A [separate quote signature](../../integration_tests/tests/native_game_sessions/stock/quote.rs)
authorizes a first loopback Torii fee request for the proposal. After
consent the wallet authenticates its own fresh request. It compares the
transaction rebuilt with the returned intent against the original reviewed
bytes. Both readers check execution of the signed transaction.

For a deferred award the desktop repeats the flow with a separate pairing,
fresh quotes and another approval. Only the original owner's full amount is
eligible. The harness checks the wallet's persisted position through both
operations. Challenge reads run concurrently across witnesses. Stale
approval evidence still fails the wallet's 60-second check. A previously
submitted transaction can be checked against archival execution evidence.

The native committee is permissioned. Settlement
submission is open to a nonparticipant who can pay fees. Drivers and the
wallet have no permission to query certified originals. All processes
share one local OS user. The harness uses disposable balances and scripted
consent. Production custody and public mirror availability need separate
checks.

### Funded native ML-DSA-65 checks on 14 December 2026

Each of two local networks used a separate ML-DSA-65 genesis authority
and four native ML-DSA-65 validators. Each validator had its own
execution archive and a separate Stock witness key. The gate restarted
a peer after the terminal checkpoint at height 6. Recovery reads the
original signed availability table, including its 3,309-byte signatures,
and verifies the original scheduled author.
All four validators agreed at the same authenticated height.

| Rust wallet test | Result | Signed transaction |
| --- | --- | --- |
| Direct settlement, height 7 | Slot zero received the full 6 test XOR and custody cleared | `e36c1b21975ca27919a7aa8e10e4209f7828eaa5ad97bdf6e1b5e7b36b274a43` |
| Deferred settlement, height 7 | Slot zero could not receive funds. All 6 test XOR remained in custody | `ebcff8c3570de3ad801486fc1483642c6dc50b695181022c6fed5e684ee23959` |
| Separate claim, height 9 | The original owner received all 6 test XOR and outstanding liability cleared | `a017ac750f4f051af48af27e3a7983f041af136ba91d5bc4dca0dba94e83fc35` |

The two tests took 97.15 and 116.03 seconds in an unoptimized local
build. These timings include network startup and shutdown. They cannot
establish a block execution price or a production throughput guarantee.

Three separate desktop wallet runs used the same four-peer configuration
and a dedicated ML-DSA-65 genesis signer. The game discovered the open
session through Torii. With `STOCK_WALLET_CARS=1` the desktop test sets
`STOCK_TEST_BROWSER_POST=1` for the Rust observer. Chromium and the wallet
used the local Torii Connect relay. Only Chromium posted the four approved
transactions. Rust compared each signed transaction byte for byte and
waited for its local application before checking the finality proof.
An independent relayer settled the pool. Two more runs checked direct
and deferred delivery through wallet receipts after restart. All three
runs used scripted consent and a local evidence exchange.

### Earlier funded results on 14 December 2026 (BLS-native test networks)

All four independent networks used replay profile
`a171df9ab8d15a753041f16f5cdb0865176eb4065718c69b15b0e824bb92b5a9`.
Each passed the mandatory restart and the reader checks above. Slot zero
received the full 6 test XOR at height 7 for direct delivery and at
height 9 for deferred delivery. In both deferred runs the authenticated
balance in custody stayed at 6 through heights 7 and 8. All four runs
ended with zero outstanding liability.

| Wallet | Delivery | Seconds | Settlement transaction at height 7 | Claim transaction at height 9 |
| --- | --- | ---: | --- | --- |
| Rust | Direct | 89.66 | `0da06b2b5a8014b20671d9cad6215591ec67a55471e0da2d3cd4c5a9c653d54b` | None needed |
| Rust | Deferred | 137.25 | `e7575ee518d90161fcac84ea85ae4f9632cac9cf56ab06439ac73a3a90b9ea35` | `0a687e76347830d6cc7f75410197e1f419088330e09fc0acd91341f906a14747` |
| Desktop | Direct | 158.71 | `edf824eb6081e725b95469c843ce4104ce96f65d030cbdee6762b861dc1fb239` | None needed |
| Desktop | Deferred | 134.30 | `19d47a667bc02e239a25685f82e5fcf6d37601bfac1293e254b32a9cada1c05f` | `f8e9b33ec6c4c05caa2ba7bb4abeb694ec0d220d7d9742327b9dcf95f7aff66b` |

| Authenticated evidence | Value |
| --- | --- |
| Rust direct replay receipt | `ffe00b1338cd8b6f979dfdb97fcc20e4b1f6902efeedff5ed3f9c09486a2854b` |
| Rust deferred replay receipt | `5e8b90d2cd94d22fc5c9ac0572bbd409f57fcc84dfdaa9b6ee207fb138081e05` |
| Rust claim lineage at height 9 | `dd22763158093197002e6e6785afc306d53143e41406031cb55b760c36f069db2be2c5f11e8b9e336e90df1513a00ce4` |
| Desktop direct lineage at height 7 | `9153051bba6ae97b7963642ce84b3180c07abc4fd87fd70e661646ead405285ad6c218095f3fceac38b63c2da0f70bd5` |
| Desktop deferred lineage at height 7 | `e6b5dfad2ffcca4b205b1fa58fffc2e9c6ef7fc0a1abab0ec742f82f1463c8ae86beeafed8f47f3687c90527d0093f66` |
| Desktop claim lineage at height 9 | `0797890877ae315ed8a8196d7b05acf43e16a3a93e1ba592bb10713e84e3ff0cee248ff17749bacbad54b16875665282` |

Earlier runs under heavy host load timed out during state acquisition or
rejected stale evidence before signing. The final runs overlapped the
independent challenge reads and retained the wallet's freshness checks.
These elapsed times include setup and shutdown on shared hardware.

### Earlier zero-stake runs on 14 December 2026

The Rust wallet run finished in 113.90 seconds. Four daemon processes
independently published ML-DSA-65 quorums at each height from 2 through 7.
After the fourth peer restarted at height 6 it reopened both its durable
signing intent and its separate Stock witness key. It contributed to both
quorums. Three validators authenticated the session on every wallet read.
The portable receipt verifier reproduced the ledger verifier's final
session and position.

| Rust wallet evidence | Value |
| --- | --- |
| Height 6 post-state root | `b77a8f0d1a662e3dd79a029b953efbb454f0ad700117971d156cf5bf5476e5f1` |
| Height 7 post-state root | `1eec5cf168dd16bbcac84fcd3d60c58bc309614b84f0f9639da8ede7aa461c3b` |
| Transaction | `92cfdddc3aca7fd1575eb89238fda81585834cef811733f20c00e64c1976dfb5` |
| Execution verification receipt | `a1f0d5c2b6c3104ea54ae06c016f1113a7d5ad9d38894f350d0e1864f382ef85` |

The desktop run finished in 123.92 seconds on a separate test network.
The wallet derived a fresh relayer key from a disposable 24-word phrase.
It reopened its vault for pairing, a second independent Torii quote and
the settlement signature. An in-memory provider simulated OS key storage.
The browser SDK and desktop wallet paired over ML-KEM and exchanged
encrypted Connect frames through an in-memory socket. Rust and the
browser assembled identical signed transaction bytes. The wallet checked
execution after session close and refused a second use of the receipt
ticket. Consent and mirror responses were supplied by the test. The
graphical prompt, public relay and funded withdrawal were outside this run.

| Desktop wallet evidence | Value |
| --- | --- |
| Height 7 transaction | `eec8b816dd9237faa43eb711a47317d4e2f7f1b779933c38e93ec9ab634beefd` |
| Height 7 SHA3-384 lineage digest | `4b2c06f4d26577e81a10303bc6ca252acc8428927221a7c0f65bd230e39b73319387518de6c73c7ef1cbad390c103c4e` |

### Local result on 13 December 2026

This earlier run predates the PQ co-signature and wallet gate. The debug build completed the four-peer test in 102.90 seconds, including
startup, restart and shutdown. At height 6 all peers retained revision 5
and the same authenticated state root across restart. At height 7 the
nonparticipant's ML-DSA-65 transaction paid a nonzero fee and all peers
reported revision 6 as settled. The dispute root stayed unchanged.

| Evidence from this run | Value |
| --- | --- |
| Replay profile | `5db1cf7c1bb70fa919f9da7afaabe6a8a48d0d2dbf960d7500179a326fd8491b` |
| Height 6 post-state root | `758d1df9b8998a5b2370bcb132e691cb77ad6893c396662f2b9b1afb6fee1121` |
| Height 7 post-state root | `325baa0caa45421e0321fd1767eeaad69219b954a9f253b8a6cc6e12b678c1f7` |
| Transaction | `b0f5713aca310a891011babe464370cff15d83db1c68eea1ea14231447286e5f` |
| Execution verification receipt | `921ab140a1b60b1ea6f111c0e17c13430d4e33e816ee0bf76b8e236f12dde1d5` |

These values identify one disposable network. Fresh genesis and transaction
times change the observed hashes. The test compares the authenticated
results across peers within each run.
