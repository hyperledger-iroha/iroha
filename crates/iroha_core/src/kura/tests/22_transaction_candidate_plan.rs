// Narrowing transaction candidate heights against locator-index entries and ranges.

fn candidate_heights(heights: impl IntoIterator<Item = usize>) -> BTreeSet<NonZeroUsize> {
    heights
        .into_iter()
        .map(|height| NonZeroUsize::new(height).expect("fixture heights start at one"))
        .collect()
}

/// A Kura whose locator index holds entries of very different sizes over 2000 heights.
struct CandidateIndexFixture {
    kura: Arc<Kura>,
    /// Authority at every height from 1 to 2000.
    busy: AccountId,
    /// Authority at heights 2, 3 and 150.
    quiet: AccountId,
    /// Authority the index does not know.
    absent: AccountId,
}

fn candidate_index_fixture() -> CandidateIndexFixture {
    let busy = SAMPLE_GENESIS_ACCOUNT_ID.clone();
    let quiet = AccountId::new(checked_keypair().public_key().clone());
    let absent = AccountId::new(checked_keypair().public_key().clone());
    let mut index = super::TransactionEntrypointIndex::complete_empty();
    index
        .heights_by_authority
        .insert(busy.clone(), candidate_heights(1..=2000));
    index
        .heights_by_authority
        .insert(quiet.clone(), candidate_heights([2, 3, 150]));
    index
        .heights_by_result_status
        .insert(true, candidate_heights(1..=2000));
    index
        .heights_by_result_status
        .insert(false, candidate_heights([3, 6, 150]));
    let kura = Kura::blank_kura_for_testing();
    *kura.transaction_entrypoint_index.lock() = index;
    CandidateIndexFixture {
        kura,
        busy,
        quiet,
        absent,
    }
}

/// Candidate sets on both sides of the membership threshold, and none at all.
fn candidate_selections() -> Vec<Option<BTreeSet<NonZeroUsize>>> {
    vec![
        None,
        Some(BTreeSet::new()),
        Some(candidate_heights([2, 3, 4, 4000])),
        Some(candidate_heights([1, 2, 3, 6, 150, 999, 1500, 2500, 3000])),
        Some(candidate_heights(100..=2100)),
    ]
}

/// The outcome of copying the looked-up heights and intersecting them with `candidates`.
fn intersected_with_lookup(
    mut candidates: Option<BTreeSet<NonZeroUsize>>,
    looked_up: Option<BTreeSet<NonZeroUsize>>,
) -> Option<BTreeSet<NonZeroUsize>> {
    if let Some(looked_up) = looked_up {
        if let Some(candidates) = candidates.as_mut() {
            candidates.retain(|height| looked_up.contains(height));
        } else {
            candidates = Some(looked_up);
        }
    }
    candidates
}

fn assert_narrowing_matches_the_lookups(fixture: &CandidateIndexFixture, state: &str) {
    for selection in candidate_selections() {
        for authority in [&fixture.busy, &fixture.quiet, &fixture.absent] {
            let mut narrowed = selection.clone();
            fixture
                .kura
                .narrow_block_heights_by_transaction_authority(&mut narrowed, authority);
            assert_eq!(
                narrowed,
                intersected_with_lookup(
                    selection.clone(),
                    fixture
                        .kura
                        .get_block_heights_by_transaction_authority(authority),
                ),
                "{state} index, authority {authority}, candidates {selection:?}"
            );
        }
        for is_ok in [true, false] {
            let mut narrowed = selection.clone();
            fixture
                .kura
                .narrow_block_heights_by_transaction_result_status(&mut narrowed, is_ok);
            assert_eq!(
                narrowed,
                intersected_with_lookup(
                    selection.clone(),
                    fixture
                        .kura
                        .get_block_heights_by_transaction_result_status(is_ok),
                ),
                "{state} index, result {is_ok}, candidates {selection:?}"
            );
        }
    }
}

