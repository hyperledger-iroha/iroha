# Game, AMX and Kaigi findings

The theorems named here concern the Lean models.

## Kaigi relay and call restoration

The three former counterexamples are covered by
[Kaigi.Restore](../Iroha/Isi/Kaigi/Restore.lean) and the Core
[relay lifecycle](../../../crates/iroha_core/src/smartcontracts/isi/kaigi/relay_lifecycle_guard_v1.rs)
and [restore](../../../crates/iroha_core/src/smartcontracts/isi/kaigi/relay_restore_key_tests.rs) tests.

- An expired route is historical. The validator checks registered keys and operator leases
  for a live route at each projection's authenticated block time. Snapshot decoding stages
  these checks until both current and undo clocks are available. Without evidence of expiry
  the final check still requires pinned keys.
- Host end uses the block time. Permissionless expiry uses the fixed deadline. An earlier
  report accepted before that deadline and at or before the ending block remains ordered
  even after replacement of its manifest.
- A new health report requires an unexpired route with registered descriptors. Retirement
  removes the descriptor, lease and feedback together. A historical route cannot recreate
  that feedback.

The proofs cover the time and descriptor conditions in the model. They assume ordered
block times and do not verify snapshot I/O or native startup.

## A receipt can register an account ID again that a rekey gave up

**Source review** on 2026-12-23: confirmed by reading, not reproduced on a node. **Fixed** by `iroha.kaigi.sessions.v1` (rows 1 and 2 below; a root is exposed until its governance activates that addition) and by the restore checks of the same change (row 3, for every root). Rust tests: `a_transfer_cannot_bring_a_given_up_id_back` and `a_given_up_id_that_came_back_is_nobody_in_the_call` in `crates/iroha_core/src/smartcontracts/isi/kaigi/session/tests.rs`; their run is **Pending**.

A rekey keeps the old ID in the persisted history, and registration by instruction refuses that ID
(`ensure_account_id_is_not_retired_rekey_predecessor`, `kaigi.rs`). Implicit creation does not ask:
`ensure_receiving_account` (`account_admission.rs`) creates an account for whoever receives an asset,
and the default admission policy allows it for a single-key ID.

State: account A hosts a call and replaces its key, so its ID becomes B. Anybody transfers one unit to
A. Both IDs of one lineage are now registered, and `resolve_persisted_kaigi_rekey_successor` refuses the
whole lineage ("does not have one registered terminal successor"). Then:

1. B can no longer admit or remove anybody, set a route, record usage or end the call, and neither can
   the holder of the old key. A member of such a lineage can no longer join or leave. While the alias of
   the rekey record has an active lease, nobody at all can change the call. After the lease ends, an
   account outside the lineage can finalize the call once it has expired.
2. The old key signs for A again. If its holder takes an alias for A and rekeys A to C, then A has two
   successors. The history of A, B and C is then ambiguous, and every Kaigi handler refuses all three.
3. A restore refused such a State: `validate_private_participation_lineages` for a private call, and
   `validate_rebuilt_kaigi_relay_registry` for a registered relay. One transfer could so keep nodes from
   restoring a snapshot.

`Kaigi.GivenUp.former_id_counterexample` gives the state of row 1 and its four outcomes.
`Kaigi.GivenUp.lineage_locked_out` and `host_check_refuses` state the refusal for every call, body and
signer of the lineage, and `ambiguous_refuses` states row 2. Row 3 is read from the restore code and is
not modelled.

Under a root that selects the addition, a receipt cannot register such an ID
(`ensure_receiving_id_was_not_given_up`, model `Asset.Admission.given_up_refused`), and an ID that came
back before the activation cannot be rekeyed (`ensure_rekeyed_id_was_not_given_up`, model
`Account.Rekey.Whole.before_not_given_up`). Typed calls follow the history to its last ID and ignore the
others. Calls that metadata still holds keep the baseline rule: a lineage that was locked out before the
activation stays locked out of them.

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
