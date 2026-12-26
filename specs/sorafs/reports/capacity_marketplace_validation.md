---
title: SoraFS Capacity Marketplace Validation
tags: [SF-2c, acceptance, checklist]
summary: Acceptance checklist covering provider onboarding, dispute workflows, and treasury reconciliation gating the SoraFS capacity marketplace general availability.
---

# SoraFS Capacity Marketplace Validation Checklist

**Review window:** 2026-03-18 → 2026-03-24  
**Programme owners:** Storage Team (`@storage-wg`), Governance Council (`@council`), Treasury Guild (`@treasury`)  
**Scope:** Provider onboarding pipelines, dispute adjudication flows, and treasury reconciliation processes required for SF-2c GA.

The checklist below must be reviewed before enabling the marketplace for external operators. Each row links to deterministic evidence (tests, fixtures, or documentation) that auditors can replay.

## Acceptance Checklist

### Provider Onboarding

| Check | Validation | Evidence |
|-------|------------|----------|
| Torii mounts the capacity declaration endpoint | The router test checks the registration of `/v1/sorafs/capacity/declare`. Core tests exercise the governed provider owner and bond requirements. | [Torii route tests](../../../crates/iroha_torii/src/tests/lib_runtime_handlers/part_9.rs) and [Core execution tests](../../../crates/iroha_core/src/smartcontracts/isi/sorafs.rs) |
| Stored declarations agree with the registry | Validation rejects mismatched provider IDs and committed capacity. | [Core declaration checks](../../../crates/iroha_core/src/smartcontracts/isi/sorafs.rs) |
| CLI emits canonical onboarding artefacts | The CLI harness checks canonical declaration outputs and rejected options. | [Capacity CLI tests](../../../crates/sorafs_car/tests/capacity_cli.rs) |
| Operator guide captures admission workflow and governance guardrails | Documentation enumerates declaration schema, policy defaults, the onboarding/exit runbook, and review steps for the council. | `specs/sorafs/storage_capacity_marketplace.md:1`,`specs/sorafs/capacity_onboarding_runbook.md:1` |

### Dispute Resolution

| Check | Validation | Evidence |
|-------|------------|----------|
| Dispute records persist with canonical payload digest | Unit test registers a dispute, decodes the stored payload, and asserts pending status to guarantee ledger determinism. | `crates/iroha_core/src/smartcontracts/isi/sorafs.rs:1835` |
| CLI dispute generator matches canonical schema | CLI test covers Base64/Norito outputs and JSON summaries for `CapacityDisputeV1`, ensuring evidence bundles hash deterministically. | `crates/sorafs_car/tests/capacity_cli.rs:455` |
| Dispute journal lifecycle is atomic and replay-safe | Registration stores the pending dispute and revision-one `Opened` journal entry together; resolution stores the terminal record and exact predecessor-bound revision-two `Resolved` entry together. Exact transaction replay is idempotent. | `register_capacity_dispute_exact_replay_is_idempotent`,`capacity_dispute_resolution_is_atomic_terminal_and_replay_safe` |
| Telemetry cannot create disputes | Proof-failure telemetry may apply deterministic penalties and alerts, but replay leaves the authoritative capacity-dispute map unchanged. | `record_capacity_telemetry_does_not_mutate_capacity_disputes`,`proof_failure_telemetry_replay_is_deterministic` |
| Runbook documents escalation and revocation flow | Operations guide captures council workflow, evidence requirements, and rollback procedures. | `specs/sorafs/dispute_revocation_runbook.md:1` |

### Treasury Reconciliation

| Check | Validation | Evidence |
|-------|------------|----------|
| Ledger accrual matches 30-day soak projection | Soak test spans five providers across 30 settlement windows, diffing ledger entries against the expected payout reference. | `crates/iroha_core/src/smartcontracts/isi/sorafs.rs:3000` |
| Ledger export reconciliation recorded nightly | `capacity_reconcile.py` compares fee ledger expectations with executed XOR transfer exports, emits Prometheus metrics, and gates treasury approval via Alertmanager. | `scripts/telemetry/capacity_reconcile.py:1`,`specs/sorafs/runbooks/capacity_reconciliation.md:1`,`dashboards/alerts/sorafs_capacity_rules.yml:100` |
| Billing dashboards surface penalties and accrual telemetry | Grafana import plots GiB·hour accrual, strike counters, and bonded collateral for on-call visibility. | `dashboards/grafana/sorafs_capacity_penalties.json:1` |
| Published report archives soak methodology and replay commands | Report details soak scope, execution commands, and observability hooks for auditors. | `specs/sorafs/reports/sf2c_capacity_soak.md:1` |

## Execution Notes

Re-run the validation suite before sign-off:

```bash
cargo test -p iroha_torii --lib --features test-fixtures sorafs_capacity_declare_route_is_mounted_in_api_router
cargo test -p iroha_core --features iroha-core-tests --lib capacity_declaration_
cargo test -p iroha_core --features iroha-core-tests --lib register_capacity_dispute_inserts_record
cargo test -p iroha_core --features iroha-core-tests --lib register_capacity_dispute_exact_replay_is_idempotent
cargo test -p iroha_core --features iroha-core-tests --lib capacity_dispute_requires_governed_recorder_authority
cargo test -p iroha_core --features iroha-core-tests --lib capacity_dispute_resolution_is_atomic_terminal_and_replay_safe
cargo test -p iroha_core --features iroha-core-tests --lib record_capacity_telemetry_does_not_mutate_capacity_disputes
cargo test -p iroha_core --features iroha-core-tests --lib proof_failure_telemetry_replay_is_deterministic
cargo test -p iroha_core --features iroha-core-tests --lib capacity_fee_ledger_30_day_soak_deterministic
cargo test -p sorafs_car --features cli,dev-tools,da_harness --test sorafs_car_integration capacity_cli::
python3 scripts/telemetry/capacity_reconcile.py --snapshot <state.json> --ledger <ledger.ndjson> --warn-only
```

Operators should regenerate onboarding/dispute request payloads with `sorafs_manifest_builder capacity {declaration,dispute}` and archive the resulting JSON/Norito bytes alongside the governance ticket.

## Sign-off Artefacts

The March checklist records these paths and digests. The signed packets
are absent from this checkout. Verify them against the original release
bundle before relying on the approvals below.

| Artefact | Path | blake2b-256 |
|----------|------|-------------|
| Provider onboarding approval packet | `fixtures/documentation/sorafs_capacity_marketplace_validation/2026-03-24_onboarding_signoff.md` | `8f41a745d8d94710fe81c07839651520429d4abea5729bc00f8f45bbb11daa4c` |
| Dispute resolution approval packet | `fixtures/documentation/sorafs_capacity_marketplace_validation/2026-03-24_dispute_signoff.md` | `c3ac3999ef52857170fedb83cddbff7733ef5699f8b38aea2e65ae507a6229f7` |
| Treasury reconciliation approval packet | `fixtures/documentation/sorafs_capacity_marketplace_validation/2026-03-24_treasury_signoff.md` | `0511aeed1f5607c329428cd49c94d1af51292c85134c10c3330c172b0140e8c6` |

Store the signed copies of these artefacts with the release bundle and link them in the governance change record.

## Approvals

- Storage Team Lead — @storage-tl (2026-03-24)  
- Governance Council Secretary — @council-sec (2026-03-24)  
- Treasury Operations Lead — @treasury-ops (2026-03-24)
