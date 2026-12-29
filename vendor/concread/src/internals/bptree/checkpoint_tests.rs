//! Original checkpoint metadata, allocation custody and private generation tags.

use super::*;
use crate::bptree::{NodeCloning, NodeFunding, Prepaid};
use crate::internals::bptree::cursor::{CursorReadOps, SuperBlock};
use crate::internals::bptree::node::allocation_tests::{
    all_refunded, prepaid, record, without_allocations, Charge, Prepaid as ObservedPrepaid,
};
use crate::internals::bptree::node::{TXID_MASK, TXID_SHF};
use crate::internals::lincowcell::LinCowCellCapable;
use std::{alloc::Layout, cell::RefCell, rc::Rc};

#[derive(Clone)]
struct ScalarPolicy(Rc<RefCell<ObservedPrepaid>>);

impl NodeFunding for ScalarPolicy {
    type Charge = Charge;

    fn take_node_charge(&mut self, layout: Layout) -> Charge {
        self.0.borrow_mut().take_allocation_charge(layout)
    }
}

impl NodeCloning<usize, usize> for ScalarPolicy {
    fn clone_key(&mut self, key: &usize) -> usize {
        *key
    }

    fn clone_value(&mut self, value: &usize) -> usize {
        *value
    }
}

type Cursor = CursorWrite<usize, usize, Prepaid<ScalarPolicy>>;
type Checkpoint<'a> = CursorCheckpoint<'a, usize, usize, Prepaid<ScalarPolicy>>;
type Tracking = Buffer<usize, usize, Prepaid<ScalarPolicy>>;

struct Fixture {
    // Private allocations must disappear before the original published root.
    cursor: Cursor,
    source: SuperBlock<usize, usize, Prepaid<ScalarPolicy>>,
    policy: ScalarPolicy,
}

fn tracking(capacity: usize, policy: &mut ScalarPolicy) -> Tracking {
    let charge = policy.take_node_charge(Tracking::allocation_layout(capacity).unwrap());
    Tracking::try_new(capacity, charge).unwrap_or_else(|_| panic!("valid explicit capacity"))
}

fn fixture() -> Fixture {
    let mut policy = ScalarPolicy(Rc::new(RefCell::new(prepaid())));
    let mut initial = Prepaid(Some(policy.clone()));
    // SAFETY: Fixture retains this original source until its only cursor drops.
    let source = unsafe { SuperBlock::new_with_funding(&mut initial) };
    let first = tracking(4, &mut policy);
    let last = tracking(4, &mut policy);
    let mut cursor = Cursor::with_input(&source, (Prepaid(Some(policy.clone())), first, last));
    cursor.begin_admitted_edit();
    assert_eq!(cursor.try_insert(0, 100), Ok(None));
    cursor.finish_admitted_funding();
    Fixture {
        cursor,
        source,
        policy,
    }
}

#[derive(Debug, PartialEq, Eq)]
struct Identity {
    root: usize,
    txid: u64,
    length: usize,
    first: (usize, usize, usize),
    last: (usize, usize, usize),
}

fn identity(cursor: &Cursor) -> Identity {
    let last = cursor
        .last_seen
        .as_ref()
        .expect("original retirement buffer");
    Identity {
        root: cursor.get_root() as usize,
        txid: cursor.get_txid(),
        length: cursor.len(),
        first: (
            cursor.first_seen.as_ptr() as usize,
            cursor.first_seen.capacity(),
            cursor.first_seen.as_slice().len(),
        ),
        last: (
            last.as_ptr() as usize,
            last.capacity(),
            last.as_slice().len(),
        ),
    }
}

fn insert_with_growth(
    checkpoint: &mut Checkpoint<'_>,
    policy: &ScalarPolicy,
    key: usize,
    capacity: usize,
) {
    // Explicit low-level growth isolates checkpoint custody. Public admitted
    // operation planning and complete MV funding are covered by their own tests.
    let mut provider = policy.clone();
    let first = tracking(capacity, &mut provider);
    let last = tracking(capacity, &mut provider);
    let (cursor, saved) = checkpoint.edit_parts();
    assert!(capacity > cursor.first_seen.capacity());
    assert!(capacity > cursor.last_seen.as_ref().unwrap().capacity());
    cursor.begin_admitted_edit();
    cursor.resume_admitted_funding(provider, Some(first), Some(last), Some(saved));
    assert_eq!(cursor.try_insert(key, key + 100), Ok(None));
    cursor.finish_admitted_funding();
    assert!(cursor.verify());
}

