# First-release history and cutover

Contract of task T.1 of the [ZK delivery plan](zk_delivery_plan.md). Its factual
part is [`first_release_history_cutover.json`](first_release_history_cutover.json),
which `scripts/check_first_release_history.py` checks against the source
(`pytest pytests/scripts/first_release_history_guard_test.py`).

This is an engineering rule, not a protocol activation. Editing this file, the
inventory or the plan authorizes no reset, deployment or movement of live value.
A live cutover is a separate operator decision carried out with the existing
signed deployment and reset tooling.

## One history per genesis

A history is one signed genesis and the certified blocks built on it, all in the
current canonical layouts. The genesis hash fixes the `NetworkId`, the consensus
instance peers bind in the handshake, and the network a Kura store is bound to.

Strict startup (`iroha_core::sumeragi::node::prepare`) either starts from an empty
State and re-executes the stored genesis, or resumes a restored native tip whose
World passed the successor-root check described below. It replays every stored
block after that tip, compares each replayed result with the block's CommitQC,
and finally compares the advanced World accumulator with a cold capture. A
replay difference is `NodeError::Replay` and the node does not start. A store whose
durable journal names another network is refused before a State is anchored to
it, and a supplied genesis that is not the stored one is refused before anything
is applied.

On a clean Strict restart, Kura checks that the published count and tip agree
with both journals and that the tip body ends at the data-file boundary. It
then audits the frames once, building the transaction index during that pass.
The framed decoder streams the canonical encoding against the stored bytes.
Kura checks the decoded height, parent and header hash against the journal.
An unpublished suffix or a pending marker requires a prefix audit before
reconciliation. The native execution replay described above follows Kura opening.

Every history-bearing wire type admits exactly one version (`history_wire` in
the inventory). A stored block is the version byte `1`, the Norito header with
the fixed V1 flags and the canonical payload. Storage, block distribution and
genesis loading decode only that framed form (`decode_framed_signed_block`),
which refuses other versions, headerless payloads, other header layouts and
non-canonical encodings. `SignedBlock` has no dedicated headerless decoder or
framing helper: `SignedBlock::canonical_wire` is the only framer, and the guard
refuses the retired helper and the retired `DecodeVersioned` implementation
anywhere in the source (`retired_identifiers`, `retired_impls`). A test that
needs another frame assembles it locally and asserts its rejection.

`SignedBlock` exposes only its canonical standalone frame. It implements neither
`Version` nor the generic versioned codec traits, so an inferred-type
`decode_exact_versioned` call cannot compile for a block. `WIRE_VERSION` pins the
single framed version without opening that generic codec. The inventory checks
this constant and rejects reintroduced trait implementations and the removed
header-stripping carrier/helper. Tests build headerless malformed inputs locally
and verify their rejection; nested Norito fields retain their declared payload
serialization inside their enclosing frame.

Norito's generic `[u8; N]` leaf decoder accepts only the emitted array of N
length-prefixed elements. It rejects an N-byte truncation both directly and
inside an `Option`, under ordinary and compact length flags; the inventory
names the Norito regression test. Explicit raw fixed-width field helpers keep
their separate declared layout. The block regression
`framed_block_rejects_packed_confidential_digest_hash_arrays` also rejects packed
replacements for the two hashes of a confidential digest through the ordinary
and prepared frame decoders.

Retired on-disk artifacts are refused by name and never opened. The inventory
(`retired_store_artifacts`) lists every refusal with its function, its call
from the Strict open path and the names it refuses.

## Ordinary change

A change is ordinary when a node built from it starts in Strict mode on a store
written by an earlier build of the same history and reaches the same heights,
block hashes, certified results and World root.

Two kinds of test hold this. Within one build, `replay_tests` cover cold restart
and full replay: four validators write on-disk stores, every store is closed,
reopened and replayed with nothing else supplied, and real peers restart. Across
builds, `fixtures/core/first_release_history` pins the frames an earlier build
persisted together with their block hashes, World root and execution tip;
`pinned_history_of_an_earlier_build_replays_to_its_pinned_state` stores those
frames, reads them back from disk and replays them. A change that fails it is
not ordinary.

