# Sumeragi PQ vote archive

The file adapter in `iroha_core::sumeragi::finality::pq::archive` lets a
validator publish ML-DSA-65 votes and independently replayable Global
decisions. Any party can copy the public artifacts, assemble evidence or
verify a prefix. Only a validator occupying the authenticated native and
post-quantum slot can contribute its vote.

The native Sumeragi certificate and a second exact ML-DSA-65 quorum are both
required. On a native ML-DSA-65 committee the verifier also requires an
ML-DSA-65 authority on the signed genesis block and its transactions.
The strict Stock policy requires this native suite throughout the prefix.
Strict Stock enrollment checks the mode selected by signed genesis. A fixed
permissioned committee needs no election beacon. On Global NPoS the
[dedicated PQ genesis policy](sumeragi_pq_beacon.md#signed-pq-beacon-protocol)
requires independent reconstruction at each election. A threshold BLS
schedule fails strict enrollment even with ML-DSA-65 votes. The general
execution archive still supports supplemental votes on other schedules.
The explicitly enrolled Taira testnet retains its historical trust profile.

On a PQ epoch, both the authenticated freeze at B−2 and the original
opening at B−1 are required in the archive. Each `beacon-{height:020}.norito`
is a bounded public frame. Only publish a frame once its native decision
matches. A missing frame pauses voting. The voter independently checks
the full evidence before signing. The archived decision and Stock history
page carry that evidence for independent replay, including after restart.
Neither a candidate file nor a mirror is a source of finality.

The validator selects the next execution from local State and
durable Kura. Every vote binds the executed decision, genesis, preceding
authenticated digest, current ordered assignments and any successor
assignment. A mirror can delay progress by withholding votes. It cannot
select the execution, authorize a key transition or supply a trusted tip.

## Launch a native ML-DSA-65 validator

Build `cargo build --locked --release -p irohad --bin iroha3d_pq` using
the normal release process. Run all commands for a validator from the same
owner-controlled working directory on durable local storage. Use a different
directory and operating-system account for each validator. The daemon uses
the standard Iroha configuration and provider policy. This external launcher
cannot host Inrou V1.

### Optional binaries in a standalone release image

The [image builder](../../scripts/build_release_image.sh) accepts the two
Stock binaries via `--binaries`. Supply the complete inventory alongside
the usual reviewed release inputs. A minimal selection including both is

```text
--binaries "iroha3d sorafs_external_software_signer iroha3d_pq iroha-stock"
```

The prebuilt directory and its authenticated provenance must match that
inventory exactly. Map `iroha3d_pq` to `irohad` and `iroha-stock` to
`iroha_cli`. The default inventory and aggregate release pipeline omit both.
The image starts `iroha3d` by default. Select `iroha3d_pq` or `iroha-stock`
explicitly as the container command.

The container runs as UID and GID 1001. The default working directory
`/opt/iroha` belongs to root. Mount a dedicated durable directory owned
by that container user and set `--workdir` to the mount point for enrollment,
session selection and every validator restart. For example, use
`--mount "type=bind,src=$VALIDATOR_HOME,dst=/validator" --workdir /validator`.
Persist Kura and snapshots separately and use an absolute configuration
path. Give a public publisher only the public exports and its own output
storage. Never mount validator custody in that container.

### Enroll once, offline

First verify the signed Global genesis, its network ID, the genesis authority
public key, and this validator's native public key independently. Use separate
ML-DSA-65 keys for the authority, each validator, each execution signer and
each Stock witness. The following example reserves three independent input
directories for the other validators in a four-member committee. Supply
public literals only, never a private key or seed.

```sh
iroha3d_pq enroll --network-id "$NETWORK_ID" \
  --genesis-authority "$GENESIS_AUTHORITY_PUBLIC_KEY" \
  --validator "$NATIVE_VALIDATOR_PUBLIC_KEY" --replicas 3 --retain-public-stock
```

Enrollment exclusively creates `pq-finality/`. It draws fresh entropy from
the operating system and stores the seed, local pins and initial durable
signing record under `pq-finality/custody/`. Protect this entire directory
from copying and rollback. An interrupted enrollment may leave a partial
directory. Never reuse a key from a partial installation, clone the key, or
reset an existing intent. Startup only opens an existing record.

Copy just `pq-finality/export/enrollment.norito` to the offline
`iroha-stock policy` builder. It contains the canonical Norito pair `(PublicKey, PublicKey)` in
native validator and execution signer order. Authenticate each pair out of
band with its operator before pinning it. This file carries no signature.
Stock witness keys are enrolled separately.

### Install operator pins and run

Install `pq-finality/pins.norito` privately on every validator. It is the
canonical Norito tuple `(Vec<u8>, NetworkId, String, Vec<PublicKey>)` of
the original signed genesis wire frame, network ID, exact chain label and
execution keys in signed validator order. Before a handoff, provision
`pq-finality/transitions.norito` as a canonical
`BTreeMap<u64, Vec<(PublicKey, PublicKey)>>`. The height is the last
incumbent height B. Each pair identifies one successor's native and
execution keys in consensus order. Authenticate each pair independently.
Keep the original pins and all historical approvals. The limit is 64 entries.

On a signed PQ epoch a running publisher reads the same owner-only file
after verifying the B−1 pulse. If B changes any native seat it waits for
the exact ordered assignment before reserving a vote. Append only the
entry for that boundary using an atomic owner-only replacement. A running
publisher rejects amendments, deletions and additional heights. Install
the historical plan and the incoming assignment before starting a new
operator. Keep its original evidence and signer record through restart.

If the certificate retains every native seat in order, the publisher keeps
the current execution keys. It ignores a conditional plan for a different
roster, including after cancellation. An explicit execution-only rotation
must name those same native identities in order. The full execution vector
remains in the signed decision and wallet history. A mirror cannot approve
a replacement. Allow at least three distinct replica directories for a
four-seat turnover so retiring and incoming observers can recover quorum.

On a signed PQ epoch the [beacon worker](sumeragi_pq_beacon.md#native-execution-and-replay)
collects encrypted deliveries over native peer connections and writes
verified public proposals to `pq-finality/beacon-inbox/`. Keep
`pq-finality/beacon-custody/` private and back up its original keys and
delivery records together under single-writer protection. Only the
native receipt selects a frame for `pq-finality/beacon-committed/`.
The execution voter reads the bound archive first, then its own committed
copy, and verifies the frame again. The inbox and committed evidence
directories contain no private rows, dealer keys or signing credentials. Do not give remote senders
write access to either directory.

Replicate each peer's public `vote-*.norito` files into one distinct local
directory `pq-finality/replicas/0/`, `pq-finality/replicas/1/`, and so on.
Copy complete bounded files atomically as the local owner. Keep directories
owner-only (0700) and private inputs owner-only (0600). Give remote peers
no write access to the validator. Replication is a deployment responsibility.
Provision 2 to 31 directories with enough distinct peers to reach quorum
throughout the plan, including epochs where this key can only observe. Allow
for unavailable peers and growth when choosing this count.

```sh
iroha3d_pq --config ./config.toml --check-config
iroha3d_pq --config ./config.toml
```

The offline configuration check covers the native daemon. On actual startup,
the supervisor waits for authenticated recovery, joins the original local
height-one result to the recovered State tip and durable Kura, and releases
the State view before commissioning. The launcher verifies that proof
against the independent pins, verifies the validator and signing identity,
then publishes `pq-finality/export/genesis-proof.norito` as a canonical
`SumeragiFinalityProof`. Restart requires an existing proof file to match
the recovered proof exactly. Successor files appear under
`pq-finality/export/archive/`. A height-one proof on its own grants no
settlement authority.

### Taira NPoS migration only

The separate Taira policy preserves the original signed genesis and BLS
history. It accepts only network
`hash:4978D0BD15FC32B834672B27BBD8A03653B1DF060A1EEE7E9374D29AF3886D91#6774`
and chain `fc56984b-2be7-431d-840e-21514d1883f0`. NPoS continues to use its
threshold BLS beacon. The chain must first certify the native voting
upgrade. Commissioning the publisher cannot trigger that upgrade.

#### Recovery prerequisites

This is a **recovery path for an already adopted ledger**. F is the
ratified foundation checkpoint. A is the last block with the predecessor
encoding. H is the final BLS voting height. The three satisfy
`2 ≤ F < A < H`. The operator needs all of the following.

- The original authority, chain ID and genesis header hash in the node
  configuration, with no replacement `genesis.file`. Select Strict Kura
  startup and enable authenticated snapshot restoration. Configure both the
  exact height and block hash of F in `snapshot.upgrade_checkpoint`. Keep
  this anchor unchanged across the encoding and voting transitions.
- An intact Kura store with the full original frames through A and the
  current-format certified blocks after A. Supply a signed current-format
  keyed State snapshot at S greater than A, containing the matching
  ratified adoption anchor at F. Kura must retain the certified successor S+1.
  The earliest possible recovery requires **two already certified
  current-format blocks at A+1 and A+2**, plus the A+1 snapshot.
- The bounded offline proof files at every height 1 through A on each
  restoring node. Keep every full current body above A in its original format.
- A separately commissioned canonical `TairaEncodingBoundaryV1` at
  `pq-finality/taira-encoding.norito`, outside `pq-finality/taira-history/`.
  It binds the network and F to both block hashes and execution results
  at A and A+1. A missing file, a substituted anchor or an incomplete
  export stops recovery. Neither the directory length nor H selects A.

To prepare the pin offline, [export the predecessor proofs](stock_replay.md#check-the-original-taira-archive)
through A. Place the unchanged full proof for A+1 in a different directory
under its decimal height followed by `.norito`. Obtain all heights, block
hashes and execution results independently from the reviewed transition.
The output must be a new file outside live storage.

```sh
cargo run --locked -p iroha_adoption_import --bin taira-verify-history -- \
  "$ARCHIVE_DIR" "$A" "$A_BLOCK_HEX" "$A_RESULT_HEX" \
  --encoding-boundary "$F" "$F_BLOCK_HEX" "$CURRENT_DIR" \
  "$FIRST_CURRENT_BLOCK_HEX" "$FIRST_CURRENT_RESULT_HEX" "$NEW_PIN_FILE"
```

The tool verifies the prefix through A and the first current successor
before writing the pin. Its printed World root still refers to A−1.
Verify the signed snapshot and published root at S independently.

The Strict audit compares genesis byte for byte with the original store. At each
later predecessor height it compares the signed proposal and executed bytes,
header, result preimage and availability to the original frame. It checks
the independently exported QC against the authenticated committee, then
restoration verifies the complete prefix, committee history, current tip,
predecessor and successor. The cold State reconstruction must reproduce the
root certified by S+1. A missing source, a different boundary, a substitute
snapshot or an attempt to replay from height one stops recovery.

The Strict scan checks A+1 under the successor committee certified at A.
Only a complete scan makes the archived decision at A available for
parent-service verification. When S = A+1, that decision supplies the
predecessor links, beacon and schedule for the current parent. Later
parents use two current receipts. The executor checks the original signed
instance against the commissioned foundation and journal, including the
local genesis and A frame hashes. Different validators may retain different
valid witnesses. A validator compares its frames to its own audited bytes.

When the Core restart window crosses A, the node reads the original
consensus headers in descending order from the audited decision at A.
Each step checks both parent identities and the certified result. Core
receives the full ascending window. Only the certified schedule at A
selects the first current height. Archived headers grant no payload custody.

Retain each validator’s original per-height `native-contexts` files alongside
its Kura frames. Lane and SCCP recovery compare these projections to the
ordered writes and lane state committed by the original decisions. Each
validator must supply its own preimages. The public proofs alone cannot
reconstruct them.

The archived SCCP path accepts only a prefix with no direct
`SubmitSccpForgeryEvidenceV1` instruction. It checks every original Network
position, including rejected inputs, against the authenticated execution
image. A submission, sealed input or unknown dispatch shape stops recovery.
The original signed NPoS policy supplies the penalty delay. Restoration
checks every committed SCCP delta, including the liability clock, generation
records, offences and maximum, and compares both State cuts. Current
transactions retain the full submission and penalty checks. If the archive
contains a submission, preserve all records and stop before cutover.

For an archived SCCP generation, each populated member must match the
original lane, controller bytes and validator key from the four signed
genesis registrations. Recovery verifies the original write before mapping
the controller to its account commitment. It preserves unresolved members,
key order and activation heights. The resulting row must pass the current
generation checks. Any other roster or account representation stops the
import. Verify the original generation preimages on all four restored
copies before adopting the transition.

Before publishing a restored snapshot the node reopens S and S+1 and
verifies the successor's quorum, availability and parent State root.
The final replay audit checks two current receipts above A and rebuilds
the complete keyed State. Neither check decodes archived transactions as
current transactions.

The first current-format certificates and snapshot need a separately
qualified transition. This code cannot produce them from a predecessor
store alone. Historical transactions remain opaque to current transaction
queries. Existing restrictions on isolated FASTPQ replay below the
history boundary still apply.

#### Check the handoff and the four restored stores

Keep the [original signed ledger and NPoS elections](../../specs/account_id_commitment.md#92-owner-decision-and-taira).
Reconstruct the [source receipt table](../../crates/iroha_adoption_import/src/retained_history.rs)
from the complete authenticated archive through A. Independently select the
predecessor height, block hash and certified execution result. Use a new
output file in a private directory.

```sh
cargo run --locked -p iroha_adoption_import --bin taira-verify-history -- \
  --export-receipts "$ARCHIVE_DIR" "$A" "$A_BLOCK_HEX" "$A_RESULT_HEX" "$RECEIPTS_TSV"
```

This includes rejections and anonymous ballots. It checks original input
and output commitments without executing retired actions. Independently
restore each validator's own isolated copy with the authenticated snapshot
at A+1 and a certified successor. Keep the original Kura frames and
commissioned `pq-finality/` directory on each copy. Use absolute paths to
the reviewed launcher and copied configuration. Verify the configured
store paths before replay. Set `RESTORED_DIR` to an absolute path without
symlink components. Choose a new directory in an existing private parent
outside the copy and configuration directory.

```sh
(cd "$VALIDATOR_COPY" && "$IROHA3D_TAIRA" --config "$CONFIG" --check-replay \
  --export-taira-history "$RESTORED_DIR")
cargo run --locked -p iroha_adoption_import --bin taira-verify-history -- \
  --migration "$ARCHIVE_DIR" "$A" "$A_BLOCK_HEX" "$A_RESULT_HEX" "$RECEIPTS_TSV" \
  readback-history "$RESTORED_DIR" "$INPUTS_DIR/history-readback.norito"
```

Allow room for a full copy of the archived frames. On failure, use the
reported private stage and destination paths to reconcile interrupted
output before retrying. Never remove an `INCOMPLETE` marker by hand or
consume a failed export. Keep the source stores intact.

Run the importer only after successful replay. It checks the independently
restored external transaction index through A in `membership.norito` and
projects receipts from `1.wire` through `A.wire`, the original Kura frames
read from that validator's copy. Each execution must match the corresponding
authenticated proof. The importer checks both tables against the source
before publishing the readback. Preserve each validator's report, inputs and
collection record separately. A matching image alone cannot prove custody
of a validator store or authorize installation.

The handoff also requires full current proofs A+1 and A+2 in a separate
directory. In an owner-private input directory supply these canonical Norito files.

| File | Independent source |
| --- | --- |
| `history-readback.norito` | Both restored tables scanned with `RetainedHistory::from_target` and exported with `to_bytes`. The output of `stage-history` only checks staging. |
| `migration-evidence.norito` | Locally reproduced [`TairaMigrationEvidenceV1`](../../crates/iroha_data_model/src/sumeragi_finality/taira_history/migration.rs), including reconciled obligations, snapshot digests, reviewed release and authorization. |
| `migration-certificate.norito` | The four finalizing validators’ signatures over the same plan in `TairaMigrationCertificateV1`. |
| `taira-encoding.norito` | The independently checked encoding pin above. |

Each validator first checks its local evidence and readback without a
certificate. Obtain independent, distinct lowercase SHA-256 pins of the exact
canonical `migration-evidence.norito` and `taira-encoding.norito` files.
Keep output paths outside all input directories. Each new directory must
have an existing owner-private parent. Run these two steps separately.

```sh
cargo run --locked -p iroha_adoption_import --bin taira-verify-history -- \
  --migration "$ARCHIVE_DIR" "$A" "$A_BLOCK_HEX" "$A_RESULT_HEX" "$RECEIPTS_TSV" \
  export-plan "$CURRENT_DIR" "$INPUTS_DIR" "$EVIDENCE_SHA256" "$ENCODING_SHA256" "$NEW_PLAN_DIR"
```

Compare the exported canonical `plan.norito` and the exact domain-separated
`signing.bin` bytes across all four validators. Each validator's separately
authorized signing service uses its locally reproduced `signing.bin`.
Collect only canonical Norito `iroha_crypto::Signature` frames in a private
directory, named `signature-1.norito` through `signature-4.norito` in the
order of the committee that finalized A.

```sh
cargo run --locked -p iroha_adoption_import --bin taira-verify-history -- \
  --migration "$ARCHIVE_DIR" "$A" "$A_BLOCK_HEX" "$A_RESULT_HEX" "$RECEIPTS_TSV" \
  assemble-certificate "$CURRENT_DIR" "$INPUTS_DIR" "$EVIDENCE_SHA256" "$ENCODING_SHA256" \
  "$SIGNATURES_DIR" "$NEW_CERT_DIR"
```

Assembly reconstructs the plan from the same authenticated inputs and
rechecks the complete handoff before publishing `migration-certificate.norito`.
Neither command reads signing keys, signs, installs state or creates the
two required native decisions. Verify the resulting certificate with a
complete input directory containing the four listed files.

```sh
cargo run --locked -p iroha_adoption_import --bin taira-verify-history -- \
  --migration "$ARCHIVE_DIR" "$A" "$A_BLOCK_HEX" "$A_RESULT_HEX" "$RECEIPTS_TSV" \
  verify-handoff "$CURRENT_DIR" "$INPUTS_DIR"
```

This checks the receipt projection through A, all four history commitments,
the certificate, both current decisions and the published roots they bind.
The operator must separately authenticate the evidence and establish readback
provenance. This command neither creates the transition nor installs a pin.

Afterward, replay an isolated copy of each stopped validator's store using
the same reviewed executable on all four copies. Run from each copy's private
working directory. Startup opens `pq-finality/taira-encoding.norito` and
`pq-finality/taira-history/` relative to that directory. Check that the
configuration points to the copied Kura and snapshot paths. Keep the live
stores offline from this process.

The packaged Taira launcher runs this check without its inherited signer
descriptors. Use absolute paths for the executable and copied configuration.

```sh
(cd "$VALIDATOR_COPY" && "$IROHA3D_TAIRA" --config "$CONFIG" --check-replay)
```

The standard `iroha3d` launcher also supports this offline check. Retain the
final JSON line unchanged only after a successful exit. Compare the four
files offline.

```sh
python3 -B scripts/check_taira_replay.py --pins "$PINS" "$R1" "$R2" "$R3" "$R4"
```

The trusted JSON object in `$PINS` must contain `source_revision` (40 lowercase
hex digits), `build_fingerprint`, `last_archived`, `archived_block_hash`,
`tip_height`, `tip_hash`, `tip_result`, `selection_id`, `active_execution_policy_hash`
and `validators`. Heights are integers. Digests use 64 lowercase hex digits.
Use independently reviewed build, boundary and certified tip values.
Each of the four validator objects binds the commissioned `node_id`,
`node_fingerprint` and `node_config_fingerprint` to the `report_sha256` recorded
at collection, including the line terminator. Authenticate these records
separately from the submitted reports.

The [comparison](../../scripts/check_taira_replay.py) allows different snapshot
heights S with A < S < tip. It requires the original foundation at 5,527,
matching policy, build, selection, suffix inventory and certified tip.
It checks the signed origin configuration fingerprint and recomputes the
build fingerprint from the version and source revision. This fingerprint
does not identify the platform, compiled features or executable bytes.
SoraFS observations must agree when available. They grant no activation authority.
Agreement cannot prove independent custody of the four stores, replace the
governed migration or establish live readiness.

#### Publisher commissioning

Use `iroha3d_pq enroll-taira` with the enrollment arguments above, supplying
the original genesis authority and this node's new ML-DSA-65 validator key.
Authenticate each execution and witness enrollment independently. Verify
the final BLS height H, the certified result at H and the ordered H+1
validator roster against the original chain. Supply these to
`iroha-stock taira-policy --encoding-boundary /path/to/taira-encoding.norito`.
Use the independently authenticated encoding pins already installed as
`pq-finality/taira-encoding.norito`. The wallet policy includes the same
foundation checkpoint, the last archived block A and the first current
block A+1 with their respective results. Install the generated
`taira-pins.norito` under `pq-finality/`. This canonical Norito tuple
contains the complete canonical
genesis `SumeragiFinalityProof` bytes, network ID, chain string, H as a u64, result as 32
bytes, ordered execution keys and ordered (native, witness) key pairs.
Mixed enrollment and pin profiles fail closed. The Taira migration uses
a static `transitions.norito` of type `BTreeMap<u64, Vec<PublicKey>>`
with execution keys at heights strictly above H. Live PQ assignments
apply only to native Global deployments.

Stage canonical proofs from 1 through A in the private directory
`pq-finality/taira-history/`, one decimal height per file, beginning with
`1.norito` and `2.norito`. The first file must match the pinned genesis proof
exactly. The offline adoption exporter must preserve the original signed
proposal and executed bytes, and encode the same QC in the current format.
The daemon performs no legacy format conversion and never fills gaps from
replicas. Keep the staged files for restart. Staging preserves Kura's
original ledger bytes. Only the separately exported proofs use the
current QC framing.

Native recovery must already have succeeded with the original State and
durable Kura hash journal. The publisher verifies every archived header
against both local indexes and verifies the contiguous native decisions.
Starting at A+1 the publisher requires current-format executed blocks
authenticated by the local execution tip. A+1 may precede H. Staging proofs alone cannot
bootstrap the node, restore ledger balances or certify the voting upgrade.

The daemon exports heights 2 through H as canonical
`SumeragiFinalityProof` files such as `native-00000000000000000002.norito`
without signing, voting or polling mirrors. Start the reader with
`SumeragiPqVerifierV1::new_taira_archive` and `verify_genesis`. Use
`PqArchivedDecisionV1::read_taira_native` followed by `verify_taira_archive_step`
for heights 2 through A. For heights A+1 through H, pass the complete
current proof to `verify` with no new keys and an empty vote list.
A historical proof cannot authorize a race or payment. At H the authenticated successor roster
must exactly match the enrolled seat order. Starting at H+1, each decision
requires both native and execution ML-DSA-65 quorums and uses the regular
decision, quorum and vote formats. Set `--taira-activation-height "$H"` on
each relay's `follow` command so it requests its first vote at H+1.

### Relay public votes between hosts

Use the [standalone relay](../../scripts/sumeragi_pq_relay.py) with Python
3.11 or later on POSIX. It requires no packages. The relay is a separate
process and is not bundled in the daemon image. Run it in an isolated
mount namespace or container with the same numeric owner as the files.
Give each process **only** the read-only local export archive. Additionally
give each follower one writable numbered directory, private to that peer.
Never mount the rest of `pq-finality`, validator configuration, keys, or
Kura in these processes. A shared UID without isolation cannot enforce
this separation. Use canonical absolute paths and retain 0700 directories
and 0600 files.

Supply the independently verified genesis NetworkId as 64 lowercase hex
digits without the literal wrapper or checksum. On each publisher, mount
`pq-finality/export/archive` at `/public/archive` and run

```sh
python3.12 -ISB scripts/sumeragi_pq_relay.py \
  --network "$NETWORK_HEX" --archive /public/archive serve --port 9137
```

Place an HTTPS gateway in front of the loopback listener. Forward only
`GET /v1/sumeragi/pq/<network>/votes/<height>.norito`, with a canonical
decimal height starting at 2, no query and no body. Use HTTP/1.1 and
`Host: 127.0.0.1:9137` on the backend. Strip credentials and cookies.
Disable caching, ranges, compression, redirects and chunking. Preserve the
single Content-Length and `application/x-norito` type. Limit requests and
connections at the edge. The listener caps active requests at 16, headers
at 8 KiB and each vote at 4 KiB. Only complete original votes are served.

On a receiver, mount its first peer directory at `/inputs/replicas/0`.
Run one supervised process for each **other** peer, assigning a different
directory and independently provisioned origin each time.

```sh
python3.12 -ISB scripts/sumeragi_pq_relay.py \
  --network "$NETWORK_HEX" --archive /public/archive follow \
  --origin "$PEER_HTTPS_ORIGIN" --replica /inputs/replicas/0
```

Use a lowercase HTTPS origin without a path or trailing slash. The follower
verifies TLS using the system trust store. Plain HTTP is limited to an
explicit port on 127.0.0.1. No remote response selects another URL or
height. By default the follower scans local decisions from height 2,
then requests only the first missing height. This includes observer epochs
when the local validator does not vote. It atomically replaces a changed
candidate while awaiting the local decision, so a bad first reply does
not reserve a slot. Local filesystem errors stop the process. Unavailable
votes retry independently per peer. Monitor these retries, free space,
process health and the gap between committed and archived heights.

The local decision file is a polling cursor only. Core still authenticates
the execution and the original signed quorum. A transport failure cannot
authorize payment. Retain the entire verified archive, including votes
and original quorums, for cold replay. This relay supplies new votes and
does not restore missing history or provision key transitions. Exercise
the local transport checks with OpenSSL on PATH for the disposable TLS fixture. Run
`python3.12 -ISB pytests/scripts/test_sumeragi_pq_relay.py -v`.

### Select live session proofs

With `--retain-public-stock`, the validator automatically exports keyed proofs
for up to 64 public Stock sessions among the first 1,024 typed game
touches per live block. This lets new races obtain evidence without
per-session operator enrollment. Omit this flag to disable automatic
selection. Capturing these proofs grants no Stock settlement eligibility.
Either mode also supports an explicit selection for later
observations, including at heights where a session did not change.

For explicit selection, use precomputed 64-hex-digit session IDs before
submitting the opening transactions. The first command creates `pq-finality/sessions.norito`.
Use the second to atomically replace the entire selection while running.

```sh
iroha3d_pq sessions "$SESSION_A"
iroha3d_pq sessions --replace "$SESSION_A" "$SESSION_B"
```

Supply 1 to 64 distinct IDs. The command writes a strictly ordered canonical
Norito `Vec<Hash>`. The live worker exports present rows to
`pq-finality/export/sessions/`. It cannot reconstruct a missed historical
execution from the selection alone. A malformed initial selection or
unavailable session export disables session capture until corrected and
restarted. Independent PQ publication continues. See
[game session proof retention](game_session_proof_retention.md) for live
updates and recovery behavior.

## Embed the publication service in another launcher

1. Authenticate the original signed Global genesis, chain label, network,
   ordered native validators and independent ordered ML-DSA-65 public keys.
   Pin the authorized key plan locally by the last height of each incumbent
   epoch. Keep historical assignments for replay. Each supplied handoff must
   coincide with a certified native transition.
2. Commission a fresh dedicated ML-DSA-65 key once with
   `PqFinalitySignerV1::create` in a separate empty private directory. Protect
   both the key and the signing record against duplication and rollback.
   Resume only with `PqFinalitySignerV1::open` and the original record.
   Retire a key if its last durable intent is lost.
3. Reserve a second, empty private directory for output. Each archive binds
   the network, genesis seed and native validator, with one exclusive writer.
   Supply up to 31 distinct, already provisioned local peer directories.
   Keep input directories separate from output and signing custody. Use
   locally replicated, owner-controlled files with bounded I/O latency.
4. Pass a deferred runtime to `irohad::run_with_sumeragi_pq_finality`.
   In the callback check the recovered network, chain and validator against the
   commissioned deployment, open the existing signer, and initialize
   `SumeragiPqVerifierV1` with the independent pins. Call `verify_genesis` with
   the recovered `RecoveredGenesisV1::proof`. Construct `PqFinalityPublisherV1::new` with
   this genesis-only verifier and the pinned transition plan, then return
   `PqFinalityArchiveV1::new(publisher, &output, &mirrors)`.

The launcher can wrap its deployment-specific commissioning function directly.
The supervisor calls it once after successful native recovery.

```rust
use iroha_core::sumeragi::finality::pq::archive::PqFinalityArchiveV1;

let runtime = PqFinalityArchiveV1::deferred(commission);
irohad::run_with_sumeragi_pq_finality(build, registry, runtime)
```

Custom launchers supply their own commissioning function, credentials and
trust anchors. Configuring a mirror alone grants no signing authority.

## Public files

Within the archive replicate only the following file names. Use a 20-digit,
zero-padded decimal height beginning at two. Publish complete files atomically.
Keep private signing records, keys, owner bindings, locks and staging files
out of public exports. Never expose a directory listing of validator storage.

| File for height two | Maximum size | Contents |
| --- | ---: | --- |
| `vote-00000000000000000002.norito` | 4 KiB | One signed canonical vote from this validator, when eligible |
| `quorum-00000000000000000002.norito` | 128 KiB | Canonical Norito `Vec<Vec<u8>>` containing up to 21 complete standalone vote frames |
| `decision-00000000000000000002.norito` | 33 MiB | Canonical `PqArchivedDecisionV1` with the original public execution proof, optional public successor keys and sorted exact quorum |

Each poll reads at most one bounded quorum file and one vote file per local
or peer directory. Sources rotate, starting with the local quorum. Up to 31
frames reach the publisher. Invalid and duplicate signatures cannot displace
an authenticated vote. Reads use retained directory handles and refuse
indirect, changing and oversized files. The validator never consumes a
peer's decision file. Capacity planning must account for retention of every
height and the full public block in each decision.

## Delivery and recovery

The writer checks each local signature against the durable intent. A retry
with different valid ML-DSA-65 signature bytes for the same intent preserves
the original vote. The archive rechecks each decision against its own
contiguous verifier, writes a replay quorum first, then publishes the
immutable decision. A retry with another valid quorum for the same decision
preserves the original decision bytes. The supervisor retries an unacknowledged
delivery before requesting a new signature.

After restart, supply the original genesis and replay from height two. Keep
local Kura history and quorum files available, or restore the public vote
frames through mirrors. The publisher replays heights below its last signing
intent without signing them. At the last intent it can retry only the same
decision. A crash after writing the quorum but before publishing the decision
can be recovered from that quorum and the original execution. Preserve the
signer's original private record throughout recovery.

During catch-up the worker advances only after the archive confirms delivery.
A bounded set of authenticated checkpoints reduces repeat reads of intervening
blocks. A cache miss can require another walk from the certified tip. Each
successor still needs its native certificate and the full execution quorum.
Transient verifier resource pressure pauses the current height for retry.
A custody or policy failure stops publication. Shutdown checks run between
heights and during a history walk. Allow an in-flight filesystem operation or
signature to finish before restarting the worker.

## Wallet consumption

Read each height in order using `PqArchivedDecisionV1::read(directory, height)`
or bound a remote body by `PqArchivedDecisionV1::MAX_BYTES` before calling
`decode(bytes, height)`. Both return untrusted data. A standalone reader
calls `decision.verify(&mut verifier)` for every successor after independently
authenticating genesis. A Stock evidence assembler can move the same fields
into the wallet's own schema.

```rust
use iroha_wallet::stock::StockSuccessorV1;

let successor = StockSuccessorV1 {
    proof: decision.proof,
    next_keys: decision.next_keys,
    votes: decision.votes,
};
```

Include every successor in `StockEvidenceV1` together with the original
genesis proof, the exact game session, authenticated World membership and
current signed Stock witness responses. The wallet verifies this evidence
against its independently installed policy and retained position. An archive
alone cannot establish freshness, World membership, a settlement receipt or
spending authority.
