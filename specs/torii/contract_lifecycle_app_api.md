# Torii Contract Lifecycle App API (TORII-APP-4)

Status: Completed 2026-04-04 · refreshed 2026-08-29
Owners: Torii Platform, Smart Contract WG  
Roadmap reference: TORII-APP-4 — Contract lifecycle app endpoints

This note captures the current public contract lifecycle surfaces exposed by
Torii when the `app_api` feature is enabled.

## Overview

- Handlers live in `crates/iroha_torii/src/routing.rs` and are registered
  through `Torii::add_contracts_and_vk_routes`.
- Requests are decoded with `NoritoJson<T>`, so callers may use either
  `application/json` or `application/x-norito`. Responses follow the negotiated
  `Accept` format.
- Contract deployment is client-signed. Torii never accepts a deployment
  private key or exposes a deployment-receipt API; clients submit verified
  upload, manifest-registration, and `CommitContractDeployment` instructions
  through the standard transaction pipeline.
- Runtime calls no longer resend full bytecode or manifests. Torii now builds
  `Executable::ContractCall(ContractInvocation)`, converts boundary JSON into
  one bounded, schema-hashed canonical Norito argument record before signing,
  and signs the exact live `expected_code_hash` into the invocation. Validators
  reject the call if governance rebinds the address before execution, so an
  in-flight signature cannot authorize different code. Transaction metadata
  mirrors the canonical `contract_code_hash` for unsigned-payload inspection; the
  invocation field is the consensus authority. Validators never interpret JSON
  as contract argument transport.
- Contract-call and contract-view target selectors require exactly one of
  `contract_address` or `contract_alias`.
- `POST /v1/contracts/call` supports two modes:
  - provide `public_key_hex` + `signature_b64` for detached-submit flows; or
  - provide neither and Torii returns canonical `transaction_payload_b64` plus
    its exact `signing_message_b64` (`HashOf<TransactionPayload>`).
- Multisig contract-call propose/approve endpoints are detached-or-unsigned-draft
  only. Supplying `private_key` fails closed because server-side signing is
  disabled on those routes.
- Historical `/v1/contracts/instance*` server-side-signing routes are no
  longer part of the public lifecycle surface.
- Every deployed address retains a first-release `ContractLifecycleControlV1`
  after deactivation. The record commits immutable deployment origin, current
  and pending owner, revocable Parliament delegation, active code hash,
  compare-and-swap revision, and any bounded emergency hold. The legacy active
  instance index is validated against that record and cannot disagree with it.

## Locally signed deployment

Deployment clients verify the complete self-describing `.to` artifact before
signing anything. They then submit fixed-size upload chunks, finalize the exact
content-addressed artifact, register its locally signed manifest, and finally
submit `CommitContractDeployment`.

The commit instruction carries the expected authority deployment nonce and
expected previous alias target. Consensus checks those values together with the
derived address and registered code before activating the new address and
rotating the alias. The nonce is reserved consensus state and cannot be changed
through generic metadata instructions.

Raw `ActivateContractInstance` can reactivate an existing retained address but
cannot create lifecycle ownership. Raw activation and deactivation both carry
the exact non-zero lifecycle `expected_revision`; stale requests fail closed.
Activation stores the code hash and advances the revision, while deactivation
clears the hash, advances the revision, and retains origin and ownership. Each
lifecycle event carries the complete post-transition record so indexers do not
have to infer ownership from historical operators.

## `GET /v1/gov/contracts/{contract_address}`

Returns the retained lifecycle for a canonical address. `found` means a
lifecycle record exists, not that code is active. A found response always
includes `active`, `contract_subject_account`, `lifecycle`, and
`emergency_hold_active`; inactive contracts omit artifact-only
`code_hash_hex`, `abi_hash_hex`, and `public_entrypoints`. The lifecycle
projection exposes exact origin provenance, current and pending owner,
delegation, active code hash, revision, and the complete retained hold record.

## `POST /v1/contracts/call`

Prepares or submits a `kotoage` call against an active deployed contract.
Before decoding the argument record, the runtime resolves the selected
entrypoint and authorizes its exact permission against an immutable snapshot of
the contract address, code hash, and complete alias binding. Direct execution,
nested calls, raw-IVM and `ContractCall` trigger callbacks, transaction
overlays, and proved overlays use the same pre-decode rule. Overlay application
then revalidates the live permission and binding before every queued effect or
durable-state write, so revocation, deactivation, or rebinding applies no
partial effects.

