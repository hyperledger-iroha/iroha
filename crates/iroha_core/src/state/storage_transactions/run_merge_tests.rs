//! Background merges never change an answer and never refuse a block, and a
//! block that started never needs the pool for its tip.
use super::*;

fn key(n: u64) -> Key {
    HashOf::from_untyped_unchecked(iroha_crypto::Hash::new(n.to_le_bytes()))
}

fn height(n: usize) -> Value {
    Value::new(n).unwrap()
}

fn owner() -> TransactionsStorage {
    TransactionsStorage::try_new(AllocationBudget::new(4 * 1024 * 1024)).unwrap()
}

fn commit(owner: &TransactionsStorage, at: usize, keys: &[Key], replacement: bool) {
    let mut pending = Some(owner.prepare_next_block(replacement).unwrap());
    let mut block = owner.attach_prepared(&mut pending).unwrap();
    block.insert_block(keys.iter().copied().collect(), height(at));
    block.commit().unwrap();
}

/// Commit blocks `1..=blocks` with 64 new keys each.
fn seeded(blocks: usize) -> TransactionsStorage {
    let owner = owner();
    for at in 1..=blocks {
        commit(&owner, at, &block_keys(at), false);
    }
    owner
}

fn block_keys(at: usize) -> Vec<Key> {
    let first = u64::try_from(at).unwrap() * 64;
    (first..first + 64).map(key).collect()
}

/// Fill the original pool, so that nothing else can be admitted.
fn fill(owner: &TransactionsStorage) -> iroha_allocation::AllocationReservation {
    owner
        .budget
        .try_reserve_bytes(owner.budget.limit_bytes() - owner.budget.reserved_bytes())
        .unwrap()
}

/// Wait for the worker and report whether it left a complete output.
fn finish(owner: &TransactionsStorage) -> bool {
    owner
        .blocks
        .merge
        .lock()
        .pending
        .as_mut()
        .is_some_and(|merge| {
            merge.join();
            merge.output.is_some()
        })
}

/// Whether a merge is running or waits to be installed.
fn merging(owner: &TransactionsStorage) -> bool {
    owner.blocks.merge.lock().pending.is_some()
}

fn run_count(owner: &TransactionsStorage) -> usize {
    owner.blocks.read().list().runs().len()
}

fn history(owner: &TransactionsStorage) -> BTreeMap<Key, Value> {
    owner
        .blocks
        .read()
        .iter()
        .map(|(key, height)| (*key, height))
        .collect()
}

/// A merge that works only until it is told to stop.
fn wait_for_stop(_: &[Run], _: &mut RunBuilder, stopped: &AtomicBool) -> bool {
    while !stopped.load(Ordering::Relaxed) {
        std::thread::yield_now();
    }
    false
}

/// Start a merge whose worker waits for the returned sender.
fn gated(owner: &TransactionsStorage) -> std::sync::mpsc::Sender<()> {
    let (open, gate) = std::sync::mpsc::channel();
    owner
        .blocks
        .schedule_merge(&owner.budget, move |runs, into, stopped| {
            gate.recv().is_ok() && merge_runs(runs, into, stopped)
        });
    assert!(merging(owner));
    open
}

#[test]
fn plan_is_bounded_and_leaves_larger_older_runs() {
    const WIDE: usize = 1_000_000;
    assert_eq!(plan(&[], WIDE), None);
    assert_eq!(plan(&[1; 7], WIDE), None, "few small runs rest");
    assert_eq!(plan(&[1; 8], WIDE), Some(0..8));
    assert_eq!(plan(&[1_000, 1, 1, 1, 1, 1, 1, 1, 1], WIDE), Some(1..9));
    assert_eq!(plan(&[128, 64, 32, 16, 8, 4, 2, 1], WIDE), None);
    assert_eq!(plan(&[1; 8], 5), Some(3..8), "no more entries than allowed");
    assert_eq!(
        plan(&[1; 100], WIDE),
        Some(36..100),
        "no more runs than allowed"
    );
    assert_eq!(plan(&[1; 9], 0), None);
    assert_eq!(plan(&[usize::MAX, usize::MAX], usize::MAX), None);
}

