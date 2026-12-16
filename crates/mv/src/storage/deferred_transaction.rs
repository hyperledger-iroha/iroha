//! Compact, exclusively borrowed slots for sparse journals of ordinary maps.
//!
//! Each slot requires a checked writer pair with available generations. Siblings
//! can share that check while the same attached pair stays untouched. First access
//! constructs the ordinary journal, including its existing rollback guards.
//! Prepaid maps keep their own eager admission and never use these slots.

use std::{
    borrow::Borrow,
    cell::{Cell, OnceCell},
    ops::{Deref, DerefMut, RangeBounds},
};

use super::{
    Block, Key, StorageReadOnly, StorageWriterState, Transaction, Value, advance_unopened,
};

/// An ordinary map child that materializes its journal on first access.
///
/// This slot is useful for a wide, single-threaded aggregate that touches only
/// a few fields. It uses two pointers per field plus a box for each accessed
/// map. Dropping the slot discards the child, including any private changes.
pub struct DeferredTransaction<'block, 'store, K: Key, V: Value> {
    parent: Cell<Option<&'block mut Block<'store, K, V>>>,
    journal: OnceCell<Box<Transaction<'block, K, V>>>,
}

impl<'store, K: Key, V: Value> Block<'store, K, V> {
    /// Borrow both original writers for a sparsely accessed transaction.
    ///
    /// # Panics
    /// The same parent failure or generation exhaustion as [`Self::transaction`].
    #[inline(always)]
    pub fn deferred_transaction(&mut self) -> DeferredTransaction<'_, 'store, K, V> {
        // An unopened apply can poison the parent by exhausting its counter
        // without borrowing either writer. Always check the parent separately.
        if self.failed || !self.has_checked_deferred_pair() {
            self.check_deferred_pair();
        }
        DeferredTransaction {
            parent: Cell::new(Some(self)),
            journal: OnceCell::new(),
        }
    }

    #[inline]
    fn has_checked_deferred_pair(&self) -> bool {
        matches!(
            self.writers.state,
            Some(StorageWriterState::Attached {
                deferred_checked: true,
                ..
            })
        )
    }

    // Keep the full admission path out of each of the hundreds of inlined
    // slots. Neither checkpoint advances a generation until the first edit.
    #[inline(never)]
    fn check_deferred_pair(&mut self) {
        self.transaction().finish_unopened(false);
        let Some(StorageWriterState::Attached {
            deferred_checked, ..
        }) = self.writers.state.as_mut()
        else {
            unreachable!("checked transaction requires the original attached pair")
        };
        *deferred_checked = true;
    }
}

impl<'block, K: Key, V: Value> Deref for DeferredTransaction<'block, '_, K, V> {
    type Target = Transaction<'block, K, V>;

    fn deref(&self) -> &Self::Target {
        self.journal.get_or_init(|| {
            let parent = self.parent.take().expect("original deferred map parent");
            Box::new(parent.transaction())
        })
    }
}

impl<K: Key, V: Value> DerefMut for DeferredTransaction<'_, '_, K, V> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        let _ = Deref::deref(self);
        self.journal.get_mut().expect("initialized map journal")
    }
}

impl<K: Key, V: Value> DeferredTransaction<'_, '_, K, V> {
    // Keep the ordinary two-phase receiver borrow. Implicit DerefMut would
    // exclusively borrow the journal before evaluating a caller's arguments.
    /// Insert a private value and retain its original preimage.
    pub fn insert(&mut self, key: K, value: V) -> Option<V> {
        self.deref_mut().insert(key, value)
    }

    /// Remove a private value and retain the ordinary missing-key touch.
    pub fn remove(&mut self, key: K) -> Option<V> {
        self.deref_mut().remove(key)
    }

    /// Mutably borrow a present value under the original rollback guards.
    pub fn get_mut(&mut self, key: &K) -> Option<&mut V> {
        self.deref_mut().get_mut(key)
    }

    /// Apply the child once to the original block. A never-accessed slot has
    /// no edits or rollback owners, but still counts as one applied child.
    #[inline(always)]
    pub fn apply(self) {
        // Consume the journal first. Leaving an empty OnceCell to drop here
        // makes a wide World apply save cleanup flags for the remaining maps
        // at every slot, even when none of the maps have been accessed.
        if let journal @ Some(_) = self.journal.into_inner() {
            return Self::apply_initialized(journal);
        }
        let parent = self
            .parent
            .into_inner()
            .expect("original deferred map parent");
        assert!(!parent.failed, "parent block is unusable");
        advance_unopened(&mut parent.failed, &mut parent.applied_transactions);
    }