#[test]
fn indexed_candidates_ask_a_much_larger_entry_for_membership() {
    let entry = candidate_heights(1..=768);
    let candidates = candidate_heights([2, 3, 2000]);
    assert_eq!(
        super::IndexedCandidates::read(Some(&candidates), Some(&entry)),
        super::IndexedCandidates::Narrowed(candidate_heights([2, 3])),
        "three candidates against 768 heights: the entry is not copied"
    );
    assert_eq!(
        super::IndexedCandidates::read(Some(&BTreeSet::new()), Some(&entry)),
        super::IndexedCandidates::Narrowed(BTreeSet::new())
    );
}

#[test]
fn indexed_candidates_copy_an_entry_of_similar_size_or_without_candidates() {
    let entry = candidate_heights(1..=767);
    let candidates = candidate_heights([2, 3, 2000]);
    assert_eq!(
        super::IndexedCandidates::read(Some(&candidates), Some(&entry)),
        super::IndexedCandidates::Copied(entry.clone()),
        "one height short of the threshold: the copy is intersected outside the lock"
    );
    assert_eq!(
        super::IndexedCandidates::read(None, Some(&entry)),
        super::IndexedCandidates::Copied(entry)
    );
    assert_eq!(
        super::IndexedCandidates::read(Some(&candidates), None),
        super::IndexedCandidates::Copied(BTreeSet::new()),
        "a missing entry holds no heights"
    );
    assert_eq!(
        super::IndexedCandidates::read(None, None),
        super::IndexedCandidates::Copied(BTreeSet::new())
    );
}

#[test]
fn narrowing_by_an_index_entry_equals_intersecting_the_height_lookup() {
    let fixture = candidate_index_fixture();
    assert_narrowing_matches_the_lookups(&fixture, "complete");

    // Spot values, so that the comparison above cannot pass on two wrong answers.
    // Four candidates against 2000 heights: the entry is asked for membership.
    let mut by_membership = Some(candidate_heights([2, 3, 4, 4000]));
    fixture
        .kura
        .narrow_block_heights_by_transaction_authority(&mut by_membership, &fixture.busy);
    assert_eq!(by_membership, Some(candidate_heights([2, 3, 4])));

    // Six candidates against three heights: the entry is copied.
    let mut by_copy = Some(candidate_heights([1, 2, 3, 6, 150, 999]));
    fixture
        .kura
        .narrow_block_heights_by_transaction_result_status(&mut by_copy, false);
    assert_eq!(by_copy, Some(candidate_heights([3, 6, 150])));

    let mut unselected = None;
    fixture
        .kura
        .narrow_block_heights_by_transaction_authority(&mut unselected, &fixture.quiet);
    assert_eq!(unselected, Some(candidate_heights([2, 3, 150])));

    let mut unknown = Some(candidate_heights([2, 3]));
    fixture
        .kura
        .narrow_block_heights_by_transaction_authority(&mut unknown, &fixture.absent);
    assert_eq!(unknown, Some(BTreeSet::new()));
}

#[test]
fn narrowing_leaves_candidates_alone_when_the_index_cannot_answer() {
    let fixture = candidate_index_fixture();
    let selected = Some(candidate_heights([2, 3, 4, 4000]));

    fixture.kura.transaction_entrypoint_index.lock().complete = false;
    assert_narrowing_matches_the_lookups(&fixture, "partial");
    let mut candidates = selected.clone();
    fixture
        .kura
        .narrow_block_heights_by_transaction_authority(&mut candidates, &fixture.busy);
    assert_eq!(candidates, selected);
    let mut unselected = None;
    fixture
        .kura
        .narrow_block_heights_by_transaction_result_status(&mut unselected, false);
    assert_eq!(unselected, None);

    fixture.kura.transaction_entrypoint_index.lock().complete = true;
    fixture
        .kura
        .canonical_storage_poisoned
        .store(true, Ordering::Release);
    assert_narrowing_matches_the_lookups(&fixture, "poisoned");
    let mut candidates = selected.clone();
    fixture
        .kura
        .narrow_block_heights_by_transaction_result_status(&mut candidates, true);
    assert_eq!(candidates, selected);
}