The pinned history is small: the node-test genesis and two blocks of `Log`
transactions. It detects a change to the block or transaction wire, to genesis
execution, to the certified result or to the World root. It does not exercise
every instruction, proof or contract; a change to one of those is classified by
the table below.

`fixtures/sumeragi/native-finality` holds two checkpoint frames of the certified
result. `tracked_native_checkpoint_fixtures_are_the_current_exporter_output`
compares them with the exporter's output of the current tree and with the sizes
and digests `capture.json` lists for them. The `generator` block of
`capture.json` records the capture itself: its source digests are those of the
day of the capture and are not compared with the current sources.

`iroha3d --check-storage` decodes every retained block of a stopped node with
the candidate build, and `iroha3d --check-config --json` prints the values peers
and the signed genesis bind. They are read-only diagnostics an operator may run
before installing a binary. They are not a deployment prerequisite.

## Native result and State cutover

The 2026-10-12 native SCCP generation/anchor State layout and the sole
`CertifiedResultV1` fixed `X || body` result replace the preceding first-release
layout directly. Native consensus signatures use SHA-256 of the exact allowlisted
preimage and the dedicated `DST_SIG` suite. These changes declare `fresh_genesis`
for both `state_layout` and `execution_root`. The four-validator exporter creates
new canonical frames and pins their actual World root and execution tip; the
native-finality exporter pins the matching result envelope. Previous history is
not claimed to replay, and no old-layout or alternate-suite verifier remains.
This local artifact cutover authorizes no live reset and does not establish
SCCP destination-launch readiness.

The same local first-release history uses the coherent signed-genesis resource
policy of a 16 MiB block cap and a 10 MiB transaction cap. Replacing the earlier
4 MiB block cap declares `fresh_genesis` for `genesis` and
`execution_semantics`: the transaction cap plus its block reserve must fit the
block policy. The pinned replay reads these exact values from the restored
State and still verifies the native certified result, World root and execution
tip. No old-cap exception or alternate decoder is retained.

The 2026-10-28 capture uses the current canonical block, transaction and result
layouts and the current World schema. The privacy protocol-policy table directly
replaces the retired qualification and activation tables, changing the schema
identity and empty predecessor root. The signed genesis authors the crypto
admission, execution and Nexus policies required by ordinary execution; the
fixture's fee payers are funded and both ordinary `Log` transactions carry the
exact Nexus fee limits. This declares `fresh_genesis` for `state_layout`,
`execution_root`, `genesis` and `execution_semantics` represented by this fixture.

The four-validator exporter creates new canonical frames and records their
actual digest in the inventory. Pinned replay checks every certificate, block
hash, complete World root and execution tip and rejects an altered stored frame.
The previous capture is replaced directly; no policy is injected during replay,
no missing-policy default or old-layout decoder is introduced, and this local
artifact replacement authorizes no live reset.

The 2026-10-22 capture restores the canonical World schema containing
`world.merge_hint_roots` and `world.merge_global_state_root`. The preceding local
capture was produced while those retained cells were absent from the schema;
even their default values change its empty predecessor and complete World root.
This declares `fresh_genesis` for `state_layout` and `execution_root` relative to
that local capture. The restored schema and empty predecessor remain pinned by
`current_world_schema_and_empty_predecessor_match_the_canonical_inventory`; this fixture
refresh does not redefine them or change the retained Taira evidence. The
four-validator exporter replaces the local history, and strict replay still
requires exact equality with every original certified result. No live network
is reset or qualified by this local capture.

## Deliberately incompatible change

A change is incompatible when it alters the bytes, validity or certified result
of anything a stored history contains. In the same change it must:

1. replace the layout, relation or semantics directly: no old-layout decoder,
   old-verifier branch, version dispatch, migration shim or compatibility alias;
2. regenerate every artifact the inventory lists for its surface
   (`incompatible_change_surfaces`, each with its generator or checking test);
3. state its cutover in the pull request;
4. make no claim that the previous history replays in the new binary.

