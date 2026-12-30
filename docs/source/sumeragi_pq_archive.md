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

Build `cargo build --locked --release -p irohad --features pq-launcher-bin --bin iroha3d_pq` using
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
`iroha_cli`. Build those targets with `irohad/pq-launcher-bin` and
`iroha_cli/stock-operator-bin`, respectively. The image builder requires
the corresponding feature in the prebuilt provenance for each selected target.
The default inventory and aggregate release pipeline omit both.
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
`pq-finality/beacon-custody/` private and back up its original keys, delivery
records and round ledger together under single-writer protection. Only the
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
  At S = A+1 the signed payload SHA-256 and the manifest tip must match
  the exact target snapshot and first block in the migration statement.
  A later snapshot has its own signed digest and certified successor.
  The earliest possible recovery requires **two already certified
  current-format blocks at A+1 and A+2**, plus the A+1 snapshot.
- The bounded offline proof files at every height 1 through A on each
  restoring node. Keep every full current body above A in its original format.
- A separately commissioned canonical `TairaEncodingBoundaryV1` at
  `pq-finality/taira-encoding.norito`, outside `pq-finality/taira-history/`.
  It binds the network and F to both block hashes and execution results
  at A and A+1. A missing file, a substituted anchor or an incomplete
  export stops recovery. Neither the directory length nor H selects A.

#### Validator-certified migration

For the original Taira migration, Kura requires the foundation at 5,527
and two additional private files in `pq-finality/`. Each verifier prepares
`taira-migration-evidence.norito` from its independent local inputs. The
collector supplies `taira-migration-certificate.norito`. The finalizing
committee at A supplies all four signatures in committee order. The archive
walk derives the actual keys from the ratified history. During restoration
the native current blocks must certify the two published World roots and
preserve NPoS. The certificate names A+1 and A+2, each with its block hash
and execution result. A store with another A+2 is refused, even if that
block has a valid quorum. The certificate does not change the active runtime
or authorize an ML-DSA vote.

Keep the old frames, receipts and private evidence outside live storage.
Choose A and its hash and result from the same verified checkpoint.
The seven tab-separated receipt columns in order are `entrypoint_hex`,
`height`, `position`, `anonymous`, `rejected`, `input_sha256`, `output_sha256`.
Include the header and use lower-case 32-byte hex values, canonical decimal
integers, boolean digits, LF endings and strictly increasing entrypoint
bytes. Include rejections, the latest block and anonymous inputs. The
external replay index excludes the anonymous inputs. Keep the original
transaction bytes and full execution outputs with the archive.

