---
title: SoraFS Wire Format & Schema Reference
summary: SF-10 implementation status for canonical Norito payloads, fixtures, validators, and remaining release-evidence work.
---

# SoraFS Wire Format & Schema Reference

## Current Status

SF-10 has local schema, fixture, and reference-validation foundations. Canonical
SoraFS payloads live in `crates/sorafs_manifest`, committed fixtures live under
`fixtures/sorafs_manifest/`, and `iroha` plus the reference FFI expose
stable validation outcomes for SDK and release smoke tests. Remaining work is
live release evidence and SDK distribution hygiene, not defining a separate
`sora-proto` codec outside Norito.

## Canonical Modules & Payloads

| Domain | Rust module | Primary payloads |
|--------|-------------|------------------|
| Provider adverts | `provider_advert.rs` | `ProviderAdvertV1`, `ProviderAdvertBodyV1`, `AdvertSignature` |
| Provider admission | `provider_admission.rs` | `ProviderAdmissionProposalV1`, `ProviderAdmissionEnvelopeV1`, renewal and revocation payloads |
| Capacity and replication | `capacity.rs` | `ReplicationOrderV1`, `SignedReplicationOrderV1`, capacity declarations, pricing, disputes, telemetry |
| Orderbook and streaming settlement | `orderbook.rs` | `OrderRequestV1`, `OrderCancelV1`, `TradeEventV1`, `SettlementChannelV1`, `SettlementReceiptV1` |
| PoR / audit | `por.rs` | `PorChallengeV1`, `PorProofV1`, `AuditVerdictV1` |
| PDP | `pdp.rs` | PDP commitment/challenge/proof descriptors and validators |
| PoTR | `potr.rs` | `PotrProbeV1`, `PotrReceiptV1`, `PotrVerdictV1` |
| Repair | `repair.rs` | bounded repair evidence, reports, reference task records, slash proposals, policies, approvals, and publication/audit events; native repair instructions and typed committed events are defined in `iroha_data_model` |
| Reputation | `reputation.rs` | reputation weights, provider inputs, snapshots, events, Merkle proofs |
| Governance DAG | `governance.rs` | `GovernanceLogNodeV1`, payload variants, publisher signatures |
| Reference validation | `reference.rs`, `reference_ffi.rs` | `ValidationOutcomeV1`, byte validators, C ABI facade |

Every payload that crosses a SoraFS boundary must be encoded with Norito. JSON
views are for operator readability and fixtures; they are not alternate wire
formats.

## Implemented Validators

`crates/sorafs_manifest::reference` exposes byte-level validators for:

- provider adverts;
- provider admission envelopes, renewals, and revocations;
- replication orders and signed replication orders;
- orderbook and streaming-settlement payloads;
- PoR challenge/proof pairs;
- PoTR receipts;
- repair payloads;
- fixture-directory bundles, including committed orderbook payload fixtures;
- governance log nodes.

The `reference_ffi` facade returns `ValidationOutcomeV1` Norito JSON buffers for
SDK bindings that need the Rust reference validators without duplicating schema
logic.

## CLI Surface

The `iroha` binary provides the release-facing validator:

```sh
cargo run --locked -p iroha_cli --bin iroha -- app sorafs toolkit validate \
  advert --input fixtures/sorafs_manifest/provider_admission/advert_v1.to --format json

cargo run --locked -p iroha_cli --bin iroha -- app sorafs toolkit validate \
  admission --input fixtures/sorafs_manifest/provider_admission/envelope_v1.to --format json

cargo run --locked -p iroha_cli --bin iroha -- app sorafs toolkit validate \
  order --order fixtures/sorafs_manifest/replication_order/order_v1.to --format json

cargo run --locked -p iroha_cli --bin iroha -- app sorafs toolkit validate \
  orderbook --kind settlement-receipt --input fixtures/sorafs_manifest/orderbook/settlement_receipt_v1.to --format json

cargo run --locked -p iroha_cli --bin iroha -- app sorafs toolkit validate \
  por --challenge fixtures/sorafs_manifest/por/challenge_v1.to \
      --proof fixtures/sorafs_manifest/por/proof_v1.to \
      --format json

cargo run --locked -p iroha_cli --bin iroha -- app sorafs toolkit validate \
  potr --receipt fixtures/sorafs_manifest/potr/receipt_v1.to --format json

cargo run --locked -p iroha_cli --bin iroha -- app sorafs toolkit validate \
  repair --kind task --input fixtures/sorafs_manifest/repair/task_v1.to --format json

cargo run --locked -p iroha_cli --bin iroha -- app sorafs toolkit validate \
  governance --node fixtures/sorafs_manifest/governance/node_v1.to --cid hex:22cc36bfe1ea242afc1680bed4ab5b707e34316cb8c24c3439db7668d968b3a2 --format json

cargo run --locked -p iroha_cli --bin iroha -- app sorafs toolkit validate \
  bundle --bundle fixtures/sorafs_manifest --format json
```