| Id | Surface | Cutover | Also regenerate |
| --- | --- | --- | --- |
| `wire` | Block, transaction, entrypoint or query wire | `fresh_genesis` | Signed genesis, SDK fixtures and bindings, `norito.md` |
| `state_layout` | Instruction, event or State layout | `fresh_genesis` | Schema identities, OpenAPI, the owning spec |
| `execution_root` | Certified execution result or complete World root | `fresh_genesis` | `specs/sumeragi.md` Appendix E |
| `genesis` | Signed genesis manifest or its consensus metadata | `fresh_genesis` | Deployment genesis files |
| `execution_semantics` | Gas, executor or verifier semantics of anything a stored block contains | `fresh_genesis` | Gas goldens and schedule hash |
| `abi` | ABI V1: syscall list or semantics, pointer types, `abi_hash` | `contract_redeployment`, and a fresh genesis when the history holds contracts or runtime-ABI records | The hash golden and every artifact that carries the hash: Kotodama goldens and manifests, compiler captures, contract artifacts, SDK fixtures; `crates/ivm/docs/syscalls.md` |
| `proof` | Proof relation, statement, transcript or parameters | `fresh_genesis_when_stored`: a fresh genesis when a stored block carries such a proof or State derived from it, otherwise direct replacement | Parameter and key artifacts, SDK builders |

The guard fails when this table and the inventory list different surfaces or
cutovers.

**Fresh genesis.** A new signed genesis starts a new history: a new `NetworkId`
and instance, and an empty store on every validator. The old store is not
migrated, re-rooted or partially replayed. Contracts are not part of genesis;
their owners recompile and redeploy them on the new history. The pinned history
is regenerated and its new `history_sha256` is recorded in the inventory in the
same change; the guard fails until both agree, so a regenerated history is
always a declared cutover:

```sh
IROHA_CAPTURE_FIRST_RELEASE_HISTORY_DIR="$PWD/fixtures/core/first_release_history" \
  cargo test -p iroha_core --lib capture_pinned_first_release_history -- --ignored
```

Without the variable the capture writes to a scratch directory and the tracked
fixture is untouched.

The capture writes the height-one Makoto observer checkpoint inside the same
manifest as the frames. Loading the fixture reconstructs the checkpoint from
the pinned, executed genesis and the chain label. Its committee, layout and
interval cover the successor slot authorized by genesis. The local
`wire_profile` selects the peer's certificate reader and has no effect on
consensus bytes. The inventory checks chain and genesis binding. Strict replay
still has to verify each successor, its parent result and the final State.

**Contract redeployment.** Admission compares a contract manifest's `code_hash`
with the hash of the submitted bytecode and its `abi_hash` with the ABI V1 hash
compiled into the node (`validate_manifest_hashes`); a mismatch stays a
rejection. Recompile `.ko` to `.to` and deploy the new manifest. Stored
deployments made under another `abi_hash` no longer replay, so a history that
contains any also needs a fresh genesis. Batch ABI changes per cutover.

The ABI V1 hash is recorded in the inventory (`declared_abi_cutover`). The guard
fails until the shared golden in
`crates/iroha_data_model/tests/fixtures/abi_v1_hash.rs`, every
regeneration target of the `abi` surface that states how it `carries` the hash,
and the inventory agree, so a regenerated hash is always a declared cutover with
its listed carriers. How a carrier is read depends on its form:

- A compiled program must carry the 48-byte IVM 1.1 header with ABI V1.
  Ordinary mode requires a zero trace bound. ZK mode requires a positive
  bound. Reserved mode bits are rejected. The artifact map
  `scripts/ivm_artifacts.tsv` lists the program files; a compiler capture
  (`fixtures/kotodama/*/native_v1.tsv`) is read row by row, both programs of
  every row; a fixture that embeds a program as base64 is decoded.
- A text carrier holds the hash, in each form its entry states, exactly as often
  as the entry says (once unless it states `occurrences`). One stale statement
  beside a regenerated one changes the count and fails.

Two limits remain. The guard counts the declared hash; it does not know every
field of a text carrier that could state a hash, so a new field with another
value is not seen. And the carrier list is maintained by hand: the guard reads
the listed files and does not search the tree for others. A change that
regenerates the hash searches for the previous one (`git grep -il <hash>`, and
the program headers through the artifact map) and lists every file that states
it, including generated manifests such as
`crates/iroha/tests/fixtures/contract_code_readback/code_readback.manifest.json`.