fn allocation_count(policy: &ScalarPolicy) -> usize {
    policy.0.as_ref().borrow().next
}

fn assert_reclaimed(start: usize, end: usize) {
    for id in start..end {
        assert!(record(id).freed, "allocation {id} was not actually freed");
        assert!(record(id).refunded, "allocation {id} retained its charge");
    }
}

fn finish(fixture: Fixture) {
    let count = allocation_count(&fixture.policy);
    without_allocations(|| drop(fixture));
    all_refunded(&ObservedPrepaid {
        next: count,
        remaining: 0,
    });
}

#[test]
fn abort_restores_original_root_tag_length_and_both_buffers_after_repeated_growth() {
    let mut fixture = fixture();
    let original = identity(&fixture.cursor);
    let cut = allocation_count(&fixture.policy);
    {
        let mut checkpoint = without_allocations(|| fixture.cursor.checkpoint().unwrap());
        insert_with_growth(&mut checkpoint, &fixture.policy, 1, 8);
        insert_with_growth(&mut checkpoint, &fixture.policy, 2, 16);
        let saved = &checkpoint.saved.as_ref().unwrap().buffers;
        assert_eq!(
            saved.first.as_ref().unwrap().as_ptr() as usize,
            original.first.0
        );
        assert_eq!(
            saved.last.as_ref().unwrap().as_ptr() as usize,
            original.last.0
        );
        assert!(!record(1).freed && !record(1).refunded);
        assert!(!record(2).freed && !record(2).refunded);
        assert_eq!(checkpoint.as_ref().len(), 3);
        without_allocations(|| drop(checkpoint));
    }
    assert_eq!(identity(&fixture.cursor), original);
    assert_eq!(fixture.cursor.search(&0), Some(&100));
    assert_eq!(fixture.cursor.search(&1), None);
    assert_eq!(fixture.cursor.search(&2), None);
    assert!(fixture.cursor.verify());
    assert_reclaimed(cut, allocation_count(&fixture.policy));
    assert!(!record(1).freed && !record(2).freed);
    finish(fixture);
}

#[test]
fn nested_apply_transfers_original_buffers_and_outer_abort_restores_them() {
    for outer_grows in [false, true] {
        let mut fixture = fixture();
        let original = identity(&fixture.cursor);
        let cut = allocation_count(&fixture.policy);
        let mut outer = without_allocations(|| fixture.cursor.checkpoint().unwrap());
        if outer_grows {
            insert_with_growth(&mut outer, &fixture.policy, 1, 8);
        }
        let mut child = without_allocations(|| outer.checkpoint().unwrap());
        insert_with_growth(&mut child, &fixture.policy, 2, 16);
        insert_with_growth(&mut child, &fixture.policy, 3, 32);
        let newest = child.as_ref().txid;
        without_allocations(|| child.apply());
        assert_eq!(outer.as_ref().txid, newest);
        let saved = &outer.saved.as_ref().unwrap().buffers;
        assert_eq!(
            saved.first.as_ref().unwrap().as_ptr() as usize,
            original.first.0
        );
        assert_eq!(
            saved.last.as_ref().unwrap().as_ptr() as usize,
            original.last.0
        );
        assert_eq!(outer.as_ref().search(&2), Some(&102));
        assert_eq!(outer.as_ref().search(&3), Some(&103));
        without_allocations(|| drop(outer));
        assert_eq!(identity(&fixture.cursor), original);
        assert_reclaimed(cut, allocation_count(&fixture.policy));
        assert!(fixture.cursor.verify());
        finish(fixture);
    }
}

