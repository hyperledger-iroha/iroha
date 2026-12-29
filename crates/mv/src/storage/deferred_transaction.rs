//! Compact, exclusively borrowed slots for sparse journals of ordinary maps.
//!
//! Each slot requires a checked writer pair with available generations. Siblings
//! can share that check until a mutable writer loan or ownership change.
//! Mutable access here opens the ordinary journal with its rollback guards.
//! ValueTransaction can also apply buffered replacements without a writer loan.
//! Prepaid maps keep their own eager admission and never use these slots.

use std::{borrow::Borrow, ops::RangeBounds};

use super::{
    Block, Key, StorageReadOnly, StorageWriterState, TouchedEntry, Transaction, Value, View,
    advance_unopened_checked,
};

#[path = "value_transaction.rs"]
mod value_transaction;
pub use value_transaction::{ValueIter, ValueScratch, ValueTransaction};

/// An ordinary map child that materializes its journal on first mutable access.
///
/// This slot is useful for a wide, single-threaded aggregate that touches only
/// a few fields. It uses two pointers per field plus a box for each mutably accessed
/// map. Dropping the slot discards the child, including any private changes.
pub struct DeferredTransaction<'block, 'store, K: Key, V: Value> {
    parent: Option<&'block mut Block<'store, K, V>>,
    journal: Option<Box<Transaction<'block, K, V>>>,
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
        // Both checks inspect only inline state. Combine them into a
        // single branch in the wide World constructor. The slow path
        // still checks failure before accessing either writer.
        if self.failed | !self.has_checked_deferred_pair() {
            self.check_deferred_pair();
        }
        DeferredTransaction {
            parent: Some(self),
            journal: None,
        }
    }

    #[inline]
    fn has_checked_deferred_pair(&self) -> bool {
        matches!(self.writers.state, Some(StorageWriterState::Checked(_)))
    }

    // Keep the full admission path out of each of the hundreds of inlined
    // slots. Neither checkpoint advances a generation until the first edit.
    #[cold]
    #[inline(never)]
    fn check_deferred_pair(&mut self) {
        self.transaction().finish_unopened(false);
        let original = self
            .writers
            .take_attached()
            .expect("checked transaction requires the original attached pair");
        self.writers.state = Some(StorageWriterState::Checked(original));
    }
}

