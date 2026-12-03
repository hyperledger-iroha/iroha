# Soracloud findings

**Reproduced** on 2026-12-01 at 87642c4f2a by decoding the state that existing handler tests commit:
finding 3 (model-weight registration and rollback) and finding 4 (wallet request id). Deployment,
lease, training and artifact registration decode without error in the same run. Findings 1, 2 and 5
were not exercised. The restore path is the limit on severity. A four-validator network ran the instructions, stopped and
started again without trouble: a node without certified complete-State authority never loads a
snapshot, it replays its blocks (`NativeExecutionReplayRequired`). The refusal bites where blocks are
not replayed, that is below a runtime history boundary (`snapshot.upgrade_checkpoint`,
`crates/irohad/src/startup_preparation.rs`), where a refused snapshot stops the start.

Findings 1 to 5 share one shape: an ordinary successful instruction leaves a state that
`crates/iroha_core/src/state/deserialize_world.rs` refuses to restore (the soracloud validation
runs in `decode_world_fields`, line 9029). They were found by comparing each handler with the
restore check; no restart was executed. Findings 3 and 4 are permanent, the others last until a
later instruction repairs the row. `Iroha.Isi.Soracloud.Witness` gives concrete states on which the
upgrade of finding 1 and the registration of finding 3 succeed (`upgrade_succeeds`,
`weight_succeeds`), so those counterexamples are not vacuous. Theorem names below are relative to
`Iroha.Isi.Soracloud`; they are statements about the Lean models.

## 1. Version changes leave the published runtime row behind

