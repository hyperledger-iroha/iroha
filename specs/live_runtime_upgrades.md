# Live runtime upgrades

Status: accepted design, 2026-10-29; implementation in progress (section 14). Independent model
reviews (Codex, `gpt-6-astra`, read-only) shaped it. The definition contracts, the founded baseline
selection with selection-aware dispatch, stable instruction envelopes, release additions after the
frozen baseline with storage installation, the change-set lifecycle of the universal root
(proposal, notice, attestation, activation, lapse and the unsupported-node stop), and the
kernel's lifecycle State (registered obligations, migrations with storage retirement, and the
committed checkpoint policy with checkpoint production and retention, adoption anchor and startup
floor, with the operator routes that collect every validator's statement) are implemented;
[`runtime_upgrades.md`](runtime_upgrades.md) records that surface as built. It amends `AGENTS.md`,
[`first_release_history_cutover.md`](first_release_history_cutover.md),
[`runtime_upgrades.md`](runtime_upgrades.md) and `sumeragi.md` §16. This document authorizes no
live reset, deployment or movement of value.

This design specifies one permanent live-upgrade protocol. Implementation milestones add components
of that protocol without introducing temporary wire formats, reduced lifecycle rules or
network-specific execution paths. A live deployment is qualified only after every mechanism required
by its selected definitions, obligations and transition is implemented and tested. This is the first
release, so nothing here preserves compatibility with layouts, decoders or histories that predate
it, and old code is deleted rather than kept.

## 1. Outcome

### 1.1 Problem

A live network cannot take a new release without a fresh genesis, even when the release only adds
instructions. The new instruction is not the cause. These are:

- **Registry-dependent roots.** The certified World root is `H(ROOT ‖ S ‖ entries ‖ lanes)`, where
  `S` hashes the identity, kind and key/value schema of every World field compiled into the
  process (`state/world_state_accumulator.rs`, `FieldIndex::build`). One new empty table changes
  `S` and so the root of every stored block.
- **Strict startup.** Startup re-executes stored blocks and requires each result to equal its
  certificate (`sumeragi/node.rs`, `executor/replay.rs`); the native snapshot reader requires the
  exact compiled field list (`state/deserialize_core.rs`). A new binary cannot start on the old
  store.
- **Unversioned semantics.** A new binary accepts instructions, permission names and parameters an
  old one rejects, and native instruction gas is "a constant of the release" (`gas.rs`). A mixed
  cohort disagrees as soon as anyone uses new behaviour.

Each reset deletes accounts, assets and deployed contracts, which breaks every application built
on the network.

### 1.2 Goals

1. A release that adds or changes functionality is installed one validator at a time while the
   chain keeps committing. Network identity, State, accounts and contracts survive.
2. Adding one instruction publishes only its own new definitions. Unchanged definitions are never
   republished, and no runtime version is cut.
3. Applications keep working. A live interface keeps its encoding and behavioural contract until
   governance retires it; retirement is announced and then fails cleanly.
4. Several runtimes run on one network: each execution root executes its own selection.
5. Governance can disable specific versions, including by emergency, and enable them again,
   without stranding obligations in flight.
6. Every node computes the same result for every block. A node re-executes every block above the
   checkpoint it starts from and verifies the blocks below it by their certificates.
7. No backward compatibility and no bridges. Old code is deleted once governance has retired it
   and checkpoints have passed its last use. A genesis reset is never an upgrade mechanism.

### 1.3 Acceptance journey

The design is done when, on Taira, which has adopted the foundation (section 13):

1. a release that adds one instruction and one table rolls through the validators one at a time,
   and old and new releases produce identical results until activation;
2. governance activates both; validators restart and replay across the activation height;
3. governance disables and re-enables the instruction without affecting existing applications or
   obligations;
4. an older version is retired, a checkpoint passes its last use, its code is deleted, and a new
   node starts from that checkpoint;
5. older supported SDK and indexer builds keep working against every interface still active, and get
   stable errors for retired ones (8.4).

## 2. Where runtime code lives

A runtime is everything that decides how a chain executes a block. Code can reach validators in two
ways:

| | Compiled (native) | On-chain IVM |
| --- | --- | --- |
| Who ships a change | Developers release binaries; governance activates an immutable definition | Authors publish bytecode; governance activates its hash |
| What needs a node release | Any new native behaviour | Only new host functions, VM operations or protocol formats |
| Blocks above a node's checkpoint replay with | The native implementation, until it is retired and deleted | The bytecode, under the host semantics it ran against |
| Cost | Native code to audit; deleted after retirement | Metering and execution overhead |
| Fits | Cryptography, consensus-adjacent and high-volume instructions | Business rules, policy and applications |
| Polkadot analogue | Host functions | The runtime |

With compiled code, operators install a binary containing implementations A and B, and governance
then switches to B; governance cannot activate code that is not installed. With on-chain code,
governance publishes bytecode and validators execute those exact bytes with their installed IVM and
host functions.

**Recommendation: a hybrid.** Native Rust is the platform kernel, and each implementation in the
definition graph is native or IVM bytecode. Business features that fit a Kotodama contract already
ship without a node release (section 10).

## 3. Definitions and selections

### 3.1 Definitions are the unit of publication

A definition is immutable. Its identity is
`id = H(domain ‖ version ‖ kind ‖ length-framed canonical descriptor)`, and the descriptor names
the identities it depends on.

| Kind | What its descriptor fixes |
| --- | --- |
| Interface | One instruction wire ID: payload schema and a behavioural contract (observable outcomes, rejection codes, the event definitions it may emit, metering class) |
| Implementation | One named execution entrypoint (instruction handler, hook, query or migration step): native or IVM code, its interface if any, the storage it reads and writes, events, permissions, parameters, invoked interfaces, host profile and services it relies on |
| Storage | One canonical logical namespace: key and value schemas (recursive, with discriminants and layout flags), canonical key order, initial bytes, invariants and commitment projection |
| Event | One event identity and schema |
| Permission | One permission name and payload schema |
| Parameter | One parameter identity, schema and initial value |
| Host profile | IVM behaviour and host semantics: syscall and pointer-type surface, numeric rules, query projections, ordering, fault precedence and metering, at least everything the ABI descriptor binds today (`ivm_abi/syscalls.rs`) |
| Execution services profile | Root-wide behaviour no single instruction owns: ordered block hooks, authorization evaluation, query semantics inside execution, event projections and their side effects, fee charging, resource accounting, recursion and reentrancy limits, error precedence |
| Commitment profile | How State is committed: the World root rule, its projections and proof formats |
| Kernel | Sequencing, framing, atomic publication and restricted recovery |
| Migration | A bounded implementation between storage definitions, with a cursor schema, metering and deterministic failure behaviour |

The baseline `iroha.parameters.v1` descriptor fixes the original consensus key list
to `[BlsNormal]`. Its canonical bytes contribute to every selection that includes it.
Fresh-network defaults also allow `MlDsa`. The signed genesis and subsequent committed
policy determine which keys a network admits. Changing those defaults must preserve
the [baseline descriptor](runtime_baseline_catalog.json).

**Native identity.** Machine code differs across compilers and targets, so a native definition's
descriptor binds its observable semantics (errors, events, metering) and a reference-source closure
digest: the handler plus every shared helper, generated code and dependency implementation it
relies on. At activation the closure is archived as a content-addressed source snapshot. Each
release attests which definitions its binary implements, with the binary digest, target, toolchain,
features and provenance.

**Changing shared code.** Source is not frozen. A shared helper or generated registry may change
when CI shows that every active definition depending on it keeps its observable semantics: its
conformance corpus and every replayable history still match. When a helper must change behaviour,
the definitions that relied on the old behaviour keep a private copy of it until they are retired
and deleted.

**Storage identity.** A storage definition is a contract, and a native World field or generic
definition-owned storage implements it. A Rust type may evolve under the same storage definition
only while every fixed property in its descriptor stays identical. Otherwise it is a new storage
definition with a migration. Data is never decoded into a newer Rust type because a nominal name
matches.

**Generic carriers.** A definition implemented in IVM bytecode must not need new Rust code. Its
payload, storage, events and permissions are described by bounded canonical Norito schemas in its
descriptors: storage with ordered keys, explicit initial values and capability-controlled reads,
writes and scans. The World's generic contract storage (`smart_contract_state`, keyed by
`StatePath`) can back it, but a raw path prefix does not establish authority; the storage capability
does.

**Baseline.** Today's native behaviour is registered as ordinary immutable definitions, bundled
conservatively where its dependencies cannot yet be separated. Later decomposition publishes new
definitions; it never reinterprets the bundle.

### 3.2 Two graphs

- **Artifact graph.** Descriptors reference identities that already exist, so this graph is acyclic
  and adding a definition never changes an old one.
- **Execution graph.** Resolving a selection adds edges from each interface to its bound
  implementation; triggers and callbacks add more, so it can contain cycles. Frozen recursion,
  reentrancy and gas limits in the services profile bound it.

Native code must not bypass resolution. Today multisig calls
`Revoke::account_role(..).execute(..)` directly (`smartcontracts/isi/multisig.rs`), so rebinding
`Revoke` would not reach that call. A native cross-instruction call goes through selection-aware
dispatch, or the callee is a private primitive inside the caller's reference closure.

### 3.3 Each root executes one resolved selection

```text
RootSelection {
  kernel, commitment_profile, services_profile,
  installed_storage, active_implementations,
  bindings:     Map<WireId, ImplementationId>,  // exactly one per active interface
  restrictions: Map<DefinitionId, Restriction>,
  completion_closures: Map<ObligationId, CompletionClosure>,  // retained for live obligations
}
selection_id = H(canonical RootSelection)
```

- An execution root (the global chain, or a data space with an independently signed root,
  `sumeragi.md` §11) has exactly one selection at each height, derived from the authenticated
  predecessor State and the ordered changes that activate at that block start.
- Bindings, installed storage, host semantics and system hooks are root-wide. A data space inside a
  root may only add restrictions on what its routed transactions use.
- **Closure.** Every dependency of an active definition is active or installed, through services,
  host profiles and migrations. Every active interface has exactly one bound implementation. Every
  live obligation keeps its completion closure (7.2). A change set that would break closure is
  rejected.

### 3.4 Optional signed global foundations

An original global genesis may sign one `SetParameter` that names a founding recipe.
Its canonical JSON payload is the lowercase hexadecimal ID of the recipe's selection.
The release compiles each closed recipe from the baseline and these additions alone
(`runtime/catalog/global_foundation.rs`):

