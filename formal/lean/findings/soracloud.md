# Soracloud findings

## Restoration and activation

Findings 1–5 compare the service and agent handlers with the checks in
`crates/iroha_core/src/state/deserialize_world.rs`. The regressions below decode the World
component produced by the handlers. This exercises snapshot validation. Starting a node from a
certified checkpoint and replaying blocks are separate paths. The Lean theorem names below are
relative to `Iroha.Isi.Soracloud` and describe model transitions.

### 1. Health belongs to a single process generation

`record_deployment_state` invalidates published health when the active revision or process
generation changes. Keeping the current revision through a rollout step preserves its health.
`RestoreFindings.upgrade_runtime_current`, `Rollback.runtime_cleared` and
`RestoreFindings.rollout_runtime_cleared` cover the three revision changes.
`Witness.upgrade_succeeds` exercises an upgrade with published health. Rust coverage includes
`unhealthy_rollout_auto_rolls_back_to_baseline`, `rollback_soracloud_service_reuses_admitted_revision`
and `new_process_generation_drops_health_but_keeps_same_revision_placement`.

### 2. Application pins describe the revision at topology admission

Live admission still requires active service references. Restoration checks the retained bundle,
its hashes, runtime and execution plane against the revision active at the topology's latest
admission sequence. A later service upgrade may leave the app pinned to an earlier revision.
`RestoreFindings.upgrade_topology_counterexample` shows why requiring present-day equality fails.
`service_upgrade_restores_admission_time_app_pin_and_invalidates_health` also rejects a pin to a
valid bundle that was admitted after the topology.

### 3. Training artifact registration and consumption are separate events

A training artifact's original registration event stays unconsumed. Consumption is recorded by
the linked weight registration. Restoration verifies the revision at each registration and
checks the current artifact against its latest update. Uploaded artifacts retain their distinct
already-consumed registration shape. `RestoreFindings.weight_projection_counterexample` and
`Witness.weight_succeeds` show why copying the current consumption into the original event would
be invalid. `model_weight_lifecycle_updates_authoritative_registry_state`,
`model_weight_consumption_restores_across_service_upgrade` and
`rollback_soracloud_model_weight_updates_authoritative_registry_state` cover restoration,
including rejection of a rewritten training registration.

### 4. Wallet request IDs come from the signed request

Restoration replays pending requests and approvals in sequence, tracks policy revocation, checks
request uniqueness and compares pending state and daily spend totals with the resulting projection.
Manual approval requires an exact pending request. Automatic approval requires the corresponding
capability at the time of approval. `RestoreFindings.wallet_id_counterexample` shows why deriving
a client-signed ID from a future sequence fails. Rust coverage includes
`agent_wallet_mailbox_and_autonomy_instructions_record_authoritative_state` and
`auto_approved_agent_wallet_request_id_cannot_be_replayed`.

### 5. Inrou rollback carries the lease placement

Both `Upgrade.capacity_checked` and `Rollback.capacity_checked` require a complete in-term
reservation, an active projected lease, headroom for one more byte on each slot and the exact
host's ability to run the candidate. The check uses the previous committed placement and the
proposed resource envelope. It makes no claim about subsequent guest startup.
Upgrades and explicit rollbacks rekey the previous placement before reconciliation. This preserves
host affinity under the same lease incarnation and removes abandoned replica observations.
`Rollback.placements_current` and `InrouHost.Reconcile.keeps_hosts` describe the resulting ownership
and host affinity. `atomic_inrou_upgrade_preserves_the_exact_same_lease_placement` checks upgrade,
rollback and restoration. The Rust restore check also compares the full usage
history to retained assignments, including finalized reporters.
`inrou_restore_binds_all_reporters_to_retained_slots_across_upgrades` covers
withdrawal, finalization and replacement of the recorded disk incarnation.

## 6. Only previously promoted weights may be restored

Finalizing an upload registers its weight and artifact while preserving the current version.
First selection requires a signed, approved `PromoteSoracloudModelWeight`. The service manager
attests the gate result and report hash. The instruction does not independently evaluate that
report. Inference-only services may select uploads. Training outputs require training capability.
Promotion and rollback of uploads both recheck the approved SoraFS pin.

Snapshot restoration replays each registry in audit order. A rollback requires a prior promotion
of that target, and a registration must preserve the previous selection. The latest promotion
must match the weight's recorded approval. See `Model.Rollback.prior_promotion`,
`Model.Rollback.rejects_unpromoted`, `Uploaded.Finalize.keeps_selection` and the Rust tests
`rollback_soracloud_model_weight_updates_authoritative_registry_state` and
`soracloud_uploaded_model_finalize_uses_sorafs_pin_metadata_without_chunks`.

## 7. A refund cap can close a shared-lease window to new members