#[test]
fn applied_newest_tag_survives_and_sibling_reuse_follows_actual_child_reclamation() {
    let mut fixture = fixture();
    let mut outer = fixture.cursor.checkpoint().unwrap();
    insert_with_growth(&mut outer, &fixture.policy, 1, 8);
    let mut child = outer.checkpoint().unwrap();
    insert_with_growth(&mut child, &fixture.policy, 2, 16);
    let applied_tag = child.as_ref().txid;
    without_allocations(|| child.apply());
    assert_eq!(outer.as_ref().txid, applied_tag);
    without_allocations(|| outer.apply());
    assert_eq!(fixture.cursor.txid, applied_tag);
    let parent = identity(&fixture.cursor);

    let cut = allocation_count(&fixture.policy);
    let mut aborted = fixture.cursor.checkpoint().unwrap();
    let reusable_tag = aborted.as_ref().txid;
    insert_with_growth(&mut aborted, &fixture.policy, 3, 32);
    without_allocations(|| drop(aborted));
    assert_eq!(identity(&fixture.cursor), parent);
    assert_reclaimed(cut, allocation_count(&fixture.policy));

    let mut sibling = without_allocations(|| fixture.cursor.checkpoint().unwrap());
    assert_eq!(sibling.as_ref().txid, reusable_tag);
    assert_eq!(sibling.as_ref().search(&3), None);
    insert_with_growth(&mut sibling, &fixture.policy, 4, 32);
    without_allocations(|| sibling.apply());
    assert_eq!(fixture.cursor.txid, reusable_tag);
    assert!(fixture.cursor.verify());

    let Fixture {
        cursor,
        mut source,
        policy,
    } = fixture;
    let old = source.create_reader();
    let current = without_allocations(|| source.pre_commit(cursor, &old));
    assert_eq!(source.txid, reusable_tag);
    for key in [0, 1, 2, 4] {
        assert_eq!(current.search(&key), Some(&(key + 100)));
    }
    assert_eq!(current.search(&3), None);
    assert!(old.search(&0).is_none());
    let count = allocation_count(&policy);
    without_allocations(|| {
        drop(old);
        drop(current);
        drop(source);
        drop(policy);
    });
    all_refunded(&ObservedPrepaid {
        next: count,
        remaining: 0,
    });
}

#[test]
fn prepaid_reserved_apply_keeps_only_untouched_generation_advances() {
    use std::panic::{catch_unwind, AssertUnwindSafe};
    let mut f = fixture();
    let before = identity(&f.cursor);
    let mut child = without_allocations(|| CursorCheckpoint::new_deferred(&mut f.cursor).unwrap());
    without_allocations(|| child.disarm_reserved());
    assert!(catch_unwind(AssertUnwindSafe(|| child.disarm_reserved())).is_err());
    drop(child);
    let applied = identity(&f.cursor);
    assert_eq!(applied.txid, before.txid + 1);
    assert_eq!(applied.root, before.root);
    assert_eq!(applied.first, before.first);
    assert_eq!(applied.last, before.last);
    let mut child = CursorCheckpoint::new_deferred(&mut f.cursor).unwrap();
    insert_with_growth(&mut child, &f.policy, 1, 8);
    assert!(catch_unwind(AssertUnwindSafe(move || child.disarm_reserved())).is_err());
    assert_eq!(identity(&f.cursor), applied);
    let mut child = CursorCheckpoint::new_deferred(&mut f.cursor).unwrap();
    drop(child.checkpoint().unwrap());
    assert!(catch_unwind(AssertUnwindSafe(move || child.disarm_reserved())).is_err());
    assert_eq!(identity(&f.cursor), applied);
    finish(f);
}

#[test]
fn prepaid_reserved_apply_consumes_the_final_generation_only_on_success() {
    let mut f = fixture();
    let original = identity(&f.cursor);
    let last = (TXID_MASK >> TXID_SHF) - 1;
    f.cursor.txid = last - 1;
    without_allocations(|| {
        drop(CursorCheckpoint::new_deferred(&mut f.cursor).unwrap());
        assert_eq!(f.cursor.txid, last - 1);
        CursorCheckpoint::new_deferred(&mut f.cursor)
            .unwrap()
            .disarm_reserved();
        assert_eq!(f.cursor.txid, last);
        assert!(CursorCheckpoint::new_deferred(&mut f.cursor).is_none());
    });
    f.cursor.txid = original.txid;
    assert_eq!(identity(&f.cursor), original);
    finish(f);
}

