//! Original-slot acquisition for ordinary, replacement and abandoned World operations.

use super::*;
use mv::{BlockMode, storage::StorageReadOnly};

#[test]
fn ordinary_and_replacement_transfer_the_same_generation_and_undo() {
    let table = Storage::<u64, u32>::from_iter([(5, 10)]);
    let mut ordinary = table.block_acquisition();
    ordinary.initialize_table(BlockMode::Ordinary);
    assert!(ordinary.is_initialized());
    let mut first = ordinary.take_block();
    assert!(!ordinary.is_initialized());
    assert!(first.belongs_to(&table));
    assert_eq!(first.mode(), BlockMode::Ordinary);
    assert_eq!(first.insert(5, 99), Some(10));
    assert_eq!(first.insert(6, 8), None);
    first.commit();
    let mut replacement = table.block_acquisition();
    replacement.initialize_table(BlockMode::Replace);
    let restored = replacement.take_block();
    assert_eq!(restored.mode(), BlockMode::Replace);
    assert!(restored.belongs_to(&table));
    assert_eq!(restored.get(&5), Some(&10));
    assert_eq!(restored.get(&6), None);
    drop(restored);
    assert_eq!(table.view().get(&5), Some(&99));
    assert_eq!(table.view().get(&6), Some(&8));
}

#[test]
fn repeated_initialization_preserves_the_aggregate_owned_slot_for_release() {
    use std::panic::{AssertUnwindSafe, catch_unwind};

    let table = Storage::<u64, u32>::from_iter([(1, 3)]);
    let mut slot = table.block_acquisition();
    slot.initialize_table(BlockMode::Ordinary);
    assert!(
        catch_unwind(AssertUnwindSafe(|| {
            slot.initialize_table(BlockMode::Replace);
        }))
        .is_err()
    );
    slot.release();
    assert!(!slot.is_initialized());
    drop(slot);
    let mut fresh = table.block_acquisition();
    fresh.initialize_table(BlockMode::Ordinary);
    assert_eq!(fresh.take_block().get(&1), Some(&3));
}

macro_rules! exercise_tables {
    ($($field:ident: ($key:ty, $value:ty),)*) => {
        $(
            #[test]
            fn $field() {
                let storage = Storage::<$key, $value>::new();
                let mut slot = storage.block_acquisition();
                slot.initialize_table(BlockMode::Ordinary);
                assert!(slot.is_initialized());
                let block = slot.take_block();
                assert!(block.belongs_to(&storage));
                assert_eq!(block.mode(), BlockMode::Ordinary);
                assert!(!slot.is_initialized());
            }
        )*
    };
}

model_tables!(exercise_tables);
derived_tables!(exercise_tables);
