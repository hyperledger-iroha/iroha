//! Lock, poison and predecessor rules of the history publication cell.
use super::*;

fn owner() -> TransactionsStorage {
    TransactionsStorage::try_new(AllocationBudget::new(1024 * 1024)).unwrap()
}

fn next(owner: &TransactionsStorage) -> List {
    owner.history_for_tests(Vec::new())
}

fn work(owner: &TransactionsStorage) -> Work {
    Work::new(&owner.blocks, owner.blocks.read().into_list(), next(owner))
}

#[test]
fn reader_refuses_a_foreign_batch_before_contention() {
    let (first, second) = (owner(), owner());
    let held = first.blocks.hold_reader();
    let mut foreign = second.blocks.reader_release_batch();
    assert!(matches!(
        first.blocks.try_read_retaining(&mut foreign),
        Err(OwnedWriteError::Changed)
    ));
    let mut original = first.blocks.reader_release_batch();
    assert!(matches!(
        first.blocks.try_read_retaining(&mut original),
        Err(OwnedWriteError::Busy)
    ));
    drop(held);
    assert!(first.blocks.try_read_retaining(&mut original).is_ok());
}

#[test]
fn retained_generation_reopens_only_in_its_own_cell() {
    let (first, second) = (owner(), owner());
    let work = work(&first);
    assert!(first.blocks.read_predecessor(work.predecessor()).is_some());
    assert!(second.blocks.read_predecessor(work.predecessor()).is_none());
    drop(first.blocks.replace_for_tests(next(&first)));
    let old = first.blocks.read_predecessor(work.predecessor()).unwrap();
    assert!(!List::ptr_eq(
        &old.into_list(),
        &first.blocks.read().into_list()
    ));
    let Err((_, error)) = second.blocks.try_acquire_owned_retained(work) else {
        panic!("a foreign successor cannot acquire this writer")
    };
    assert_eq!(error, OwnedWriteError::Changed);
}

#[test]
fn acquisition_reports_busy_then_changed_then_poisoned() {
    let owner = owner();
    let original = work(&owner);
    let held = owner.blocks.acquire_writer();
    let Err((original, error)) = owner.blocks.try_acquire_owned_retained(original) else {
        panic!("the writer is held")
    };
    assert_eq!(error, OwnedWriteError::Busy);
    drop(held);
    drop(owner.blocks.replace_for_tests(next(&owner)));
    let Ok(stale) = owner.blocks.try_acquire_owned_retained(original) else {
        panic!("a stale successor still acquires the free lock")
    };
    assert_eq!(stale.validate(), Err(OwnedWriteError::Changed));
    let (original, readers) = stale.abort();
    assert!(readers.is_none());
    assert!(
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _writer = owner.blocks.acquire_writer();
            panic!("preparation unwinds with the writer");
        }))
        .is_err()
    );
    assert!(owner.blocks.is_poisoned());
    let Ok(poisoned) = owner.blocks.try_acquire_owned_retained(original) else {
        panic!("poison is reported by validation")
    };
    assert_eq!(poisoned.validate(), Err(OwnedWriteError::Poisoned));
}

#[test]
fn retained_acquisition_never_poisons_and_a_second_try_prepares() {
    let owner = owner();
    let original = work(&owner);
    let before = owner.blocks.read().into_list();
    assert!(
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let Ok(mut acquired) = owner.blocks.try_acquire_owned_retained(work(&owner)) else {
                panic!("the writer is free")
            };
            acquired.try_prepare().unwrap();
            panic!("publication custody unwinds");
        }))
        .is_err()
    );
    assert!(!owner.blocks.is_poisoned());
    let expected = original.next().clone();
    let Ok(mut acquired) = owner.blocks.try_acquire_owned_retained(original) else {
        panic!("the unwound acquisition released its writer")
    };
    acquired.validate().unwrap();
    let held = owner.blocks.hold_reader();
    assert_eq!(acquired.try_prepare(), Err(OwnedWriteError::Busy));
    drop(held);
    acquired.try_prepare().unwrap();
    assert!(owner.blocks.try_read().is_err());
    assert!(owner.blocks.try_acquire_writer().is_none());
    let (
        Retired {
            _generations: displaced,
        },
        readers,
    ) = acquired.publish();
    assert!(List::ptr_eq(&owner.blocks.read().into_list(), &expected));
    assert!(owner.blocks.try_acquire_writer().is_some());
    assert!(displaced.iter().all(|list| List::ptr_eq(list, &before)));
    drop(readers);
}

#[test]
fn restored_generation_reaches_both_locks() {
    let mut owner = owner();
    let list = next(&owner);
    owner.blocks.restore(list.clone());
    assert!(List::ptr_eq(&owner.blocks.read().into_list(), &list));
    assert!(List::ptr_eq(owner.blocks.acquire_writer().current(), &list));
}