#[test]
fn prepaid_deferred_root_matches_eager_generations_and_nested_buffer_ownership() {
    fn open(cursor: &mut Cursor, sparse: bool) -> Option<Checkpoint<'_>> {
        if sparse {
            CursorCheckpoint::new_deferred(cursor)
        } else {
            cursor.checkpoint()
        }
    }
    // Compare both variants on distinct original graphs. Each abort must
    // restore its own physical pointers as well as its values and tags.
    for sparse in [false, true] {
        let mut f = fixture();
        let original = identity(&f.cursor);
        let checkpoint = without_allocations(|| open(&mut f.cursor, sparse).unwrap());
        assert_eq!(checkpoint.saved.is_none(), sparse);
        assert!(!checkpoint.is_deferred());
        assert_eq!(checkpoint.as_ref().txid, original.txid + 1);
        assert_eq!(checkpoint.get_before(&0), Some(&100));
        without_allocations(|| drop(checkpoint));
        assert_eq!(identity(&f.cursor), original);

        let checkpoint = without_allocations(|| open(&mut f.cursor, sparse).unwrap());
        without_allocations(|| drop(checkpoint.apply_retaining()));
        let applied = identity(&f.cursor);
        assert_eq!(applied.txid, original.txid + 1);
        assert_eq!(applied.root, original.root);
        assert_eq!(applied.first, original.first);
        assert_eq!(applied.last, original.last);
        let cut = allocation_count(&f.policy);
        let mut outer = without_allocations(|| open(&mut f.cursor, sparse).unwrap());
        let mut inner = without_allocations(|| outer.checkpoint().unwrap());
        assert_eq!(inner.as_ref().txid, applied.txid + 2);
        insert_with_growth(&mut inner, &f.policy, 1, 8);
        without_allocations(|| inner.apply());
        assert_eq!(outer.as_ref().search(&1), Some(&101));
        assert_eq!(outer.get_before(&1), None);
        insert_with_growth(&mut outer, &f.policy, 2, 16);
        without_allocations(|| drop(outer));
        assert_eq!(identity(&f.cursor), applied);
        assert_reclaimed(cut, allocation_count(&f.policy));

        let mut sibling = without_allocations(|| open(&mut f.cursor, sparse).unwrap());
        insert_with_growth(&mut sibling, &f.policy, 3, 8);
        assert_eq!(sibling.as_ref().txid, applied.txid + 1);
        assert_eq!(sibling.get_before(&3), None);
        without_allocations(|| sibling.apply());
        assert_eq!(f.cursor.txid, applied.txid + 1);
        assert_eq!(f.cursor.search(&3), Some(&103));
        assert!(f.cursor.verify());
        finish(f);
    }
}

#[test]
fn prepaid_deferred_root_refuses_at_the_same_generation_before_and_after_a_nested_loan() {
    let mut f = fixture();
    let original_tag = f.cursor.txid;
    let last = (TXID_MASK >> TXID_SHF) - 1;
    for tag in [last, last + 1, u64::MAX] {
        f.cursor.txid = tag;
        let before = identity(&f.cursor);
        without_allocations(|| {
            assert!(CursorCheckpoint::new_deferred(&mut f.cursor).is_none());
            assert!(f.cursor.checkpoint().is_none());
        });
        assert_eq!(identity(&f.cursor), before);
    }
    f.cursor.txid = last - 1;
    let before = identity(&f.cursor);
    let mut outer = without_allocations(|| CursorCheckpoint::new_deferred(&mut f.cursor).unwrap());
    assert_eq!(outer.as_ref().txid, last);
    without_allocations(|| assert!(outer.checkpoint().is_none()));
    assert_eq!(outer.get_before(&0), Some(&100));
    without_allocations(|| drop(outer));
    assert_eq!(identity(&f.cursor), before);
    f.cursor.txid = original_tag;
    finish(f);
}

#[test]
fn exhausted_private_tag_refuses_without_allocating_or_changing_any_owner() {
    let mut fixture = fixture();
    let original_tag = fixture.cursor.txid;
    for exhausted in [(TXID_MASK >> TXID_SHF) - 1, u64::MAX] {
        fixture.cursor.txid = exhausted;
        let before = identity(&fixture.cursor);
        let count = allocation_count(&fixture.policy);
        without_allocations(|| assert!(fixture.cursor.checkpoint().is_none()));
        assert_eq!(identity(&fixture.cursor), before);
        assert_eq!(allocation_count(&fixture.policy), count);
        assert_eq!(fixture.cursor.search(&0), Some(&100));
    }
    fixture.cursor.txid = original_tag;
    finish(fixture);
}