#[test]
fn full_blocks_keep_few_runs() {
    let mut runs: Vec<usize> = Vec::new();
    let mut next: Option<Range<usize>> = None;
    let mut most = 0;
    for _ in 0..370 {
        if let Some(inputs) = next.take() {
            let merged: usize = runs[inputs.clone()].iter().sum();
            assert!(merged <= MAX_MERGED_ENTRIES);
            drop(runs.splice(inputs, [merged]));
        }
        runs.push(20_000);
        most = most.max(runs.len());
        next = plan(&runs, MAX_MERGED_ENTRIES);
    }
    assert!(most <= 13, "{most} runs");
    assert_eq!(runs.iter().sum::<usize>(), 370 * 20_000);
}

#[test]
fn random_blocks_match_an_ordered_map_before_and_after_merges() {
    let merged = owner();
    let plain = owner();
    let universe: Vec<Key> = (0..400).map(key).collect();
    // Enough queries for the divided lookup, every key three times.
    let queries: Vec<Key> = universe
        .iter()
        .chain(universe.iter().rev())
        .chain(&universe)
        .copied()
        .collect();
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(3)
        .build()
        .unwrap();
    let mut state = 0x9E37_79B9_7F4A_7C15_u64;
    let mut random = |below: u64| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        usize::try_from(state % below).unwrap()
    };
    let mut model = BTreeMap::<Key, Value>::new();
    let mut tip: Option<(BTreeSet<Key>, usize)> = None;
    for round in 0..120 {
        let replacement = tip.is_some() && random(5) == 0;
        let keys: BTreeSet<Key> = (0..=random(24)).map(|_| universe[random(400)]).collect();
        let at = tip
            .as_ref()
            .map_or(1, |(_, at)| at + usize::from(!replacement));
        let ordered: Vec<Key> = keys.iter().copied().collect();
        commit(&merged, at, &ordered, replacement);
        commit(&plain, at, &ordered, replacement);
        if let Some((promoted, at)) = tip.take().filter(|_| !replacement) {
            model.extend(promoted.into_iter().map(|key| (key, height(at))));
        }
        let expected: Vec<Option<Value>> = queries
            .iter()
            .map(|key| {
                keys.contains(key)
                    .then(|| height(at))
                    .or_else(|| model.get(key).copied())
            })
            .collect();
        tip = Some((keys, at));
        for storage in [&merged, &plain] {
            let view = storage.view();
            let pool = (round % 2 == 0).then_some(&pool);
            assert_eq!(view.get_each(&queries, pool), expected);
            for (key, expected) in queries.iter().zip(&expected).take(universe.len()) {
                assert_eq!(view.get(key), *expected);
            }
            assert_eq!(history(storage), model);
        }
        assert_eq!(
            json::to_json(&merged).unwrap(),
            json::to_json(&plain).unwrap()
        );
        assert_eq!(merged.blocks.read().len(), plain.blocks.read().len());
        merged.schedule_history_merge();
        finish(&merged);
    }
    assert!(run_count(&merged) < 16);
    assert!(run_count(&plain) > 64);
    let bytes = json::to_json(&merged).unwrap();
    let restored =
        TransactionsStorage::from_json_with_budget(&bytes, AllocationBudget::new(1024 * 1024))
            .unwrap();
    assert_eq!(json::to_json(&restored).unwrap(), bytes);
    // The restored snapshot gives every answer of the storages it came from.
    let expected = plain.view().get_each(&queries, None);
    assert!(expected.contains(&None) && expected.iter().any(Option::is_some));
    assert_eq!(restored.view().get_each(&queries, None), expected);
    assert_eq!(restored.view().get_each(&queries, Some(&pool)), expected);
    assert_eq!(history(&restored), history(&plain));
}

#[test]
fn finished_merge_is_installed_only_by_an_ordinary_publication() {
    let storage = seeded(10);
    let (before, snapshot) = (history(&storage), json::to_json(&storage).unwrap());
    storage.schedule_history_merge();
    assert!(finish(&storage));
    assert_eq!(run_count(&storage), 9, "readers still use the inputs");
    commit(&storage, 10, &block_keys(10), true);
    assert_eq!(run_count(&storage), 9, "a replacement installs nothing");
    assert_eq!(json::to_json(&storage).unwrap(), snapshot);
    drop(storage.prepare_next_block(false).unwrap());
    assert_eq!(
        run_count(&storage),
        9,
        "an abandoned successor changes nothing"
    );
    commit(&storage, 11, &block_keys(11), false);
    assert_eq!(
        run_count(&storage),
        2,
        "the merged run and the promoted tip"
    );
    let after = history(&storage);
    assert!(before.iter().all(|(key, at)| after.get(key) == Some(at)));
    assert_eq!(after.len(), 10 * 64);
    // The published generation no longer names the inputs, so the next
    // schedule gives their bytes back.
    let held = storage.budget.reserved_bytes();
    storage.schedule_history_merge();
    assert!(!merging(&storage));
    assert!(storage.budget.reserved_bytes() < held - 9 * 64 * 32);
}

