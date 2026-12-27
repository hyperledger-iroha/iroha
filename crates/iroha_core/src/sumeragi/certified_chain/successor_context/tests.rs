//! Real successor history retains canonical sources and original refusal owners across retries.

use super::*;
use crate::{
    state::{World, WorldReadOnly},
    sumeragi::test_chain::{CertifiedTestChain, TestChainConfig},
};
use iroha_allocation::{AllocationRefusal, release::ReleaseRegistration};
use iroha_data_model::block::SharedSignedBlock;
use std::task::{Context, Poll, Waker};

fn chain() -> CertifiedTestChain {
    CertifiedTestChain::start(TestChainConfig::new(World::new(), 1_000)).unwrap()
}

fn context(
    chain: &CertifiedTestChain,
    time: u64,
) -> (IrohaHeader, GlobalThresholdBeaconPulseContextV1) {
    let proposal = chain.proposal(Some(time), Vec::new());
    let header = proposal.header();
    let view = chain.state().view();
    let tip = view.native_execution_tip().unwrap();
    let current = &view
        .world()
        .consensus_schedule()
        .ready(header.height().get())
        .unwrap()
        .epoch;
    (
        header,
        GlobalThresholdBeaconPulseContextV1 {
            instance: chain.instance().0,
            epoch: current.authorization.epoch,
            epoch_context_id: current.context_id().unwrap(),
            parent_consensus_hash: tip.core_hash().0,
            parent_result: tip.result().0,
        },
    )
}

fn pointers(owner: &SuccessorContextPreparation) -> [usize; 4] {
    let parent = owner.parent.as_ref().unwrap();
    [
        parent
            .carrier
            .acquisition
            .bytes_for_test()
            .unwrap()
            .as_slice()
            .as_ptr() as usize,
        std::ptr::from_ref::<SignedBlock>(parent.carrier.body.as_ref().unwrap().block()) as usize,
        parent
            .frame
            .committed
            .as_ref()
            .map_or(0, |slot| slot.as_slice().as_ptr() as usize),
        owner.genesis.as_ref().map_or(0, |genesis| {
            genesis
                .acquisition
                .bytes_for_test()
                .unwrap()
                .as_slice()
                .as_ptr() as usize
        }),
    ]
}

#[test]
fn portable_successor_context_authenticates_exact_parent_and_retains_refused_preparation() {
    std::thread::Builder::new()
        .stack_size(32 * 1024 * 1024)
        .spawn(|| {
            let fixture = crate::snapshot::tests::transferred_checkpoint_fixture();
            let view = fixture.restored.view();
            let header = fixture.source.committed(3).block().header();
            let tip = view.native_execution_tip().unwrap();
            let current = &view.world().consensus_schedule().ready(3).unwrap().epoch;
            let expected = GlobalThresholdBeaconPulseContextV1 {
                instance: fixture.source.instance().0,
                epoch: current.authorization.epoch,
                epoch_context_id: current.context_id().unwrap(),
                parent_consensus_hash: tip.core_hash().0,
                parent_result: tip.result().0,
            };
            let mut owner = SuccessorContextPreparation::default();
            owner.authenticate(&view, &header, &expected).unwrap();
            assert!(
                owner.parent.is_none() && owner.genesis.is_none(),
                "portable context cannot manufacture a native parent carrier"
            );
            let retained = owner.portable_parent.as_ref().unwrap().checkpoint().clone();
            let mut changed = expected;
            changed.parent_result[0] ^= 1;
            assert!(owner.recheck(&view, &header, &changed).is_err());
            let refused = norito::core::with_decode_limits_scope(
                norito::DecodeLimits::new(usize::MAX, 0, usize::MAX, usize::MAX, 128),
                || owner.recheck(&view, &header, &expected),
            );
            assert!(matches!(refused, Err(ExecutionAttemptError::Deferred(_))));
            assert_eq!(
                owner
                    .portable_parent
                    .as_ref()
                    .unwrap()
                    .checkpoint()
                    .header(),
                retained.header()
            );
            owner.authenticate(&view, &header, &expected).unwrap();
            schedule::authenticate_successor_context(&view, &header, &expected).unwrap();
            assert!(schedule::authenticate_successor_context(&view, &header, &changed).is_err());
            assert!(
                fixture
                    .kura
                    .native_frame_read(2, tip.iroha_hash())
                    .unwrap()
                    .is_none()
            );
        })
        .unwrap()
        .join()
        .unwrap_or_else(|error| std::panic::resume_unwind(error));
}

