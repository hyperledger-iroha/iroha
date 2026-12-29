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
preserve NPoS. The certificate does not change the active runtime or
authorize an ML-DSA vote.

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
verify_taira_cut stage-stakes "$LOCAL/source-principals.norito" "$PRINCIPALS_SHA256" \
  "$STAGING/stakes.norito"
```

Use the principal digest obtained from the independently reconciled
registration and custody audit. Each command verifies the original prefix, receipt positions and contents,
transaction roots, epoch transitions and NPoS obligations. They create
exclusive offline outputs. The consensus projection covers public history.
The full validator records, beacon sessions, readiness and custody still
need independent restoration. The self-stake import covers only original
principal with continuous custody since genesis and no pending unbond.
Refuse any changed tenure until its actual liability history is established.

#### Produce and check the migration records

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

Use the `native-successor` binaries on a private staging host. Obtain
`runtime-review.json` from the separately checked public definition inventory.
Use compact JSON with sorted object keys and no trailing newline. The file
contains fingerprints of the selected definitions, bindings, affected
implementations and published set. The verifier pins the complete inventory.
The donor directory holds the canonical JSON values of the two `blocks`
fields in `runtime-selection.json` and `runtime-definitions.json`. The latter
uses the original storage map key encoding. Both files are required to
rehearse the change set.

```sh
taira-review-runtime "$INVENTORY_DIR" "$PROSPECTIVE_HEIGHT" "$STAGING/reference"
taira-review-runtime "$INVENTORY_DIR" "$PROSPECTIVE_HEIGHT" "$STAGING/donor" "$DONOR_DIR"
cmp "$STAGING/reference/proposed-selection.norito" "$STAGING/donor/proposed-selection.norito"
cmp "$STAGING/reference/proposed-publications.norito" "$STAGING/donor/proposed-publications.norito"
```

The donor path recomputes all 1,241 publication identities and the original
selection. It checks all 416 prior bindings and applies the proposed changes
under the ordinary lifecycle rules. The reference adds controller and
Parliament storage. It replaces two instruction implementations, the IVM
host and the services profile. It disables the additional Parliament operation
and closes new admissions on two timed OVN interfaces at the proposed height.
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
verification, and beside the snapshot for boundary review.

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

##### Reviewing contract author signatures

Code 1198 blocks reuse of an artifact on an incompatible host. Both the
importer and the author tool refuse signing requests for an incompatible ABI.
Do not sign older requests for the three historical callbacks. On the reviewed
source all 13 artifacts failed native admission. Ten had unsupported versions
and three had a different ABI hash. Retain the original signed contracts and
code. Obtain matching sources, verify each rebuilt artifact under the target
profile and reconcile the scopes, deployed instances, state, triggers and
outstanding work before proposing any replacements. Matching the ABI alone
does not establish artifact validity or authorize a replacement.

The isolated conversion checks all 13 originals and 13 instance bindings
against the original signed interfaces. It derives 12 distinct host images.
One detached and one bound artifact converge on byte-identical code, the
same unsigned manifest and the same limit. Retain both origins and require
each endorsement. Reject collisions between two active artifacts. Ten
originals, including eight bound images, carry an ordinary cycle bound that the current
host does not enforce in ordinary execution. Gas alone cannot reproduce
the original prefetch trap. Check the old limit, gas accounting, side
effects and fault ordering through every invocation path, including
callbacks and nested calls. Verify the 298 durable declarations and
their mapped state before requesting approval. Admission of a draft
does not establish execution equivalence.

Code 919 means the historical signature verified but the mapped callback
requires a different signing body. Run the same command with
`--prepare-manifests` immediately before a new output directory to write
`manifest-requests.json` alongside the rejected review. The request file
contains private contract data. Keep it on the isolated host. Each key is
the lower-case SHA-256 digest of the exact original row, including provenance.
Each value contains `original_signer`, the projected `payload` and the
canonical Norito signing frame in `payload_hex`.

The original author must independently check the trigger authority, filters,
artifact and remaining fields. Re-encode the typed
`ContractManifestSignaturePayload` and compare every byte with the decoded
frame before signing the frame. The importer has no signing credentials.

The offline `taira-review-manifests` binary in `iroha_adoption_import`
performs this comparison for a single author's request set. Use fresh
destinations under a private directory. Keep the requests and frames on the
isolated review host. Obtain the expected SHA-256 of `manifest-requests.json`
from the independent native rehearsal. Confirm the displayed public key
against the original author and the signing device. The digest alone cannot
establish the author or the correctness of a new trigger.

```sh
taira-review-manifests prepare "$REQUEST_DIR" "$REQUEST_SHA256" "$REVIEW/frames"
```

Check the decoded bodies against the original manifests and the intended
mapping. After the author approves each row, use their existing offline
signing process on the exact contents of `frames/<row-digest>.norito`.
Keep only the corresponding raw signatures in a separate private directory,
each named `<row-digest>.sig`. Leave the original request directory intact.

```sh
taira-review-manifests collect "$REQUEST_DIR" "$REQUEST_SHA256" \
  "$SIGNATURE_DIR" "$REVIEW/approvals"