#[test]
fn untracked_final_generation_refuses_nested_checkpoint_and_restores_parent() {
    let source = unsafe { SuperBlock::<usize, usize>::new() };
    let mut cursor = source.create_writer(());
    cursor.insert(0, 100);
    let original_tag = cursor.txid;
    cursor.txid = (TXID_MASK >> TXID_SHF) - 2;
    let root = cursor.root;
    let parent_tag = cursor.txid;
    let length = cursor.length;
    let first = cursor.first_seen.clone();
    let last = cursor.last_seen.as_ref().unwrap().clone();
    let buffers = (
        cursor.first_seen.as_ptr(),
        cursor.first_seen.capacity(),
        cursor.last_seen.as_ref().unwrap().as_ptr(),
        cursor.last_seen.as_ref().unwrap().capacity(),
    );

    let mut checkpoint = without_allocations(|| cursor.checkpoint().unwrap());
    assert_eq!(checkpoint.as_ref().txid, parent_tag + 1);
    without_allocations(|| assert!(checkpoint.checkpoint().is_none()));
    assert_eq!(checkpoint.as_ref().txid, parent_tag + 1);
    assert_eq!(checkpoint.get_before(&0), Some(&100));
    assert_eq!(checkpoint.as_ref().search(&0), Some(&100));
    without_allocations(|| drop(checkpoint));

    assert_eq!(
        (cursor.root, cursor.txid, cursor.length),
        (root, parent_tag, length)
    );
    assert_eq!(cursor.first_seen, first);
    assert_eq!(*cursor.last_seen.as_ref().unwrap(), last);
    assert_eq!(
        (
            cursor.first_seen.as_ptr(),
            cursor.first_seen.capacity(),
            cursor.last_seen.as_ref().unwrap().as_ptr(),
            cursor.last_seen.as_ref().unwrap().capacity(),
        ),
        buffers
    );
    cursor.txid = original_tag;
    assert!(cursor.verify());
    without_allocations(|| {
        drop(cursor);
        drop(source);
    });
}

#[test]
fn untracked_abort_restores_parent_nodes_and_cuts_without_allocating_after_growth() {
    let source = unsafe { SuperBlock::<usize, Box<usize>>::new() };
    let mut cursor = source.create_writer(());
    for key in 0..128 {
        cursor.insert(key, Box::new(key + 1000));
    }
    let root = cursor.root;
    let tag = cursor.txid;
    let length = cursor.length;
    let first_cut = cursor.first_seen.len();
    let last_cut = cursor.last_seen.as_ref().unwrap().len();
    let original = cursor.search(&10).unwrap().as_ref() as *const usize;
    let mut outer = without_allocations(|| cursor.checkpoint().unwrap());
    assert_eq!(
        outer.get_before(&10).unwrap().as_ref() as *const usize,
        original
    );
    for key in 128..512 {
        outer.edit_parts().0.insert(key, Box::new(key + 1000));
    }
    for key in 0..100 {
        outer.edit_parts().0.remove(&key);
    }
    **outer.edit_parts().0.get_mut_ref(&110).unwrap() = 999;
    let mut child = without_allocations(|| outer.checkpoint().unwrap());
    assert!(child.get_before(&10).is_none());
    child.edit_parts().0.insert(10, Box::new(10));
    let latest = child.as_ref().txid;
    without_allocations(|| child.apply());
    assert_eq!(outer.as_ref().txid, latest);
    assert_eq!(
        outer.get_before(&10).unwrap().as_ref() as *const usize,
        original
    );
    assert!(outer.get_before(&200).is_none());
    let capacities = (
        outer.cursor.first_seen.capacity(),
        outer.cursor.last_seen.as_ref().unwrap().capacity(),
    );
    without_allocations(|| drop(outer));
    assert_eq!(
        (cursor.root, cursor.txid, cursor.length),
        (root, tag, length)
    );
    assert_eq!(cursor.first_seen.len(), first_cut);
    assert_eq!(cursor.last_seen.as_ref().unwrap().len(), last_cut);
    assert_eq!(cursor.first_seen.capacity(), capacities.0);
    assert_eq!(cursor.last_seen.as_ref().unwrap().capacity(), capacities.1);
    assert_eq!(
        cursor.search(&10).unwrap().as_ref() as *const usize,
        original
    );
    for key in 0..128 {
        assert_eq!(cursor.search(&key).map(Box::as_ref), Some(&(key + 1000)));
    }
    assert!(cursor.verify());
    without_allocations(|| {
        drop(cursor);
        drop(source);
    });
}