#[test]
fn blocks_committed_during_a_merge_stay_behind_its_output() {
    let storage = seeded(10);
    let open = gated(&storage);
    let signal = || {
        Arc::clone(
            &storage
                .blocks
                .merge
                .lock()
                .pending
                .as_ref()
                .unwrap()
                .stopped,
        )
    };
    let stopped = signal();
    commit(&storage, 11, &block_keys(11), false);
    commit(&storage, 12, &[key(64)], false);
    // An unfinished merge that still fits is left alone.
    storage.schedule_history_merge();
    assert!(Arc::ptr_eq(&stopped, &signal()));
    assert_eq!(run_count(&storage), 11);
    open.send(()).unwrap();
    assert!(finish(&storage));
    commit(&storage, 13, &block_keys(13), false);
    assert_eq!(run_count(&storage), 4, "output, two later runs and the tip");
    assert_eq!(storage.view().get(&key(64)), Some(height(12)));
    assert_eq!(storage.view().get(&key(65)), Some(height(1)));
}

#[test]
fn merge_finished_after_its_inputs_changed_is_discarded() {
    let storage = seeded(10);
    let open = gated(&storage);
    let rows: Vec<_> = history(&storage).into_iter().collect();
    let run = super::super::runs::run_from_rows(&storage.budget, &rows)
        .unwrap()
        .unwrap();
    drop(
        storage
            .blocks
            .replace_for_tests(storage.history_for_tests(vec![run])),
    );
    open.send(()).unwrap();
    assert!(finish(&storage));
    let current = storage.blocks.read().into_list();
    assert!(storage.blocks.merged_runs(&current).is_none());
    commit(&storage, 11, &block_keys(11), false);
    assert_eq!(run_count(&storage), 2);
    assert_eq!(history(&storage).len(), 10 * 64);
    storage.schedule_history_merge();
    assert!(!merging(&storage));
}

#[test]
fn refused_merge_leaves_the_inputs_and_the_next_block_unaffected() {
    let storage = seeded(10);
    let free = storage.budget.limit_bytes() - storage.budget.reserved_bytes();
    let held = storage.budget.try_reserve_bytes(free - 4_096).unwrap();
    storage.schedule_history_merge();
    assert!(!merging(&storage));
    commit(&storage, 11, &[key(1)], false);
    assert_eq!(run_count(&storage), 10);
    drop(held);
    storage.schedule_history_merge();
    assert!(finish(&storage));
}

#[test]
fn refused_merge_reservation_starts_no_worker_and_charges_nothing() {
    let storage = seeded(10);
    let current = storage.blocks.read().into_list();
    let inputs = next_inputs(&storage.budget, &current).expect("ten small runs are due");
    // Another allocation takes the pool after the merge was planned.
    let held = fill(&storage);
    let reserved = storage.budget.reserved_bytes();
    let work = |_: &[Run], _: &mut RunBuilder, _: &AtomicBool| -> bool {
        panic!("a refused merge has no worker")
    };
    assert!(Merge::start(&storage.budget, current.clone(), inputs.clone(), work).is_none());
    assert_eq!(storage.budget.reserved_bytes(), reserved);
    drop(held);
    // The same runs merge later, and the refusal is not a panic.
    assert_eq!(next_inputs(&storage.budget, &current), Some(inputs));
    drop(current);
    storage.schedule_history_merge();
    assert!(finish(&storage));
    commit(&storage, 11, &block_keys(11), false);
    assert_eq!(run_count(&storage), 2);
}