#[test]
fn exact_timestamps_copy_one_bucket_or_probe_only_selected_heights() {
    use super::IndexedCandidates::{Copied, Narrowed};

    let mut index = super::TransactionEntrypointIndex::complete_empty();
    let selected = candidate_heights([2, 34]);
    for (timestamp, count) in [(0, 31), (1, 32), (u64::MAX, 33)] {
        let heights = candidate_heights(1..=count);
        for &height in &heights {
            index.indexed_heights.insert(height);
            index
                .inventories_by_height
                .entry(height)
                .or_default()
                .timestamps_ms
                .insert(timestamp);
        }
        index
            .heights_by_timestamp_ms
            .insert(timestamp, heights.clone());
        let bounds = (Bound::Included(timestamp), Bound::Included(timestamp));
        assert_eq!(
            super::IndexedCandidates::read_timestamp_range(None, &index, bounds),
            Copied(heights.clone())
        );
        let read = super::IndexedCandidates::read_timestamp_range(Some(&selected), &index, bounds);
        let expected = candidate_heights([2]);
        if count == 31 {
            assert_eq!(read, Copied(heights));
        } else {
            assert_eq!(read, Narrowed(expected.clone()));
        }
        let mut candidates = Some(selected.clone());
        read.intersect(&mut candidates);
        assert_eq!(candidates, Some(expected));
    }

    let kura = Kura::blank_kura_for_testing();
    *kura.transaction_entrypoint_index.lock() = index;
    for timestamp in [0, 1, 2, u64::MAX] {
        assert_eq!(
            kura.get_block_heights_by_transaction_timestamp_range(Some(timestamp), Some(timestamp)),
            kura.get_block_heights_by_transaction_timestamp_ms(timestamp)
        );
    }
}

#[test]
fn timestamp_candidates_match_the_forward_range_including_gaps_and_shared_buckets() {
    let kura = Kura::blank_kura_for_testing();
    let mut index = super::TransactionEntrypointIndex::complete_empty();
    index.indexed_heights = candidate_heights(1..=512);
    // Archived height 1 has no inventory. Height 2 has no timestamped input.
    for height in candidate_heights(2..=512) {
        let timestamps = match height.get() {
            2 => BTreeSet::new(),
            3 => BTreeSet::from([0, u64::MAX]),
            n => BTreeSet::from([n as u64, 1000]),
        };
        for &timestamp in &timestamps {
            index
                .heights_by_timestamp_ms
                .entry(timestamp)
                .or_default()
                .insert(height);
        }
        index
            .inventories_by_height
            .entry(height)
            .or_default()
            .timestamps_ms = timestamps;
    }
    let selected = candidate_heights([1, 2, 3, 4, 6, 512, 700]);
    let bounds = (Bound::Included(5), Bound::Included(1000));
    assert_eq!(
        super::IndexedCandidates::read_timestamp_range(Some(&selected), &index, bounds),
        super::IndexedCandidates::Narrowed(candidate_heights([4, 6, 512])),
        "no height matches by merely straddling the range"
    );
    assert_eq!(
        super::IndexedCandidates::read_timestamp_range(
            Some(&selected),
            &index,
            (Bound::Included(1000), Bound::Included(1000)),
        ),
        super::IndexedCandidates::Narrowed(candidate_heights([4, 6, 512])),
        "one widely shared timestamp is a broad lookup"
    );
    assert_eq!(
        super::IndexedCandidates::read_timestamp_range(
            Some(&index.indexed_heights),
            &index,
            (Bound::Included(5), Bound::Included(5)),
        ),
        super::IndexedCandidates::Copied(candidate_heights([5])),
        "a narrow range does not probe the entire candidate set"
    );
    *kura.transaction_entrypoint_index.lock() = index;
    for selection in candidate_selections().into_iter().chain([Some(selected)]) {
        for (lower, upper) in [
            (None, None),
            (Some(0), Some(0)),
            (None, Some(500)),
            (Some(6), None),
            (Some(5), Some(512)),
            (Some(1000), Some(1000)),
            (Some(u64::MAX), Some(u64::MAX)),
            (Some(5), Some(4)),
        ] {
            let mut actual = selection.clone();
            assert_eq!(
                kura.narrow_block_heights_by_transaction_timestamp_range(&mut actual, lower, upper),
                Some(())
            );
            let forward = kura.get_block_heights_by_transaction_timestamp_range(lower, upper);
            assert_eq!(actual, intersected_with_lookup(selection.clone(), forward));
        }
    }
}