```

The collector reconstructs the frames from the pinned requests, checks the
complete signature set against the original public key and publishes
`approvals/manifest-approvals.json`. It accepts no private keys. The source
importer must still rebuild the mapped payloads from the authenticated donor.

Keep approvals in a separate private directory containing only
`manifest-approvals.json`, a canonical Norito JSON map from the same row
digests to `ManifestProvenance` records with `signer` and `signature`.
Repeat the review with `--manifest-approvals DIRECTORY` immediately before
the new output directory. The verifier rejects missing or additional approvals,
changed signers and signatures over other bytes. An author's approval
does not install a runtime definition or certify a state transition.

After independent native execution, `snapshot::taira_candidate::capture`
checks the original signed source, the first two current certificates and
the executed and published roots against a disposable State. It can emit
the bounded unsigned payload before migration signatures are collected.
Live snapshot publication still requires the commissioned boundary.

#### Certify the native transition

Each validator prepares its own private `LOCAL` directory after authenticating
the release, authority for the transition and isolated reconstruction. Obtain
target exports from actual candidate storage. The following inputs are required.

| Files | Content |
|---|---|
| `source.snapshot`, `target.snapshot` | Authenticated payloads at A and A+1 |
| `source.world`, `target.world` | Raw 32-byte post-publication roots from cold reconstruction |
| `authorization.norito`, `release.norito` | Independently reviewed authorization and release manifests |
| `pre-execution-npos.norito` | Reconstructed consensus projection immediately before A+1 |
| `target-history.norito` | Original replay index and receipts read back from the target |
| `source-issue.norito`, `target-issue.norito` | Remapped issue and independently read target rows |
| `source-principals.norito`, `target-stakes.norito` | Original self-stakes and current shares including every liability start height |
| `source-grants.norito`, `target-grants.norito` | Ordered account and permission tuples |
| `source-*.bin`, `target-*.bin` | Exact preimages for `movements`, `authorities`, `wallet-rows` and `wallet-actions` |

##### Prepare a release and its detached authorizations

The `native-successor` build can prepare the two reviewed manifests. Each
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

Assemble the package for review in a separate private directory.
The four files below are in review order.

| File | Required content |
|---|---|
| `iroha3d_pq` | Exact independently reviewed validator executable |
| `source.manifest` | Canonical Norito `BuildStatus` for that executable, including its commit, features, wire schema and target |
| `runtime-selection.norito` | Canonical target `RootSelectionV1` |
| `runtime-definitions.norito` | Canonical target `BTreeMap<DefinitionId, DefinitionDescriptorV1>` |

Include the separate `release-review.sha256` inventory from the independent
review. Each line contains the lowercase SHA-256 digest, two spaces and the
filename above, terminated by LF. Verify the actual release and its provenance
before approving these digests. An executable header, embedded version or
matching inventory alone cannot establish what the binary will execute.

##### Review the proposed one-time runtime and contract authorizations

The following offline workflow is specific to the original Taira cut at
22,483. It requires ratification before use. A new tip, different committee
or different release invalidates this review. Both the original and projected
electorates must match in order. Verify the original signed source and place
the exact `source.snapshot` and `pre-execution-npos.norito` under `$LOCAL`.
Keep private artifacts on an isolated host.

For an isolated check before collecting approvals, pass the lowercase hex
of the public `source-review.norito` and a read-only view of the retained
payload. The command takes no history prefix and writes only aggregate JSON.

```sh
taira-verify-history --migration native-boundary-review "$LOCAL/source.snapshot" "$SOURCE_REVIEW_HEX"
```

The reader checks the exact replayed source, payload digest and original
clock. It verifies the retained journal, projected change, both multisig
identities for every historical occurrence, contract images, manifests,
instance bindings and unsigned signing frames. Repeat in a fresh process
and compare the reported digests independently. This narrow test cannot
restore a complete executable snapshot or authorize publication.

Two independent processes reading the retained 22,483 payload reproduced
the five closed decisions, the 174 reservations and all 13 unsigned author
requests. Their 22,484 proposal matched the independent full-catalog
projection. The broader storage rehearsal at 22,436 remains a separate
result. Neither run installed the runtime or changed the validator set.

Use `taira-review-runtime INVENTORY_DIR 22484 NEW_DIR DONOR_DIR --full-catalog`
to prepare the unqualified selection, change and all 1,248 definitions. The
seven additions alone cannot populate the reviewed package. Have the release
reviewers independently verify the selection and full catalog. Place the
exact evidence for that review and execution qualification at
`$LOCAL/runtime-qualification.evidence`. The tool binds its digest. Reviewing
the contents remains each ratifier's responsibility.

```sh
verify_taira_cut commission-runtime-request "$DONOR_SHA256" "$LOCAL" "$PACKAGE" "$STAGING/runtime-request"
verify_taira_cut commission-runtime-assemble "$DONOR_SHA256" "$LOCAL" "$PACKAGE" "$RUNTIME_SIGNATURES" "$STAGING/runtime-receipt"
```

Each original seat must authorize the entire domain-separated
`runtime-signing.bin` in its own right. Use the same raw signature file
convention as below in a separate directory. Retain the resulting canonical
`runtime-certificate.norito` under `runtime/taira_migration/certificate` with
an explicit absent predecessor. The original five closed decisions stay
unchanged. The special receipt covers the one reviewed edge only. It cannot
supply an ordinary scheduled change, notice, support, or a Parliament vote.
Ordinary governance continues to apply to later changes.

```sh
verify_taira_cut commission-author-request "$DONOR_SHA256" "$LOCAL" "$STAGING/author-request"
verify_taira_cut commission-author-verify "$DONOR_SHA256" "$LOCAL" "$LOCAL/author-approvals.json" "$STAGING/author-review"
```

Keep `author-requests.json` private. Review all original signatures, scopes,
callbacks, retained execution limits and signing preimages. For each original
row digest the corresponding author must sign the decoded bytes of both
`manifest_payload_hex` and `origin_payload_hex`. The canonical Norito JSON
response maps every original row digest to `manifest` (the new
`ManifestProvenance`) and `origin` (the separate signature). The second
signature binds the original signing body, instance list, projected artifact,
cycle limit and new signing body. Reusing an endorsement across origins fails.
A verification receipt grants no installation authority.

##### Review the complete transition

After independent qualification and authorization, populate the local
evidence directory as above, leaving the two manifests to be generated.
Keep the qualification evidence and contract approvals there. The verifier
recomputes all three target contract stores and verifies the exact stored
runtime certificate against the reviewed package. Check the source and target roots independently against
the execution and publication evidence. The request checks the target
snapshot, installed controller store, keyed State, runtime closure and
implementation support. It includes the reconciled history, monetary and
stake commitments and pins the release and first target decision.

```sh
verify_taira_cut commission-request "$DONOR_SHA256" "$LOCAL" "$PACKAGE" \
  "$FIRST_CURRENT_BLOCK_HEX" "$FIRST_CURRENT_RESULT_HEX" "$STAGING/approval-review"