#[test]
fn panicked_merge_leaves_the_inputs_in_use_and_is_the_last_one() {
    for reclaimed in [false, true] {
        let storage = seeded(10);
        let reserved = storage.budget.reserved_bytes();
        storage
            .blocks
            .schedule_merge(&storage.budget, |_, _, _| panic!("controlled merge panic"));
        if reclaimed {
            // The admission that takes the merge back is the first to see it.
            assert!(storage.blocks.reclaim_merge().is_some());
        } else {
            assert!(!finish(&storage));
            assert!(!storage.blocks.merge.lock().panicked);
        }
        assert_eq!(storage.budget.reserved_bytes(), reserved);
        assert_eq!(run_count(&storage), 9);
        for at in 11..14 {
            storage.schedule_history_merge();
            assert!(storage.blocks.merge.lock().panicked);
            assert!(!merging(&storage), "no merge starts after a panic");
            commit(&storage, at, &block_keys(at), false);
            assert_eq!(run_count(&storage), at - 1);
        }
        assert_eq!(history(&storage).len(), 12 * 64);
    }
}

#[test]
fn no_merge_starts_between_a_reclaim_and_its_repeat() {
    let storage = seeded(10);
    storage
        .blocks
        .schedule_merge(&storage.budget, wait_for_stop);
    let mut calls = 0;
    let admitted: Result<(), &str> = storage.admit_before_merge(
        || {
            calls += 1;
            if calls == 1 {
                return Err("full");
            }
            // The publication of another thread ends here.
            let reserved = storage.budget.reserved_bytes();
            storage.schedule_history_merge();
            assert!(!merging(&storage));
            assert_eq!(storage.budget.reserved_bytes(), reserved);
            Ok(())
        },
        |_| true,
    );
    assert_eq!((admitted, calls), (Ok(()), 2));
    assert_eq!(storage.blocks.merge.lock().reclaims, 0);
    storage.schedule_history_merge();
    assert!(finish(&storage), "the next publication starts it again");
}

#[test]
fn full_pool_takes_an_unfinished_merge_back_before_refusing() {
    let storage = seeded(10);
    storage
        .blocks
        .schedule_merge(&storage.budget, wait_for_stop);
    assert!(merging(&storage));
    let held = fill(&storage);
    // The successor needs bytes that only the merge can return.
    let mut pending = Some(storage.prepare_next_block(false).unwrap());
    assert!(!merging(&storage));
    drop(held);
    let mut block = storage.attach_prepared(&mut pending).unwrap();
    block
        .try_stage_block(&mut block_keys(11), &BTreeSet::new(), height(11), None)
        .unwrap();
    block.commit().unwrap();
    assert_eq!(storage.latest_height(), 11);
    // Without a merge the same full pool refuses, as it always did.
    let held = fill(&storage);
    let Err(error) = storage.prepare_next_block(false) else {
        panic!("a full pool refuses the next successor")
    };
    assert!(is_pool_full(&error));
    drop(held);
}

/// Reserve what a block of `count` source keys takes at its start.
fn prepay(storage: &TransactionsStorage, count: usize) -> PrepaidTip {
    PrepaidTip::new(
        storage
            .budget
            .try_reserve_layouts(PrepaidTip::layouts(count).unwrap())
            .unwrap(),
    )
}

#[test]
fn prepaid_tip_is_staged_and_published_from_a_full_pool_with_an_installed_merge() {
    let storage = seeded(10);
    storage.schedule_history_merge();
    assert!(finish(&storage));
    // Room for twice the keys, as for a block whose inputs may all be reveals.
    let mut tip = prepay(&storage, 128);
    let mut pending = Some(storage.prepare_next_block(false).unwrap());
    let mut block = storage.attach_prepared(&mut pending).unwrap();
    let held = fill(&storage);
    // The successor names the output now, so nobody can take it back.
    drop(storage.blocks.reclaim_merge());
    assert!(storage.budget.try_reserve_bytes(64 * 32).is_err());
    let mut keys = block_keys(11);
    let mut without = keys.clone();
    let Err(TipStageError::Admission(error)) =
        block.try_stage_block(&mut without, &BTreeSet::new(), height(11), None)
    else {
        panic!("an unpaid tip needs the full pool")
    };
    assert!(is_pool_full(&error));
    let reserved = storage.budget.reserved_bytes();
    for _ in 0..2 {
        block
            .try_stage_block(&mut keys, &BTreeSet::new(), height(11), Some(&mut tip))
            .unwrap();
        // Only the unused half returned, once.
        assert_eq!(storage.budget.reserved_bytes(), reserved - 64 * 32);
    }
    assert!(tip.reservation.is_none());
    block.commit().unwrap();
    drop((tip, held));
    assert_eq!(storage.latest_height(), 11);
    assert_eq!(run_count(&storage), 2, "the merge is installed");
    assert_eq!(history(&storage).len(), 10 * 64);
}

