//! Exact sizes, lookups and ordered unions of immutable history runs.
use super::*;

/// Keys that share their first 24 bytes, as an attacker could grind them.
fn ground(n: u64) -> Key {
    let mut bytes = [0xAB_u8; 32];
    bytes[24..].copy_from_slice(&(n << 1).to_be_bytes());
    HashOf::from_untyped_unchecked(iroha_crypto::Hash::prehashed(bytes))
}

fn height(n: usize) -> Value {
    Value::new(n).unwrap()
}

fn pool() -> AllocationBudget {
    AllocationBudget::new(16 * 1024 * 1024)
}

fn tip(budget: &AllocationBudget, keys: impl IntoIterator<Item = u64>, at: usize) -> Tip {
    let keys: Vec<Key> = keys.into_iter().map(ground).collect();
    admit_tip(budget, keys.iter().copied(), height(at)).unwrap()
}

fn list(budget: &AllocationBudget, runs: Vec<Run>) -> List {
    let mut reservation = budget
        .try_reserve_layouts(list_layouts(runs.len()).unwrap())
        .unwrap();
    build_list(runs.len(), runs, &mut reservation).unwrap()
}

fn rows(runs: &[Run]) -> Vec<(Key, Value)> {
    Entries::new(runs)
        .map(|(key, height)| (*key, height))
        .collect()
}

#[test]
fn promoted_tip_is_shared_and_costs_one_key_each() {
    let budget = pool();
    let tip = tip(&budget, 0..1_000, 1);
    let shell = Tip::layout().size();
    assert_eq!(tip_bytes(&tip), shell + 1_000 * 32);
    assert_eq!(budget.reserved_bytes(), tip_bytes(&tip));
    let run = Run::Tip(tip.clone());
    assert_eq!(
        budget.reserved_bytes(),
        tip_bytes(&tip),
        "nothing is copied"
    );
    assert!(run.ptr_eq(&Run::Tip(tip)));
    assert_eq!(run.promoted(), 1_000);
    assert_eq!((run.lowest(), run.highest()), (height(1), height(1)));
    assert_eq!(size_of::<Run>(), 16);
}

#[test]
fn merged_run_costs_one_key_and_one_offset_each() {
    let budget = pool();
    let rows: Vec<_> = (0..1_000_u64)
        .map(|n| (ground(n), height(7 + usize::try_from(n % 5).unwrap())))
        .collect();
    let run = run_from_rows(&budget, &rows).unwrap().unwrap();
    assert_eq!(run.charged_bytes(), Merged::layout().size() + 1_000 * 36);
    assert_eq!(budget.reserved_bytes(), run.charged_bytes());
    assert_eq!((run.lowest(), run.highest()), (height(7), height(11)));
    for (key, at) in &rows {
        assert_eq!(run.get(key), Some(*at));
    }
    assert_eq!(run.get(&ground(1_000)), None);
    let whole = list(&budget, vec![run.clone()]);
    assert_eq!(whole.charged_bytes(), budget.reserved_bytes());
    assert_eq!(whole.promoted(), 1_000);
    drop((run, whole));
    assert_eq!(budget.reserved_bytes(), 0);
}

#[test]
fn heights_too_far_apart_for_offsets_stay_exact() {
    let budget = pool();
    let rows = [
        (ground(1), Value::MIN),
        (ground(2), Value::MAX),
        (ground(3), height(9)),
    ];
    let run = run_from_rows(&budget, &rows).unwrap().unwrap();
    assert!(matches!(&run, Run::Merged(run) if matches!(run.heights, Heights::Full(_))));
    assert_eq!(
        Entries::new(std::slice::from_ref(&run))
            .map(|(key, height)| (*key, height))
            .collect::<Vec<_>>(),
        rows
    );
    assert!(run_from_rows(&budget, &[]).unwrap().is_none());
}

#[test]
fn refused_run_leaves_the_pool_unchanged() {
    let required = Merged::layout().size() + 100 * 36;
    let budget = AllocationBudget::new(required - 1);
    assert!(matches!(
        RunBuilder::try_new(&budget, 100, Value::MIN, height(2)),
        Err(MembershipAdmissionError::Capacity(
            AllocationRefusal::ExceedsLimit { requested_bytes, .. }
        )) if requested_bytes == required
    ));
    assert_eq!(budget.reserved_bytes(), 0);
    assert!(matches!(
        list_layouts(usize::MAX),
        Err(MembershipAdmissionError::Capacity(
            AllocationRefusal::DemandOverflow
        ))
    ));
}