The bundle validator discovers `fixtures/sorafs_manifest/orderbook/*.to`
payloads in addition to the manifest-linked advert, admission, replication,
PoR, PoTR, repair, and governance fixture artifacts.

Signing helpers are available for adverts, replication orders, and governance
nodes:

```sh
cargo run --locked -p iroha_cli --bin iroha -- app sorafs toolkit \
  sign --kind governance \
  --input fixtures/sorafs_manifest/governance/node_v1.to \
  --out artifacts/sorafs/governance/signed_node_v1.to \
  --key <absolute-path-to-ed25519-seed-file> \
  --format json
```

The seed is read only from the file that `--key` names and is never a
command-line argument. `--key` takes an absolute path to a file that only its
owner can read or write (mode 0600) and that holds exactly 64 lowercase hex
digits, without a final newline.

## Fixtures & Active Generators

Committed fixtures live under:

- `fixtures/sorafs_manifest/provider_admission/`
- `fixtures/sorafs_manifest/replication_order/`
- `fixtures/sorafs_manifest/orderbook/`
- `fixtures/sorafs_manifest/por/`
- `fixtures/sorafs_manifest/potr/`
- `fixtures/sorafs_manifest/repair/`
- `fixtures/sorafs_manifest/governance/`
- `fixtures/sorafs_manifest/ci_sample/`

Use the active fixture generators:

```sh
cargo run --locked -p sorafs_car --features manifest,dev-tools --bin provider_admission_fixtures
cargo run --locked -p sorafs_manifest --features dev-tools --bin generate_orderbook_fixtures
cargo run --locked -p sorafs_manifest --features dev-tools --bin generate_por_fixtures -- --write
```

To reproduce the order bytes, follow the [replication order fixture instructions](../fixtures/sorafs_manifest/replication_order/README.md).
When a schema
changes, refresh the relevant fixture directory and run the matching
`iroha` command plus focused crate tests.
Do not document retired generator names as required workflow.

## Cross-Language Contract

- Rust code consumes `sorafs_manifest` payloads directly with
  `norito::{to_bytes, decode_from_bytes}`.
- SDKs should call the reference validator or C ABI facade for schema checks
  rather than reimplementing Norito layout rules.
- Transport should preserve raw Norito bytes and may include decoded JSON only
  as commentary.
- Unknown versions, missing required fields, invalid signatures, and broken
  fixture cross-links must fail closed. Bundle validation also fails closed if
  any discovered orderbook fixture is malformed or violates settlement policy.

## Remaining Production Gates

- Publish release bundles that include the refreshed `.to` fixtures,
  human-readable JSON commentary, validation outcomes, and digest manifests.
- Keep portal error-catalog links synchronized with `ValidationOutcomeV1` codes.
- Capture SDK smoke evidence that JavaScript/TypeScript, Python, Swift, Kotlin,
  Java, and C# consumers validate the same committed fixtures through shared
  validators or FFI bindings.
- Re-run fixture and reference-validator smoke tests whenever Norito payload
  layouts, signing domains, or governance payload variants change.

## Validation

Focused checks for this reference are:

```sh
cargo test -p sorafs_manifest --features pqc,dev-tools
cargo test -p iroha_cli --test sorafs_validate_cli
```

`sorafs_manifest` has no default features: `pqc` enables the hybrid envelope
module and `dev-tools` builds the fixture generators that the regeneration
tests drive.

Run SDK parity tests when changing the reference FFI or generated language
bindings.