#[test]
fn prepaid_tip_refuses_more_keys_than_it_holds_and_returns_nothing_early() {
    let storage = seeded(1);
    let budget = &storage.budget;
    let before = budget.reserved_bytes();
    let mut tip = prepay(&storage, 2);
    let paid = budget.reserved_bytes();
    let mut block = storage.block();
    let prepared = budget.reserved_bytes();
    let mut keys: Vec<Key> = (1_000..1_003).map(key).collect();
    let refused = block.try_stage_block(&mut keys, &BTreeSet::new(), height(2), Some(&mut tip));
    assert!(matches!(
        refused,
        Err(TipStageError::Admission(
            MembershipAdmissionError::SourceNotFunded
        ))
    ));
    assert!(!block.has_staged_block());
    assert_eq!(budget.reserved_bytes(), prepared);
    // One ordinary and one merged key take both places.
    let merge = BTreeSet::from([key(1_005)]);
    block
        .try_stage_block(&mut keys[..1], &merge, height(2), Some(&mut tip))
        .unwrap();
    assert_eq!(
        budget.reserved_bytes(),
        prepared,
        "every byte is in the tip"
    );
    // The tip is staged from its bytes only once.
    let spent = tip.build(keys.iter().copied(), &merge, height(2));
    assert!(matches!(
        spent,
        Err(TipStageError::Admission(
            MembershipAdmissionError::SourceNotFunded
        ))
    ));
    assert!(paid > before);
    drop((block, tip));
    let budget = storage.budget.clone();
    drop(storage);
    assert_eq!(budget.reserved_bytes(), 0);
}

#[test]
fn certified_block_with_an_installed_merge_is_published_from_a_full_pool() {
    use crate::{
        state::World,
        sumeragi::test_chain::{CertifiedTestChain, Signers, TestChainConfig},
    };
    let mut chain = CertifiedTestChain::start(TestChainConfig::new(World::new(), 1_000)).unwrap();
    let state = Arc::clone(chain.state());
    let storage = &state.transactions;
    for _ in 0..24 {
        if finish(storage) {
            break;
        }
        chain.commit(Vec::new());
    }
    assert!(
        finish(storage),
        "publications started a merge by themselves"
    );
    let (height, runs, before) = (chain.height(), run_count(storage), history(storage));
    let proposal = chain.proposal(None, Vec::new());
    // Enough for the start of this small block and nothing like a spare block.
    let budget = &storage.budget;
    let most = budget
        .try_reserve_bytes(budget.limit_bytes() - budget.reserved_bytes() - 64 * 1_024)
        .unwrap();
    let mut pending = chain.begin_proposal(proposal, Default::default()).unwrap();
    // The block has executed. From here on the pool has nothing to give.
    let rest = fill(storage);
    pending.publish(Signers::Quorum).unwrap();
    drop(pending);
    drop((most, rest));
    assert_eq!(chain.height(), height + 1);
    assert_eq!(u64::try_from(storage.latest_height()), Ok(height + 1));
    assert!(run_count(storage) < runs, "the merge is installed");
    let after = history(storage);
    assert!(before.iter().all(|(key, at)| after.get(key) == Some(at)));
    assert!(after.len() > before.len());
}

/// Tells the readers to end, also when the writer panics.
struct Finished<'a>(&'a AtomicBool);

impl Drop for Finished<'_> {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Release);
    }
}

/// Commit one block while readers take the lock its publication needs.
fn commit_among_readers(storage: &TransactionsStorage, at: usize, keys: &[Key]) {
    let mut pending = Some(storage.prepare_next_block(false).unwrap());
    let mut block = storage.attach_prepared(&mut pending).unwrap();
    block.insert_block(keys.iter().copied().collect(), height(at));
    let mut field = TransactionsBlockField::new(block);
    field.try_prepare_publication().unwrap();
    while let Err(error) = field.try_prepare_physical() {
        assert!(
            matches!(
                error,
                TransactionsBlockError::MembershipAdmission(MembershipAdmissionError::Busy(_))
            ),
            "{error:?}"
        );
        field.release_physical_for_retry();
        std::thread::yield_now();
    }
    field.publish_prepared();
}

