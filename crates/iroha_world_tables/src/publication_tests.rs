//! Real refusal, recovery and publication using the ordinary World slot operations.

use super::*;
use mv::{
    BlockCapture, BlockResumption, BlockSuspension, PublicationPreparationError,
    storage::{BlockPublicationSlot, StorageReadOnly},
};

#[test]
fn suspension_contention_retains_original_pair_through_attached_publication() {
    let table = Storage::<u64, u32>::from_iter([(5, 10)]);
    let mut block = table.block();
    block.insert(5, 99);
    let id = block.publication_identity();
    let value = std::ptr::from_ref(block.get(&5).unwrap());
    let mut suspension = block.suspension_slot();
    suspension.suspend();
    let (original, cleanup) = suspension.into_suspended();
    drop(cleanup);

    let held = table.block();
    let mut refused = original.resumption_slot(&table);
    assert!(matches!(
        refused.try_resume_table(),
        Err(PublicationPreparationError::Busy(_))
    ));
    let original = refused.recover_suspended();
    drop((held, refused));
    let mut retry = original.resumption_slot(&table);
    retry.try_resume_table().unwrap();
    let mut block = retry.take_block();
    assert_eq!(block.publication_identity(), id);
    assert_eq!(std::ptr::from_ref(block.get(&5).unwrap()), value);
    assert_eq!(block.get_before_block(&5), Some(&10));
    block.insert(5, 100);
    let mut slot = block.publication_slot();
    slot.prepare_attached_table();
    slot.publish_table();
    drop((slot, retry));
    assert_eq!(table.view().get(&5), Some(&100));
    assert_eq!(table.block_and_revert().get(&5), Some(&10));
}

#[test]
fn wrong_target_preserves_frozen_replacement_and_its_real_undo() {
    let table = Storage::<u64, u32>::from_iter([(1, 7)]);
    let foreign = Storage::<u64, u32>::from_iter([(1, 7)]);
    let mut tip = table.block();
    tip.insert(1, 8);
    tip.commit();
    let mut replacement = table.block_and_revert();
    assert_eq!(replacement.get(&1), Some(&7));
    replacement.insert(1, 9);
    let id = replacement.publication_identity();
    let mut capture = replacement.capture_slot();
    capture.try_capture(|_| Ok::<_, ()>(())).unwrap();
    let (original, cleanup) = capture.into_detached();
    drop(cleanup);
    let mut refused = BlockPublicationSlot::from_frozen(original, &foreign);
    assert_eq!(
        refused.try_prepare_frozen_table(),
        Err(PublicationPreparationError::Changed)
    );
    let original = refused.recover_frozen_table();
    drop(refused);
    assert_eq!(original.publication_identity(), id);
    assert_eq!(table.view().get(&1), Some(&8));
    assert_eq!(foreign.view().get(&1), Some(&7));
    let mut retry = BlockPublicationSlot::from_frozen(original, &table);
    retry.try_prepare_frozen_table().unwrap();
    retry.publish_table();
    drop(retry);
    assert_eq!(table.view().get(&1), Some(&9));
    assert_eq!(table.block_and_revert().get(&1), Some(&7));
}