```

Each of the four validators must reproduce and review the exact
`commission-request.bin` bytes and `release-candidate.norito` independently.
The approval request has its own signing domain. Supply the detached
BLS-normal signatures over the complete request as raw files `0.sig`
through `3.sig` in source committee order. Use an independent directory
for this set. The importer never loads a private key.

```sh
verify_taira_cut commission-approve "$DONOR_SHA256" "$LOCAL" "$PACKAGE" \
  "$FIRST_CURRENT_BLOCK_HEX" "$FIRST_CURRENT_RESULT_HEX" \
  "$APPROVAL_SIGNATURES" "$STAGING/approved"
```

The verifier rebuilds the request and checks each signature against its
authenticated slot. It writes `authorization.norito`, `release.norito`,
`taira-migration-evidence.norito` and `migration-request.bin`. Use the
two exact manifests in the independently checked local evidence inventory.
Compare the regenerated evidence and statement below to the corresponding
approved outputs. The ordinary migration signatures must cover the separate
migration statement. Keep the two signature sets apart. This workflow cannot
authorize new runtime rules, replace contract author approval, commission a
voting transition or certify either successor block.

##### Certify the migration

Review the proposed A+1 block hash and result independently. Compute the
following outputs privately. The tool consumes votes and attestations only
as public verification inputs and never opens a signer.

```sh
verify_taira_cut evidence "$LOCAL" "$FIRST_CURRENT_BLOCK_HEX" "$FIRST_CURRENT_RESULT_HEX" \
  "$STAGING/taira-migration-evidence.norito"