| Parameter | Additions | Change to the baseline | `runtime::catalog` constructor |
|---|---|---|---|
| `runtime_private_swap_foundation_v1` | `iroha.private_swap.v1` | five bindings and four empty tables | `private_swap_genesis_parameter_v1` |
| `runtime_sccp_foundation_v1` | `iroha.sccp.risk.v1`, `iroha.sccp.light_client.ton-testnet.v2` | two bindings, five rebindings, two empty tables and one verifier hook | `sccp_genesis_parameter_v1` |
| `runtime_sorafs_reliability_foundation_v1` | `iroha.sorafs.reliability.v1` | seventeen existing SoraFS bindings move to its implementation; no interface or table is added | `sorafs_reliability_genesis_parameter_v1` |
| `runtime_citizen_referenda_foundation_v1` | `iroha.governance.referenda.v1` | one binding, two rebindings and two empty tables | `citizen_referenda_genesis_parameter_v1` |
| `runtime_sccp_citizen_referenda_foundation_v1` | `iroha.sccp.risk.v1`, `iroha.sccp.light_client.ton-testnet.v2`, `iroha.governance.referenda.v1` | three bindings, seven rebindings, four empty tables and one verifier hook | `sccp_citizen_referenda_genesis_parameter_v1` |
| `runtime_sccp_testnets_foundation_v1` | `iroha.sccp.risk.v1`, `iroha.sccp.light_client.ton-testnet.v2`, `iroha.sccp.light_client.solana-testnet.v1`, `iroha.sccp.light_client.ethereum-sepolia.v1`, `iroha.sccp.light_client.ethereum-mainnet.v2` | two bindings, five rebindings, two empty tables and four verifier hooks | `sccp_testnets_genesis_parameter_v1` |
| `runtime_sccp_testnets_citizen_referenda_foundation_v1` | `iroha.sccp.risk.v1`, `iroha.sccp.light_client.ton-testnet.v2`, `iroha.sccp.light_client.solana-testnet.v1`, `iroha.sccp.light_client.ethereum-sepolia.v1`, `iroha.sccp.light_client.ethereum-mainnet.v2`, `iroha.governance.referenda.v1` | three bindings, seven rebindings, four empty tables and four verifier hooks | `sccp_testnets_citizen_referenda_genesis_parameter_v1` |
| `runtime_sccp_testnets_private_payments_foundation_v1` | `iroha.ironwood.v1`, the five additions of `runtime_sccp_testnets_foundation_v1`, `iroha.account.signing_key.v1`, `iroha.runtime.signed_vault_deposit.v1` | the Ironwood bundle with its interfaces, services and twelve replaced tables; beyond it three bindings, five rebindings, four empty tables, four verifier hooks and one query without a binding | `sccp_testnets_private_payments_genesis_parameter_v1` |
| `runtime_sccp_testnets_private_payments_polls_foundation_v1` | the private payments recipe plus `iroha.governance.application_polls.v1` | one additional metadata rebinding, no new table | `sccp_testnets_private_payments_polls_genesis_parameter_v1` |
| `runtime_sccp_testnets_private_payments_polls_tokens_foundation_v1` | the recipe with polls plus `iroha.sccp.tokens.v1` | one additional binding and one empty table | `sccp_testnets_private_payments_polls_tokens_genesis_parameter_v1` |
| `runtime_sccp_testnets_private_payments_mldsa_polls_tokens_foundation_v1` | the recipe above, but `iroha.governance.application_polls_mldsa_threshold.v1` owns the polls, and the five sleeping light-client verifiers | another owner of one binding and five more verifier hooks | `sccp_testnets_private_payments_mldsa_polls_tokens_genesis_parameter_v1` |
| `runtime_npos_election_foundation_v1` | `iroha.npos.election.v1` | one candidate registration binding selects [weighted elections](npos_election.md) | `npos_election_genesis_parameter_v1` |
| `runtime_commission_only_foundation_v1` | `iroha.staking.commission.v1` | one validator registration binding permits commission-only terms | `commission_only_genesis_parameter` |
| `runtime_axt_source_receipts_foundation_v1` | `iroha.runtime.lifecycle.v1`, `iroha.runtime.native_amx_capture.v1`, `iroha.runtime.axt.source_receipts.v1` | keyed State with lifecycle and native AMX capture projected onto the receipt service | `axt_source_receipts_genesis_parameter_v1` |
| `runtime_local_time_ironwood_foundation_v1` | `iroha.ironwood.v1`, `trigger_lifecycle` | disposable global root with keyed State, Ironwood and trigger lifecycle outputs | `local_time_ironwood_genesis_v1` |

A recipe grants no child administrator authority. The AXT and local Time and Ironwood
recipes adopt keyed State and change the services profile. The receipt service adds no instruction
or storage table. Its marker requires original publication of both projected native
owners. The catalog rejects duplicate names, selections or owner sets and verifies
that the owners published by each recipe match its declaration, including intermediate
publications. The plain Ironwood bundle is no owner, because multiple recipes with Ironwood
publish it. A strict subset remains valid for compositions such as SCCP with
citizen referenda.

The local Time and Ironwood recipe requires the disposable all-zero UUID chain label.
`kagami sora-network generate --runtime-foundation local-time-ironwood` additionally
requires four Nexus validators, `--ed25519-faucet` and both hosts on `127.0.0.1`.
The original signed genesis emits V1 outputs. Trigger lifecycle output starts at
height 2, authenticated by the founding selection and signed genesis. A subsequent
governed reactivation uses its actual change-set identity and height. The generator
writes `ironwood-state-schema.nrt` and `ironwood-local.json` alongside `client.toml`.
These pin the canonical keyed schema and compiled wallet profile. The operator
still registers the asset and reserve and submits the ordinary governed pool bootstrap.

Omitting every recipe preserves ordinary global genesis. A published recipe is
frozen, since every replay of a founded network recompiles it. Another composition
is another recipe under its own identity.

Names of the form `runtime_<name>_foundation_v<number>` are reserved in an original
genesis. A genesis that signs one this release does not publish is invalid. It never
starts on the baseline selection instead, so a misspelled recipe or one from another
release cannot go unnoticed.

A network founded with one of the six recipes whose name starts with
`runtime_sccp_` can activate SCCP route revisions without a governed runtime
change (`sccp.md` §4.14.8). The recipes named `sccp_testnets` also own the
verifiers of the Solana testnet and Ethereum Sepolia light clients, and only their networks have
these routes (`sccp.md` §2.3, `sccp_solana.md` §6). They select the second Ethereum mainnet verifier
too, which reads the headers of the Gloas upgrade. `InitializeSccpV1` activates a fixed version of each
chain for these recipes, from block 2 on (`sccp.md` §4.13.2). On every other
network a later profile version needs a governance action. No recipe authorizes a route.

The separate governed addition `iroha.sorafs.authority_governance.v1` can be drafted against a
root that has selected the SCCP accounting. The new services profile must already have the matching
SCCP owners and the exact same verifier hooks. Verifier hooks retain empty storage access lists.

`runtime_sccp_testnets_private_payments_foundation_v1` is what a baseline root becomes when it
adopts Ironwood, the additions of the testnets recipe, the
[account signing keys and signed vault deposits](account_signing_keys.md) by change set, in this
order. Ironwood replaces the native bundle, and this release composes it only onto a root without
other additions to that bundle. A bridge network therefore cannot adopt
[private payments](ironwood_runtime_transition.md) later: it has them from genesis or never. A
contract can read signed deposits from the first block. The root can still adopt the anonymous
Parliament, keyless citizen referenda and keyed State. This release compiles four additions for
the services of the baseline only, so this root has to wait for a release that carries them:
endorsed runtime upgrade proposals, the SoraFS bootstrap repair, private swaps and Kagemusha
redemption. Game partitions and generic carrier artifacts build on the first of them. The recipe
creates no payment pool and selects no trigger lifecycle. A holder of `CanEnactGovernance`
bootstraps each pool after the founding ([runbook](ironwood_activation_runbook.md), steps 5 to 7).

`runtime_sccp_testnets_private_payments_polls_foundation_v1` adds
[application polls](application_polls.md) to this selection, using the same storage schema.
Only this additional recipe selects the poll owner from genesis. Adopting polls by a later
change set preserves the original marker. The global anonymous ballot entrypoint works for
applications independently of selecting Parliament or citizen referenda.

