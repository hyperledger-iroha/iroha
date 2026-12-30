---
title: Contract Deployment (.to) — API & Workflow
---

Status: implemented and exercised by Torii, CLI, and core admission tests (July 2026).

## Overview

- Deploy compiled IVM bytecode (`.to`) through the bounded native upload
  protocol used by Torii and the CLI. `RegisterSmartContractBytes` remains a
  low-level atomic instruction for callers that already operate within a
  bounded transaction envelope.
- Contract `.to` artifacts are self-describing: the required `CNTR` section
  embeds the contract interface ahead of the executable stream, and Torii
  derives the on-chain `ContractManifest` from that section after verification.
- Nodes recompute `code_hash` over the complete deployable `.to` bytes,
  including the execution header, `CNTR`, literals, and code, and recompute the
  canonical ABI hash locally; mismatches reject deterministically.
- Stored artifacts live under the on-chain `contract_manifests` and
  `contract_code` registries. Manifests reference hashes only and remain small;
  code bytes are keyed by `code_hash`.
- Protected namespaces can require an enacted governance proposal before a
  deployment is admitted. The admission path looks up the proposal payload and
  enforces `(contract_address, code_hash, abi_hash)` equality when the
  namespace is protected.

## Contract address identity

Every V1 contract address uses the single lowercase Bech32m HRP `irohac`.
The HRP is presentation only: parsers reject any other HRP, and network
identity is committed inside the digest rather than inferred from a display
prefix. The 29-byte address payload is
`version_u8 || dataspace_id_u64_be || digest[0..20]`, where `version_u8` is
`1` and `digest` is BLAKE3 over this exact preimage:

```text
"iroha:contract-address:v1"
|| network_id_raw_32
|| dataspace_id_u64_be || deploy_nonce_u64_be
|| deployer_canonical_bytes_len_u32_be || deployer_canonical_bytes
```

`network_id_raw_32` is the exact genesis consensus-header hash, without text or
length framing. `CommitContractDeployment` always supplies the authenticated
`NetworkId` from consensus state and recomputes the address before writing any
binding. Client-side derivation APIs therefore require an explicit canonical
`NetworkId`; a human-readable `ChainId` is not accepted as a security-domain
input. The account-address I105 discriminant is used only to decode or render
the deployer literal and is never a contract-identity input. The CLI spelling
is `iroha contract derive-address --network-id <NETWORK_ID> ...`.

## Stored Artifacts & Retention

`ContractArtifactId` contains the full `DataSpaceId` and canonical code hash. All six
artifact lifecycle instructions carry it explicitly; activation derives the same scope
from its contract address. Identical bytes in different dataspaces have independent
registration, manifest provenance, pending uploads, and removal authority.

- `RegisterSmartContractBytes` stores the compiled program under
  `contract_code[ContractArtifactId { dataspace_id, code_hash }]` after verifying the self-describing `CNTR`
  artifact and recomputing its canonical hash. If bytes for that exact dataspace and hash already
  exist they must match exactly; differing bytes raise an invariant violation.
- `RegisterSmartContractCode` inserts a manifest for an exact `ContractArtifactId` only
  after the matching bytecode is already stored. The stored bytes must verify
  as a `CNTR` artifact whose embedded manifest payload matches the submitted
  manifest payload. Repeating the same unsigned payload with another valid
  submitter signature preserves the first stored provenance; changing that
  payload is rejected.
- Code size is capped by the custom parameter `max_contract_code_bytes`
  (default 16 MiB). Override it with a `SetParameter(Custom)` transaction before
  registering larger artifacts.
- Retention is unbounded: manifests and code remain available until explicitly
  removed in a future governance workflow. There is no TTL or automatic GC.

## Native chunk upload lifecycle

User-facing deployment splits every artifact into fixed 65,536-byte chunks.
The consensus API consists of:

- `UploadSmartContractCodeChunk { artifact_id, total_size, chunk_index,
  chunk_count, chunk }`;
- `FinalizeSmartContractCodeUpload { artifact_id, total_size, chunk_count }`; and
- `CancelSmartContractCodeUpload { artifact_id }`.

Pending uploads are owned by `(authority, artifact_id)` and survive ordinary
state snapshots and tiered-state restoration. The descriptor must use the
exact ceiling chunk count for `total_size`; every non-final chunk is exactly
65,536 bytes and the final chunk has the exact remaining length. Checked
integer conversions reject unrepresentable sizes or indices. An authority may
have at most four pending uploads, and the sum of their declared sizes may not
exceed that authority's current `max_contract_code_bytes` cap. A parameter
update that would lower the cap below any authority's pending declared total is
rejected before changing configuration. The configured cap and each declared
artifact are also bounded at 2,147,483,647 bytes so descriptor acceptance is
identical on supported 32-bit and 64-bit peers.

