use super::*;
use std::num::NonZeroUsize;

#[test]
fn committed_entrypoint_binding_distinguishes_absence_from_missing_journal() {
    let state = blank_test_state();
    let input = dummy_accepted_transaction().hash_as_entrypoint();
    let height = NonZeroUsize::MIN;
    assert_eq!(state.committed_entrypoint_binding(&input), None);
    state
        .transactions
        .record_committed_entrypoint_membership_for_tests([input], height);
    assert_eq!(
        state.committed_entrypoint_binding(&input),
        Some((height, None))
    );
}

#[test]
fn pending_observation_requires_an_unindexed_carrier_and_a_completed_publication() {
    let state = blank_test_state();
    let input = dummy_accepted_transaction().hash_as_entrypoint();
    let initial = state.try_uncommitted_entrypoint_generation(&input).unwrap();
    assert_eq!(initial, state.state_view_generation());
    {
        let mut publication = state.state_view_publication();
        let _writer = publication.begin();
        assert_eq!(state.try_uncommitted_entrypoint_generation(&input), None);
    }
    let fresh = state.try_uncommitted_entrypoint_generation(&input).unwrap();
    assert!(!is_stable_state_view_generation(initial, fresh));
    state
        .transactions
        .record_committed_entrypoint_membership_for_tests([input], NonZeroUsize::MIN);
    assert_eq!(state.try_uncommitted_entrypoint_generation(&input), None);
}

#[test]
fn committed_entrypoint_binding_waits_for_complete_publication() {
    use std::sync::mpsc;

    let state = blank_test_state();
    let input = dummy_accepted_transaction().hash_as_entrypoint();
    let block = HashOf::from_untyped_unchecked(Hash::new(b"published block"));
    let height = NonZeroUsize::MIN;
    let (started_tx, started_rx) = mpsc::sync_channel(0);
    let (result_tx, result_rx) = mpsc::sync_channel(1);
    std::thread::scope(|scope| {
        let mut publication = state.state_view_publication();
        let writer = publication.begin();
        state
            .transactions
            .record_committed_entrypoint_membership_for_tests([input], height);
        let reader = &state;
        scope.spawn(move || {
            started_tx.send(()).expect("signal reader start");
            result_tx
                .send(reader.committed_entrypoint_binding(&input))
                .expect("send committed binding");
        });
        started_rx.recv().expect("reader started");
        let during = result_rx.recv_timeout(Duration::from_millis(50));
        let mut hashes = state.block_hashes.block();
        hashes.push_for_tests(block);
        hashes.commit_for_tests();
        drop(writer);
        drop(publication);
        assert_eq!(during, Err(mpsc::RecvTimeoutError::Timeout));
        assert_eq!(
            result_rx.recv_timeout(crate::unit_test_support::HANG_LIMIT),
            Ok(Some((height, Some(block))))
        );
    });
}

#[test]
fn committed_block_hashes_snapshot_reads_block_hash_journal() {
    let kura = Kura::blank_kura_for_testing();
    let query_handle = LiveQueryStore::start_test();
    let state = State::new_for_testing(World::default(), kura, query_handle);
    let first =
        HashOf::<BlockHeader>::from_untyped_unchecked(Hash::prehashed([0x41; Hash::LENGTH]));
    let second =
        HashOf::<BlockHeader>::from_untyped_unchecked(Hash::prehashed([0x42; Hash::LENGTH]));
    {
        let mut block_hashes = state.block_hashes.block();
        block_hashes.push_for_tests(first);
        block_hashes.push_for_tests(second);
        block_hashes.commit_for_tests();
    }
    assert_eq!(state.committed_block_hashes_snapshot(), vec![first, second]);
    assert!(state.committed_block_hashes_match(&[first, second]));
    assert!(!state.committed_block_hashes_match(&[first]));
    assert!(!state.committed_block_hashes_match(&[second, first]));
    let mut visited = Vec::new();
    state
        .try_for_each_committed_block_hash::<core::convert::Infallible>(|height, hash| {
            visited.push((height, hash));
            Ok(())
        })
        .expect("infallible journal visitor");
    assert_eq!(
        visited,
        vec![
            (NonZeroUsize::new(1).expect("non-zero"), first),
            (NonZeroUsize::new(2).expect("non-zero"), second),
        ]
    );
    assert_eq!(state.committed_block_hash_at_height(0), None);
    assert_eq!(state.committed_block_hash_at_height(1), Some(first));
    assert_eq!(state.committed_block_hash_at_height(2), Some(second));
    assert_eq!(state.committed_block_hash_at_height(3), None);
    assert_eq!(
        state.committed_block_height_for_hash(first),
        NonZeroUsize::new(1)
    );
    assert_eq!(
        state.committed_block_height_for_hash(second),
        NonZeroUsize::new(2)
    );
    assert_eq!(
        state.committed_block_height_for_hash(HashOf::from_untyped_unchecked(Hash::prehashed(
            [0x43; Hash::LENGTH],
        ))),
        None
    );
}
