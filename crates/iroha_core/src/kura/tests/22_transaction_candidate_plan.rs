// Narrowing transaction candidate heights against one locator-index entry.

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