Chunks may arrive out of order. Replaying the same bytes at the same index is
idempotent, while changing a descriptor or replaying an index with different
bytes is rejected. Finalization requires every index, rebuilds bytes in index
order, and rechecks the exact size, domain-separated code hash, IVM/CNTR
artifact, ZK trace-bound ceiling, and current code-size cap. It then registers through
the same atomic helper as `RegisterSmartContractBytes` and removes the pending
upload. A failed finalization keeps all staged chunks so the caller can retry
after correcting the missing prerequisite. `CancelSmartContractCodeUpload` is
owner-scoped, idempotent cleanup.

Safe retry behavior follows directly from those rules: resend any uncertain
chunk unchanged, inspect or wait for committed progress, then retry
finalization. Cancel only when the artifact should be abandoned; another
authority cannot cancel or overwrite the owner's upload. This is a
first-release state format, so nodes do not migrate snapshots containing the
retired IVM state-staging scheme.

## Admission pipeline

- Contract deployment parses the artifact, requires IVM `1.1`, requires the
  embedded `CNTR` section, and verifies the embedded interface against the
  decoded executable stream before any manifest is stored.
- Verification fails closed on malformed sections, duplicate/invalid
  entrypoints, invalid `entry_pc` targets, invalid trigger callbacks, feature
  / ABI mismatches, or unsupported metadata.
- The canonical manifest is built from the verified `CNTR` payload, signed by
  the submitting key, and then stored after the uploaded bytecode has been
  verified and written under the same `code_hash`.
- Transactions targeting protected namespaces must include metadata key
  `gov_contract_address`. The admission path compares the derived dataspace and
  address against enacted `DeployContract` proposals; if no matching proposal
  exists the transaction is rejected with `NotPermitted`.

## Runtime invocation authorization

Every invocation selects one declared entrypoint and requires that
entrypoint's exact typed permission before argument decoding, VM execution, or
proof verification. The authorization context binds the authority, permission,
contract address, code hash, and complete alias record. This rule is identical
for direct `ContractCall`, raw-IVM and `ContractCall` trigger callbacks, nested
contract calls and transaction overlays.

Authorization at dispatch is not a durable-write lease. Before each queued
instruction or state write is applied, the overlay revalidates the permission
and live address/code/alias binding. A revoked permission, deactivated
contract, or changed binding therefore rejects the overlay without applying
the affected effect or write.

Transactions and trigger actions may use `Executable::Batch` to interleave
native ISIs with by-reference `ContractCall` items. The batch is flat and
non-empty. Items execute sequentially against one live transaction view, so a
contract call sees earlier native changes and later native ISIs see the call's
effects. Admission schedules the whole batch as one conservative global
live-state barrier; a failed item, authorization check, or gas check rolls back
the entire batch. Transaction batches containing calls bind one gas limit in
`fee_payment`; all explicit ISI gas and contract-call gas consume that shared
limit, and fees settle once for the transaction. A trigger invocation likewise
executes its complete batch atomically and consumes one shared deterministic
trigger gas budget rather than resetting the cap for each contract-call item.

## Torii endpoints (feature `app_api`)

- Torii does not expose server-side deployment or deployment-receipt routes.
  Clients verify artifacts, sign manifests, and submit native deployment
  instructions locally through the standard transaction pipeline.
- The local submission result uses `DeployContractBundleReceiptDto`, with one
  exact per-contract result in `contracts[]`; it is not a flattened
  single-contract server response.
- `CommitContractDeployment` atomically validates the expected authority nonce,
  derived address, registered artifact, and previous alias target before
  activation and alias rotation. The reserved nonce cannot be written through
  generic account metadata instructions.
- `GET /v1/contracts/artifacts/{dataspace_id}/{code_hash}`
  - Returns `{ network_id, artifact_id, code_hash, abi_hash, manifest: <ContractManifest> }`. The two
    top-level convenience values are raw lowercase hex; `manifest` uses the
    complete canonical Norito JSON representation, including `seiyaku_name`,
    both checksummed `Hash` literals, exact entrypoint argument/return schemas,
    state and error declarations, access metadata, trigger descriptors,
    localization data, and signed provenance when present. Fields are never
    silently truncated. V1 aggregate schemas are one flat preorder tape. A
    `List` node contains only `capacity`; its exact element subtree immediately
    follows it. Missing or trailing nodes and the retired nested `element`
    representation are rejected.