#[test]
fn public_untracked_checkpoint_reads_saved_values_and_applies_without_allocation() {
    use crate::bptree::{BptreeMap, BptreeMapCheckpoint};
    let map: BptreeMap<usize, Box<usize>> = (0..64).map(|key| (key, Box::new(key))).collect();
    let old = map.read();
    let original = old.get(&20).unwrap().as_ref() as *const usize;
    let mut writer = map.write();
    let mut parent: BptreeMapCheckpoint<'_, usize, Box<usize>> =
        without_allocations(|| writer.checkpoint().unwrap());
    assert_eq!(parent.len(), 64);
    assert!(!parent.is_empty());
    assert!(parent.contains_key(&20));
    assert_eq!(
        parent.get_before(&20).unwrap().as_ref() as *const usize,
        original
    );
    assert_eq!(parent.first_key_value().map(|(key, _)| *key), Some(0));
    assert_eq!(parent.last_key_value().map(|(key, _)| *key), Some(63));
    assert_eq!(parent.range(10..20).count(), 10);
    assert_eq!(parent.iter().len(), 64);
    assert_eq!(parent.keys().count(), 64);
    assert_eq!(parent.values().count(), 64);
    assert_eq!(parent.to_snapshot().get(&20).map(Box::as_ref), Some(&20));
    assert_eq!(parent.remove(&20), Some(Box::new(20)));
    **parent.get_mut(&21).unwrap() = 121;
    parent.insert(64, Box::new(64));
    let mut child = without_allocations(|| parent.checkpoint().unwrap());
    assert!(child.get_before(&20).is_none());
    assert_eq!(child.get_before(&21).map(Box::as_ref), Some(&121));
    child.insert(20, Box::new(220));
    without_allocations(|| child.apply());
    assert_eq!(parent.get(&20).map(Box::as_ref), Some(&220));
    assert_eq!(
        parent.get_before(&20).unwrap().as_ref() as *const usize,
        original
    );
    without_allocations(|| parent.apply());
    assert_eq!(writer.get(&20).map(Box::as_ref), Some(&220));
    writer.commit();
    assert_eq!(map.read().get(&21).map(Box::as_ref), Some(&121));
    assert_eq!(old.get(&20).unwrap().as_ref() as *const usize, original);
    assert_eq!(old.len(), 64);
}

#[test]
fn caught_untracked_insert_remove_and_mutable_clone_panics_fail_the_original_cursor() {
    use crate::bptree::BptreeMap;
    use std::{
        panic::{catch_unwind, AssertUnwindSafe},
        sync::{
            atomic::{AtomicBool, Ordering},
            Arc,
        },
    };
    struct Value {
        data: Box<usize>,
        panic_clone: Arc<AtomicBool>,
    }
    impl Clone for Value {
        fn clone(&self) -> Self {
            assert!(
                !self.panic_clone.load(Ordering::Relaxed),
                "injected value clone panic"
            );
            Self {
                data: self.data.clone(),
                panic_clone: self.panic_clone.clone(),
            }
        }
    }
    for operation in 0..3 {
        let panic_clone = Arc::new(AtomicBool::new(false));
        let map: BptreeMap<usize, Value> = (0..32)
            .map(|key| {
                (
                    key,
                    Value {
                        data: Box::new(key),
                        panic_clone: panic_clone.clone(),
                    },
                )
            })
            .collect();
        let old = map.read();
        let original = old.get(&10).unwrap().data.as_ref() as *const usize;
        let mut writer = map.write();
        let mut checkpoint = writer.checkpoint().unwrap();
        panic_clone.store(true, Ordering::Relaxed);
        assert!(catch_unwind(AssertUnwindSafe(|| match operation {
            0 => {
                checkpoint.insert(
                    10,
                    Value {
                        data: Box::new(110),
                        panic_clone: panic_clone.clone(),
                    },
                );
            }
            1 => {
                checkpoint.remove(&10);
            }
            _ => {
                checkpoint.get_mut(&10);
            }
        }))
        .is_err());
        panic_clone.store(false, Ordering::Relaxed);
        assert!(catch_unwind(AssertUnwindSafe(|| checkpoint.len())).is_err());
        assert!(catch_unwind(AssertUnwindSafe(|| checkpoint.get_before(&10))).is_err());
        drop(checkpoint);
        assert!(catch_unwind(AssertUnwindSafe(|| writer.len())).is_err());
        assert!(catch_unwind(AssertUnwindSafe(|| writer.insert(
            99,
            Value {
                data: Box::new(99),
                panic_clone: panic_clone.clone(),
            }
        )))
        .is_err());
        drop(writer);
        assert_eq!(
            old.get(&10).unwrap().data.as_ref() as *const usize,
            original
        );
        assert_eq!(*map.read().get(&10).unwrap().data, 10);
        // Catching the edit panic did not unwind the physical guard. Only the
        // abandoned cursor is failed; a new original writer remains usable.
        let mut replacement = map.try_write().unwrap();
        replacement.insert(
            100,
            Value {
                data: Box::new(100),
                panic_clone: panic_clone.clone(),
            },
        );
        replacement.commit();
        assert_eq!(*map.read().get(&100).unwrap().data, 100);
    }
}

