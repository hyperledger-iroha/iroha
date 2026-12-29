//! Ordered private replacements on an untracked map.
//!
//! The exclusive block loan keeps all original keys and values stable. Wide edits
//! and structural mutations open both ordinary checkpoints before changing the
//! key set. Prepaid maps always use their admitted journals.

use super::*;
use crate::storage::{
    OriginalWriters, StorageWriters, Untracked, admitted_transaction::ParentFailure,
};

// A transfer and a distinct fee debit fit without opening a checkpoint.
const INITIAL: usize = 3;
// A separate fee recipient can add one more existing row. Reserve it only
// on demand, so a three-row journal still pays for exactly three entries.
const LIMIT: usize = INITIAL + 1;

// A journal has at most four sorted rows before promotion. Stop on the
// first matching or greater key. In particular a single balance or supply
// replacement needs just one comparison, including on a miss.
#[inline]
fn pending_position<K, V, Q: Ord + ?Sized>(rows: &[(K, V)], key: &Q) -> Result<usize, usize>
where
    K: Borrow<Q>,
{
    for (i, (candidate, _)) in rows.iter().enumerate() {
        match candidate.borrow().cmp(key) {
            std::cmp::Ordering::Less => {}
            std::cmp::Ordering::Equal => return Ok(i),
            std::cmp::Ordering::Greater => return Err(i),
        }
    }
    Err(rows.len())
}

/// Reusable backing for the private replacements of one child at a time.
///
/// This owner only receives empty vectors. The child takes the backing by
/// value so even a forgotten child or a panicking edit cannot leave live
/// rows available to a sibling. Capacity grows on the same first and fourth
/// touch boundaries as the unshared journal.
pub struct ValueScratch<K, V>(Vec<(K, V)>);

impl<K, V> Default for ValueScratch<K, V> {
    fn default() -> Self {
        Self(Vec::new())
    }
}

/// A child with a bounded write set for existing values. Dropping the child
/// discards every edit. Reads, including ranges, see the latest private values.
pub struct ValueTransaction<'block, 'store, K: Key, V: Value> {
    base: Option<DeferredTransaction<'block, 'store, K, V>>,
    pending: Vec<(K, V)>,
    scratch: Option<&'block mut ValueScratch<K, V>>,
    failed: bool,
}

impl<'store, K: Key, V: Value> Block<'store, K, V> {
    /// Borrow both checked writers. Only ordinary maps can defer replacements.
    pub fn value_transaction(&mut self) -> ValueTransaction<'_, 'store, K, V> {
        ValueTransaction {
            base: Some(self.deferred_transaction()),
            pending: Vec::new(),
            scratch: None,
            failed: false,
        }
    }

    /// Open the same checked child with a reusable, initially empty buffer.
    /// Each loan is exclusive until the child is applied or discarded.
    pub fn value_transaction_with_scratch<'block>(
        &'block mut self,
        scratch: &'block mut ValueScratch<K, V>,
    ) -> ValueTransaction<'block, 'store, K, V> {
        let mut child = self.value_transaction();
        child.pending = std::mem::take(&mut scratch.0);
        child.scratch = Some(scratch);
        child
    }
}

impl<K: Key, V: Value> Drop for ValueTransaction<'_, '_, K, V> {
    #[inline]
    fn drop(&mut self) {
        if !self.pending.is_empty() {
            self.discard_pending();
        }
        if let Some(scratch) = self.scratch.take() {
            scratch.0 = std::mem::take(&mut self.pending);
        }
    }
}

impl<'block, 'store, K: Key, V: Value> ValueTransaction<'block, 'store, K, V> {
    // Applied children have already drained their rows. Keep potentially
    // panicking key and value destruction off the scratch return path.
    #[inline(never)]
    fn discard_pending(&mut self) {
        let parent = self
            .base
            .as_mut()
            .expect("live child")
            .parent
            .as_mut()
            .expect("unmaterialized child");
        let mut guard = ParentFailure::new(&mut parent.failed);
        guard.begin_cleanup();
        self.pending.clear();
    }

    fn base(&self) -> &DeferredTransaction<'block, 'store, K, V> {
        assert!(
            !self.failed,
            "transaction edit unwound; abort the transaction"
        );
        self.base.as_ref().expect("live child")
    }