**Pending** on 2026-12-02. The historical rollback control restored a deployment that lacked a published runtime row. That run leaves restoration with a previously published row open. [Historical run at `87642c4f2a`](../../../artifacts/repro-20261201/soracloud.log#L704)

`write_soracloud_runtime_state` (`crates/iroha_core/src/smartcontracts/isi/soracloud.rs:5009`)
stores one row per service for the active revision. `admit_bundle` (upgrade),
`RollbackSoracloudService` and the automatic rollback of `AdvanceSoracloudRollout` change
`current_service_version` and never touch `soracloud_service_runtime`. Restore demands
`state.active_service_version == deployment.current_service_version`
(`deserialize_world.rs:560`).

Trigger: deploy `S` at `V1`, `SetSoracloudRuntimeState(S, V1)`, upgrade `S` to `V2`. Until somebody
publishes a row for `V2`, the world is rejected. The counterexamples
`RestoreFindings.upgrade_runtime_counterexample`, `rollback_runtime_counterexample` and
`rollout_runtime_counterexample` prove it for every such state.

Fix: remove the service's runtime row in the instruction that changes the active revision.

## 2. Version changes leave application topologies behind

**Pending** on 2026-12-02. The existing topology test advanced the application revision while keeping its service revision fixed. Restore after a change to the referenced service remains open. [Historical run at `87642c4f2a`](../../../artifacts/repro-20261201/soracloud.log#L468)

`SoraAppInfraStateV1` pins service versions and manifest hashes; restore re-checks them against the
active deployments (`deserialize_world.rs:495`). Upgrading or rolling back a referenced service
does not change the topology, and the topology upgrade cannot come first because it requires the new
revision to be active. `RestoreFindings.upgrade_topology_counterexample`.

Trigger: deploy `S`, deploy an application naming `S`, upgrade `S`.

Fix: restore should check the topology against admitted revisions, or a referenced service must
change together with its topologies.

## 3. Consuming a training artifact breaks its registration projection (permanent)

`RegisterSoracloudModelArtifact` logs an artifact event with `consumed_by_version = None`.
`RegisterSoracloudModelWeight` then sets `consumed_by_version`, `weight_version` and
`service_version` on the artifact (`soracloud.rs:14735`) and logs only a weight event. Restore
demands that the artifact event equals the artifact's current `consumed_by_version`
(`deserialize_world.rs:1688`), while a training artifact's registration event must stay unconsumed
(line 1562). The two checks contradict each other for every consumed training artifact.
`RestoreFindings.weight_projection_counterexample` (with `artifact_event_unconsumed`).

Trigger: complete one training job, register its artifact, register a weight from it.

Fix: compare the event only with the artifact's immutable registration fields for training
artifacts, or log a consumption event and fold both.

## 4. Wallet request ids are free text but restore requires a derived id (permanent)

`RequestSoracloudAgentWalletSpend` accepts any canonical text of up to 128 bytes
(`soracloud.rs:12748`). Restore requires `<apartment>:wallet:<sequence>` for every requested spend
and for every automatic approval (`deserialize_world.rs:3925` and `3988`). The repository's own
handler test uses `ops-wallet-request-1`. The sequence is not known when the request is signed.
`RestoreFindings.wallet_id_counterexample` proves that any other id makes the history unrestorable.

Trigger: one accepted spend request with the id `x`.

Fix: drop the id-format rule from restore (uniqueness is already enforced), or derive the id in the
handler.

## 5. Rolling back an Inrou service strands its placement

**Pending** on 2026-12-02. The existing upgrade test preserved placement and lease state. The rollback control did not inspect placement. [Historical run at `87642c4f2a`](../../../artifacts/repro-20261201/soracloud.log#L195)

`admit_bundle` carries the placement record to the new revision and reconciles.
`RollbackSoracloudService` (`soracloud.rs:10159`) does neither, so the record of the abandoned
revision stays and the active revision has none. Restore requires every placement to name the active
revision (`deserialize_world.rs:1976`). The replicas also lose their assignment until some
reconciliation runs, and that reconciliation sees no previous placement under the target revision, so
it may choose other hosts although the lease incarnation, its volumes and their disks continue.
`Rollback.stale_placement_counterexample` and `Rollback.placement_not_carried`;
`InrouHost.Reconcile.keeps_hosts` states the host affinity that the upgrade path keeps.

Trigger: deploy an Inrou service with a placed replica, upgrade it, roll it back.

Fix: carry the placement to the target revision and reconcile in the rollback, as the upgrade does.

## 6. The promotion gate can be bypassed

`PromoteSoracloudModelWeight` refuses a closed gate. Two other paths make a weight current without
one: `RollbackSoracloudModelWeight` accepts any registered version, including one that was never
promoted (`soracloud.rs:14959`), and `FinalizeSoracloudUploadedModelBundle` makes the uploaded weight
current at once (`soracloud.rs:15232`). `Model.Rollback.ungated_counterexample`,
`Model.Rollback.promoted_irrelevant`, `Uploaded.Finalize.ungated_counterexample`.

Trigger: promote `v1`, register `v2`, roll back to `v2`.

Fix: a rollback target must carry `promoted_sequence`; finalization should leave `current_version`
unchanged and require a promotion.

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

## 9. A former reporter keeps accruing egress allowance

`write_soracloud_service_lease_usage` bounds a report by one gibibyte per block since the
checkpoint's last update (`soracloud.rs:5230`), also for the terminal report of a validator that lost
its assignment. Waiting longer therefore allows a larger terminal amount although nothing was
served. `RestoreFindings.former_reporter_counterexample`.

Trigger: a replica is replaced at height `h`; its former host finalizes at `h + 10000` with 10000
gibibytes of extra egress and exhausts the prepaid balance.

Fix: record when the assignment ended and bound the terminal report by that height.

## 10. Hosted-lease balances are declared, not paid

`DeploySoracloudService` and `UpgradeSoracloudService` copy the bundle's `deployment_deposit` and
`prepaid_runtime_balance` into the lease, and an upgrade adds the declared balance again, without any
transfer (`build_http_service_lease_state`, `soracloud.rs:6201`). `Deploy.prepaid_unbacked` and
`Upgrade.lease_kept` prove that the ledger is untouched. The uploaded-model storage price is likewise
the registrant's own number and may be zero (`Uploaded.Register.free_storage_counterexample`).

Fix: charge the deposit and prepaid amounts to a custody account, or name the fields as budgets.

## 11. Wallet approval does not re-check the per-transaction limit

`ApproveSoracloudAgentWalletSpend` selects the spend limit again through the manifest's literals at
the approval block and checks only the daily limit (`soracloud.rs:13008`). If an alias literal was
rebound since the request, the governing limit can differ and its per-transaction bound is not
enforced. `Approve.per_tx_unchecked_counterexample`. Approval moves no asset in this release.

Fix: check `pending.amount <= max_per_tx` in the approval too.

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