`runtime_sccp_testnets_private_payments_polls_tokens_foundation_v1` adds the
[token registration](sccp.md#231-permissionless-token-registration) to the recipe with polls, so any
account can register a token from the first block without a change set. It changes no binding of that
recipe. The table `world.sccp_tokens` gives the root another World schema. The root can still adopt
the anonymous Parliament, keyless citizen referenda and keyed State.

`runtime_sccp_testnets_private_payments_mldsa_polls_tokens_foundation_v1` is the recipe
that Taira signs. It differs from the last one in the owner of the polls, which admits accounts
with an ML-DSA-65 key alone, and in five more light-client verifiers:
`iroha.sccp.light_client.ton-testnet.v3`, `iroha.sccp.light_client.ethereum-sepolia.v2` and
`iroha.sccp.light_client.solana-testnet.v2` to `.v4`. They sleep until an action of the operator
names one (`sccp.md` §4.13.2). Genesis refuses it unless the genesis authority and every validator have
such a key. No change set can select that owner or leave it later.

To enable [permissionless token registration](sccp.md#231-permissionless-token-registration)
on an existing network, select the independent `iroha.sccp.tokens.v1` addition.
It installs the empty `world.sccp_tokens` table and binds
`iroha.sccp.register_token.v1`. The other founding recipes stay unchanged.
Once the addition is active and SCCP is enabled, any signer can pay to register
an existing global asset without a governance proposal.

`iroha.governance.referenda.v1` has no such limit. A baseline root, or one founded with
`runtime_citizen_referenda_foundation_v1`, selects it and `iroha.sorafs.authority_governance.v1` in
either order and reaches the same World schema.

The original authenticated source, global scope, exact selection and transaction
coordinate must agree on a pristine overlay. Repetition, a second recipe, a child
recipe alongside this one, another scope or any other payload is invalid. The
executed genesis must retain the marker and the same selection. Only original
publication of the recipe's exact set of native implementations gives its marker
meaning. The same custom value on a baseline root or one that published those
implementations by change set is inert. On a root founded with a selection, executor defaults and later
parameter writes cannot replace or retire its marker. The committed lineage starts
at the signed selection and requires its published definitions. Subsequent changes
use the normal governed transition rules. A running root cannot opt in by reset,
replay of the parameter, or local configuration. It adopts the same addition by an
ordinary governed change set.

## 4. Change rules

- **Add an instruction.** Publish its interface, implementation and any new storage, events,
  permissions or parameters. The change set moves the root from selection `S` to `S'`. Nothing
  unchanged is republished. Qualification covers the invariant families the new implementation
  touches.
- **Add storage.** Publish a storage definition. The World root changes only when it is installed,
  and installation writes the definition's initial bytes.
- **Fix behaviour within an interface's contract.** Publish a new implementation and rebind the
  interface at a height. Applications keep the wire ID. Correcting observed buggy behaviour can
  still disrupt applications that relied on it, and the change set says so.
- **Change behaviour outside the contract.** Publish a new interface under a new wire ID. The old
  interface is deprecated and later retired.
- **Change a storage layout.** Publish a new storage definition and a migration (5.4). The old
  storage is retired by that migration's cutover.
- **Retire.** Restrict, drain obligations, disable, and delete the code once checkpoints pass its
  last use (section 7).

Every change goes through the same change-set mechanism. A change set requesting an operation the
running release does not implement yet is rejected; there is no interim path.

## 5. Historical execution and commitments

### 5.1 Complete State, selected by history

- The foundation's baseline profile uses LtHash16 over installed canonical World entries.
  State-level transaction membership, runtime policy and commit topologies are among
  the owners imported when the root adopts the keyed commitment.
- The release catalog also compiles a candidate for a fresh universal root in
  `ReleaseCatalog::keyed_genesis_foundation`. It retains the application kernel,
  services and bindings, selects the keyed commitment, installs the complete State
  storage and activates `CanReadStateRow`. It needs no import of predecessor data.
  Its closed publication set excludes the LtHash commitment. The first parent is the
  empty tree of the selected schema. Production founding still requires the signed
  genesis to bind this selection and the policies used in its first execution.
- The universal root and independently founded child roots can adopt
  `iroha.keyed-state.radix-blake3.v1` through two
  governed change sets. The first selects the kernel whose descriptor names the
  complete set of existing State storage owners. The second installs those owners
  from the original execution journals and selects the keyed commitment. Each step
  has its own effective height and qualification, proposals and validator attestations.
  The operator can draft each next step using
  `iroha ops runtime upgrade draft --addition iroha.keyed-state.radix-blake3.v1`.
  The draft call takes the effective height and qualification digest as for other
  upgrades. A draft changes no live State. Retire LtHash after the checkpoint
  startup floor passes its last use (§7.4). The adoption starts from the baseline
  kernel, or from exactly the selection Taira's certified Time and Ironwood activation
  left on its repair kernel (section 13).
- On a running keyed root, draft `iroha.runtime.axt.source_receipts.v1` through
  the same upgrade API. The change publishes the missing implementations for the
  new services profile. It preserves the kernel, commitment, installed storage,
  wire interfaces and other selected services. Replacing implementations requires
  the disable notice. Native AMX capture (`iroha.runtime.native_amx_capture.v1`)
  and source receipts have independent approvals. Both orders reach the same
  combined selection. A baseline universal root that also selects
  `iroha.runtime.lifecycle.v1` reaches the selection of the signed AXT recipe.
  The activated change sets remain its authority and history.
  Each change needs the root's own approval and every validator's support (§6).
  Open decisions and Yes custody must drain before a change that would strand
  their completion. Receipt writes start with successful Network inputs in
  the actual activation block. No earlier block gains a receipt.
- Once the keyed receipt service is active, draft `iroha.ivm.axt_pair.v1`
  as a separate addition for [two spends in one signed contract call](amx.md#remote-spend-availability).
  The change activates one [ABI V1 host profile](runtime/ivm_host_profiles.md#paired-axt-spending)
  and publishes its definition if missing. It preserves the existing hosts,
  services and genesis recipes. SORA Parliament on the universal root or the
  administrator threshold on a founded child must approve this change, followed
  by support from every validator (§6). The profile requires both its own
  activation and the selected keyed receipt service at execution.
- The commitment covers the storage installed in the selection: every canonical field is a storage
  definition, cells stay explicit at their initial value, and storage not installed leaves every
  root unchanged.
- Storage not installed is inaccessible to execution, not merely unrecorded: dispatch and storage
  capabilities keep it unreachable, and a capture asserts that it is empty.
- At a transition the parent root uses the predecessor schema and commitment profile, migration
  reads use predecessor codecs, and the successor root uses successor codecs and profile.
  During adoption the parent result field retains the predecessor's original
  LtHash bytes. The post-execution field binds the complete radix tree built at
  that height. Subsequent blocks update the retained version from the original
  journals. Both fields preserve all 256 digest bits. Storage definitions bind
  the installed table names, shapes and key/value codec identities. Generic
  reads at the current certified tip verify against this schema and the signed
  post-execution result ([ledger State finality](ledger_state_finality.md)).
- Cold and incremental roots agree across activation, aborted publication, block replacement and
  restart.

The keyed profile authenticates the installed State and World rows. On restart,
native replay checks the terminal execution against its certified result and compares
the published root with a fresh capture of the complete State. A snapshot alone
lacks the original pre-publication execution, so the keyed profile requires native
replay. The baseline retains its original World-only check. An accelerated checkpoint
restore for keyed State must reproduce these same two roots before serving reads.

### 5.2 Envelopes and dispatch

- An instruction travels in a stable envelope: bounded framing (wire ID and length-framed payload)
  that is parsed before any payload is interpreted. `InstructionBox` already carries a wire ID and
  a framed payload; what changes is that resolution consults the selection instead of the compiled
  registry (`isi/mod.rs`, `decode_instruction_from_pair`).
- Validation walks envelopes in canonical pre-order and stops at the first one whose wire ID is
  unknown or whose interface is not active. It rejects the transaction with the stable code
  `definition_inactive { wire_id }` for that envelope, and the block stays valid. A release that
  knows an inactive interface treats it exactly like an unknown one and never decodes its payload,
  so every release stops at the same envelope.
- Framing checks, traversal order, metering and error precedence are frozen. Malformed outer
  framing remains a structural error.
- Instructions emitted during execution (contracts, triggers) are checked at execution time.
- The selection is passed explicitly to validation, execution, the IVM host, permission and
  parameter checks, hooks and queries inside execution. The process-global instruction registry
  (`INSTRUCTION_REGISTRY`) cannot change with height, because replay, independent roots and
  concurrent queries need different selections at once.
- Lane batches: global execution resolves wire IDs against the selection at the merge height.
  Certification before `H` does not grandfather authorization.

### 5.3 One execution and effects contract

Native and IVM implementations implement the same definition and effects contract. It extends the
existing contract machinery (`CoreHost`, `HostExecutionArtifacts` in `smartcontracts/ivm/host.rs`)
rather than adding a second effects engine:

- the exact implementation, entrypoint, payload schema, dependencies, host and services profiles and
  resource limits, with the root, selection, authority and invocation ancestry supplied by the
  engine;
- unforgeable storage capabilities and bounded, ordered effects;
- explicit nested-call resolution, read-your-writes, reentrancy, failure ordering, rollback and fee
  semantics;
- obligation registration and completion through the kernel (7.2), and bounded migration
  entrypoints (5.4).

Shared assets, fees, reserves and authority stay behind versioned services, never arbitrary World
writes. The replaceable executor remains an authorization component; replacing it is not how
definitions are published.

### 5.4 Migrations

A migration runs in stages. Each stage is atomic and certified; the migration as a whole is not one
transaction. Until the final cutover the old storage stays authoritative and the successor storage
is inaccessible to execution. Writes to the old storage go through a write barrier that keeps the
successor consistent, the cursor survives restart, and the cutover that installs the successor and
retires the old storage is one atomic transition. Obligations whose completion closure needs either
storage stay executable, or are transferred explicitly.

A defective migration can be contained: governance suspends it, its cursor and write barrier stay in
place so neither storage version is corrupted, and a certified repair resumes or replaces it.

### 5.5 Snapshots

- The native snapshot reader takes its schema from the snapshot's authenticated selection. A
  missing installed field is corruption; storage not installed is neither written nor expected.
- Portable `WorldStateSnapshotV1` consumers compare `schema_hash` with the schema selected at the
  snapshot's height, not with the compiled constant `State::native_world_schema_hash_v1`.
- A previous release reads a newer release's snapshot while the newer definitions are not in the
  selection, so a rollback before activation is a binary swap.

## 6. Activation

**Who governs.** SORA Parliament governs the selection of the universal root: it approves its change
sets, restrictions and retirements. The admins of a permissioned data space govern that data
space's own selection and nothing else. Every rule that decides whether a change set is valid
(provenance requirements, notice, the checkpoint startup floor) comes from committed State, never
from node configuration. Parliament reads notice and the ordinary support window from
`runtime_upgrade_policy_v1`. A permissioned data space uses its committed administrator policy.
The provenance policy is the committed parameter `runtime_provenance_policy_v1`: its trusted release
signers vouch for the build, SBOM and SLSA evidence of what a change set publishes. While it is
committed, Parliament admits a proposal that schedules a change set only with valid endorsements
(`ChangeSetEndorsementV1`, a signature over `iroha:runtime:change-set-endorsement:v1\0` followed
by the change-set identity, which binds the network) from its threshold of distinct trusted
signers. A proposal carries at most one endorsement per trusted signer, and none to cancel a
change set or under a root without the policy; admission checks them when the proposal executes.
Endorsements travel in the endorsed proposal (`ProposeEndorsedRuntimeUpgradeProposal`), a release
addition: the baseline `ProposeRuntimeUpgradeProposal` keeps its frozen layout and semantics and
checks none, so the policy binds a root once a change set activates that addition and restricts
the baseline proposal.
The manifest provenance check and the node configuration it read
(`governance.runtime_upgrade_provenance`) are deleted; its terms stay frozen in the
genesis-signed execution policy and the governance authority.

1. **Stage.** Publish the definitions and artifacts. A node stores and authenticates definitions it
   cannot execute: admission checks only that the change set applies to the selection it will meet
   (`runtime/change_set.rs`), never that this release implements it.
2. **Install.** Validators install supporting releases one at a time (section 9) while the old
   selection stays active.
3. **Attest.** Each validator attests on chain that its release executes the exact successor
   selection, bound to the expected predecessor selection, the transition and obligation closure,
   the kernel and commitment profiles, the checkpoint it tested and a validity interval. A compact
   catalog commitment can carry the per-definition detail. Supporting definitions A and B
   separately does not establish support for their composition. The statement binds the
   validator key independently of the roster. Admission checks that key against the committee
   supplied by State. The signed interval must cover the entire support window. For a given
   change set and validator, the signed pair
   `(valid_until, tested_checkpoint)` must be lexicographically at least the retained pair.
   A valid tie replaces the retained statement. A refused relay leaves it intact.
   The node checks the same admission rules before returning a signed draft.
   For a migration the node signs only against the committed predecessor and
   only when the block-start progress check passes, reporting
   `migration_predecessor_mismatch migration=<hex>` for a different predecessor
   or `migration_not_ready migration=<hex> status=<state> height=<height-or-dash>`
   for a blocked step (the dash denotes Absent or Running).
   From committed height `t` the first possible transaction is at `t + 1` and the
   earliest block start that could observe it is `t + 2`. If that height would
   overflow or fall at or after the exclusive end, the node refuses the draft.
   A single-height window therefore requires inclusion before its opening.
4. **Activate.** The effective height `H` opens the support window `[H, H + W)`. At each
   block start `h` in that window, activation requires elapsed notice in committed time,
   a valid statement from every key on the committee for `h` and a successor that still
   applies. A retained statement counts when its key rejoins. A newly seated key with
   no counting statement must attest. The adoption record (section 13) keeps its committee
   binding.

   Admission checks the ready committee for the block carrying the instruction. Activation
   checks the committee scheduled to vote at `h`. Both come from the authenticated schedule
   in parent State. A missing or pending slot supplies no authority. A newcomer's statement
   included during `h` can first count at `h + 1` because activation precedes transactions.
5. **Stop the unsupported.** Each intermediate successor in an ordered batch must also be
   supported. A node whose release cannot execute a successor selection stops voting
   and executing before the boundary, reports the selection and height in `/status` and telemetry,
   and resumes after its release is replaced. It never classifies a valid upgraded block as invalid.
   Block start returns `StateStorageAdmissionError::UnsupportedRuntime`, whose reason names the
   selection and the first definition the release lacks; consensus classifies it as
   recovery-required, so the node halts with `PublicationRecoveryRequired(height)`, served by
   `/v1/sumeragi/status` and telemetry. `GET /v1/runtime/release` names an unsupported scheduled
   successor before the boundary.

- **All `n`.** Every validator on the activation committee must attest. Among `q = n − f`
  reports, `f` may be Byzantine, leaving only `q − f` honest upgraded validators. One
  withholding validator can still block activation through the deadline. Ordinary elections
  can seat a replacement when an eligible spare exists. The window leaves election rules
  unchanged. Certificates still carry exactly `n − f` votes.
- **Support window.** `RuntimeUpgradePolicyV1` requires a positive `u64` field
  `support_window_blocks` alongside `activation` and `disable`. Ordinary and anonymous
  Parliament enactment freeze its value `W` in `ChangeSetRecordV1` at scheduling. A child
  administrator certificate binds its own root's committed policy, including `W`. Proposal
  admission and scheduling reject overflow of `H + W`. The provisional ordinary default
  is 10,800 blocks pending owner confirmation. Certified one-time Taira plans and the
  binding change to the Spartan wallet ledger implementation require `W = 1`. The signed
  notice and change-set identity keep their existing fields.
- **Scheduling.** At block start `h`, process scheduled changes with `H ≤ h` in `(H, id)`
  order. A change with the expected predecessor waits for support or elapsed notice.
  Once one change waits, all later due changes wait too, even if the selection identity
  would stay unchanged. A waiting change lapses at its own last height `H + W − 1`.
  An unblocked change lapses on a predecessor mismatch or a structural rejection,
  including failure to preserve a live obligation. Waiting publishes no event. A lapse
  records the identity and height.
  The keyed State rehearsal lists missing keys when support is the first unmet condition.
  Migration, schema selection and State publication are atomic.
- **Notice.** An ordinary change becomes eligible only when it has both waited the minimum number of
  blocks and reached `time ≥ max(proposal_time + notice, approval_time + approval_cushion)`, with
  times taken from committed block time. Proposal admission freezes the minimum notice.
  A later policy change can affect the window until scheduling, without changing that notice.
  The window never bypasses governance or produces empty blocks.
  Recommended committed defaults, set through the same parameters on both networks:

  | Action | Taira | Minamoto |
  | --- | --- | --- |
  | Ordinary activation | 100 blocks and 24 hours | 3,600 blocks and 14 days |
  | Ordinary disable | 100 blocks and 7 days | 3,600 blocks and 30 days |
  | Emergency restriction | Next block | Next block |
  | Approval cushion for ordinary changes | 1 hour | 24 hours |

  The block floors assume the genesis-profile cadences of 4 s on Taira and 100 ms on the Nexus
  profile (`iroha_deploy/src/genesis/profile.rs`). Parliament's own procedure adds its windows on
  top: its permanent defaults (one-hour lifecycle windows, 24-hour evidence, 24-hour ballot notice
  and 24-hour casting) put a full runtime procedure near ten days. Taira sets shorter committed
  Parliament values (five-minute lifecycle windows, one-hour evidence, fifteen-minute ballot notice,
  three-hour casting, one-minute enactment delay) while keeping every body and voting rule;
  three-hour casting is the shortest that satisfies the ballot capacity rule
  (`parameter/parliament_ballot.rs`) at a 4 s cadence. Minamoto keeps Parliament's production
  defaults.
- **Recovery.** Governance can cancel before activation. After activation, recovery is forward: a
  corrective definition, rebinding or migration. A binary downgrade is safe only when it supports
  the whole selection history above its checkpoint.
- **Handshake.** It distinguishes dormant capabilities from active compatibility requirements. A
  peer may carry extra definitions and may lag; it must support what the active selection requires.
  The equality check on the release's compiled gas schedule became a check against the active host
  profiles: each peer advertises the host profiles its release implements
  (`iroha_p2p::HostProfileSet`), and a node refuses a peer that lacks one its committed selection
  activates (`RequiredHostProfiles`, refreshed whenever a change set activates).
  Both sides of an activation present the original signed genesis `execution_policy_hash`,
  including after checkpoint restart. This field identifies the boot policy. A later selection
  or fee update never replaces it with a height-dependent digest. A lagging peer that already
  implements the required profiles can therefore connect and catch up.
- **Fees.** The predecessor fee-policy cut (`StateTransaction::root_fee_policy`) is preserved across
  transitions.

### Support under the ordinary election

At the committed B−1 snapshot, use
`sumeragi::schedule::assess_upgrade_rotation(snapshot, id, statement_limit, budget)`
to inspect one open universal change. This reads the signed NPoS parameters
and exact funded native boundary. It returns the actual E+2 preparation
commitment, its ordered seats and the unsupported incumbents absent from
that target. A separate outcome identifies an insufficient eligible pool.
Exceeding the caller's retained-statement cap reports the required count
before traversing statements. The check reads one change and verifies at
most 62 distinct signatures across the two committees. The cap affects
only local inspection. The native preparation and all its charges are
released before the report returns.

For each target key, retained full-window support counts even across an
intervening absence. A missing key can first submit at B if seated now,
at B+1 if joining in E+1, or at J on first joining in E+2. These heights
describe conditional membership. They confer no permission to submit in
an intervening absence or after expiry. If every missing key can submit
before J, support can suffice at J even with a single height left. A key
that first needs to submit at J delays that bound to J+1. Both bounds
require a block start within E+2 and before H+W. A missing incumbent
that remains elected can still prevent progress. Read the key list
alongside the bound.

The report never changes ranking or nominates a replacement. It assumes
ordinary finality, complete readiness and timely participation. It does
not predict earlier activation or competing changes. Block start still
checks the ready authority, elapsed notice, predecessor, obligations and
release support against committed State.

### Proposed one-election replacement rehearsal

`sumeragi::schedule::rehearse_upgrade_election` answers a read-only question
for a universal NPoS root. Which peers would ordinary ranking select after
excluding at most f incumbents missing signed support for one election? It
does not authorize or install a committee. The existing signed NPoS policy
has no such exclusion. A Parliament vote to schedule a runtime change alone
does not authorize withholding a seat.

At boundary B of epoch E, use pristine B−1 State, the authenticated pulse,
the committed election policy, unchanged E+1 membership and authority
generation, and the earliest
scheduled change in (effective height, identity) order. Require the ordinary
window to have opened by B−1. Verify each incumbent's retained statement
against that record, the full frozen interval and the carrier committee.
Reject inconsistent retained support. A tested height is a signed claim,
not proof that a release was tested. Missing support is neither evidence of
misconduct nor consent to activation.

Rehearse E+2 with the same seed and canonical ranking, proof of possession,
tenure and bonded XOR checks. Never shrink the ordinary target or the
incumbent size to obtain a result. This read scans the scheduled records
and retained support, checks at most 31 current signatures, and repeats
the funded election source pass with an exclusion set of at most ten keys.
Native materialization always supplies its original unfiltered target.
The diagnostic uses the same charged preparation constructor to validate
the proposed membership against the exact E+1 authorization. It returns
only the change identity, at most 31 peers, the carrier interval and the
canonical proposed transition identity. The latter commits to the
selecting anchor, seed, eligibility, target epoch and interval, preparing
authority, ordered keys and possession proofs. The diagnostic releases
its preparation and all temporary allocation charges before returning.
It creates no boundary capability or credentials. The pair of identities
is a comparison result. An owner decision and a separately authenticated
mandate would still be necessary to authorize even this exact pairing.

Conditional progress requires full E+1 preparation, exact incumbent quorum
finality, continued custody, a ready authenticated handoff, timely inclusion
of every newcomer's support and elapsed notice. For the first E+2 height J,
newcomers can submit at J under the incumbent selection. Activation first
becomes possible at J+1, requiring J+1 < H+W and a successor that still
preserves all live obligations. If L is the inclusive last height of E+2,
the last such carrier is min(L, H+W−1)−1, with checked arithmetic.
An empty interval has no valid pair of consecutive heights. The
[isolated Lean lemmas](../formal/lean/tools/UpgradeRehearsal.lean) prove
maximality and emptiness over natural heights given an already open
window. They assume the authenticated roster remains unchanged for the
pair. They do not establish authority or finality. Any delay consumes
more of the window.
Insufficient spares or time cannot waive support. Current rules retain the
selection until ordinary activation or deterministic lapse.

TODO: An owner decision on a separate governed election definition must
precede a binding implementation. Bind any authorization to the exact
change, network, root, selection epoch, target interval and original
authority. Limit authorization to one attempt including cancellation,
with no automatic renewal or exclusion after it. Resolve censorship risk,
notice for the exclusion itself and competing changes before adoption.
Independent data space administrators cannot change the universal roster.

## 7. Retirement and deletion

### 7.1 Restrictions

The heights in this table apply only once the restriction belongs to the committed selection.
A delayed activation leaves earlier blocks under their original selection.

| State | Applies to | Meaning |
| --- | --- | --- |
| Deprecated | Interfaces, implementations | No new deployments, bindings or dependents; existing use continues |
| Admission closed from `H` | Interfaces, implementations | No new work from `H`; work already admitted continues |
| Completion-only from `H` | Implementations | Only narrowly scoped completion capabilities for live obligations run |
| Disabled from `H` | Interfaces, implementations | No execution from `H`; allowed only once no live obligation needs it |
| Disabled from `H` | Parameters | The root stops recognizing the parameter from `H`; the change set lapses unless the committed value equals the definition's initial value (`genesis_bound_node_configuration.md`, "Frozen-baseline constraint on G2") |
| Any restriction from `H` | Permissions | The root stops honouring the permission from `H`: nothing new is granted or authorized under it; revocation and the terminal paths of work done under it continue (`CanReadStateRow`, `runtime::state_row_permission`; `CanPublishContentBundle`, `content_hosting.md`, "Publishers") |
| Re-enabled from `J` | Interfaces, implementations | A new committed authorization interval; earlier restrictions remain historical facts |
| Installed, retired | Storage | Installed storage stays committed and readable; a migration retires it |

- A pending transaction that uses a restricted definition gets a stable rejection when otherwise
  eligible. It is never redirected to another implementation.

**Emergency containment.** Full Parliament cannot act at the next block: a runtime proposal passes
its whole body pipeline (`governance/parliament.rs`, `parliament_attempt_policy_v1`), and so does a
contract emergency hold. The existing fast pause track covers SCCP only
(`governance_pipeline.md`, "Fast pause track"). Containment therefore needs its own standing body:

- **Universal root:** a Parliament-delegated runtime emergency panel of nine primary and nine
  disjoint backup members with seven-day terms. Six endorsements from either panel authorize
  containment; an endorsement expires after 30 minutes. Endorsements are a typed runtime-emergency
  kind, not SCCP's and not ordinary findings.
- **Permissioned data space:** two of three separately held admin keys, authorized by that data
  space's committed governance policy.
- **Effect:** the block after the authorization commits. No wall-clock latency is promised.
- **Powers:** close admission and keep narrowly scoped completion. Containment cannot activate,
  rebind, migrate, move value, delete storage or fully disable; a full disable is an ordinary
  governance decision after the obligation checks of 7.2.
- **Review:** containment automatically opens a bound ratification case. Parliament, or the data
  space's ordinary admin governance, must ratify, repair or lift it. A lift must come from an
  approval started after the incident, so a stale approval cannot undo a newer restriction.
- **Expiry:** containment is a lease of at least 48 hours on Taira and 14 days on Minamoto, or the
  qualified review latency plus 24 hours if that is longer. Renewal opens halfway through and needs
  fresh endorsements and recorded review progress. Unratified containment that is not renewed
  expires; a permanent restriction needs ordinary governance.
- **Activation:** every validator's support attestation (section 6) covers the containment
  operator, so an incident's narrowing of an already supported selection needs no fresh unanimous
  attestation; the resulting selection is still certified.

Containment must not stall the network's own recovery: governance recovery stays outside the
restricted definitions, and containment never reverses finalized effects or removes settlement
authority.

### 7.2 Obligations

The dependency graph cannot infer obligations from arbitrary Rust or bytecode, so every effect that
creates one (escrow, pending consent, a scheduled trigger, a migration cursor) registers it through
the kernel, with its completion requirements. Every live obligation keeps an authenticated
completion closure: its implementations, host and services, codecs, verification rules and budgets.
AMX settlement needs a certified decision, the retained participant State and shared monetary code
(`sumeragi/amx/native.rs`).

A completion capability binds the original obligation, its authority, its retained dependencies,
the terminal effects it may perform and its resource commitments. It cannot create new work, and it
lives inside the root's selection rather than as a second runtime. A change set that restricts a
definition proves that the obligations needing it are drained, atomically transferred under their
preserved invariants, or still executable through completion capabilities. Escrow is never stranded
and never released unilaterally. If completion code itself is unsafe, the remedy is a certified
repair or transfer, never removing settlement authority.

So "disable this version at the next block" and "never strand its obligations" cannot always both
mean "run none of its code from the next block": an emergency restriction closes admission at once,
and full disabling follows once completion has drained or been transferred.

| Deferred kind | Rule |
| --- | --- |
| Data, time and by-call triggers | Captured definitions; suspended when one is restricted; the existing persistent retry and exhaustion rules apply (`trigger/model.rs`) |
| Multisig proposals | Captured resolved closure; a changed closure requires renewed approval (8.2) |
| Migrations | Committed cursor, write barrier and resumption; suspension and certified repair (5.4) |
| AMX participations | Completion capabilities until decision and settlement |
| Atomic private settlement bundles | Finalize and Abort complete a registered bundle and run under completion-only; a successor keeps both executable until Finalize, Abort or expiry releases its Prepare locks (`runtime/obligations.rs`) |
| Stock races | Opening and joining are new work. Start, checkpoint, challenge, forced inputs, deadline, settlement and expiry complete a race with stakes in custody. The claim completes a closed race that still owes an award or refund. All of them run under completion-only and stay executable until the liability is zero (`runtime/obligations.rs`) |
| KAGEMUSHA ledger reserves | For `KagemushaWalletLedgerV1`, reserve registration, verifier installation, activation and Load are new work. Unload, its suffix stages, fee claims, load closing, abandonment and the retained certificate, credential and Request complete issued exposure. Ordinary issuance pins the completion dependencies until a selected, authenticated liability index proves a full drain. See [KR2 accounting](kagemusha_first_release_goals.md#ordinary-redemption-accounting). |

Re-enabling never resurrects cancelled transactions or runs skipped triggers.

### 7.3 Checkpoints

In plain words: today a node that starts rebuilds the chain's State by re-executing every block since
genesis, so it needs the code of every version any block ever used. A checkpoint is a copy of the
complete State at one height, proven by the validator signatures on that height. A node checks the
signatures, loads the copy and re-executes only the blocks after it. Once every node starts from a
checkpoint later than the last block that used an old version, nobody needs that version's code.

- **What is certified.** A checkpoint at height `h` is the published State `P_h`, after block `h`'s
  apply-time writes, authenticated by block `h + 1`'s certified parent root. Block `h`'s own
  certificate covers its execution State `X_h`, which those writes still change (`sumeragi.md`
  Appendix E, E51). Authority comes from consensus certificates carrying exactly `q = n − f` votes,
  never from whoever exported the bytes, so any validator or archive may produce them. A node
  verifies the certificate chain from genesis to `h + 1` (committee handoffs and CommitQCs) without
  re-executing, checks `P_h` against the complete-State root (5.1), then re-executes every later
  block.
- **Startup floor.** The oldest checkpoint the current software promises to load. It is certified
  policy in committed State, it only moves forward, and a downloaded snapshot cannot declare its own
  acceptance.
- **Policy.** Recommended committed defaults:

  | Policy | Taira | Minamoto |
  | --- | --- | --- |
  | Production cadence | Every 15 committed minutes | Every committed day |
  | Minimum retained checkpoints | Every one from the last 24 hours, then one per day back to the floor | Every one back to the floor |
  | Oldest-start recovery window | At least 7 days | At least 30 days |
  | Notice before raising the startup floor | 24 hours | 7 days |

- **Boundary authority.** The executing root must select keyed State to ratify an adoption
  anchor or raise a startup floor. A World-only store needs replay from genesis and cannot
  honor the resulting code retirement, even if every validator signs the boundary.
- **Advancing the floor.** The new floor checkpoint is at least the recovery window old when the
  change takes effect; at least `q` validators have restored from it and caught up; three
  independent custodians hold the checkpoint and every later block; and the outgoing code's release
  and evidence are archived. Parliament authorizes this maintenance policy once, and routine
  advancement runs within that mandate. Missing data blocks advancement, and with it code deletion.
- Retention counts are minimums, not eviction caps: the current floor, a proposed floor and their
  later blocks are pinned. An idle chain keeps its latest eligible checkpoint; no empty block is
  produced to make one.

### 7.4 Deleting old code

A definition's code is deleted from the source in the next release once all of these hold:

1. governance has disabled it on every root that ever selected it, as shown by an authenticated
   registry of supported roots with certified retirement and floor receipts; an unreachable
   registered permissioned data space blocks deletion of code it still needs, and an unregistered
   fork imposes nothing;
2. no live obligation's completion closure needs it;
3. every such root's startup floor is above its last use;
4. nothing still live needs it. Stored-value codecs, checkpoint readers, proof verifiers and the
   certificate verification from genesis to the floor stay live after the instruction handlers they
   served are deleted.

Every deletion release is tested by starting from the oldest accepted checkpoint, not only the
newest. Descriptors and retirement records outlive the code. Bringing deleted functionality back
means publishing it again, shipping release support where needed, qualifying and activating it; it
is never a flag.

Deletion is a source change, not a chain transition. Blocks below the checkpoint stay verifiable by
their certificates. Re-executing them needs the archived release that produced them, built from its
recorded revision, as "Obsolete histories" in `first_release_history_cutover.md` already requires:
the archive keeps evidence and releases, and the source tree keeps only live code. A private copy of
an old helper (3.1) is deleted with the last definition that used it.

## 8. Applications

### 8.1 Interfaces and calls

- An interface's behavioural contract is part of its identity. Rebinding is allowed only within it;
  anything else is a new interface.
- A transaction without an expectation follows the current bindings and is promised only the
  interface's contract.
- A transaction may sign an expectation over the resolved closure of what it uses: the bound
  implementations, the interfaces they call transitively, and the host and services profiles.
  Dispatch enforces it at every dynamic call. A mismatch rejects with a stable code; an expectation
  never selects old semantics.

### 8.2 Deferred consent

Multisig proposals keep their instruction bytes and hash and execute through the current executor
(`smartcontracts/isi/multisig.rs`); trigger actions keep their executable, authority and firing
policy (`trigger/model.rs`). Both capture an expectation by default, or opt in explicitly to
following current bindings. If the resolved closure changed, the proposal needs renewed approval and
the trigger is suspended. Multisig consent is never silently reinterpreted.

### 8.3 Interfaces apps read

- **Discovery.** Torii exposes the root's selection at a specified certified height: definitions,
  bindings, restrictions, schedules, deletion eligibility and each definition's descriptor.
- **Events** travel in stable, length-framed envelopes carrying their event definition. Clients
  keep unfamiliar payloads instead of failing the stream.
- **IVM contracts** keep their `expected_code_hash` pins and durable storage at their immutable
  address (`transaction/executable.rs`, `smartcontracts/ivm/host.rs`), and record the interfaces
  and host profile they were built against. Admission checks that those are active; execution fails
  cleanly if one is restricted.
- **Results.** Certified results bind World roots, ordered events and executed block bytes, so
  rejection bytes are protocol material (`sumeragi_finality/commitment.rs`,
  `transaction/error.rs`). New outcomes use stable codes with canonical parameters; human
  diagnostics stay outside commitments.
- **Metering and fees.** Instruction-specific metering belongs to implementations; the total budget,
  fee conversion and charging order belong to the services profile. Queries inside execution need
  historical semantics; external Torii APIs need versioned responses and explicit height selection.

A breaking change is a changed payload interpretation, permission meaning, event meaning, committed
rejection bytes, syscall behaviour, storage interpretation or metering class outside an interface's
contract. It ships as a new definition with coexistence or a migration, and notice.

### 8.4 What clients are promised

Clients that conform to the foundation keep working against active interfaces; retired
functionality is retired, not executed forever. Recommended committed defaults:

| Promise | Taira | Minamoto |
| --- | --- | --- |
| Current and preceding SDK release lines supported after a replacement | 30 days | 180 days |
| Minimum interface deprecation before disable | 7 days | 30 days |

- An interface may declare a longer window. Deprecation is never shorter than the ordinary-disable
  notice of section 6.
- While an interface is active, its signing bytes, schemas and behavioural contract are preserved,
  and so are contract code-hash pins and signed limits.
- An unknown event stays consumable as a raw envelope carrying its definition ID, height and
  selection identity; indexers neither lose it nor stop the stream.
- Deprecation, earliest disable, approved schedule, emergency scope and replacement guidance are
  published through certified discovery and lifecycle events, and the restriction itself is emitted
  at enactment. Emergency containment may override the deprecation notice, and its announcement says
  so at once.
- A disabled call returns a stable structured error. A request for history outside a server's
  retained coverage returns an explicit boundary or archive response.

## 9. Rolling operations

1. CI replays every retained history above the startup floor, and the conformance corpus of
   every active definition. Captures are never regenerated to make a candidate pass.
2. `iroha3d --check-replay` replays an immutable copy of a live store with the candidate, built on
   `NativeReplaySeed`/`IsolatedNativeReplay` (`sumeragi/node/replay.rs`). It reports the first
   differing commitment component and distinguishes missing historical bodies from divergence.
3. Validators are replaced one at a time: stop, `--check-storage` (every retained block decodes),
   `--check-replay` (the newest snapshot below the tip restores and every later block reproduces
   its certified result), swap, start, certified catch-up.
   Before each stop, the tooling checks that the remaining responsive validators still form a
   quorum with margin; it pauses on degradation, because an already exhausted fault budget plus one
   restart halts the chain.
4. Attestations are collected from every validator, then the change set activates (section 6).

Taira tooling runs this sequence per validator, with `--check-storage` and `--check-replay`
available offline through the Taira launcher (`irohad/src/taira_runtime_signer.rs`), which reads
no runtime-signer descriptor for them, and a rollback before activation that is a binary swap.
This is S1-B of `network_deployment.md`.

## 10. On-chain business logic

Ordinary IVM contracts already execute State transitions: the deployed-contract path authenticates
code and ABI, authorizes the entrypoint, runs `CoreHost`, and applies queued instructions, emissions
and durable storage effects transactionally (`executor.rs`, `smartcontracts/ivm/host.rs`
`HostExecutionArtifacts`). A business feature that fits a versioned Kotodama contract entrypoint
ships today without a node release, provided the installed host has the operations it needs.

An instruction definition implemented in IVM bytecode goes further: its interface, storage, events
and permissions are generic-carrier definitions (3.1), and it runs through the same execution and
effects contract as native code (5.3). Publishing it needs no node release as long as the installed
release supports every schema form, VM operation, host function and service it depends on.

The existing `SMARTCONTRACT_EXECUTE_INSTRUCTION` syscall is not that gateway; it accepts only
narrowly tagged operations. The current executor is not a coexistence mechanism either: its
validation runs on `DefaultHost` and returns a verdict (`run_executor_validation`), and installing
its data model removes undeclared permissions (`WorldTransaction::apply_executor_data_model`).

"Real time" means a governance transaction publishes and activates the bytecode. New cryptography,
host functions, VM behaviour or commitment semantics still need a node release. IVM is preferred for
business operations that installed primitives can express; native code remains for the kernel,
cryptography and performance-sensitive operations.

## 11. Several runtimes on one network

- **Per root.** The global chain and each independently rooted data space have their own selection
  and schedule. They interact through authenticated cross-root protocols such as AMX
  (`sumeragi.md` §11), whose formats are definitions on both sides and whose obligations every
  change set preserves.
- **Data spaces inside a root** share the root's selection and may only restrict. Different
  implementations on shared State would first need a root-committed
  `(data space, interface) → implementation` map, enforced storage capabilities, authenticated
  context transitions at every nested call, root-owned services for shared accounts, assets, fees and
  authorization, deterministic trigger behaviour and atomic cross-space effects. Global assets
  resolve to global balances regardless of the ambient data space (`state.rs`), fee execution
  switches to `UNIVERSAL` (`executor.rs`) and globally authorized data triggers exist
  (`smartcontracts/isi/triggers/mod.rs`), so storage namespacing alone does not provide that
  boundary.
- **Lanes** certify batches and never execute them (`sumeragi_lanes.md` §0); a lane has no runtime.

## 12. Policy

`AGENTS.md` keeps its first-release rule and gains the rule for networks running this design:

> This is the first release: remove retired layouts, aliases, shims, fallback decoders and parallel
> legacy implementations, and delete old code. The live-upgrade foundation carries no compatibility
> path forward: a running network adopts it once at a governed checkpoint that becomes its trust
> anchor, and every bridge or import used up to and including that adoption is deleted afterwards.
> A network running the foundation changes only through governed definitions: a change
> publishes new immutable definitions and moves an execution root to a new selection. A definition's
> canonical encoding and semantics never change while any selection contains it. Governance
> restricts and retires definitions without stranding obligations or reinterpreting history, and a
> retired definition's code is deleted once no obligation needs it and the checkpoint startup floor
> is above its last use. Dispatch uses authenticated chain context and explicit
> identities; heuristic fallback decoders, ambiguous aliases and node-local protocol toggles are
> prohibited. State migrations are explicit, deterministic, bounded and certified. A genesis reset is
> not an upgrade mechanism.

`first_release_history_cutover.md` keeps "no version dispatch, no second decoder" for everything
outside the definition graph, states that dispatch through an authenticated selection is the
upgrade mechanism rather than compatibility, and replaces its `fresh_genesis` classification of
additive instruction, event and State changes with change sets. The `AGENTS.md` ABI paragraph that
lets data model and APIs "change freely" applies to code no live selection contains. "Every Iroha
build ships every syscall" forbids build-dependent omission; the selection decides which host
profile a contract may use. The history guard separates deleted execution code from verification
functionality that stays live (7.4).

## 13. Adopting a running network

A running network adopts the foundation once, at a checkpoint of its own chain that becomes its
trust anchor. The network's authorization specifies what crosses that boundary. Taira preserved
accounts, assets, contracts and block history at adoption. Keep the original
network ID, genesis and complete ledger for updates. A separate Taira network
may start from a [full-state signed genesis](account_id_commitment.md#92-owner-decision-and-taira)
only after independent verification of continuity and authorization. Retain
the original ledger under its original identity. A new network cannot
authorize a protocol change on either root.
The current live selection stays immutable. Each incompatible definition
requires a governed successor and each affected obligation requires a verified
migration. A passing archive audit by itself grants no authority to install a
candidate snapshot or change the voting suite.

Minamoto has not adopted. The owner's decision of 2026-12-13 limits its one-time import to
[XOR balances and claimability](account_id_commitment.md#93-minamoto). Minamoto keeps its chain
and certified history. Prove the predecessor World at checkpoint `H`, the selected XOR definition, every
holding and the independent supply. Verify the commitment mapping and controller access,
including derived custody and escrow release conditions. Reconcile every holder, scope and
quantity and the total supply exactly. Any missing or extra row, rounding or loss of access
blocks adoption.

Verify SORA 2 burns and reconcile applied mints and service reservations. Preserve unpaid
claims, review cases and all payment exclusions without issuing duplicate XOR. Governance
must bind these checks and the imported State root to the same anchor. Each validator verifies
the evidence and independent read-back before attesting. Unrelated predecessor stores are
outside the import. A reset or silent loss of obligations is prohibited. Delete the one-time
import and predecessor decoder after adoption.

Taira adopted the foundation at its upgrade checkpoint `H` with iroha a660d601da. That release's one-time import
read the predecessor's (iroha f31b64d8c5) State at `H` and proved the World against block `H`'s
certified World root under the predecessor's root rule. It mapped every predecessor field onto a
storage definition of the baseline catalog and founded the runtime definitions and selection on the
baseline. Node configuration (`snapshot.upgrade_checkpoint`) alone authorized it. No governance
record did, and no validator attested the result.

What persists is the checkpoint:

1. **History boundary.** Blocks at or below `H` are the predecessor's history. A foundation release
   never re-executes or replays them. A node restores a snapshot of its own above `H` and executes
   forward, `--check-replay` refuses to start below `H`, and only the archived predecessor releases
   verify the blocks up to `H`, as "Obsolete histories" requires. The configuration names `H` and
   its block hash, and Kura refuses a store whose block at `H` has another hash.
2. **Anchor.** The adoption record (`AdoptionRecordV1`) is the network's trust anchor. It names the
   network, `H` and its block hash, the predecessor's World root, the root of the imported State,
   the committee, the foundation's selection and the authorizing governance record, which is
   zero only for the original `TAIRA_NETWORK_ID_V1`. The root ratifies it once, in the
   kernel's own storage, with the statement of every validator: each derives the record from
   its own store and signs only after checking it against its own certified history, and those
   statements are the authority, so any account relays them
   ([as built](runtime_upgrades.md#checkpoint-records)). Ratification requires the lifecycle
   State and a keyed commitment at execution. A fresh genesis needs no adoption anchor. New nodes can
   then start from the anchor or a later checkpoint and verify forward instead of trusting
   configuration, once a store records its boundary durably and a checkpoint can be transferred
   (section 14, step 5). The startup re-validation of Taira's signed genesis policy stays until
   the validity inputs a node takes from its configuration are committed State: it is their only
   guard.
3. **Deleted.** The import, its predecessor types and the predecessor's root rule (World-only
   coverage with a schema digest over every compiled field) are deleted. No later release carries
   pre-foundation code.

Taira takes the keyed State transition of section 5.1 from the selection its certified Time and
Ironwood activation left. No account there can propose a change set, so each of the two change sets
is scheduled by its own four-validator certificate under the owner's authorization, in place of
Parliament's approval and nothing else. Attestation by every validator and activation at a block
start are the ordinary ones (`specs/runtime/taira_keyed_state_v1.md`).

## 14. Implementation order

Each step is permanent and closes with its gate (section 15). Taira's adoption is a readiness gate,
not a date: it happens once everything its first selection needs is implemented and qualified.

1. **Policy, evidence and contracts.** `AGENTS.md`, `first_release_history_cutover.md`,
   `runtime_upgrades.md` and the §16 amendment (done). The definition contracts as code in
   `iroha_data_model::runtime::definition`: every descriptor kind, content-addressed identities, the
   bounded carrier-schema language, root selections and their closure check, with pinned identity
   vectors (`crates/iroha_data_model/tests/runtime_definition.rs`). Still to specify: the execution
   and effects contract (5.3), obligations (7.2) and emergency containment (7.1) as types.
2. **Complete State and execution foundation.** The governed transition from the baseline
   World commitment to complete keyed State, historical schema selection with separate parent and successor contexts, the definition catalog with today's
   engine as one baseline bundle (its interfaces and storage enumerated one by one, its handlers and
   shared services one conservative implementation set with superset dependencies), root selection
   in State, stable envelopes and selection-aware dispatch with native cross-instruction calls
   included, storage capabilities, generic carriers, snapshots through the selection, and staging.
   Pre-foundation compatibility code is deleted. The guard inventories
   definitions, descriptors and reference closures, and the pinned history
   (`sumeragi/node/tests/history_cutover_tests.rs`, today genesis plus two `Log` blocks), whose
   original signed frames, state root and execution tip remain fixed. Additional captured histories
   must cover successes, rejections, permissions, triggers, contract emissions and populated State;
   they do not replace the original replay regression. Done: historical schema selection, the
   catalog with its frozen baseline and release additions after it (each its own native
   implementation, interfaces and storage, activated by a change set the catalog drafts), dispatch
   to the implementation the selection binds, storage installation (tables empty, cells at their
   published initial bytes), and stable envelopes: a wire ID a release does not register decodes
   to an opaque envelope that re-encodes byte for byte, and execution stops at the first unbound
   or opaque envelope with `definition_inactive` or `malformed_payload` before any type-dependent
   check; and snapshots through the selection: the writer leaves out each top-level World member
   whose storage the selection does not install and each member of a nested owner whose storage
   it does not install, and a restore reads it as its empty default. The keyed transition
   preserves the pinned predecessor root and imports the registered State owners. Work remains
   on governing changes to node-supplied semantic policy and authenticated accelerated restore.
   The sealed one-source/one-successor migration adapter implements distinct point-read/scan,
   successor-write and source-drain capabilities; same-candidate qualification, additional
   migration shapes and broader instruction storage capabilities remain open. Generic carrier
   execution and staging are implemented as a dormant profile whose support and activation remain
   refused pending qualification.
3. **Transition and lifecycle engine.** Change sets, all-`n` attestation of resolved selections,
   committed notice and provenance policy, scheduling, the unsupported-node stop, handshake
   profiles, restrictions, completion capabilities, the deferred-kind rules for every obligation the
   adopted State carries (triggers, multisig, AMX), expectations and deferred consent, stable
   rejection codes and event envelopes. Done for the universal root: change sets with proposal
   through Parliament, the committed notice and provenance policies, all-`n` attestation that
   names its validator, is retained across committee changes for continuing members and is
   signed by each node for its own release, a bounded support window, activation and lapse
   at block start, the unsupported-node stop with a reason naming the selection, stable rejection
   codes and lifecycle events, handshake host profiles, and native escrow obligations, whose
   continuations and completions run through admission closure and completion-only and which no
  activation strands. Deferred consent (8.2) is selected through the independent
  `iroha.runtime.deferred_consent.v1` addition: new native implementations and services capture
  multisig occurrences and trigger incarnations, check approval and execution, suspend restricted
  triggers, and support explicit current-binding consent at registration. Activation drains earlier
  deferred work; the frozen baseline remains unchanged. Native escrow activation also preserves its original completion closure instead of
   treating any active replacement as settlement authority. AMX participations are obligations
   too: an undecided global transaction and an unsettled participant escrow keep completing
   through admission closure and completion-only, and no activation strands them. The kernel
   registers obligations: an account, or the account that controls a contract's lifecycle,
   commits the exact instructions that complete an obligation with their captured closure;
   restrictions short of disabling do not stop those instructions. Registered completions execute
   their captured bindings beside replacements through a scoped context, while the committed
   selection and undo remain intact. Required definitions and storage remain retained; changing
   root-wide kernel, commitment or services profiles still requires draining. A migration's cursor is the kernel's own obligation,
   and the emergency panel suspends a running migration by closing its admission. The lifecycle
   State is compiled over the baseline, Time, Ironwood and Ironwood-with-Time families.
   The catalog also indexes their exact lifecycle and contract bridge replacements under
   the Parliament and C10 service compositions.
   The independent native escrow capture service now prepares a custody-bound original closure
   before funding, retains it beside the frozen escrow row, and runs direct continuations and
   completions under that context with their original step. Its activation drains earlier custody;
   internal orderbook batches still pin their predecessor graph. The current candidate must qualify
   the funded, nested-authority and transition regressions. The independent native AMX capture
   service binds undecided global transactions and verified participant Yes custody to their
   immutable openings and original completion graphs. Shared tracker operations require cohort
   agreement; automatic expiry checks every due capture before writing witnesses. Activation
   drains earlier AMX work, and restore refuses missing or substituted custody. Native AMX invokes
   no IVM code and retains no unrelated host profile. Its signed-root, resource-refusal and
   transition regressions still require current-candidate qualification. The separately selected
   `iroha.runtime.contract_lifecycle.v1` addition provides authenticated contract registration and
   completion under the named ABI V1 profile `iroha.ivm.runtime_lifecycle.v1`; it requires the
   lifecycle registry and retains ordinary admission for new captures. Its integrated execution,
   cache, compiler and deployment tests still need current-candidate qualification. The independent
   native game capture service now locks a source intent, reserves destination capacity against its
   certified proof, and retains both roots' original completion graphs through export and import.
   Only the certified import acknowledgement releases an exported source capture. Certified
   pre-export cancellation releases the original reservation; permanent identities and tombstones
   prevent replay. Its two-root, substitution, restriction, resource-refusal and restore regressions
   require current-candidate qualification. The independent `iroha.runtime.child_admin.v1`
   corridor implements explicit threshold administration founded only by the original signed
   child genesis, with action certificates and all-validator release support. Same-candidate and
   real-network qualification remain open; existing children receive no inferred authority or live
   initializer. Still open: narrower authenticated dynamic-call manifests.
4. **Governance.** Qualify Parliament's committed governance-clock and anonymous-ballot
   integration. The dormant family implements a distinct original-signed runtime creator,
   frozen admission metadata, exact retry content and runtime-only G3 certificate/head-checked
   effect preparation with atomic refusal handling. Native block outputs remain closed. The
   distinct G3 result owner is implemented: a root selects it only through an exact services
   profile naming `parliament_runtime_enactment_result_v1` with its reference closure, and it
   admits each complete receipt into a bounded per-block custody (16 receipts) before it applies
   the prepared effect. It publishes each receipt as committed World State: the receipt is
   written to `world.parliament_anonymous_runtime_enactments` (a table of the family's addition)
   in the effect's own transaction, so the certified World state root of `R` binds receipt,
   effect and terminal status together, and the block start seals the admitted receipts against
   those rows; the native output graph stays closed. Restore requires exactly one receipt per
   executed attempt. The anonymous Parliament addition composes the result service and
   installs all five tables. Selection alone grants no proposal authority. A production
   purpose requires qualified ballot authority or the exact retained and activated
   [network bootstrap](runtime/taira_parliament_bootstrap_v1.md). The latter names a proposer
   for runtime attempts only. Parliament still decides the proposal and every validator
   must attest the resulting schedule. General ballot qualification remains `None`.
   Candidate certificates never enact. Real-peer qualification and other proposal effects
   remain open. The panel's containment is implemented
   (`runtime_emergency_panel_v1`, `ContainRuntimeV1`, renewal and expiry), with its bound
   ratification case: governance proposals and approvals that address a contained definition
   record review progress, a renewal needs it, and the containment resolves once change sets take
   over every restriction it held. `SetParameter` validates the canonical lifecycle policy, including
   its millisecond and body-sizing bounds. Same-candidate validation and live runtime use still
   depend on the governance-clock/anonymous-ballot qualification in
   `parliament_ballot_implementation_goals.md` E2; node-configured block counts cannot substitute
   for its committed millisecond windows.
5. **Checkpoints, anchor and deletion.** Checkpoint export and certificate-chain bootstrap, the
   startup floor and its advancement, the deletion rule and its guard, Taira's trust anchor in
   committed State (section 13), and a rehearsal that physically deletes retired code and then
   starts a node from the oldest accepted checkpoint. Done: the adoption import is deleted with
   the predecessor's root rule, before any network used it; the upgrade checkpoint as the history
   boundary that Kura checks against the stored block and below which no snapshot is restored;
   the committed checkpoint policy; the adoption anchor and the startup floor as committed
   records requiring a keyed selection and every validator's statement against its own certified history;
   the boundary they set; checkpoint production at the heights the committed policy names and
   retention of what it keeps, in a checkpoint store beside the rolling snapshots; and the
   operator routes and CLI for anchor statements and relaying every validator's statements.
   The explicit stopped-node `--attest-runtime-floor` command now connects a sealed owner of
   exact-checkpoint complete-State restore and certified catch-up through signing; combined-candidate
   qualification remains open. The live floor-attestation route continues to refuse artifact-only
   evidence. Retained signed artifacts alone cannot authorize a floor statement.
   Exact finalized-overlay capture now retains the original
   publication through a bounded nonblocking durability request. Signed private pending artifacts
   must be synced before State visibility; only original visibility or strict post-recovery
   complete-State authentication permits atomic promotion and committed retention. Pending quota is
   two identities, and missing actual H+1 leaves a verified image pending. Kura durably remembers
   the highest authenticated boundary before selecting a restore candidate, independent of adoption
   configuration. Retained checkpoints preserve single-link custody; strict startup discovers
   retained and pending candidates after rolling GC, and signed immutable generations before a
   first rolling pointer exists, under the same floor and complete-State authentication. Synchronous
   certified replay now persists each original cadence overlay before visibility and promotes it
   without retention; repeated startup verifies the same retained original and rebuilds only its
   interrupted staging identity. Rolling writes, orphan reconciliation and retention wait for
   successful startup. Writer resource failures move once with their actual cause and original
   release source. Portable export and sparse Kura bootstrap now carry original certified prefix
   rows, exact parent DA bundles, full genesis and actual H+1; restored complete State authenticates
   against H+1 before native replay. Omitted bodies remain unavailable to native receipt queries.
   The selected retirement service now records conservative published-definition history and
   last-required heights, emits native ordinary-write receipts after governance disables an
   implementation and the effective floor passes its last use, and prevents later reactivation.
   Coverage verification requires exact native receipts from the parent and every registered
   private root; missing child authority or receipts block coverage. This does not authorize
   source removal. Still open: current-candidate replay, staging and pending-spool crash
   qualification; portable transfer, sparse restart and catch-up qualification; peer delivery;
   retirement qualification, code-identity alias/source ownership coverage, same-candidate and
   real-network qualification of child-root administration, and the deletion guard and oldest-floor
   rehearsal.
6. **Operations and clients.** `--check-replay`, per-validator Taira tooling with rolling recovery,
   certified discovery and the client contract (8.4), tested against archived SDK and indexer
   builds. Done: `iroha3d --check-replay`, which replays a copy of a stopped store with the
   candidate from its newest authenticated snapshot (or signed genesis) and names the first
   differing commitment component or the first missing body; and the operator route
   (`POST /v1/runtime/upgrades/draft`, `iroha ops runtime upgrade draft`) that drafts an addition's
   activation from the node's release catalog, and its counterpart for a migration's steps
   (`POST /v1/runtime/migrations/draft`); and the Taira launcher running `--check-replay`
   and `--check-storage` offline, without reading its runtime-signer descriptors. Still open: the
   rest of this step.
7. **Taira** adopted the foundation at its upgrade checkpoint with a660d601da (section 13) before
   the gates of steps 2 to 6 passed. What those steps still lack reaches Taira through later
   releases and, where it changes execution, governed change sets. The keyed commitment reaches
   it through the two certified change sets of `specs/runtime/taira_keyed_state_v1.md`. Then the
   acceptance journey (1.3). The [account ID commitment cutover](account_id_commitment.md#92-owner-decision-and-taira)
   preserves Taira’s original genesis, elections, signatures and complete ledger. Each validator
   verifies the restored obligations and certified history before adoption (section 13).
8. **Later governed upgrades** on the running network, each using only extension contracts that
   already exist: the keyed commitment profile of `sumeragi.md` §16 (G.3), new rebinding
   implementations, specific migrations, the IVM instruction adapter (section 10), and independently
   rooted data spaces with their own selections. A change set that
   asks for anything not yet implemented is rejected.

A root runs a migration and retires drained storage once it has activated the kernel's lifecycle
State; on any other root the successor resolver refuses both, and an already scheduled record
lapses. A cutover lapses until every old row is staged, and a retirement until the old storage is
drained. Retaining or releasing a completion closure by a transition stays refused: the kernel's
registry holds every closure. The deferred-consent addition must account
explicitly for the triggers and pending proposals registered before it activates, which carry no
capture; it never infers earlier consent from the current selection.

Minamoto adopts the foundation only after every gate passes on Taira, and only after the
[account ID commitment](account_id_commitment.md) cutover is verified on Taira. Once
Minamoto's selection contains `AccountId`, its layout cannot change on that network. Publish and
verify the XOR reconciliation, account mapping, custody evidence, verified SORA 2 burn inventory
and payment exclusions. Check version 1 remark resolution, ship version 2 remarks in Polkaswap
and qualify the wallets, SDKs and claim service before adoption. The service must demonstrate
durable reservation and recovery across its issuance pause (`account_id_commitment.md` §9.3).

## 15. Gates, costs and decisions

Gates:

- Every retained history above the startup floor replays byte for byte, and every active
  definition passes its conformance corpus.
- Definitions compiled in but not in the selection change no byte, result or root.
- Cold and incremental roots agree across activation, aborted publication, block replacement and
  restart.
- Four-validator old/new cohorts at 1/3, 2/2 and 3/1 agree before activation; stragglers stop before
  it; restarts around `H` and lane batches certified before `H` but merged after behave as
  specified. Deterministic simulator scenarios and named mutation tests cover each new safety or
  liveness rule.
- For every nesting of unknown and inactive envelopes, every release stops at the same envelope.
- Departed members' attestations count for nothing, continuing members' attestations survive a
  committee change, and interrupted activations are refused or resumed as specified.
- Restriction never strands an obligation: AMX escrow, a migration cursor, a scheduled trigger and a
  multisig proposal each complete, suspend or require renewed approval as specified.
- No implementation touches storage it did not declare, by test-build access tracing kept apart
  from the undo journal (which cannot record reads, `mv/storage.rs`) and by storage capabilities in
  production. The [family write inventory](runtime_baseline_family_writes.tsv) covers the
  listed paths of the three consensus-key instructions. The test executes each boxed
  instruction in a fresh child transaction and counts distinct touched keys before applying
  it. A repeated write counts even when the value is unchanged. Disabling an indexed key
  writes the key alone. A deliberately incomplete reverse index exercises the repair write.
  This evidence cannot establish the read or scan set, exclude unexercised writes or enforce
  the native bundle's declarations. Those remain release gates.
- Existing calls, rejections, contract hashes and event consumption, from older SDK and indexer
  builds too, survive an unrelated addition.
- A node started from a checkpoint reaches the same tip and roots as one that replayed, and a
  tampered checkpoint is refused.
- Retirement rehearsal: a version is restricted, drained, disabled, its code physically deleted, and
  a node then starts from the oldest accepted checkpoint and catches up.
- Emergency rehearsal: containment authorized by the panel takes effect at the next block, expires
  when unratified, and is ratified, renewed or lifted only by approvals that postdate the incident.

Costs:

- One coordinated switch on Taira at the adoption checkpoint: validators stopped at `H` and
  restarted on the foundation release (done with a660d601da).
- Discipline on shared code: a change that alters any active definition's semantics is a new
  definition.
- A broad execution refactor: direct native calls, authorization, fees, hooks, queries and events
  all go through the selection and storage capabilities, and generic schemas and storage must exist
  before publishing bytecode instructions means anything.
- Composition qualification: individually correct definitions can break shared monetary or
  authorization invariants together. Attestations bind the tested composition; they do not prove it
  correct.
- All-`n` attestation lets one validator delay an activation.
- Conditional availability: with four validators, one withholding and one restarting leave fewer
  than three, so a rolling upgrade pauses rather than promising zero downtime.
- Complete-State coverage for LtHash, checkpoints and Parliament's Core integration were meant to
  land before Taira's adoption. Taira adopted first, so each now reaches it through a later release
  and, where it changes execution or the commitment, a governed change set.
- Some validity inputs still come from node configuration (`status.md`, ZK delivery task F.4, for
  example the rest of the `[governance]` policy); they move to committed State with the
  foundation. A definition must not add fields to the genesis-signed `execution_policy_hash` or
  `nexus_amx_context_hash`.

Decided by the owner: SORA Parliament governs the universal root, and the admins of a permissioned
data space govern only that data space (section 6). Taira adopts the foundation at a checkpoint
that becomes its trust anchor, keeping balances and history (section 13); it did so with
a660d601da under node configuration, and its anchor is to be ratified by governance. The
first-release rule holds: the import and all pre-foundation code are deleted after adoption, and old
code is deleted rather than kept (7.4). The foundation starts on the LtHash World commitment. Section 5.1 describes
the governed transition to the complete keyed State commitment.

Recommended by review and written in as committed defaults, for the owner to confirm or change: the
emergency panel and its leases (7.1), the notice values (section 6), the checkpoint policy (7.3),
and the client contract (8.4). Every value is a committed parameter, so changing one
later is itself a governed change.

### Native trigger-lifecycle successor

`iroha_core::runtime::catalog::ReleaseCatalog::lifecycle` identifies the successor
services profile and `iroha.trigger-lifecycle.v1` native bundle. They are separate
immutable definitions published after the pinned baseline; founding a World does
not install or select them. The existing governed change-set mechanism publishes
the definitions and selects the successor closure. Its normal notice, committee
support, provenance and closure checks remain mandatory.

The baseline-derived catalog member is only a reference selection.
`runtime::lifecycle_activation::prepare_lifecycle_change_set` derives the actual
successor from the **current committed selection**, preserving installed storage
owners, unrelated services, interfaces and restrictions. The release catalog
compiles lifecycle variants of its known native bundles; arbitrary published
descriptors cannot invent executable support. An Ironwood-style twelve-owner
cutover (including triggers and smart-contract State) therefore survives either
activation order. Composition still requires each feature's native code and
qualification in the same release.

Node-side support attestation additionally checks that the successor's complete
terminal envelope, at the committed maximum Pipeline and Time growth, covers the
entire candidate count allowed by the immutable FASTPQ source and output profiles.
Having room for just one V2 input does not suffice when unchanged candidate
assembly admits more. This support check preserves candidate feasibility across
the activation boundary without changing the predecessor's admission or
activation rules. A release refuses to sign support for an infeasible successor;
the existing all-validator attestation requirement still decides activation.

The selected service emits complete `NetworkWithLifecycle`,
`PipelineWithLifecycle` and `TimeWithLifecycle` rows, including explicit empty
coverage. Block construction freezes this choice from committed State. Historical
baseline selections continue to execute and emit V1 rows. A received output's
variant never selects execution behavior.

The successor reference closure fixes per-root capture to at most 4,096 effects,
4 MiB prepaid codec scratch, depth 128 and 16 MiB per borrowed source frame.
All roots in one block share a nonrefunded allowance of 1 GiB codec byte visits
and 16,777,216 codec operations, using u64 counters. A root may consume only the
remaining block allowance (and no more than the same per-root ceiling). Callback
and transaction rollback do not refund this work. Each depleted-entry sweep permits
16,777,216 visits. Exceeding the block budget deterministically rejects subsequent
business capture while preserving reserved failure-policy evidence.

Inline Instructions, ContractCall and Batch executable digests are derived once
when a LoadedAction is registered or restored. An immutable artifact owner seals
the actual blob hash, deployable-code hash and length at registration/restore;
its private bytes have no mutable access. These derived bindings are excluded
from persisted DTOs, World projections and wire schemas. A restored owner derives
them again from its original bytes. Snapshots check the authoritative artifact
lookup and hash only the mutable Action fields plus the executable digest. Thus
rekeying existing entries and repeated metadata/repetition updates do not stream
large executable bodies. A charged transaction-local sorted tuple index preserves
entry consistency; last-reference removal invalidates it. Failed callback/root
overlays discard their index. There is no per-root executable table or dependence
on allocation addresses, node-local warmth, or CPU timing.
Retained-evidence bytes are bounded by the smaller of the committed row ceiling
and 16 MiB. These are deterministic execution limits, not node configuration.
Exhaustion rejects disposable business output; physical allocation failures remain
local deferrals. A genuine failed callback prepares its retry/exhaustion/quarantine
transaction independently, fits the entire policy trace before applying it, and
preserves that trace when shortening diagnostics. Each internal terminal reservation
includes the maximum one-effect native policy Update (or smaller Remove), with two
fixed-size state commitments and the maximum trigger name. Output limits can shorten
diagnostics but cannot discard policy.

The selected compact service binds every Action field and retry tuple with
`H("iroha:trigger-lifecycle:action:v1\0" || kind || canonical(authority) ||
canonical(filter) || canonical(repeats) || canonical(metadata) ||
canonical(retry_policy) || canonical(retry_tuple) || canonical(executable_digest))`.
The executable digest is `H("iroha:trigger-lifecycle:executable:v1\0" || tag ||
canonical(body))`, with Instructions=0, ContractCall=1, IVM=2, Batch=3. For IVM,
body is the concatenation of canonical original-blob hash, deployable-code hash
and u64 byte length. Kind is Pipeline=0, Time=1, Data=2, ByCall=3. The predecessor's
original full-body invocation preimage is unchanged. The selected native source,
lifecycle journal and Python verifier all use this new service-bound recipe.
No-op native retry clearing adds no effect. The original `NoritoCanonicalV1` carrier holds a canonical Hash
frame (72 bytes) or u8 unavailable-reason frame (41 bytes). The explicit Norito
header schema identifies the layout; the selected service requires compact frames.
No new codec discriminant or covered wire type is introduced.

Deterministic invalid/missing sources carry explicit unavailable-state markers
with no height, action hash or retry identity. This allows operator removal and
depleted-store repairs to publish complete ordered coverage. A policy whose source
exceeds deterministic hashing work also carries an unavailable marker and still
applies. Such a marker never proves an Action or invocation: an invoked unavailable
source deterministically rejects its disposable root. A registry-mismatch repair
requires native depleted-sweep origin. It removes only the desynchronized typed
entry, preserving any authoritative live entry of a different kind, its registry,
generation and permissions. If the registry points to a missing typed row, the
sweep first records its unavailable registry removal and then the stray typed
repair, returning one permission-cleanup ID. Validator continuity likewise
preserves a known live entry of another kind. Same-kind contradictions and repeated repair of the same
typed store remain invalid; the journal never represents a repair as removal of
the live incarnation. Allocation and
linear-custody failures remain local deferrals. The cached-executable/block-work closure has a distinct content identity from
the previous unactivated milestone definitions.

Original allocation custody follows locally produced lifecycle rows into their
immutable block graph through a non-wire field. Complete output-row budgets and
canonical executed-wire admission still apply before StateBlock publication.
The selected successor additionally commits one native-only runtime anchor through
the existing charged ordinary execution-write witness. Its 104-byte value binds
network, height and the selection IDs frozen before execution and after execution.
The fixed binary key cannot be a guest UTF-8 StatePath; cached witness revalidation
checks the actual State selections. The predecessor neither emits the anchor nor
changes its ordinary-witness assembly allocation demand.

The Python scheduled verifier requires a sparse branch for this anchor against the
certified ordinary-write root at registration and every later block through the tip.
It hashes the shared selection and both definition descriptors once and requires
the exact supported selection at both ends of every cut. Complete ordered V2 traces
reconstruct the selected trigger from its authenticated direct Register. No World
snapshot or opaque LtHash remainder is accepted. Each branch contains at most 256
nonempty siblings; a proof window has at most 4,096 cuts and bounded JSON bytes,
nesting, strings and elements. Proof size depends on the window and per-block writes,
not World cardinality. A preactivation registration is explicitly refused when its
window enters V2; V1-only windows retain their existing verification rules.

#### Finality-reader activation prerequisite

Every finality reader that will advance beyond activation MUST be rebuilt with
this successor's data-model validation, even where the wire schema hash
and IVM ABI match. Wire compatibility does not imply
support for selected output semantics. In particular, the predecessor decoder's
`validate_output_merkle_cache` → lifecycle `validate_state` rejects unavailable
Time/Pipeline markers, certain typed-store repairs, and rejection-policy traces
whose source is unavailable. Such readers stop at that certified height; they must
be upgraded, not told to bypass structure or certificate validation. This release
does not make these successor blocks decodable under predecessor rules.

The rebuild inventory includes:

- Validator/archive/recovery binaries (`irohad`, Core, Kura/Kagami), their native
  finality, AMX relayer, fee-evidence, validation-fee, SoraFS and Musubi readers.
- Torii's canonical history, pipeline completion, Explorer, contract-event,
  fee-evidence and validation-fee proof routes, including streamed collections.
- The Rust `iroha` client, CLI, Mochi (`mochi-core`), `iroha_deploy`/hosted
  runtimes and `iroha_contract_deploy`, including finality pages, block summaries
  and selective transaction proofs.
- Python's `iroha_python_rs`, JavaScript's `iroha_js_host`, and
  `connect_norito_bridge` artifacts used by Swift and Kotlin/JNI consumers,
  including committed-transaction inclusion and Kagemusha ledger finality.
- Every external/BOI service, SDK or offline verifier statically linking or
  vendoring those decoders, plus fee, AMX and validation-fee proof consumers that
  authenticate a full certified carrier before extracting their record.

Deployment qualification must inventory these consumers and their rebuilt native
artifacts before governance activates the selection. A matching `/status` wire
hash is insufficient evidence. Kagemusha's ledger envelope and the shared
`SignedBlock::network_output_at`/committed-inclusion joins authenticate the whole
V2 output leaf, not a reconstructed V1 projection. Reader migrations use the
common borrowed Network view only after preserving that commitment.

`trigger_lifecycle_preflight PARAMETERS.json TRIGGERS.json CUTS ORDINARY_WRITES_PER_BLOCK [--chain-discriminant U16] [--rekey-to CANONICAL_ACCOUNT_ID]`
is a read-only developer binary (build with `cargo build -p iroha_core --features dev-tools,json --bin trigger_lifecycle_preflight`) taking Torii-exported Parameters and a complete JSON array
of canonical registered Trigger frames (base64 JSON strings) from one authenticated
committed cut. It requires exact canonical Trigger frame identity through decoding; changed/refused exports
are errors, not silently normalized sources. This cannot detect an upstream
exporter that already changed or omitted an entry. The caller authenticates the
source and completeness.

For Taira pass `--chain-discriminant 369` from the authenticated network
configuration. It scopes address decoding and report rendering to that invocation.
Omitting the option keeps the default I105 network. The tool rejects a destination
from a different network. Use compact canonical JSON for custom parameter payloads.

The underlying `runtime::lifecycle_preflight::lifecycle_preflight` helper reports
per-authority and global source inventories: trigger counts, distinct artifact
bytes and canonical inline executable bytes. These are exact source sizes, not
CPU-work estimates. Without a rekey destination, capture fit is unknown. With an
explicit destination it restores the complete supplied registry once, then invokes
production `replace_account_id` for each Action authority in a fresh disposable
block/root, including foreign filter and metadata references. No root is applied.
Actual byte visits, operations, effects, frame bytes, unavailable states and
failures are reported against the production root/block/effect/frame ceilings.
The private allocation pool is bounded; allocation refusal stays visible.
Reference-only source accounts are not enumerated as Action authorities; the
all-source inventory covers their possible affected entries, without claiming a
work bound from source bytes.

Torii Action exports omit internal Time retry state. Disposable Time entries
therefore receive the maximum structurally admissible retry encoding
`Some { retries_used: u32::MAX, next_retry_at_ms: u64::MAX }`, including entries
whose policy could never produce it. This is a conservative capture envelope for
the supplied destination, not an exact persisted-state replay, arbitrary future
metadata, previous roots' block work, or transaction/gas/fee/full-row admission.
Immutable bindings are prepared before capture, as at registration/restore;
large old executable bodies are not rehashed during the measured rekey.

The command also runs the same `lifecycle_output_support` check used by node
attestation, reports the twenty largest canonical Action frames, and estimates
sparse-witness JSON for up to 4,096 consecutive cuts from per-block write
cardinality. It reports the 256-sibling worst case and SDK's 32 MiB cap. These
witness estimates and capture measurements grant no activation authority.

Four-peer activation qualification, certified restart and rollout remain required;
catalog support and a read-only preflight do not activate a root.


The read-only `GET /v1/triggers/lifecycle-witness?start_height=H&end_height=T`
returns the SDK's compact witness from original certified native-write archives.
It requires the same currently committed selection at every cut, preserves query
admission and bounds the response at 4,096 cuts / 32 MiB. It cannot reconstruct an
absent archive, manufacture an anchor or authorize registration. The SDK checks
every branch against its independently authenticated certified result.

**BOI registration policy:** LOCK-03 and FUT-01/02/03 must register their Time
triggers only after lifecycle activation has committed. A trigger registered under
the predecessor remains executable, but the SDK explicitly refuses a proof window
that starts with V1 registration and later enters V2. It does not infer an old
Action from current State. Existing such triggers must finish under their original
verification conditions or be removed and freshly registered through real signed
transactions after activation; callers must not reinterpret their old receipts.

#### Committed lifecycle activation readiness

Lifecycle selection changes through an approved change set after its frozen
notice elapses. Activation requires authenticated support from every validator
on the committee at the actual activation height inside the committed window.
Node files and environment variables cannot select protocol activation. The
`lifecycle_trace` configuration table is rejected. Readiness neither schedules nor
applies a transition.

`GET /v1/triggers/lifecycle-activation` is read-only and returns exactly
`network_id`, nullable `v2_activation_height`, `committed_height`, `active`, and
`consensus_config_fingerprint`. All values derive from one acquired committed
State view. The runtime's activated change-set lineage must reach its founded
selection, with original identities and network intact. Each activation height `h`
must lie in its frozen window. Lineage follows `(h, H, id)` order, preserving the
scheduled order for changes activated together. Pending, lapsed and cancelled
proposals never supply an activation boundary. Missing or inconsistent provenance
refuses the response.

The nullable height identifies the governed activation that began the currently
active uninterrupted lifecycle interval. It is absent until activation commits.
The rollout fingerprint binds the original signed-genesis configuration,
current selected runtime identity, and original activation change-set identity
and height. Ordinary committed tip advancement leaves it unchanged. It is
separate from the native `/status` signed-genesis fingerprint; no covered
status/wire type or IVM ABI changes.

Rebuild every finality reader and run the read-only capacity preflight against
authenticated committed Parameters and the complete trigger export before
proposing activation. After genuine governance and activation commit, run
`python3 scripts/check_lifecycle_roll.py --height H TORII_ROOT_1 ... TORII_ROOT_N`
for every validator. It requires the same network, boundary and fingerprint,
and every seat must have committed that active boundary. Register the BOI Time
triggers only after this check and retain the exact original policy response
alongside their registration and certified witnesses. Restart and replay derive
the selection and boundary from original committed history.

The Python SDK's optional `lifecycle_activation_policy_json` accepts that exact
bounded endpoint object. The BOI app supplies it and pins network, height and
fingerprint before registration, refusing drift before signing or observation.
The SDK independently checks every certified row: V2 below H and V1-only at or
above H refuse, and an explicit null H refuses V2. Endpoint metadata is a
readiness constraint, not finality authority; service closure, selected runtime,
proof continuity, selected trigger and outcome checks remain mandatory.

Binding-governance qualification must follow the current anonymous-ballot
[owner decision](parliament_private_ballot_design.md). The retired timed-OVN/TLE
corridor cannot be revived as a fallback to activate this runtime. Component
change-set tests establish admission and activation behavior only; they do not
establish a qualified live Parliament ballot or all-seat rollout.
