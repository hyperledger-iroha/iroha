# SoraFS pin, capacity, repair and SoraDNS findings

The theorems concern the models in `Iroha/Isi/SorafsPin`. The original findings came from source review. Dated entries record subsequent Rust checks.

## 1. Renewing a capacity declaration can permanently refuse telemetry (high)

**Source review** on 2026-12-01. The example proves refusal while the commitment stays at 100 GiB. A subsequent declaration that meets the owner and bond checks can replace that commitment. The executor result below covers expansion after renewal. The review cited `sorafs.rs:3331` for declaration admission.

**Not reproduced** for permanent refusal after the stated renewal when the owner has sufficient bonded capacity. On 2026-12-02, `isi_findings::owner_can_expand_bonded_capacity_and_continue_telemetry_with_carried_usage` observed declared 100 and utilised 300 immediately after a same-size renewal. The owner then expanded its commitment to 512 and the fourth report succeeded, taking utilisation to 400. The Lean result for an unchanged commitment still applies. The test did not submit a report between renewal and expansion. The test ran in the shared checkout at `46bf38daa8`.

The historical log `../../../artifacts/isi-findings-20261201/current-test.log` is outside the tracked checkout.
See the [capacity expansion test](../../../crates/iroha_core/tests/isi_findings.rs#L991)
and current [declaration handler](../../../crates/iroha_core/src/smartcontracts/isi/sorafs.rs#L3441).

Under the baseline rules, `RegisterCapacityDeclaration` sets the declared total to the new commitment and keeps
the accumulated utilised total (`crates/iroha_core/src/smartcontracts/isi/sorafs.rs:3409`).
`CapacityFeeLedgerEntry::accrue` then requires utilised ≤ declared over the accumulated totals
(`crates/iroha_data_model/src/sorafs/capacity.rs:360`), and one report adds at most the commitment.
No other code writes the two totals.

Trigger: commitment 100 GiB; three windows with declared = utilised = 100 leave declared 400 and
utilised 300. Renewing the declaration (same payload is enough) sets declared to 100. While the commitment stays at 100,
every report needs `300 + u ≤ 100 + d` with `d ≤ 100`. The model refuses every such report,
which prevents its fee, strike, penalty and credit updates during that interval.

Proved: `Capacity.Declare.bricks_telemetry_counterexample`, `Capacity.Declare.ratio_counterexample`.
Fix: add the commitment to the accumulated total on first registration only, or keep the committed
capacity in its own field and leave both accumulated totals to `accrue`.

With the [reliability rules](../../../crates/iroha_core/src/smartcontracts/isi/sorafs.rs#L3578), a renewal after the first metered window keeps both totals, and a report first
raises a declared total that an earlier renewal left below the used one. `Reliability.healed_admits`
and `Witness.SorafsPinCapacity.metered_after_renewal` cover the model.

## 2. One repair worker can strand a task and prevent its slash (high)

A task holds 64 receipts. `Claim` and `Renew` need three free ones
(`sorafs.rs:6561`, `sorafs.rs:6598`), and completion, failure and escalation need an unexpired lease.
A worker that claims and renews until 62 receipts are used, then lets the lease lapse, leaves a task
that nobody can claim: no terminal outcome and no slash proposal is ever possible, and `leased_tasks`
stays charged. Renewals need no elapsed time, so 62 actions fit in one block. Governance grants the
provider's own owner `CanOperateSorafsRepair` for that provider (`sorafs.rs:1127`), so the accused
provider can do this to its own task.

Proved: `Repair.Act.stranded_counterexample` (over all reachable states and accounts),
`Repair.Act.renew_spends_budget`, and one corollary per action variant.
Fix: do not spend the bounded idempotency budget on renewals (record the renewal in the lease), or
reserve claim capacity so that a task with an expired lease is always claimable; consider excluding
the provider's owner from claiming tasks about itself.

## 3. Retired manifests keep their alias name for ever (high)

Retirement removes the alias record but `PinManifestRecord::retire` leaves `record.alias`
(`crates/iroha_data_model/src/sorafs/pin_registry.rs:902`, `sorafs.rs:3155`). `ensure_alias_unique`
scans every stored manifest, retired ones included (`sorafs.rs:2866`), and a retired manifest can no
longer be given another alias. Because the block-start sweep retires every manifest at the end of its
retention, each alias name is lost when its manifest expires unless it was renamed before.

Proved: `Pin.Retire.alias_lost_counterexample` (no later registration or binding of the name by any
account, in any reachable state).
Fix: clear `record.alias` in `retire`, or ignore retired manifests in `ensure_alias_unique`.

Reliability selection: the name check reads the current bindings and the pending requests only, so a
retired manifest no longer holds a name. Rust test:
`sorafs_reliability_retirement_frees_a_name_and_a_pending_request_holds_it`.

## 4. Same-second re-approval rewrites an alias binding without authority (medium)

`ApprovePinManifest` consults no permission. For a manifest approved in the current second with a
stored envelope digest it succeeds without any envelope (`sorafs.rs:1588`) and then calls
`bind_alias_record` with the caller as `bound_by`, the current second as start and the full retention
as expiry. Any account can overwrite, in the same block, a shorter binding that a
`CanBindSorafsAlias` holder just made, and become its recorded binder.

Proved: `Pin.Approve.reapproval_counterexample`, `Pin.Approve.overrides_binding_counterexample`.
Fix: make a re-approval with an unchanged digest a pure no-op, as the replay of a retirement is.

Reliability selection: only the approval that ends the pending state publishes the alias. Rust test:
`sorafs_reliability_repeating_an_approval_leaves_the_alias_binding_alone`.

## 5. Anyone can exhaust a manifest's successor budget (medium)

`successor_of` is not tied to the predecessor's submitter. Each successor charges the predecessor's
`direct_successor_count` (`sorafs.rs:521`; default ceiling 32) and nothing releases it. Any account
that pays 32 small pin fees stops the real owner from registering a successor.

Proved: `Pin.Register.successor_counterexample` with `Pin.lineageFor_ignores_owner`.
Fix: require the predecessor's submitter (or a delegated permission), and release the charge when a
successor retires.

Reliability selection: a successor needs the predecessor's submitter, and retirement releases the
count. Rust test: `sorafs_reliability_only_the_owner_adds_a_successor`.

## 6. Owner-reported capacity windows may extend into the future (medium)

Under the owner-reporting selection, `RecordCapacityTelemetry` checks the ordering of
windows and the gap since the previous window. A report can still predate the
declaration, extend past its term or end after the consensus epoch. The model’s
`Capacity.Telemetry.future_window_counterexample` and
`Capacity.Telemetry.exhausted_counterexample` concern this selection. A window
ending at `u64::MAX` leaves no later window for new strikes or penalties.

When the root selects the SoraFS reliability bundle, the Rust handler requires
independent metering. It rejects a window ending after the consensus epoch or
outside the declaration term. A window can start exactly at the declaration’s
start and end exactly at its expiry if the consensus epoch has reached it.
See the [selection model](../Iroha/Isi/SorafsPin/Reliability.lean).

## 7. SoraDNS publication ignores the council threshold and current signers (medium, genesis only today)

**Admission checked** on 2026-12-02 by `isi_findings::soradns_directory_publication_is_outside_ordinary_initial_admission` in the shared checkout at `46bf38daa8`. Ordinary publication returned the governed-lifecycle refusal. The conditional genesis signature claim remains open.

`council_threshold` is "the minimum number of council signatures required to publish", but
`PublishDirectory` only checks that it is nonzero and verifies the single builder signature
(`crates/iroha_core/src/smartcontracts/isi/soradns.rs:87`, `:379`). It does not check that the builder
is still a release signer, so removing a signer does not stop its pending draft, and a pending draft
cannot be withdrawn. `RemoveReleaseSigner` can empty the signer set whatever the threshold says. The
native handlers check no account at all; only the Initial executor's genesis-only list protects them.

Proved: `Soradns.Publish.threshold_counterexample`, `Soradns.Publish.removed_signer_counterexample`,
`Soradns.RemoveSigner.threshold_counterexample`.
Fix: verify the threshold of distinct current signers at publication, recheck the builder's
membership, refuse removals below the threshold, and add a draft withdrawal.

Related gap (not a theorem): `SubmitDirectoryDraft` is in neither admission list of the Initial
executor (`crates/iroha_core/src/executor_initial_permission_authority.rs:2023`,
`crates/iroha_core/src/smartcontracts/isi/mod.rs:616`), so `PublishDirectory`, which is admitted at
genesis, can never find a draft there.

## 8. Lower severity

* `BindManifestAlias` takes `bound_epoch` and `expiry_epoch` from the caller and never compares them
  with consensus time, so a binding can be recorded already expired or starting later
  (`sorafs.rs:3213`; `Pin.BindAlias.time_free_counterexample`).
* Content chunk reference counts saturate at `u32::MAX`; past that, retirements can prune a chunk that
  bundles still use (`crates/iroha_data_model/src/content.rs:246`;
  `Content.Publish.saturation_counterexample`). Below the limit the count is exact and no stored
  bundle ever misses a chunk (`Content.Reachable.available`). A checked increment removes the case.
