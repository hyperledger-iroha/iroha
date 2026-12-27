//! Retry one sponsor-signed account settlement after admission and execution pressure.
use super::*;
use crate::{
    private_settlement::carrier::signed_private_settlement_carrier_binding_v1,
    smartcontracts::Execute as _,
    state::{StateBlockStartError, StateStorageAdmissionError, StateTransaction},
};
use iroha_data_model::{
    block::BlockHeader, escrow::AssetEscrowStatus, transaction::TransactionBuilder,
};
use std::task::{Context, Waker};

/// No policy change or simulated block failure. Occupy and release the remaining
/// credits of the same State that currently owns both funding locks.
fn refuse_until_release(component: &AccountBridgeComponentV1, header: BlockHeader) {
    let state = &component.state;
    state.ensure_da_indexes_hydrated().unwrap();
    let pool = state.ivm_execution_budget();
    let before = pool.reserved_bytes();
    let mut registration = crate::unit_test_support::release_registration(&pool);
    let held = pool
        .try_reserve_bytes(pool.limit_bytes() - pool.reserved_bytes())
        .unwrap();
    let generation = state.state_view_generation();
    assert_eq!(pool.reserved_bytes(), pool.limit_bytes());
    let Err(StateBlockStartError::Storage(StateStorageAdmissionError::World(
        mv::storage::AdmittedStorageError::Allocation(
            iroha_allocation::AllocationRefusal::Capacity { release, .. },
        ),
    ))) = state.try_block(header)
    else {
        panic!("the original World pool must report temporary capacity refusal")
    };
    let mut cx = Context::from_waker(Waker::noop());
    assert!(registration.poll_wait(&release, &mut cx).is_pending());
    drop(held);
    assert!(registration.poll_wait(&release, &mut cx).is_ready());
    drop(registration);
    assert_eq!(pool.reserved_bytes(), before);
    assert_eq!(state.state_view_generation(), generation);
}

/// Decode both the registered and the settled World. Reconstruct the derived
/// indexes from the actual stored tables, with no new tip or execution authority.
fn check_restored_cut(component: &AccountBridgeComponentV1, settled: bool) {
    let original = &component.state.world;
    let restored = crate::state::deserialize::decode_world_component_for_testing(original)
        .expect("registered account settlement World restores");
    macro_rules! same_rows {
        ($($field:ident),+ $(,)?) => {$(
            assert!(restored.$field.view().iter().eq(original.$field.view().iter()), stringify!($field));
        )+};
    }
    same_rows!(
        assets,
        asset_escrows,
        private_settlement_governance,
        private_settlement_pools,
        private_settlement_roots,
        private_settlement_nullifiers,
        private_settlement_outputs,
        private_settlement_recipient_index,
        private_settlement_staged_locks,
        private_settlement_lock_counts,
        private_settlement_lock_expiries,
        private_settlement_receipts,
        private_settlement_aborts,
    );
    assert_eq!(
        restored.private_settlement_staged_locks.view().is_empty(),
        settled
    );
    assert_eq!(
        restored.private_settlement_lock_counts.view().is_empty(),
        settled
    );
    assert_eq!(
        restored.private_settlement_lock_expiries.view().is_empty(),
        settled
    );
    assert_eq!(
        restored.private_settlement_receipts.view().len(),
        usize::from(settled)
    );
    assert!(restored.private_settlement_aborts.view().is_empty());
}

fn check_payment(
    component: &AccountBridgeComponentV1,
    tx: &StateTransaction<'_, '_>,
    expected: &PrivateSettlementGlobalStateV1,
    paid: bool,
) {
    assert_eq!(component.pinned(tx), [!paid; 2]);
    assert_eq!(
        component.balances(tx),
        quantities(if paid {
            [300, 200, 800, 700]
        } else {
            [300, 200, 0, 0]
        })
    );
    assert_eq!(&private_settlement_transaction_snapshot(tx), expected);
    for row in 0..2 {
        let escrow = tx.world.asset_escrows.get(&component.lock_id(row)).unwrap();
        let custody =
            AccountBridgeComponentV1::balance(tx, &escrow.asset_definition, &escrow.custody);
        if paid {
            assert!(custody.is_zero());
            assert_eq!(escrow.status, AssetEscrowStatus::DrawnDown);
            assert!(escrow.remaining_amount.is_zero());
        } else {
            assert_eq!(custody, component.plan.debits[row].quantity);
            assert_eq!(escrow.status, AssetEscrowStatus::Locked);
            assert_eq!(escrow.remaining_amount, component.plan.debits[row].quantity);
        }
    }
}