impl<'block, 'store, K: Key, V: Value> DeferredTransaction<'block, 'store, K, V> {
    // A shared read borrows the current parent in place. Only an exclusive
    // borrow may move the writer into a journal, so a parent reference or
    // iterator can never outlive that transition.
    fn parent(&self) -> &Block<'store, K, V> {
        self.parent
            .as_deref()
            .expect("original deferred map parent")
    }

    /// Open the ordinary rollback owner for a caller needing a mutable journal.
    pub fn journal_mut(&mut self) -> &mut Transaction<'block, K, V> {
        self.journal.get_or_insert_with(|| {
            let parent = self.parent.take().expect("original deferred map parent");
            Box::new(parent.transaction())
        })
    }

    /// Borrow the exact current image, including any private edits.
    pub fn view(&self) -> View<'_, K, V> {
        match &self.journal {
            Some(child) => child.view(),
            None => {
                let parent = self.parent();
                parent.assert_operable();
                View::from_snapshot(parent.writers.as_ref().blocks.to_snapshot())
            }
        }
    }

    /// Value before any mutation in the enclosing block.
    pub fn get_before_block<Q>(&self, key: &Q) -> Option<&V>
    where
        K: Borrow<Q>,
        Q: Ord + ?Sized,
    {
        match &self.journal {
            Some(child) => child.get_before_block(key),
            None => self.parent().get_before_block(key),
        }
    }

    /// Value immediately before this child, including applied siblings.
    pub fn get_before_transaction(&self, key: &K) -> Option<&V> {
        match &self.journal {
            Some(child) => child.get_before_transaction(key),
            None => self.parent().get(key),
        }
    }

    fn undo(&self) -> super::Iter<'_, K, Option<V>, super::Untracked> {
        match &self.journal {
            Some(child) => {
                child.assert_operable();
                child
                    .revert
                    .as_ref()
                    .expect("live transaction undo root")
                    .iter()
            }
            None => self.parent().revert_map().iter(),
        }
    }

    /// Keys touched in the whole block, including this child's private edits.
    pub fn changed_keys_in_block(&self) -> impl Iterator<Item = &K> {
        self.undo().map(|(key, _)| key)
    }

    /// Iterate the exact enclosing block preimage without opening a journal.
    pub fn iter_before_block(&self) -> impl Iterator<Item = (&K, &V)> {
        super::history::before_block_iter(self.iter(), self.undo())
    }

    /// Only this child's touches, including no-op edits. A reader has none.
    pub fn touched_entries(
        &self,
    ) -> impl DoubleEndedIterator<Item = TouchedEntry<'_, K, V>> + ExactSizeIterator {
        Transaction::ordinary_touches(self.journal.as_deref())
    }

    /// Insert a private value and retain its original preimage.
    pub fn insert(&mut self, key: K, value: V) -> Option<V> {
        self.journal_mut().insert(key, value)
    }

    /// Remove a private value and retain the ordinary missing-key touch.
    pub fn remove(&mut self, key: K) -> Option<V> {
        self.journal_mut().remove(key)
    }

    /// Mutably borrow a present value under the original rollback guards.
    pub fn get_mut(&mut self, key: &K) -> Option<&mut V> {
        self.journal_mut().get_mut(key)
    }

    /// Apply the child once to the original block. An unopened slot has
    /// no edits or rollback owners, but still counts as one applied child.
    #[inline(always)]
    pub fn apply(mut self) {
        self.apply_in_place();
    }

    /// Apply this slot exactly once, leaving it empty for aggregate cleanup.
    ///
    /// A wide owner can release each child in place without partially moving
    /// hundreds of fields. If a later child panics, unvisited journals still
    /// roll back in the owner's original field order. The only operation on
    /// an applied slot is to discard it. On success neither field holds
    /// resources, so wide aggregates may elide its destructor.
    ///
    /// # Panics
    /// Panics on a second apply or on the same parent failures as [`Self::apply`].
    #[inline(always)]
    pub fn apply_in_place(&mut self) {
        // Opening a journal takes the parent. Most fields still have that
        // borrow, so consume it without reading and clearing an empty box.
        if let Some(parent) = self.parent.take() {
            advance_unopened_checked(
                parent.failed,
                &mut parent.failed,
                &mut parent.applied_transactions,
            );
        } else {
            Self::apply_initialized(self.journal.take().expect("original deferred map parent"));
        }
        // The World aggregate relies on every successful slot being inert.
        let Self { parent, journal } = self;
        debug_assert!(parent.is_none() && journal.is_none());
    }

    #[cold]
    #[inline(never)]
    #[expect(
        clippy::boxed_local,
        reason = "move the journal out of its box here to keep it off the inlined World caller's stack"
    )]
    fn apply_initialized(journal: Box<Transaction<'_, K, V>>) {
        journal.apply();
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
        match &self.journal {
            Some(child) => child.get(key),
            None => self.parent().get(key),
        }
    }

    fn iter(&self) -> Self::Iter<'_> {
        match &self.journal {
            Some(child) => child.iter(),
            None => self.parent().iter(),
        }
    }

    fn range<Q>(&self, bounds: impl RangeBounds<Q>) -> Self::RangeIter<'_>
    where
        K: Borrow<Q>,
        Q: Ord + ?Sized,
    {
        match &self.journal {
            Some(child) => child.range(bounds),
            None => self.parent().range(bounds),
        }
    }

    fn first_key_value(&self) -> Option<(&K, &V)> {
        match &self.journal {
            Some(child) => child.first_key_value(),
            None => self.parent().first_key_value(),
        }
    }

    fn last_key_value(&self) -> Option<(&K, &V)> {
        match &self.journal {
            Some(child) => child.last_key_value(),
            None => self.parent().last_key_value(),
        }
    }

    fn len(&self) -> usize {
        match &self.journal {
            Some(child) => child.len(),
            None => self.parent().len(),
        }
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
        assert!(child.journal.is_none());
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
        // Shared reads hold the exclusive parent without a new writer loan.
        assert_eq!(block.deferred_transaction().get(&1), Some(&10));
        assert!(block.has_checked_deferred_pair());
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
    fn checked_attached_pair_publishes_the_original_edits_and_undo() {
        for edit in [false, true] {
            let storage = Storage::from_iter([(1_u64, 10_u64)]);
            let mut block = storage.block();
            let first = block.deferred_transaction();
            assert_eq!(first.get(&1), Some(&10));
            first.apply();
            if edit {
                let mut child = block.deferred_transaction();
                child.insert(1, 11);
                child.apply();
                assert!(!block.has_checked_deferred_pair());
            }
            let expected = if edit { 11 } else { 10 };
            for _ in 0..64 {
                let reader = block.deferred_transaction();
                assert_eq!(reader.get(&1), Some(&expected));
                assert_eq!(reader.get_before_block(&1), Some(&10));
                reader.apply();
            }
            assert_eq!(block.write_observation(), (false, 65 + u64::from(edit)));
            assert!(block.has_checked_deferred_pair());
            block.prepare_attached_publication();
            assert!(!block.has_checked_deferred_pair());
            assert!(block.writers.take_attached().is_none());
            block.publish_attached_prepared();
            assert!(!block.has_checked_deferred_pair());
            drop(block);
            assert_eq!(storage.view().get(&1), Some(&expected));
            let replacement = storage.block_and_revert();
            assert!(!replacement.has_checked_deferred_pair());
            assert_eq!(replacement.get(&1), Some(&10));
        }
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
        assert!(child.journal.is_none());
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
        assert_eq!(child.view().get(&1), Some(&10));
        assert_eq!(child.iter_before_block().count(), 3);
        assert_eq!(child.changed_keys_in_block().count(), 0);
        assert!(child.journal.is_none());
        child.insert(2, child.get(&2).copied().unwrap() + 1);
        let journal = std::ptr::from_ref(child.journal.as_deref().unwrap());
        child.remove(1);
        *child.get_mut(&3).unwrap() = 31;
        assert_eq!(journal, std::ptr::from_ref(child.journal_mut()));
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
        assert_eq!(reader.get_before_block(&2), Some(&20));
        assert_eq!(reader.get_before_transaction(&2), Some(&21));
        assert_eq!(reader.iter_before_block().count(), 3);
        assert_eq!(
            reader.changed_keys_in_block().copied().collect::<Vec<_>>(),
            [1, 2, 3]
        );
        assert_eq!(reader.touched_entries().len(), 0);
        assert!(reader.journal.is_none());
        reader.apply();
        assert_eq!(block.write_observation(), (false, 2));
        assert!(block.is_dirty());
    }

    #[test]
    fn borrowed_key_sees_the_block_preimage_before_and_after_opening_the_journal() {
        let storage = Storage::from_iter([(String::from("payer"), 10_u64)]);
        let mut block = storage.block();
        block.insert(String::from("payer"), 11);
        let mut child = block.deferred_transaction();
        assert_eq!(child.get_before_block("payer"), Some(&10));
        assert!(child.journal.is_none());
        child.insert(String::from("payer"), 12);
        assert_eq!(child.get("payer"), Some(&12));
        assert_eq!(child.get_before_block("payer"), Some(&10));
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
    fn apply_in_place_consumes_each_slot_once_and_leaves_no_rollback_owner() {
        let storage = Storage::from_iter([(1_u64, 10_u64)]);
        let mut block = storage.block();
        for (index, edit) in [false, true, false].into_iter().enumerate() {
            let mut child = block.deferred_transaction();
            if edit {
                assert_eq!(child.insert(1, 11), Some(10));
            }
            child.apply_in_place();
            assert!(child.parent.is_none() && child.journal.is_none());
            assert!(catch_unwind(AssertUnwindSafe(|| child.apply_in_place())).is_err());
            drop(child);
            assert_eq!(block.write_observation(), (false, index as u64 + 1));
            assert_eq!(block.get(&1), Some(if index == 0 { &10 } else { &11 }));
        }
        assert_eq!(block.revert_map().get(&1), Some(&Some(10)));
    }

    #[test]
    fn in_place_count_exhaustion_consumes_both_kinds_of_slot_without_publication() {
        for edit in [false, true] {
            let storage = Storage::from_iter([(1_u64, 10_u64)]);
            let mut block = storage.block();
            block.applied_transactions = u64::MAX;
            let mut child = block.deferred_transaction();
            if edit {
                assert_eq!(child.insert(1, 11), Some(10));
            }
            assert!(catch_unwind(AssertUnwindSafe(|| child.apply_in_place())).is_err());
            assert!(child.parent.is_none() && child.journal.is_none());
            drop(child);
            assert!(block.failed);
            assert_eq!(block.applied_transactions, u64::MAX);
            drop(block);
            assert_eq!(storage.view().get(&1), Some(&10));
        }
    }

    #[test]
    fn partial_apply_unwinds_only_the_remaining_deferred_journals() {
        for (in_place, initialize_middle) in
            [(false, false), (false, true), (true, false), (true, true)]
        {
            let seed = || Storage::from_iter([(1_u64, 10_u64)]);
            let (a, b, c) = (seed(), seed(), seed());
            let (mut first, mut middle, mut last) = (a.block(), b.block(), c.block());
            middle.applied_transactions = u64::MAX;

            // Match the World caller's boxed aggregate and field order.
            let mut slots = Box::new((
                first.deferred_transaction(),
                middle.deferred_transaction(),
                last.deferred_transaction(),
            ));
            slots.0.insert(1, 11);
            if initialize_middle {
                assert_eq!(slots.1.journal_mut().get(&1), Some(&10));
            }
            slots.2.insert(1, 12);
            let result = catch_unwind(AssertUnwindSafe(move || {
                if in_place {
                    slots.0.apply_in_place();
                    slots.1.apply_in_place();
                    slots.2.apply_in_place();
                } else {
                    slots.0.apply();
                    slots.1.apply();
                    slots.2.apply();
                }
            }));

            assert!(result.is_err());
            assert_eq!(first.write_observation(), (false, 1));
            assert_eq!(first.get(&1), Some(&11));
            assert!(middle.failed);
            assert_eq!(middle.applied_transactions, u64::MAX);
            assert_eq!(last.write_observation(), (false, 0));
            assert_eq!(last.get(&1), Some(&10));
            assert!(last.revert_map().is_empty());
        }
    }

    #[test]
    fn unopened_handoff_distinguishes_failed_parents_from_armed_checkpoints() {
        for mut applied in [0_u64, u64::MAX] {
            let before = applied;
            let mut failed = true;
            let panic = catch_unwind(AssertUnwindSafe(|| {
                advance_unopened_checked(failed, &mut failed, &mut applied);
            }))
            .expect_err("failure takes precedence even at count exhaustion");
            assert_eq!(
                panic.downcast_ref::<&str>().copied(),
                Some("parent block is unusable")
            );
            assert!(failed);
            assert_eq!(applied, before);
        }

        let mut applied = u64::MAX - 1;
        let mut armed = true;
        super::super::advance_unopened(&mut armed, &mut applied);
        assert_eq!(applied, u64::MAX);
        assert!(armed);
        assert!(
            catch_unwind(AssertUnwindSafe(|| {
                super::super::advance_unopened(&mut armed, &mut applied);
            }))
            .is_err()
        );
        assert!(armed);
        assert_eq!(applied, u64::MAX);
    }

    #[test]
    fn initialized_read_only_apply_poisons_the_block_on_counter_exhaustion() {
        let storage = Storage::from_iter([(1_u64, 10_u64)]);
        let mut block = storage.block();
        block.applied_transactions = u64::MAX;
        let mut child = block.deferred_transaction();
        // A shared read alone keeps the journal unopened.
        assert_eq!(child.journal_mut().get(&1), Some(&10));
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

    #[test]
    fn sparse_and_ordinary_journals_agree_across_conflicting_siblings() {
        let seed = || Storage::from_iter((0_u64..11).map(|k| (k, k + 1)));
        let (a, b) = (seed(), seed());
        let (mut left, mut right) = (a.block(), b.block());
        for i in 0_u64..512 {
            let (mut x, mut y) = (left.transaction(), right.deferred_transaction());
            let key = (i * 11) % 17;
            assert_eq!(x.get(&key), y.get(&key));
            assert_eq!(
                x.get_before_transaction(&key),
                y.get_before_transaction(&key)
            );
            assert_eq!(x.get_before_block(&key), y.get_before_block(&key));
            match i % 5 {
                0 => assert_eq!(x.remove(key), y.remove(key)),
                1 => {
                    assert_eq!(x.insert(key, i), y.insert(key, i));
                    assert_eq!(x.remove(0), y.remove(0));
                }
                2 => assert_eq!(x.insert(0, i), y.insert(0, i)),
                3 => assert_eq!(
                    x.get_mut(&key).map(|v| *v += 1),
                    y.get_mut(&key).map(|v| *v += 1)
                ),
                _ => assert!(y.journal.is_none()),
            }
            assert!(x.view().iter().eq(y.view().iter()));
            assert!(x.iter_before_block().eq(y.iter_before_block()));
            assert!(x.changed_keys_in_block().eq(y.changed_keys_in_block()));
            let touch =
                |e: TouchedEntry<'_, u64, u64>| (*e.key, e.before.copied(), e.after.copied());
            assert!(
                x.touched_entries()
                    .map(touch)
                    .eq(y.touched_entries().map(touch))
            );
            if i % 3 != 0 {
                x.apply();
                y.apply();
            }
        }
        assert!(left.iter().eq(right.iter()));
        assert_eq!(left.write_observation(), right.write_observation());
        left.commit();
        right.commit();
        assert!(a.view().iter().eq(b.view().iter()));
    }
}