#[test]
fn successor_context_reuses_original_parent_and_genesis_at_full_pool_capacity() {
    let _retirement = crossbeam_epoch::pin();
    for parent_height in [1, 2] {
        let mut chain = chain();
        if parent_height == 2 {
            chain.commit_at(2_000, Vec::new());
        }
        let (header, expected) = context(&chain, (parent_height + 1) * 1_000);
        let view = chain.state().view();
        let pool = view.execution_budget();
        let baseline = pool.reserved_bytes();
        let mut original = SuccessorContextPreparation::default();
        original.authenticate(&view, &header, &expected).unwrap();
        let backing = pointers(&original);
        let retained = pool.reserved_bytes();
        assert!(retained > baseline);
        if parent_height == 1 {
            assert!(original.genesis.is_none());
            assert!(
                SharedSignedBlock::ptr_eq(
                    original.parent.as_ref().unwrap().frame.committed().block(),
                    original.genesis_authentication.as_ref().unwrap().genesis(),
                ),
                "genesis receipt and signed-body authentication must share the original physical carrier"
            );
        } else {
            assert_ne!(backing[0], backing[3]);
        }
        let held = pool
            .try_reserve_bytes(pool.limit_bytes() - retained)
            .unwrap();
        original.recheck(&view, &header, &expected).unwrap();
        original.authenticate(&view, &header, &expected).unwrap();
        assert_eq!(pointers(&original), backing);
        assert_eq!(pool.reserved_bytes(), pool.limit_bytes());
        drop(held);
        drop(original);
        assert_eq!(
            pool.reserved_bytes(),
            baseline,
            "cancellation refunds every original prepared stage"
        );
    }
}

#[test]
fn successor_context_late_receipt_refusal_retains_raw_source_without_self_wake() {
    let _retirement = crossbeam_epoch::pin();
    let chain = chain();
    let (header, expected) = context(&chain, 2_000);
    let view = chain.state().view();
    let pool = view.execution_budget();
    let baseline = pool.reserved_bytes();
    // Measure the actual canonical carrier's admitted children, excluding the receipt.
    let captured = Original::capture(&view).unwrap();
    let mut carrier = Carrier::new(&captured, 1, captured.genesis).unwrap();
    carrier.complete().unwrap();
    let carrier_bytes = pool.reserved_bytes() - baseline;
    drop(carrier);
    drop(captured);
    assert_eq!(pool.reserved_bytes(), baseline);
    let watch = AllocationBudget::new(ReleaseRegistration::allocation_layout().size());
    let mut credit = watch
        .try_reserve(ReleaseRegistration::allocation_layout())
        .unwrap();
    let mut registration = ReleaseRegistration::from_reservation(&mut credit).unwrap();
    registration.bind_thread(std::thread::current());
    let held = pool
        .try_reserve_bytes(pool.limit_bytes() - baseline - carrier_bytes)
        .unwrap();
    let mut original = SuccessorContextPreparation::default();
    let Err(ExecutionAttemptError::Deferred(refusal)) =
        original.authenticate(&view, &header, &expected)
    else {
        panic!("the actual parent receipt must refuse after the original canonical carrier fits");
    };
    let Some(AllocationRefusal::Capacity {
        requested_bytes,
        release,
        ..
    }) = refusal.allocation_refusal()
    else {
        panic!("the original finite-pool receipt refusal must survive");
    };
    assert_eq!(
        *requested_bytes,
        std::alloc::Layout::array::<CommittedBlock>(1)
            .unwrap()
            .size()
    );
    assert_eq!(
        registration.poll_wait(release, &mut Context::from_waker(Waker::noop())),
        Poll::Pending
    );
    let backing = pointers(&original);
    assert!(!original.parent.as_ref().unwrap().complete);
    assert_eq!(pool.reserved_bytes(), pool.limit_bytes());
    drop(held);
    assert_eq!(
        registration.poll_wait(release, &mut Context::from_waker(Waker::noop())),
        Poll::Ready(())
    );
    original.authenticate(&view, &header, &expected).unwrap();
    let completed = pointers(&original);
    assert_eq!(
        &completed[..2],
        &backing[..2],
        "retry must retain the same canonical source and body"
    );
    drop(refusal);
    drop(original);
    assert_eq!(pool.reserved_bytes(), baseline);
}

