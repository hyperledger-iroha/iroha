//! Maximum-size public state machine with real participant phase certificates.

use super::{
    state_machine_fixture::{fixture_node, header, prepare_barrier},
    *,
};
use crate::state::{State, StateTransaction};
use iroha_data_model::nexus::{
    ATOMIC_PRIVATE_SETTLEMENT_MAX_LEGS_V1, PrivateSettlementAbortReasonV1,
};
use std::cell::Cell;

/// The Commit gate sees only this point-lookup interface.
struct CountedLocks<'a, S> {
    table: &'a S,
    reads: Cell<usize>,
}

impl<S: StorageReadOnly<PrivateSettlementStagedLockKeyV1, PrivateSettlementStagedLockRecordV1>>
    PrivateSettlementLockLookupV1 for CountedLocks<'_, S>
{
    fn lock(
        &self,
        key: &PrivateSettlementStagedLockKeyV1,
    ) -> Option<&PrivateSettlementStagedLockRecordV1> {
        self.reads.set(self.reads.get() + 1);
        self.table.get(key)
    }

    fn pool_output_rows(&self, pool: PrivateSettlementPoolKeyV1, limit: usize) -> usize {
        let rows = self.table.pool_output_rows(pool, limit);
        self.reads.set(self.reads.get() + rows);
        rows
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Cut {
    Open,
    Registered,
    Aborted,
    Finalized,
}

const LOCK_ROWS: usize = 1 + ATOMIC_PRIVATE_SETTLEMENT_MAX_LEGS_V1
    * (PRIVATE_SETTLEMENT_INPUT_SLOTS_V1 + 2 * PRIVATE_SETTLEMENT_OUTPUT_SLOTS_V1);

fn assert_cut(
    tx: &StateTransaction<'_, '_>,
    barrier: &PrivateSettlementPrepareBarrierV1,
    cut: Cut,
) {
    let world = &tx.world;
    let legs = ATOMIC_PRIVATE_SETTLEMENT_MAX_LEGS_V1;
    let finalized = cut == Cut::Finalized;
    let settled = if finalized { legs } else { 0 };
    assert_eq!(
        world.private_settlement_staged_locks.len(),
        if cut == Cut::Registered { LOCK_ROWS } else { 0 }
    );
    // Independent full-table oracle in test code, checked on both sides of the MV boundary.
    let (owners, expiry) =
        rebuild_private_settlement_lock_indexes_v1(&world.private_settlement_staged_locks);
    assert!(
        world
            .private_settlement_lock_counts
            .iter()
            .eq(owners.iter())
    );
    assert!(
        world
            .private_settlement_lock_expiries
            .iter()
            .eq(expiry.iter())
    );
    assert_eq!(
        owners.get(&barrier.manifest.bundle_id).copied(),
        (cut == Cut::Registered).then_some(LOCK_ROWS)
    );
    assert_eq!(
        expiry.contains_key(&(barrier.manifest.expiry_height, barrier.manifest.bundle_id)),
        cut == Cut::Registered
    );
    assert_eq!(world.private_settlement_roots.len(), legs + settled);
    assert_eq!(
        world.private_settlement_nullifiers.len(),
        PRIVATE_SETTLEMENT_INPUT_SLOTS_V1 * settled
    );
    assert_eq!(
        world.private_settlement_outputs.len(),
        PRIVATE_SETTLEMENT_OUTPUT_SLOTS_V1 * settled
    );
    assert_eq!(
        world.private_settlement_recipient_index.len(),
        PRIVATE_SETTLEMENT_OUTPUT_SLOTS_V1 * settled
    );
    assert_eq!(
        tx.private_settlement_receipt_v1(&barrier.manifest.bundle_id)
            .is_some(),
        finalized
    );
    assert_eq!(
        tx.private_settlement_abort_v1(&barrier.manifest.bundle_id)
            .is_some(),
        cut == Cut::Aborted
    );
    for delta in &barrier.deltas {
        let head = tx
            .private_settlement_pool_head_v1(delta.route, delta.pool_id)
            .expect("governed pool head");
        if finalized {
            // The leg appended one epoch past its anchor, and that root records this leg.
            assert_eq!(head.0, delta.anchor_epoch + 1);
            let pool = PrivateSettlementPoolKeyV1::new(delta.route, delta.pool_id).unwrap();
            assert!(matches!(
                world.private_settlement_roots.get(&PrivateSettlementRootKeyV1 {
                    pool,
                    epoch: head.0,
                    root: head.1,
                }),
                Some(PrivateSettlementRootProvenanceV1::Settlement(reference))
                    if reference.bundle_id == barrier.manifest.bundle_id
                        && reference.leg_ordinal == delta.leg_ordinal
            ));
        } else {
            assert_eq!(head, (delta.anchor_epoch, delta.anchor_root));
        }
        for output in &delta.encrypted_outputs {
            let reference = world
                .private_settlement_recipient_index
                .get(&output.recipient);
            assert_eq!(
                reference.map(|entry| (entry.bundle_id, entry.leg_ordinal)),
                finalized.then_some((barrier.manifest.bundle_id, delta.leg_ordinal))
            );
        }
    }
}

fn register(
    state: &State,
    barrier: &PrivateSettlementPrepareBarrierV1,
) -> PrivateSettlementGlobalStateV1 {
    let mut block = state.block(header(barrier.manifest.authority_context_height));
    let mut tx = block.transaction();
    assert_cut(&tx, barrier, Cut::Open);
    assert_eq!(
        tx.apply_private_settlement_prepare_locks_v1(barrier, &[]),
        Ok(PrivateSettlementGlobalStateOutcomeV1::Applied)
    );
    assert_cut(&tx, barrier, Cut::Registered);
    let registered = private_settlement_transaction_snapshot(&tx);
    tx.apply();
    assert!(
        state
            .world
            .private_settlement_staged_locks
            .view()
            .is_empty()
    );
    block
        .commit_world_overlay_for_testing()
        .expect("publish registration");
    registered
}

fn certify(
    state: &State,
    barrier: &PrivateSettlementPrepareBarrierV1,
    keys: &[KeyPair],
) -> PrivateSettlementReceiptV1 {
    let world = state.world.view();
    let locks = CountedLocks {
        table: &world.private_settlement_staged_locks,
        reads: Cell::new(0),
    };
    validate_private_settlement_prepare_lock_registration_v1(
        &locks,
        &world.private_settlement_lock_counts,
        barrier,
        barrier.manifest.authority_context_height,
    )
    .expect("the complete committed lock set authorizes Commit");
    assert_eq!(locks.reads.get(), LOCK_ROWS + 1);
    let legs = barrier
        .deltas
        .iter()
        .zip(&barrier.prepare_certificates)
        .enumerate()
        .map(|(index, (delta, prepare))| {
            let authority = barrier
                .authority_catalog
                .authority_for_leg(&barrier.manifest, index)
                .unwrap();
            PrivateSettlementLegReceiptV1 {
                delta: delta.clone(),
                prepare: prepare.clone(),
                commit: certificate(
                    &barrier.manifest,
                    delta,
                    &authority,
                    keys,
                    PrivateSettlementPhaseV1::Commit,
                    barrier.prepared_bundle_digest,
                ),
            }
        })
        .collect();
    PrivateSettlementReceiptV1 {
        version: barrier.version,
        manifest: barrier.manifest.clone(),
        authority_catalog: barrier.authority_catalog.clone(),
        legs,
        finalized_height: barrier.manifest.expiry_height,
    }
}

fn abort(state: &State, barrier: &PrivateSettlementPrepareBarrierV1) {
    let manifest = &barrier.manifest;
    let mut block = state.block(header(manifest.expiry_height));
    let mut tx = block.transaction();
    // Commit certification has no financial effect. All locks are still live at expiry.
    assert_cut(&tx, barrier, Cut::Registered);
    let abort = PrivateSettlementAbortReceiptV1 {
        version: barrier.version,
        network_id: manifest.network_id,
        bundle_id: manifest.bundle_id,
        manifest_digest: manifest.manifest_digest().unwrap(),
        finalized_height: manifest.expiry_height,
        reason: PrivateSettlementAbortReasonV1::ParticipantRejected,
    };
    assert_eq!(
        tx.apply_private_settlement_abort_v1(abort),
        Ok(PrivateSettlementGlobalStateOutcomeV1::Applied)
    );
    assert_cut(&tx, barrier, Cut::Aborted);
    tx.apply();
    block
        .commit_world_overlay_for_testing()
        .expect("publish abort");
    assert_eq!(
        state
            .world
            .private_settlement_aborts
            .view()
            .get(&manifest.bundle_id),
        Some(&abort)
    );
}

fn finalize(
    state: &State,
    barrier: &PrivateSettlementPrepareBarrierV1,
    receipt: &PrivateSettlementReceiptV1,
) {
    let mut block = state.block(header(receipt.finalized_height));
    let mut tx = block.transaction();
    assert_cut(&tx, barrier, Cut::Registered);
    // Each leg's outputs appended to its pool's head as it is before this block.
    let appended = barrier
        .deltas
        .iter()
        .map(|delta| {
            let pool = PrivateSettlementPoolKeyV1::new(delta.route, delta.pool_id).unwrap();
            super::appended_head_v1(tx.world.private_settlement_pools.get(&pool).unwrap(), delta)
        })
        .collect::<Vec<_>>();
    assert_eq!(
        tx.apply_private_settlement_receipt_v1(receipt.clone()),
        Ok(PrivateSettlementGlobalStateOutcomeV1::Applied)
    );
    assert_cut(&tx, barrier, Cut::Finalized);
    tx.apply();
    {
        let published = state.world.view();
        assert!(
            published
                .private_settlement_receipts
                .get(&receipt.manifest.bundle_id)
                .is_none()
        );
        for delta in &barrier.deltas {
            assert_eq!(
                published.private_settlement_pool_head_v1(delta.route, delta.pool_id),
                Some((delta.anchor_epoch, delta.anchor_root))
            );
        }
    }
    block
        .commit_world_overlay_for_testing()
        .expect("publish all legs");
    let published = state.world.view();
    assert_eq!(
        published.private_settlement_receipt_v1(&receipt.manifest.bundle_id),
        Some(receipt)
    );
    for (delta, appended) in barrier.deltas.iter().zip(&appended) {
        assert_eq!(
            published.private_settlement_pool_head_v1(delta.route, delta.pool_id),
            Some(*appended)
        );
    }
}

fn expire_instead_of_finalizing(state: &State, barrier: &PrivateSettlementPrepareBarrierV1) {
    let last_live = barrier.manifest.expiry_height;
    // An uncommitted successor sees all releases while its parent retains all rows.
    {
        let mut block = state.block(header(last_live + 1));
        assert_cut(&block.transaction(), barrier, Cut::Open);
    }
    assert_eq!(
        state.world.private_settlement_staged_locks.view().len(),
        LOCK_ROWS
    );
    let mut block = state.block(header(last_live + 1));
    assert_cut(&block.transaction(), barrier, Cut::Open);
    block
        .commit_world_overlay_for_testing()
        .expect("publish expiry");
    assert!(
        state
            .world
            .private_settlement_staged_locks
            .view()
            .is_empty()
    );
}

#[test]
fn maximum_255_legs_register_commit_finalize_abort_and_expire() {
    let fixture = sidecar_fixture();
    let mut pools = PrivateSettlementGlobalStateV1::default();
    let (barrier, keys) = prepare_barrier(
        &mut pools,
        &fixture,
        1..=u8::try_from(ATOMIC_PRIVATE_SETTLEMENT_MAX_LEGS_V1).unwrap(),
        fixture.sidecar.manifest.expiry_height,
    );
    let state = fixture_node(pools, &barrier, &keys);
    assert_eq!(barrier.deltas.len(), 255);
    assert_eq!(LOCK_ROWS, 2_041);
    let registered = register(&state, &barrier);
    let receipt = certify(&state, &barrier, &keys);
    finalize(&state, &barrier, &receipt);

    // A real replacement restores all live locks, every original head, and both indexes.
    // Discarding it leaves the published financial state intact.
    {
        let mut replacement = state.block_and_revert(header(receipt.finalized_height));
        assert_cut(&replacement.transaction(), &barrier, Cut::Registered);
    }
    assert_eq!(
        state
            .world
            .private_settlement_receipts
            .view()
            .get(&barrier.manifest.bundle_id),
        Some(&receipt)
    );
    drop(state);

    // Publish the other mutually exclusive outcomes from the same exact registration.
    let aborted = fixture_node(registered.clone(), &barrier, &keys);
    abort(&aborted, &barrier);
    drop(aborted);
    let expired = fixture_node(registered, &barrier, &keys);
    expire_instead_of_finalizing(&expired, &barrier);
}