#[test]
fn racing_readers_see_exactly_the_blocks_of_their_view() {
    const BLOCKS: usize = 160;
    let storage = seeded(1);
    let finished = AtomicBool::new(false);
    let mut installed = 0;
    std::thread::scope(|scope| {
        for _ in 0..3 {
            scope.spawn(|| {
                let mut seen = 0;
                loop {
                    let last = finished.load(Ordering::Acquire);
                    let view = storage.view();
                    let at = view.latest_height_for_tests();
                    assert!(at >= seen, "a later view is not older");
                    seen = at;
                    // One key of every block up to the view, and of two later ones.
                    let queries: Vec<Key> = (1..=at + 2).map(|n| block_keys(n)[n % 64]).collect();
                    let expected: Vec<_> =
                        (1..=at + 2).map(|n| (n <= at).then(|| height(n))).collect();
                    assert_eq!(view.get_each(&queries, None), expected);
                    for (key, expected) in queries.iter().zip(expected) {
                        assert_eq!(view.get(key), expected);
                    }
                    if last {
                        assert_eq!(at, BLOCKS);
                        break;
                    }
                }
            });
        }
        let _finished = Finished(&finished);
        for at in 2..=BLOCKS {
            let runs = run_count(&storage);
            commit_among_readers(&storage, at, &block_keys(at));
            installed += usize::from(run_count(&storage) < runs);
            storage.schedule_history_merge();
            if at % 4 == 0 {
                finish(&storage);
            }
        }
    });
    assert!(installed > 1, "{installed} merges were installed");
    assert_eq!(history(&storage).len(), (BLOCKS - 1) * 64);
}

#[test]
fn only_a_full_pool_reclaims_a_merge_and_only_once() {
    let storage = seeded(10);
    storage
        .blocks
        .schedule_merge(&storage.budget, wait_for_stop);
    let mut calls = 0;
    let refused: Result<(), &str> = storage.admit_before_merge(
        || {
            calls += 1;
            Err("another refusal")
        },
        |_| false,
    );
    assert_eq!((refused, calls), (Err("another refusal"), 1));
    assert!(merging(&storage));
    for expected in [2, 1] {
        let mut calls = 0;
        let refused: Result<(), &str> = storage.admit_before_merge(
            || {
                calls += 1;
                Err("full")
            },
            |_| true,
        );
        assert_eq!((refused, calls), (Err("full"), expected));
        assert!(!merging(&storage));
    }
    assert!(!is_pool_full(&MembershipAdmissionError::Poisoned));
}

#[test]
fn dropped_storage_stops_its_merge_and_refunds_everything() {
    let storage = seeded(10);
    let pool = storage.budget.clone();
    storage
        .blocks
        .schedule_merge(&storage.budget, wait_for_stop);
    drop(storage);
    assert_eq!(pool.reserved_bytes(), 0);
}

#[test]
fn old_readers_and_a_resumed_capture_survive_an_installed_merge() {
    let storage = seeded(10);
    let old = storage.view();
    let old_history: Vec<_> = old.blocks.iter().map(|(key, at)| (*key, at)).collect();
    // The capture retains its own predecessor while a merge finishes.
    let mut field = TransactionsBlockField::new(storage.block());
    field.insert_block(block_keys(11).into_iter().collect(), height(11));
    field.try_prepare_publication().unwrap();
    field.finish_freeze().unwrap();
    let expected = json::to_json(&field).unwrap();
    storage.schedule_history_merge();
    assert!(finish(&storage));
    let queries = [key(64), key(64 * 11), key(64 * 12)];
    let answers = [Some(height(1)), Some(height(11)), None];
    assert_eq!(field.get_each(&queries, None), answers);
    assert_eq!(json::to_json(&field).unwrap(), expected);
    field.retire_frozen_cleanup();
    field.install_frozen_publication(&storage);
    field.try_prepare_frozen_publication().unwrap();
    field.publish_prepared();
    drop(field);
    assert_eq!(storage.latest_height(), 11);
    assert_eq!(
        run_count(&storage),
        10,
        "the capture was built before the merge"
    );
    commit(&storage, 12, &block_keys(12), false);
    assert_eq!(run_count(&storage), 3);
    storage.schedule_history_merge();
    let unchanged: Vec<_> = old.blocks.iter().map(|(key, at)| (*key, at)).collect();
    assert_eq!(unchanged, old_history);
    assert_eq!(old.get(&key(64 * 10)), Some(height(10)));
    assert_eq!(old.get(&key(64 * 11)), None);
    assert_eq!(storage.view().get(&key(64)), Some(height(1)));
}