### Request (`ContractCallDto`)

| Field | Type | Notes |
|-------|------|-------|
| `authority` | `AccountId` | Transaction authority. |
| `public_key_hex` | `Option<String>` | Detached Ed25519 submit path. |
| `signature_b64` | `Option<String>` | Detached Ed25519 signature over `signing_message_b64`. |
| `transaction_payload_b64` | `Option<String>` | Exact prepared payload. Required together with `public_key_hex` and `signature_b64` for detached submission. |
| `contract_address` | `Option<ContractAddress>` | Canonical target address. |
| `contract_alias` | `Option<ContractAlias>` | Stable alias target. |
| `entrypoint` | `String` | Required. Must resolve to a `kotoage` declaration. |
| `payload` | `Option<IrohaJson>` | Optional Norito JSON payload normalized against the manifest schema. |
| `metadata` | `Metadata` | Optional caller metadata covered by the transaction signature. Reserved contract and validation-fee keys are rejected. |
| `creation_time_ms` | `Option<u64>` | Exact caller timestamp when supplied; otherwise Core network time used by admission. Detached submission preserves the prepared timestamp. |
| `transaction_ttl_ms` | `Option<u64>` | Optional positive transaction TTL embedded in the signed payload. |
| `fee_payment` | `FeePaymentIntent` | Required typed payer selection, exact sponsor program/revision when sponsored, charge maxima, and positive gas bound. |

The retired `private_key`, `fee_sponsor`, `gas_asset_id`, and standalone
transaction `gas_limit` fields are rejected. Torii runs the same Core fee quote
used by `POST /v1/fees/quote`, retains the requested payer, exact program
revision, and gas bound, and replaces only the charge maxima before returning
the unsigned payload. Detached clients sign that exact quoted payload.

For a first call, Torii can quote a draft using the verified
`X-Iroha-Public-Key` when the request signer is the single-key transaction
authority and the key binds directly to that account. Drafts requested by
relayers, off-chain signing keys or multisig members require a recorded
authority controller. Request authentication never replaces the transaction
signature.

An omitted creation time uses the same Core network clock as transaction
admission, rather than the server wall clock. An explicit timestamp is never
replaced or clamped. Core still enforces the configured future-drift bound,
signature-bound TTL, and NTS health policy when admitting the signed transaction.

Every public contract-call payload binds `Ordinary` before fee quotation
and signing. Clients validate that exact admission intent along with the
executable, metadata, TTL, and fee intent. Preparation resolves the complete
routing plan and rejects multi-route work before exposing signing bytes. Both
local signing followed by `/transaction` and detached submit through
`/v1/contracts/call` use the same durable single-route admission owner without
rebuilding the signed transaction. Detached submit emits a pending contract
receipt only after `Accepted`; rejection and ambiguous-admission responses retain
the canonical owner's status, headers, and body unchanged. Acceptance alone is
not evidence of successful execution.

Direct settlement accepts either the transaction authority or one exact
sponsor program. Receipt-lane (`lane_relay_burn`) Nexus settlement is
exact-sponsor-only: authority-paid requests are rejected with
`relay_capacity_unavailable` because an authority balance is not an
authenticated receipt source lock.

### Response (`ContractCallResponseDto`)

`ContractCallResponseDto` is a closed object with exactly these
15 required keys: `ok`, `submitted`, `dataspace`, `contract_address`,
`code_hash_hex`, `abi_hash_hex`, `creation_time_ms`, `transaction_ttl_ms`,
`tx_hash_hex`, `pipeline_status`, `entrypoint_hash_hex`,
`transaction_payload_b64`, `signing_message_b64`, `entrypoint`, and
`operation_receipt`. Nullable values use explicit JSON `null`; keys are never
omitted. `transaction_ttl_ms` is null when the request supplies no TTL override.

- Detached submit (`public_key_hex` plus `signature_b64`): `submitted = true`,
  transaction and entrypoint hashes and the queued `pipeline_status` are
  populated; `transaction_payload_b64` and `signing_message_b64` are null.
- Unsigned-draft mode (no signature material): `submitted = false`, and
  `tx_hash_hex`, `entrypoint_hash_hex`, and `pipeline_status` are null.
  `transaction_payload_b64` contains the canonical Norito `TransactionPayload`
  bytes, and `signing_message_b64` contains the exact
  `HashOf<TransactionPayload>` bytes. Torii does not fabricate a signed
  transaction for preparation.