#[test]
fn untracked_checkpoint_retains_only_live_rollback_metadata() {
    use crate::bptree::{BptreeMapCheckpoint, Untracked};
    use std::mem::size_of;

    type Original = Saved<usize, usize, Untracked>;
    type Checkpoint<'a> = CursorCheckpoint<'a, usize, usize, Untracked>;
    // Ordinary Vec growth never displaces a tracking owner into these slots.
    // Every World storage transaction owns two checkpoints, so retaining two
    // impossible Option<Vec> values per guard needlessly expands its stack.
    assert_eq!(size_of::<CheckpointBuffers<usize, usize, Untracked>>(), 0);
    // A live saved root is non-null; the resolved state uses that same niche.
    assert_eq!(size_of::<Option<Original>>(), size_of::<Original>());
    assert_eq!(
        size_of::<Original>(),
        size_of::<(NonNull<Node<usize, usize>>, u64, usize, usize, usize)>()
    );
    assert_eq!(
        size_of::<Checkpoint<'_>>(),
        size_of::<Original>() + size_of::<usize>()
    );
    assert_eq!(
        size_of::<BptreeMapCheckpoint<'_, usize, usize>>(),
        size_of::<Checkpoint<'_>>()
    );
    // Prepaid checkpoints still carry both original charged buffer owners.
    assert_eq!(
        size_of::<CheckpointBuffers<usize, usize, Prepaid<ScalarPolicy>>>(),
        2 * size_of::<Option<Tracking>>()
    );
}

#[test]
fn generation_successor_matches_checked_arithmetic_at_both_bounds() {
    let limit = TXID_MASK >> TXID_SHF;
    for txid in [0, 1, limit - 2, limit - 1, limit, limit + 1, u64::MAX] {
        assert_eq!(
            checked_next_generation(txid),
            txid.checked_add(1).filter(|next| *next < limit)
        );
    }
}

#[test]
fn deferred_checkpoint_refuses_the_same_final_generation_and_opens_at_first_edit() {
    let source = unsafe { SuperBlock::<usize, usize>::new() };
    let mut cursor = source.create_writer(());
    cursor.insert(0, 100);
    let original_tag = cursor.txid;
    // No representable successor: both constructors refuse without changing the cursor.
    cursor.txid = (TXID_MASK >> TXID_SHF) - 1;
    assert!(without_allocations(|| CursorCheckpoint::new(&mut cursor, None)).is_none());
    assert!(without_allocations(|| CursorCheckpoint::new_deferred(&mut cursor)).is_none());
    assert_eq!(cursor.txid, (TXID_MASK >> TXID_SHF) - 1);
    // One successor left: the deferred checkpoint keeps the parent generation until
    // its first edit, then advances exactly as an eager checkpoint does.
    cursor.txid = (TXID_MASK >> TXID_SHF) - 2;
    let parent_tag = cursor.txid;
    let root = cursor.root;
    let length = cursor.length;
    let mut checkpoint =
        without_allocations(|| CursorCheckpoint::new_deferred(&mut cursor)).unwrap();
    assert!(checkpoint.is_deferred());
    assert_eq!(checkpoint.as_ref().txid, parent_tag);
    assert_eq!(checkpoint.get_before(&0), Some(&100));
    checkpoint.edit_parts().0.insert(1, 101);
    assert!(!checkpoint.is_deferred());
    assert_eq!(checkpoint.as_ref().txid, parent_tag + 1);
    assert_eq!(checkpoint.get_before(&1), None);
    assert_eq!(checkpoint.as_ref().search(&1), Some(&101));
    drop(checkpoint);
    assert_eq!(
        (cursor.root, cursor.txid, cursor.length),
        (root, parent_tag, length)
    );
    assert_eq!(cursor.search(&1), None);
    cursor.txid = original_tag;
    assert!(cursor.verify());
    without_allocations(|| {
        drop(cursor);
        drop(source);
    });
}