Keep the [original signed ledger and NPoS elections](../../specs/account_id_commitment.md#92-owner-decision-and-taira).
Reconstruct the [source receipt table](../../crates/iroha_adoption_import/src/retained_history.rs)
from the complete authenticated archive through A. Independently select the
predecessor height, block hash and certified execution result. Use a new
output file in a private directory.

```sh
taira-verify-history --export-receipts "$ARCHIVE_DIR" "$A" "$A_BLOCK_HEX" "$A_RESULT_HEX" "$RECEIPTS"
```

This checks original input and output commitments without executing retired
actions.

```sh
verify_taira_cut() {
  taira-verify-history --migration "$ARCHIVE_DIR" "$A" "$A_BLOCK_HEX" \
    "$A_RESULT_HEX" "$RECEIPTS" "$@"
}
verify_taira_cut stage-history "$STAGING/history.norito"
verify_taira_cut stage-consensus "$STAGING/consensus.norito"
```

Each command verifies the original prefix, receipt positions and contents,
transaction roots, epoch transitions and NPoS obligations. They create
exclusive offline outputs. The consensus projection covers public history.
The full validator records, beacon sessions, readiness and custody still
need independent restoration.

#### Produce and check the migration records

The certified change below does not use this section. Operation 2 compares both complete
States itself. Only the older reviews of single stores, `native-components` and
`native-state`, read these records. No program writes the four `source-*.norito` files
named here. `produce-records`, `produce-escrow` and `produce-custody` are commands for these
reviews. They are no step of the run, and nobody starts them on the day of the cut.

`verify_taira_cut produce-records "$LOCAL" "$SNAPSHOT_SHA256" "$INPUT_SHA256" "$NEW_DIR"`
prepares the monetary rows, account controllers, permissions, stake lots,
election records, replay index and original transaction and receipt pages.
Use the source files listed below and the verified consensus projection.
The producer publishes a new private directory atomically, reopens it and
reconstructs the inventories from the stored bytes. Retain the printed
`generation_sha256` only after a successful exit.

`produce-escrow` also requires canonical `source-bindings.norito`
(`StakeBindingsV1`). Check the full registration and currency records,
escrow asset, reserved principal and entire backing balance independently.
`produce-custody` additionally reads the original `source.snapshot` and
`source-wallet-rows.bin` on the custody host and reconstructs reserve owners.

Compute the input pin independently as SHA-256 of the concatenation of
`iroha:taira:producer-inputs:v1` followed by a NUL, the network ID, A as
big-endian u64, its block hash, execution result, source snapshot SHA-256,
a mode byte (0 for records, 2 for escrow, 1 for full custody), and the
SHA-256 of each source file in order. The files are `source-issue.norito`,
`source-grants.norito`, `source-principals.norito` and, for both escrow and
custody, `source-bindings.norito`. All IDs and digests in this concatenation
are 32 raw bytes. Use the Iroha header hash for the block in this pin.
Use the Sumeragi core hash in the staking and NPoS tip tuples. The two
command-line digests use hexadecimal.

This directory contains preparation records only. Obtain the target evidence
from the independently executed and restored native state before signing.

#### Check the native components

Build the offline verifier with `--features native-successor`. For a stop
after the foundation the archive commands above now retain the final two
original headers, certified results and certificates from the same complete
receipt audit. The native parent check verifies the original quorum certificate
against the prior election and the independently supplied height, block hash
and result. It reports the parent height and signer count and releases its
allocation. This verifies historical ancestry only. The execution service
still needs state and a proposal tied to the same parent.

For the separate component command, supply the
previously verified generation digest and the digest of an independently
authenticated, compact, sorted source catalog. Keep both separate from the
files being verified.

```sh
cargo run --locked -p iroha_adoption_import --features native-successor \
  --bin taira-verify-history -- --migration native-components \
  "$GENERATION" "$GENERATION_SHA256" "$LOCAL" "$RECEIPTS" \
  "$CATALOG" "$CATALOG_SHA256" "$CUSTODY" "$ALIASES" "$CURRENCY" "$NEW_DIR"
```

The catalog binds the exact snapshot, account set and registration digest,
asset registration, public beacon history, consensus key registry and full
election records. Under `public_registry`, include the original bytes of
`consensus_keys` and `consensus_keys_by_pk` as `encoded_hex` with the
authenticated `sha256` of each field. Core verifies the index, roster and
proofs of possession against the scheduled configuration.

The custody directory holds `source-accounts.json` and `source-wallet-rows.bin`.
The separate alias directory holds `source-aliases.json`, a canonical array
of pairs of original alias objects and historical account strings. The
source audit in `alias_inventory` must bind the same snapshot, registrations,
identifiers and alias bytes and verify every primary and additional binding.
Only initial rekey records with no affected recovery entries are supported.
The optional currency directory adds the complete transparent XOR balance
table to this same World. Supply the following canonical inputs separately
from the independently authenticated `currency_inventory` in the catalog.

| File | Original contents |
|---|---|
| `source-accounts.json` | Union of issue accounts, XOR holders and owner, validators and escrow |
| `source-aliases.json` | All initial bindings for that union |
| `source-balances.json` | Every positive XOR holding keyed by the full original asset identifier |
| `source-definition.json` | Entire XOR registration including its owner and supply |

The reader recomputes each address from its historical controller, checks
shared registrations and aliases, and requires exact amounts at the escrow
keys in the independently reconstructed stake inventory. Core recalculates
the supply for each definition from its own balances. A positive escrow
liability alone never creates an asset.

The predecessor gas escrow used a non-signing Ed25519 address. The reader
authenticates the original Taira genesis and derives both identities from
its authority and `LOCALNET_GAS_CUSTODY`. The resulting protocol account
must hold the entire original balance and have no controller record.

Omit only `CURRENCY` for the isolated issue. Omit all three private
directories for the limited balance projection. That projection omits
account labels, alias bindings, metadata, UAIDs and wallet records.
Keep the original sealed sources. When reading through private copies,
verify the file digests before and after each run and expose only the
copies to the importer under read-only mounts.

Core restores the external replay index including the source tip, rebuilds
stake fields and checks a cold World component. The component root covers
only the staging World. Keep the signed transaction pages and original
custody files. No component output grants a native execution parent or
provides a target snapshot, release authorization or startup checkpoint.

#### Inspect a complete donor offline

Build the verifier with `--features native-successor`. Give it a separate
read-only directory containing only the signed donor's `snapshot.data`.
Obtain its digest independently from the verified manifest and require
the same digest in the reconciled generation. Keep the private mounts
isolated from live Kura and from signing services.

```sh
taira-verify-history --migration native-state \
  "$GENERATION" "$GENERATION_SHA256" "$SOURCE" "$RECEIPTS" \
  "$CATALOG" "$CATALOG_SHA256" "$CUSTODY" "$ALIASES" "$CURRENCY" \
  "$DONOR" "$DONOR_SHA256" "$NEW_REVIEW_DIR"
```

The reader repeats the component checks, derives the complete account
and controller tables, and compares the projected owners, registrations,
aliases and balances with the complete tables. It verifies registration
indexes across all wallet schemes, relates receipts to retained transactions,
and checks the independent stake inventory. Election rows may gain only
an empty PQ readiness list. Retain all historical signatures and undo data.
Unknown source fields are refused. New
tables require an empty native default and must respect runtime selection.
Core checks individual storage codecs before attempting the combined
cold read. The process discards the reconstructed bytes.

The reader checks each contract manifest's code hash against the scoped
artifact ID and verifies the author's signature. It reconciles privacy
root heads with the retained roots and their provenance before and after
rollback.

Runtime change sets must preserve their frozen support windows, signed
attestations, decision chronology and selection undo data. The reader
checks attestations against the committee authenticated for A+1. This
check alone cannot establish membership at an earlier height. The five
completed changes in the original donor lack frozen support windows and
carry committee-bound signatures. These records block the review. The
reader neither infers a window nor rewrites the signed payloads.

For the reviewed historical cuts, `--archive-terminal-support` verifies the
original committee-bound frames, all five activations and the resulting
selection. It binds each approved height, effective height and change ID
to the archived schedule and checks the predecessor against the SoraFS
repair at 10,471. The schedules at 12,754, 17,136, 17,150, 17,173 and 17,188
took effect at 12,794, 17,149, 17,169, 17,186 and 17,201 respectively.
The last two used the historical keyed scheduling instruction. Retain the
original signed plans and committee proofs alongside the backup.

Code 1239 means that the historical verification succeeded and
the original rows still block current-format execution. The original storage
stays intact. An archived support signature cannot approve a later selection.
Core walks activated changes back to the founded selection to recover
service activation heights. Removing terminal records would break this
lineage. A governed migration needs a separate way to authenticate closed
historical activations without opening any scheduled or future authority.

By default the only output file is `state-review.json`. A successful command means
the report was written and read back. Any `diagnostic` or `rejected` field
blocks further use. Consult `field_codes` for each affected store. Multiple
codes preserve the first conversion refusal and subsequent reader errors.
For example, 50 means the original runtime selection omits the store,
230 and 231 identify a failed State or World field read, and 720 means
Core refused the complete wallet ledger after the source checks.
Even a clean read leaves `full_state`,
`snapshot_created` and `upgrade_authorized` false. The authenticated
execution journal, runtime authorization and two independently certified
successors remain mandatory. Never use a review digest as a State root.

For the two reviewed historical checkpoints the reader checks the exact
terminal Parliament attempts, boards, registrations and enacted proposals
against the signed archive. It also checks the route and light-client revision
counters in both images. Those decisions remain in the original archive.
The rehearsal excludes the completed records from the executable tables.
It never registers their retired purpose as a current bootstrap authority.
Retain the original archive and require independent approval of this
projection before commissioning a successor.

For adopted wallet loads, keep the signed receipt and its source opening
together. The importer checks the original row bytes. Committed readers
also require the commissioned Taira boundary, verified publications and a
Global view on the original chain. A staging read grants no payment authority.

##### Rehearse the controller installation

Use the `native-successor` binaries on a private staging host. The program reads the
runtime from one complete State itself. Nobody prepares an inventory or a copy of the two
runtime tables. `$SNAPSHOT` lies in a private folder, `$SNAPSHOT_SHA256` is its independent
digest, and `$HEIGHT` is the last block in it:

```sh
taira-review-runtime "$SNAPSHOT" "$SNAPSHOT_SHA256" "$HEIGHT" "$STAGING/runtime-trial"
```

It writes `runtime-selection.norito`, `runtime-definitions.norito` and
`unqualified-change-set.norito` into the new folder and prints their SHA-256 in the form of
`release-review.sha256`. It refuses a State at another height and an inventory other than
the reviewed one, which it computes from the State.

The program recomputes all 1,241 publication identities and the original selection. It
checks all 416 prior bindings and applies the proposed changes under the ordinary lifecycle
rules. The change adds controller and Parliament storage. It replaces two instruction
implementations, the IVM host and the services profile. It disables the additional
Parliament operation and closes new admissions on two timed OVN interfaces at the first new
height.
Review these policy decisions independently. The emitted
`unqualified-change-set.norito` has zero qualification and no votes.
An empty selection completion list says nothing about obligations elsewhere
in the ledger.

Use `--rehearse-runtime` immediately before the new output directory in
`native-state` to check the proposed storage against the actual account
projection. This option is exclusive with contract signing requests. The
reader repeats the archive checks before projecting the release in memory.
It discards the temporary State. Codes 1240–1258 identify a rejected
projection. A projection cannot install the runtime, create a support
window or certify either successor.

Two cold runs at 22,436 reproduced the controller projection for 4,510
controllers and 18 protocol accounts. The report still rejected
`world.runtime_change_sets`, `world.contract_code` and
`world.contract_manifests`. The comparison height 22,452 used by this
rehearsal has already been committed on the original chain. Never submit
these drafts. Rebuild against the actual final stop and qualify the
governed changes separately.

For the 22,454 source review, the donor and reference again produced
identical selections and publications. The original chain finalized
22,455 with the projected committee. This use of the proposed height
on the predecessor chain rules out deploying that draft.

The authenticated 22,457 cut extends that history by another two blocks.
The source review verified 24,625 receipts and reproduced the independent
pre-execution NPoS projection. The proposed 22,458 delta is an unqualified
comparison point. Recompute it from the final stop before any approval.

The next two decisions at 22,458 and 22,459 each have three of four
NPoS votes. Their two accepted receipts extend the index to 24,627.
The four snapshot signatures and retained bytes match at 22,459.
Full source replay produced the same pre-execution NPoS bytes for
22,460 as the independent extension check. Recomputing the unsigned
controller change for that height changed the selection identifier
and retained the seven publication bodies.

The signed checkpoint at 22,481 retains the original genesis and extends
the receipt inventory to 24,649. Each of the 22 new decisions has three
of four NPoS votes. The prior receipt positions and replay indexes match.
The retained stake and validator tables agree across both checkpoints.
The seven proposed publications are unchanged at the 22,482 review
height. Recompute all height-dependent inputs at the actual transition.

##### Check custody of the three rejected stores

Use `--rehearse-custody` in place of `--rehearse-runtime` on the pinned
22,436 donor. This mode is mutually exclusive with author requests,
approval input and other rehearsal options. Run the ordinary review first.
Keep the original signed donor and archive on the isolated host.

The reader requires the three original execution refusals. It verifies
the five activated changes, their 20 committee-bound signatures and the
trigger lifecycle activation at 12,794. It binds the original records,
the schedule receipt digests and their activation order to an index of
completed decisions. The historical rule checked eligibility at the
effective height alone. Each of the 20 signed intervals is exactly
`[effective_height, effective_height + 1)`. The native journal retains the
five decisions, their identifiers, notices, clocks and activation heights
with a one-block window. The signed message format changed. Keep the
original evidence and its index with the journal. The current attestation
lists are empty and the ordinary support verifier still rejects this
journal in isolation.

The same review checks 13 original code and manifest pairs and resolves
each of the 13 deployed addresses against its scoped artifact. Ten distinct
images are referenced. All three callbacks whose account encoding changes
belong to referenced images. Verify the original signature before mapping
each callback. The mapped descriptions carry no author signature.

For independent reproduction, replay the accepted uploads, registrations,
deployments and activations. Use the original manifest codec with chain
discriminant 369. Compare the complete code, manifest and instance stores
including the undo maps. Offline checks against the original profiles at
`a7a1655746f7` and `1bfe32a7b802` admitted eleven and two images
respectively. Verify each signed body against the interface derived from
the admitted bytecode. These are archival checks only. Recheck executable
admission on the proposed host separately.

Check capacity declarations against the original provider owner in both
storage images before converting that owner table. The embedded unsigned
declaration and its retained metadata must agree with the registry.
Validate the canonical payload again after mapping the account.

For `smart_contract_state`, decode the native UID, enrollment and FI
records with the original controller layout. Recompute each old path
before changing the owner. Preserve usage, revision, limits, status and
the original FI reference digest. Recheck reciprocal bindings and refuse
colliding paths, unknown owners or touched native keys. Unrelated keys,
the retained undo image and multisig messages stay unchanged.

If the combined read stops at this shared field, the importer preserves
the first failure and runs independent Core persistence checks on a
disposable World. The additional codes report only which check failed.

| Code | Core check |
|---|---|
| 246 | Multisig proposals and terminal occurrences |
| 247 | Controlled asset locks |
| 248 | UID policies, bindings and usage |
| 249 | FI relationships and references |
| 250 | UID enrollment and system accounts |
| 251 | UID reader authorizations |
| 252 | Retail daily limits |

Failures can be related. An invalid binding can also invalidate enrollment.
At the reviewed cut the asset checks passed, but ordinary proposal
validation refused the historical messages (246).

Some restore checks span multiple stores and have no single field in
the snapshot. For those failures, consult the code under `state.world`.
The reader only reports compiled field names and fixed categories.

| Code | Restore check |
|---|---|
| 253 | Lane manifest baseline |
| 254 | Quantity ledgers |
| 255 | Validator committee progress |
| 256 | Global beacon persistence |
| 257 | Instruction payloads |
| 258–260 | Privacy, private swap and private settlement state |
| 261 | Resource policy, current or previous |
| 262–263 | Account identity and scope indexes |
| 264–265 | Kaigi relay registry and account dependencies |
| 266 | Asset definition domain index |
| 267 | Consensus schedule |
| 268 | Game partitions |
| 269 | Sumeragi AMX participant |
| 270–271 | Unclassified field during storage or service restoration |
| 272–275 | Validation rewards, rights or service height on either cut |
| 276–278 | Current or previous pricing, or directory linkage |
| 279–286 | SCCP committee, offences, commitments, messages, routes or reconciliation |
| 287–289 | SCCP light clients, validator sets, or checkpoint, stride and profile tables |
| 290 | Storage rejected after an independent World-only read succeeded |
| 291 | The World-only read reproduced the same unclassified category |

The restore phase alone does not identify an incompatible store.
Keep unclassified failures blocking and inspect the failing invariant
without emitting the source field path or any private values.

At 22,436, code 289 led to the explicit TON testnet genesis profile.
The historical registration at 18,071 activated both versions at 18,072.
The current activation table requires a version above the implicit
genesis version. In the custody view, check the original Parliament
decision, both governance counters on both cuts, both profile hashes
against the compiled catalog, both proposal IDs and the activation
height. Refuse any undo entry. Keep the original signed image, project
only V2 into the activation table and reinsert V1 to prove byte-exact
recovery. No network genesis or committee parameter changes.

Codes 644–653 reject an inconsistent profile projection. For the single
TON testnet transfer at 21,679, the original sender is part of the
permanent message ID. The current refund account has a different
encoding. Never rewrite the payload or issue a replacement message.

During custody review and again before commissioning, derive the owner
from the original signed controller. Require an exact match with the
mapped account, unchanged transfer status, no undo, identical leaf and
nonce indexes, and unchanged inbound records without pending claims.
Codes 654–659 report an absent table, wrong owner or position, changed
outbox, changed index or burn record, pending burn or noncanonical
inbound history. The four complete transfer tables agree at 22,436,
22,459 and 22,481. A later donor needs a fresh check.

Core verifies the original beneficiary through a single SHA-256
commitment. Concatenate the domain `iroha:taira:outbound-owner:v1`
and one zero byte, network ID, block hash at 22,436, big-endian height
(u64) and position (u32), message ID, transfer leaf, SHA-256 of the
original payload and SHA-256 of the native account ID bytes. The
transfer must occupy slot zero of 21,679 and nonce zero of revision
one in both images. Core recomputes the message ID and leaf, checks
both nonce indexes and applies the ordinary status transition rules.
Any later outbound still requires the exact current sender bytes.

Cold review has no usable State. During restart only the installed
Taira archive can select this check. Recovery requires the exact
original prefix, the signed migration, both certified publications
and keyed State authentication. A snapshot alone grants no authority.
Code 282 now also covers nested outbound reconciliation failures.
Unclassified SCCP validation errors remain blocking under 204.

At 22,436 the next refusal was 261. The source and its undo lack a
`public_lane_staking_v1` custom parameter. The original genesis instead
commits the terms in its Nexus/AMX preimage. Keep the original 11,617 bytes
outside the checkout as `source-nexus-amx-context.bin` in the private
`SOURCE` directory for `native-state --rehearse-custody` and in the private
`LOCAL` directory for `commission-request` and `commission-approve`. The
offline importer requires SHA-256
`920ae00e40c01d264ab299b39afcb3838dbac1d6ba8caeaaaf777544013b2e7a`
and the context hash from the authenticated genesis handshake. Missing,
oversized or altered inputs fail with code 1314. The preimage stays out
of generated records and release packages.

Keep the signed historical originals outside the checkout. They contain
former routing and committee settings. The offline commands
`taira-observe-boundary` and `taira-verify-snapshot` take the proof directory
as their first argument and authenticate its `1.norito`. Keep that same
genesis proof in the source directory for native state and currency
conversion, in the local directory for authorization and transition
verification, and beside the snapshot for boundary review and
`taira-verify-history --migration address-table`. The address table command
authenticates `1.norito` in the snapshot's private directory before deriving
the gas custody identity or publishing any rows.

For archive qualification, supply a private directory with
`source-nexus-amx-context.bin` and the four original proofs `1.norito`,
`2.norito`, `3.norito` and `31.norito`. Run
`python3 scripts/replay_adoption_archive.py "$SOURCE"` on the isolated host.
The replay selects the archive-dependent Rust cases and checks each result.
The ordinary unit suites continue to run synthetic and malformed-input tests.

The ordinary Apple suite exercises native rejection of malformed input
from a small caller stack. For signed replay, put
`kagemusha-public-checkpoint49.norito` and `kagemusha-public-proof49-50-page.json`
in an absolute directory outside the checkout. Run
`TAIRA_MIGRATION_INPUT_DIR="$SOURCE" python3.12 scripts/test_swift_local.py`.
This adds the two `TAIRA_ARCHIVE_REPLAY` tests to the full suite. The tests
require the exact lengths and digests of both originals. Verify both signed
cases ran before accepting the archive replay.

Require the pre-policy layout and decode
exactly eleven staking fields. Check both validator modes and the
validator bound separately. Recover the monetary policy, requiring an
exact conversion from nanoseconds to milliseconds. The historical
unbonding delay is 1,814,400,000 ms.

Derive the original non-signing escrow and the native protocol account
from the same genesis authority. Match the original escrow and slash
sink to that derivation. Check the mapped accounts and currency against
the root fee record and the independently reconstructed escrow holding.
Keep the full holding even when it exceeds the bonded principal. Refuse
a changed context, an existing staking parameter in either version, or
any failure to reproduce the complete typed parameter cell. Run Core's
unchanged resource checks on both versions. This recovery grants no
authority to activate a runtime or change the NPoS schedule.

At commissioning, authenticate the same context independently and
require the original pre-policy form on the source. The target must
contain the exact native staking parameter in both current and undo
images. Reject even a valid replacement with a changed monetary term.

The custody rehearsal now tests a **separate archive** alongside the
disposable World. Verify the six multisig commitments by replaying
accepted instructions with the original codec. At each cut the 367 rows
comprise 41 registrations, 68 signatory indexes, 85 approval outcomes,
86 terminal records, 86 execution effects and one expired proposal.
The nested cancellation at 6,693 explains the extra terminal record.
The proposal at 698 expired without a terminal effect.

Refuse any change to the source, clock, membership, digests or undo
images. Keep the entire original record set in the archive. Rebuild only
the registrations and reverse membership indexes for the mapped
controllers, preserving policy, home domain and lifetime. Compare their
canonical bytes against the current executor. Never mark an expired
proposal executed or transfer approvals to a changed account, instruction
or occurrence. Code 1287 records that the historical archive and its
reservations still need a certified publication. In the isolated
reader, join each approval outcome to its terminal record and execution
receipt. Derive all 87 original occurrence IDs and the corresponding
87 IDs under the mapped accounts, including the expired proposal.
Check their instruction commitments, disjointness, owner membership
and the ordered inventory digest before and after the cold read.
The immutable source holds the original evidence. The native candidate
keeps 174 reservations and 109 mapped registry entries in contract state.
The executor checks reservations when resolving a proposal and its fees.
Snapshot validation rejects a partial reservation table or a conflicting live
occurrence. Commissioning also rejects removal of the entire table or a
touched multisig undo entry. These checks take effect on the network only
when an authorized successor is installed.

The temporary reader combines the closed journal with mapped metadata
and discards the view after inspection. The `custody` report binds the
historical index, native journal, multisig and contract evidence by
separate digests. The `split_storage_read` flag can be set only after
Core accepts the keyed disposable projection and the retained multisig bytes
are checked again. The only permitted refusals for this diagnostic are the
closed runtime journal (1239), code and manifests (1198 each) and the separate
multisig archive (1287). Any SCCP refusal, such as 654 or 204, prevents a
successful split read. Both `storage_read` and `executable` stay false.
The reader cannot authorize a runtime, admit the
old bytecode or sign replacement manifests. Never use its output as a
successor or a signing request.

Two isolated runs against the signed 22,436 donor reported
`split_storage_read=true`. Each converted 47 fields, retained 184,
added one, verified one and rejected four. The remaining refusals were
contract code and manifests (1198), runtime changes (1239) and smart
contract state (1287). The ordinary reader still rejected controllers,
contract code, manifests and runtime changes. Repeat both runs from the
actual final predecessor before relying on any of these comparisons.

At commissioning, derive the retained journal again from the independently
hashed source. This narrow profile requires the same four seats and the
same five terminal records. There was no pending sixth change to restore.
Reapply the reviewed controller delta to the original selection and all
1,241 publications. Compare the complete target map and selection, then
check that undo restores the old root and removes exactly the seven new
publications. These comparisons establish storage continuity only. A
governed runtime boundary, executable contract admission and successor
finality still need independent verification. A changed committee,
catalog or journal requires a new review.

##### Check the Stock lifecycle separately

Stock requires separate lifecycle activation, migration start, cutover
and retirement. Check both checkpoint and settlement bindings and their
restrictions. Require certified completion before cutover and certified
drain before retirement, even if the retained game session table was empty.

##### Carry the original contracts

No contract program is converted. The importer carries every stored program under the
validators' decision, described under "Decide the treatment of every original contract".
A retained program keeps its exact bytes. An image from the original author takes the
place of its original at the same addresses. Owners, revisions, stored data and triggers
come from the source. For a supplied image only the program hash changes: in the
instance row, the lifecycle row and the two places where a trigger row names it.

The target must hold exactly these rows. All its contract state must equal the source
rows, with account identifiers in their new form, plus the runtime receipt.

Three ABI stamps occur in the original programs. A program with any other stamp refuses
the whole cut, and the refusal names it, for example `1272 program=<code hash>`. Decide
about such a program first. Do not extend the list to make a cut pass.

Each original manifest signature is verified, also where an image replaces the program.
Some manifests declare a trigger that names an account. Their rows change their text form,
so the author's signature no longer covers the row in the new State.
`retained-originals.norito` keeps the exact signed row.

After independent native execution, `snapshot::taira_candidate::capture`
checks the original signed source, the first two current certificates and
the executed and published roots against a disposable State. It can emit
the bounded unsigned payload before migration signatures are collected.
Live snapshot publication still requires the commissioned boundary.

#### Certify the native transition

Each validator prepares its own private `LOCAL` directory after authenticating
the release, authority for the transition and isolated reconstruction. Nobody prepares
rows by hand: the programs read both complete States themselves.

The validators sign choices before the run and facts after it. "The run" is the one
execution of `taira-cut-run` that makes A+1 and A+2. The order is fixed, and each step
refuses to start without the signed result of the step before it:

1. Operation 1 authorizes the one-time runtime.
2. Operation 3 collects the consent of the contract authors, if there is any.
3. The four seats get the same policy settings. Then each seat converts its State at A with
   `convert-state` of the program `taira-verify-history` in the release package. The owner
   then signs the two transactions of the first new blocks.
4. Operation 2 approves the release and every choice about the change. It names no new
   block, because none exists yet.
5. `taira-cut-run check` tries the change on each seat. It needs no key and writes no facts.
6. The run makes A+1 and A+2. `taira-cut-run finish facts` writes `run-facts.norito`.
7. Operation 4 confirms the facts of the run: A+1 and A+2, each with hash and result, and
   the snapshot and the context record at A+1.
8. `taira-cut-run finish store` completes each seat's store, and each seat signs its
   finished snapshot at A+1.

The following inputs are required before operation 2.

| Files | Content |
|---|---|
| `source.snapshot`, `converted.snapshot` | Authenticated State at A, as the old release wrote it and in the current encoding |
| `source.world` | Raw 32-byte root of the converted State. A+1 names it as its parent root |
| `runtime-certificate.norito` | Operation 1 with its four signatures |
| `author-release-consents.norito` | Operation 3, also valid with no author at all |
| `contract-dispositions.norito`, `retained-originals.norito` | Treatment of every original contract, and the kept originals |
| `continuing-lanes.norito`, `continuing-lanes-verified.norito` | The lane table, derived by two programs |
| `cut-transaction-1.bin`, `cut-transaction-2.bin` | The two signed transactions for A+1 and A+2, exact wire bytes, from `taira-cut-transactions finish` |
| `accepted-offline-money.txt` | Offline money that the owner accepts as open. Without the file no open amount is accepted |
| `pre-execution-npos.norito` | Reconstructed consensus projection immediately before A+1 |
| `target-history.norito` | Original replay index and receipts: the output of `stage-history` under this name |

These files join them later.

| Files | Content |
|---|---|
| `authorization.norito`, `release.norito` | Operation 2 with its four signatures, and the release descriptor that it names. Written by `commission-approve` |
| `run-facts.norito` | Unsigned facts of the run. Written by the run, equal byte for byte on the four seats |
| `target.snapshot`, `target.world` | Snapshot payload at A+1 and its raw 32-byte root. Written by the run |
| `target.context` | Canonical native-context record of A+1. Written by the run. The result of A+1 fits more than one spelling of it, so operation 4 signs its SHA-256 |

`$CURRENT_DIR` is a separate directory. After the run it holds the certified proofs of A+1
and A+2 under their decimal heights followed by `.norito`.

##### Prepare a release and its detached authorizations

The `native-successor` build prepares the release descriptor and every request. Each
commissioning command repeats the authenticated archive walk. Give each
command a fresh destination under a private parent. Use the donor payload
SHA-256 obtained independently from the four verified snapshot attestations.

```sh
verify_taira_cut commission-source "$DONOR_SHA256" "$STAGING/source-review"
```

This writes `source-review.norito` and `pre-execution-npos.norito`. Compare the
latter to the independent NPoS projection. The source review records the
supplied snapshot digest and the committee that actually finalized A. It
cannot establish possession of the donor or independently verify snapshot
signatures. Never use it as a release or execution approval.

Have each validator reproduce this file and compare its SHA-256. Copy it to
`$LOCAL/source-review.norito` and set `SOURCE_REVIEW_SHA256` to the agreed
digest. Every later commissioning command takes that digest as its first
argument. It fixes the height, block, result, state roots, snapshot, NPoS
projection and committee of A. Each command derives the same review again
from the local archive and refuses any difference.

Assemble the package for review in a separate private directory.
The six files below are in review order.

| File | Required content |
|---|---|
| `iroha3d_taira` | Exact independently reviewed validator executable |
| `source.manifest` | Canonical Norito `BuildStatus` for that executable, including its commit, features, wire schema and target |
| `runtime-selection.norito` | Canonical target `RootSelectionV1` |
| `runtime-definitions.norito` | Canonical target `BTreeMap<DefinitionId, DefinitionDescriptorV1>` |
| `result.json` | Unchanged build record of `taira_release.py prepare` for that executable |
| `resolved-features.txt` | Features with which Cargo built every package of that executable |

The executable writes its own source manifest without reading any configuration or key:

```sh
iroha3d_taira build-manifest > source.manifest
```

Include the separate `release-review.sha256` inventory from the independent
review. Each line contains the lowercase SHA-256 digest, two spaces and the
filename above, terminated by LF. Verify the actual release and its provenance
before approving these digests. An executable header, embedded version or
matching inventory alone cannot establish what the binary will execute.

`result.json` is the unchanged record of `scripts/taira_release.py prepare
--with-seat-signer`, which writes
it only after Git accepted the signature of the source commit under the expected key.
The commissioning commands refuse the package unless the record names this executable by
digest and size, and the same commit and target as `source.manifest`, and unless the
executable contains that commit ID. The release descriptor holds the commit, tree, signer
fingerprint and the digest of the record. Operation 2 signs the digest of the descriptor.

The option builds five more programs from the same signed commit, in three more Cargo runs.
Each program has its own row in the record, in the order of this table. Each run has one
feature list, and the record holds the digest of each list. `taira-cut-run`,
`taira-verify-history` and `taira-cut-transactions` come from the same run. Their common list
has one line `executable` for each of the three.

| Program | Purpose | Feature list | Field of the record |
| --- | --- | --- | --- |
| `taira-seat-sign` | Makes a seat's signatures | `resolved-features-taira-seat-sign.txt` | `seat_signer_features_sha256` |
| `taira-cut-run` | Makes A+1 and A+2 | `resolved-features-taira-cut-run.txt` | `cut_run_features_sha256` |
| `taira-verify-history` | Converts the State at A and writes every request | the same list | the same field |
| `taira-cut-transactions` | Makes the transactions in A+1 and A+2 and explains them to the owner | the same list | the same field |
| `taira-checkpoint-check` | Checks the first client checkpoint | `resolved-features-taira-checkpoint-check.txt` | `checkpoint_check_features_sha256` |

Only the run of `taira-cut-run` may contain the one-time source of the cut, the feature
`taira-cut` of `iroha_core`. The script refuses it in every other run, and it refuses this
run without it or without one of its three programs. The script builds all five programs or
none, and it refuses a record with only some of them. An ordinary release never contains
them. Without `--with-seat-signer` the script makes such an ordinary release, and that is no
error for the script. So look at `result.json` before the review: it must name all five. The
commissioning commands refuse a package without one of the first four, and the release
descriptor holds the digest of these four. **No program notices that `taira-checkpoint-check`
is missing.**

The script builds every release from named packages, never from the whole workspace. It also
refuses a release file that contains the name of a test-only function that puts another
committee in the place of the real one, for example `use_test_committee_for_checkpoints`. It
searches every program of the release, also those of the upgrade. The linker drops an unused
function, so the feature lists below stay the main proof.

`resolved-features.txt` shows that the release contains no test-only parts. The feature
field of `source.manifest` names only the launcher package's own features and cannot show
that. The list has this form, with ascending package lines and `-` for no feature:

```text
commit <40 hexadecimal digits>
target <target triple>
executable <SHA-256 of the executable>
<package> <version> <feature>,<feature>
```

The commands refuse a list for another commit, target or executable, a list without
`iroha_core` or `iroha_data_model`, and any list with `iroha-core-tests` or `taira-cut` of
`iroha_core` or `test-fixtures` of `iroha_data_model`. The release descriptor holds the
digest of the list. `commission-request.txt` then says `built without test fixtures: yes`.
The release script goes further. In every package of this source tree it refuses a feature
whose name has one of the words `test`, `tests`, `sim`, `simulator` or `fault_injection`.

Put the lists of the seat signer and of `taira-cut-run` into the package too, under their own
names. These programs open a key or decide what is signed. The commissioning commands do not
read the two lists. The operators' independent verifier does: it compares each list with its
digest in `result.json`, with its programs and with the same forbidden names, and it allows
`taira-cut` only in the list of `taira-cut-run`.

The commands do not read the source repository, and the records themselves are not signed.
Confirm the commit and the signer fingerprint with the person who approved the source
before you sign. Keep both records beside the installed release.

The package does not travel by `scripts/taira_release_transfer.py`. That script imports
exactly nine programs and has no place for the five programs above, the feature lists or
the files of this review. It refuses such a release and names the programs. Copy the
complete folder with one `SHA256SUMS` over all its files. On the host check every file
against that list, and compare the SHA-256 of the list itself with the reviewer over
another channel. Operation 2 then binds the executable, its records, the seat signer, the
run program, `taira-verify-history` and `taira-cut-transactions`. Before a seat starts one of
them, compare its SHA-256 with the signed one. Until operation 2 is signed, compare the last
two with their rows in `result.json`.

`taira-verify-history` compares itself with the release descriptor before it makes or assembles
anything that is signed. If it is another program, it prints both digests and refuses. Commands
that only read or compare stay open in another build.

##### Review the proposed one-time runtime and contract authorizations

The commissioning commands accept any reviewed cut after the foundation. The runtime
request names the height, block and snapshot of that cut, and all four validators sign
them. The genesis, committee and reviewed change stay fixed. The workflow requires
ratification before use. A new tip, different committee
or different release invalidates this review. Both the original and projected
electorates must match in order. Verify the original signed source and place
the exact `source.snapshot` and `pre-execution-npos.norito` under `$LOCAL`.
Keep private artifacts on an isolated host.

For an isolated check before collecting approvals, pass a read-only view of
the retained payload, the lowercase hex of the public `source-review.norito`
and its digest from your own `commission-source` run. The command takes no
history prefix and writes only aggregate JSON. It does not repeat the archive
walk and approves nothing.

```sh
taira-verify-history --migration native-boundary-review "$LOCAL/source.snapshot" \
  "$SOURCE_REVIEW_HEX" "$SOURCE_REVIEW_SHA256"
```

The reader checks the exact replayed source, payload digest and original
clock. It verifies the retained journal, projected change, both multisig
identities for every historical occurrence, contract programs, manifests and
instance bindings. Repeat in a fresh process
and compare the reported digests independently. This narrow test cannot
restore a complete executable snapshot or authorize publication.

When A is fixed, repeat `taira-review-runtime` on the State at A. The runtime selection
contains the height A+1, so only this run gives the final file. Give the selection of the
reviewed trial as last argument:

```sh
taira-review-runtime "$LOCAL/source.snapshot" "$SNAPSHOT_SHA256" "$A" "$STAGING/runtime-final" \
  "$STAGING/runtime-trial/runtime-selection.norito"
```

It must print `differs_only_in_height=true`. If the two selections differ in anything else,
it writes nothing, and the review starts again. The first two files go into the package:
the selection and all 1,248 definitions. Have the release reviewers verify both
independently.

Then write `$LOCAL/runtime-qualification.evidence`, the same file on the four seats. It is
what people state about the tests of this release, in a fixed form:

```text
taira-runtime-evidence:v1
commit COMMIT
image SHA256 of iroha3d_taira
record SHA256 of result.json
definitions SHA256 of runtime-definitions.norito
rehearsal NAME HEIGHT SHA256 of the State that was converted passed log=SHA256
ran NAME passed=N failed=0 ignored=N log=SHA256
not-run NAME REASON
reviewed-by NAME SHA256 of the review
```

The first five lines stand once and fit the release. The other kinds follow in this order,
each sorted by its first value. NAME comes from a fixed list of 27 in
`taira-verify-history` (`commission/evidence.rs`): 2 rehearsals, 22 groups of tests and 3
reviews. **Each name stands exactly once, in its own kind or as `not-run` with a reason.** A
missing, unknown or repeated name is refused, and so is a failed test. A group with ignored
tests also needs a line `not-run NAME:ignored REASON`. At least one rehearsal, one group of
tests and one review must have taken place.

The operators' script `make_evidence.py`, which is not in this repository, writes the file. It
takes the package, the logs of both test runs from the clean commit of this release, and the
lines that only people can state: `rehearsal`, `not-run` and `reviewed-by`. It stops at a test
row that is missing, failed or has fewer tests than the runner wants. Keep the logs and the
lists of their digests with the release.

**No command can check that a test ran, that a log is real or that a reviewer read
something.** So the commands print every line in `runtime-signing.txt`, first what was not run,
and the page of operation 2 names it again. Each validator reads it before the signature of
operation 1, which binds the SHA-256 of the file. Operation 2 binds it once more.

```sh
verify_taira_cut commission-runtime-request "$SOURCE_REVIEW_SHA256" "$LOCAL" "$PACKAGE" "$STAGING/runtime-request"
verify_taira_cut commission-runtime-assemble "$SOURCE_REVIEW_SHA256" "$LOCAL" "$PACKAGE" "$RUNTIME_SIGNATURES" "$STAGING/runtime-receipt"
```

Each original seat must authorize the entire domain-separated `runtime-signing.bin` in its own
right. **Sign it only with the operators' script `seat-sign.py`,** with the purpose `runtime`.
"Review the choices before the run" below describes the script and has the complete command.
Never start the signer `taira-seat-sign` alone. Collect the four signatures in a separate
directory. Place the resulting canonical
`runtime-certificate.norito` under `$LOCAL`. The conversion installs exactly
these bytes under `runtime/taira_migration/certificate` with
an explicit absent predecessor, and operation 2 signs their digest. The
original five closed decisions stay
unchanged. The special receipt covers the one reviewed edge only. It cannot
supply an ordinary scheduled change, notice, support, or a Parliament vote.
Ordinary governance continues to apply to later changes.

##### Collect the consent of each contract author

This upgrade converts no contract program. The new release refuses every program of
the old network, because each names an earlier ABI. A contract keeps running only if
its original author supplies a complete image, built from source for the final
release, and consents to exactly that image. The cut itself waits for no author.

Name each supplied image after its original and place it in `$LOCAL/supplied-images`.
The name is the SHA-256 of the original's exact source manifest row, with the suffix
`.to`. The image must pass contract admission in this release, under the current ABI.

```sh
verify_taira_cut commission-consent-request "$SOURCE_REVIEW_SHA256" "$LOCAL" "$PACKAGE" \
  "$FIRST_HEIGHT" "$LAST_HEIGHT" "$UNTIL_MS" "$STAGING/consent-request"
verify_taira_cut commission-consent-assemble "$SOURCE_REVIEW_SHA256" "$LOCAL" "$PACKAGE" \
  "$FIRST_HEIGHT" "$LAST_HEIGHT" "$UNTIL_MS" "$CONSENT_SIGNATURES" "$STAGING/consents"
verify_taira_cut commission-consent-review "$SOURCE_REVIEW_SHA256" "$LOCAL" "$PACKAGE" \
  "$STAGING/consents" "$STAGING/consent-review"
```

**Before the requests go out, run the second and the third command once without any signature.**
Only the third one writes the list of the rows that no rule can convert, and each author must see
his rows before he signs. The empty folder needs the mode 0700:

```sh
mkdir -m 700 "$STAGING/no-signatures"
verify_taira_cut commission-consent-assemble "$SOURCE_REVIEW_SHA256" "$LOCAL" "$PACKAGE" \
  "$FIRST_HEIGHT" "$LAST_HEIGHT" "$UNTIL_MS" "$STAGING/no-signatures" "$STAGING/consents-none"
verify_taira_cut commission-consent-review "$SOURCE_REVIEW_SHA256" "$LOCAL" "$PACKAGE" \
  "$STAGING/consents-none" "$STAGING/consent-review-first"
```

The first line of this report says `inside_window=no_consent`. This set without a consent stays
in `$STAGING`. It never replaces the later one under `$LOCAL`.

The command also writes `archived-rows.txt`. At the end its report counts the rows of each
contract that no rule can convert: `UNREAD ROWS contract=ADDRESS rows=NUMBER`. **Send each author,
together with his request, the lines of the file that end with `detail="contract=ADDRESS"` for
each of his addresses, or the words "no such row".** He looks at them before he signs, and he
signs nothing for them. They go on byte for byte, under the old account names, and his new program
finds them like that. A line names the key and the SHA-256 of the row, not its content. If his
program cannot work with such a row, he does not sign but supplies another image, and that needs a
new request. If the report says `UNREAD ROWS are not known at this source`, the command fails:
nobody may take that for none.

A consent names the network, the original program and its manifest row, the supplied
image, the manifest that admission derives from it, and the SHA-256 digests of the
validator executable and its source manifest. It lists every address whose active
or suspended code is the original, with its owner, revision and the digest of the
complete lifecycle record. One changed byte in the image voids the consent. Nothing
here shows that the image behaves like the original. Its author alone vouches for that.

The two heights bound the source blocks at which the consent may be used, both
included, over at most 1,000 blocks. The source block's own time must also lie
between the time of the reviewed source and `UNTIL_MS` in Unix milliseconds, at
most 14 days later. The consent does not name the cut block. The four validators
alone fix it in their own signed records. Authors can therefore sign before the
network stops. Request and assemble the consents against the same earlier
authenticated source and the final executable.

The request directory holds three files for each supplied image, named after its
original. The `.txt` file explains the request in plain words. The author signs the
complete `.bin` and `.manifest.bin` files with Ed25519, each once, on the machine with the key
and only with the operators' script `author-sign.py`. The file `signing.py` must lie beside it:

```sh
shasum -a 256 author-sign.py
python3 -I author-sign.py "$REQUEST_DIR" "$ORIGINAL" "$IMAGE" "$AUTHOR_PUBLIC_KEY" "$OUTPUT_DIR" \
  --openssl "$OPENSSL"
```

`$OPENSSL` is the complete path of OpenSSL version 3 or later, for example
`/opt/homebrew/bin/openssl` on a Mac. The script refuses `/usr/bin/openssl` of macOS, which is
another program. Without `--openssl` it takes the first `openssl` of the search path.

**Compare the SHA-256 before the first start.** The operators give it to the author over another
channel than the files, for example by telephone, and he does not start a script with another
one. Older scripts with the same arguments exist, and they do not compare their text with the
bytes that they sign. The script knows the SHA-256 of `signing.py` itself. With `-I` Python
loads nothing from the folder or the variables of the person, and without it the script refuses.

It reads both files completely and shows every value that they sign on the author's terminal.
The `.txt` file is only compared with them: a page about other bytes is refused. `$IMAGE` is
the author's own copy of the supplied image. After the typed answer the script asks for the
private key without showing it. **He waits for that question:** what he types or pastes together
with the answer stands on the screen and is thrown away. The script cannot be paused. Ctrl-Z does
nothing, because a shell would show what is typed after it; Ctrl-C ends the script. So he has the
key at hand before he starts. The script gives the key only to OpenSSL, version 3 or later, and
refuses an `openssl` that another user of the machine can change. Memory dumps are switched
off for both programs. The script signs the bytes that it showed, verifies both signatures and
writes them under the same names with `.sig` in place of `.bin`. The second signature names no
network and no date: it can be used wherever exactly this program is deployed. The script says
so. Return the raw 64-byte signatures in one directory. Two
originals that share an author or an image still need their own consents. The request
lists every contract without an image, and assembly lists every absent author. A wrong,
unknown or incomplete set is refused. Place the resulting
`author-release-consents.norito` under `$LOCAL`. It is also valid with no author at all.

Repeat `commission-consent-review` against a later source, and again after any
new build. It names every void consent with its reasons. A different executable
or source manifest voids all of them. It also lists every program and address that
was added, removed or changed since collection, whether or not a consent covers it,
and fails if it finds anything. Its report grants no admission.

**After the stop run this command first, against the State at A, and make sure that every author
can be reached until operation 2 is signed.** If somebody has added an address for the same
program, the consent is void: the author's image would otherwise run at an address that he never
saw. Then he signs a new request, or every call of the contract is refused after the upgrade.

Compare the new `archived-rows.txt` with the one that went out with the requests. A new row that no
rule can convert voids no consent. **Send only the new lines to their author.** If his program
cannot work with one of them, he says so before operation 2.

##### Decide the treatment of every original contract

```sh
verify_taira_cut commission-dispositions "$SOURCE_REVIEW_SHA256" "$LOCAL" "$PACKAGE" \
  "$STAGING/dispositions"
```

This reads the authenticated source at the cut and the installed consents. It
writes one entry for every stored program that has a manifest.

| Treatment | Used for | After the upgrade |
|---|---|---|
| `retained-unbound` | A program that no address uses | The exact bytes are kept and never execute |
| `retained-bound-refused` | A program in use without a verified consent | Addresses, owner, state and program are kept, and every call is refused |
| `author-supplied` | A program in use with a supplied image and its author's verified consent | The addresses run exactly the image that the author approved |

Anybody could store a program on the old network without its manifest. Such a program has no row
here and no author to ask: it stays in the archive only, and the page of operation 2 counts it.
An address that names such a program is refused, and so is a manifest without its program.

Place `contract-dispositions.norito` and `retained-originals.norito` under
`$LOCAL`. The second file holds the exact program and manifest row of every
original, also where an image replaces it. The review of the choices below derives both
again and refuses a table that omits, repeats or invents an original, uses an image
without a consent, or treats a program in use as unused. It also refuses a target with
any other program, image manifest or address, or with a retained program that this
release would run. The validators may choose to refuse calls although an
author consented. Operation 2 signs the digest of this table, and the migration
certificate commits to that approval.

A trigger of a refused contract stays registered. A data trigger then refuses every
transaction that fires it, so people who never call the contract can be affected. For
example, if the trigger watches debits of an account, ordinary debits of that account
are refused. `contract-dispositions.txt` lists each such trigger with its address, owner,
entrypoint and effect. `commission-request` writes the same list into `refused-triggers.txt`
beside its page. The validators sign the number of its rows and its SHA-256. Read the list
before you decide to cut without an image.

Fee sponsor rules name a program by its exact hash and are carried unchanged. Sponsored
calls to a supplied image stop until the sponsor publishes a revision with the new hash.
`contract-dispositions.txt` names every rule that a supplied image ends. The same list is
`stopped-sponsor-rules.txt` beside the page, and the validators sign it in the same way.

##### Check the money that is still offline

```sh
taira-verify-history --migration offline-money "$LOCAL/source.snapshot" "$DONOR_SHA256"
```

This lists the amounts that the State at A still counts as offline, on the phones of
users. The cut is refused while such an amount is open. Only a list in
`$LOCAL/accepted-offline-money.txt` changes that, with one line
`SCHEME_HEX ASSET_HEX UNITS` for each accepted amount. Each line ends with a line feed.
Before the validators sign, this file alone decides whether the first conversion and
`commission-request` pass this check. Do not change it before `commission-approve`, which
builds the same choices again. The validators sign the same rows in operation 2. After that
the second conversion, the run and operation 4 take the amounts from the signed choices
only, and the file has no effect on them.

##### Choose the last old block

The operators' own freeze order (`FREEZE-ORDER.md`, not in this repository) lists every
condition on A. The programs refuse two kinds of A only after the network has stopped, so
look at them before the freeze:

- **The height.** A must not be one of the last four blocks of an epoch, for example 25,197
  to 25,200. The run would then need a beacon pulse, for which it has no signer, or would
  cross the change of the committee. The run refuses such an A.
- **Triggers that run without a transaction.** The run also refuses a State in which a time
  trigger or a pipeline trigger can still fire. Anybody can register one until the freeze.

##### Check the old records before the freeze

A restore after the cut reads the record of every old block. Show days before the freeze that
this release can read them all. Run this on each seat's host, on a private copy of that
seat's block store:

```sh
taira-cut-run records "$SEAT_ARCHIVE" "$STORE_COPY" "$SEAT_CONFIG" "$NODE_DIRECTORY" "$HEIGHT"
```

`$SEAT_ARCHIVE` is the folder `pq-finality` in `$NODE_DIRECTORY`, with `taira-history` in it.
`$STORE_COPY` must be another folder than the store that `$SEAT_CONFIG` names, and neither may
lie in the other. `$HEIGHT` is the last old block that both the archive and the copy hold. It
must be above 5,527. The step needs no signed choices, uses no key and writes nothing.

Its last line must be `records: all <height> records of heights 1 to <height> decode`. A
refusal names the first bad height. Do not freeze the network before it is explained. This
step compares the SCCP records by hash only. It replaces neither `check` nor a complete
restore.

##### Give the four seats the same policy settings

The State root holds policy settings from the node's configuration, so they must be equal on
the four seats before the conversion. Run both commands on each seat after the stop, as the
user who owns the configuration. Neither starts a node.

```sh
iroha3d_taira policy-sections --node-directory "$NODE_DIRECTORY" "$SEAT_CONFIG" > "$SEAT_POLICY"
iroha3d_taira policy-sections --compare "$POLICY_1" "$POLICY_2" "$POLICY_3" "$POLICY_4"
iroha3d_taira seat-config --policy policy.toml --backup "$BACKUP" "$SEAT_CONFIG"
```

`$NODE_DIRECTORY` is the absolute folder in which the service starts the seat's node,
`WorkingDirectory` of its unit. A relative policy folder in `$SEAT_CONFIG` counts from
there. Without the option such a folder is refused. Explain every `Note:` line before you
go on.

`--compare` must print `same`. An empty output means refused, never equal. `seat-config`
then writes the shared tables of `policy.toml` into the seat's file. Run it on one seat after
the other. `--backup` is required: the command first copies the old file to this path. A
rollback puts this copy back before the old release starts, because the new file has no
`genesis.file` any more.

- Write down one `$BACKUP` path for each seat before the first run, and give **the same path
  in every later run** for that seat. An existing copy of the old file is accepted. After an
  interrupted run a new path is refused, because the seat's file is no longer the old one.
- The path must lie in a folder that is only for these copies. It must not be named
  `live.toml` and must not lie in a seat's folder.
- **The copy holds the seat's key.** Remove it when the cut is confirmed or the rollback is
  done.

The last line on standard error speaks of this copy. Stop unless the exit code is 0 **and**
the line begins with `BACKUP-MADE:` or `BACKUP-FOUND:`.

| First word | Meaning |
|---|---|
| `BACKUP-MADE:` | This run made the copy |
| `BACKUP-FOUND:` | It was there and is the old file |
| `BACKUP-DOUBTFUL:` | It was there, but it may not be the old file. **The exit code is 0 all the same.** Stop |
| `BACKUP-REFUSED:` | It was not accepted. Keep the file, because it can be the only true old one |
| `BACKUP-NOT-CHECKED:` | The run ended before it looked at the file |

Repeat both forms of `policy-sections` afterwards. Each seat must get its first output again.

##### Convert the State at A

```sh
taira-verify-history --migration convert-state --node-directory "$NODE_DIRECTORY" \
  "$ARCHIVE_DIR" "$A" "$A_BLOCK_HEX" "$A_RESULT_HEX" "$SNAPSHOT_DIR" "$LOCAL" \
  "$RELEASE_CANDIDATE" "$SEAT_CONFIG" "$STAGING/converted"
```

Each seat converts its own State after operations 1 and 3 and before operation 2.
`$SNAPSHOT_DIR` holds the seat's own `snapshot.data` at A. `$RELEASE_CANDIDATE` is
`release-candidate.norito` of the runtime request. The command uses only the policy settings
of `$SEAT_CONFIG`, not its keys. `--node-directory` is needed only if a policy folder there
is relative. The command writes `converted.snapshot`, `source.world` and `values.json`.
Compare `values.json` between the four seats. If one value differs, nobody signs. Then place
the first two files under `$LOCAL`.

Use `taira-verify-history` from the release package, the same file on all four seats. Before
its first start compare the SHA-256 of the file with the row `taira-verify-history` in
`result.json`. The command prints the digest of the running program first, as
`program_sha256=…`. Compare that with the same row. Only this build, with the feature
`iroha_adoption_import/cut-run`, can compute `source.world`. Another build converts and
compares, writes nothing and ends with an error.

This first conversion may read the accepted offline money from the seat's own file
`$LOCAL/accepted-offline-money.txt`, because nothing is signed yet. After operation 2 a
second conversion takes the signed choices as one more argument:

```sh
taira-verify-history --migration convert-state --node-directory "$NODE_DIRECTORY" \
  "$ARCHIVE_DIR" "$A" "$A_BLOCK_HEX" "$A_RESULT_HEX" "$SNAPSHOT_DIR" "$LOCAL" \
  "$RELEASE_CANDIDATE" "$SEAT_CONFIG" "$STAGING/converted-again" "$LOCAL/authorization.norito"
```

It takes the accepted offline money from the signed choices only and does not read the
file. It refuses another last old block and another converted State than the signed ones.

##### Make the two transactions of the first new blocks

Do this after the conversion has passed on all four seats, and immediately before
`commission-request`. The network accepts a lifetime of at most 24 hours, and `vote` starts
only with at least six hours left on both. So `submit-first` must run in the first 18 hours of
a pair with 24. `commission-request` refuses a pair if one of the two has less than 8 hours
left. Below 18 hours it writes the request and one line `WARNING:` on standard error. The
warning is not on the page, because the page must be equal on all four seats. So look at the
terminal too, and compare the time in the line `The run refuses both transactions from` of the
page with the clock before you sign.

`taira-cut-transactions` opens no private key. Take it from the release package and compare its
SHA-256 with its row in `result.json`.

Check first, in the State at A, that the paying account exists and holds the two fees.

```sh
taira-cut-transactions build "$COMMIT" "$PUBLIC_KEY" "$ACCOUNT" \
  6TEAJqbb8oEPmLncoNiMRbLEK6tw 0.01 24 "$PAIR"
```

`$ACCOUNT` is the new address. Compare the printed creation time with a second clock. Copy
`$PAIR` to the machine with the key.

**The key file.** Nobody but the owner makes it, reads it or copies it. It is the Ed25519 key of
the account that pays, `operator@taira`, as an encrypted PEM file on the machine that holds
this key already (which machine that is: owner question 48, open). `$KEY_HEX` is the private
key as 64 hexadecimal digits, without a prefix.

Enter the commands in bash or zsh one by one, each after the last one has ended, never the
whole block at once: `read` would take the next command for the key. `$OPENSSL` is the complete
path of OpenSSL version 3 or later, for example `/opt/homebrew/bin/openssl` on a Mac.
`/usr/bin/openssl` of macOS is another program. The first command must print `OpenSSL` and the
version. `read` waits for the key. Enter it only then, and nothing of it appears. The next
command asks twice for a new password, and the last one for the same password:

```sh
"$OPENSSL" version
ulimit -c 0
umask 077
read -rs KEY_HEX
printf '302e020100300506032b657004220420%s' "$KEY_HEX" | xxd -r -p \
  | "$OPENSSL" pkey -inform DER -aes256 -out "$KEY_PEM"
unset KEY_HEX
"$OPENSSL" pkey -in "$KEY_PEM" -pubout -outform DER | tail -c 32 | xxd -p -c 64
```

The last command must print the 64 digits of `$PUBLIC_KEY` after `ed0120`, in lowercase. The
key never stands in an argument, in the history of the shell or in an unencrypted file. An
encrypted file begins with `-----BEGIN ENCRYPTED PRIVATE KEY-----`.

**The two signatures.** Only the operators' script `owner-sign.py` makes them. It is not in
this repository, and `signing.py` must lie beside it. Compare the SHA-256 of the script with
the table in the operators' run sheet first, each time. Do not start it if they differ:

```sh
shasum -a 256 owner-sign.py
python3 -I owner-sign.py "$PAIR" "$PUBLIC_KEY" "$KEY_PEM" "$SIGNATURES" "$PROGRAM" \
  "$PROGRAM_SHA256" --openssl "$OPENSSL"
```

The key signs 32 bytes for each transaction, and they say nothing to a reader. `$PROGRAM` is
`taira-cut-transactions` for this machine. The script reads each message once and lets
`$PROGRAM show` compute the same bytes again from the pair. If they differ, it stops. Then it
shows the whole text and both messages on the terminal: compare the old and the new address,
the release commit, the fee and the times. After the typed answer `sign both transactions`
OpenSSL signs exactly the bytes that were read. The script verifies both signatures with
`$PUBLIC_KEY` and writes `1.sig` and `2.sig` into the new folder `$SIGNATURES`.

The script reads only the first line of `$KEY_PEM`, and it refuses a file that is not encrypted
or that another user may read. (Working choice, owner question 67: the owner could also type the
key at a hidden prompt, without a file.) OpenSSL alone opens the key, and OpenSSL asks for the
password, once for each signature. Nothing that is typed appears from the typed answer until both
signatures exist. **Wait for the question of OpenSSL:** what is typed or pasted together with the
answer stands on the screen and is thrown away. This script cannot be paused either. It refuses `/usr/bin/openssl` of macOS and every `openssl` that another
user of the machine can change. Memory dumps are switched off for both programs.

**If the machine with the key is a Mac,** the program of the package does not run there. One
person builds `taira-cut-transactions` for it from the signed release commit with the feature
`native-successor`. A second person who did not build it runs `show` with the program of the
package on a Linux host, over a copy of the same `$PAIR`, and sends the SHA-256 of the output.
On the Mac the output must have the same SHA-256:

```sh
taira-cut-transactions show "$PAIR" "$PUBLIC_KEY" | openssl dgst -sha256
```

Only then write down the SHA-256 of the Mac program as `$PROGRAM_SHA256`. No signed record
names it. The programs of the package check both transactions again: `finish`, every seat's
importer and `taira-cut-run`.

Copy the two signatures back and join them with the program of the package:

```sh
taira-cut-transactions finish "$PAIR" "$SIGNATURES/1.sig" "$SIGNATURES/2.sig" "$PUBLIC_KEY" "$SIGNED"
```

Put `cut-transaction-1.bin` and `cut-transaction-2.bin` from `$SIGNED` under `$LOCAL` on every
seat, the same bytes on all four.

When `finish` has ended without an error, the owner deletes `$KEY_PEM`. Nobody needs it again
for this pair. A new pair needs new signatures, and then the owner makes the file again.

##### Review the choices before the run

Operation 2 is the last human decision. Everything that the run may do is fixed here, and
the run follows it without another question.

After independent qualification and authorization, populate the local
evidence directory with the files that are required before operation 2.
Keep the qualification evidence and contract approvals there. The verifier
recomputes all three target contract stores and verifies the exact stored
runtime certificate against the reviewed package. The request checks the
converted State at A, on which no block has run, with its installed controller
store, keyed State, runtime closure and implementation support. It also checks the
offline money, both lane tables, the reserved multisig proposals and the two signed
transactions, and it pins the release.

The request compares `source.snapshot` with `converted.snapshot` once more: accounts,
balances, permissions, roles, stakes and the offline ledger. For every asset the sum of the
balances must equal the registered supply in both States. The comparison gives one digest
over money and one over obligations, and the validators sign both. In the signed text they
stand under "Compared in the old and the converted State". No prepared list of rows takes
part. The history digests come from the archive.

```sh
verify_taira_cut commission-request "$SOURCE_REVIEW_SHA256" "$LOCAL" "$PACKAGE" \
  "$STAGING/choices-review"
```

`commission-request` writes the request, its page `commission-request.txt` and five complete
lists into the new folder. The request takes no block or result of A+1. If the programs or a
transaction must change after the signature, see "Sign once more for the same A" below. If the
State must change, the cut starts again.

Each of the four validators must reproduce and review the exact
`commission-request.bin` bytes and `release-candidate.norito` independently.
`commission-request.txt` explains the same request in plain words and starts with the
height and hash of A. It names every signed value, also the digests of the two
transactions, of the release descriptor and of the programs in it, and what the people who
tested them did not run. Another `taira-verify-history` than the one of the release refuses to
write it.

**What happens to other people's rows** stands in five parts of the page, always all five. Each
says the rule, gives one line for each table and reason with the number of rows and of owners,
and shows one by one only rows of the genesis accounts and of the account that pays for A+1 and
A+2. Rows without an owner count in `without_owner=`. The complete list is a file beside the
page:

| Part of the page | Complete list | What it means |
|---|---|---|
| Stake of other accounts | `returned-stakes.txt` | Stake that another account holds with a validator, bonded or waiting for withdrawal, returns in full to that account. A validator without an office that registered after the genesis is removed, and its own stake returns too (working choice, owner question 56) |
| Proposals of the Parliament that stay in the archive | `archived-proposals.txt` | No decision about them took effect: nobody decided, or Parliament rejected them, or the decision could not be carried out. They hold no money. The new State does not hold them. Their authors can propose again |
| Rows of ordinary accounts that stay in the archive | `archived-rows.txt` | Unfinished uploads, ended leases and similar rows that this release cannot take over. They hold no money and no item. A name that only such a row held is free again. A few rows stand under `THE NEW STATE HOLDS THESE ROWS TOO`: rows of a contract that no rule can convert, counted for each contract, and committees that never took office |
| Triggers that call a refused contract | `refused-triggers.txt` | See "Decide the treatment of every original contract". The validators sign this list |
| Sponsor rules that end | `stopped-sponsor-rules.txt` | See the same section. The validators sign this list |

Each part ends with a line `In numbers:`, which holds the number of rows and the SHA-256 of the
complete list. `shasum -a 256 FILE` must give the same SHA-256. An empty list is an empty file.
All of it must be equal on the four seats. Anybody could add such rows on the old network, so a
list can be long. If it has many more rows than at the rehearsal, read the complete list before
you sign. The importer's part of the page never has more than 400 lines.

The lanes follow, with one row for every lane incarnation that
ever existed up to A. Run `commission-lanes` with one seat's store root, which contains
`native-contexts`, and its lane stores to write `continuing-lanes.norito`. The lane reader of
the release verifies every old frame. The separate `lane-table` command writes `continuing-lanes-verified.norito` with its own
code. Place both files in the evidence directory. Every seat repeats this with its own
stores and must get the same bytes.
The command refuses the request unless both files are equal, and unless the State stands
at the last block of every lane that is still active. The validators sign the rows and
their digest. A row also counts the transactions that a lane certified and no State ever
executed.
The approval request has its own signing domain. Supply the detached
BLS-normal signatures over the complete request as raw files `0.sig`
through `3.sig` in source committee order. Use an independent directory
for this set. The importer never loads a private key.

`taira-seat-sign` makes one such signature on a seat's own host. It opens the seat
configuration with the node's own reader and takes the inline `private_key`. It refuses a
configuration with `private_key_file`, `extends`, `profile` or `data_dir`, because the key
could then come from another place. It accepts only the four commissioning requests and the
finished snapshot at A+1. It reads every object completely, prints each signed value on
standard error before it opens the key, and writes only the signature.
Build it from the release commit with `taira_release.py prepare --with-seat-signer`. The
release descriptor holds its digest, and `commission-request.txt` shows it.

**Sign with the operators' script `seat-sign.py`,** which is not in this repository. The file
`signing.py` must lie beside it: the script knows its SHA-256 and refuses another version. It
asks a person before it calls the signer, and it does more than the signer alone:

- It compares the text of the signer byte for byte with the text that a second program, in
  JavaScript, wrote into the reviewed summary of the same request. One different byte stops
  it before anybody is asked.
- It takes the page that this seat's own importer wrote beside the request. The first line of
  the page names the purpose, the network and the SHA-256 of the request, and the lines of the
  signer follow. A request without its own page is refused, and so is a page without the fixed
  lines of its operation or with more than 400 lines from the importer. For operation 2 the five
  lists must lie beside the page, with the number of rows and the SHA-256 that the page names.
  The two lists that the validators sign must also be those in the text of the signer.
- It shows the summary, the text of the signer and the words of the importer, and asks on the
  terminal of the seat itself. Without a terminal nobody is asked and nothing is signed. A
  redirected or piped output does not hide the texts. Purpose, height and hash of A and the
  SHA-256 of the request and of the page stand once more directly before the question. **The
  four validators compare the SHA-256 of the page with each other before anybody answers.** A
  seat with another page has another State, another list or another program.
- It signs only after the typed answer `sign PURPOSE SLOT` and keeps the signer's complete
  output beside the signature. Memory dumps are switched off for the script and the signer.

**Before each start compare the SHA-256 of the script** with the table in the operators' run
sheet, and start it with `python3 -I`. The table gets its values after the last review of the
scripts. A script with another SHA-256 is not started. That of `seat-sign.py` covers
`signing.py` too. With `-I` Python loads nothing from the folder or the variables of the
person, and without it the script refuses:

```sh
shasum -a 256 seat-sign.py
```

Operation 1 has the purpose `runtime`, operation 2 `release`, operation 4 `migration`. The
summary `REQUEST.summary.txt` lies beside the request. `$PAGE` is the `.txt` file that the
importer wrote with it:

```sh
python3 -I seat-sign.py runtime "$STAGING/runtime-request/runtime-signing.bin" \
  "$REQUEST_SHA256" "$SUMMARY_SHA256" "$STAGING/runtime-request/runtime-signing.txt" \
  "$SLOT" "$VALIDATOR_PUBLIC_KEY" "$SEAT_CONFIG" "$SIGNER" "$SIGNED/runtime"
python3 -I seat-sign.py release "$STAGING/choices-review/commission-request.bin" \
  "$REQUEST_SHA256" "$SUMMARY_SHA256" "$STAGING/choices-review/commission-request.txt" \
  "$SLOT" "$VALIDATOR_PUBLIC_KEY" "$SEAT_CONFIG" "$SIGNER" "$SIGNED/release-1"
```

Use one folder `$SIGNED` for all signatures of a seat, with a new folder in it for each. The
script reads the records there to find out what this validator has signed before. If a folder
holds a signature without a complete record, it stops for every purpose: nobody knows then what
was signed. **So keep every `record.txt` and its folder, also if its signature must go.** Then
delete only `SLOT.sig`. Collect the signatures of the other seats in another place.

The first choices must name the release of the last operation 1 that this validator signed. The
script finds that in the record of operation 1 and refuses another release. So a seat that still
has an old `$LOCAL` or `$PACKAGE` cannot sign old choices by mistake.

The second program is no second opinion about the rules. Its code and its libraries are
separate, but its rules were copied by hand from the importer. It finds a fault in one of the
two programs. A rule that is wrong in both passes.

**Each validator signs each purpose once for this A:** operation 1, operation 2, operation 4
and the snapshot. Keep the output of the signer. A request for a second signature of the
same purpose over other bytes means stop. The only exceptions are the four cases in "Sign once
more for the same A" below. If A changes, all earlier signatures for the old A are void,
everything is signed again, and `$LOCAL` is a new folder.

The script starts these two commands. `show` takes the arguments of the signature without
`$SEAT_CONFIG` and `$NEW_SIGNATURE`. It needs no key, prints every value that the signature
covers and writes no file. The second command prints the same text again before it opens the
key:

```sh
taira-seat-sign show release "$REQUEST" "$REQUEST_SHA256" "$VALIDATOR_PUBLIC_KEY"
taira-seat-sign release "$REQUEST" "$REQUEST_SHA256" "$VALIDATOR_PUBLIC_KEY" \
  "$SEAT_CONFIG" "$NEW_SIGNATURE"
```

Check every seat long before the cut. This signs nothing and writes no file. It prints
`OK`, or one constant refusal:

```sh
taira-seat-sign check "$VALIDATOR_PUBLIC_KEY" "$SEAT_CONFIG"
```

```sh
verify_taira_cut commission-approve "$SOURCE_REVIEW_SHA256" "$LOCAL" "$PACKAGE" \
  "$APPROVAL_SIGNATURES" "$STAGING/approved"
```

The verifier rebuilds the request and checks each signature against its
authenticated slot. It writes `authorization.norito`, which holds the choices with their
four signatures, and `release.norito`. Place both under `$LOCAL` on every seat. It writes
no request for operation 4, because no new block exists yet. The signatures of
operation 4 must cover the separate migration statement. Keep the two signature
sets apart. This workflow cannot
authorize new runtime rules, replace contract author approval, commission a
voting transition or certify either successor block.

##### Sign once more for the same A

| Case | Way |
|---|---|
| Operation 2 has **four** signatures | "Replace the choices for the same A" below, with `--replaces` |
| Operation 2 has one to three signatures, the rest will not come, and the programs stay | `--instead-of`, first case here |
| Operation 2 has one to three signatures, and the **programs** must change | First complete the set, then "Replace the choices", second case here |
| Operation 1 must change, and nobody has signed operation 2 | `--instead-of`, third case here |

The four agree on the case over another channel first. `--instead-of` takes the SHA-256 of the
request that the validator gives up. It must be the last one in his own records, and his
`SLOT.sig` for it must be deleted before. A request that was given up can never be signed again.

**An incomplete set of operation 2.** Two complete sets for the same A would be two decisions,
and nothing can repair that. So this is allowed only if both are true:

- At least one validator, whom you can name, has not signed the old request and says that he
  never will.
- All its detached signatures `SLOT.sig` are deleted on every machine, also where they were
  collected. `record.txt` and its folder stay.

```sh
python3 -I seat-sign.py release "$STAGING/choices-new/commission-request.bin" \
  "$REQUEST_SHA256" "$SUMMARY_SHA256" "$STAGING/choices-new/commission-request.txt" \
  "$SLOT" "$VALIDATOR_PUBLIC_KEY" "$SEAT_CONFIG" "$SIGNER" "$SIGNED/release-new" \
  --instead-of "$GIVEN_UP_REQUEST_SHA256"
```

If the request that is given up already replaced complete choices, the new one replaces the same
ones. Then give both options. A validator who has not signed the old request signs the new one
without this option.

**What may change this way:** the two transactions, the consents with the contract table, the
lanes and the accepted offline money. After any other change than one of the transactions run
`convert-state` again on all four seats. The programs and their evidence may not change, because
operation 1 names them.

**After `commission-approve` the four compare the SHA-256 of their `authorization.norito`.**
`check` prints the same value as `choices=` in its last line. If one seat has another value,
stop: somebody kept old signatures, and two complete sets can exist.

**Operation 2 has one to three signatures and the programs must change.** Neither `--instead-of`
nor another operation 1 helps here, because the first choices must name the programs of
operation 1, and nobody who has signed operation 2 makes operation 1 again. So complete the set
that nobody will use, and replace it:

1. The other validators sign the old request too. All four know that it is only to be replaced.
2. `commission-approve`, and `authorization.norito` and `release.norito` into `$LOCAL` on every
   seat. **Nobody starts `check` or `vote` with it.**
3. "Replace the choices for the same A" below, with the corrected programs.

This is safe, because no seat votes for a block before `vote` starts, and complete choices can be
replaced only once, so there is one chain and never a second decision.

**Operation 1 once more,** for example because a program has a fault that shows before
operation 2. The script allows it only as long as this validator has signed no operation 2 for
this A, and the importer only while `$LOCAL` holds neither `authorization.norito` nor
`replaced`. The order, with the new `$PACKAGE`:

1. Run the tests of the corrected programs again and write a new `runtime-qualification.evidence`
   for the new commit into `$LOCAL`, the same file on the four seats. The evidence of the old
   programs is refused in the next step.
2. `commission-runtime-request`. Each validator who signed the old request signs the new one with
   `--instead-of`. Then `commission-runtime-assemble`.
3. Put the new `runtime-certificate.norito` into `$LOCAL` on every seat in place of the old one.
4. If an author signed operation 3: `commission-consent-request` and everything after it again.
   Each consent names the release too, so the old signatures of the author do not count for the
   new one. Put the new `author-release-consents.norito` into `$LOCAL` on every seat, then run
   `commission-dispositions` and put its two files there as well.
5. `convert-state` again on all four seats, with a new output folder. Compare `values.json`
   again. Then put the new `converted.snapshot` and `source.world` into `$LOCAL` in place of the
   old ones.
6. For a new commit, or if less than 18 hours are left: a new pair of transactions.
7. Only then `commission-request`.

##### Replace the choices for the same A

A pair of transactions can expire, and a program can have a fault. Then the four validators can
sign operation 2 again for the same A. The new choices hold the SHA-256 of the replaced
`authorization.norito` in the signed field `replaces`. In the first choices it is zero. Each
choices can be replaced once by the next ones. So there is one chain and no fork, and nobody
can go back.

This needs the complete replaced choices, with four signatures. For fewer see the section above.

Only these may change: the programs of the release with their commit, build record, review and
evidence, and each of the two transactions. **Everything that shapes the State at A stays
equal:** A, the conversion, operations 1 and 3, the contract table, the lanes, the settings and
the definitions. Operations 1 and 3 name the programs of the first choices and are not signed
again. If anything else must change, this is the wrong way.

**For corrected programs,** first run the tests again and write a new
`runtime-qualification.evidence` for the new commit. The signed field `evidence` holds its
SHA-256. If there is no time for all groups, write `not-run NAME REASON` for each group that did
not run. Say it openly to the other three. The page shows these lines to every validator before
the signature. If only a transaction changes, the evidence stays the same file.

**The new choices need two living transactions,** also if only a program is corrected.
`commission-request` refuses a transaction with less than 8 hours left, and `vote` starts only
with six hours left for every new block that is not final on all four seats. A transaction that
lives long enough can stay. A pair that names a new commit is new. The 8 hours count for both
transactions also if A+1 is final already, because `commission-request` does not know which
blocks are final. Then the owner signs a new pair as well. A+1 keeps its old transaction, and
the new one for A+1 is never handed in.

1. All four validators confirm the replacement and its reason to each other over another channel.
2. Stop `vote` on all four seats, before and after the order. **Keep every `$RUN` and every
   signing record.** The agreement of the four seats rests on them. `vote` refuses a record that
   is behind its marks. `iroha3d_taira signing-records check` only prints what the record holds.
3. Move `authorization.norito` and `release.norito` from `$LOCAL` into the new folder
   `$LOCAL/replaced/<SHA-256 of authorization.norito>`, and copy
   `runtime-qualification.evidence` there. Do it on every seat. For corrected programs then put
   the new evidence file into `$LOCAL`.
4. **Delete every other copy of the replaced choices and of their signatures on every seat:**
   the folder of `commission-approve` and each detached signature. In the folders of
   `seat-sign.py` delete only `SLOT.sig`. **`record.txt` and its folder stay,** because the
   script proves the chain from them. The three files in `$LOCAL/replaced/<SHA-256>` stay too.
   No program takes them as the present choices. Delete also the file of each replaced
   transaction, except of one that the new choices name again. A seat that finishes an old block
   does not need it, because the block carries its transaction.
5. For a new pair repeat "Make the two transactions of the first new blocks". For corrected
   programs give `build` the new `$COMMIT`. The owner makes the key file again and signs. Put
   both files under their old names into `$LOCAL` on every seat, the same bytes on all four:
   `cut-transaction-1.bin` and `cut-transaction-2.bin`.
6. Run `commission-request`, review it, and sign it with the two values that name what is
   replaced. The page says which number the choices have in the chain and lists every
   difference:

```sh
python3 -I seat-sign.py release "$STAGING/choices-2/commission-request.bin" \
  "$REQUEST_SHA256" "$SUMMARY_SHA256" "$STAGING/choices-2/commission-request.txt" \
  "$SLOT" "$VALIDATOR_PUBLIC_KEY" "$SEAT_CONFIG" "$SIGNER" "$SIGNED/release-2" \
  --replaces "$REPLACED_SHA256" "$LOCAL/replaced/$REPLACED_SHA256/authorization.norito"
```

`seat-sign.py` refuses unless the typed SHA-256 is the signed one and the replaced file holds the
last signature that this validator made for this A. It says which choices are replaced, and its
record holds both. Go on with `commission-approve`, then with `check` on all four seats as below,
then with `vote` and the same `$RUN`. At the first start with new choices `vote` asks for the
replaced SHA-256 again. Before the order `submit-first` follows as usual. After the
order there is no second `submit-first`: the old order counts, and the seats go on at once.

**Before the order** the pair needs six hours again. **After the order** there is only a way
forward:

- **New choices may always name new transactions that are still alive,** whatever the signing
  records hold. No seat needs a statement of another seat for that.
- A block without a certificate must have the transaction of the present choices.
- A block with a Prepare certificate or a commit certificate may also have the transaction that
  earlier choices of the same chain name for this height. So if an old certificate appears, from
  anybody and at any time, the seats finish that block with its old transaction. If none
  appears, the new transaction goes in.
- If A+1 is final, the corrected programs execute it again before any vote. They must get the
  same result and root as its certificate. Otherwise they refuse, and this section has no way
  out: stop on all four seats and decide together.
- **Never set the clock of the host back,** also not to save a pair that has expired. Sign new
  choices.

A replaced transaction has a valid signature until its lifetime ends. Whoever has a copy can
send it after A+2. It then writes one more log entry, and the owner pays its fee. Nothing can
call it back, so delete every copy.

##### Try the change, then run it

`taira-cut-run` must be the program whose digest the release descriptor holds. It accepts
only the signed choices. Its usage text explains every argument. Every step except
`submit-first` takes `$NODE_DIRECTORY`, the same folder as above. `$SEAT_ARCHIVE` is the
folder `pq-finality` in `$NODE_DIRECTORY`. **It is not `$ARCHIVE_DIR`:** that one is
`pq-finality/taira-history`, the folder that `taira-verify-history` reads. `$SEAT_STORE` is
the seat's block store and `$RUN` a private folder for the run. `$SEAT_CONFIG` must have
mode 0600. `$BOARD` is one private folder that the four seats share on their host (working
choice, owner question 32).

```sh
taira-cut-run check "$LOCAL" "$SEAT_ARCHIVE" "$SEAT_STORE" "$SEAT_CONFIG" "$NODE_DIRECTORY" \
  "$RUN" "$SNAPSHOT_DIR" "$SNAPSHOT_SIGNATURES" "$PROOF_OF_A" "$VOTE_TIME"
taira-cut-run vote "$LOCAL" "$SEAT_ARCHIVE" "$SEAT_STORE" "$SEAT_CONFIG" "$NODE_DIRECTORY" \
  "$RUN" "$SNAPSHOT_SIGNATURES" "$BOARD" "$ADDRESS_1" "$ADDRESS_2" "$ADDRESS_3" "$ADDRESS_4"
taira-cut-run submit-first "$BOARD"
taira-cut-run finish facts "$LOCAL" "$SEAT_ARCHIVE" "$SEAT_STORE" "$SEAT_CONFIG" \
  "$NODE_DIRECTORY" "$RUN" "$CURRENT_DIR" "$SNAPSHOT_SIGNATURES" "$STAGING/made"
```

- **Collect the four files `snapshot.sig` of A before `check`.** `$SNAPSHOT_SIGNATURES` is a
  private folder with these files as `1.sig` through `4.sig`, in the order of the signed choices.
  `check`, `vote` and `finish facts` take the same folder. `check` verifies all four, and `vote`
  does it again before the order. If a step names one of the files, copy it again from that
  validator. If it is the right file, this validator signed another snapshot at A: compare its
  `snapshot.data` with the other three, and do not give the order. After it nothing could cure
  this.
- `check` tries the change on every seat. **Start it on one seat after the other:** the next one
  when this one says so or has ended, because its first part needs memory for the State and up to
  three complete texts of it. Then each seat waits. **When all four wait, press Return on all four
  at the same moment.** In `vote` the four seats execute on one host at once, so only then does
  the measured time count. It warns above 3 seconds and refuses from 6 seconds on. If it names a
  setting that is too small, change it in this seat's `$SEAT_CONFIG` and run `check` again. It
  needs no key and writes no facts. It executes A+1 only: A+2 needs the votes for A+1 (working
  choice, owner question 30). `$PROOF_OF_A` is one proof file of A, `taira-history/<A>.norito` of
  any seat. **Copy the same file to all four seats.** Two seats can hold different valid proofs
  of A, and then their trials differ. `$VOTE_TIME` is the planned time of `vote` in UTC, for
  example `2026-12-28T06:30:00Z`, the same for all four seats: A+1 also does what fell due since
  A. The last line is `ready choices=… proof_a=… trial=…`. Compare it between the four seats in
  this order:
  1. `choices`. If it differs, one seat has another `$LOCAL`. Stop.
  2. `proof_a`. If it differs, the seats did not use the same proof file. Copy one file to all
     four and run `check` again. `trial` says nothing until then.
  3. `trial`. If only this differs, a State, a setting or the program really differs. Stop. Do
     not vote.
- `vote` uses the seat's own key. Before `submit-first` start it on one seat after the other: the
  next one when this one prints `waiting`. After `submit-first` start a stopped seat at once and
  wait for no other. It runs on all four seats until A+2 is final. **Nobody deletes a file or
  folder whose name begins with `<folder of the signing records>.taira-cut-run`** before the new
  nodes of all four seats run. The marks and the new blocks lie there.
- `submit-first` is one command for the whole network, while the four seats wait in `vote`.
  Before it everything can be undone: stop `vote` on all four seats first, and only then run the
  launcher's `give-back` on each of them. **After it there is only a way forward.**
- `finish facts` needs no key. Start it on one seat after the other: the next one when this one
  has ended. `$CURRENT_DIR` holds the two certified proofs: the folder `pair` below `$RUN` of one
  seat, copied to all four.

`finish facts` writes `run-facts.norito`, `target.snapshot`, `target.world` and
`target.context` into the new folder and into `$LOCAL`. The facts are not signed. It prints
their SHA-256, which must be equal on the four seats. If it differs, stop. No seat signs
operation 4 before `finish facts` has ended without an error on that seat.

##### Approve a later release

A release after the migration repeats none of the steps above. It needs no source
archive, runtime authorization, contract table or migration certificate.

```sh
taira-verify-history --migration commission-successor-request \
  "$RUNNING" "$APPROVAL_SHA256" "$RUNNING_PACKAGE" "$PACKAGE" "$STAGING/successor-request"
taira-verify-history --migration commission-successor-approve \
  "$RUNNING" "$APPROVAL_SHA256" "$RUNNING_PACKAGE" "$PACKAGE" "$SIGNATURES" "$STAGING/successor"
```

`$RUNNING` holds the approval and `release.norito` of the release that runs now. Each
validator selects that approval by its own reviewed SHA-256. `$RUNNING_PACKAGE` holds
the runtime selection and definitions of that release. `$PACKAGE` describes the new
executable in the same way as before. The four validators sign the complete
`successor-request.bin` under its own domain.

If the new release keeps the present rules, this approval is the only signed object. If
it needs new rules, add the exact scheduled change as `runtime-change-set.norito`. The
command checks that the change leads from the present rules to the new ones. It also
requires that the new executable runs both, because it starts before the change takes
effect. Governance must still schedule that change on chain, each running validator
must attest its support, and the chain activates it at its effective height. Compare
the present selection with the live chain before signing. This command does not read it.

This approval uses the validators' BLS-normal keys. After the voting change another
roster is needed, and the command refuses other key types.

##### Certify the migration

Operation 4 confirms the facts of the run and asks for no new decision. All its commands
need the `native-successor` build, because they check the offline money against the signed
choices. Its objects carry the type names `TairaCutEvidenceV1`, `TairaCutStatementV1` and
`TairaCutCertificateV1` in their headers. The names from before the split of choices and
facts are refused. Each seat first checks its own run and writes the request:

```sh
verify_taira_cut commission-facts "$SOURCE_REVIEW_SHA256" "$LOCAL" "$CURRENT_DIR" "$STAGING/facts"
```

The command compares the facts with the signed choices, the two certified blocks,
`target.snapshot`, `target.world` and `target.context`. It writes `run-facts.norito`,
`taira-migration-evidence.norito`, `migration-request.bin` and `migration-request.txt`. It
refuses to start without the signed operation 2. All four seats must get the same SHA-256
of `migration-request.bin`.

Each seat signs with two additional inputs: the signed choices, and `run-facts.norito` from
its own run. The signer refuses a statement that repeats another choice than the four
validators signed, or that names other facts than this seat's run. The script also refuses
choices that do not hold the last signature of this validator for operation 2, so replaced
choices cannot pass here. Sign with the page that `commission-facts` wrote and with both files:

```sh
python3 -I seat-sign.py migration "$STAGING/facts/migration-request.bin" \
  "$REQUEST_SHA256" "$SUMMARY_SHA256" "$STAGING/facts/migration-request.txt" \
  "$SLOT" "$VALIDATOR_PUBLIC_KEY" "$SEAT_CONFIG" "$SIGNER" "$SIGNED/migration" \
  "$LOCAL/authorization.norito" "$LOCAL/run-facts.norito"
```

The script starts these two commands:

```sh
taira-seat-sign show migration "$STAGING/facts/migration-request.bin" "$REQUEST_SHA256" \
  "$VALIDATOR_PUBLIC_KEY" "$LOCAL/authorization.norito" "$LOCAL/run-facts.norito"
taira-seat-sign migration "$STAGING/facts/migration-request.bin" "$REQUEST_SHA256" \
  "$VALIDATOR_PUBLIC_KEY" "$SEAT_CONFIG" "$NEW_SIGNATURE" "$LOCAL/authorization.norito" \
  "$LOCAL/run-facts.norito"
```

Review the block hash and result of A+1 and of A+2 independently and pass all four. Two
runs could make two different valid blocks A+2, so the pins of A+1 alone are not enough.
Compute the following outputs privately. All four commands open both certified blocks in
`$CURRENT_DIR`, right after the pins. The tool consumes votes and attestations only as
public verification inputs and never opens a signer.

```sh
verify_taira_cut evidence "$LOCAL" "$A1_BLOCK" "$A1_RESULT" "$A2_BLOCK" "$A2_RESULT" \
  "$CURRENT_DIR" "$STAGING/taira-migration-evidence.norito"
verify_taira_cut statement "$LOCAL" "$A1_BLOCK" "$A1_RESULT" "$A2_BLOCK" "$A2_RESULT" \
  "$CURRENT_DIR" "$STAGING/statement.bin"
verify_taira_cut assemble "$LOCAL" "$A1_BLOCK" "$A1_RESULT" "$A2_BLOCK" "$A2_RESULT" \
  "$CURRENT_DIR" "$SIGNATURE_DIR" "$STAGING/taira-migration-certificate.norito"
verify_taira_cut boundary "$LOCAL" "$A1_BLOCK" "$A1_RESULT" "$A2_BLOCK" "$A2_RESULT" \
  "$CURRENT_DIR" "$STAGING/taira-migration-certificate.norito" "$STAGING/taira-encoding.norito"
```

The evidence and the statement must equal the files that `commission-facts` wrote, byte
for byte. Put three files into one folder `$COMMISSION`, under exactly these names:
`migration-request.bin`, `taira-migration-evidence.norito` and
`taira-migration-certificate.norito`. The run reads all three by these names. The node and
the verifier of the operators read the last two.

The signature directory holds four raw signatures named `0.sig` through
`3.sig` over the complete statement. Each seat must verify its own evidence
and release before it attests. The boundary command requires full native
decisions A+1 and A+2 under decimal filenames ending in `.norito`. It checks
their normal certificates and continuity before producing the pin. Retain
the original decisions and isolated restore rehearsal separately.
Hashing manifests or snapshots does not verify their authorization. None of
these commands produces a successor block, a candidate snapshot, a signer
enrollment or a live upgrade.

##### Sign the finished snapshot at A+1

After operation 4, first complete the seat's own store. `$COMMISSION` is the folder with the
three files of operation 4, and `$STAGING/made` is the folder that `finish facts` wrote:

```sh
taira-cut-run finish store "$LOCAL" "$SEAT_ARCHIVE" "$SEAT_STORE" "$SEAT_CONFIG" \
  "$NODE_DIRECTORY" "$CURRENT_DIR" "$STAGING/made" "$COMMISSION" "$SNAPSHOT_STORE"
```

It installs the evidence, the certificate and the boundary pin in the seat's archive, adds
A+1 and A+2 to its store and writes the snapshot. It prints `GENERATION`, the folder of this one snapshot in
the seat's snapshot store, still without `snapshot.sig`, and `SIGNING_DIGEST`. The digest
must be equal on the four seats.

**Working choice. The owner has not decided this step (owner question 25).** A start
accepts only a signed snapshot. `finish` holds no key, and the node, which signs every other
snapshot, cannot start before this one is signed. The working choice is that the seat signer
does it on each seat, again through `seat-sign.py`, with request, summary and page of
operation 4:

```sh
python3 -I seat-sign.py snapshot "$STAGING/facts/migration-request.bin" \
  "$REQUEST_SHA256" "$SUMMARY_SHA256" "$STAGING/facts/migration-request.txt" \
  "$SLOT" "$VALIDATOR_PUBLIC_KEY" "$SEAT_CONFIG" "$SIGNER" "$SIGNED/snapshot" \
  "$GENERATION" "$SIGNING_DIGEST" "$STAGING/taira-migration-certificate.norito"
```

The script starts these two commands:

```sh
taira-seat-sign show snapshot "$GENERATION" "$SIGNING_DIGEST" "$STAGING/facts/migration-request.bin" \
  "$STAGING/taira-migration-certificate.norito" "$VALIDATOR_PUBLIC_KEY"
taira-seat-sign snapshot "$GENERATION" "$SIGNING_DIGEST" "$STAGING/facts/migration-request.bin" \
  "$STAGING/taira-migration-certificate.norito" "$VALIDATOR_PUBLIC_KEY" "$SEAT_CONFIG"
```

The signer computes the digest again. It signs only if this validator and the other three
signed operation 4, the payload is the snapshot that operation 4 names, and the folder holds
nothing else. It adds the one file `snapshot.sig` to the folder. Before the first start run
`iroha3d_taira --check-storage` and then `iroha3d_taira --check-replay` in `$NODE_DIRECTORY`.

#### Independent encoding audit

The following single-successor audit remains available for inspection.
Its output alone is insufficient to commission a migrated validator.

To prepare the pin offline, [export the predecessor proofs](stock_replay.md#check-the-original-taira-archive)
through A. Place the unchanged full proof for A+1 in a different directory
under its decimal height followed by `.norito`. Obtain all heights, block
hashes and execution results independently from the reviewed transition.
The output must be a new file outside live storage.

```sh
cargo run --locked -p iroha_adoption_import --features adoption-tools --bin taira-verify-history -- \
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

#### Offline monetary migration check

A separately authorized transition must first certify the current NPoS
decisions at A+1 and A+2. The migration certificate confirms this
handoff. It cannot produce either decision. The archive ends at A above
the original foundation at 5,527. Keep the two current proofs in a separate
directory and pin both blocks and execution results independently.

Each validator authenticates both snapshot payloads, recomputes the
published roots, reconciles the controller mappings, monetary rows and
application obligations, and checks release and governance authorization.
Use the canonical Norito `TairaCutEvidenceV1` that `commission-facts` wrote with its
independent SHA-256. Set `TARGET_HISTORY` to `$LOCAL/target-history.norito`.
Run the updater's `consensus`
phase with a fresh output path for `$LOCAL/pre-execution-npos.norito`.
Every seat compares the schedule with the authenticated archive and
reconstructs the evidence from its own two States before preparing a
statement, assembling signatures or verifying the resulting certificate. A staged copy of the source history cannot attest to target readback.
Each invocation rechecks the four commitments against the original receipts,
the target history and the certified successors.

Run preparation independently on each validator's local copies. All four
must reproduce identical bytes. The separate authorized local signing
service signs those exact bytes only after independent approval. For
assembly, supply four raw 96-byte BLS-normal signatures in the **finalizing
committee order at A**. Use new output paths outside both proof directories.

```sh
handoff_check() {
  action=$1
  shift
  verify_taira_cut "$action" "$CURRENT_DIR" "$A1_BLOCK" "$A1_RESULT" "$A2_BLOCK" "$A2_RESULT" \
    "$LOCAL_EVIDENCE" "$LOCAL_EVIDENCE_SHA256" "$TARGET_HISTORY" "$@"
}
handoff_check prepare-handoff "$NEW_SIGNING_BYTES"
# After the four independent signatures have arrived
handoff_check assemble-handoff "$SIG1" "$SIG2" "$SIG3" "$SIG4" "$NEW_CERTIFICATE"
handoff_check verify-handoff "$NEW_CERTIFICATE"
```

Preparation exports an unsigned statement. Assembly writes the canonical
certificate only after complete native verification. All three commands refuse an A+2 that
differs from the signed facts. Each validator verifies
the resulting certificate using its own local evidence. These commands never
sign, commission or install a change.

#### Check the handoff and the four restored stores

After commissioning the isolated rehearsal copies, independently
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
verify_taira_cut readback-history "$RESTORED_DIR" "$NEW_READBACK"
```

`$NEW_READBACK` must have the name `target-history.norito`. Put it into a new private folder
that holds copies of all other files of that validator's `$LOCAL`. `verify-handoff` reads
them from the folder of this file and refuses another name.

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

Recheck the certificate against this scan using the same decision and
evidence pins.

```sh
TARGET_HISTORY="$NEW_READBACK" handoff_check verify-handoff "$NEW_CERTIFICATE"
```

Replay each stopped validator's copy with the same reviewed executable.
Startup opens `pq-finality/taira-encoding.norito`, the two migration files
and `pq-finality/taira-history/` relative to that copy's working directory.
Keep the live stores offline from this process.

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

#### Export and check the first client checkpoint

After the cut, a client starts from a checkpoint above the archive. Export it from a copy of
a stopped store:

```sh
(cd "$VALIDATOR_COPY" && "$IROHA3D_TAIRA" --config "$CONFIG" --check-replay \
  --export-taira-checkpoint "$HEIGHT" --taira-checkpoint-output "$NEW_FILE")
```

Use A+2 as `$HEIGHT`. All four validators signed this block and its result in operation 4,
and it exists at the end of the cut run, before the network starts again. A+3 is allowed
too. Only a quorum of three signs it, and it exists only after the first ordinary
transaction. The signed handoff proves no higher checkpoint. Never use a height above
25,200, the last height of the epoch of A. The export writes A+2 also when the store is
higher. (The height is a working choice, owner question 26.)

`$NEW_FILE` must be a new absolute path in an existing private directory, outside the node's
stores and its configuration directory. The export signs nothing. The process still reads
the keys that the configuration names, so prefer a copy on another host. It prints one JSON line. The object `checkpoint` in it names the network, the
encoding boundary, the height with block hash, result and context, and the file with size and
SHA-256. The standard `iroha3d` launcher takes the same options.

This report is only what the exporting host says. The publisher of a client then checks the
file on their own machine:

```sh
taira-checkpoint-check [--tip-compared HEIGHT BLOCK_HASH CONTEXT_ID] \
  "$CHECKPOINT" migration-request.bin taira-migration-certificate.norito
```

The other two arguments name the statement and the certificate from operation 4.
Place the original genesis proof `1.norito` beside `migration-request.bin`. The program
authenticates the proof and checks the statement against all four validators named in
block 1. The checkpoint must name exactly the same encoding boundary. The program reads
four files, writes none and contacts nobody. The client release ships the checkpoint together with
the eight boundary values that it prints: `network`, `foundation_height`, `foundation_block`,
`last_archived`, `archived_block`, `archived_result`, `current_block` and `current_result`.

`boundary_norito` is the same boundary as one value, the canonical Norito frame in
hexadecimal. Take this value over into the client release. Do not type the eight values.

The checkpoint must hold no other block A+2 than the one that the four validators signed in
the statement. The last line begins with `PROVEN:` or `COMPARE:`.

| Last line | Exit code | Meaning |
|---|---|---|
| `PROVEN:` | 0 | The tip is A+1 or A+2 as the four signed it, or A+3 directly above the signed A+2 |
| `COMPARE:` | 3 | The boundary is right, but the handoff does not prove the tip. Every tip above A+3 ends so |
| none | 1 | Refused |

A script that stops at the first error stops at exit code 3 too. After the comparison below,
give the values of the validators with `--tip-compared`. If they are the ones in the file,
the exit code is 0 and the last line stays. Other values are refused. Never copy these
values from the output of this program.

Compare the tip with two running validators of different operators, in both cases. After
`PROVEN:` the block hash at this height is enough: it shows that this cut is in force and
was not given up after its handoff was signed. After `COMPARE:` compare height, block hash,
result and context. The block hash alone is then not enough, because it does not cover the
certificate. No route prints the context of a block that you choose. Take result and context
from the JSON line that the export prints on a copy of the stopped store of another
validator, at the same height: the fields `result_hash` and `context_id`.

**Never compare the SHA-256 of the file between validators.** Honest validators can hold
different signer sets for the same block, so two correct files can differ. The SHA-256 has
one purpose only: the client release pins the one file that it ships.

#### Publisher commissioning

`iroha3d_taira` runs the original seats before and after the voting change. On each seat,
`iroha3d_taira enroll-taira` takes the network ID, the original genesis authority, the
seat's BLS key as `--predecessor` and `--replicas 3`. It generates the ML-DSA-65 node key
and the execution key on that seat and prints the node public key.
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