    fn materialize(&mut self) -> &mut Transaction<'block, K, V> {
        self.base();
        self.failed = true;
        // Opening the checkpoint moves the parent out of the slot. Detach
        // the rows first so Drop cannot look for a moved parent on unwind.
        let mut pending = std::mem::take(&mut self.pending);
        let journal = self.base.as_mut().expect("live child").journal_mut();
        for (key, value) in pending.drain(..) {
            *journal.get_mut(&key).expect("retained original key") = value;
        }
        self.pending = pending;
        self.failed = false;
        journal
    }

    /// Edit a present entry. First access copies only its own value. An absent
    /// lookup neither touches the key nor changes the rollback owner.
    pub fn get_mut(&mut self, key: &K) -> Option<&mut V> {
        self.edit_present(key, (), |(), _| (None, ()))
            .ok()
            .map(|(value, ())| value)
    }

    /// Replace an existing value, observing the exact live pair immediately
    /// before the write. A missing key returns the input without calling
    /// `observe` or recording a touch. The observer's result (for example,
    /// a write permit) is returned only after installing the new value.
    ///
    /// A first buffered replacement leaves the original in the parent, so
    /// there is no need to clone it into a slot just to overwrite that copy.
    pub fn replace_present_with<R>(
        &mut self,
        key: &K,
        value: V,
        observe: impl FnOnce(&V, &V) -> R,
    ) -> Result<R, V> {
        self.edit_present(key, value, |after, before| {
            let result = observe(before, &after);
            (Some(after), result)
        })
        .map(|(_, result)| result)
    }

    // None requests mutable access without replacement. Only this case
    // needs an initial copy on the first edit of a buffered key.
    #[inline]
    fn edit_present<T, R>(
        &mut self,
        key: &K,
        input: T,
        edit: impl FnOnce(T, &V) -> (Option<V>, R),
    ) -> Result<(&mut V, R), T> {
        let slot = if self.base().journal.is_some() {
            self.base
                .as_mut()
                .expect("live child")
                .journal_mut()
                .get_mut(key)
        } else {
            match pending_position(&self.pending, key) {
                Ok(i) => Some(&mut self.pending[i].1),
                Err(position) => {
                    let Some(current) = self.base.as_ref().expect("live child").get(key) else {
                        return Err(input);
                    };
                    if self.pending.len() < LIMIT {
                        self.failed = true;
                        if self.pending.is_empty() {
                            self.pending.reserve_exact(INITIAL);
                        } else if self.pending.len() == INITIAL {
                            self.pending.reserve_exact(1);
                        }
                        let key = key.clone();
                        let (replacement, result) = edit(input, current);
                        let value = replacement.unwrap_or_else(|| current.clone());
                        self.pending.insert(position, (key, value));
                        self.failed = false;
                        return Ok((&mut self.pending[position].1, result));
                    }
                    self.materialize();
                    self.base
                        .as_mut()
                        .expect("live child")
                        .journal_mut()
                        .get_mut(key)
                }
            }
        };
        let Some(slot) = slot else { return Err(input) };
        self.failed = true;
        let (replacement, result) = edit(input, slot);
        if let Some(value) = replacement {
            *slot = value;
        }
        self.failed = false;
        Ok((slot, result))
    }

    /// Insert under the ordinary current and undo checkpoints.
    pub fn insert(&mut self, key: K, value: V) -> Option<V> {
        self.materialize().insert(key, value)
    }

    /// Remove under the ordinary checkpoints, retaining an absent touch too.
    pub fn remove(&mut self, key: K) -> Option<V> {
        self.materialize().remove(key)
    }

    /// Read the original preimage before this block, including earlier siblings.
    pub fn get_before_block<Q: Ord + ?Sized>(&self, key: &Q) -> Option<&V>
    where
        K: Borrow<Q>,
    {
        self.base().get_before_block(key)
    }

    /// Read the original preimage immediately before this child.
    pub fn get_before_transaction(&self, key: &K) -> Option<&V> {
        self.base().get_before_transaction(key)
    }

    /// Visit all child touches in key order, including restored values.
    pub fn touched_entries(&self) -> impl DoubleEndedIterator<Item = TouchedEntry<'_, K, V>> {
        let base = self.base();
        // Only one side can own touches. A checkpoint takes all private rows.
        self.pending
            .iter()
            .map(move |(key, value)| TouchedEntry {
                key,
                before: base.get_before_transaction(key),
                after: Some(value),
            })
            .chain(base.touched_entries())
    }

    /// Apply once. Until this point buffered replacements have touched neither
    /// writer. No snapshots or private loans can coexist with this consuming
    /// operation. A panic during handoff makes the entire parent unusable.
    pub fn apply(mut self) {
        self.base();
        let base = self.base.take().expect("live child");
        if self.pending.is_empty() {
            return base.apply();
        }
        // Drain from the child itself. On unwind the drain empties it before
        // Drop can inspect the (now moved) parent loan. Parent failure stays
        // armed through every key, replaced value and iterator destructor.
        let edits = self.pending.drain(..);
        let parent = base
            .parent
            .expect("buffered child owns both original writers");
        parent.assert_operable();
        parent.failed = true;
        let next = parent
            .applied_transactions
            .checked_add(1)
            .expect("applied transaction count exceeds the finite block domain");
        parent.writers.replace_buffered_values(edits);
        parent.dirty = true;
        parent.applied_transactions = next;
        parent.failed = false;
    }
}