#[test]
fn untouched_deferred_checkpoint_applies_and_aborts_without_changing_the_writer() {
    use crate::bptree::Untracked;
    let source = unsafe { SuperBlock::<usize, Box<usize>>::new() };
    let mut cursor = source.create_writer(());
    for key in 0..128 {
        cursor.insert(key, Box::new(key + 1000));
    }
    let snapshot = |cursor: &CursorWrite<usize, Box<usize>, Untracked>| {
        (
            cursor.root,
            cursor.txid,
            cursor.length,
            cursor.first_seen.len(),
            cursor.last_seen.as_ref().unwrap().len(),
        )
    };
    let before = snapshot(&cursor);
    let checkpoint = without_allocations(|| CursorCheckpoint::new_deferred(&mut cursor)).unwrap();
    assert_eq!(checkpoint.as_ref().search(&7).map(Box::as_ref), Some(&1007));
    assert_eq!(checkpoint.get_before(&7).map(Box::as_ref), Some(&1007));
    without_allocations(|| drop(checkpoint));
    assert_eq!(snapshot(&cursor), before);
    let checkpoint = without_allocations(|| CursorCheckpoint::new_deferred(&mut cursor)).unwrap();
    let retained = without_allocations(|| checkpoint.apply_retaining());
    #[expect(
        clippy::drop_non_drop,
        reason = "Untracked retains no displaced allocation (`RetainedBuffer<T> = ()`), so this release is empty; it stays inside the allocation guard like every other release in this test"
    )]
    without_allocations(|| drop(retained));
    assert_eq!(snapshot(&cursor), before);
    let checkpoint = without_allocations(|| CursorCheckpoint::new_deferred(&mut cursor)).unwrap();
    without_allocations(|| checkpoint.apply());
    assert_eq!(snapshot(&cursor), before);
    assert!(cursor.verify());
    without_allocations(|| {
        drop(cursor);
        drop(source);
    });
}

#[test]
fn deferred_checkpoint_edits_nesting_apply_and_abort_match_an_eager_checkpoint() {
    use crate::bptree::{BptreeMap, BptreeMapCheckpoint};
    // Run one edit script through an eager and a deferred checkpoint of equal maps,
    // applying (or aborting) both, and compare every observation and the result.
    fn script(checkpoint: &mut BptreeMapCheckpoint<'_, usize, Box<usize>>) -> Vec<Option<usize>> {
        let mut seen = vec![
            checkpoint.get(&20).map(|v| **v),
            checkpoint.get_before(&20).map(|v| **v),
        ];
        seen.push(checkpoint.remove(&20).map(|v| *v));
        **checkpoint.get_mut(&21).unwrap() = 121;
        seen.push(checkpoint.insert(64, Box::new(64)).map(|v| *v));
        seen.push(checkpoint.get_before(&21).map(|v| **v));
        let mut child = checkpoint.checkpoint().unwrap();
        seen.push(child.get_before(&21).map(|v| **v));
        child.insert(20, Box::new(220));
        child.apply();
        seen.push(checkpoint.get(&20).map(|v| **v));
        seen.push(checkpoint.get_before(&20).map(|v| **v));
        seen.push(Some(checkpoint.len()));
        seen.extend(checkpoint.iter().map(|(k, v)| Some(k * 10_000 + **v)));
        seen
    }
    for apply in [true, false] {
        let eager: BptreeMap<usize, Box<usize>> = (0..64).map(|k| (k, Box::new(k))).collect();
        let deferred: BptreeMap<usize, Box<usize>> = (0..64).map(|k| (k, Box::new(k))).collect();
        let mut eager_writer = eager.write();
        let mut deferred_writer = deferred.write();
        let mut a = eager_writer.checkpoint().unwrap();
        let mut b = without_allocations(|| deferred_writer.deferred_checkpoint().unwrap());
        assert!(!a.is_unopened());
        assert!(b.is_unopened());
        assert_eq!(b.to_snapshot().get(&5).map(|v| **v), Some(5));
        assert_eq!(script(&mut a), script(&mut b));
        assert!(!b.is_unopened());
        if apply {
            a.apply();
            b.apply();
        } else {
            drop(a);
            drop(b);
        }
        let left: Vec<_> = eager_writer.iter().map(|(k, v)| (*k, **v)).collect();
        let right: Vec<_> = deferred_writer.iter().map(|(k, v)| (*k, **v)).collect();
        assert_eq!(left, right);
        assert_eq!(left.len(), if apply { 65 } else { 64 });
        assert_eq!(left.contains(&(21, 121)), apply);
        eager_writer.commit();
        deferred_writer.commit();
        let left: Vec<_> = eager.read().iter().map(|(k, v)| (*k, **v)).collect();
        let right: Vec<_> = deferred.read().iter().map(|(k, v)| (*k, **v)).collect();
        assert_eq!(left, right);
    }
}