    // Pass the consumed slot as one nullable pointer. Moving the transaction
    // out of the box here keeps its stack space out of the wide World caller.
    #[inline(never)]
    fn apply_initialized(journal: Option<Box<Transaction<'_, K, V>>>) {
        journal.expect("initialized map journal").apply();
    }
}

impl<'block, K: Key, V: Value> StorageReadOnly<K, V> for DeferredTransaction<'block, '_, K, V> {
    type Iter<'a>
        = <Transaction<'block, K, V> as StorageReadOnly<K, V>>::Iter<'a>
    where
        Self: 'a;
    type RangeIter<'a>
        = <Transaction<'block, K, V> as StorageReadOnly<K, V>>::RangeIter<'a>
    where
        Self: 'a;

    fn get<Q>(&self, key: &Q) -> Option<&V>
    where
        K: Borrow<Q>,
        Q: Ord + ?Sized,
    {
        self.deref().get(key)
    }

    fn iter(&self) -> Self::Iter<'_> {
        self.deref().iter()
    }

    fn range<Q>(&self, bounds: impl RangeBounds<Q>) -> Self::RangeIter<'_>
    where
        K: Borrow<Q>,
        Q: Ord + ?Sized,
    {
        self.deref().range(bounds)
    }

    fn first_key_value(&self) -> Option<(&K, &V)> {
        self.deref().first_key_value()
    }

    fn last_key_value(&self) -> Option<(&K, &V)> {
        self.deref().last_key_value()
    }

    fn len(&self) -> usize {
        self.deref().len()
    }
}

#[cfg(test)]
mod tests {
    use std::panic::{AssertUnwindSafe, catch_unwind};

    use super::*;
    use crate::storage::Storage;

    #[test]
    fn compact_unaccessed_child_advances_only_successful_applications() {
        assert_eq!(
            size_of::<DeferredTransaction<'_, '_, u64, u64>>(),
            2 * size_of::<usize>()
        );
        let storage = Storage::from_iter([(1_u64, 10_u64)]);
        let mut block = storage.block();
        assert!(!block.has_checked_deferred_pair());
        let child = block.deferred_transaction();
        assert!(child.journal.get().is_none());
        drop(child);
        assert!(block.has_checked_deferred_pair());
        assert_eq!(block.write_observation(), (false, 0));
        block.deferred_transaction().apply();
        assert!(block.has_checked_deferred_pair());
        assert_eq!(block.write_observation(), (false, 1));
        assert!(!block.is_dirty());
        assert!(block.revert_map().is_empty());
        assert_eq!(block.get(&1), Some(&10));
    }

    #[test]
    fn every_mutable_writer_loan_invalidates_the_deferred_check() {
        let storage = Storage::from_iter([(1_u64, 10_u64)]);
        let mut block = storage.block();
        // Even a shared read through a child materializes a mutable checkpoint.
        assert_eq!(block.deferred_transaction().get(&1), Some(&10));
        assert!(!block.has_checked_deferred_pair());
        drop(block.deferred_transaction());
        assert_eq!(block.get(&1), Some(&10));
        assert!(block.has_checked_deferred_pair());
        drop(block.transaction());
        assert!(!block.has_checked_deferred_pair());

        drop(block.deferred_transaction());
        block.insert(1, 11);
        assert!(!block.has_checked_deferred_pair());
        drop(block.deferred_transaction());
        *block.get_mut(&1).unwrap() = 12;
        assert!(!block.has_checked_deferred_pair());
        drop(block.deferred_transaction());
        assert_eq!(block.remove(1), Some(12));
        assert!(!block.has_checked_deferred_pair());
        let mut child = block.deferred_transaction();
        child.insert(1, 13);
        child.apply();
        assert!(!block.has_checked_deferred_pair());
        assert_eq!(block.get_before_block(&1), Some(&10));
        assert_eq!(block.get(&1), Some(&13));
        assert_eq!(block.write_observation(), (true, 1));
    }

    #[test]
    fn deferred_check_cannot_survive_suspension_or_release() {
        use crate::{BlockResumption, BlockRetirement, BlockSuspension};

        let storage = Storage::from_iter([(1_u64, 10_u64)]);
        let mut block = storage.block();
        block.deferred_transaction().apply();
        assert!(block.has_checked_deferred_pair());
        let mut suspension = block.suspension_slot();
        suspension.suspend();
        let (original, cleanup) = suspension.into_suspended();
        drop(cleanup);
        let mut resume = original.resumption_slot(&storage);
        resume.try_resume().unwrap();
        let mut block = resume.take_block();
        assert!(!block.has_checked_deferred_pair());
        block.deferred_transaction().apply();
        assert_eq!(block.write_observation(), (false, 2));
        assert!(block.has_checked_deferred_pair());
        block.release_writers();
        assert!(!block.has_checked_deferred_pair());
        assert!(catch_unwind(AssertUnwindSafe(|| drop(block.deferred_transaction()))).is_err());
    }