#[test]
fn successor_context_physical_refusal_retains_original_raw_carrier_and_allocator_cause() {
    let _retirement = crossbeam_epoch::pin();
    let chain = chain();
    let (header, expected) = context(&chain, 2_000);
    let view = chain.state().view();
    let pool = view.execution_budget();
    let baseline = pool.reserved_bytes();
    let mut original = SuccessorContextPreparation::default();
    let layout = SharedSignedBlock::allocation_layout();
    let (result, actual) = crate::test_allocations::refuse_one_layout_during(layout, || {
        original.authenticate(&view, &header, &expected)
    });
    assert!(actual);
    let Err(ExecutionAttemptError::Deferred(refusal)) = result else {
        panic!("actual parent shell allocator refusal remains local");
    };
    assert!(
        matches!(refusal.allocator_refusal().unwrap().shared_from_charge_error(),
        Some(iroha_allocation::SharedFromChargeError::Allocator { layout: actual }) if *actual == layout)
    );
    assert!(refusal.allocation_refusal().is_none());
    let raw = original
        .parent
        .as_ref()
        .unwrap()
        .carrier
        .acquisition
        .bytes_for_test()
        .unwrap()
        .as_slice()
        .as_ptr();
    let occupied = pool.reserved_bytes();
    assert!(occupied >= baseline + layout.size());
    original.authenticate(&view, &header, &expected).unwrap();
    assert_eq!(
        original
            .parent
            .as_ref()
            .unwrap()
            .carrier
            .acquisition
            .bytes_for_test()
            .unwrap()
            .as_slice()
            .as_ptr(),
        raw
    );
    drop(refusal);
    drop(original);
    assert_eq!(pool.reserved_bytes(), baseline);
}

#[test]
fn successor_context_rechecks_current_cut_pool_source_and_every_context_field() {
    let _retirement = crossbeam_epoch::pin();
    let mut chain = chain();
    let (header, expected) = context(&chain, 2_000);
    let view = chain.state().view();
    let pool = view.execution_budget();
    let mut original = SuccessorContextPreparation::default();
    original.authenticate(&view, &header, &expected).unwrap();
    let backing = pointers(&original);
    for field in 0..5 {
        let mut changed = expected;
        match field {
            0 => changed.instance[0] ^= 1,
            1 => changed.epoch = changed.epoch.saturating_add(1),
            2 => changed.epoch_context_id[0] ^= 1,
            3 => changed.parent_consensus_hash[0] ^= 1,
            _ => changed.parent_result[0] ^= 1,
        }
        let ordinary =
            schedule::authenticate_successor_context(&view, &header, &changed).unwrap_err();
        let retained = original.recheck(&view, &header, &changed).unwrap_err();
        assert_eq!(
            ordinary.to_string(),
            retained.to_string(),
            "same policy predicate and error order for field {field}"
        );
    }
    let foreign_pool = AllocationBudget::new(pool.limit_bytes());
    let saved = std::mem::replace(
        &mut original.original.as_mut().unwrap().budget,
        foreign_pool.clone(),
    );
    assert!(matches!(
        original.recheck(&view, &header, &expected),
        Err(ExecutionAttemptError::Rejected(
            schedule::ScheduleError::CommittedSource(_)
        ))
    ));
    original.original.as_mut().unwrap().budget = saved;
    assert_eq!(foreign_pool.reserved_bytes(), 0);
    assert_eq!(pointers(&original), backing);
    let mut store = crate::kura::BlockStore::new(crate::kura::Kura::canonical_storage_path(
        &chain.kura().store_root(),
    ));
    let slot = store.read_block_index(0).unwrap();
    store
        .write_block_index(0, slot.start + 1, slot.length)
        .unwrap();
    assert!(
        original.recheck(&view, &header, &expected).is_err(),
        "changed physical slot cannot reuse captured authority"
    );
    store.write_block_index(0, slot.start, slot.length).unwrap();
    original.recheck(&view, &header, &expected).unwrap();
    assert_eq!(pointers(&original), backing);
    drop(view);
    chain.commit_at(2_000, Vec::new());
    let (next_header, next_context) = context(&chain, 3_000);
    let next = chain.state().view();
    assert!(
        matches!(
            original.recheck(&next, &next_header, &next_context),
            Err(ExecutionAttemptError::Rejected(
                schedule::ScheduleError::CommittedSource(_)
            ))
        ),
        "a new State cut must not reuse the earlier original preparation"
    );
    assert_eq!(pointers(&original), backing);
}