`operation_receipt` is also closed. Its required non-null fields are
`operation_kind`, `status`, `transport`, `dataspace`, and `payload_digest_hex`.
Its ten required nullable fields are `contract_alias`, `contract_address`,
`code_hash_hex`, `abi_hash_hex`, `tx_hash_hex`, `entrypoint`,
`entrypoint_hash_hex`, `gas_limit`, `gas_used`, and `fee_payment`.
Missing and unknown keys are rejected; explicit null does not waive the
caller's exact draft-intent and fee-binding checks.

## `POST /v1/contracts/call/simulate`

Executes a `kotoage` entrypoint locally without queueing a transaction.

- Request type: `ContractCallSimulateDto`.
- Uses the same address-or-alias selector, entrypoint validation, payload
  normalization, and positive `gas_limit` requirement as `POST /v1/contracts/call`.
- Success response (`ContractCallSimulateResponseDto`) includes:
  `ok = true`, `dataspace`, `contract_address`, `code_hash_hex`,
  `abi_hash_hex`, `entrypoint`, `normalized_payload`, `gas_limit`, `gas_used`,
  `queued_instructions`, and optional decoded `result`.
- Failure response uses the same DTO shape with `ok = false`, plus `error` and
  optional `vm_diagnostic`.

## `POST /v1/contracts/view`

Executes a read-only view entrypoint locally.

- Request type: `ContractViewDto`.
- The selector rules are the same as call/simulate: exactly one of
  `contract_address` or `contract_alias`.
- `entrypoint` defaults to `main` but must resolve to a manifest entrypoint of
  kind `View`.
- `gas_limit` must be positive.
- Success returns `ContractViewResponseDto` with `ok`, `dataspace`,
  `contract_address`, `code_hash_hex`, `abi_hash_hex`, `entrypoint`, and
  decoded `result`.
- VM/view failures return HTTP `422 Unprocessable Entity` with
  `ContractViewErrorResponseDto`, including the same target metadata plus
  `error` and optional `vm_diagnostic`.

## `POST /v1/contracts/view/batch`

Executes multiple read-only view entrypoints in one HTTP round-trip.

- Request type: `ContractViewBatchDto`.
- The top-level `authority` supplies the read authority and host context for
  every item in the batch.
- The top-level `gas_limit` is optional and defaults to `1500000`. Every item
  that omits its own `gas_limit` inherits that effective batch default; any
  supplied batch or per-item limit must be positive.
- Each `ContractViewBatchItemDto` follows the same selector rules as
  `ContractViewDto`: exactly one of `contract_address` or `contract_alias`,
  `entrypoint` defaults to `main`, and the selected manifest entrypoint must be
  of kind `View`.
- The response always returns an `items` array with one normalized result per
  request item. Individual failures are reported inline with `ok = false`,
  `error`, and optional `vm_diagnostic`.

## Rollup Endpoints

### `GET /v1/contracts/rollups/swaps/fills`

- Query type: `ContractRollupSwapsFillsParams`.
- Required query: `authority`.
- Optional queries: `limit`, `offset`, `contract_address`, `contract_alias`,
  `scan_limit`, and `count_mode`.
- The route walks the router mirror history, stitches it to indexed swap
  events, and returns trader-facing fill cards plus pagination metadata.
- One request scans at most 5,000 mirror records and 150,000,000 gas of
  contract views, whichever ends first. The candle and account rollups share
  this walk and its limits.
- `count_mode` defaults to `bounded`, the only supported mode. The response
  omits `total` and reports `count_mode: "bounded"`; `has_more` refers only to
  further visible rows in the scanned window, not the complete mirror history.
  `exact` is rejected with `400 unsupported_count_mode`, and unknown values
  with `400 invalid_count_mode`, before contract/history reads.

### `GET /v1/contracts/rollups/swaps/candles`

- Query type: `ContractRollupSwapsCandlesParams`.
- Required query: `authority`.
- Optional queries: `limit`, `offset`, `contract_address`, `contract_alias`,
  `scan_limit`, `bucket_ms`, and `count_mode`.
- The route reuses the fills rollup and buckets the stitched fills into OHLC
  candle windows. Open and close follow oldest-to-newest fill order.
- Count controls follow the fills endpoint: bounded mode only, no exact
  `total`, and `has_more` limited to further buckets in the scanned window.