The guard also fails when the pinned history holds the declared hash while the
declaration says no fresh genesis is needed. It compares bytes: it computes no
ABI hash and admits no contract, which `abi_hash_versions` and the admission
tests do.

The first-release ABI V1 descriptor belongs to the
[ordinary IVM host profile](runtime/ivm_host_profiles.md). Its golden hash is
`53704f53d8ca5eef21077f3f678b89dcd3d248a7ad25eb5e33514743dcd72ca5`.
The guard compares bytes 16..48 of each fixed [header](ivm_header.md) across every
artifact-map row, including the predecoder, and all compiler emission captures.
Changing the ABI requires recompiling the source and signing the resulting manifest.

The baseline operation-tagged `0xA0` bridge accepts `1=SubmitBallot` and
`2=SubmitPrivacyZkX509CertificateV1`. Tag 2 consumes original signed attachment
custody and returns a queued action ordinal; proof success and applied effects
remain authoritative only in the transaction receipt. The independently selected
`iroha.ivm.runtime_lifecycle.v1` host profile adds the exact runtime-obligation
operations at tags 3 and 4 under its own authenticated C10 descriptor. It does
not change the baseline hash. Neither profile permits arbitrary instructions.

The owning compiler, admission tool and fixture generators regenerate the
bundled executor, contracts, manifests, compiler captures and SDK carriers.
Artifacts with the former header, retired vector/system modes or an obsolete
ABI hash are refused; their owners must recompile and redeploy. ABI V1 remains
the sole version, with no alternate decoder or hash alias. The synthetic
history also commits the host through the initial runtime selection.
The guard's byte search cannot detect that indirect dependency.
This local artifact update authorizes no live network change.

Declared cutover, 2026-10-05 (ZK delivery plan task F.4): surfaces `genesis` and
`execution_semantics`, cutover `fresh_genesis`. Every limit, window, verifier
switch, relation-selecting key and verification gas charge that the ZK
consensus-policy hash binds is now read from committed State, the
`zk_validity_policy_v1` parameter, or from the protocol default; the node
configuration schema has no key for them, and genesis generators sign the
protocol-default confidential policy hash. Three things follow. A history
written by validators whose node configuration set other values of those keys
does not replay in this binary, which evaluates the protocol default: such a
network takes a fresh genesis that carries `zk_validity_policy_v1` (the tracked
Taira template now does, with its two non-default confidential limits). The
built-in `sora-nexus-v1` profile lost its `[static.zk.halo2]` key, so its pinned
consensus digest changed (`crates/iroha_config/src/profile/tests.rs`,
`digests_are_pinned`). And a node configuration that still names a removed key
fails to load. No decoder, alias or ignored key was kept. The pinned history
holds no such parameter and was written under the protocol default, so it
replays unchanged
(`pinned_history_of_an_earlier_build_replays_to_its_pinned_state`) and this
cutover does not regenerate it. No live network was changed. The inventory has
no key for this declaration yet; the guard checks only the `abi` one.

Declared cutover, 2026-10-06 (ZK delivery plan task F.4, pipeline limits):
surfaces `genesis` and `execution_semantics`, cutover `fresh_genesis`. The
sixteen execution limits of the pipeline (overlay bounds, IVM cycle and
decoded-program bounds, the quarantine lane, IVM query limits, the AMX budget
model and `dynamic_prepass`) are now read from committed State, the
`pipeline_validity_policy_v1` parameter, or from the protocol default, with the
same rules as the ZK policy above. The `[pipeline]` node schema has no key and
no environment alias for them, so a configuration that names one fails to
load; `[pipeline.gas]` is unchanged. A history written by validators whose
configuration set another value of one of those keys does not replay: its
signed genesis binds an execution-policy hash this binary no longer derives
from node configuration. Such a network takes a fresh genesis that carries
`pipeline_validity_policy_v1`. No tracked deployment configuration set any of
the keys. The default `ZK ballot` and `tally` verifying keys of `[gov]` are
removed from the node schema as well; no validation path read them once an
election commits its own keys, and their two (always empty) digest terms are
unchanged. The pinned history was written under the protocol defaults and
replays unchanged; this cutover does not regenerate it. No live network was
changed.

