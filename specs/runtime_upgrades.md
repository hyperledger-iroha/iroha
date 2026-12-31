# Runtime change sets — as built

Status: as built, 2026-11-11. [`live_runtime_upgrades.md`](live_runtime_upgrades.md) is the
design; this document records the implemented surface of its change-set lifecycle (§6) for the
universal root. The ABI-v1 manifest records, their `ProposeRuntimeUpgrade`,
`ActivateRuntimeUpgrade` and `CancelRuntimeUpgrade` instructions, the
`CanProposeRuntimeUpgrade` and `CanManageRuntimeUpgrades` permissions, the
`world.runtime_upgrades` table, and the `governance.runtime_upgrade_provenance` node configuration
and its admission check are deleted.

## Model

- A World is founded on the release's baseline selection (`iroha_core::runtime::catalog`,
  pinned in [`runtime_baseline_catalog.json`](runtime_baseline_catalog.json)).
  `world.runtime_definitions` holds the published definitions and `world.runtime_selection` the
  one `RootSelectionV1` the universal root executes. Every instruction resolves against that
  selection; an unbound wire ID or a restricted definition fails with a stable
  `RuntimeRejectionV1`.
- A `ChangeSetV1` (`iroha_data_model::runtime::lifecycle`) moves the root from its `predecessor`
  selection to its declared, closed `successor` by publishing new definitions and applying
  ordered `SelectionTransitionV1`s. Its canonical bytes bind the earliest activation height
  `H = effective_height`. Their domain-separated hash identifies the change set.
- `world.runtime_change_sets` keeps one `ChangeSetRecordV1` per change set: the change set, its
  status (`Scheduled`, `Activated(h)`, `Lapsed(h)`, `Cancelled(h)`), the notice frozen at proposal,
  the support window frozen at scheduling, proposal and approval times, and the latest
  `SignedSupportAttestationV1` of each validator. The status records the actual transition height `h`.

## Lifecycle