#[test]
fn ordered_union_keeps_the_newest_height_of_each_key() {
    let budget = pool();
    let runs = [
        Run::Tip(tip(&budget, [1, 3, 5, 7], 1)),
        Run::Tip(tip(&budget, [3, 4], 2)),
        Run::Tip(tip(&budget, [], 3)),
        Run::Tip(tip(&budget, [3, 7, 9], 4)),
    ];
    let expected: Vec<_> = [(1, 1), (3, 4), (4, 2), (5, 1), (7, 4), (9, 4)]
        .into_iter()
        .map(|(key, at)| (ground(key), height(at)))
        .collect();
    assert_eq!(rows(&runs), expected);
    let mut builder = RunBuilder::try_new(&budget, 9, height(1), height(4)).unwrap();
    assert!(merge_runs(&runs, &mut builder, &AtomicBool::new(false)));
    let merged = builder.finish(9);
    assert_eq!(merged.keys().len(), 6);
    assert_eq!(merged.promoted(), 9);
    assert_eq!(rows(&[merged]), expected);
    assert!(rows(&[]).is_empty());
}

#[test]
fn stopped_merge_reports_an_incomplete_output() {
    let budget = pool();
    let runs = [Run::Tip(tip(&budget, 0..10, 1))];
    let mut builder = RunBuilder::try_new(&budget, 10, height(1), height(1)).unwrap();
    assert!(!merge_runs(&runs, &mut builder, &AtomicBool::new(true)));
    assert!(builder.run.keys.as_slice().is_empty());
}

#[test]
fn gallop_finds_the_same_place_as_a_whole_search() {
    let keys: Vec<Key> = (0..70).map(|n| ground(n * 2)).collect();
    for wanted in 0..142 {
        let key = ground(wanted);
        let expected = keys.partition_point(|candidate| *candidate < key);
        for from in 0..=expected {
            for step in [1, 2, 3, 7, 69, 70, 71, 1_000] {
                assert_eq!(lower_bound_from(&keys, from, step, &key), expected);
            }
        }
    }
    assert_eq!(lower_bound_from(&[], 0, 1, &ground(1)), 0);
}

#[test]
fn spacing_is_the_even_distance_and_never_zero() {
    let keys: Vec<Key> = (0..70).map(ground).collect();
    assert_eq!(spacing(&keys, 0), 70);
    assert_eq!(spacing(&keys, 1), 70);
    assert_eq!(spacing(&keys, 7), 10);
    assert_eq!(spacing(&keys, 70), 1);
    assert_eq!(spacing(&keys, 71), 1);
    assert_eq!(spacing(&[], 3), 1);
}

#[test]
fn batched_lookup_equals_one_by_one_for_equal_prefixes_and_any_pool() {
    let budget = pool();
    // Every key repeats in a later run, and the last run is above the tip.
    let history = list(
        &budget,
        vec![
            run_from_rows(
                &budget,
                &(0..3_000)
                    .map(|n| (ground(n), height(1 + usize::try_from(n % 3).unwrap())))
                    .collect::<Vec<_>>(),
            )
            .unwrap()
            .unwrap(),
            Run::Tip(tip(&budget, (0..3_000).step_by(7), 4)),
            Run::Tip(tip(&budget, (0..3_000).step_by(11), 5)),
            Run::Tip(tip(&budget, (0..3_000).step_by(13), 9)),
        ],
    );
    let latest = tip(&budget, (0..3_500).step_by(5), 6);
    // Unordered, repeated, below, between and above the recorded keys.
    let queries: Vec<Key> = (0..4_000)
        .map(|n| ground((n * 2_654_435_761) % 3_600))
        .chain([ground(1), ground(1), ground(u64::MAX >> 2)])
        .collect();
    let expected: Vec<_> = queries
        .iter()
        .map(|key| {
            if latest.transactions.contains(key) {
                Some(latest.height)
            } else {
                history.get(key).filter(|at| *at < latest.height)
            }
        })
        .collect();
    assert!(expected.iter().any(Option::is_none));
    assert_eq!(heights_at_cut(&latest, &history, &queries, None), expected);
    for threads in [1, 2, 5] {
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(threads)
            .build()
            .unwrap();
        assert_eq!(
            heights_at_cut(&latest, &history, &queries, Some(&pool)),
            expected
        );
    }
    assert!(heights_at_cut(&latest, &history, &[], None).is_empty());
}