### `GET /v1/contracts/rollups/trader/activity`

- Query type: `ContractEventGetParams`.
- Optional queries: `limit`, `offset`, `authority`, `contract_address`,
  `contract_alias`, `module`, `event_kind`, `participant`, `asset_id`,
  `provenance`, `since_timestamp_ms`, `until_timestamp_ms`, and `result_ok`.
- The route filters the indexed contract-event stream down to the supported
  trader modules and returns a trader-facing activity feed.

### `GET /v1/contracts/rollups/trader/account`

- Query type: `TraderRollupAccountParams`.
- Required query: `authority`.
- Optional query: `scan_limit`.
- The route combines stitched swap fills, derived swap analytics, and supported
  trader-module activity cards into one account summary payload.

## Multisig Contract Calls

### `POST /v1/contracts/call/multisig/propose`

- Request type: `MultisigContractCallProposeDto`.
- The selector wire shape contains exactly one of `multisig_account_id` or
  `multisig_account_alias`, but this unsigned transaction-draft route accepts
  only the canonical `multisig_account_id`. An alias selector is rejected with
  `403 multisig_alias_signature_required`; body-asserted signer fields do not
  authenticate alias resolution.
- The contract target is selected by exactly one of `contract_address` or
  `contract_alias`.
- `gas_limit` defaults to `1500000` when omitted and must be positive when
  supplied.
- The route validates the signer against the live multisig spec, normalizes the
  contract payload, wraps the call in `MultisigPropose`, and returns
  `MultisigContractCallResponseDto` with `proposal_id`, `instructions_hash`,
  `resolved_multisig_account_id`, and either `tx_hash_hex` or the exact pair
  `transaction_payload_b64` plus `signing_message_b64`. A signed proposal that reaches quorum immediately also
  returns `executed_tx_hash_hex` equal to `tx_hash_hex`, because the proposal,
  approval, and nested call execute atomically in that transaction. It remains
  null when the proposal is only collecting signatures.

### `POST /v1/contracts/call/multisig/approve`

- Request type: `MultisigContractCallApproveDto`.
- Requires exactly one of `proposal_id` or `instructions_hash`.
- The multisig selector rules match the propose route: unsigned draft
  preparation requires the canonical `multisig_account_id`.
- Returns `MultisigContractCallResponseDto`, including
  `executed_tx_hash_hex` when the approval reached quorum and executed the
  proposal immediately.

## Historical Note

The older server-side deployment and activation shortcuts are not part of the
current contract lifecycle. Clients deploy with locally signed native
transactions and use the by-reference call/view routes described above.


## Verified Kotodama source bundles

The SDK-projected `POST /v1/contracts/artifacts/{dataspace_id}/{code_hash}/verified-source/jobs`
accepts `language: "kotodama"`, `source_text`, and an optional `source_name`.
Multifile submissions require `source_name` and may supply:

- `sources`: companion `{source_name, source_text}` files owned by the root.
- `imports`: exact `{alias, package}` bindings for locked dependencies.
- `packages`: `{identity, modules, sources, exports, imports}` records. `modules`
  are explicit library entries; `sources` are companion files; `exports` is the
  exact public function allowlist and requires matching source `export` markers.

Paths are portable `.ko` names relative to each owning source root. Include and
local import paths resolve relative to the referring file and cannot escape
that root. Torii reads no server files and resolves no packages over the network.
The complete supplied inventory is bounded to 512 files, 1 MiB per file, and
16 MiB of UTF-8 text. The compiler canonicalizes paths and ordering and removes
unreachable companion files before persistence. Every explicit package entry
remains in the bundle. A stored record must recompile to the requested code hash,
ABI hash, and compiler fingerprint on every read, including all reached package
companions; changed or missing dependencies fail verification.

`GET /v1/contracts/artifacts/{dataspace_id}/{code_hash}/contract-view` retains the original root in
`rendered_source_text` and its path in `verified_source_ref.source_name`. It adds
`source_files`, `source_imports`, and `source_packages` for a verified bundle,
omitting empty arrays. These fields preserve individual files for reproduction
and editor navigation. Source and job responses carry mandatory `network_id` and `artifact_id`; local
records are keyed by network, full-width dataspace, and code hash. Every read and
submission verifies canonical account authentication and current exact-dataspace
visibility. Private listeners also require the owner token.
The source and job routes remain SDK projections in the
route catalog; they are not OpenAPI projections.