/// Compute both complete financial images before the first refused attempt.
fn payment_images(
    component: &AccountBridgeComponentV1,
    header: BlockHeader,
) -> (
    PrivateSettlementGlobalStateV1,
    PrivateSettlementGlobalStateV1,
) {
    let bundle = component.receipt.manifest.bundle_id;
    let height = component.receipt.finalized_height;
    let registered = {
        let mut block = component.state.try_block(header).unwrap();
        let tx = block.transaction_for_fastpq_testing(Hash::new(b"inspect registered plan"));
        assert_eq!(
            tx.private_settlement_prepare_barrier_v1(&bundle),
            Some(&component.register().barrier)
        );
        private_settlement_transaction_snapshot(&tx)
    };
    let mut expected = registered.clone();
    assert_eq!(
        expected
            .apply_receipt(component.receipt.clone(), height)
            .unwrap(),
        PrivateSettlementGlobalStateOutcomeV1::Applied
    );
    assert_eq!(
        (
            expected.nullifiers.len(),
            expected.outputs.len(),
            expected.recipient_index.len()
        ),
        (4, 6, 6)
    );
    (registered, expected)
}

#[test]
fn registered_account_payment_survives_local_pressure_and_commits_once() {
    // As in the checkpoint tests, decoding the World while retaining an entire
    // State overlay needs more stack than a default debug test thread supplies.
    std::thread::Builder::new()
        .name("registered-account-recovery".into())
        .stack_size(32 * 1024 * 1024)
        .spawn(|| {
            // Prevent concurrent reclamation from changing the pool baseline.
            let _retirement = crossbeam_epoch::pin();
            exercise_recovery(&account_bridge_component_v1(None));
        })
        .unwrap()
        .join()
        .unwrap_or_else(|error| std::panic::resume_unwind(error));
}

fn exercise_recovery(component: &AccountBridgeComponentV1) {
    let height = component.receipt.finalized_height;
    let header = BlockHeader::new(
        height.try_into().unwrap(),
        None,
        None,
        2 * ACCOUNT_BRIDGE_LOCK_EXPIRY_MS_V1,
        0,
    );
    component.register_committed(height - 1);
    check_restored_cut(component, false);
    let finalize = component.finalize();
    let sponsor = component.receipt.manifest.sponsor();
    let mut builder = TransactionBuilder::new(
        component.receipt.manifest.network_id,
        sponsor.clone(),
        component.receipt.manifest.public_fee_intent.clone(),
    )
    .with_instructions([finalize.clone()]);
    builder.set_creation_time(std::time::Duration::from_millis(
        2 * ACCOUNT_BRIDGE_LOCK_EXPIRY_MS_V1,
    ));
    builder.set_nonce(std::num::NonZeroU32::new(8).unwrap());
    let signed = builder.sign(component.sponsor.private_key());
    let bind = |tx: &mut StateTransaction<'_, '_>| {
        tx.bind_private_settlement_carrier_v1(
            signed_private_settlement_carrier_binding_v1(&signed).unwrap(),
        );
    };
    let (registered, expected) = payment_images(component, header);
    refuse_until_release(component, header);
    {
        let mut block = component.state.try_block(header).unwrap();
        let mut tx = block.transaction_for_fastpq_testing(signed.hash().into());
        check_payment(component, &tx, &registered, false);
        bind(&mut tx);
        let limits = norito::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, 0, usize::MAX);
        assert!(
            norito::with_decode_limits_scope(limits, || finalize.clone().execute(sponsor, &mut tx))
                .is_err()
        );
        let original = tx
            .take_execution_deferral()
            .expect("local refusal must remain retryable");
        assert!(original.decode_refusal().is_some());
        assert!(tx.is_execution_deferred());
        check_payment(component, &tx, &registered, false);
    }
    // Lose the first fully executed overlay before publication. Reusing the same
    // signed transaction on the next attempt must recover the exact same writes.
    for publish in [false, true] {
        check_restored_cut(component, false);
        let mut block = component.state.try_block(header).unwrap();
        let mut tx = block.transaction_for_fastpq_testing(signed.hash().into());
        check_payment(component, &tx, &registered, false);
        bind(&mut tx);
        finalize.clone().execute(sponsor, &mut tx).unwrap();
        check_payment(component, &tx, &expected, true);
        tx.apply();
        {
            let mut replay = block.transaction();
            assert_eq!(
                replay.apply_private_settlement_receipt_v1(component.receipt.clone()),
                Err(PrivateSettlementGlobalStateErrorV1::Replay)
            );
            check_payment(component, &replay, &expected, true);
        }
        if publish {
            block.commit_world_overlay_for_testing().unwrap();
        }
    }
    check_restored_cut(component, true);
    // Re-executing the signed instruction at the next height would construct
    // a different receipt. It must not redeem the already consumed funding.
    let mut block = component.block_at(height + 1, 2 * ACCOUNT_BRIDGE_LOCK_EXPIRY_MS_V1);
    let mut tx = block.transaction_for_fastpq_testing(signed.hash().into());
    bind(&mut tx);
    assert!(finalize.execute(sponsor, &mut tx).is_err());
    assert!(!tx.is_execution_deferred());
    check_payment(component, &tx, &expected, true);
}
