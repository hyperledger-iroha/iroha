# Game, AMX and Kaigi findings

The theorems named here are about the Lean models. The Kaigi findings were confirmed by reading the
Rust handlers and the restore routine; no failing node start was reproduced.

## A relay of an expired route can retire or rotate its key, and the state no longer restores

**Reproduced** on 2026-12-01 at 87642c4f2a, with this and the next two findings: the handlers accept the
instructions and the restore decoder then refuses the state ("has no registered descriptor at
restore"; "is later than its finalized end"; "has no registered relay descriptor"). Creating a call
needs rights in its domain; an ordinary account gets them by leasing a domain of its own. The
instructions of the second finding were also accepted on a four-validator network. The restore path is the limit on severity. A four-validator network ran the instructions, stopped and
started again without trouble: a node without certified complete-State authority never loads a
snapshot, it replays its blocks (`NativeExecutionReplayRequired`). The refusal bites where blocks are
not replayed, that is below a runtime history boundary (`snapshot.upgrade_checkpoint`,
`crates/irohad/src/startup_preparation.rs`), where a refused snapshot stops the start.

`RegisterKaigiRelay` and `UnregisterKaigiRelay` are blocked by an active call only while its
manifest is unexpired (`kaigi/relay_lifecycle_guard_v1.rs:49`). The call stays active with that
manifest. Every state load rebuilds the Kaigi indexes
(`crates/iroha_core/src/state.rs:20769`, `:28998`, `state/deserialize_world.rs:10113`), and
`collect_kaigi_account_dependencies_from_domains` refuses any active call whose manifest names a
relay without a registered descriptor, or with another key, whatever the expiry
(`smartcontracts/isi/kaigi.rs:2611-2640`).

State: an active call whose manifest expired at 100 names relays A, B and C; at block time 200 A
submits `UnregisterKaigiRelay`. The instruction succeeds. Any node that then loads a snapshot of
this state fails with "has no registered descriptor at restore". One relay operator can do this
alone as soon as any host leaves an expired route on an active call.
`Kaigi.Restore.retire_expired_route_counterexample` proves admission and the failed restore
condition.

Apply the same expiry rule on both sides. Because restore has no block time for the World
constructors, the simplest consistent rule is to drop the route check from restore (the manifest
carries its own keys) or to clear the expired manifest of every referencing call when the relay
changes.

## A host can end a call before its latest health report, and the state no longer restores

`EndKaigi` accepts any `ended_at_ms` between the creation and the current block time
(`smartcontracts/isi/kaigi.rs:352-381`) and does not look at retained relay feedback.
`ReportKaigiRelayHealth` accepts any report time up to the current block time (`:924-932`). Restore
refuses feedback later than the recorded end of its call (`:2748-2760`).

State: a call created at 0 has feedback for relay A reported at 150; at block time 200 the host ends
the call with `ended_at_ms = 50`. Both instructions succeed, and every later state load fails with
"is later than its finalized end". A single host account with a route over three registered relays
is enough. `Kaigi.Restore.end_before_report_counterexample` proves it.

Reject an end time earlier than any retained report of the call, or store the block time as the end
and drop the caller's value; or remove the ordering check from restore.

## Health of a retired relay can be reported, which orphans its feedback

`ReportKaigiRelayHealth` checks that the call's manifest names the relay but neither the manifest's
expiry nor the relay's registration (`smartcontracts/isi/kaigi.rs:907-963`). After the relay of an
expired route has retired, the host can report it again: new feedback and a dependency of the relay
account are stored without a descriptor. Restore refuses feedback without a registered relay
(`:2664-2690`). Until the relay registers again, its account cannot be unregistered and its home
domain is pinned (`ensure_kaigi_account_can_unregister`, `ensure_kaigi_relay_home_change_allowed`);
an allowlist change can make that impossible. `Kaigi.Restore.report_retired_relay_counterexample`
proves it.

Require the relay's current registration (and an unexpired manifest) before storing feedback.

## A certified AMX Commit can be refused by the destination's transfer policy

`PrepareAmxV1` votes `Yes` when the payer's balance covers the leg and neither party is enrolled in
retail maintenance (`sumeragi/amx/native.rs:750-772`). It prepares the debit into custody but never
the delivery. `SettleAmxV1` then runs the delivery through the complete transfer policy of the
escrow custody class (`smartcontracts/isi/asset.rs:5918`, `RetainedNumericAssetMovementPurpose::NativeAmx`
with `NumericAssetTransferControlPolicy::Enforce`): holding limits, UID limits, usage and
transparency policies, controls on the custody account. A refusal aborts the settlement
(`native.rs:925`), and nothing but a certified decision can close the escrow.

State: root P voted `Yes` for a leg of 10 units to account B; before settlement B reaches its holding
limit, or B's data-space usage policy changes. The coordinator commits, the other legs settle, and
P's settlement is refused for as long as the policy stands; the recipient or the asset's
administrator decides when, and whether, the transaction becomes complete. No leg is ever settled
both ways and no unit is lost (`Amx.never_both`, `Amx.all_or_none`, `Amx.settle_solvent`).
`Amx.Veto.commit_vetoed_counterexample` gives the state in which every protocol check passes and the
instruction fails.

Reserve the delivery at Prepare (check and hold the destination's limits), or let a certified
decision deliver through a custody class that only conservation and the account's existence can
refuse, as finality-owned movements of other protocols already do.

## Cancelled game transfers exhaust a world's identity retention

Transfer rows are permanent, also after acknowledgement or cancellation, and at most 256 rows may
exist per world (`game_partition/captured.rs:59-70`). `RequestGameUnitExportV1` and
`CancelGameUnitExportRequestV1` need only the owner of one unit and may be repeated with new nonces.

State: the owner of one unit requests and cancels an export 256 times. Nothing is in transfer, no
unit moved, and every later request of any owner in that world is refused for ever; when the intents
are relayed, the destination's rows are exhausted in the same way. The plain protocol has the same
property for `exports`, `imported` and `known_units`, which are never pruned
(`game_partition.rs:108-116`, `:283`). `Game.Partition.rows_permanent`,
`request_refused_when_full` and `retention_exhaustion_counterexample` prove it.

Retire terminal rows behind a per-unit watermark (the sequence already prevents replay), or charge
retention to the unit.

## A plain export to a root with reserved transfers strands the unit

`ExportGameUnitV1` removes the unit for any registered peer. A root that selected the reserved
service refuses every plain import (`game_partition.rs:430-442`), and the source refuses plain
exports only when it selected the service itself. The activation check of a root sees its own
receipts, not receipts in flight to it (`runtime/native_game_capture.rs`, `check_transition`). The
unit is then in no root, and deselecting the service is refused once any transfer row exists.
`Game.Partition.plain_receipt_stranded_counterexample` proves the refusal for every receipt.

Keep accepting certified plain receipts whose export height precedes the activation, or register the
service of a peer and refuse plain exports to it.

## Joining a free game with equipment may retain a removed wallet (latent)

**Not testable here** on 2026-12-02 at `09fb4c9460`. The witness needs a qualified adapter that requires equipment. The compiled catalog contains only RaceV1, whose equipment list is empty. The integration test `isi_findings::free_game_with_equipment_requires_a_qualified_profile` covers the qualification check on the available adapter. [Compiled catalog and requirements](../../../crates/iroha_core_privacy/src/execution_proofs/registry.rs#L83)

`StakeGameItemV1` refuses an item while an earlier participant's account no longer exists
(`game_items.rs:24-31`). `JoinGameSessionV1` has no such check for equipment. In a free lobby nobody
is retained, so an earlier wallet may have been unregistered; the first equipment reservation then
adds a reference to it, and `rebuild_game_session_indexes` refuses the state
(`crates/iroha_core/src/state.rs:21448`). The only compiled adapter of this release requires no
equipment and is not qualified, so the state is not reachable today.
`Game.JoinGap.join_absent_wallet_counterexample` proves it for an adapter with one requirement.

Apply the participant-existence check of `StakeGameItemV1` whenever a join reserves equipment.

## A deferred game settlement may keep maintenance charges

**Admission checked** on 2026-12-02 with `isi_findings::deferred_game_settlement_requires_a_qualified_funded_profile` in the shared checkout at `46bf38daa8`. The paid join failed qualification and retained the wallet balance, empty participant list and zero liability. RaceV1 is the only compiled profile. A free session has zero liability and skips payout preparation. The maintenance effect in an already funded settlement remains **Pending**. [Compiled profiles](../../../crates/iroha_core_privacy/src/execution_proofs/registry.rs#L18) · [RaceV1 qualification](../../../crates/iroha_core_privacy/src/execution_proofs/proof.rs#L50) · [Join guard](../../../crates/iroha_core/src/smartcontracts/isi/game.rs#L539) · [Payout guard](../../../crates/iroha_core/src/smartcontracts/isi/game.rs#L1098)

`execute_verified_game_movement` says that preparation writes nothing, so a failed preparation can
retain all claims (`smartcontracts/isi/asset.rs:6614-6617`). `PreparedNumericTransferPlan::prepare`
settles the lazy retail maintenance of both balances (`asset.rs:7110-7111`) before later checks can
fail. The charges are due anyway and custody is never charged, but the settlement does write
balances, receipts and transcripts of some participants when it defers.
`Game.deferred_settlement_ledger` states the exact ledger of the deferral.

Correct the comment, or prepare on a discarded overlay.