impl<K: Key, V: Value> StorageWriters<'_, K, V, Untracked> {
    // Keep this operation closed over the two direct cursor edits. Neither
    // get_mut nor insert on an untracked writer advances its generation or
    // opens a checkpoint. The parent remains poisoned through every drop on
    // unwind, so only a successful handoff can reuse the admission checks.
    fn replace_buffered_values(&mut self, edits: std::vec::Drain<'_, (K, V)>) {
        let Some(StorageWriterState::Checked(OriginalWriters { blocks, revert })) =
            self.state.as_mut()
        else {
            unreachable!("a buffered child holds its checked pair exclusively");
        };
        for (key, value) in edits {
            let slot = blocks
                .get_mut(&key)
                .expect("exclusive child retained the key");
            let before = std::mem::replace(slot, value);
            if !revert.contains_key(&key) {
                revert.insert(key, Some(before));
            }
        }
    }
}

/// An ordered traversal with substitutions for existing entries only.
pub struct ValueIter<'a, K, V, I> {
    rows: I,
    pending: &'a [(K, V)],
}

fn substitute<'a, K: Ord, V>(
    pending: &'a [(K, V)],
    (key, value): (&'a K, &'a V),
) -> (&'a K, &'a V) {
    (
        key,
        pending_position(pending, key).map_or(value, |i| &pending[i].1),
    )
}

impl<'a, K: Ord, V, I: Iterator<Item = (&'a K, &'a V)>> Iterator for ValueIter<'a, K, V, I> {
    type Item = (&'a K, &'a V);
    fn next(&mut self) -> Option<Self::Item> {
        self.rows.next().map(|row| substitute(self.pending, row))
    }
    fn size_hint(&self) -> (usize, Option<usize>) {
        self.rows.size_hint()
    }
}
impl<'a, K: Ord, V, I: DoubleEndedIterator<Item = (&'a K, &'a V)>> DoubleEndedIterator
    for ValueIter<'a, K, V, I>
{
    fn next_back(&mut self) -> Option<Self::Item> {
        self.rows
            .next_back()
            .map(|row| substitute(self.pending, row))
    }
}
impl<'a, K: Ord, V, I: ExactSizeIterator<Item = (&'a K, &'a V)>> ExactSizeIterator
    for ValueIter<'a, K, V, I>
{
}