#[test]
fn successor_context_incomplete_or_wrong_header_precedes_history_admission() {
    let chain = chain();
    let (header, expected) = context(&chain, 2_000);
    let view = chain.state().view();
    let pool = view.execution_budget();
    let mut original = SuccessorContextPreparation::default();
    assert!(original.recheck(&view, &header, &expected).is_err());
    let wrong = chain.committed(1).block().header();
    let baseline = pool.reserved_bytes();
    let held = pool
        .try_reserve_bytes(pool.limit_bytes() - baseline)
        .unwrap();
    let ordinary = schedule::authenticate_successor_context(&view, &wrong, &expected).unwrap_err();
    let retained = original.authenticate(&view, &wrong, &expected).unwrap_err();
    assert_eq!(ordinary.to_string(), retained.to_string());
    assert!(original.original.is_none() && original.parent.is_none());
    drop(held);
}

fn chain_at_height_three() -> CertifiedTestChain {
    let mut chain = chain();
    chain.commit_at(2_000, Vec::new());
    chain.commit_at(3_000, Vec::new());
    chain
}

#[test]
fn successor_context_adopts_the_parent_service_body_without_a_second_read() {
    let _retirement = crossbeam_epoch::pin();
    let chain = chain_at_height_three();
    let (header, expected) = context(&chain, 4_000);
    let view = chain.state().view();
    let mut donor = crate::sumeragi::certified_chain::ParentServicePreparation::default();
    donor.prepare(&view, 3).unwrap();
    let donated = donor.completed_parent().unwrap().1.clone();
    let signed = donor.completed_genesis().unwrap().1.block().clone();
    let proposal = donated
        .proposal_identity()
        .expect("measured parent proposal");
    let executed = donated.block().executed_block_wire_identity().unwrap();

    let mut adopting = SuccessorContextPreparation::default();
    adopting.adopt_parent(&donor);
    assert!(adopting.adopted_parent.is_some());
    adopting.authenticate(&view, &header, &expected).unwrap();
    assert!(
        adopting.adopted_parent.is_none(),
        "prepare consumes the adoption"
    );
    let parent = adopting.parent.as_ref().unwrap();
    let adopted = parent.carrier.body.as_ref().unwrap();
    assert!(
        SharedSignedBlock::ptr_eq(adopted.block(), donated.block()),
        "successor authentication must use the body the parent service decoded"
    );
    assert_eq!(adopted.proposal_identity(), Some(proposal));
    assert_eq!(adopted.executed_identity().unwrap(), executed);
    assert!(
        parent.carrier.acquisition.bytes_for_test().is_none(),
        "an adopted parent frame is not read again"
    );
    let genesis = adopting.genesis.as_ref().unwrap();
    assert!(genesis.acquisition.bytes_for_test().is_none());
    assert!(SharedSignedBlock::ptr_eq(
        genesis.body.as_ref().unwrap().block(),
        &signed
    ));
    assert!(
        SharedSignedBlock::ptr_eq(
            adopting.genesis_authentication.as_ref().unwrap().genesis(),
            &signed
        ),
        "the successor must admit its own policy read on the same signed body"
    );
    adopting.recheck(&view, &header, &expected).unwrap();
    adopting.authenticate(&view, &header, &expected).unwrap();
    adopting.adopt_parent(&donor);
    assert!(
        adopting.adopted_parent.is_none(),
        "nothing is adopted once the parent acquisition exists"
    );

    // Adopting and reading preparations reach the same verdicts.
    let mut reading = SuccessorContextPreparation::default();
    reading.authenticate(&view, &header, &expected).unwrap();
    assert!(!SharedSignedBlock::ptr_eq(
        reading.genesis_authentication.as_ref().unwrap().genesis(),
        &signed
    ));
    let carrier = &reading.parent.as_ref().unwrap().carrier;
    assert!(carrier.acquisition.bytes_for_test().is_some());
    let measured = carrier.body.as_ref().unwrap();
    assert!(!SharedSignedBlock::ptr_eq(
        measured.block(),
        donated.block()
    ));
    assert_eq!(measured.proposal_identity(), Some(proposal));
    assert_eq!(measured.executed_identity().unwrap(), executed);
    let mut changed = expected;
    changed.parent_result[0] ^= 1;
    assert!(adopting.recheck(&view, &header, &changed).is_err());
    assert!(reading.recheck(&view, &header, &changed).is_err());
    let wrong = chain.committed(1).block().header();
    assert_eq!(
        adopting
            .recheck(&view, &wrong, &expected)
            .unwrap_err()
            .to_string(),
        reading
            .recheck(&view, &wrong, &expected)
            .unwrap_err()
            .to_string()
    );
}