verify_taira_cut statement "$LOCAL" "$FIRST_CURRENT_BLOCK_HEX" "$FIRST_CURRENT_RESULT_HEX" \
  "$STAGING/statement.bin"
verify_taira_cut assemble "$LOCAL" "$FIRST_CURRENT_BLOCK_HEX" "$FIRST_CURRENT_RESULT_HEX" \
  "$SIGNATURE_DIR" "$STAGING/taira-migration-certificate.norito"
verify_taira_cut boundary "$LOCAL" "$FIRST_CURRENT_BLOCK_HEX" "$FIRST_CURRENT_RESULT_HEX" \
  "$CURRENT_DIR" "$STAGING/taira-migration-certificate.norito" "$STAGING/taira-encoding.norito"
```

The signature directory holds four raw signatures named `0.sig` through
`3.sig` over the complete statement. Each seat must verify its own evidence
and release before it attests. The boundary command requires full native
decisions A+1 and A+2 under decimal filenames ending in `.norito`. It checks
their normal certificates and continuity before producing the pin. Retain
the original decisions and isolated restore rehearsal separately.
Hashing manifests or snapshots does not verify their authorization. None of
these commands produces a successor block, a candidate snapshot, a signer
enrollment or a live upgrade.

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
Use the resulting canonical Norito `TairaMigrationEvidenceV1` with its
independent SHA-256. Set `TARGET_HISTORY` to `$LOCAL/target-history.norito`
beside the restored exports listed above. Run the updater's `consensus`
phase with a fresh output path for `$LOCAL/pre-execution-npos.norito`.
Every seat compares the schedule with the authenticated archive and
reconstructs the evidence from its own exports before preparing a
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
certificate only after complete native verification. Each validator verifies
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