impl<'block, K: Key, V: Value> StorageReadOnly<K, V> for ValueTransaction<'block, '_, K, V> {
    type Iter<'a>
        = ValueIter<'a, K, V, <Transaction<'block, K, V> as StorageReadOnly<K, V>>::Iter<'a>>
    where
        Self: 'a;
    type RangeIter<'a>
        = ValueIter<'a, K, V, <Transaction<'block, K, V> as StorageReadOnly<K, V>>::RangeIter<'a>>
    where
        Self: 'a;

    fn get<Q: Ord + ?Sized>(&self, key: &Q) -> Option<&V>
    where
        K: Borrow<Q>,
    {
        let base = self.base();
        if let Ok(i) = pending_position(&self.pending, key) {
            Some(&self.pending[i].1)
        } else {
            base.get(key)
        }
    }
    fn iter(&self) -> Self::Iter<'_> {
        ValueIter {
            rows: self.base().iter(),
            pending: &self.pending,
        }
    }
    fn range<Q: Ord + ?Sized>(&self, bounds: impl RangeBounds<Q>) -> Self::RangeIter<'_>
    where
        K: Borrow<Q>,
    {
        ValueIter {
            rows: self.base().range(bounds),
            pending: &self.pending,
        }
    }
    fn first_key_value(&self) -> Option<(&K, &V)> {
        self.base()
            .first_key_value()
            .map(|row| substitute(&self.pending, row))
    }
    fn last_key_value(&self) -> Option<(&K, &V)> {
        self.base()
            .last_key_value()
            .map(|row| substitute(&self.pending, row))
    }
    fn len(&self) -> usize {
        self.base().len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::Storage;
    use std::panic::{AssertUnwindSafe, catch_unwind};

    #[test]
    fn private_rows_match_sorted_search_for_borrowed_keys_and_every_gap() {
        let rows = ["b", "d", "f", "h"].map(|k| (k.to_owned(), ()));
        for end in 0..=LIMIT {
            let prefix = &rows[..end];
            for query in ["a", "b", "c", "d", "e", "f", "g", "h", "i"] {
                assert_eq!(
                    pending_position(prefix, query),
                    prefix.binary_search_by(|(k, _)| k.as_str().cmp(query)),
                );
            }
        }
    }

    #[test]
    fn observed_replacements_borrow_the_parent_then_follow_private_rows_and_promotion() {
        let storage = Storage::from_iter((0u64..6).map(|i| (i, vec![i])));
        let mut block = storage.block();
        let original = block.get(&2).unwrap().as_ptr();
        let mut child = block.value_transaction();
        let missing = child.replace_present_with(&9, vec![9], |_, _| panic!("absent"));
        assert_eq!(missing, Err(vec![9]));
        assert_eq!(child.touched_entries().count(), 0);
        for (index, key) in [2, 1, 4, 0, 2, 3, 2, 5].into_iter().enumerate() {
            let previous = child.get(&key).unwrap()[0];
            let after = 10 + index as u64;
            let pair = child
                .replace_present_with(&key, vec![after], |before, next| {
                    if index == 0 {
                        assert_eq!(before.as_ptr(), original);
                    }
                    (before[0], next[0])
                })
                .unwrap();
            assert_eq!(pair, (previous, after));
            assert_eq!(child.get(&key), Some(&vec![after]));
            assert_eq!(child.get_before_transaction(&key), Some(&vec![key]));
            assert_eq!(child.base().journal.is_some(), index >= 5);
        }
        assert_eq!(child.touched_entries().count(), 6);
        child.apply();
        assert_eq!(block.get(&2), Some(&vec![16]));
        assert_eq!(block.get_before_block(&2), Some(&vec![2]));
        assert_eq!(block.write_observation(), (false, 1));
    }

    #[test]
    fn observed_replacement_unwind_cannot_apply_partial_edits() {
        for count in [0, 1, 5] {
            let storage = Storage::from_iter((0u64..5).map(|i| (i, i)));
            let mut block = storage.block();
            let mut child = block.value_transaction();
            for i in 0..count {
                *child.get_mut(&i).unwrap() += 10;
            }
            let result = catch_unwind(AssertUnwindSafe(|| {
                let _ = child.replace_present_with(&0, 50, |_, _| panic!("observer"));
            }));
            assert!(result.is_err());
            assert!(catch_unwind(AssertUnwindSafe(|| child.apply())).is_err());
            assert_eq!(block.write_observation(), (false, 0));
            assert_eq!(block.get(&0), Some(&0));
        }
    }

    #[test]
    fn replacements_retain_both_checks_until_a_journal_opens() {
        let storage = Storage::from_iter([(1u64, 10u64)]);
        let mut block = storage.block();
        let mut applied = 0;
        for i in 0..96 {
            let mut child = block.value_transaction();
            assert_eq!(child.get_before_block(&1), Some(&10));
            assert_eq!(child.get_before_transaction(&1), Some(&(10 + applied)));
            *child.get_mut(&1).unwrap() += 1;
            if i % 3 == 0 {
                drop(child);
            } else {
                child.apply();
                applied += 1;
            }
            assert!(block.has_checked_deferred_pair());
            assert_eq!(block.write_observation(), (false, applied));
        }
        assert_eq!(block.revert_map().get(&1), Some(&Some(10)));
        for apply in [false, true] {
            let mut child = block.value_transaction();
            *child.get_mut(&1).unwrap() += 1;
            child.insert(2, 42);
            if apply {
                child.apply();
            } else {
                drop(child);
            }
            assert!(!block.has_checked_deferred_pair());
            assert_eq!(block.get(&1), Some(&(10 + applied + u64::from(apply))));
            assert_eq!(block.get_before_block(&1), Some(&10));
        }
        block.commit();
        assert_eq!(storage.view().get(&1), Some(&75));
        let prior = storage.block_and_revert();
        assert_eq!(prior.get(&1), Some(&10));
        assert_eq!(prior.get(&2), None);
    }

    #[test]
    fn caught_comparison_failure_cannot_reuse_checked_value_writers() {
        thread_local! { static FAIL: std::cell::Cell<bool> = const { std::cell::Cell::new(false) }; }
        #[derive(Clone, Debug, PartialEq, Eq)]
        struct Fallible(u64);
        impl Ord for Fallible {
            fn cmp(&self, other: &Self) -> std::cmp::Ordering {
                assert!(!FAIL.replace(false), "injected comparison failure");
                self.0.cmp(&other.0)
            }
        }
        impl PartialOrd for Fallible {
            fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
                Some(self.cmp(other))
            }
        }

        let storage = Storage::from_iter([(Fallible(1), 4)]);
        let mut parent = storage.block();
        let mut child = parent.value_transaction();
        *child.get_mut(&Fallible(1)).unwrap() = 5;
        FAIL.set(true);
        assert!(catch_unwind(AssertUnwindSafe(|| child.apply())).is_err());
        assert!(parent.failed && parent.has_checked_deferred_pair());
        assert!(catch_unwind(AssertUnwindSafe(|| drop(parent.value_transaction()))).is_err());
        assert!(catch_unwind(AssertUnwindSafe(|| parent.commit())).is_err());
        assert_eq!(storage.view().get(&Fallible(1)), Some(&4));
    }

    #[test]
    fn buffered_values_match_checkpoints_across_conflicts_and_rollback() {
        let seed = || Storage::from_iter((0u64..48).map(|k| (k, k + 1)));
        let (a, b) = (seed(), seed());
        let (mut left, mut right) = (a.block(), b.block());
        let mut scratch = ValueScratch::default();
        let touch = |e: TouchedEntry<'_, u64, u64>| (*e.key, e.before.copied(), e.after.copied());
        for i in 0u64..512 {
            let (mut x, mut y) = (
                left.transaction(),
                right.value_transaction_with_scratch(&mut scratch),
            );
            let payer = 1 + i % 31;
            let recipient = if i % 2 == 0 { 0 } else { 32 + i % 16 };
            for k in [payer, recipient, payer] {
                *x.get_mut(&k).unwrap() += 2;
                *y.get_mut(&k).unwrap() += 2;
                assert_eq!(x.get(&k), y.get(&k));
                assert_eq!(x.get_before_block(&k), y.get_before_block(&k));
                assert_eq!(x.get_before_transaction(&k), y.get_before_transaction(&k));
            }
            assert_eq!(y.pending.len(), 2);
            assert!(y.base().journal.is_none());
            assert_eq!(y.get_mut(&100), None);
            match i % 7 {
                0 => assert_eq!(x.insert(99, i), y.insert(99, i)),
                1 => assert_eq!(x.remove(99), y.remove(99)),
                2 => {
                    for k in [2, 3, 4, 5, 6] {
                        *x.get_mut(&k).unwrap() = i;
                        *y.get_mut(&k).unwrap() = i;
                    }
                    assert!(y.pending.is_empty());
                    assert!(y.base().journal.is_some());
                }
                _ => {}
            }
            assert_eq!(x.len(), y.len());
            assert!(x.iter().eq(y.iter()));
            assert_eq!(y.iter().len(), y.len());
            assert_eq!(y.iter().size_hint(), x.iter().size_hint());
            assert!(x.range(0..=39).rev().eq(y.range(0..=39).rev()));
            assert_eq!(x.first_key_value(), y.first_key_value());
            assert_eq!(x.last_key_value(), y.last_key_value());
            assert!(
                x.touched_entries()
                    .map(touch)
                    .eq(y.touched_entries().map(touch))
            );
            if i % 3 != 0 {
                x.apply();
                y.apply();
            } else {
                drop(x);
                drop(y);
            }
            assert_eq!(left.write_observation(), right.write_observation());
            assert!(left.iter_before_block().eq(right.iter_before_block()));
            assert!(left.revert_map().iter().eq(right.revert_map().iter()));
            assert!(left.iter().eq(right.iter()));
        }
        left.commit();
        right.commit();
        assert!(a.view().iter().eq(b.view().iter()));
    }

    #[test]
    fn siblings_reuse_empty_backing_after_apply_abort_unwind_and_promotion() {
        let storage = Storage::from_iter((0u64..8).map(|key| (key, key + 1)));
        let mut block = storage.block();
        let mut scratch = ValueScratch::default();
        let mut child = block.value_transaction_with_scratch(&mut scratch);
        for key in 0..4 {
            *child.get_mut(&key).unwrap() += 10;
        }
        let ptr = child.pending.as_ptr();
        child.apply();
        for promote in [false, true] {
            let mut child = block.value_transaction_with_scratch(&mut scratch);
            assert!(child.pending.is_empty());
            assert_eq!(child.pending.as_ptr(), ptr);
            assert_eq!(child.get_before_block(&1), Some(&2));
            assert_eq!(child.get_before_transaction(&1), Some(&12));
            for key in 0..if promote { 5 } else { 4 } {
                *child.get_mut(&key).unwrap() = 0;
            }
            assert_eq!(child.base().journal.is_some(), promote);
            drop(child);
            assert_eq!(block.get(&1), Some(&12));
        }
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let mut child = block.value_transaction_with_scratch(&mut scratch);
            *child.get_mut(&1).unwrap() = 0;
            panic!("discard private replacement");
        }));
        assert!(result.is_err());
        assert!(scratch.0.is_empty());
        assert_eq!(scratch.0.as_ptr(), ptr);
        assert_eq!(block.get(&1), Some(&12));
        assert_eq!(block.write_observation(), (false, 1));
    }

    #[test]
    fn value_child_retains_absent_and_restored_preimages_and_borrowed_reads() {
        let storage = Storage::from_iter([(String::from("a"), 1u64)]);
        let mut block = storage.block();
        let key = String::from("b");
        let mut first = block.value_transaction();
        first.insert(key.clone(), 2);
        first.apply();
        let mut child = block.value_transaction();
        *child.get_mut(&key).unwrap() = 3;
        assert_eq!(child.get("b"), Some(&3));
        assert_eq!(child.get_before_transaction(&key), Some(&2));
        assert_eq!(child.get_before_block("b"), None);
        *child.get_mut(&key).unwrap() = 2;
        assert_eq!(child.touched_entries().count(), 1);
        child.apply();
        block.value_transaction().apply();
        assert_eq!(block.write_observation(), (false, 3));
        assert_eq!(block.get_before_block("b"), None);
        assert_eq!(block.get("b"), Some(&2));
        assert_eq!(block.revert_map().get(&key), Some(&None));
    }

    #[test]
    fn fourth_row_stays_private_until_a_fifth_opens_the_checkpoints() {
        let storage = Storage::from_iter((1..=5).map(|k| (k, k)));
        let mut block = storage.block();
        for apply in [false, true] {
            let mut tx = block.value_transaction();
            for k in [4, 3, 2, 1] {
                *tx.get_mut(&k).unwrap() += 7;
            }
            assert_eq!(tx.pending.len(), 4);
            assert!(tx.base().journal.is_none());
            assert_eq!(tx.get_mut(&0), None);
            *tx.get_mut(&4).unwrap() += 1;
            assert!(tx.base().journal.is_none());
            *tx.get_mut(&5).unwrap() += 7;
            assert!(tx.base().journal.is_some());
            assert_eq!(tx.touched_entries().count(), 5);
            assert_eq!(tx.get_before_transaction(&4), Some(&4));
            if apply {
                tx.apply();
            } else {
                drop(tx);
            }
            assert_eq!(block.get(&4).copied(), Some(if apply { 12 } else { 4 }));
            for k in 1..=5 {
                assert_eq!(block.get_before_block(&k), Some(&k));
            }
        }
    }

    #[test]
    fn failed_copy_forbids_applying_an_earlier_successful_edit() {
        use std::{cell::Cell, rc::Rc};
        struct Row(u64, Rc<Cell<bool>>);
        impl Clone for Row {
            fn clone(&self) -> Self {
                assert!(!self.1.replace(false), "injected copy failure");
                Self(self.0, self.1.clone())
            }
        }
        let fail = Rc::new(Cell::new(false));
        let storage = Storage::from_iter([(1, Row(4, fail.clone())), (2, Row(5, fail.clone()))]);
        let mut parent = storage.block();
        let mut tx = parent.value_transaction();
        tx.get_mut(&1).unwrap().0 = 9;
        fail.set(true);
        assert!(
            catch_unwind(AssertUnwindSafe(|| {
                tx.get_mut(&2);
            }))
            .is_err()
        );
        assert!(catch_unwind(AssertUnwindSafe(|| tx.apply())).is_err());
        assert_eq!(parent.get(&1).unwrap().0, 4);
        assert_eq!(parent.get(&2).unwrap().0, 5);
        assert_eq!(parent.write_observation(), (false, 0));
        assert_eq!(parent.revert_map().len(), 0);
    }

    #[derive(Clone)]
    struct FailDrop(bool);
    impl Drop for FailDrop {
        fn drop(&mut self) {
            assert!(!self.0, "injected cleanup failure");
        }
    }

    #[test]
    fn panic_during_private_cleanup_poisons_parent_and_preserves_storage() {
        let storage = Storage::from_iter([(1, FailDrop(false))]);
        let mut parent = storage.block();
        let mut tx = parent.value_transaction();
        tx.get_mut(&1).unwrap().0 = true;
        assert!(catch_unwind(AssertUnwindSafe(|| drop(tx))).is_err());
        assert!(parent.failed);
        drop(parent);
        assert!(!storage.view().get(&1).unwrap().0);
    }

    #[test]
    fn second_replacement_failure_prevents_read_capture_and_publication() {
        use crate::BlockCapture;
        for capture in [false, true] {
            let storage = Storage::from_iter([(1, FailDrop(false)), (2, FailDrop(false))]);
            let mut parent = storage.block();
            // The second block preimage now exists. The next application must retire
            // the old second value only after replacing the first one.
            let mut first = parent.value_transaction();
            first.get_mut(&2).unwrap().0 = true;
            first.apply();
            let mut tx = parent.value_transaction();
            tx.get_mut(&1).unwrap();
            tx.get_mut(&2).unwrap().0 = false;
            assert!(catch_unwind(AssertUnwindSafe(|| tx.apply())).is_err());
            assert!(parent.failed);
            assert!(parent.writers.as_ref().revert.contains_key(&1));
            assert!(catch_unwind(AssertUnwindSafe(|| parent.get(&1))).is_err());
            assert!(
                catch_unwind(AssertUnwindSafe(|| {
                    if capture {
                        parent
                            .capture_slot::<()>()
                            .try_capture::<()>(|_| Ok(()))
                            .unwrap();
                    } else {
                        parent.commit();
                    }
                }))
                .is_err()
            );
            let published = storage.view();
            assert!(!published.get(&1).unwrap().0);
            assert!(!published.get(&2).unwrap().0);
        }
    }

    #[test]
    fn value_child_unwind_discards_edits_and_exhaustion_poisons_parent() {
        let storage = Storage::from_iter([(1u64, 2u64)]);
        let mut parent = storage.block();
        let aborted = catch_unwind(AssertUnwindSafe(|| {
            let mut tx = parent.value_transaction();
            *tx.get_mut(&1).unwrap() = 7;
            panic!("cancel before apply");
        }));
        assert!(aborted.is_err());
        assert_eq!(parent.get(&1), Some(&2));
        assert_eq!(parent.write_observation(), (false, 0));
        assert_eq!(parent.revert_map().len(), 0);
        parent.applied_transactions = u64::MAX;
        let mut tx = parent.value_transaction();
        *tx.get_mut(&1).unwrap() = 5;
        assert!(catch_unwind(AssertUnwindSafe(|| tx.apply())).is_err());
        assert!(parent.failed);
        drop(parent);
        assert_eq!(storage.view().get(&1), Some(&2));
    }
}