- `GET /v1/contracts/artifacts/{dataspace_id}/{code_hash}/bytes`
  - Returns `{ network_id, artifact_id, code_b64 }` with the stored `.to` image encoded as base64.

Artifact reads require canonical account authentication and a current read grant for the
exact full-width dataspace. Signed private roots also enforce the owner listener token
on every route and reject any foreign dataspace. Responses bind the authenticated
network and exact artifact identity; there is no hash-only route. Verified source
records and job files use the same network/dataspace/hash key. Deployment admission,
fees, permissions, routing, and governance are enforced on the locally signed
native transactions rather than by a separate Torii deployment limiter.

## Governance integration & protected namespaces

The first-release permission state must seed the exact
`CanGrantSmartContractCodeManagement` root in genesis if the network needs
privileged code management. Permission identifiers are matched exactly; old
registrar tokens do not confer either current management capability. Updating
node binaries does not rename persisted permissions or create this root, and
ordinary post-genesis grants cannot create it. Public paid artifact creation
does not require the root, but privileged removal and delegation do. A public
network with a different permission state needs an explicitly approved
operator rollout plan; these tools perform no state migration or network reset.

The shipped Taira source template (`configs/soranexus/taira/genesis.template.json`)
sets `executor: null`, so genesis installs no executor artifact and uses Core's
`Executor::Initial` admission. This source default does not prove the deployed
executor state: a later `Upgrade` can install `Executor::UserProvided`. A
state-preserving rollout must verify that state and retain the exact genesis,
`NetworkId`, address profile, and ledger. If a user-provided executor is present,
qualify its exact artifact against the candidate node's ABI, data model, and
admission rules; install an updated reviewed `.to` artifact when required through
an authority already holding `CanUpgradeExecutor`. That capability cannot be
created by an ordinary post-genesis grant. The native executor path forwards
immutable artifact creation to Core; ordinary developers need neither
executor-upgrade authority nor either global code-management capability.

Qualification must cover retained-state restart and replay across the validator
set, current Torii routes, and fee and alias policy. A passing basic doctor,
including account capabilities and faucet policy, is necessary but does not
qualify deployment end to end. A fresh ordinary account must register and fund,
acquire its namespace through paid `EnsureAlias`, create a verified immutable
artifact, deploy under its own alias scope with quoted fees, observe the exact
transaction as `Applied`, and verify contract readback. Repairing a missing
discovery route alone does not establish those outcomes.

- Set the custom parameter `gov_protected_namespaces` (JSON array of namespace
  strings) with a signed `SetParameter` transaction to enable admission gating.
  `iroha app gov protected set` signs and submits that change, `protected clear`
  empties the list, and `protected get` reads the committed one. Torii's POST
  `/v1/gov/protected-namespaces` only drafts the transaction.
- Registered developers may create immutable verified artifacts without a global
  management grant. Every native upload, finalization, manifest registration, and
  deployment transaction remains subject to signed fee admission. Upload staging
  is account-owned. Identical unsigned manifest content is idempotent across
  valid submitter signatures while retaining the first stored provenance.
- `CanManageSmartContractCode` retains privileged unreferenced-bytecode removal
  and entrypoint delegation controls. Its grant/revoke authority remains
  `CanGrantSmartContractCodeManagement`, which is genesis-rooted. Public creation
  never grants either capability or permits address lifecycle takeover.
  `ActivateContractInstance` and `DeactivateContractInstance` require the current
  account owner and exact lifecycle `expected_revision`; raw activation cannot
  create an address. Acquiring an available owned domain through paid `EnsureAlias`
  derives only its exact management scope for aliases such as
  `coffee::developer.universal`.
- Direct `CommitContractDeployment` creates a revisioned lifecycle owned by its
  submitting account. It rejects every protected namespace, even when the
  submitter holds governance permissions. Protected addresses are created only
  by the certified Parliament deployment effect, which records the proposer as
  provenance and assigns Parliament ownership.
- Account owners may use revision-guarded `SetContractParliamentDelegation`,
  `OfferContractOwnership`, `AcceptContractOwnership`, and
  `CancelContractOwnershipOffer`. Acceptance is a separate transaction, clears
  Parliament delegation, and advances the revision. Certified delegated
  Parliament may activate or deactivate but cannot transfer ownership or alter
  delegation.