#[test]
fn successor_context_reads_its_own_parent_when_the_donor_owns_another_chain() {
    let _retirement = crossbeam_epoch::pin();
    let foreign = chain_at_height_three();
    let foreign_view = foreign.state().view();
    let mut donor = crate::sumeragi::certified_chain::ParentServicePreparation::default();
    donor.prepare(&foreign_view, 3).unwrap();
    let chain = chain_at_height_three();
    let (header, expected) = context(&chain, 4_000);
    let view = chain.state().view();
    let mut owner = SuccessorContextPreparation::default();
    owner.adopt_parent(&donor);
    owner.authenticate(&view, &header, &expected).unwrap();
    assert!(owner.adopted_parent.is_none());
    let parent = owner.parent.as_ref().unwrap();
    assert!(!SharedSignedBlock::ptr_eq(
        parent.carrier.body.as_ref().unwrap().block(),
        donor.completed_parent().unwrap().1.block()
    ));
    assert!(
        parent.carrier.acquisition.bytes_for_test().is_some(),
        "a foreign carrier is discarded and the own parent frame is read"
    );
    assert!(
        owner
            .genesis
            .as_ref()
            .unwrap()
            .acquisition
            .bytes_for_test()
            .is_some()
    );
    assert!(!SharedSignedBlock::ptr_eq(
        owner.genesis_authentication.as_ref().unwrap().genesis(),
        donor.completed_genesis().unwrap().1.block()
    ));
}

#[test]
fn successor_context_rechecks_adopted_genesis_slot_before_use_and_on_lend() {
    let _retirement = crossbeam_epoch::pin();
    let chain = chain_at_height_three();
    let (header, expected) = context(&chain, 4_000);
    let view = chain.state().view();
    let pool = view.execution_budget();
    let baseline = pool.reserved_bytes();
    let mut donor = ParentServicePreparation::default();
    donor.prepare(&view, 3).unwrap();
    let signed = donor.completed_genesis().unwrap().1.block().clone();
    let mut owner = SuccessorContextPreparation::default();
    owner.adopt_parent(&donor);
    drop(donor);

    let mut store = crate::kura::BlockStore::new(crate::kura::Kura::canonical_storage_path(
        &chain.kura().store_root(),
    ));
    let slot = store.read_block_index(0).unwrap();
    store
        .write_block_index(0, slot.start + 1, slot.length)
        .unwrap();
    assert!(owner.authenticate(&view, &header, &expected).is_err());
    assert!(owner.genesis_authentication.is_none());
    store.write_block_index(0, slot.start, slot.length).unwrap();
    owner.authenticate(&view, &header, &expected).unwrap();
    assert!(SharedSignedBlock::ptr_eq(
        owner.genesis_authentication.as_ref().unwrap().genesis(),
        &signed
    ));
    store
        .write_block_index(0, slot.start + 1, slot.length)
        .unwrap();
    assert!(owner.recheck(&view, &header, &expected).is_err());
    store.write_block_index(0, slot.start, slot.length).unwrap();
    owner.recheck(&view, &header, &expected).unwrap();
    drop(signed);
    drop(owner);
    assert_eq!(pool.reserved_bytes(), baseline);
}