Declared cutover, 2026-10-06 (ZK delivery plan task I.1): surface `wire`,
cutover `fresh_genesis`. The ninth field of the signed transaction payload,
`attachments`, changed its type in place from the optional proof-attachment
list to the optional ordered intent descriptor with signed inline attachment
occurrences (`SignedAttachmentsV1`, layout in `norito.md`, "Signed attachments
and ordered intent"). The payload still has nine fields and a transaction
without attachments still encodes the field as the single `None` byte, so
every attachment-free transaction, the signed genesis and every block that
holds only such transactions keep their bytes, hashes and signatures. A
transaction that carries the former list no longer decodes: there is no second
decoder, version dispatch or alias, and the payload has a single decoder that
also checks the descriptor against the rest of the payload. A history that
holds an attachment-bearing transaction therefore does not replay in this
binary and takes a fresh genesis; a history without one replays unchanged.
The pinned history holds no attachment and replays unchanged
(`pinned_history_of_an_earlier_build_replays_to_its_pinned_state`); this
cutover does not regenerate it, and the other artifacts of the `wire` surface
were checked through their tests and are byte-identical. New shared vectors
for the layout are `fixtures/zk/signed_attachments_v1/vectors.json`. An SDK
that still encodes the former list produces transactions every node refuses at
decode. No live network was changed. The inventory has no key for this
declaration yet; the guard checks only the `abi` one.

Declared cutover, 2026-10-30 (live-upgrade foundation, `live_runtime_upgrades.md`
§14 step 2): surfaces `state_layout` and `execution_root`, cutover
`fresh_genesis`. A World of this build is founded on the baseline catalog: it
holds the tables `runtime_definitions` and the cell `runtime_selection`, and `S`
of the World root binds the selection's commitment profile and installed storage
instead of every compiled field. Every World root therefore differs, and a stored
history from an earlier build does not replay in this binary. The pinned history
is regenerated and its digest recorded; it now proves the founded baseline. A
running network does not take a fresh genesis for this cutover: it adopts the
foundation at a governed checkpoint (`live_runtime_upgrades.md` §13). The required
adoption import must found the runtime fields on the predecessor's World; that
import is still unimplemented. No live network was changed.

The lifecycle implementation in `90ea8ea33b` completed the same declared cutover:
`runtime_change_sets` replaced `runtime_upgrades`, `runtime_containments` was added,
and the baseline catalog and the three pinned frames were regenerated together.
The retained fixture's history digest is
`61150ac3a98554758bc796d305430952d2c3ec66258251330790b3bb8cd2fdf5`.
The inventory now records that existing capture; the fixture is unchanged from
`90ea8ea33b`. This corrects the stale inventory digest from the earlier baseline
capture in `e93b3f9d7f`, without regenerating history to make a replay pass.

The original V1 signing schema retains its atomic-private-settlement record in
the nested SORA Nexus policy digest and its five named provenance fields in the
execution-policy digest. Their removal in `e1f137143e` and `3b47f8a49f` changed the
preimage of that retained history. Likewise the quarantine budget keeps its V1
slot name `pipeline.quarantine_tx_max_cycles` after `e562d91f81` renamed the
field to the gas cap `quarantine_tx_max_gas`. The single canonical encoder restores their
original positions, types and frozen baseline values. They are immutable signing
slots: neither current private-payment limits nor local sidecar capacities alter
them, and deleted node-local provenance controls remain deleted. Independent byte
goldens pin the original records. These baseline values do not reconstruct other
historical configurations with different authenticated signing inputs.

Rust ownership also does not rename an installed storage schema. The Model-owned
`PrivacyProtocolPolicyKeyV1` keeps the sole original nominal identity
`iroha_core::privacy_state::PrivacyProtocolPolicyKeyV1`. The ten-field
`PrivacyConsensusLimitsV1` and three-field `PrivacyProtocolLimitsUpdateV1` retain
their original layouts. New private-payment limits and captured closure drains
live in the typed `private_settlement_policy_v1` custom entry of the existing
`Parameters` cell. Authenticated absence selects its immutable native V1 baseline;
a malformed present value is refused, and a local codec refusal retains retry
custody. Bootstrap and replay do not insert an absent extension.

The fixture remains intact and passes cold replay through reopened Kura storage
with its original certified root and execution tip. The same regression confirms
that replay does not rewrite any frame and Strict startup rejects a corrupted
frame. This verifies the retained capture; the governed adoption path must still
be completed before this candidate can upgrade a running network.

The fixture contains no private-payment obligations. Resource checks preserve
the original generic-cap and protocol-schedule behavior when the extension and
staged locks are absent. Histories with original live obligations admitted under
capacities below the continuation safety floor need separate qualification;
passing this three-block fixture does not establish their replay.

The handshake change in `173b737010` replaced the compatibility probe's compiled
`gas_schedule_hash` with `host_profiles`: each immutable host profile binds its
ABI and metering semantics, and peers must support the profiles selected by the
committed root. The inventory anchors the metering semantics at their definition,
`ivm::gas::schedule_hash`, which the baseline host profile binds; dormant extra
profiles are capabilities, not an execution-semantics change or a reason to
reset history.

Declared cutover, 2026-12-11 (account ID commitment,
[`account_id_commitment.md`](account_id_commitment.md) section 9.1): surfaces
`wire`, `state_layout`, `execution_root`, `genesis` and `execution_semantics`,
cutover `fresh_genesis`; surface `abi`, cutover `contract_redeployment`;
surface `proof`, cutover `fresh_genesis_when_stored`. `AccountId` becomes a
fixed 50-byte commitment to its controller: a class header, a curve byte and a
BLAKE2b-384 digest. It no longer embeds a key or a multisig policy.
Transactions, signed queries and sealed commitments carry the controller as a
witness bound to the ID, a multisig signature names its signer by an index into
the witness policy's members, and a multisig policy has one stored source,
`world.account_controllers`. Every layout that contains
`AccountId` changes, and so do the World keys, order and root, signed genesis
manifests and profile literals, the per-byte fee basis, the controller-record
gas, the admission order, the pointer-ABI account payloads and with them the
ABI V1 hash, the native bridge ABI (33 to 34), and the KAGEMUSHA and FASTPQ
values that encode an account. The embedded layout (account headers `0x02` and
`0x0A`) and every API that derives a controller from an ID are deleted, with no
decoder, alias or version dispatch. The retired-layout decoder exists afterwards
only inside Minamoto's one-time adoption import, which is deleted after the
adoption.

The cutover lands as a declared series of compiling commits that begins with
this declaration (section 9.4 of that spec). The series carries and checks
every witness while the ID still embeds its controller. One commit then flips
the representation, and a final commit regenerates the artifacts that section
9.1 lists, deletes the retired layout and records the regenerated pinned
history's `history_sha256`. No series commit is deployable to Taira's current
chain. Until the commit that changes them, the pinned history and
`declared_abi_cutover` stay those of the previous build, and the guard checks
them as before; the commit that changes the ABI hash regenerates every carrier
the `abi` surface lists.

Taira retains its original history. A separately authorized new genesis must
bind the stopped source and preserve the full current State under the
[Taira cutover policy](account_id_commitment.md#92-owner-decision-and-taira).
Retain original signatures, checkpoint and adoption evidence under the old
identity. The synthetic fixture below grants no deployment authority.

Minamoto adopts the foundation and this layout together at one governed
checkpoint without resetting its chain (`account_id_commitment.md` section
9.3). Its one-time import preserves XOR balances, access to those balances
and SORA 2 claim rights. Authenticate and reconcile every scoped holding
and the total exactly. Check derived custody, verified burns and current
payment exclusions. Only the archived release verifies predecessor history
through the checkpoint. Redeploy any contracts needed for access under the
new ABI. Delete the import after adoption. The inventory records
this declaration under `declared_cutovers`, which the guard does not check.
This declaration changes no live network.

**Architecture review, 2026-12-13.** This first-release cutover replaces
the prior synthetic history. Its signed execution policy no longer matches
the current policy, which binds the Parliament TLE limits and three
signer-provider slots that are always absent.
The [four-validator fixture](../fixtures/core/first_release_history/manifest.json)
captures a signed genesis and two certified successors with the committed
account layout and the revised policy.

Register and Finalize now carry a retained pool anchor. The staged lock
keys reserve disjoint resources. The lock value and the final receipt
both contain the revised leg delta. Runtime support binds the validator
key and each scheduled change set stores its support window. The local
baseline changes three instruction layouts and four storage positions.
The separate decision on earlier storage drift in
[account commitment item 44](account_id_commitment.md#11-open-items)
remains open for adoption by a network preserving State.

Use the new IPS1 and PQS1 descriptors and rederive verifier and manifest
identities. PQA1 embeds PQS1. The APX1 descriptor also binds the actual split.
No previous note verifier or layout decoder is selected on failure. See
[the quotient audit](zk_cryptographic_audit.md#zk-audit-37-proof-managed-note-profiles-disclosed-adjacent-quotient-blocks) for the limits of
the argument. These changes introduce no ABI version and grant no authority
to replace a live selection or restart a network. An already selected definition
remains immutable under the [governed rules](live_runtime_upgrades.md).

**IVM host and certificate framing, 2026-12-20.** The synthetic fixture takes
`fresh_genesis` for `genesis`, `execution_root` and `wire`. The
[baseline catalog](runtime_baseline_catalog.json) selects the single ABI V1
host definition `76021031…` in selection `65da3500…`. Re-executing the
previous test genesis changes its certified result even though the fixture
deploys no contract. The successor CommitQCs also require the
[length-prefixed signature bytes](../crates/iroha_sumeragi/src/types/signatures.rs).
Four validators with empty stores capture all three frames together. The
second block binds the genesis result and the third includes its parent's
certificate. Execution outputs alone leave the genesis header hash unchanged,
so the signed test genesis sets the payload retry interval to 250 ms. Its
genesis hash and derived `NetworkId` must differ from the previous fixture's.
The manifest binds the observer checkpoint to that same genesis. This local
test history grants no authority to change an installed definition, activate
a signing suite or reset a live network.

Classify by effect on the stored history, not by intent. When unsure, run the
pinned-history test and the read-only probes against a store written by the
previous build.

## Live-upgrade foundation

[`live_runtime_upgrades.md`](live_runtime_upgrades.md) replaces this
classification on a network that runs it. Until that network's foundation
genesis, every rule above applies unchanged. After it:

- adding an instruction, event, permission, parameter or storage definition is a
  governed change set, an ordinary change for the history rather than a
  `fresh_genesis` cutover;
- a change to anything a live selection contains ships as a new definition.
  Dispatch through the root's authenticated selection is the upgrade mechanism,
  not the version dispatch that rule 1 above prohibits;
- nodes start from authenticated checkpoints, and a retired definition's code is
  deleted once the checkpoint startup floor is above its last use. Blocks below
  the floor stay verifiable by their certificates and are re-executed only with
  the archived release, as "Obsolete histories" requires.

A network enters the foundation through a fresh genesis or, when it is already
running, through a one-time adoption at a governed checkpoint that becomes its
trust anchor (`live_runtime_upgrades.md` §13). Blocks before the anchor are
verified only with the archived predecessor release, and no bridge or import
survives the adoption.

## Obsolete histories

Keep evidence, not decoders. For a history that the current binary no longer
reads, retain as opaque bytes with digests: the stopped store, its signed
genesis and genesis hash, logs and exported telemetry, the last
`--check-storage` and `--check-config --json` reports of the build that wrote
it, and that build's source revision and build identity.

`scripts/first_release_history_evidence.py record` writes that manifest: every
store file with its size and SHA-256, the genesis, the two reports and what they
state about the history. `verify` recomputes the digests later. The tool hashes
bytes; it opens no store and decodes no block.

Diagnose an obsolete history with a binary built from the recorded revision.
The current tree gains no reader for it; a test that needs an obsolete shape
builds it locally and asserts its rejection. The Taira reset tooling follows the
same rule: a predecessor inventory is custody, never executable input.

## Snapshots and checkpoints

Ordinary snapshot restoration can resume a keyed State at height `H >= 2`
below the Kura tip. It authenticates the native certified prefix, checks the
claimed tip and undo, and keeps the State root that `H+1` certifies as a claim.
The decoder refuses a nonempty snapshot without the keyed State commitment,
because a World-only root does not authenticate the State-level fields.
`node::prepare` compares a cold capture of the complete selected State with
that claim before any block executes on it, then replays every stored block
after `H` against its certificate. World-only snapshots at a positive height,
H1-only snapshots and positive-height emergency Fast manifests require
fresh-State signed-genesis and certified-history replay.

Authenticated complete-State checkpoint restoration remains unfinished.
Transaction membership, canonical runtime policy and commit topologies are
outside the World accumulator; a matching World root does not authenticate them.
The original-source predecessor receipt is explicitly World-only and grants no
complete-State or IVM admission capability. Decoding a snapshot also does not
recreate the original native World publication cut. These implemented World and
history checks therefore do not establish complete-State checkpoint authority.

One offline program opens a State that has no certified successor yet:
`taira-cut-run`, at A, the last archived block of the original Taira network
(`state::taira_successor::source`). The four validators of A sign its height,
block hash and certified result, the digest of the converted State and the root
of the State that a node builds from it. The program verifies every original
proof from the signed genesis to A, compares that decision and its committee
with the signed ones, and accepts only a keyed State with the signed root, the
signed reservations and the matching migration receipt. It discards no
history and A is its tip, so there is no suffix to replay; A+1 names the signed
root as its parent. The source is compiled only with the Cargo feature
`taira-cut`. No node package enables that feature, and a node does not compile
with it. A node start still refuses a snapshot at or below A. The source is
deleted after the adoption.

A future authenticated checkpoint must state its height, block hash and
certified result, how they are authenticated against the genesis-bound
committee schedule, and the suffix it verifies: the blocks after the checkpoint,
replayed and compared with their certificates. It verifies nothing below its
height and cannot retroactively validate discarded history. A node restored
from one reports the height from which its history is verified.

## Halted chain

A chain that cannot commit is repaired by its operators: install a corrected
signed binary that still replays the current history, or carry out an explicitly
authorized reset. No on-chain approval, activation record or snapshot is part of
that path.

## Inventory and guard

The guard reads source text and the pinned fixture. It fails when:

- a history type admits a second version or a `Version` implementation is unlisted;
- a listed test disappears, is ignored or is conditionally compiled;
- the pinned history differs from its manifest or from the recorded digest;
- a history loader defines or imports a compatibility-named item that is neither
  a listed rejection helper nor a classified definition;
- a retired decoder or shim identifier reappears, or a retired trait
  implementation is written again (tests included);
- production source references a helper kept only for tests;
- a retired-artifact refusal changes its names, loses its call from the open
  path, or exists without being listed;
- a surface lacks a concrete artifact with a generator or checking test;
- the ABI V1 golden differs from the hash the inventory declares, a listed
  carrier does not carry that hash in every stated form (a text carrier the
  stated number of times, a capture or fixture in every program it holds), or
  the pinned history holds it while the declaration says no fresh genesis is
  needed;
- a probe or custody anchor of the obsolete-history evidence is gone;
- the section "Snapshots and checkpoints" changes or loses a statement the
  inventory lists, or the source no longer marks checkpoint restore as
  unimplemented, while the inventory is unchanged. This preserves the rule for
  future work. It is not evidence that a checkpoint exists.

The loader check is name-based. It does not see a fallback written inside an
existing function, a version `match` outside the `Version` trait or a neutral
name; review and the listed tests cover those. The guard does not run tests:
`--test-commands` prints the `cargo test` commands for exactly the listed tests,
and `blocked_test_targets` names targets that do not build today, so their tests
are not counted as evidence. The real-peer tests start `iroha3d`: their lines
are preceded by the daemon build and carry `TEST_NETWORK_BIN_IROHAD`, so each
line runs as printed from the repository root. Whether a retired artifact is refused at run time
is established by `every_inventoried_retired_store_artifact_stops_strict_startup`,
which plants each listed artifact in a real store.

`open_findings` lists compatibility constructs owned by other tasks, each with a
source anchor. `--report` prints them as `path:line`. When an owner removes one,
the guard reports the stale entry: delete it and list what was removed under
`retired_identifiers`.