`distribute_hf_join_refunds` credits every active member; the member row must satisfy
`total_refunded <= total_paid` (`crates/iroha_data_model/src/soracloud/hosting.rs:776`), and leaving
refunds nothing. Once one member's refunds reach its payments, every join that owes it a positive
refund is refused until that member pays again, leaves, or the window ends.
`Hf.Join.refund_cap_counterexample`.

Trigger: `A` opens a window for 100; at the same block time `B` joins (50 to `A`) and leaves, `C`
joins (50 to `A`) and leaves; any further join would refund `A` 150 in total and fails.

Fix: drop the cap (refunds are paid by joiners, not from the member's own payments) or refund a
leaving member's remaining share.

## 8. Shared-lease proration ignores the asset's numeric specification

**Reproduced** by `isi_findings::shared_lease_proration_ignores_the_assets_numeric_specification` on 2026-12-02 in the shared checkout at `46bf38daa8`. Two members joined using whole units. The third join returned `AssetNumericSpec` with scale 9 for an integer asset. The member count stayed at two and the entrant retained its balance.

`prorated_window_fee` and `divide_quantity_by_member_count` round at `scale().max(9)`
(`soracloud.rs:7397` and `7418`). For an asset with fewer decimals the refund movement is refused by
the numeric specification, so joining an open window fails whenever the division is not exact at the
asset's scale. `Hf.Join.coarse_asset_counterexample` proves the ledger refusal.

Trigger: an integer asset, base fee 100, two members; a third join owes 33.333333333.

Fix: round at the settlement asset's scale and keep the exact residual split.

## 9. Terminal egress allowance is bounded

An active reporter keeps its checkpoint open. A former reporter can finalize its own open
checkpoint in the current reporting epoch. The maximum additional amount is zero in the same
block and one GiB thereafter, independent of how long the former reporter waits. Handler and
snapshot replay use the same bound. See `LeaseUsage.active_open`, `Usage.terminal_bound` and
`RestoreFindings.former_reporter_bound`. The bound limits a claim. It cannot attest to actual
traffic.

The fixed slot shares reserve the full term before admitting traffic.
`LeaseUsage.shares` checks accepted reports against the allocation across
revisions. `Lease.aggregate_bound` proves that the sum of any slot usages
bounded by the same funded share fits the epoch budget. This assumes each
host enforces its own durable byte counter and uses the same finalized epoch.

`LeaseUsage.first_reporter_capacity` proves that opening the first checkpoint
for a revision in the current epoch leaves room for the whole roster. A
revision that cannot fit must wait for settlement before opening the next
epoch. `LeaseUsage.accounting` preserves the previous total and requires
finalization of every prior checkpoint. Neither property guarantees that an
unreachable former reporter will finish.

## 10. Hosted leases represent operator-authorized quotas

`deployment_deposit` and `prepaid_runtime_balance` are declared budgets. The lease builder moves
no assets. Repeated upgrades take the larger of current and declared credit, and the later of
current expiry and the original start plus declared duration. A rollback retains the existing
credit and expiry. Scoped maintainers must keep the same economics, resources, capabilities and
replica count. See `Deploy.prepaid_unbacked`, `Upgrade.scoped_terms`, `Upgrade.lease_kept` and
`Rollback.lease_kept`. Uploaded-model storage still uses the registrant's declared price, which
may be zero (`Uploaded.Register.free_storage_counterexample`).

## 11. Wallet approval checks both limits at the approval block

Requests and approvals resolve the applicable manifest limit at their own block and enforce
both `max_per_tx` and `max_per_day`. Each wallet event's `payload_hash` commits the resolved
asset and selected limit. Restoration checks the commitment against the immutable manifest
and replays both bounds using the spend already approved that day. The historical alias index
is unavailable in a snapshot, so the committed event supplies the historical selection.
Approval moves no asset. See `Agent.Request.replay_bound`, `Agent.Approve.replay_bound` and
`wallet_approval_rechecks_rebound_limit_and_restores_historical_selection`.

## 12. The decryption authority policy is supplied by the requester

`RecordSoracloudDecryptionRequest` validates the request against the policy carried by the same
instruction (`soracloud.rs:11401`); no policy is stored or governed. A requester that a real policy
would refuse (break-glass, consent, jurisdiction, time limit) can supply a permissive one.
`Decryption.caller_chooses_policy_counterexample`.

Fix: resolve the policy by name from governed state and compare its snapshot hash.

## Observations without a safety theorem

- An apartment's mailbox, run history, pending requests, allowlist and daily-spend book have no size
  limit, and every handler clones the whole record.
- Restart counters saturate: at `u64::MAX` the process generation repeats, and at `u32::MAX` restarts
  restore's `process_generation = restart_count + 1` fails.
- A queued window that nobody touches before it ends keeps its sponsor's payment (an
  `ActivationFailed` event, no refund).