#[test]
fn transaction_list_candidates_match_intersection_with_the_complete_union() {
    let CandidateIndexFixture {
        kura,
        busy,
        quiet,
        absent,
    } = candidate_index_fixture();
    for selection in candidate_selections() {
        for keys in [
            &[quiet.clone(), busy.clone()][..],
            &[absent.clone(), quiet.clone()],
        ] {
            let union = keys
                .iter()
                .flat_map(|key| {
                    kura.get_block_heights_by_transaction_authority(key)
                        .unwrap()
                })
                .collect();
            let mut actual = selection.clone();
            assert_eq!(
                kura.narrow_block_heights_by_transaction_authorities(&mut actual, keys),
                Some(())
            );
            assert_eq!(
                actual,
                intersected_with_lookup(selection.clone(), Some(union))
            );
        }
        for keys in [&[true, false][..], &[false], &[false, true, false]] {
            let union = keys
                .iter()
                .flat_map(|&key| {
                    kura.get_block_heights_by_transaction_result_status(key)
                        .unwrap()
                })
                .collect();
            let mut actual = selection.clone();
            assert_eq!(
                kura.narrow_block_heights_by_transaction_result_statuses(&mut actual, keys),
                Some(())
            );
            assert_eq!(
                actual,
                intersected_with_lookup(selection.clone(), Some(union))
            );
        }
    }
}

#[test]
fn transaction_ranges_and_lists_propagate_unavailable_indexes_even_for_empty_candidates() {
    let fixture = candidate_index_fixture();
    let kura = &fixture.kura;
    for (complete, poisoned, pruning) in [
        (false, false, false),
        (true, true, false),
        (true, false, true),
    ] {
        kura.transaction_entrypoint_index.lock().complete = complete;
        kura.canonical_storage_poisoned
            .store(poisoned, Ordering::Release);
        kura.prune_recovery_required
            .store(pruning, Ordering::Release);
        for selection in [
            None,
            Some(BTreeSet::new()),
            Some(candidate_heights([3, 4000])),
        ] {
            let mut actual = selection.clone();
            assert_eq!(
                kura.narrow_block_heights_by_transaction_timestamp_range(
                    &mut actual,
                    Some(0),
                    None
                ),
                None
            );
            assert_eq!(
                kura.narrow_block_heights_by_transaction_authorities(
                    &mut actual,
                    std::slice::from_ref(&fixture.busy)
                ),
                None
            );
            assert_eq!(
                kura.narrow_block_heights_by_transaction_result_statuses(
                    &mut actual,
                    &[true, false]
                ),
                None
            );
            assert_eq!(actual, selection);
            assert_eq!(
                kura.narrow_block_heights_by_transaction_timestamp_range(
                    &mut actual,
                    Some(0),
                    Some(0)
                ),
                None
            );
            assert_eq!(actual, selection);
            let invalid = kura.narrow_block_heights_by_transaction_timestamp_range(
                &mut actual,
                Some(2),
                Some(1),
            );
            if poisoned || pruning {
                assert_eq!(invalid, None);
                assert_eq!(actual, selection);
            } else {
                assert_eq!(invalid, Some(()));
                assert_eq!(actual, Some(BTreeSet::new()));
            }
        }
    }
}

#[test]
fn transaction_list_checks_every_key_before_publishing_a_full_match() {
    let fixture = candidate_index_fixture();
    let kura = &fixture.kura;
    let mut selected = Some(candidate_heights([2, 3]));
    let result =
        kura.narrow_block_heights_by_index_entries(&mut selected, &[true, false], |index| {
            // The first key matches both heights. A second lookup must still check poison.
            kura.canonical_storage_poisoned
                .store(true, Ordering::Release);
            &index.heights_by_result_status
        });
    assert_eq!(result, None);
    assert_eq!(selected, Some(candidate_heights([2, 3])));
}