#[test]
fn successor_context_metered_retry_acquires_genesis_after_parent_receipt_refusal() {
    let _retirement = crossbeam_epoch::pin();
    let chain = chain_at_height_three();
    let (header, expected) = context(&chain, 4_000);
    let view = chain.state().view();
    let pool = view.execution_budget();
    let mut donor = ParentServicePreparation::default();
    donor.prepare(&view, 3).unwrap();
    let mut owner = SuccessorContextPreparation::default();
    owner.adopt_parent(&donor);
    let held = pool
        .try_reserve_bytes(pool.limit_bytes() - pool.reserved_bytes())
        .unwrap();
    assert!(matches!(
        owner.authenticate(&view, &header, &expected),
        Err(ExecutionAttemptError::Deferred(_))
    ));
    assert!(!owner.parent.as_ref().unwrap().complete);
    assert!(owner.offered_genesis_len.is_some());
    assert!(owner.genesis_authentication.is_none());
    drop(held);

    // The budget began after the offer. The successor must now use the normal codec.
    norito::with_decode_limits_scope(
        norito::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, usize::MAX, 128),
        || owner.authenticate(&view, &header, &expected),
    )
    .unwrap();
    assert!(
        owner
            .genesis
            .as_ref()
            .unwrap()
            .acquisition
            .bytes_for_test()
            .is_some()
    );
    assert!(!SharedSignedBlock::ptr_eq(
        owner.genesis_authentication.as_ref().unwrap().genesis(),
        donor.completed_genesis().unwrap().1.block()
    ));
    owner.adopt_parent(&donor);
    owner.authenticate(&view, &header, &expected).unwrap();
    assert!(
        owner
            .genesis
            .as_ref()
            .unwrap()
            .acquisition
            .bytes_for_test()
            .is_some()
    );
}

#[test]
fn successor_context_adopted_measurements_obey_enclosing_codec_limits() {
    let _retirement = crossbeam_epoch::pin();
    let chain = chain_at_height_three();
    let (header, expected) = context(&chain, 4_000);
    let view = chain.state().view();
    let mut donor = ParentServicePreparation::default();
    donor.prepare(&view, 3).unwrap();
    let mut owner = SuccessorContextPreparation::default();
    owner.adopt_parent(&donor);
    drop(donor);
    let frame = owner
        .adopted_parent
        .as_ref()
        .unwrap()
        .body
        .as_ref()
        .unwrap();
    let proposal = frame.proposal_identity().expect("adopted receipt");
    norito::with_decode_limits_scope(norito::canonical_decode_limits(proposal.0), || {
        assert!(frame.proposal_identity().is_none());
    });
    let limits = norito::core::EncodeWorkLimits {
        max_frame_bytes: usize::MAX,
        max_byte_visits: 0,
        max_operations: usize::MAX,
        max_depth: usize::MAX,
    };
    let result = norito::core::with_bounded_encode_work(limits, || {
        assert!(frame.proposal_identity().is_none());
        frame.executed_identity()
    });
    assert!(matches!(
        result,
        Err(norito::core::BoundedEncodeWorkError::Refused(
            norito::core::EncodeWorkRefusal::ByteVisits
        ))
    ));
    assert_eq!(frame.proposal_identity(), Some(proposal));
    owner.authenticate(&view, &header, &expected).unwrap();
}

#[test]
fn successor_context_corrupt_parent_cannot_supply_measurements() {
    let _retirement = crossbeam_epoch::pin();
    let chain = chain_at_height_three();
    let (header, expected) = context(&chain, 4_000);
    let view = chain.state().view();
    let height = NonZeroUsize::new(3).unwrap();
    chain.kura().corrupt_native_frame_for_test(height);
    let mut donor = ParentServicePreparation::default();
    assert!(matches!(
        donor.prepare(&view, 3),
        Err(ParentServiceError::NativeSource(_))
    ));
    assert!(donor.completed_parent().is_none());
    let mut owner = SuccessorContextPreparation::default();
    owner.adopt_parent(&donor);
    assert!(owner.adopted_parent.is_none());
    assert!(matches!(
        owner.authenticate(&view, &header, &expected),
        Err(ExecutionAttemptError::Rejected(
            schedule::ScheduleError::CommittedSource(_)
        ))
    ));
    assert!(owner.parent.as_ref().unwrap().carrier.body.is_none());
    chain.kura().corrupt_native_frame_for_test(height);
    SuccessorContextPreparation::default()
        .authenticate(&view, &header, &expected)
        .unwrap();
}