- Proposals created with `ProposeDeployContract` (or the Torii
  `/v1/gov/proposals/deploy-contract` endpoint) capture
  `(contract_address, code_hash, abi_hash, abi_version, manifest_provenance)` as
  one typed immutable proposal fingerprint.
- Parliament constructs the certificate automatically after the final required
  body result and Core executes the bound deployment effect at the exact due
  height. Only an `Enacted` exact-match proposal admits the protected deployment;
  clients cannot submit a finalization or enactment instruction.
- Native deployment transactions carry `gov_contract_address=<contract-address>`
  and exact contract attribution. Musubi's service never synthesizes governance
  approval from a list of account identities: bare `gov_manifest_approvers`
  are not authenticated approval evidence. Protected deployments require the
  certified native Parliament workflow described above.

## CLI helpers

- `musubi deploy` owns package deployment through the shared
  `iroha_contract_deploy` service. It verifies immutable `.to` bytes, checks the
  registered authority and exact effective alias permissions, quotes
  every native transaction, and persists the signed sequence in an owner-only
  deployment journal. Upload chunks and finalization precede manifest
  registration and one atomic deployment commit. Recovery polls each previously
  attempted hash without replay; the finalized receipt binds network, artifact,
  ABI, alias/address, global state-resolved `Applied` evidence, and byte-for-byte
  artifact readback. An interrupted attempt remains unresolved until its exact
  hash is recovered; creating another plan is not a recovery action. `--cancel`
  durably abandons only a fully unattempted local plan. It cannot cancel an
  attempted transaction or erase ambiguity. Historical inspection verifies the
  retained signer and network independently of the current reader; resuming
  still requires the original authority. Human output shows the complete network,
  signer, alias, and exact fee review before dispatch, then each numbered submit
  or exact-hash recovery stage, its durable `Applied` height, and final readback.
  Progress uses stderr with the same redaction as final output; JSON mode keeps
  one final document on stdout and leaves stderr empty.
- `iroha contract manifest build --code-file <path> [--signing-key-file <path>]` computes
  `code_hash`/`abi_hash` for compiled `.to`, derives the manifest from the
  embedded `CNTR`, and optionally signs it for inspection, printing JSON or
  writing to `--out`.
- `iroha contract simulate --authority <id> --private-key-file <path> --code-file <path> --gas-limit <u64>`
  runs an offline VM pass and reports ABI/hash metadata plus the queued ISIs
  (counts and instruction ids) without touching the network.
- A signing key reaches these commands, and `iroha contract call --private-key-file <path>`,
  only as a file: an absolute path to a singly linked regular file that the current user owns
  with mode 0600 (on Windows, a protected current-user ACL), holding the canonical private key
  text and at most one final newline. No command accepts a private key as an argument.
- `iroha contract manifest get --code-hash <hex>` fetches the manifest via Torii
  and optionally writes it to disk.
- `iroha contract code get --code-hash <hex> --out <path>` downloads
  the stored `.to` image.
- Governance commands cover the protected-namespace workflow.
  `iroha app gov protected set` and `clear` sign and submit a change of the list,
  and `protected get` reads the committed one. `iroha app gov deploy propose` signs
  and submits a deployment proposal, and `deploy audit` checks stored manifests
  against proposals and stored code. Core owns certificate execution; there is no
  CLI enactment command.

## Testing & coverage

- Unit tests under `crates/iroha_core/tests/contract_code_bytes.rs` cover shape,
  quota, authorization, out-of-order and duplicate handling, missing/corrupt
  chunks, hash/artifact failure retention, direct-registration races,
  cancellation, event emission, cleanup, and cap enforcement. State tests
  cover snapshot and tiered restoration of partial uploads.
- Focused Parliament due-certificate tests validate automatic manifest insertion,
  and `crates/iroha_core/tests/gov_protected_gate.rs` exercises protected-namespace
  admission end-to-end.
- Kura has a two-lane interrupted-`FilesApplied` restart regression for exact
  path rollback and chain preservation. CLI tests cover multi-MiB bounded
  transactions, one-chunk and skip behavior, stable metadata, and ordered emit
  files. Torii tests cover bounded plans, bootstrap, committed progress,
  rejection, timeout retention, registered-code skips, and required receipt
  fields.

Refer to `specs/governance_api.md` for detailed referendum payloads and
ballot workflows.