The Lean model follows a SORA Parliament runtime proposal from its deciding juries through
the enactment receipt, signed support and block-start activation. It also proves terminal
row permanence and preservation of registered execution obligations. Source-derived refinement
proofs cover the journal used by the deciding jury, G3 schedule/cancel, receipt admission,
the block-start selection and descriptor writes, and the separate administrator certificate
for scheduling or cancelling a change on a permissioned data space root.
The proof guide names the storage, native execution and cryptographic assumptions. [Theorems and verification commands](../formal/lean/README.md#sora-parliament-and-governed-runtime-upgrades)

1. **Propose.** The baseline `ProposeRuntimeUpgradeProposal { action: RuntimeUpgradeActionV1 }`
   submits `Schedule(change_set)` or `Cancel(id)` to SORA Parliament. It needs the unit permission
   `CanProposeRuntimeChangeSet`. Admission reads the committed policy
   `runtime_upgrade_policy_v1` (`RuntimeUpgradePolicyV1`); a root without it admits no change set.
   The release addition `ProposeEndorsedRuntimeUpgradeProposal { action, provenance }` carries the
   release signers' endorsements the committed provenance policy requires (below); the baseline
   proposal keeps its frozen layout and checks no provenance.
   This route requires a change set naming this network and the universal root. Independent
   child roots use [administrator certificates](#independently-governed-child-roots).
   The change set must give the policy's block notice (the disable notice if it restricts, deactivates, unbinds
   or retires anything) and apply to the selection that scheduled change sets will leave at its
   height. Admission freezes the notice and committed proposal time.
2. **Approve.** Parliament enactment checks the change against the current selection again,
   requires a future `H` and freezes `W = support_window_blocks` from the committed policy.
   Proposal admission and scheduling both check that the exclusive end `H + W` fits in `u64`.
   Scheduling records `Scheduled` (event `RuntimeUpgradeEvent::Scheduled`). Cancellation
   records `Cancelled` (`Canceled`).
3. **Attest.** `AttestRuntimeSupportV1 { attestation }` records one validator's signed support:
   the change set, its predecessor and successor, network, root, the tested checkpoint, a validity
   interval, the release digest and the validator. It names no committee. The signer must be a
   member of the authenticated committee for the carrier block. For this change set and key,
   a shorter expiry is refused. At the same expiry the tested checkpoint must be at least
   as high. A tie is admissible and still requires a valid signature. Each admitted statement
   replaces the preceding one (`Attested`). A roster change retains the statement. The node
   (`iroha_core::runtime::attestation`) resolves the successor the change set produces from
   committed State and checks the compiled definitions and output capacity of that exact
   composition. The support read and signature both account for C10 registrations retained
   across closure. Only a committee member signs, using its own validator key. The node
   signs `[H, H + W)`. Admission requires coverage of that whole window. The attestation
   binds the release digest,
   `H(RELEASE_DOMAIN ‖ build status ‖ every definition the release implements)`.
   The node currently records the committed height it inspected in `tested_checkpoint`.
   A copied-store qualification report still requires independent replay evidence.
4. **Activate, wait or lapse.** At block start `h`, before transactions, visit scheduled
   changes with `H ≤ h` in `(H, id)` order. Within `[H, H + W)`, activation requires elapsed
   notice, support from every key on the ready committee for `h` and an applicable successor.
   Parent State authenticates the committee. A missing or pending slot supplies no authority.
   Valid statements count when their keys are present, including after they rejoin.

   Activation checks that the successor retains active SCCP verifiers. Once the release
   confirms support, it checks SCCP accounting, SoraCloud and pool policies and stages the
   SoraFS replication index. Only the activated branch writes the index and emits `Activated`.

   A change with the expected predecessor waits for notice to elapse or support to arrive.
   Once one change waits, every later due change is blocked for this block. Any change still
   waiting or blocked at `H + W − 1` lapses. An unblocked change lapses immediately on a
   predecessor mismatch or structural rejection at activation. Waiting emits no event.
   `Lapsed` records the identity and height. The keyed State rehearsal names missing signers when
   support is the first unmet condition.
5. **Stop the unsupported.** Check each successor before staging its writes, even if a later
   change in the same block removes the definition. After deterministic lapse checks, verify
   that the committed output limits cover that successor and retained C10 registrations.
   Check the final selection again against the resulting World. Insufficient capacity stops
   block start with `UnsupportedRuntime` and leaves the scheduled changes unpublished.
   Restore and the committed release read enforce the same capacity check.
   If a checked selection names a definition this release does not
   implement, block start fails with `StateStorageAdmissionError::UnsupportedRuntime`, which
   consensus classifies as recovery-required: the node halts with
   `PublicationRecoveryRequired(height)` before judging the block (served by
   `/v1/sumeragi/status` and `sumeragi_halted{reason="publication_recovery_required"}`; the halt
   reason names the selection and the first definition the release lacks) and resumes once a
   release that executes the selection replaces it. `GET /v1/runtime/release` reports the same
   before the boundary: for the committed selection and the successor of each scheduled change
   set, whether this release executes it and, if not, the definition it lacks.

IVM admission accepts a contract only when its ABI hash is one of the host profiles the committed
selection activates.

## Release additions

Once a network installs the baseline it executes it unchanged, so a release adds instructions and
World fields after it (design §4, "Add an instruction", "Add storage"):

- **Declaration.** `iroha_core::runtime::catalog::additions::ADDITIONS` lists each addition: a
  native module, the wire IDs it adds, the earlier wire IDs it rebinds and the World tables and
  cells it adds (a cell with the canonical bytes of its initial value and the installer that writes
  them). The baseline binds the foundation roster. The pinned inventory
  (`runtime_baseline_catalog.json`) lists only the baseline, so a new instruction or field fails it
  until it is declared. Every baseline instruction's payload layout is pinned too
  (`runtime_baseline_instruction_layouts.tsv`, checked by `iroha_data_model`'s
  `baseline_instruction_layouts_stay_frozen`), because an interface descriptor names only the
  payload's nominal type. The test authenticates the 410-row capture and checks every
  wire ID in order. The foundation catalog binds all 410 instructions, including
  `soracloud::SetSoracloudRuntimeState`. The service handler checks the caller's
  authority before accepting a report.
  For fresh genesis, 20 payloads use the [reviewed target layouts](runtime_successor_instruction_layouts.tsv).
  The test checks those layouts, all 390 unchanged layouts and the digest of all
  410 strict registrations. The target layout for `CreateParliamentGovernanceAttemptV1`
  includes `ProposalKind::EconomicMandate` at tag 10. Its constitutional terms
  carry a `round` number. Core fixes the [voter roll](governance_pipeline.md)
  at the first assembly's first draw request. The installed attempt decoder
  rejects that proposal. Preparing a successor envelope grants no
  execution authority. Creating an economic attempt requires the root to
  select the producer finance instruction. `RegisterAtomicPrivateSettlementPrepareV1`
  and `FinalizeAtomicPrivateSettlementV1` carry suite-tagged quorum signatures through their
  phase certificates. The [storage evidence](runtime_pq_genesis_storage_layouts.md) covers
  the corresponding staged locks and receipts. These pins cannot change an installed selection.
  `CommitGameCheckpointV1` still carries the two-field
  `SignedGameCheckpointV1`. `iroha.game.stock_replay.v1` adds the independent
  `CommitStockCheckpointV1` and `SettleStockSessionV1` interfaces, a
  `SignedStockCheckpointV1` payload with a required replay vector and
  `world.replay_game_sessions` storage. The installed `SettleGameSessionV1` keeps its
  byte-based verification price. Only the Stock settlement reserves replay work. The implementation binds the
  [Stock source descriptor](../crates/iroha_data_model/src/game/stock_profile_v1.txt).
  Publishing or staging these definitions leaves original sessions authoritative.
  The [Taira deployment decision](account_id_commitment.md#92-owner-decision-and-taira)
  preserves its installed selection.

  Earlier trigger changes affected `iroha.register` and `RegisterSmartContractCode`. Their
  trigger filters gained `RuntimeRejectionV1::MalformedPayload` and the `ContainmentReviewed`
  and `ContainmentResolved` bits of `RuntimeUpgradeEventSet`. Those additions preserved the
  earlier tags. Build a660d601da cannot decode a payload using those additions.
  `iroha.kagemusha.wallet.ledger.v1` likewise gained three appended
  actions, the native-suffix Unload stages `SuffixUnloadBegin`, `SuffixUnloadAppend` and
  `SuffixUnloadFinalize` (wire tags 11–13); its earlier actions keep their tags and bytes, and the
  stages keep their rows in the installed `world.kagemusha_wallet_ledger` table, so they need no
  addition and no new table. The threshold-key lifecycle retains its original three actions and frozen layout.
  The owner-authorized Taira SoraFS repair is a separate instruction and kernel
  (`sorafs/taira_repair_v1.md`); it does not reinterpret that lifecycle.
  A storage descriptor likewise names only its value's nominal type. The independent
  `runtime_baseline_storage_layouts.tsv` release-evidence fixture pins the recursive key and value
  schema of every storage definition installed by the baseline, using the typed State authority
  registry. Semantic projections include their owned DTO shape; separate projection/DTO conformance
  tests cover their manual encoders. The guard refuses a projection without an evidence owner and
  does not prove arbitrary manual serializer semantics. These local hashes do not change
  definition IDs or State commitments, and their initial capture does not qualify an older
  release. A layout change requires the existing codec to remain or a governed storage successor
  and migration; regenerating this fixture does not authorize it.

  This release declares the following additions, in activation order:
  `iroha.runtime.endorsed_change_set_proposal.v1`, and `iroha.game_partition.v1`, which adds the
  six `iroha.game_partition.*.v1` instructions and the `world.game_partitions` table. Operator
  drafting and node-owned support signing refuse newly selecting its export definitions
  until in-flight unit exports own captured completion obligations. This also refuses dependent
  additions and service recompositions that introduce those definitions. Pure catalog assembly
  remains available for schema inventories and component fixtures; it grants no activation
  authority. This is a release qualification guard, not a retrofit to the frozen kernel's
  consensus rules. Already selected historical definitions remain executable, and containment,
  drain and retirement remain possible. The third addition, `iroha.sorafs.bootstrap.repair.v1`,
  publishes a new interface, implementation and separately identified kernel; its exact
  Taira-only transition changes no existing binding, profile or installed storage.
  The independent `iroha.sorafs.authority_governance.v1` candidate adds two tolerant
  proposal/attempt interfaces and three authority tables, selecting nondelegable
  permission-mutation services. Its draft keeps the existing repair kernel and
  does not install game partitions. It supports the baseline services composition;
  other service compositions fail closed. Both the Parliament-grantable completion
  permission and the provider owner's exact completion-signer policy remain
  required. Its protected gateway and provider-source HTTP operations refuse
  delegated account signing keys under the selected authority services.
  [Authority governance](sorafs_authority_governance.md) describes the
  paired term approvals and the outstanding current-governance activation prerequisites.
  The independent `iroha.sorafs.reliability.v1` successor rebinds the seventeen
  SoraFS interfaces listed in `runtime/catalog/additions.rs` as a group.
  The [pin contract](sorafs/pin_registry_plan.md#governed-reliability-rules)
  specifies the activation inventory, derived indexes and retained evidence.
  Live registered obligations that can reach predecessor SoraFS bindings,
  including through a nested call, must complete or expire before activation.
  An active orderbook or open settlement channel prevents the terms from
  changing beneath a funded order. Each receipt requires the buyer's original
  signed transaction over the exact provider-signed receipt.
  The independent `iroha.runtime.lifecycle.v1` addition is the kernel's lifecycle State: the
  `world.runtime_obligations`, `world.runtime_migrations` and `world.runtime_boundaries` tables,
  the two `iroha.runtime.obligation.*.v1` instructions and the two `iroha.runtime.boundary.*.v1`
  instructions (Obligations, Migrations and Checkpoint records, below). It is independent of the
  ordered additions, which do not declare its tables. An implementation commits its services profile and
  the closure it may touch, and an interface the events it may emit, so the catalog compiles
  the addition once per predecessor family it supports (`runtime::catalog::kernel_lifecycle`):
  the baseline, Time, Ironwood and Ironwood with Time. Each composition keeps the addition's
  tables and wire IDs and takes the family's services profile, the events of its native bundle
  and that bundle's declared closure; the baseline family's composition is the addition as
  declared. Later native service compositions also index the lifecycle and contract bridge
  replacements already compiled for their predecessor. A root that selects anonymous
  Parliament can draft the lifecycle addition, then its contract bridge, with C10 selected
  before or after those steps. The bridge still requires the obligation registry. A root
  whose services profile no family uses gets no draft. Compact Time witnesses require
  complete binding groups with distinct active owners. Core checks the selected
  implementations and interfaces against the catalog. The Python verifier pins the
  [ordered binding table](ironwood_activation_runbook.md) for each supported composition.
- **Definitions.** Each addition publishes one native implementation, one interface per wire ID it
  adds and one storage definition per field; a cell's definition carries its initial bytes. Like
  the baseline bundle it declares a conservative superset of dependencies, every storage definition
  and interface of the baseline and of the additions before it, so additions activate in
  declaration order. The catalog publishes them without installing or activating anything.
- **Activation.** `ReleaseCatalog::activation(module, current, published, network, height,
  qualification)` drafts the change set that moves a root to an addition: it publishes the
  definitions the root lacks, installs the addition's storage, activates its interfaces and
  implementation and binds its wire IDs and rebinds to it. Until it activates, every release
  rejects an added wire ID as `definition_inactive`, and a release without the addition stops
  before executing the activation block.
- **Dispatch.** Execution runs the implementation the selection binds: `runtime::resolve`
  returns it, an addition that rebinds a wire ID answers it with its own handler
  (`ADDITION_HANDLERS` in `smartcontracts/isi/mod.rs`, required for every rebind), and every
  other implementation runs the instruction type's native handler.
- **Storage installation.** Installing a table starts it empty. Installing a cell writes the
  initial bytes its published definition declares through the installer of the release that adds
  it; a node whose release lacks the storage stops at block start like any unsupported node. The
  World root commits installed storage from its installation height.
- **Snapshots.** A snapshot holds the World members its selection installs (design §5.5). The
  writer leaves out each top-level member whose storage is not installed
  (`runtime::uninstalled_world_members`), and a restore reads it as its empty default and refuses a
  snapshot that carries it. Until a change set installs an addition's storage, a node of this
  release therefore writes the snapshots a node of the previous release writes, and a rollback
  before activation is a binary swap. A field is installed when the selection installs a storage
  definition of its namespace, whichever definition that is, so a field stays in snapshots when
  an identity cutover replaces its definition.
- **Nested fields.** An addition may also add a field inside a nested World owner. The field
  registry names each field's snapshot member (`authority_registry::Field::member`), the writer
  leaves an uninstalled nested member out of its owner's object, and the owner's reader refuses
  a snapshot that carries it and reads it as empty. The trigger set (`world.triggers`) is the one
  nested owner; it decodes and re-encodes through the selection, so the canonical-bytes check of
  a restore still holds. `runtime::SELECTION_AWARE_OWNERS` lists the owners whose reader applies
  the selection, a test requires every nested owner of the World to be listed, and the catalog
  refuses an addition whose field has no such member.

### Governed layout replacement candidate

The candidate is available for offline qualification. It grants no support
attestation and cannot be activated by the current dispatcher. The release
guards for the installed registry and State remain mandatory.

The [installed source preflight](../crates/iroha_core/src/runtime/migration/installed.rs)
binds to one State view. It checks closure, release support and exact published
descriptors before inspecting authenticated bytes supplied by the caller.
Each of the 20 retained instruction frames must match its original interface
and wire ID. A successor envelope cannot substitute for one of those frames.

The [SCCP projection](../crates/iroha_data_model/src/isi/installed_sccp/storage.rs)
checks bare compact Norito keys and values of 20 direct tables, including each
route's ID and genesis-derived escrow and each light client's chain and parameters.
The installed selector accepts the TON testnet XOR route and refuses the new KUSD
profile. Both codecs must reproduce the exact source bytes.

For the eight other tables, [retained row inspection](../crates/iroha_core/src/runtime/layout_upgrade/preflight.rs)
requires the exact selected baseline storage ID and bare compact V1 leaves.
It checks the source and successor types for the owned trigger action, contract manifest,
sponsor revision and governance proposal. Manifest inspection and copy require the artifact key's
code hash and the presence of the ABI hash. Artifact verification remains with
the contract owner. Proposal inspection, copy and mirroring check the typed
content fingerprint against the key, the numeric and operator invariants of
restore, and the original network ID of an SCCP proposal. The complete snapshot
still owns attempt lineage and proposal status. Inspection of settlement and
SoraCloud rows uses the offline program's typed checks and discards the
projected leaf. It compares a
retained signed receipt's canonical payload with the exact source leaf.
A live obligation still requires the original owner. The Ironwood trigger table
has its own storage identity and cannot use this baseline projection.

[Layout checks](../crates/iroha_core/src/state/authority_registry/storage_layout/installed.rs)
compare the source schemas with the frozen evidence and the targets with the
World registry. Inspection, copy and mirroring use the same compact leaves.
These checks do not establish row membership, authority or readiness for cutover.

- [Instruction pairs](../crates/iroha_data_model/src/isi/layout_successors.rs)
  assign 20 distinct IDs. An unsigned successor envelope takes a fresh signature.
  A source frame is checked only with its assigned installed codec. The five-network
  SCCP selector also applies in contract manifests, triggers and Parliament actions.
  The candidate Parliament attempt instruction and proposal table share the
  expanded `ProposalKind` schema. Its `EconomicMandate` variant belongs to the
  qualified anonymous attempt flow. The ordinary table refuses it on insertion
  and restore, and the ordinary attempt creator requires an admitted table row.
  A signed service report cannot attest a later revision, process or observation.
  A committee certificate cannot be recast as a suite-tagged certificate.
  The installed sponsor staging instruction accepts exactly six selector variants.
  Private payment terms and individual fee limits require the successor on a
  retained root. Rebinding the program handler cannot change its wire format.
  Sponsor copy and mirror require the program and nonzero revision in each key
  to match its value. Both preserve the installed bytes. No selector is dropped.
- [Runtime drafts](../crates/iroha_core/src/runtime/layout_upgrade/definitions.rs)
  use the selected root, lifecycle, published definitions and migration records.
  The universal root requires SORA Parliament. A separately signed permissioned
  data space root requires its own administrator service. Neither draft confers
  authority or changes notice, qualification, attestation or activation rules.
- Start installs 28 empty tables and their ordered migration programs. The 16
  changed keys and 14 changed values include two tables with both positions changed.
  Copy and mirror take bare compact V1 State leaves and the authenticated
  source network. They reject transport frames, a route under another
  network's escrow, invalid light-client parameters and noncanonical replica
  slots. A local resource refusal defers inspection. It cannot invalidate a row.
  Copy seeks beyond the last typed source key and produces at most two effects
  with one lookahead. The storage owner must supply contiguous rows and commit
  the effects and cursor atomically. Updates and deletions mirror the copied prefix
  through suspension or fault, then the whole table after copy completion.
  Completed mirrors and drains validate every nonempty retained cursor as a
  source key. The drain preserves that cursor and starts at the least remaining
  key. An empty copy still mirrors later insertions until cutover. Drafts
  require a common start and cutover across the cohort. The copied row count
  must fit the possible copy stages before cutover. A nonfinal copy fills
  both slots. The last can be empty if a writer deleted the lookahead.
  Drains count as stages and never increase the copied row count.
- Settlement receipts retain their exact signed frames. Roster membership and
  historical finality still depend on the authenticated source State. Staged locks
  must drain under their original owner. A live replica observation or suspended
  lease requires resolution before migration. Cutover and retirement drafts also
  check the original lock and replica tables for emptiness. No process generation, assignment,
  proof or permission is synthesized.
- Cutover requires every copy complete. The draft replaces affected native
  dependencies and bindings together, preserving invocation limits and permissions.
  The replacement of the timed-OVN creator inherits its admission closure
  or stronger restriction at cutover. The transition interface retains its
  original restriction. Other unresolved restrictions on replaced definitions
  and registered completion obligations can block cutover. Retirement
  requires all old tables drained. A stale write must halt the drain.

The [successor replay reader](../crates/iroha_core/src/runtime/layout_upgrade/definitions/replay.rs)
recomputes the candidate interfaces, native owners and storage definitions
and compares them with the selected publications. It checks successor
envelopes against the exact selected interface and implementation. It compares
source and target rows in typed order, rejecting a missing, duplicated or extra
row on either side. Compare corresponding ranges after the final mirror and
before any drain or successor mutation. Each snapshot cut requires its own
authenticated selection, network, height and range coverage.
The reader cannot attest release support, authenticate the cut, execute a
transaction or establish that every row was present.

The [successor instruction](runtime_successor_instruction_layouts.tsv) and
[storage](runtime_successor_storage_layouts.tsv) evidence files are test inputs.
They neither change the frozen captures nor authorize transitions. The candidate
covers 30 of the [37 storage positions changed for fresh genesis](runtime_pq_genesis_storage_layouts.md).
For 29 of those positions the governed target and fresh State have the same
structural digest. The exception is the settlement receipt value. Its governed
record distinguishes an installed signed frame from a newly issued receipt.
The [layout test](../crates/iroha_core/src/state/authority_registry/storage_layout.rs)
checks this distinction against both inventories.
The seven staking, epoch and AMX positions are outside this migration. Before
declaring live support, bind the typed codecs to both the dispatch and State owners, including
snapshot restoration and historical replay, and qualify the entire composition.

## Independently governed child roots

The new dormant `iroha.runtime.child_admin.v1` addition carries explicit threshold
administration for an independently signed data space root. Its canonical authority
cell starts empty; only the original authenticated signed-genesis foundation installs
revision-one administrators. Direct signed action certificates bind the entire root,
policy and nonce. The signed policy identity includes `notice.support_window_blocks`.
Scheduling freezes both notice and window from that committed child policy. Rotation
cannot change an existing record. Activation still requires every validator's support.
The [child-admin contract](runtime/child_admin_v1.md) defines the source boundary,
rotation, immutable foundation, lineage and remaining qualification. Existing children
have no inferred administrator or live initialization path.

The additions `iroha.dataspace.fee_custody.v1` and
`iroha.dataspace.fee_sponsorship.v1` move all eleven sponsor instruction
bindings together. The guard reserves custody before activation and after
retirement. New governed deployments sign the guarded selection at H1.
The sponsorship owner admits the private-only stage selectors. Earlier
selections retain their malformed-payload verdict for those tags. Drafting and the actual activation
boundary check the [local custody preconditions](nexus_fee_model.md#independent-private-data-spaces).
Only the signed child administrator route can select these additions. Split
bindings and unguarded removal are refused. Retiring to guarded custody
requires complete program closure, withdrawal, removal of enrollments and
discharge of escrow obligations. Normal lineage checks still apply.

## Envelopes

Every release decodes the same bytes alike and stops at the same envelope (design §5.2):

- **Opaque envelopes.** Every `InstructionBox` decoder goes through
  `isi::decode_instruction_envelope`. A wire ID the release registers decodes into its typed
  instruction; any other well-formed wire ID (`isi::is_well_formed_wire_id`: the interface wire-ID
  rule, at most 192 bytes of ASCII letters, digits and `. _ : - @ /`) decodes into an
  `OpaqueInstructionV1` that keeps the exact frame and re-encodes as the same pair, so hashes and
  signatures do not depend on the release. A wire ID breaking the rule, and malformed pair framing,
  stay decode errors. `isi::decode_instruction_from_pair` remains the strict typed decoder for
  clients. Signed attachment actions name wire IDs under the same rule, never by registration.
  Inside the trigger lifecycle Action scanner's validation scope, both decoders admit only the
  release's static built-in inventory and charge every nested instruction frame to the scanner's
  cumulative frame and work limits. A nested unregistered wire ID is therefore refused there, as
  a top-level one is.
- **Tolerant registration.** An addition's instructions register with
  `built_in_wire_id!(T => "id", tolerant)`: a frame that is not the canonical frame of a payload
  the decoder accepts (invalid bytes or the decoder's own protocol limits) yields the opaque
  envelope an earlier release keeps, never a decode error; a local refusal (allocator failure or
  the caller's enclosing decode budget) stays an error. Baseline instructions register strictly.
- **Validation.** Before any instruction-dependent step (admission, fees, policies, scope),
  transaction validation refuses the transaction at its first top-level envelope (instructions and
  batch instruction items, in order) that execution can never apply: an unbound wire ID
  (`definition_inactive`), or a bound envelope the release kept opaque (`malformed_payload`, after
  its restrictions), committed exactly as execution commits it (`runtime::envelope`). A decoded
  envelope's restrictions stay with execution and its obligation context. Queue admission refuses
  such a transaction against the committed selection (`queue::Error::RuntimeRejected`, Torii code
  `definition_inactive` or `malformed_payload`). Envelopes emitted during execution (contracts,
  triggers, approved proposals) get the same refusals when they execute, before any executor's
  own admission.

## Emergency containment

`ContainRuntimeV1 { containment, endorsements }` lets the runtime emergency panel restrict
definitions without waiting for Parliament (design §7.1). The committed parameter
`runtime_emergency_panel_v1` (`RuntimeEmergencyPanelV1`) holds the sorted, disjoint primary and
backup members, the threshold (at least two thirds of each panel), the term end and the lease
bounds; a root without it admits no containment. Any account may submit; Core requires the
threshold of distinct members of one panel to have endorsed the `ContainmentV1` identity within
30 minutes before the block's committed time, the term to be running, the lease to lie within the
bounds and the containment to name this network and the universal root.

- **Effect.** Every target is an active interface or implementation that answers no governance
  (`iroha.instruction.v1::governance::*`), parameter (`iroha.set_parameter`) or lifecycle
  (`iroha.runtime.*`) wire ID. From the next height it is `AdmissionClosed` (or `CompletionOnly`),
  unless already restricted at least as much. The `ContainmentRecordV1` in
  `world.runtime_containments` records each restriction it replaced (`Contained`). A root that
  has activated the kernel's lifecycle State also contains a running migration (its record is
  `Running`), only by closing its admission: its stages stop while its cursor and write barrier
  stay, and expiry or a lift resumes it. Containment never cuts a migration over; any other
  root refuses a migration target as the baseline does.
- **Ratification case.** Each containment opens a case that ordinary governance closes with change
  sets. When Parliament admits or approves a change set that addresses a contained definition (it
  activates, deactivates, restricts or lifts it, or binds or unbinds a wire ID behind it), the
  record's `review` notes that change set and height (`ContainmentReviewed`). When the change sets
  activating at a height take over every restriction the containment held, it becomes `Resolved`
  (`ContainmentResolved`). A change set approved before the incident names the selection that
  containment replaced, so it no longer applies and cannot undo it.
- **Renewal.** A containment of the same incident, targets and kind, with fresh endorsements, takes
  the lease over once half of it has passed, and only with review progress recorded since the
  containment it renews; the old record becomes `Renewed` and the new one carries the progress
  over.
- **Expiry.** At block start, after the height's change sets, a containment whose lease ended
  restores every restriction it still holds and becomes `Expired` (`ContainmentExpired`). A
  restriction governance changed in the meantime is no longer held, so ratification, repair or a
  lift through an ordinary change set is never undone.

CLI: `iroha ops runtime contain list` reads the records; `iroha ops runtime contain endorse --file
<containment.json> --member-key-file <path>
[--at-ms <ms>]` prints one member's `EndorsementV1`; `iroha ops runtime contain submit --file
<containment.json> --endorsement <file>...` submits them.

## Obligations

Two kinds of committed State are obligations (design §7.2, `iroha_core::runtime::obligations`);
each committed record is its registration:

- a live asset escrow or lock (status `Open`, `Accepted`, `PaymentSent`, `Disputed` or `Locked`)
  in `world.asset_escrows`;
- a live AMX participation (`sumeragi.md` §11): on the global chain, a transaction of
  `world.sumeragi_amx` whose `Begin` is recorded and that is not decided; on a participant root,
  an escrow in `world.sumeragi_amx_participant` of a `Yes` vote that no decision has settled. A
  `No` vote escrows nothing and is not live.

A restriction never removes their settlement authority:

- **Dispatch.** While a definition behind an instruction has admission closed, the instructions
  that continue or complete a live obligation still run; while it is completion-only, only the
  completions run. Starting new work runs under neither, and disabling stops every instruction.
  Accepting an escrow's offer continues it; marking payment sent, releasing, cancelling, opening
  or resolving a dispute, attesting a condition, drawing down and expiring (with the
  controlled-lock forms) complete it; opening custody is new work. On the global chain, relaying a
  `Prepared` proof or expiring completes an undecided transaction, and relaying a participant's
  handoff completes the undecided transactions it takes part in. On a participant, settling
  completes its unsettled escrow of the decided transaction, and relaying a global handoff, which
  a decision certified in a later global epoch needs, completes its unsettled escrows. Registering,
  beginning and preparing are new work: a participant cannot tie a `Prepare` to an admitted
  transaction before verifying its proof, and refusing one strands nothing, because the global
  chain aborts by the deadline and the `Yes` voters settle that abort. The deadline step is a
  block hook, not an instruction.
- **Activation without captured custody.** A change set whose successor changes an original binding of a live obligation's
  completions or of their transitive declared calls (rebinding, unbinding or newly binding it), or
  stops executing a required definition the predecessor executes (its storage, the kernel, the
  commitment or services profile, and for escrows the host profiles, since controlled locks invoke
  contracts), lapses when evaluated for activation. AMX completions are native and retain no host
  profile. A binding the predecessor already leaves out, or a definition it already disables, is
  no part of the executable closure: keeping it so blocks no change set, and lifting such a
  restriction restores the same code. The baseline bundle conservatively declares all its native
  callees. Keeping a replacement active does not transfer the original obligation to it. Until
  a root selects native escrow capture below, rebinding those escrow dependencies requires
  draining the obligations first: closing admission to new escrows, `Begin` and `Prepare`, then completing
  what is live. AMX requires the same drain until its independent capture service is selected.
- **Closure.** A selection's completion closure may name the kernel and the commitment and
  services profiles besides active and installed definitions, but no disabled one
  (`SelectionError::ObligationStranded`). A restriction targets only an active or installed
  definition; the kernel and profiles are replaced, never restricted.
- **Executor replacement.** `Executor::migrate` refuses while any obligation remains live (an
  escrow or lock, an undecided AMX transaction or an unsettled AMX escrow), before loading code or
  running migration effects. This includes identical-code migrations, which can still change
  permissions or State. Replacing the authorization component requires drained obligations until
  captured completion authority or a certified transfer is implemented.
- **Every execution path.** Resolution, with restrictions and the obligation an instruction acts
  on, runs before any check that depends on what the instruction is, on every path that executes
  one: the native dispatch table and the controlled-lock, linked-FI and multisig paths that bypass
  it. A containment therefore holds whichever path runs an instruction.

### Captured native escrow custody

The independent `iroha.runtime.native_escrow_capture.v1` addition selects a new escrow-opening
implementation and services profile with the `world.runtime_escrow_captures` table. Activation
drains earlier live custody; it never reconstructs an original capture from current bindings.
The frozen escrow record and baseline definitions remain unchanged.

Before funding, each native owner prepares its canonical completion graph and binds it to the
escrow's immutable custody identity, fixed recipient and conditional release terms. The row and
capture publish together. Ordinary progress retains the capture; successful terminal custody
updates remove it. A child orderbook lock inherits its parent's original graph before partitioning
funds. Restore refuses missing, orphaned or substituted captures.

Direct marketplace, generic-lock, conditional and controlled-lock operations select that captured
graph before permissions and native execution, retaining current restrictions. Acceptance remains
`Continue`, so completion-only still refuses it. A caller's registered terminal effect cannot
replace the escrow's context or turn acceptance into completion; matching registered consent is
consumed only after success. Nested contexts must agree, and scope cleanup restores the enclosing
selection on rejection or unwind without changing the canonical selection.

Controlled-lock captures retain native runtime bindings and host profiles. Existing controller
authentication still requires the active contract instance; these captures do not retain a
deployed contract's earlier code or bypass its lifecycle. Contract-owned captured execution and
the new host-profile kernel call remain separate work.

Orderbook operations can act on several locks, so their original graph remains pinned while any
orderbook custody lives. Internal monetary paths check the actual execution context before moving
funds, including when an enclosing registered obligation selected older code. Root-wide profile
changes and executor replacement still require draining custody. These source paths require the
current candidate's funded and transition regressions; they do not qualify AMX or game exports.
Until native parent completion dispatch is implemented, live orderbook custody also prevents
admission-closed or completion-only restrictions on cancellation, maintenance and settlement-receipt
interfaces or their shared implementations. New-order and matching interfaces can still close so
custody can drain. Emergency disabling retains its separate quarantine semantics.

### Captured native AMX custody

The independent `iroha.runtime.native_amx_capture.v1` addition installs
`world.runtime_amx_captures` and a services profile owning native AMX decisions, settlement and
automatic deadline expiry. Activation drains prior undecided global transactions and unsettled
participant Yes custody; it never infers their original authority from current bindings. The
frozen baseline and original AMX record layouts remain unchanged.

The catalog can draft this addition from a signed child foundation under the
data space's own administrator policy. Selecting AMX preserves the other services,
including restricted ledger reads and their paired grant and revoke bindings.
Consent, native escrow and AMX capture can be selected in any order. Each root
still needs its own approved change and must satisfy the activation drain.

Before a Begin witness or a verified Yes witness and debit, the native owner captures its
original completion graph and immutable opening identity. Global captures bind the original
Begin, timing and participant tracker identities; participant captures bind the authenticated
global root, original vote and exact funded monetary effects. Only a successful authoritative
decision or settlement removes its capture. Local codec and allocation refusals retain their
typed resource custody and leave the original owner retryable.

Direct relays, expiry and settlement execute the captured bindings with current restrictions.
Every operation that changes a shared tracker checks all its live owners; differing original
contexts refuse before mutation. A creator, unknown transaction or empty handoff cohort has
ordinary admission and cannot borrow an enclosing completion capability. New work must also
agree with existing shared tracker custody. Restore refuses missing, orphaned or substituted
captures and inconsistent cohorts.

Automatic expiry checks every due capture and disabled dependency before its first witness,
then removes captures only after all original decision writes succeed. Its pinned services
profile supplies the fixed finalizer. AMX operations invoke no IVM code, so their captures retain
no unrelated host profile; transitive implementation dependencies remain retained. Root kernel,
commitment or services changes and executor replacement still require draining live custody.
These connected source paths require the current candidate's signed-root, resource-refusal and
transition regressions before qualification.

### Captured native game transfers

The independent `iroha.runtime.native_game_capture.v1` addition installs
`world.runtime_game_transfers` together with its native transfer service. It composes with the
game-partition and lifecycle additions; activation refuses existing export/import receipts rather
than inventing reservations or original completion authority for earlier transfers.

The source first records an export intent and locks its exact unit. A certified intent admits a
destination reservation, which holds both unit and receipt capacity and captures the destination's
completion graph. Only the certified reservation permits source removal. The destination imports
the certified export and emits an acknowledgement; the source releases its capture only after
verifying that acknowledgement. Each remote step verifies the registered peer's finality and the
exact original ordinary-write inclusion. Permanent export tombstones, import receipts and transfer
identities prevent replay and duplicate custody. The native service retains no unrelated IVM host
profile. Source export is a continuation; cancellation, import and acknowledgement are completions.

Every record a step publishes or compares is one counted canonical frame, charged to the caller's
allocation allowance and reserved fallibly before any witness or State write. A local codec or
allocation refusal keeps its typed owner, publishes nothing and leaves the same step retryable.
The published witness bytes are not yet retained in the transaction's finite pool.

Before export, the owner can cancel the original locked request. Its certified cancellation is the
only cancellation authority for the destination reservation. A new request needs a fresh nonce;
there is no timeout or owner refund after irreversible source removal. Partition mutations preserve
reserved capacity and original source locks. Restore checks those correspondences and retained
capture definitions, while transitions cannot strand a live transfer or discard its permanent
proof and tombstone table. The older unreserved export/import handlers refuse under this service.

`GET /v1/game-partitions/{world}/transfers/{transfer}/state` provides discovery.
`GET /v1/game-partitions/{world}/transfers/{transfer}/proof/{kind}` returns original archived
proofs for `intent`, `reservation`, `export`, `import` or `cancellation`. Discovery is not finality
authority, and an unavailable original archive produces no substitute proof. Both routes use the
ordinary authenticated, admitted query path and JSON/Norito response negotiation.

The connected two-root, cancellation, substitution, resource-refusal and restore regressions
still require current-candidate qualification before live activation.

### Registered obligations

An account registers an obligation with the kernel (design §7.2;
`runtime::obligations::registry`, `iroha_data_model::runtime::obligation`). The registry is
storage of the `iroha.runtime.lifecycle.v1` addition, so a root that has not activated it holds
no record and executes exactly as before.

- **Register.** `RegisterRuntimeObligationV1 { contract, kind, terminal_effects, expires_ms }`
  commits to the exact instructions that complete the obligation: at most 16, each identified by
  the hash of its canonical envelope, none one of the lifecycle's own. The kernel captures their
  completion closure from the selection the root executes (`CompletionCaptureV1`): the binding of
  each terminal effect, the binding of every interface those implementations invoke, the kernel,
  both profiles and the active host profiles. The record in `world.runtime_obligations` is keyed
  by its owner, who holds one obligation; registering again replaces it. It expires at most 30
  days later. Registering is new work: it is refused while the interface or implementation of a
  terminal effect is restricted.
- **Contracts.** The first-release ABI gives a contract no kernel call: its descriptor fixes
  every syscall and operation tag, and the host profile commits that descriptor. The account that
  controls a contract's lifecycle therefore registers for it (`contract: Some(address)`), and the
  contract's subject account owns the obligation.
- **Complete.** When the owner issues one of the committed instructions, the kernel executes it
  as a completion and marks it performed on success: admission closure and completion-only on the
  definitions behind it, or behind what it invokes, do not stop it. Each committed instruction
  lends that capability once, to its owner alone, so a capability creates no new work. The
  instructions a contract queues carry its subject account as their authority and complete its
  obligation in the same way. `CompleteRuntimeObligationV1 { owner }` ends the obligation: its
  owner, the account that controls the owning contract's lifecycle, or anyone once it has
  expired or performed every committed instruction.
- **Activation.** A new binding may coexist with a registered obligation's captured implementation.
  The completion reads an ephemeral selection containing its captured bindings, host profiles and
  dependency closure, with the root's current restrictions. Native dispatch, authorization and IVM
  host selection read that same context. Calls outside the captured closure receive no completion
  capability. The context never replaces the committed selection or its undo journal, and is
  released after success, a returned error or unwind. A rejected effect remains pending even when its
  caller catches the rejection and commits surrounding work; the registry remains live during
  execution, so an in-flight completion cannot bypass executor-replacement drain checks.
  Root-wide policy writes explicitly preserve the canonical selection.
  Removing or disabling a required definition, removing captured storage, or changing the kernel,
  commitment profile or services profile still lapses while the obligation is live. Executor
  replacement still waits for registered obligations as it does for escrows.

Selection-level `RetainCompletion` and `ReleaseCompletion` stay refused: the registry holds every
completion closure, and no engine reads one from the selection. Native escrow and AMX captures use
their separate custody tables above; roots without those services retain the original drain rules.

## Deferred consent

The independent `iroha.runtime.deferred_consent.v1` addition publishes the
`world.runtime_deferred_consents` table, explicit current-binding registration interfaces and new
services-profile compositions. Its activation selects the service and table together and replaces
native implementations with definitions that declare the consent table. The frozen baseline stores
and checks no capture; its proposal and trigger layouts remain unchanged. Activating or retiring
the service requires every existing trigger and pending multisig occurrence to drain; current
bindings never manufacture consent for earlier work.

Under the selected service, default registrations capture resolved bindings and transitive declared
dependencies for the exact trigger incarnation or multisig occurrence. Opaque contract execution
conservatively captures the whole selected call surface. The record binds its authority and
executable digest. Each approval and execution checks the capture; every nested instruction must
also satisfy each enclosing expectation. Changed or restricted captures suspend scheduled triggers
without consuming their repetitions. Multisig renewal uses authorized cancellation or invalidation
followed by a fresh nonce and fresh approvals.

`RegisterCurrentBindingTriggerV1` and `ProposeCurrentBindingMultisigV1` explicitly consent to current
bindings when creating a new occurrence, through the same native authorization paths. There is no
endpoint that changes an existing occurrence's consent. Opt-in execution still obeys ordinary
permissions and runtime restrictions. Narrower authenticated dynamic-call manifests remain open.

## Migrations and storage retirement

The kernel moves the rows of old storage into successor storage in bounded, certified stages
(design §5.4; `runtime::migration`). A root admits a migration and a storage retirement only once
it has activated the lifecycle State (`migration::lifecycle_installed`, judged on the selection
the root executes when the rule is evaluated). Every validator then runs a release with the
engine, because the addition activated with every validator's support. On any other root both
are refused as before.

- **Declaration.** A release compiles a migration as native code
  (`runtime::catalog::migrations`): the old and successor World fields, the cursor's codec, the
  rows a stage moves, and four handlers. A sealed engine adapter binds the declared fields before
  calling a handler; handlers receive storage capabilities, never the World or an MV writer.
  Their fixed scratch capability admits exact backing from the original World execution pool;
  the engine uses the same pool for its ordered stage census and barrier cursor arena. These
  charges remain with the actual buffers until destruction. Persistent cursor and map storage,
  child context/catalog copies and nested callback codec graphs still require separate ownership;
  fixed scratch does not establish complete migration funding or qualification.
  The first adapter maps each source row to one distinct successor row. Point lookup and scans
  have distinct static rights. A stage of up to `n` rows can request at most `2n + 1` source
  rows for counting, copying and one lookahead, and write at most `n` successor rows. A drain
  can request and remove at most `n` source keys. The adapter checks reported counts, cursor
  progress and table sizes before accepting the child. Catching a budget refusal cannot commit
  a partial batch. The native transform still owns key, value and cursor correctness.
  Catalog preflight refuses undeclared fields, reversed roles and unsupported shapes. The access
  contract is part of each new migration's native reference closure. The catalog publishes one
  migration definition per migration and execution services profile it compiles. This release
  declares none; broader instruction storage capabilities and additional migration shapes remain
  open.
- **Start.** A change set installs the successor storage and activates the migration. Its record
  in `world.runtime_migrations` (`MigrationRecordV1`: status, cursor, stages, rows) starts
  `Running`. At the start of every block, after the height's change sets and containment leases,
  one stage copies the next rows after the committed cursor into the successor. The successor is
  committed from the first stage, so every stage is certified and survives a restart. The old
  storage stays authoritative.
- **Write barrier.** As the last World write of every block, before the block's World commitment
  is folded, the barrier mirrors the old rows that block touched at or before the cursor. It
  reads the block's own journal of touched rows, so it covers every writer of the old storage:
  instructions, hooks and the block's tail writes. When no old row lies after the cursor the
  record is `Complete`. From that same block through the block before cutover the barrier
  mirrors **every** touched key, including inserts beyond the final cursor and the first insert
  into an initially empty table. The journal bounds barrier writes to one per touched source key.
- **Suspension and faults.** Closing a migration's admission suspends its stages and lifting the
  restriction resumes them; the cursor and the barrier stay in place. A deterministic copying
  stage rejection discards that stage's World child before a fresh child records `Faulted`,
  preserving the prior cursor and counts. No further stage runs, the barrier keeps holding, and
  a change set that deactivates it and activates a replacement over the same storage and cursor
  hands the cursor over. A local codec, allocation or storage refusal retains its original typed
  cause instead of recording `Faulted`. At block start it discards the enclosing unpublished
  State block, including earlier migration children; successful children alone contribute their
  quantity observations.
- **Publication retry.** Each barrier mutates an existing successor transaction while borrowing
  the original source Block journal. Refusal rolls back that child. The publisher retains the
  exact completed tail and successful barrier prefix, freezes final non-World fields once, and
  suspends the original mutable World journals before returning a retryable local refusal.
  All physical writers and enclosing publication fences are released. Retry reacquires the same
  owners and checks their original predecessors before resuming the unfinished barrier; it
  repeats neither the tail nor successful sibling barriers. Ordinary frozen journals never
  regain mutation authority. Changed predecessors require recovery, and other pre-freeze failures
  retain their terminal behavior. Only a completed barrier advances the accumulator and reaches
  final World freeze and publication.
- **Cutover.** A change set restricts the migration to completion only, with the transitions
  that move the release's readers and writers to the successor (including the execution services
  profile, when a block hook writes the old storage). It activates only once the record is
  `Complete`. From its height the successor is authoritative, the barrier is lifted, and each
  block one stage drains the next old rows. A write that still reaches the old storage stops the
  drain (`StaleWrite`).
- **Retirement.** A change set retires the old storage and deactivates the migration. It
  activates only once the record is `Drained`. The World commitment drops a retired field only
  when it is empty and unchanged in that block (`world_state_accumulator`), the snapshot leaves
  it out, and the record stays as the retirement receipt.
- **Structure.** Only the migration active in the predecessor can authorize retirement
  of its source storage or hand its cursor to a replacement. Excluding an inactive
  definition by identity grants neither authority. Deactivation must retire all drained
  source storage or activate a replacement over the same storage and cursor. A migration
  cannot start and stop in one change set. Two active migrations share no storage.
  The Ironwood identity cutover alone can retire storage outside a migration. It replaces
  storage definitions over the same fields and moves no row.
- **Drafts.** `ReleaseCatalog::migration_step` (`runtime::migration::draft_step`) drafts the
  change set of each step from the committed selection; an operator has the node draft it with
  `POST /v1/runtime/migrations/draft` (`iroha ops runtime migration draft --migration <module>
  --step start|cut-over|retire --effective-height <height> --qualification <hex>`), and endorses,
  proposes and attests it like any change set.

The Core migration tests exercise bounded copying, cutover, draining and retirement with
a fixture adapter. The State publication tests cover suspension and retry of the same
barrier journal, including rollback of partial writes and preservation of completed
callbacks.

The universal root can stage `iroha.game.stock_replay_migration.v1` after selecting
`iroha.runtime.lifecycle.v1`. Parliament governs each step. The native adapter copies
up to two `world.game_sessions` rows per stage in session hash order. It preserves the
checkpoint and signatures, adds an empty replay vector to an existing certificate and
rejects a predecessor claiming Stock history. The committed cursor is a canonical Norito
hash. The barrier mirrors touched rows including deletions. Cutover activates both Stock
interfaces and replaces every selected native implementation declaring the old table
in one change set. Incompatible closures, unresolved implementation restrictions or
unstaged rows prevent cutover. Draining removes at most two old rows per stage.
The services profile stays fixed until retirement. Stock admission requires both
interfaces and their shared owner to be open. Protective checkpoints and settlement
for existing Stock sessions can still run through admission closure and completion-only.
Retiring storage leaves historical definitions published. Removing their code still
requires drained obligations and the authenticated startup floor above last use.

`FindGameSessionById` retains its original result for ordinary sessions. After cutover
`FindReplayGameSessionById` serves the selected row including any signed Stock prefix.
The public proof and by-ID routes read the same authoritative table. A staged row
cannot stand in for an active one.

The opt-in [four-validator rehearsal](../integration_tests/tests/taira_keyed_state_campaign/parliament/upgrades.rs)
uses the isolated Parliament campaign and its ordinary-daemon refusal control.
Citizens sign their own bonds after the native key ceremony. The original ledger
reader verifies rows at the candidate's keyed State selection. No scope grant
is requested from the separate certificate bound to the deployed selection.
The Parliament driver retries a status read at most three times on typed
`status_state_busy` contention. It uses only a fresh clock and height, honors
retry hints up to one second and stops on longer hints or other errors. No
signed action is repeated by this read retry.
The harness captures four signed State row batches at one certified height.
HTTP 429 on that read discards the partial set and backs off within the eight
capture rounds. A retry hint over ten seconds stops the read. Each request
uses a fresh nonce, and each returned proof must verify against the selected
schema and the genesis-authenticated decision.

The single-genesis fixture installs the ballot family and G3 together. It then
requires separate public findings, jury votes, G3 schedules and validator
statements for C10, the lifecycle kernel and each of the three Stock steps.
It saves the approved C10 schedule before support, interrupts staging after two
of five sessions and checks strict successor replay on four stopped copies.
This exercises a disposable deployment only. A candidate-testing grant cannot
authorize these decisions.

A storage definition names the definition a release founded or added the field with. A field
whose definition an identity cutover replaced is migrated by a migration compiled against the
successor definition. Because the baseline bundle declares every baseline table, retiring a
baseline table also means replacing that bundle, which lapses while an escrow or AMX
participation is live.

The separate generic-carrier candidate validates bounded canonical records and keys by borrowing
their original bytes. Container validation constructs no value tree; account leaves reuse the
native public-key parser and serialized multisig policy relation. Schema identities stream the
same canonical frame, and enclosing decoder refusals retain their original classification.
`runtime::generic_carriers::capability` separately checks every selected dynamic interface,
implementation and virtual storage owner against the shared invocation contract. It rejects native
wire-ID and storage-namespace collisions and ignores unselected publications. Its opaque result is
only a descriptor-language observation: closure authentication, original artifact availability,
release qualification, support attestation and activation remain separate. The catalog continues
to refuse the candidate profiles and artifact-staging addition pending qualification; this helper
does not change the native release-support API. The separate selection-aware support reader uses
the original published table and retains both scheduled and target publications when checking a
successor. Attestation, block start and snapshot startup use that reader, with current qualification
refusals preserved. Local codec refusals remain unfinished attempts; Torii returns its existing
service-unavailable response, and restore does not hide an unsupported selection by choosing an
older snapshot. This support reader does not replace the pre-existing change-set projection's
general encoding and allocation error boundaries.

## Checkpoint records

The checkpoint policy and the two certified facts about a root's history are committed State
(design §7.3, §13; `runtime::checkpoint`, `iroha_data_model::runtime::checkpoint`).

- **Policy.** The custom parameter `runtime_checkpoint_policy_v1` (`RuntimeCheckpointPolicyV1`)
  holds the production cadence, the retention minimums, the recovery window and the floor
  notice, all in committed milliseconds. A height is a checkpoint height when its block is the
  first committed in a cadence interval. A root reads the policy only once it has activated the
  lifecycle State and judges it when it reads it, because the frozen baseline stores whatever
  `SetParameter` writes under that identity; from activation on, `SetParameter` refuses a
  malformed one.
- **Boundaries.** `world.runtime_boundaries` holds the adoption anchor and the startup floors,
  keyed by height, as storage of the lifecycle addition. Only the addition's two instructions
  write it and activation starts it empty, so nothing a root committed before it activated the
  lifecycle State is ever read as a boundary. Both instructions first require the executing
  root's committed selection to use keyed State, including the keyed carrier profile. A
  World-only store needs replay from genesis, so even all validators together cannot give
  it a floor for code retirement. On a keyed root any account can relay their statements.
  The check uses the selection at execution, independently of the selection named in the
  adoption record.
  - `RatifyRuntimeAdoptionAnchorV1 { anchor }` commits the `AdoptionRecordV1` with one statement
    of it from every validator. The root holds no boundary yet, and the record names this
    network and the block the chain committed at its height. A ratified anchor never changes.
    `authorization` is zero exactly on the original `TAIRA_NETWORK_ID_V1`. Other adoptions bind
    the boundary, import evidence and governance approval in `AdoptionAuthorizationV1`.
  - `RaiseRuntimeStartupFloorV1 { floor, attestations }` commits a floor. A raise needs the
    committed policy, names the block the chain committed at its height, and lies above the
    latest floor and the anchor. The kernel, not the relayer, sets the time the floor comes into
    force: the policy's notice after the block that raises it, when its checkpoint must be at
    least the recovery window old. One raise waits out its notice at a time, and a raise drops
    the floors below the one in force, so the table holds the anchor, the floor in force and
    the floor waiting. A floor is the executing root's own history and names no data space.
    An independently signed data space root owns the instruction once its committed selection
    installs the lifecycle State; before that it refuses it as an instruction without a
    private-root scope owner.

All `n` validators sign, never a quorum. A node derives the adoption record from its own store
(`checkpoint::adoption_record`) and signs a record only after checking it against its own
certified history (`checkpoint::attest_anchor`, `attest_floor`, over `CertifiedChain`): for the
anchor, that it is the upgrade checkpoint the node was configured to adopt at, the block, the
World root the predecessor certified after it, the root the first foundation block executed on,
the committee of that height and the founded selection. Floor signing consumes a sealed owner
of the exact retained checkpoint's complete-State restore and certified catch-up to the stopped
store's tip. The owner retains original artifact and journal handles through signing, authenticates
H against H+1, replays the complete suffix and checks the final cold root. Its execution context
comes from original signed genesis; its signer must belong to the replayed current committee.
Artifact inventory and offline report DTOs cannot supply that evidence. This new stopped-store
corridor still requires combined-candidate validation.

`checkpoint::history_boundary` is the height at or below which no release re-executes a block:
the highest boundary in force. Kura retains the highest authenticated boundary in its private,
atomically synchronized `runtime-history-boundary.norito` record, bound to the durable genesis and
boundary hashes. It loads this record before choosing a snapshot, even without adoption
configuration. A lower configured anchor or older State never lowers it; malformed, foreign or
conflicting records fail closed. Certified publication of a keyed root persists an advance before
State visibility, and restored State advances it only after its snapshot claim authenticates. A
World-only root restarts only by replaying from signed genesis, so Kura never learns a boundary
from its committed State; it persists only the configured anchor. A snapshot below the
boundary is not a restore candidate. `[snapshot.upgrade_checkpoint]` remains the original adoption
anchor, separate from the highest learned startup floor. Isolated replay that cannot seed from an
authenticated checkpoint refuses a store with a boundary instead of copying and replaying genesis.

- **Operations.** `POST /v1/runtime/boundaries/anchor/attest` has a node derive the adoption
  record from its own store and return it with its statement; `POST
  /v1/runtime/boundaries/floor/attest` with `{ height }` checks its certified history and retained
  checkpoint inventory, then refuses with the missing restore/catch-up evidence requirement.
  The explicit stopped-node command `iroha3d --config <config> --attest-runtime-floor <h>` instead
  restores exactly H and signs only after successful certified replay. It keeps the original Kura
  lock through signing, changes only the private replay copy, and prints the same floor-statement
  JSON accepted by `raise-floor`. It is separate from the non-signing `--check-replay` command.
  The validator key never leaves the node. `iroha ops runtime boundary anchor-statement` prints
  the anchor statement; `floor-statement --height <h>` currently reports that refusal;
  `ratify-anchor --statement <file>...` and `raise-floor --statement <file>...` check that every
  statement names one record and verifies for it, from distinct validators, and submit the
  instruction. `GET /v1/runtime/boundaries` (`iroha ops runtime boundary list`) shows the
  policy, anchor, floors and history boundary, and the upgrade checkpoint and checkpoints the
  node holds.

### Portable checkpoint transfer

`snapshot::transfer::export_checkpoint` copies one retained signed checkpoint and exports its
certified ancestry into a new private directory. The stopped-store entry point is
`iroha3d --config <file> --check-replay --export-runtime-checkpoint <H>
--runtime-checkpoint-output <new-directory>`; export follows a successful native replay. The
package contains `snapshots/`, `kura/` and the last-written `checkpoint-transfer.json` inventory.
It preserves the snapshot signature and reports its public verification key. A read-only
consumer can open those two stores directly with that key, the original Merkle chunk size and
independently pinned genesis in Strict mode. The inventory grants no finality or State authority.

The bounded delivery source is `snapshot::transfer::transport::ExportedCheckpoint`. Its fixed
artifact indices name only that package's snapshot files, canonical journals and certified prefix
frames, plus the original configured lane-catalog baseline journal. Bootstrap establishes this
journal before writing canonical bodies; receiving startup compares it with its own configured
catalog and refuses a mismatch. On first Strict startup, only the published sparse prefix
ending at H+1 with its pristine catalog-only journal can establish local lane instances.
Startup authenticates the complete State at H against the certified successor before
provisioning empty storage for the exact active incarnations. It publishes the H0 binding
and any local additions at H together, retaining the original activation heights and lineage.
An interrupted installation may resume only matching empty instances. A bound journal
requires its durable markers even on restart. Copied replay performs these steps on the
temporary store, leaving the delivered journal intact.

The closed inventory contains H + 16 artifacts. A package
descriptor binds the chain, network, height, generation time, chunk bound and
ordered SHA-256 inventory. The provider retains charged original file snapshots and checks each
reopened source; delivery uses a constant number of file descriptors. The receiver admits its
inventory and buffers before creating a fresh private directory. It creates and holds its own
Kura store lock through publication so the stopped store can first open read-only for copied
replay. The lock stays outside the transfer inventory. The receiver checks lengths and digests,
rechecks the sealed destination bytes, and waits for the source's final inventory check.
The receiver checks the original deadline around each request and between verification
chunks. A late response cannot authorize another write. The transport bounds blocking I/O.
Before publishing the original transfer marker it checks every sealed file identity again,
the local lock and the receiver's original deadline.
Substitution, truncation, an unavailable source or original resource refusal cannot complete it.

`[torii.runtime_checkpoint]` selects an optional already-exported `package_dir`. Without it the
delivery routes have no source. The node opens the configured package against its own chain and
network and rejects one below its authenticated startup floor. The operator-authenticated routes
are `GET /v1/runtime/checkpoint/package` and `POST /v1/runtime/checkpoint/{artifact,range,finish}`.
Every POST binds the exact inventory digest and accepts at most 1 KiB. Ranges use artifact indices
and offsets. The range client sends `Accept: application/octet-stream, application/json` so Torii
can negotiate typed errors before dispatch. A successful range requires HTTP 200, the binary
media type, identity encoding and the exact requested length.
Each response also checks the node's current floor, so
later floor advancement makes a stale package unavailable. Normal query admission and response
custody bound retained bytes through HTTP drain.

The file-configured limits are `max_artifacts`, `max_total_bytes`, `max_artifact_bytes`,
`chunk_bytes` and `source_memory_bytes`; their defaults are 1,048,576 artifacts, 64 GiB total,
16 GiB per artifact, 1 MiB chunks and 256 MiB source memory. The fixed chunk ceiling is 4 MiB.
`request_timeout_ms` defaults to 30 seconds and `transfer_timeout_ms` to a single 30-minute
receive deadline. These settings bound local transport, not chain execution or finality.

`iroha3d --config <file> --receive-runtime-checkpoint-from <Torii-origin>
--runtime-checkpoint-output <new-directory>` uses the configured node key for operator signatures.
An optional `--runtime-checkpoint-api-token-file` supplies the remote API-token gate from a bounded
owner-private runtime file. The command does not infer credentials from the local server allowlist.
The receiver keeps its own genesis authority, expected hash, catalog baseline and execution
policy. It rejects disabled restoration or a mismatched local writer key before delivery.
The transfer signer and Merkle chunk size describe the delivered bytes only. A read-write
receiver first restores exactly H on a temporary Strict copy, authenticates the complete State
against H+1 and replays the actual successor. The original stopped store stays locked. The
replayed H hash and P_H must match the inventory and the sealed files must remain unchanged.
The transport pool funds the incoming Merkle sidecar and the bounded output buffer for local
chunks. The incoming geometry must fit the sealed payload and metadata lengths. Snapshot
payload reads retain their separate read-buffer budget. Only a completed replay permits
signing the same H payload with the local snapshot key and publishing an immutable rolling
generation with local Merkle chunks. The original checkpoint
stays intact. The first ordinary writer owns the rolling pointer. No floor statement is issued.

Before success, ordinary Strict restoration on a fresh copy under the restart key must select
H and match H+1. The command reports `restart_verification_key` and
`restart_merkle_chunk_size_bytes`. A read-only receiver uses the transferred key and chunk size
for this check and writes no local generation. The command leaves the input configuration and
source stores unchanged. A transfer marker alone does not record a successful restore.

On a portable store, diagnostic status starts its cumulative work, transaction and nonempty
block counters at H. The reported height stays absolute. The actor checks H against the applied
journal, reads the retained signed genesis for uptime and requires every applied body from
H+1. This local accounting boundary does not change execution or on-chain history visibility.
Current attestations reverify the certified prefix against the exact genesis decision and
join the original successor before checking the native suffix. The retained authority repeats
that check during its periodic history scan. A missing proof withdraws the authority.

The donor's selected keyed State and the receiver's cold reconstruction use the same
[policy projections](../crates/iroha_core/src/state/authority_registry/complete/original_stream/policies.rs).
[Recovery](../crates/iroha_core/src/state/keyed_state/recovery.rs) verifies the original
certified prefix under the pinned genesis, then requires the rebuilt root of P_H to equal
H+1's `parent_world_state_root`. The successor commits to the values without supplying all
their preimages. A root mismatch alone cannot identify which row differed.

| Inputs | Source and checks at H |
| --- | --- |
| Governance and Oracle | The receiver supplies the network's execution settings. The `state.gov` and `state.oracle` cells cover the deterministic fields. Governance tracing and telemetry remain local. |
| Nexus and data spaces | The configured lane baseline must match Kura's geometry journal. [`state.nexus`](../crates/iroha_core/src/state/authority_registry/nexus_policy.rs) also binds the projected configured catalogs, routing, sponsorship, endorsement, AXT, governance, compliance, fusion, autoscale, commit and DA settings. The snapshot restores runtime owners, effective catalogs and lifecycle progress. |
| Lane manifests and compliance | The receiver loads its own frozen sources. [Restored preparation](../crates/iroha_core/src/state/restored_replay_configuration.rs) applies committed catalog changes and checks coverage. The materialized manifest and compliance cells and their Nexus policy identities bind the contents. Paths stay local. |
| Pipeline, gas, ZK, fees, crypto and fraud admission | Restored World parameters supply policy. The key tree covers those parameters and the derived pipeline and ZK cells. Content and settlement use the selected committed policy or their fixed protocol constants. Worker counts, caches, storage budgets, endpoints and signing keys stay local. |

The transfer cannot recover a missing configured network policy or provision a validator's
private custody. Matching network policy remains an independent startup input until the
remaining configuration-owned values move to committed State (G1-D3).

The sparse Kura store retains full genesis and actual H+1. Bodies 2 through H are absent. For
every height 2 through H+1, `PortablePrefixFrameV1` carries the original exact-quorum certificate,
signed availability metadata and the minimal original systematic RS16 rows needed to decode
the canonical proposal header. Its successor authenticates the executed parent header, core
result and committee progression; the final successor binds the complete published State P_H.
Exact parent DA bundles reproduce the historical query indexes under their authenticated header
commitments. The verifier binds every parent hash to the snapshot's journal and verifies the
complete prefix before startup accepts an omitted body. These observations never manufacture a
native full-body receipt, transaction proof or body for an omitted height.

Kura stages bounded private proof files and bootstrap images, records a recoverable intent and
publishes the durable count last. At H+1 the immutable export retains its entire transfer
inventory. Once a node commits a later block, its next Strict restart reclaims the original
staged index, hashes and count after verifying each copy against the audited bootstrap prefix.
The genesis/successor body image remains available for compaction recovery.
Strict reopening verifies the entire portable prefix before ordinary journal reconciliation.
Snapshot selection requires a height at least as high as both the portable prefix and any
governed startup floor. Missing snapshots cannot trigger empty-State reconstruction across
omitted bodies. The original proof files remain bound during reads. Local
decoder and allocation refusals retain their original retry owners. Complete-State authentication
and native execution of the retained H+1 remain required after snapshot decoding.

The [four-validator recovery test](../integration_tests/tests/sumeragi/portable_recovery.rs)
starts a local keyed chain and exports H=2 from two stopped validators. Each validator
receives another validator's package over operator-authenticated Torii into empty State and
Kura stores, keeping its own signing history. All four verify H+1, commit two more blocks,
replay from their own height-4 snapshots through height 5, restart together and verify a
height-6 commit with three votes. The test compares the certified decisions, the checkpoint
root and account queries on all four validators. Extended catch-up, DA reconstruction under
loss and deployed-network qualification remain separate checks.

### Checkpoint production and retention

A checkpoint at height `h` is the published State after block `h`, where `h` is the first block
committed in a cadence interval of the committed policy (`snapshot::checkpoint_store`). The
publication owner captures that height's canonical State from the finalized, frozen overlay before
visibility. Capture and persistence retries retain that original overlay and its exact prepared
bytes. After every State/World writer and commit fence is released, a nonblocking bounded channel
requests persistence of the same image. The publisher defers locally until the worker acknowledges
its durable private artifacts; it neither recaptures nor reexecutes the original. One writer-owned
job and one queued job bound work. Encoding checks the local payload limit, and queue, startup and
I/O refusals preserve bounded typed retry reasons. Original execution and reader resource failures
move once to publication with their actual cause; only real capacity refusals supply a pool release
observation. The writer cannot replace an unobserved refusal. Permanent artifact corruption retains
the original typed cause and image and requires recovery, without scheduling a resource retry.
Serialization and durable acknowledgement add
latency at cadence heights; writing an older image never moves the rolling snapshot pointer.

The durable spool is `checkpoint-pending/<height>-<committed_ms>`, separate from rolling GC and
committed retention. Its quota is two checkpoint identities, including unfinished staging copies.
Before acknowledging, the worker verifies and syncs bounded private copies of all five signed
artifacts and their parents. Pending images grant no floor or retention authority. Original State
visibility permits atomic directory promotion into the retained store, followed by parent syncs and
retention using the current committed schedule. After successful startup recovery, the worker first
reconciles orphaned pending images through the ordinary strict decoder and complete-State
certificate authentication, with no durable-journal recovery on the isolated decoded State. The
native tip and undo prove the original cadence. A valid image without its actual certified `H+1`
remains pending; the second slot allows the chain to progress. Damaged artifacts, excess quota,
configuration mismatch, and below-floor candidates remain refusals rather than being silently
removed. Pending startup candidates use the same strict chain, floor, custody and successor checks.

The writer keeps the generation's five canonical artifacts under
`checkpoints/<height>-<committed_ms>` as private independent files. Bounded copies verify exact
lengths and digests and preserve the strict single-link custody of both the retained checkpoint and
its source generation; rolling GC never removes the retained files. Strict restart discovers signed
immutable generations even if a crash preceded the first rolling snapshot pointer, and retained
checkpoints after rolling GC removes their source generations, with the same chain, floor,
successor and complete-State authentication checks. It then keeps what the policy retains (the floor's own checkpoint, the newest, every one
younger than `retain_all_ms` and one per `retain_spacing_ms` above the floor) and every floor
waiting out its notice, and removes the other checkpoints. A root without a committed policy
produces and keeps none. A node holds a checkpoint at `h` when an entry of its checkpoint store
at `h` has a manifest that verifies under its snapshot key and names its chain and network, and
five canonical artifacts whose payload matches the signed digest
(`snapshot::checkpoints::SnapshotCheckpoints`). This is artifact inventory only. Signing additionally
requires the exact restore and replay owner above; a genesis snapshot at H=1 requires genesis replay
and cannot produce that owner.

The configured writer is also owned by synchronous certified startup replay. If Kura append survives
without a capture or acknowledgement, replay prepares the certified block's original frozen overlay,
persists that exact image before visibility, and retries the same execution owner. It promotes each
visible replay image without retention, so a suffix with many cadence cuts does not fill the bounded
pending spool. A repeated restart verifies and syncs the exact retained original instead of making a
duplicate pending image. An interrupted staging copy is rebuilt only for that same certified height
and committed time; foreign or excess entries remain refusals. Rolling publication, orphan
reconciliation and policy retention still wait for successful startup. Crash and resource regressions
for these paths require current-candidate qualification. A locally signed snapshot alone grants
neither authority nor permission to discard earlier bodies.

The startup re-validation of the signed genesis execution policy stays after an anchor is
ratified. It is the only guard on the validity inputs a node still takes from its
configuration; it goes when those inputs are committed State (ZK delivery F.4).

## Permanent definition retirement

The independent `iroha.runtime.retirement.v1` addition selects the native `runtime_retirement`
service and installs `world.runtime_retirements`. It requires the governed startup-floor storage
to be installed first. Its first block conservatively records every already-published definition;
later blocks advance a definition's last-required height only while selected execution or a live
completion closure needs it. Retained disabled descriptors alone do not advance that height.
The table, its original rollback cut and its canonical complete-State proofs retain these rows.

`RetireRuntimeDefinitionV1` (`iroha.runtime.retirement.finalize.v1`) can publish an ordinary-write
receipt only for a definition that governance has disabled, whose live execution and completion
dependencies have drained, and whose effective startup floor is strictly above its last-required
height. A definition the root published must be a native implementation. A receipt belongs to
the executing root alone: an independently signed data space root owns the instruction once its
committed selection selects this service and refuses it before that, so each registered child
produces its own receipts (`executor::root_scope`). The census retains
`governed_excluded_at` from the exact successful disable/deactivation transition, because
deactivation removes the selection's transient restriction. A never-active published definition
without that explicit authorization cannot be retired, and neither can an identity that no governed
change named. Reactivation before finalization clears the pending authorization; the final receipt
prevents later reactivation. The receipt binds the signed-genesis network, root scope,
consensus instance, definition, history and exclusion heights, floor and carrier height. Its
exclusion is permanent: a later change set cannot re-enable the definition or discard the history
service/storage. A refresh preserves the exclusion and last-required height. Restoring either the
current or rollback cut checks the receipt against the authenticated root and that cut's height.

A root also excludes a definition it never published. Every service addition compiles one more
copy of each native implementation per services profile, so one native owner has as many compiled
copies as the release has services profiles, and a root publishes only the copies it may select.
The same governed disable and deactivation, applied to an identity the root has not published,
leave its selection unchanged and start a history row with no last-required height: the complete
census shows that no height of this root needed that code. Finalization then waits only for an
effective startup floor, and its receipt has `last_required: None`. The root never stores the
descriptor. A change set that publishes a permanently excluded identity lapses; before the receipt
the identity can still be published, and activating it clears the pending authorization like any
other. An identity exclusion counts toward the 65,536-row history capacity exactly like a
publication, and a change set that would exceed the capacity lapses before it writes a descriptor
or a row.

The change set that retires one native owner therefore carries 83 bytes for each compiled copy,
its disable and its deactivation, instead of the copy's descriptor (about 44 KiB for the account
signing-key handler), and fits one child-admin certificate
([child_admin_v1.md](runtime/child_admin_v1.md)). The Core test
`every_native_owner_retirement_fits_one_child_admin_certificate` checks this for every native owner
of the release, with the retirement addition's own activation, 64 endorsements and 64 ML-DSA-87
administrator signatures in the certificate. It also checks that the widest such certificate has
room to exclude a whole history capacity of identities, so compiled copies added by further
service additions cannot outgrow one certificate before they exhaust the history capacity.

`runtime::retirement` verifies exact ordinary-write inclusion under native finality for the parent
and every child in the parent's authenticated permanent private-root registry. A missing child
receipt blocks coverage. A child proof must match the registry's original genesis authority and
exact current certified cursor; a proof cannot nominate its own committee or root. This is
statement coverage, not permission to remove source. The producer makes a claim about a definition
a root never published only after that root's governance excluded the identity; absence alone
yields no receipt. The signed-genesis child-admin corridor is implemented in source;
same-candidate execution and real-network qualification remain open. Existing children acquire no
inferred authority or live initialization path. Stored-value codecs, checkpoint readers, proof
verifiers and descriptors stay live.
The original native-code statement verifier requires receipts for every compiled alias and every
alias retained in the parent State that shares the module and archived reference-source identity.
A single retired ID cannot hide a live service-composed alias. The offline source candidate below
also includes retained child-local aliases. Its certified join fixture publishes a distinct
inactive alias only on the child, excludes it by identity on the parent and requires both
receipts. Parent approval uses a scheduled-record fixture. Current-candidate qualification
and a real oldest-floor restart after source removal remain open.

`runtime::source_ownership` validates a bounded, explicitly scoped local source inventory against
an independently reviewed manifest digest. It binds each canonical relative path to its exact
length, SHA-256 preimage and native module/reference-source owners. A removal proposal must name
the exact union of those native owners; every reviewed retained decoder, checkpoint reader,
proof/certificate verifier, storage, descriptor, profile, migration or other dependency refuses
the proposal. Read-only native file handles retain original path and file custody for subsequent
preimage checks, including unrequested files in the reviewed scope. This validates review data;
it neither discovers complete repository ownership nor establishes retirement authority. Its
opaque result cannot be imported from a report, does not authorize deletion and performs no
source writes.

`runtime::retirement::source_candidate` joins those original source handles to State-owned
`OriginalRetirementCut` observations. A cut is acquired internally and checks the selection,
permanent registry, complete definition table and complete retirement table against their original
certified owner. The LtHash path uses the existing cold complete-World/pre-tail reconstruction.
The separate native and carrier keyed-profile path retains the original execution tree, matches its
tip/result/schema, checks exact selected native census codecs, and compares every typed original
against a bounded allocation-free complete-table visit. It never substitutes the published tail
tree for the execution tree. These paths use State's original finite pool for their retained owners
and codec controls; descriptor identities stream without a copied output frame. Callers cannot
replace public query-view fields inside this opaque observation. A missing original native cut or
published-only keyed restoration requires actual native replay before this reader can proceed.
New source paths still require current-candidate qualification. The parent must
be Global, and one child cut must match each permanent registry entry's exact network, chain,
scope, instance and current certified cursor in registry order; missing, extra, stale or unanchored
future child views refuse the join. Genesis-only child state supplies no retirement authority.

The candidate streams the union of compiled and every root's retained aliases for each exact
reviewed native owner, validates descriptor identities, and refuses retained migrations.
The immutable release map spans all compiled service profiles. Under the parent census
allocation scope, the verifier checks every descriptor in that map. The map size bounds
the scan. The 65,536-entry limit applies separately to each root's history and to the
union of aliases for each reviewed owner. Every alias needs its permanent current receipt
on every root, including roots without a history claim
for that alias, which exclude it by identity. Each supplied proof must match its root's original certified carrier and ordinary
write inclusion. Source preimages are checked before and after the join, and their original file
handles and root observations remain borrowed by the non-serializable result. This is scoped
evidence, with no deletion flag or release verdict. Independent completeness of the reviewed
source inventory, remaining codec/storage/proof dependencies, and a same-candidate source-removed
oldest-floor startup rehearsal remain separate requirements. The external child statement verifier
continues to require its receipt carrier at the registry's exact current cursor.

The ignored Core tests in
`runtime/retirement/source_candidate/tests/certified/rehearsal` implement one concrete isolated
rehearsal for the unused account signing-key native owner. The original test keeps the reviewed
source handles and genuine parent/registered-child retirement joins alive while it stages a
separate source tree, builds its Core test binary, and invokes the candidate-linked consumer.
Only the extracted `account_signing_key/execute.rs` is omitted. Exact reviewed edits remove its
module and dispatch hooks and executable-support advertising; the public reader, instruction and
stored-value codecs, immutable catalog descriptors, and archived source preimages remain.
The staging helper rejects stale reviewed hook hashes, links, changed original file identities,
altered candidate membership and changed bytes. Its explicit native build-input census excludes
runtime credential material; a missing compiler input must fail the isolated build. The build
uses `--locked` and an explicitly provisioned fixed target lane. Compiler/toolchain and external
dependency closure qualification is separate from these source checks.

The consumer restores each original oldest effective floor through `restore_exact_for_floor`,
even though a newer snapshot is present, and checks every retained suffix height through the
original certified tip. Both opaque replay owners remain alive while the restored complete-State
cuts and receipt archives are joined again. Genesis, missing-height and newest-snapshot fallbacks
are refused. No JSON input or subprocess report grants retirement or release authority. Running
the original ignored test requires `IROHA_N14_SOURCE_REMOVAL_DIR` (new output outside the checkout)
and `IROHA_N14_SOURCE_REMOVAL_TARGET_DIR` (the fixed separate build lane); these are test tooling
inputs, never node protocol settings. Original-descriptor executable launch is mandatory and is
preflighted before building: the existing native process owner currently refuses this on macOS.
No pathname fallback is supplied. Compilation and execution of this source-removed rehearsal
remain pending; this engineering-key component fixture does not establish deployed-network,
previously used-handler, complete source-closure, or release qualification.

## Notice policy

`runtime_upgrade_policy_v1` holds canonical JSON of
`RuntimeUpgradePolicyV1 { activation, disable, support_window_blocks }`. Both notices remain
`RuntimeNoticeV1 { blocks, ms, approval_cushion_ms }`. `SetParameter` rejects a missing or
zero window, malformed JSON or a disable notice shorter than the activation notice.
Eligibility requires both the block floor and
`time ≥ max(proposed_ms + ms, approved_ms + approval_cushion_ms)` in committed time.
The notice defaults are 3,600 blocks, 14 days to activate, 30 days to disable and a 24-hour
cushion. The provisional ordinary window default is 10,800 blocks pending owner confirmation.
Each network commits its policy explicitly.

Both ordinary and anonymous Parliament proposals retain the notice at admission. A policy
change before enactment can change the window selected at scheduling. The scheduled record
then fixes both bounds. Certified one-time Taira plans and a change of the wallet ledger
binding to Spartan use `W = 1`. Later ordinary changes on those roots use the committed window.

## Founding a Global root with scheduled keyed State

A **new** Global root may explicitly authorize the baseline-to-adoption-kernel and
adoption-kernel-to-keyed-State changes in its original signed genesis. The founding key
must be a single ML-DSA key distinct from all four fixed ML-DSA validators in the signed
permissioned schedule. The ordinary crypto admission policy must allow ML-DSA. This choice
does not grant the founding key a continuing role or change an existing network.

Choose two increasing heights with room for the signed notice, committee support and real
block production. The first must be at least 3 and the second below `u64::MAX`. Use distinct
nonzero 32-byte digests of the release qualification evidence for kernel adoption and schema
cutover. Include the following parameters once, in order, before signing with the genesis key.
Here `builder` is an `iroha_genesis::GenesisBuilder` with its ordinary policies and topology.

```rust
use iroha_core::runtime::keyed_state::genesis_recipe;
use iroha_data_model::parameter::{Parameter, RuntimeUpgradePolicyV1};

let (recipe, expected_schema) = genesis_recipe(
    [kernel_height, cutover_height],
    [kernel_qualification, cutover_qualification],
)?;
let notice = RuntimeUpgradePolicyV1::default().to_custom_parameter()?;
let builder = builder
    .append_parameter(Parameter::Custom(notice))
    .append_parameter(Parameter::Custom(recipe));
```

The canonical `runtime_upgrade_to_keyed_v1` JSON pins the baseline, both successors, both
heights, both qualifications and the expected keyed schema. The final network identity hashes
this signed input, so Core reconstructs the actual network-bound change sets during authenticated
genesis execution. A later parameter write has no scheduling effect. Each change passes ordinary
notice and provenance admission with an empty endorsement set. A genesis that includes a
provenance policy must use a later endorsed proposal instead, since signatures over the eventual
network-bound change IDs cannot be supplied inside genesis.

Height one keeps the baseline and records both schedules with **zero** attestations. Check both
IDs and their selections on `GET /v1/runtime/upgrades`. Before each effective height, obtain the
signed instruction from each validator using `POST /v1/runtime/upgrades/attest/{id}` and submit it
in a normal transaction through the universal lane with its Parliament governance module.
The validator checks release support for the projected successor before signing. All four
signatures and elapsed committed notice remain mandatory. A missed step lapses and the cutover
cannot skip a missing predecessor. Verify both activation records and compare the active schema
digest with `expected_schema` before relying on keyed State receipts.

The [Parliament proof guide](../formal/lean/README.md#sora-parliament-and-governed-runtime-upgrades)
describes the modeled validator support, notice, activation and lapse rules for scheduled rows.
Its authorization proofs cover specific Parliament, bootstrap and child-root paths. They do
not establish the authority of this new signed-genesis recipe, the binding of its transaction
coordinates, or the derivation of its two schedules. The [genesis tests](../crates/iroha_core/src/block/genesis_keyed_state/tests.rs)
and [recipe tests](../crates/iroha_core/src/runtime/keyed_state/genesis/tests.rs) exercise those
boundaries in Rust.

## Provenance policy

`runtime_provenance_policy_v1` is a custom parameter holding canonical JSON of
`RuntimeProvenancePolicyV1 { signers, threshold }`: the trusted release signers, sorted and unique,
and how many of them must vouch for the build, SBOM and SLSA evidence of what a change set
publishes. `SetParameter` rejects an empty, unsorted or repeated signer list, a threshold of zero or
above the number of signers, and a payload over 16 KiB or not canonical. A signer endorses a change
set with `ChangeSetEndorsementV1 { change_set, signer, signature }`, a signature over
`iroha:runtime:change-set-endorsement:v1\0` followed by the change-set identity. While the policy is
committed, an endorsed proposal (`ProposeEndorsedRuntimeUpgradeProposal`) that schedules a change
set needs valid endorsements of that identity from `threshold` distinct trusted signers, and carries
at most one endorsement per trusted signer; endorsements of another change set, from other keys or
with bad signatures do not count. A cancellation, or a proposal under a root without the policy,
carries no endorsements. Admission checks them when the proposal executes; they are not stored with
the proposal, whose transaction keeps them in the block history.

The endorsed proposal is the release addition `iroha.runtime.endorsed_change_set_proposal.v1`
(`catalog/additions.rs`). The baseline `ProposeRuntimeUpgradeProposal` keeps its frozen semantics
and checks no provenance, so the policy binds a root's proposals only once a change set activates
the addition and governance restricts the baseline proposal.

## Restricted data space read delegation

The independent addition `iroha.dataspace.restricted_read_delegation.v1` rebinds
`iroha.grant`, `iroha.revoke`, `iroha.register` and `iroha.unregister`. The frozen baseline
keeps `CanReadRestrictedDataspace` genesis-only. After explicit governed activation, the
active ledger-backed SNS owner of the exact data space may grant or revoke that token.
Possessing a read token never confers delegation authority. Role membership, role permission
changes, role creation and role deletion retain the same owner check; a native handler also
enforces it when a user executor dispatches the instruction. Ownership alone grants no read
access, and existing tokens remain effective until revoked.

The catalog compiles distinct successors for the exact baseline, lifecycle, Ironwood,
Ironwood/lifecycle and signed child foundation bundles, and tracks the permission
owner through anonymous Parliament service projection. For the first four bundles,
selecting native escrow capture and read delegation in either order produces the
same selection. The child composition retains the installed administrator service.
Each successor preserves its predecessor's interfaces, storage, services and
containment. Drafting fails for unknown or partially rebound predecessors.
Activation installs no storage and issues no tokens. A binary upgrade alone
leaves the addition unselected.
Use the ordinary authenticated runtime draft, governance notice, provenance, validator
attestation and activation flow. This addition does not admit restricted asset homes on a
Global root or qualify their independent read/write boundary.

On the [Taira 2536 Parliament and signing-key root](ironwood_activation_runbook.md#public-taira-2536),
delegation and [keyless citizen referenda](governance_pipeline.md#citizen-referenda)
are independent changes. Either order produces the same complete selection. Delegation
leaves ballot bindings and custody unchanged. The combined Time and Ironwood change
retains each addition only if selected on its predecessor. For referenda it requires
`iroha.governance.referenda.keyless.v1` to own creation, `CastPlainBallot` and
`UpdatePlainConviction` together. The original `iroha.governance.referenda.v1` has
the same storage layout but different custody and cannot substitute for that history.
Existing referenda and locks retain their recorded terms.

## Multisig registration

The independent addition `iroha.multisig.derived_registration.v1` rebinds `iroha.custom`, the wire
ID that carries the multisig instructions. The frozen baseline registers any unregistered anchor of
a `MultisigRegister` without consulting its controller and rekeys everything recorded under it
(alias leases, unclaimed bond entitlements, ownership) to the identity its specification derives,
so any signer can take the state a removed or not yet registered identity left behind. It also
lets any signer change the transaction TTL of an existing registration. The governed successor
applies two checks.

- After validating the specification, the handler requires the named account to equal the
  derived identity before it changes any state. Registration therefore never rekeys an account.
- Only the multisig account itself can authorize a change to its existing transaction TTL.

Registration stays open to any signer, and every other instruction of the envelope keeps its
predecessor's rules. The catalog compiles one successor for every native bundle that answers
`iroha.custom` (baseline, Time, Ironwood, and each with the native services). The successor
answers the same `iroha.custom` interface and preserves storage, services and containment.
The successor and the native services can activate in either order. Time and Ironwood themselves
are activated first, as for every addition that rebinds. No storage is installed, and a binary
upgrade does not select the addition. Clients
that name the derived identity (`MultisigRegister::from_spec`) work before and after it.

The [four-validator integration test](../integration_tests/tests/child_runtime_admin.rs) starts an
independently signed child data space. Two of its three administrators schedule the change, and
all four validators attest. Each validator confirms the selected implementation, applies the signed
registration and returns the expected controller and policy. The test verifies each peer’s
certified history from genesis through the registration block. Run the local qualification with
`IROHA_TEST_REQUIRE_NETWORK=1 cargo test -p integration_tests --test core_api child_runtime_admin::four_validators_activate_derived_multisig_registration -- --exact`.

## Torii

| Route | Result |
| --- | --- |
| `GET /v1/runtime/abi/active` | `{ abi_version }` |
| `GET /v1/runtime/abi/hash` | `{ policy: "V1", abi_hash_hex }` |
| `GET /v1/runtime/metrics` | ABI version and change sets by status (`scheduled`, `activated`, `lapsed`, `canceled`) |
| `GET /v1/runtime/upgrades` | Committed selection and its identity, committee keys for the next block, every change-set record. Requires a ready next slot |
| `POST /v1/runtime/upgrades/draft` | Body: `{ addition, effective_height, qualification_hex }`. Drafts, from the node's release catalog and the committed selection, the `ChangeSetV1` that activates that addition from `effective_height` (`iroha_core::runtime::draft_addition`), with its identity as `id_hex`; refused for a module the release does not add, naming those it adds, and for an activation that does not apply to the committed selection |
| `POST /v1/runtime/upgrades/propose` | Body: `{ change_set, provenance }`, the `ChangeSetV1` and its `ChangeSetEndorsementV1`s (empty without a provenance policy). Drafts the `Schedule` proposal for local signing: the baseline proposal without endorsements, the endorsed proposal (a release addition) with them |
| `POST /v1/runtime/upgrades/cancel/{id}` | Drafts the `Cancel` proposal for local signing |
| `POST /v1/runtime/upgrades/attest/{id}` | The node signs with its validator key and drafts `AttestRuntimeSupportV1` or `AttestChildRuntimeSupportV1` for the scheduled root only if its release executes the successor and its key is scheduled for the next block. Before relay the CLI checks the signature, network, requested change-set ID and instruction scope. Inclusion rechecks the actual carrier height. A statement first included at `h` can count from `h + 1` at the earliest because block start precedes transactions |
| `GET /v1/runtime/release` | Build, release digest, and whether the release executes the committed selection and each scheduled successor, naming the first definition it lacks |
| `GET /v1/runtime/containments` | Every containment record by authorization height |
| `POST /v1/runtime/migrations/draft` | Body: `{ migration, step, effective_height, qualification_hex }`, `step` one of `start`, `cut_over`, `retire`. Drafts, from the node's release catalog and the committed selection, the change set of that step of a migration the release compiles, with its identity as `id_hex` |
| `GET /v1/runtime/boundaries` | Whether the root activated the lifecycle State, its checkpoint policy, ratified adoption anchor and startup floors, the history boundary at the committed tip's time, and the upgrade checkpoint and checkpoints this node holds |
| `POST /v1/runtime/boundaries/anchor/attest` | The node derives the adoption record from its own store and returns it with its statement, signed with its validator key; refused when the node records no upgrade checkpoint, is not a committee member or its history does not certify the record |
| `POST /v1/runtime/boundaries/floor/attest` | Body: `{ height }`. The node states the floor at that height from its own history and returns it with its statement; refused unless it holds a checkpoint at exactly that height and is a committee member |

The list, propose and cancel routes back the `iroha.runtime.upgrades.*` MCP tools, beside the
`iroha.runtime.abi.*` and `iroha.runtime.metrics` tools.

Release, upgrade and containment reads use the operator-signature boundary, as do
the upgrade draft, proposal, cancellation and attestation endpoints. Anonymous
reads return `401 operator_signature_missing`; an account permission or API token
does not replace the dedicated allow-listed operator key. The client signs these
requests against the exact network, method, target, body, timestamp and nonce.
The Taira doctor's anonymous runtime probes check only that this boundary is
mounted, and fail on a missing route. They do not verify a node's selection.

## CLI

- `iroha ops runtime abi active|active-query|hash`, `iroha ops runtime status`, `iroha ops runtime capabilities`
- `iroha ops runtime upgrade list`
- `iroha ops runtime upgrade draft --addition <module> --effective-height <height> --qualification <hex>`
  Use the addition name `iroha.keyed-state.radix-blake3.v1` to draft the next adoption
  step from the root's committed selection. The foundation kernel first switches to
  the adoption kernel. Once that change has activated, a second draft imports the
  existing State owners and switches the commitment profile (see
  [governed State commitment](live_runtime_upgrades.md#51-complete-state-selected-by-history)).
  prints the change set the node drafts to activate one of its release's additions, after checking
  it against the identity the node reported; it is the `--file` input of `endorse` and `propose`.
- `iroha ops runtime upgrade endorse --file <change_set.json> --signer-key-file <path>` prints a
  release signer's `ChangeSetEndorsementV1`; the key is read at run time and never printed.
- `iroha ops runtime upgrade propose --file <change_set.json> [--endorsement <file>...]` submits the
  `Schedule` proposal with the endorsements.
- `iroha ops runtime upgrade cancel --id <hex>` submits the `Cancel` proposal.
- `iroha ops runtime upgrade attest --id <hex>` has the node sign its support and submits the
  drafted `AttestRuntimeSupportV1`; the operator never handles the validator key.
- `iroha ops runtime release` shows the node's release support.
- `iroha ops runtime migration draft --migration <module> --step start|cut-over|retire
  --effective-height <height> --qualification <hex>` prints the change set the node drafts for
  one step of a migration of its release.
- `iroha ops runtime boundary list|anchor-statement|floor-statement --height <h>` read the
  boundaries and print a node's signed statement; `iroha ops runtime boundary ratify-anchor
  --statement <file>...` and `raise-floor --statement <file>...` submit the instruction that
  relays every validator's statement.

For these operator reads, pass `--operator-private-key-file <absolute-runtime-key>`
and `--config <runtime-client.toml>` before `ops`. Keep both inputs outside source
control. Use a current client: a deployed client that still sends an unsigned
runtime request fails with `operator_signature_missing` even when its global
operator-key option is supplied.

## Contract kernel host profile

The independent `iroha.runtime.contract_lifecycle.v1` addition selects
`iroha.ivm.runtime_lifecycle.v1` beside installed lifecycle State. It uses ABI version 1 with its
own immutable descriptor hash. Baseline header admission and operation tags keep their existing
meaning. `koto build --host-profile iroha.ivm.runtime_lifecycle.v1` emits the exact named header,
embedded interface and manifest. The root must select that profile for execution, including queries,
triggers, nested calls and warmed cache entries. Effective restrictions apply at the original
execution height; only an original captured completion can borrow its retained host profile.

The named profile extends `0xA0` with registration and completion tags. Registration has no
caller-supplied address or owner: it uses the authenticated active contract subject and entrypoint
permission, then queues the canonical instruction through ordinary host gas, output and authorization
checks. It cannot register from pending lifecycle hooks or borrow a retained scope for new work.
The kernel captures the exact terminal instructions; completion uses the existing registry handler.
Registration retains runtime definitions, not deployed contract code. Broad captures conservatively
refuse new obligations that would retain an already restricted named profile; narrower authenticated
dynamic-call manifests remain open. The contract, cache, compiler and deployment regressions require
current-candidate qualification.

## Handshake

Each peer's handshake advertises the host profiles its release implements
(`ConsensusConfigCaps::host_profiles`, an `iroha_p2p::HostProfileSet` of at most eight sorted
identities). A node refuses a peer whose set is not canonical or lacks a host profile the committed
selection activates (`ConsensusHandshakeCaps::required_host_profiles`); extra, dormant profiles never
block a connection. `irohad` seeds the requirement from the committed selection at startup and
refreshes it after every `RuntimeUpgradeEvent::Activated`. The compatibility probe reports
`host_profiles` instead of the former compiled gas-schedule hash.

## Telemetry

`runtime_abi_version` and `runtime_upgrade_events_total{kind=scheduled|canceled|attested|contained}`.

## Operations

`iroha3d --check-replay` replays a stopped validator's store, or an immutable copy of it, with a
candidate release before it is installed ([`live_runtime_upgrades.md`](live_runtime_upgrades.md)
§9.2; `crates/irohad/src/replay_check.rs`, `iroha_core::sumeragi::node::replay_check`). The
Taira launcher `iroha3d_taira` runs it offline, as it runs `--check-config` and `--check-storage`,
without reading its runtime-signer descriptors.

- The store is opened read-only under its store-root lock, as `--check-storage` opens it, and is
  never written; nor are the snapshot and tiered-state directories. Signed genesis is
  authenticated against the configured trust anchor first.
- The whole store (blocks, native execution context records, lane stores and geometry journals;
  every file but the store-root lock) is copied into a temporary directory, and the original is
  released. The State is built on the copy as a Strict startup builds it: restored from the
  newest fresh snapshot whose complete State the next stored block authenticates. A tip
  snapshot has no successor, so restore needs an earlier generation. A live State or the
  published result of a previous replay cannot serve as a fresh snapshot claim. If no snapshot
  restores, replay may start from signed genesis only where the authenticated history boundary
  permits it. Blocks at or below `snapshot.upgrade_checkpoint` are never re-executed.
- Every later block's certificate is verified and the block re-executed through the startup
  executor. The first block whose execution result differs from its certificate ends the check
  with `outcome: "diverged"`, naming the first differing commitment component in report order
  (`validity`, `height`, `parent_world_state_root`, `transaction_inputs`,
  `transaction_results`, `transaction_outputs`, `events`, the witnessed roots,
  `world_state_root`, `native_lanes`, `schedule`, `beacon`, `finality_header`) with both values.
  A body the store no longer holds is `outcome: "missing_history"`, never a divergence, and a
  store without blocks is `outcome: "empty"`: nothing was replayed. After the
  last block the replayed World is checked against a cold capture
  (`world_state_accumulator`).
- The JSON report is the last line of standard output and the command exits nonzero unless
  it replayed blocks and every one matched.
- `--check-storage` reads the store in place and never restores a snapshot, which needs the
  certified chain above it; this command is the snapshot check. A release qualifies against a
  node's snapshot only when the report shows `start.source = "snapshot"` with
  `0 < start.height < tip_height`, `outcome = "matched"` and `replayed_to = tip_height`: a replay
  that fell back to signed genesis qualifies the history, not the snapshot.

## Adoption

Taira adopted the foundation at its upgrade checkpoint `H` with iroha a660d601da, whose one-time
import of the predecessor's (iroha f31b64d8c5) World is deleted, with the predecessor's root rule
(design §13). Node configuration alone authorized that import.

The checkpoint stays as the history boundary (`iroha_core::state::upgrade_checkpoint`).
`[snapshot.upgrade_checkpoint]` names `H` and its block hash, and Kura refuses a store whose block at
`H` has another hash. Blocks up to `H` are never re-executed or replayed: startup restores a
snapshot of this release above `H`, and `--check-replay` refuses to start below it.

For any other adoption the operator must set `adoption_record` to the independently
approved record ID and place the canonical Norito certificate at
`<kura.store_dir>/adoption/certificate.norito` in private owner storage.
Startup checks the configured chain and checkpoint, approval binding, predecessor
proofs and unanimous committee statements. The certificate is limited to 64 MiB,
65,536 ledger headers and 4,096 Core headers. Fast startup, a supplied genesis,
a missing authenticated snapshot or a mismatched ratified record prevents startup.
Kura checks the durable hash journal. The certified first successor must commit the
approved imported State as its parent. The original Taira archive uses no record pin.

The certificate alone cannot start a node on retired block bytes. The ordinary
history walk and snapshot restore still need current-format history and a snapshot
above the checkpoint. See [the remaining readers](account_id_commitment.md#115-items-17-and-24-in-detail).

### Taking over a Taira store

This release does not take over a store that a660d601da wrote. An earlier build read and replayed
one on a disposable network, but 37 stored World positions have changed since
([inventory](runtime_pq_genesis_storage_layouts.md)), as have account identities. A stake share
stored without liability lots does not decode, and no governed successor or migration of these
values exists. The [recorded decision](account_id_commitment.md#92-owner-decision-and-taira)
therefore keeps the installed release and its store in place. The steps below find a store's
exposure on a private copy, and any refusal ends the procedure:

1. Confirm the running build. Taira reports `git_commit_sha` `e7f7840ee2…`, which this repository
   does not hold. Its `wire_schema_hash`, which covers block, consensus and certified-result
   framing and the IVM ABI, and its feature set equal a660d601da's; instruction payloads and
   execution are not covered.
2. On a consistent copy of a stopped validator's store, run this release's `--check-config`,
   `--check-storage` (every retained block decodes, including rejected transactions), and
   `--check-replay`. The replay qualifies only from a snapshot above `H` (Operations). A Strict
   start on a copy without peers then shows that every stored State row restores, including
   trigger executables, pending multisig instructions, Kaigi relays, containment records and
   private-settlement locks.
3. Switch every validator at once. Unlike the rolling sequence of design §9, a660d601da peers fail
   this release's handshake (`ConsensusConfigCaps`) and cannot decode the appended trigger-filter
   encodings.
4. Then, through governance, activate `iroha.runtime.endorsed_change_set_proposal.v1` (its change
   set from `POST /v1/runtime/upgrades/draft`). Commit `runtime_provenance_policy_v1`, and propose
   a change set that restricts the baseline `ProposeRuntimeUpgradeProposal` interface
   `AdmissionClosed`; a restriction takes the disable notice, so it is its own change set. Only
   then does every scheduled change set carry endorsements. The baseline interface is deactivated,
   and its code deleted, once no selection needs it.

## Still open

Tracked in [`live_runtime_upgrades.md`](live_runtime_upgrades.md) §14 and `roadmap.md` N14:

- **Obligations:** qualify the selected native escrow, AMX and game captures and the selected contract
  kernel bridge, including the two-root reservation/export/import/acknowledgement protocol;
  narrower authenticated dynamic-call manifests. Registered account/contract obligations now
  execute captured bindings, but replacing root-wide profiles still requires draining them.
- **Migrations:** qualify the implemented sealed one-source/one-successor storage adapter;
  additional migration shapes and broader instruction storage capabilities remain open. Qualify
  the dormant generic carrier execution and staging profile before support or activation.
- **Checkpoints:** qualify original-image replay across pre-acknowledgement crashes, interrupted
  staging and repeated startup, including typed resource retries and pending-spool crash recovery;
  qualify the connected portable export, sparse Kura restore, authenticated DA projections and
  native successor replay without earlier block bodies; qualify bounded peer delivery and copied
  received-store replay; qualify permanent
  retirement history and authenticated every-root receipts, then the source-deletion guard and
  oldest-floor retirement rehearsal.
- **Adoption and restart.** A fresh Taira genesis needs no adoption anchor. For an imported
  history, qualify the founded selection, configured checkpoint, signed record and first
  authenticated restart together. A World-only adoption has no restart path while the
  configured checkpoint also prevents replay from genesis. The execution guard alone
  cannot resolve that founding choice.
  For an imported history that requires an anchor, verify the activated
  [Parliament bootstrap](runtime/taira_parliament_bootstrap_v1.md) and proposer authority.
  Parliament must enact a separate change set for `iroha.runtime.lifecycle.v1` against
  the authenticated predecessor. Every validator must attest support. After activation,
  each validator signs the anchor against its own certified store and any account can
  relay the statements. The bootstrap certificate alone authorizes none of these later steps.
- **Commitment and history:** complete-State commitments, which first need the node-configured
  policy cells (G1-D3, ZK delivery F.4) in committed State and a decision on how the pinned
  history meets the new root; deleting the startup re-validation of the signed genesis policy
  then.

The dormant anonymous Parliament family now has a distinct original-signed runtime creator:
Core derives the operator, notice, provenance verdict and proposal time from the admitted action
and committed policy; retries retain the exact predecessor content. Runtime-only G3 effect
preparation checks the production certificate and compare-and-set head, and rolls back rejected
effects before preparing failure. Its receipt is a distinct standalone type. The selected result owner writes the receipt to
`world.parliament_anonymous_runtime_enactments` in the effect's child transaction. It prepares
that child for commit, admits the receipt to bounded block custody, then commits the prepared
child. A preparation or custody refusal publishes neither the receipt nor the effect. The
certified World state root binds both, and restore requires one receipt per executed attempt.
The compiled anonymous Parliament addition composes the service named
`parliament_runtime_enactment_result_v1` with its reference closure. Execution requires a root
that selects that profile and installs its table. Checked identity/policy adapters retain
original local refusals. This source candidate still needs same-candidate validation and
the governance-clock/ballot qualification owned by
[`parliament_ballot_implementation_goals.md`](parliament_ballot_implementation_goals.md) E2.
`PARLIAMENT_BALLOT_QUALIFICATION_V1` remains `None`: candidate certificates never enact, other
proposal effects remain open, and the frozen baseline handlers are unchanged.
The closure resolver still uses the baseline's ordinary graph allocations; complete funded graph
custody and trigger-fanout resource qualification remain part of the complete-State work. Component
tests alone do not qualify live deployment.