    #[test]
    fn shared_reads_and_edits_use_one_original_journal() {
        let storage = Storage::from_iter([(1_u64, 10_u64), (2, 20), (3, 30)]);
        let mut block = storage.block();
        let mut child = block.deferred_transaction();
        assert_eq!(child.get(&2), Some(&20));
        let journal = std::ptr::from_ref(child.journal.get().unwrap().as_ref());
        assert_eq!(child.first_key_value(), Some((&1, &10)));
        assert_eq!(child.last_key_value(), Some((&3, &30)));
        assert_eq!(child.len(), 3);
        assert_eq!(
            child.iter().rev().map(|(k, _)| *k).collect::<Vec<_>>(),
            [3, 2, 1]
        );
        assert_eq!(
            child.range(1..3).map(|(_, v)| *v).collect::<Vec<_>>(),
            [10, 20]
        );
        assert_eq!(child.touched_entries().len(), 0);
        child.insert(2, child.get(&2).copied().unwrap() + 1);
        child.remove(1);
        *child.get_mut(&3).unwrap() = 31;
        assert_eq!(journal, std::ptr::from_ref(child.deref()));
        assert_eq!(child.get_before_transaction(&2), Some(&20));
        assert_eq!(child.get_before_block(&2), Some(&20));
        assert_eq!(
            child.touched_entries().map(|e| *e.key).collect::<Vec<_>>(),
            [1, 2, 3]
        );
        child.apply();

        let mut sibling = block.deferred_transaction();
        sibling.insert(2, 22);
        assert_eq!(sibling.get_before_transaction(&2), Some(&21));
        assert_eq!(sibling.get_before_block(&2), Some(&20));
        drop(sibling);
        assert_eq!(block.write_observation(), (false, 1));
        assert_eq!(block.get(&2), Some(&21));
        assert_eq!(block.get(&1), None);
        assert_eq!(block.get(&3), Some(&31));
        let reader = block.deferred_transaction();
        assert_eq!(reader.get(&2), Some(&21));
        reader.apply();
        assert_eq!(block.write_observation(), (false, 2));
        assert!(block.is_dirty());
    }

    #[test]
    fn first_write_without_read_rolls_back_on_unwind() {
        let storage = Storage::from_iter([(String::from("payer"), 10_u64)]);
        let mut block = storage.block();
        assert!(
            catch_unwind(AssertUnwindSafe(|| {
                let mut child = block.deferred_transaction();
                child.insert(String::from("payer"), 9);
                assert_eq!(child.get("payer"), Some(&9));
                panic!("discard the child")
            }))
            .is_err()
        );
        assert!(!block.has_checked_deferred_pair());
        assert_eq!(block.write_observation(), (false, 0));
        assert_eq!(block.get("payer"), Some(&10));
        assert!(block.revert_map().is_empty());
    }

    #[test]
    fn initialized_read_only_apply_poisons_the_block_on_counter_exhaustion() {
        let storage = Storage::from_iter([(1_u64, 10_u64)]);
        let mut block = storage.block();
        block.applied_transactions = u64::MAX;
        let child = block.deferred_transaction();
        assert_eq!(child.get(&1), Some(&10));
        assert!(catch_unwind(AssertUnwindSafe(|| child.apply())).is_err());
        assert!(block.failed);
        assert_eq!(block.applied_transactions, u64::MAX);
        drop(block);
        assert_eq!(storage.view().get(&1), Some(&10));
    }

    #[test]
    fn exhausted_lineage_poison_is_checked_before_any_map_access() {
        let storage = Storage::from_iter([(1_u64, 10_u64)]);
        let mut block = storage.block();
        drop(block.deferred_transaction());
        block.applied_transactions = u64::MAX;
        assert!(catch_unwind(AssertUnwindSafe(|| block.deferred_transaction().apply())).is_err());
        assert!(block.failed);
        assert!(block.has_checked_deferred_pair());
        assert!(catch_unwind(AssertUnwindSafe(|| drop(block.deferred_transaction()))).is_err());
        drop(block);
        assert_eq!(storage.view().get(&1), Some(&10));
    }
}
